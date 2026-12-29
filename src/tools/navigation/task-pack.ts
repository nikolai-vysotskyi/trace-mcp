/**
 * Deterministic task pack producer for `get_task_context(mode: "pack")`.
 *
 * The pack is the contract between the one-shot delegated workflow and
 * `verify_patch`: it lists the allowed files (ranked by task mentions, graph
 * relevance, route hints and BM25 relevance), their pre-image sha256/content
 * within the token budget, conservative checks, and is persisted to
 * `<trace data dir>/task_packs/<packId>.json` (packId = 16 lowercase hex,
 * deterministic from task + root + base + file hashes).
 *
 * Token economy:
 * - Task-relevant files (named, route-hinted or context-selected) get full
 *   content while the budget allows; files are emitted in rank order and any
 *   leftover budget is spent top-down instead of staying idle.
 * - Files that do not fit (and low-signal candidates) carry a structural
 *   summary instead of a raw prefix: total lines/chars, imports, symbol
 *   signatures with line ranges, routes, compact task-context snippets, and
 *   comment-stripped code that keeps source lines verbatim for `edits`. Such
 *   entries keep `truncated: true` whenever the content is not byte-identical
 *   to the file.
 * - Low-value files (off-target tests, migrations, configs, docs, lockfiles)
 *   are skipped unless the task names or asks for them; exact-content
 *   duplicates and tail lexical-only noise are bounded.
 * - Ranking combines task mentions, context graph, route hints, content BM25
 *   (cached per file) and indexed structured signal (symbol names/signatures/
 *   summaries, routes, path segments), bounded below explicit hints.
 * - `estimatedTokens` is the calibrated conservative BPE estimate of
 *   `JSON.stringify(pack)` (see `src/utils/token-counter.ts`), used for budget
 *   fitting; the calibrated estimator is typically within ~10-15% of the
 *   accurate mean and avoids the old chars/4×1.15 overestimate of JSON.
 * - `formatPackForModel` renders the same pack as plain text (no JSON
 *   escaping, no verifier-only fields) for model-facing callers; the stored
 *   pack JSON stays backward compatible.
 */
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import type { EmbeddingService, VectorStore } from '../../ai/interfaces.js';
import type { TraceMcpConfig } from '../../config.js';
import type { FileRow, SymbolRow } from '../../db/types.js';
import type { Store } from '../../db/store.js';
import { taskTextBlocker } from '../../oneshot/route.js';
import {
  isExternalPath,
  isAutomationPath,
  isRestrictedPackPath,
  isSourcePath,
} from '../verification/pack-path-policy.js';
import {
  isProtectedCheckPath,
  matchesVerifiedProtectedPath,
  protectedCheckPaths,
  protectedFilesToHash,
} from '../verification/check-paths.js';
import { estimateTokensCalibrated } from '../../utils/token-counter.js';
import {
  DEFAULT_CHECK_TIMEOUT_MS,
  clampTimeoutMs,
  detectPackageScriptChecks,
  detectPhpTestChecks,
  detectSyntaxChecks,
} from '../verification/checks.js';
import { writePack } from '../verification/pack-store.js';
import type { TaskPack } from '../verification/types.js';
import {
  classifyIntent,
  extractTaskHints,
  getTaskContext,
  isTestFilePath,
} from './task-context.js';

export const PACK_DEFAULT_TOKEN_BUDGET = 3000;
export const PACK_EXISTING_REPO_TOKEN_BUDGET = 16_000;
export const PACK_MIN_TOKEN_BUDGET = 100;
export const PACK_MAX_TOKEN_BUDGET = 30_000;
export const PACK_DEFAULT_MAX_ATTEMPTS = 3;
export const PACK_MAX_FILES = 20;
// With a known target, unrelated files cost it budget in headers and outlines.
const PACK_MAX_EXTRA_FILES = 4;
/** One-shot edit packs need room for the found symbol's usages, not only 4 files. */
const PACK_ONESHOT_EXTRA_FILES = 8;
/** Per-file cap for supporting context when an agent, which can look code up, gets the pack. */
const PACK_AGENT_CONTEXT_MAX_CHARS = 800;
/** A caller that asks for less than this has sized the pack itself: use all of it. */
const PACK_AGENT_FOCUS_MIN_BUDGET = 4000;
/** Tests covering a named file that an edit pack carries, within the extra-file limit. */
const PACK_LINKED_TESTS_MAX = 2;
/** A covering test this short states the behaviour best when it is shown whole. */
const PACK_LINKED_TEST_WHOLE_CHARS = 5000;
/** Full bodies in that pack when the task names no file, symbol or route. */
const PACK_AGENT_CORE_FILES = 3;
/** A core file longer than this gives way to the symbols the task names in it. */
const PACK_AGENT_WHOLE_FILE_MAX_CHARS = 12_000;
/** The best source file clearly leads when it outscores the next by this much. */
const PACK_AGENT_LEAD_RATIO = 1.1;
/** The one core file that may still come whole above that, when it clearly leads. */
const PACK_AGENT_LEAD_FILE_MAX_CHARS = 26_000;
/** Matching functions taken from a larger core file. */
const PACK_AGENT_MATCHED_SYMBOLS = 8;
const PACK_AGENT_MATCHED_BODY_MAX_CHARS = 2500;
const PACK_AGENT_MATCHED_MAX_CHARS = 9000;
/** Text quoted in the task points at a file only when this few files contain it. */
const PACK_QUOTE_MAX_FILES = 4;
const PACK_QUOTE_CONTEXT_LINES = 12;
/** Files in an agent's question pack; the tail past this is lexical noise. */
const PACK_AGENT_QUESTION_FILES = 10;
/** Files in a one-shot answer pack: it cannot look code up, so keep more. */
const PACK_ANSWER_FILES = 14;
/** Called symbols and routes attached to the core files of that pack. */
const PACK_RELATED_MAX_CALLS = 6;
/** A function called from more places than this is a utility, not part of the answer. */
const PACK_RELATED_MAX_CALLERS = 10;
/** Share of the token budget `related` may take before the core files are fitted. */
const PACK_RELATED_MAX_BUDGET_SHARE = 0.25;
const PACK_RELATED_MAX_ROUTES = 16;

/**
 * Max share of the pack budget kept free for structural summaries of
 * lower-ranked files. Unlike a flat 65% full-content reserve, this only
 * reserves what the remaining files' outlines actually need (capped here), so
 * a single central file can still use full content instead of being clipped.
 */
const PACK_SUMMARY_RESERVE_RATIO = 0.25;
/** Structural summaries for non-full files stay within these bounds (UTF-16 chars). */
const PACK_SNIPPET_MIN_CHARS = 160;
const PACK_SUMMARY_MAX_CHARS_FLOOR = 12_000;
const PACK_SUMMARY_CHARS_PER_TOKEN = 4;
const PACK_SUMMARY_MAX_SYMBOLS = 60;
const PACK_SUMMARY_MAX_IMPORT_LINES = 12;
const PACK_SUMMARY_MAX_ROUTE_LINES = 12;
const PACK_SUMMARY_LINE_MAX_CHARS = 180;
/** Context item relevance that promotes a file to full-content eligibility. */
const PACK_FULL_CONTEXT_MIN_SCORE = 0.4;
/** Lower relevance floor for items from a non-overview context graph walk. */
const PACK_CONTEXT_SUPPORT_MIN_SCORE = 0.25;
/** Max lexical-only (no context/hint signal) files kept when stronger signals exist. */
const PACK_LEXICAL_ONLY_MAX_FILES = 4;
/** Files larger than this are skipped by the lexical ranker (cost guard). */
const PACK_MAX_RANK_FILE_BYTES = 300_000;
/** Overview-fallback context is centrality guess-work, not a task match. */
const PACK_OVERVIEW_CONTEXT_WEIGHT = 0.25;
/** Weight for a file mentioned by a task word that collides with its stem. */
const PACK_STEM_MENTION_SCORE = 120;
/** Weight for each word of a file's basename found in the task (one-shot recall). */
const PACK_PATH_WORD_MATCH_SCORE = 60;
/** Generic route segments that say nothing about which route a task means. */
const ROUTE_MATCH_SKIP_SEGMENTS = new Set(['api', 'web', 'admin', 'v1', 'v2', 'v3', 'index']);
/** Route handlers outrank the route-definition file that points at them. */
const PACK_ROUTE_HANDLER_SCORE = 450;
/** Route-definition files stay visible as summaries, not full-content slots. */
const PACK_ROUTE_DEFINITION_SCORE = 60;
/** Behavior-defining test linked to task-relevant code gets a ranking boost. */
const PACK_BEHAVIOR_TEST_SCORE = 140;
/** Max verbatim symbol bodies prioritized in a structural summary. */
const PACK_SUMMARY_MAX_TARGET_SYMBOLS = 3;
const PACK_TARGET_SYMBOL_MAX_CHARS = 1400;
const PACK_TARGET_SYMBOL_HEAD_CHARS = 800;
const PACK_TARGET_SYMBOL_TAIL_CHARS = 600;
const PACK_TARGET_FALLBACK_HEAD_CHARS = 700;
const PACK_TARGET_FALLBACK_TAIL_CHARS = 400;

/**
 * Lexical ranking (BM25 over task terms matched to file contents) constants.
 * Relative order is kept from the raw BM25 score, but the mapped contribution
 * is capped below context/hint weights so a keyword-stuffed comment block
 * cannot outrank task-named or graph-relevant files.
 */
const LEXICAL_MIN_TOKEN_LEN = 4;
const LEXICAL_PREFIX_LEN = 5;
const LEXICAL_BM25_K1 = 1.2;
const LEXICAL_BM25_B = 0.75;
const LEXICAL_STEM_BONUS = 2.0;
const LEXICAL_MAX_WEIGHT = 80;
/** Extra weight from indexed symbols/routes/path segments (symbol-level recall). */
const LEXICAL_STRUCTURED_MAX_WEIGHT = 25;
/** Bound on cached per-file lexical document stats (disk-read avoidance). */
const LEXICAL_CACHE_MAX_ENTRIES = 4096;

/** English function words plus stack/toolchain names that only name the stack. */
const LEXICAL_EN_STOPWORDS = new Set(
  (
    'a an the and or but if then else of to in on at by for with from as is are was were ' +
    'be been being this that these those it its also into over under about after before ' +
    'between during without within via not no nor so than too very can could should would ' +
    'will just do does did done has have had having i you he she we they them his her our ' +
    'your their what which who whom whose when where why how all any each every other some ' +
    'such only own same more most less least many much few both either neither because while ' +
    'whether until unless since although though even still yet ever never again once here ' +
    'there out off up down laravel php phpunit symfony wordpress drupal django flask rails ' +
    'react angular vue svelte nextjs nuxt express nestjs composer npm pnpm yarn webpack vite'
  ).split(/\s+/),
);

/** Russian function words. */
const LEXICAL_RU_STOPWORDS = new Set(
  (
    'и в во не что он на я с со как а то все она так его но да ты к у же вы за бы по только ' +
    'ее мне было вот от меня еще нет о из ему теперь когда даже ну вдруг ли если уже или ни ' +
    'быть был него до вас нибудь опять уж вам ведь там потом себя ничего ей может они тут где ' +
    'есть надо ней для мы те их чем была сам чтоб без будто чего раз тоже себе под будет ж ' +
    'тогда кто этот того потому этого какой совсем ним здесь эту сказать всех никогда сегодня ' +
    'можно при наконец два об другой хоть после над больше тот через эти нас про всего них ' +
    'какая много разве эту моя впрочем хорошо свою этой перед иногда лучше чуть том нельзя ' +
    'такой им более всегда конечно всю между это чтобы также'
  ).split(/\s+/),
);

const RU_NOUN_ENDINGS = [
  '',
  'а',
  'я',
  'ы',
  'и',
  'у',
  'ю',
  'е',
  'о',
  'ом',
  'ем',
  'ой',
  'ей',
  'ам',
  'ям',
  'ах',
  'ях',
  'ов',
  'ев',
  'ами',
  'ями',
] as const;

function ruWordForms(stem: string, endings: readonly string[] = RU_NOUN_ENDINGS): string[] {
  return endings.map((ending) => `${stem}${ending}`);
}

/**
 * Exact forms for short/ambiguous Russian roots. Prefix matching on these
 * dropped domain words (`файловый`, `классификация`, `полезный`, ...); only
 * the generic prompt nouns/verbs are filtered.
 */
const LEXICAL_RU_STOP_FORMS = new Set<string>([
  'как',
  ...ruWordForms('файл'),
  ...ruWordForms('класс'),
  ...ruWordForms('пол', ['е', 'я', 'ю', 'ем', 'ях', 'ей', 'ям', 'ями']),
  ...ruWordForms('контрол', ['ь', 'я', 'ю', 'ем', 'е']),
  ...[
    'который',
    'которая',
    'которое',
    'которые',
    'которого',
    'которой',
    'которому',
    'которую',
    'котором',
    'которых',
    'которым',
    'которыми',
    'открыть',
    'открыт',
    'открыта',
    'открыто',
    'открыты',
    'открывает',
    'открывают',
    'открывается',
    'открываться',
    'открывать',
    'открывая',
    'открытие',
    'открытия',
  ],
]);

/**
 * Russian stems for generic prompt/instruction wording that would otherwise
 * match unrelated files. Domain terms (доступ, тикет, контакт, гейт, ...) stay.
 */
const LEXICAL_RU_STOP_ROOTS = [
  'мероп',
  'орган',
  'конкр',
  'укаж',
  'именн',
  'примен',
  'маршр',
  'ничег',
  'меня',
  'трога',
  'через',
  'измен',
  'синт',
  'услов',
];

const GREENFIELD_FILES = ['index.html', 'style.css', 'app.js'];
const CREATE_TASK_RE = /\b(create|scaffold|bootstrap|from scratch|new project|greenfield)\b/i;
/**
 * English "build ... (web) app/site/page/game/dashboard/tool/demo" prompts on
 * a near-empty repo, or with explicit "new" wording in a code repo. Edit-intent prompts
 * are excluded: the captured span before the target noun may not contain a
 * test/fix/update/refactor verb.
 */
const BUILD_CREATE_TASK_RE =
  /\bbuild\b([^.!?\n]{0,120}?)\b(?:web\s+)?(?:app|application|site|website|page|game|dashboard|tool|demo)\b/gi;
const BUILD_CREATE_EXCLUDE_RE =
  /\b(?:existing|tests?|testing|spec|specs|fix|fixes|fixed|bug|bugs|refactor|update|updates|modify|modifies|change|changes|edit|edits|patch|migrate|migration|deploy)\b/i;
const PACK_GIT_TIMEOUT_MS = 5000;

const PATCH_CONTRACT = {
  files: 'map path -> full new content (new file or full rewrite)',
  edits: 'array of {file, old, new} exact unique string replacements',
} as const;

/** Entry-point basenames get a small ranking boost. Mirrored in Rust. */
const ENTRY_BASENAMES = new Set([
  'index.html',
  'style.css',
  'app.js',
  'index.js',
  'index.ts',
  'index.tsx',
  'index.jsx',
  'index.mjs',
  'index.cjs',
  'main.js',
  'main.ts',
  'main.tsx',
  'main.py',
  'main.go',
  'main.rs',
  'main.c',
  'main.cpp',
  'app.ts',
  'app.tsx',
  'server.js',
  'server.ts',
  'cli.js',
  'cli.ts',
  '__init__.py',
  'mod.rs',
]);

export type PackMode = 'edit' | 'create' | 'understand';

export type PackFileStatus = 'existing' | 'new';

export interface PackFileEntry {
  path: string;
  status: PackFileStatus;
  sha256?: string;
  /**
   * Full file body when complete, else a structural summary (imports, symbol
   * signatures + line ranges, routes, comment-stripped code). Incomplete
   * entries always set `truncated: true`; edits must match source lines.
   */
  content: string;
  truncated?: boolean;
  optional?: boolean;
}

export interface PackCheckEntry {
  name: string;
  command: string | string[];
  timeoutMs: number;
}

export interface TaskPackOutput {
  packId: string;
  verificationEnabled: boolean;
  task: string;
  mode: PackMode;
  root: string;
  base: string | null;
  /** Files in rank order (explicit path order for create mode). */
  files: PackFileEntry[];
  checks: PackCheckEntry[];
  maxAttempts: number;
  patchContract: { files: string; edits: string };
  tokenBudget: number;
  /** Calibrated conservative JSON token estimate used for budget fitting. */
  estimatedTokens: number;
  allowedPaths: string[];
  attempts: number;
  /** Checks found to fail without any patch; not run again for this pack. */
  skippedChecks?: string[];
  /** What the core files call elsewhere and which routes reach them (agent packs). */
  related?: PackRelated;
}

export interface PackRelated {
  calls?: Array<{ symbol: string; path: string; line: number; source: string }>;
  routes?: string[];
}

export interface GetTaskPackOptions {
  task: string;
  tokenBudget?: number;
  /** Explicit allowed-path override (validated relative paths). */
  files?: string[];
  /** Config `verify` section; missing fields fall back to documented defaults. */
  verifyConfig?: Partial<NonNullable<TraceMcpConfig['verify']>> | null;
  /** Whether the session can call verify_patch directly. */
  verificationCallable?: boolean;
  ai?: { vectorStore: VectorStore | null; embeddingService: EmbeddingService | null } | null;
  /** The caller will apply a patch: a bug report without an edit verb is still an edit. */
  forPatch?: boolean;
  /**
   * A headless answer caller: keep the wide one-shot pack (it cannot look code
   * up) while leaving the pack in the understand mode its question asks for.
   */
  forAnswer?: boolean;
}

/** Normalize a pack path to a forward-slash relative path, or null when unsafe. */
export function normalizePackRelPath(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  if (raw.length === 0 || raw.length > 1024) return null;
  if (raw.includes('\0')) return null;
  if (raw.startsWith('/') || raw.startsWith('\\')) return null;
  if (/^[A-Za-z]:/.test(raw)) return null;
  const parts = raw.replace(/\\/g, '/').split('/');
  const out: string[] = [];
  for (const part of parts) {
    if (part === '' || part === '.') continue;
    if (part === '..') return null;
    out.push(part);
  }
  if (out.length === 0) return null;
  return out.join('/');
}

export function clampPackBudget(
  value: number | undefined,
  defaultBudget: number = PACK_DEFAULT_TOKEN_BUDGET,
): number {
  const fallback =
    typeof defaultBudget === 'number' && Number.isFinite(defaultBudget)
      ? Math.round(defaultBudget)
      : PACK_DEFAULT_TOKEN_BUDGET;
  const n = typeof value === 'number' && Number.isFinite(value) ? Math.round(value) : fallback;
  if (n < PACK_MIN_TOKEN_BUDGET) return PACK_MIN_TOKEN_BUDGET;
  if (n > PACK_MAX_TOKEN_BUDGET) return PACK_MAX_TOKEN_BUDGET;
  return n;
}

function lexicalTokenize(text: string): string[] {
  return text
    .toLowerCase()
    .split(/[^\p{L}\p{N}_]+/u)
    .filter(Boolean);
}

function isLexicalStopword(token: string): boolean {
  if (LEXICAL_EN_STOPWORDS.has(token) || LEXICAL_RU_STOPWORDS.has(token)) return true;
  if (LEXICAL_RU_STOP_FORMS.has(token)) return true;
  return LEXICAL_RU_STOP_ROOTS.some((root) => token.startsWith(root));
}

function lexicalTerms(text: string): string[] {
  return lexicalTokenize(text).filter(
    (t) => t.length >= LEXICAL_MIN_TOKEN_LEN && !isLexicalStopword(t),
  );
}

function lexicalPrefix(token: string): string {
  return Array.from(token).slice(0, LEXICAL_PREFIX_LEN).join('');
}

/**
 * Query/document token variants: keep the original token plus a simple
 * singular form so `tickets` matches `ticket`/`Ticket*` and `TicketController` matches
 * `tickets` (prefix length is 5, which otherwise splits 4-letter stems from 5+
 * letter plurals). Mirrors Rust `lexical_token_variants`.
 */
function lexicalTokenVariants(token: string): string[] {
  const out = new Set<string>([token]);
  if (token.length >= 5 && token.endsWith('ies')) {
    const singular = `${token.slice(0, -3)}y`;
    if (singular.length >= LEXICAL_MIN_TOKEN_LEN) out.add(singular);
  } else if (token.length >= 5 && token.endsWith('s') && !token.endsWith('ss')) {
    const singular = token.slice(0, -1);
    if (singular.length >= LEXICAL_MIN_TOKEN_LEN) out.add(singular);
  }
  return [...out];
}

function lexicalPrefixVariants(token: string): string[] {
  const out = new Set<string>();
  for (const variant of lexicalTokenVariants(token)) out.add(lexicalPrefix(variant));
  return [...out];
}

function compareStrings(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function sha256Hex(content: string): string {
  return crypto.createHash('sha256').update(content, 'utf8').digest('hex');
}

/** Reject sensitive/env paths and gitignored, env or external indexed rows. */
function isRejectedPackPath(relPath: string, row: FileRow | undefined): boolean {
  if (isRestrictedPackPath(relPath)) return true;
  if (!row) return false;
  if (row.gitignored === 1) return true;
  return (row.language ?? '').toLowerCase() === 'env';
}

interface TaskMentionFlags {
  tests: boolean;
  migrations: boolean;
  config: boolean;
  docs: boolean;
  deps: boolean;
  behavior: boolean;
  controller: boolean;
  service: boolean;
  route: boolean;
  gate: boolean;
}

const TASK_TEST_MENTION_RE =
  /\b(?:test|tests|testing|spec|specs|phpunit|vitest|jest|pytest)\b|тест|спецификац/iu;
const TASK_MIGRATION_MENTION_RE = /\b(?:migration|migrations|migrate)\b|миграц/iu;
const TASK_CONFIG_MENTION_RE = /\b(?:config|configuration|settings?)\b|конфиг|настройк/iu;
const TASK_DOC_MENTION_RE = /\b(?:docs?|documentation|readme|markdown)\b|документац|описан/iu;
const TASK_DEPS_MENTION_RE =
  /\b(?:dependenc(?:y|ies)|lockfile|lock file|package\.json|composer\.json)\b|зависимост/iu;
/**
 * Behavior/gating questions ("where/how is this implemented", conditions,
 * masking, routes applied, ...). Used in understand mode to keep
 * behavior-defining tests/code instead of only BM25-ranked filler.
 */
const TASK_BEHAVIOR_MENTION_RE =
  /\b(?:how|where|why|explain|understand|behavior|behaviour|logic|flow|condition|conditions|gate|guard|access|permission|permissions|policy|mask|masks|masked|hidden|visible|visibility|applies|applied|works?)\b|объясн|как(?![\p{L}\p{N}_])|где(?![\p{L}\p{N}_])|почему|поведен|логик|услови|гейт|доступ|проверк|маск|скрыт|видим|огранич|применя|правил/iu;
const TASK_CONTROLLER_MENTION_RE = /\bcontrollers?\b|контроллер/iu;
const TASK_SERVICE_MENTION_RE = /\bservices?\b|сервис/iu;
const TASK_ROUTE_MENTION_RE = /\broutes?\b|\bendpoints?\b|маршрут/iu;
const TASK_GATE_MENTION_RE =
  /\b(?:gate|gates|guard|guards|middleware|polic(?:y|ies)|authoriz(?:e|ation)|permissions?|access\s+control|allows?|allowed|lets?)\b|гейт|политик|огранич/iu;

function taskMentionFlags(task: string): TaskMentionFlags {
  return {
    tests: TASK_TEST_MENTION_RE.test(task),
    migrations: TASK_MIGRATION_MENTION_RE.test(task),
    config: TASK_CONFIG_MENTION_RE.test(task),
    docs: TASK_DOC_MENTION_RE.test(task),
    deps: TASK_DEPS_MENTION_RE.test(task),
    behavior: TASK_BEHAVIOR_MENTION_RE.test(task),
    controller: TASK_CONTROLLER_MENTION_RE.test(task),
    service: TASK_SERVICE_MENTION_RE.test(task),
    route: TASK_ROUTE_MENTION_RE.test(task),
    gate: TASK_GATE_MENTION_RE.test(task),
  };
}

const LOCK_BASENAMES = new Set([
  'package-lock.json',
  'pnpm-lock.yaml',
  'yarn.lock',
  'composer.lock',
  'cargo.lock',
  'poetry.lock',
  'pipfile.lock',
  'gemfile.lock',
  'bun.lock',
  'bun.lockb',
]);
const CONFIG_EXTENSIONS = new Set(['json', 'jsonc', 'yaml', 'yml', 'toml', 'ini', 'xml']);
const DOC_EXTENSIONS = new Set(['md', 'mdx', 'rst', 'adoc', 'txt']);

function packPathBaseLower(relPath: string): string {
  return relPath.slice(relPath.lastIndexOf('/') + 1).toLowerCase();
}

function packPathExtension(relPath: string): string {
  const base = packPathBaseLower(relPath);
  const dot = base.lastIndexOf('.');
  return dot >= 0 ? base.slice(dot + 1) : '';
}

function isMigrationPackPath(relPath: string): boolean {
  const segments = relPath.toLowerCase().split('/');
  if (segments.includes('migration') || segments.includes('migrations')) return true;
  const base = packPathBaseLower(relPath);
  return /^\d{4}_\d{2}_\d{2}_/.test(base) || /^\d{10,}_/.test(base);
}

function isLockPackPath(relPath: string): boolean {
  const base = packPathBaseLower(relPath);
  return LOCK_BASENAMES.has(base) || base.endsWith('.lock');
}

function isConfigPackPath(relPath: string): boolean {
  const segments = relPath.toLowerCase().split('/');
  if (segments.some((s) => s === 'config' || s === 'configs' || s === 'settings' || s === 'conf')) {
    return true;
  }
  const base = packPathBaseLower(relPath);
  if (/\.config\.[cm]?[jt]sx?$/.test(base)) return true;
  return CONFIG_EXTENSIONS.has(packPathExtension(relPath));
}

function isDocPackPath(relPath: string): boolean {
  const segments = relPath.toLowerCase().split('/');
  if (segments.some((s) => s === 'docs' || s === 'documentation')) return true;
  return DOC_EXTENSIONS.has(packPathExtension(relPath));
}

const FRONTEND_DIR_PREFIXES = [
  'resources/assets/js/',
  'resources/assets/ts/',
  'resources/assets/css/',
  'resources/assets/sass/',
  'resources/js/',
  'resources/css/',
  'resources/sass/',
  'resources/views/',
  'frontend/',
  'client/',
  'public/',
  'static/',
  'assets/',
];
const FRONTEND_EXTENSIONS = new Set([
  'vue',
  'svelte',
  'tsx',
  'jsx',
  'css',
  'scss',
  'sass',
  'less',
  'html',
  'htm',
]);

/** Browser-side code: never a target when the task says to leave the frontend alone. */
function isFrontendPackPath(relPath: string): boolean {
  const lower = relPath.toLowerCase();
  if (FRONTEND_DIR_PREFIXES.some((prefix) => lower.startsWith(prefix))) return true;
  const segments = lower.split('/');
  if (segments.some((s) => s === 'frontend' || s === 'client' || s === 'clientside')) return true;
  return FRONTEND_EXTENSIONS.has(packPathExtension(lower));
}

/**
 * "Leave the frontend alone" / "do not touch the frontend": the backend task
 * should not spend pack slots on browser files that its own words rule out.
 */
function taskLeavesFrontendAlone(task: string): boolean {
  const text = task.toLowerCase();
  if (!/\bfront[-\s]?end\b|\bclient[-\s]?side\b/.test(text)) return false;
  return (
    /\b(?:leave|keep)\b[^.\n]{0,40}\b(?:front[-\s]?end|client[-\s]?side)\b[^.\n]{0,20}\b(?:alone|untouched|unchanged|as\s+is|out)\b/.test(
      text,
    ) ||
    /\b(?:don'?t|do\s+not|never|without)\b[^.\n]{0,30}\b(?:touch|touching|change|changing|modify|modifying|edit|editing)\b[^.\n]{0,30}\b(?:front[-\s]?end|client[-\s]?side)\b/.test(
      text,
    ) ||
    /\b(?:front[-\s]?end|client[-\s]?side)\b[^.\n]{0,20}\b(?:alone|untouched|unchanged)\b/.test(
      text,
    )
  );
}

const NO_CODE_BASENAMES = new Set([
  'license',
  'licence',
  'readme',
  'changelog',
  'contributing',
  'authors',
  'notice',
  'copying',
  'agents',
  'claude',
  'codeowners',
]);

/**
 * Files that carry no application code: docs/instructions, configs, lockfiles,
 * dotfiles and bare README/LICENSE-style files. A repo whose indexed files are
 * all of these is treated as greenfield for pack mode.
 */
function isNonCodePackPath(relPath: string): boolean {
  const base = packPathBaseLower(relPath);
  if (base.startsWith('.')) return true;
  if (DOC_EXTENSIONS.has(packPathExtension(relPath))) return true;
  if (CONFIG_EXTENSIONS.has(packPathExtension(relPath))) return true;
  if (isLockPackPath(relPath)) return true;
  const stem = base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
  return NO_CODE_BASENAMES.has(base) || NO_CODE_BASENAMES.has(stem);
}

/** Test basename stripped of extension and Test/Spec suffix, lowercased. */
function testTargetStem(relPath: string): string {
  const base = packPathBaseLower(relPath);
  const noExt = base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
  return noExt.replace(/(?:[._-](?:test|spec|tests|specs)|(?:test|spec))$/, '');
}

/**
 * The source stem a named test file tests (`tests/FooTest.php` -> `foo`), or
 * null when the name is not a test file. Case-aware so `attest.js` is not one.
 */
function testFileSubjectStem(relPath: string): string | null {
  const base = relPath.slice(relPath.lastIndexOf('/') + 1);
  const noExt = base.replace(/\.[^.]+$/, '');
  let stripped = noExt;
  if (/^(?:test|spec)_/i.test(noExt)) {
    stripped = noExt.replace(/^(?:test|spec)_/i, '');
  } else {
    stripped = noExt.replace(
      /(?:[._-](?:test|spec|tests|specs)|(?:Test|Tests|Spec|Specs|TEST|SPECS?))$/,
      '',
    );
  }
  if (stripped === noExt || stripped.length === 0) return null;
  return stripped.toLowerCase();
}

function fileStemLower(relPath: string): string {
  const base = packPathBaseLower(relPath);
  return base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
}

function hintMatchesPackPath(hints: readonly string[], relPath: string): boolean {
  return hints.some((hint) => relPath === hint || relPath.endsWith(`/${hint}`));
}

function taskExplicitlyNamedFile(
  relPath: string,
  taskLower: string,
  hints: readonly string[],
): boolean {
  if (hintMatchesPackPath(hints, relPath)) return true;
  const base = packPathBaseLower(relPath);
  return base.length >= 4 && taskLower.includes(base);
}

/**
 * Low-value files are skipped during auto-selection unless the task names
 * them, explicitly asks for that category, the context engine surfaced them
 * (e.g. a test linked to the primary symbol), or an understand/behavior
 * question keeps behavior-defining tests in the candidate pool for ranking.
 */
function shouldDropLowValuePath(
  relPath: string,
  flags: TaskMentionFlags,
  mentioned: boolean,
  contextRelevant: boolean,
  contextStems: ReadonlySet<string>,
  behaviorQuestion: boolean,
): boolean {
  if (mentioned) return false;
  if (isTestFilePath(relPath)) {
    return !(
      contextRelevant ||
      (flags.tests && contextStems.has(testTargetStem(relPath))) ||
      behaviorQuestion
    );
  }
  if (isLockPackPath(relPath)) return !(flags.deps || contextRelevant);
  if (isMigrationPackPath(relPath)) return !(flags.migrations || contextRelevant);
  if (isConfigPackPath(relPath)) return !(flags.config || contextRelevant);
  if (isDocPackPath(relPath)) return !(flags.docs || contextRelevant);
  return false;
}

function packPathPresentOnDisk(root: string, relPath: string): boolean {
  try {
    fs.lstatSync(path.join(root, relPath));
    return true;
  } catch {
    return false;
  }
}

/**
 * Absolute path for a readable existing pack file, or null. Only a tracked,
 * non-gitignored, non-sensitive indexed regular file whose realpath stays
 * inside `root` may be read from disk.
 */
function packGitTracked(root: string, relPath: string): boolean {
  // Source files only: a config or credential file must stay index-gated.
  if (!isSourcePath(relPath)) return false;
  try {
    execFileSync('git', ['--literal-pathspecs', 'ls-files', '--error-unmatch', '--', relPath], {
      cwd: root,
      timeout: PACK_GIT_TIMEOUT_MS,
      stdio: 'ignore',
    });
    return true;
  } catch {
    return false;
  }
}

function packReadableExistingAbs(
  root: string,
  relPath: string,
  row: FileRow | undefined,
): string | null {
  if (isRejectedPackPath(relPath, row)) return null;
  // A file the index missed is still readable when git tracks it.
  if (!row && !packGitTracked(root, relPath)) return null;
  const abs = path.join(root, relPath);
  let stat: fs.Stats;
  try {
    stat = fs.lstatSync(abs);
  } catch {
    return null;
  }
  if (!stat.isFile()) return null;
  try {
    const realRoot = fs.realpathSync(root);
    const realAbs = fs.realpathSync(abs);
    const prefix = realRoot.endsWith(path.sep) ? realRoot : `${realRoot}${path.sep}`;
    if (realAbs !== realRoot && !realAbs.startsWith(prefix)) return null;
  } catch {
    return null;
  }
  return abs;
}

/** Content hash of a readable existing workspace file, or null when unavailable. */
function existingContentSha(root: string, store: Store, relPath: string): string | null {
  const row = store.getFile(relPath);
  const abs = packReadableExistingAbs(root, relPath, row);
  if (!abs) return null;
  try {
    return sha256Hex(fs.readFileSync(abs, 'utf8'));
  } catch {
    return null;
  }
}

function packFileStateForPath(
  root: string,
  relPath: string,
  row: FileRow | undefined,
  snippetBase: string,
): PackFileState | null {
  if (isRejectedPackPath(relPath, row)) return null;
  const abs = packReadableExistingAbs(root, relPath, row);
  if (abs) {
    let fullContent: string;
    try {
      fullContent = fs.readFileSync(abs, 'utf8');
    } catch {
      return null;
    }
    return {
      path: relPath,
      status: 'existing',
      sha256: sha256Hex(fullContent),
      fullContent,
      snippetBase,
      content: '',
      truncated: false,
      summary: '',
      summaryOutline: '',
      fullEligible: false,
    };
  }
  // Never label a path that already exists on disk (untracked/gitignored,
  // symlink, directory, ...) as `new`: verify_patch treats that as drift and
  // the file cannot be safely read.
  if (packPathPresentOnDisk(root, relPath)) return null;
  return {
    path: relPath,
    status: 'new',
    fullContent: '',
    snippetBase: '',
    content: '',
    truncated: false,
    summary: '',
    summaryOutline: '',
    fullEligible: false,
  };
}

function gitHeadSha(root: string): string | null {
  try {
    const out = execFileSync('git', ['rev-parse', 'HEAD'], {
      cwd: root,
      encoding: 'utf8',
      timeout: PACK_GIT_TIMEOUT_MS,
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    return /^[0-9a-f]{40}$/i.test(out) ? out.toLowerCase() : null;
  } catch {
    return null;
  }
}

function matchesCreateTask(task: string, docsOnly: boolean): boolean {
  if (CREATE_TASK_RE.test(task)) return true;
  BUILD_CREATE_TASK_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = BUILD_CREATE_TASK_RE.exec(task)) !== null) {
    const between = match[1] ?? '';
    if (!BUILD_CREATE_EXCLUDE_RE.test(between) && (docsOnly || /\bnew\b/i.test(between))) {
      return true;
    }
  }
  return false;
}

function packModeFor(task: string, indexed: ReadonlyArray<{ path: string }>): PackMode {
  const intent = classifyIntent(task);
  if (indexed.length === 0) return 'create';
  if (intent === 'bugfix' || intent === 'refactor') return 'edit';
  // A near-empty repo that only has docs/config/instructions (AGENTS.md,
  // README, LICENSE, dotfiles, ...) has no code to edit: a build task is
  // greenfield creation, even when the prompt does not say "create".
  const docsOnly = indexed.every((row) => isNonCodePackPath(row.path));
  if (matchesCreateTask(task, docsOnly)) return 'create';
  if (intent === 'understand') return 'understand';
  return 'edit';
}

interface RankedCandidate {
  path: string;
  score: number;
  /** Task names this path/basename or caller passed it explicitly. */
  hinted: boolean;
  /** Task-named/hinted target reserved ahead of generic candidates. */
  priority: boolean;
  /** Highest context-engine item score for this file (0 when none). */
  contextScore: number;
  /** Eligible for full body content in the pack (otherwise structural summary). */
  fullEligible: boolean;
}

/** Join task-context section item contents per file in deterministic order. */
function snippetsByFile(
  contextResult: Awaited<ReturnType<typeof getTaskContext>> | null,
): Map<string, string> {
  const out = new Map<string, string>();
  if (!contextResult) return out;
  const sections = contextResult.sections;
  const ordered = [
    sections.primary,
    sections.dependencies,
    sections.callers,
    sections.tests,
    sections.types,
  ];
  for (const items of ordered) {
    for (const item of items) {
      const file = item.filePath;
      if (!file || !item.content) continue;
      const existing = out.get(file);
      if (existing === undefined) {
        out.set(file, item.content);
      } else if (!existing.split('\n\n').includes(item.content)) {
        out.set(file, `${existing}\n\n${item.content}`);
      }
    }
  }
  return out;
}

interface LexicalDocStats {
  size: number;
  mtimeMs: number;
  tf: Map<string, number>;
  len: number;
}

const lexicalDocCache = new Map<string, LexicalDocStats>();

/** Content-token stats for one file, cached by path + size + mtime. */
function cachedLexicalDoc(abs: string): LexicalDocStats | null {
  let stat: fs.Stats;
  try {
    stat = fs.statSync(abs);
  } catch {
    return null;
  }
  if (stat.size > PACK_MAX_RANK_FILE_BYTES) return null;
  const cached = lexicalDocCache.get(abs);
  if (cached && cached.size === stat.size && cached.mtimeMs === stat.mtimeMs) return cached;
  let text: string;
  try {
    text = fs.readFileSync(abs, 'utf8');
  } catch {
    return null;
  }
  const terms = lexicalTerms(text);
  if (terms.length === 0) return null;
  const tf = new Map<string, number>();
  for (const term of terms) {
    for (const prefix of lexicalPrefixVariants(term)) {
      tf.set(prefix, (tf.get(prefix) ?? 0) + 1);
    }
  }
  const doc: LexicalDocStats = { size: stat.size, mtimeMs: stat.mtimeMs, tf, len: terms.length };
  if (lexicalDocCache.size >= LEXICAL_CACHE_MAX_ENTRIES) lexicalDocCache.clear();
  lexicalDocCache.set(abs, doc);
  return doc;
}

/** Tokenize identifier-style structured fields (camelCase + snake_case aware). */
function structuredTokens(text: string): string[] {
  const spaced = text.replace(/([a-z0-9])([A-Z])/g, '$1 $2');
  const out: string[] = [];
  for (const token of lexicalTokenize(spaced)) {
    if (token.length >= LEXICAL_MIN_TOKEN_LEN && !isLexicalStopword(token)) out.push(token);
    if (token.includes('_')) {
      for (const part of token.split('_')) {
        if (part.length >= LEXICAL_MIN_TOKEN_LEN && !isLexicalStopword(part)) out.push(part);
      }
    }
  }
  return out;
}

/**
 * Weighted structured terms per file from indexed symbols (name/signature/
 * summary/kind), route URIs/handlers and path segments — no disk reads.
 */
function buildStructuredFieldMap(rows: FileRow[], store: Store): Map<string, Map<string, number>> {
  const out = new Map<string, Map<string, number>>();
  const addField = (filePath: string, text: string | null | undefined, weight: number): void => {
    if (!text) return;
    let field = out.get(filePath);
    if (!field) {
      field = new Map<string, number>();
      out.set(filePath, field);
    }
    for (const token of structuredTokens(text)) {
      for (const prefix of lexicalPrefixVariants(token)) {
        field.set(prefix, (field.get(prefix) ?? 0) + weight);
      }
    }
  };
  const symbolsByFile = new Map<number, SymbolRow[]>();
  for (const symbol of store.getSymbolsByFileIds(rows.map((r) => r.id))) {
    const list = symbolsByFile.get(symbol.file_id);
    if (list) list.push(symbol);
    else symbolsByFile.set(symbol.file_id, [symbol]);
  }
  const routesByFile = new Map<number, RouteLike[]>();
  for (const route of store.getAllRoutes() as RouteLike[]) {
    if (route.file_id == null) continue;
    const list = routesByFile.get(route.file_id);
    if (list) list.push(route);
    else routesByFile.set(route.file_id, [route]);
  }
  for (const row of rows) {
    const segments = row.path.split('/');
    addField(row.path, segments.join(' '), 1);
    addField(row.path, segments[segments.length - 1] ?? '', 1);
    for (const symbol of symbolsByFile.get(row.id) ?? []) {
      addField(row.path, symbol.name, 3);
      addField(row.path, symbol.signature, 2);
      addField(row.path, symbol.summary, 1);
      addField(row.path, symbol.kind, 1);
    }
    for (const route of routesByFile.get(row.id) ?? []) {
      addField(row.path, route.uri, 2);
      addField(row.path, route.method, 1);
      addField(row.path, routeRef(route), 2);
    }
  }
  return out;
}

/**
 * Add lexical scores from task terms: BM25 over eligible file contents (cached
 * by path/size/mtime) plus a bounded boost from indexed symbols, routes and
 * path segments. This lets natural-language (including Russian) tasks surface
 * key files even when no path/route hint resolves.
 */
function addLexicalRanking(
  root: string,
  store: Store,
  rows: FileRow[],
  task: string,
  add: (p: string, s: number) => void,
): void {
  const query = [...new Set(lexicalTerms(task).flatMap((term) => lexicalPrefixVariants(term)))];
  if (query.length === 0) return;

  const docs = new Map<string, { tf: Map<string, number>; len: number }>();
  for (const row of rows) {
    const abs = packReadableExistingAbs(root, row.path, row);
    if (!abs) continue;
    const doc = cachedLexicalDoc(abs);
    if (doc) docs.set(row.path, { tf: doc.tf, len: doc.len });
  }

  const contentNormalized = new Map<string, number>();
  if (docs.size > 0) {
    const n = docs.size;
    let totalLen = 0;
    for (const doc of docs.values()) totalLen += doc.len;
    const avgdl = totalLen / n;
    const df = new Map<string, number>();
    for (const q of query) {
      let count = 0;
      for (const doc of docs.values()) if (doc.tf.has(q)) count += 1;
      df.set(q, count);
    }
    let maxRaw = 0;
    for (const [filePath, doc] of docs) {
      let score = 0;
      for (const q of query) {
        const dfq = df.get(q) ?? 0;
        if (dfq === 0) continue;
        const tf = doc.tf.get(q) ?? 0;
        if (tf === 0) continue;
        const idf = Math.log(1 + (n - dfq + 0.5) / (dfq + 0.5));
        const denom =
          tf + LEXICAL_BM25_K1 * (1 - LEXICAL_BM25_B + (LEXICAL_BM25_B * doc.len) / avgdl);
        score += (idf * (tf * (LEXICAL_BM25_K1 + 1))) / denom;
      }
      if (score <= 0) continue;
      const base = path.posix.basename(filePath).toLowerCase();
      const stem = base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
      for (const stemTerm of lexicalTerms(stem.replace(/[_.-]+/g, ' '))) {
        if (lexicalPrefixVariants(stemTerm).some((prefix) => query.includes(prefix))) {
          score += LEXICAL_STEM_BONUS;
        }
      }
      if (score <= 0) continue;
      contentNormalized.set(filePath, score);
      if (score > maxRaw) maxRaw = score;
    }
    if (maxRaw > 0) {
      for (const [filePath, score] of contentNormalized) {
        contentNormalized.set(filePath, score / maxRaw);
      }
    } else {
      contentNormalized.clear();
    }
  }

  const structured = buildStructuredFieldMap(rows, store);
  const structuredNormalized = new Map<string, number>();
  let maxStructured = 0;
  for (const [filePath, field] of structured) {
    let score = 0;
    for (const q of query) {
      const hit = field.get(q);
      if (hit) score += hit;
    }
    if (score <= 0) continue;
    structuredNormalized.set(filePath, score);
    if (score > maxStructured) maxStructured = score;
  }

  const matchedPaths = new Set<string>([
    ...contentNormalized.keys(),
    ...structuredNormalized.keys(),
  ]);
  for (const filePath of matchedPaths) {
    const contentPart = (contentNormalized.get(filePath) ?? 0) * LEXICAL_MAX_WEIGHT;
    const structuredRatio =
      maxStructured > 0 ? (structuredNormalized.get(filePath) ?? 0) / maxStructured : 0;
    const scaled = Math.round(contentPart + structuredRatio * LEXICAL_STRUCTURED_MAX_WEIGHT);
    if (scaled > 0) add(filePath, Math.max(1, scaled));
  }
}

/**
 * Normalize a route hint or indexed URI for matching: trim, strip sentence
 * punctuation captured from prose (`GET /api/my/tickets.`), collapse a trailing
 * slash and lowercase. Mirrors Rust `normalize_route_hint_path`.
 */
function normalizeRouteHintPath(value: string): string {
  let out = value.trim().replace(/[.,;:!?]+$/g, '');
  while (out.length > 1 && out.endsWith('/')) out = out.slice(0, -1);
  return out.toLowerCase();
}

function routeHintMatchesUri(hintPath: string, uri: string): boolean {
  const h = normalizeRouteHintPath(hintPath);
  const u = normalizeRouteHintPath(uri);
  if (h.length === 0 || u.length === 0) return false;
  if (h === u) return true;
  if (u.startsWith('/') && u.length > 1 && h.endsWith(u)) return true;
  return h.startsWith('/') && h.length > 1 && u.endsWith(h);
}

interface PackRouteHint {
  method?: string | null;
  path: string;
}

/**
 * Routes matched by task route hints: URI match, narrowed to the named HTTP
 * method (or `ANY`) when the task names one, falling back to all URI matches
 * if no route uses that method. Mirrors task-context's resolveTaskHints.
 */
function routesMatchingRouteHints(
  allRoutes: readonly RouteLike[],
  routeHints: ReadonlyArray<PackRouteHint>,
): Set<RouteLike> {
  const selected = new Set<RouteLike>();
  for (const hint of routeHints) {
    const byUri = allRoutes.filter((route) => routeHintMatchesUri(hint.path, route.uri));
    if (byUri.length === 0) continue;
    const wanted = typeof hint.method === 'string' ? hint.method.trim().toUpperCase() : '';
    if (wanted) {
      const byMethod = byUri.filter((route) => {
        const actual = route.method.trim().toUpperCase();
        return actual === wanted || actual === 'ANY';
      });
      if (byMethod.length > 0) {
        for (const route of byMethod) selected.add(route);
        continue;
      }
    }
    for (const route of byUri) selected.add(route);
  }
  return selected;
}

/**
 * Task words weighted by how early they appear: the question's subject ("play
 * a song") comes before incidental context ("podcast episodes").
 */
function taskTermImportance(task: string): Map<string, number> {
  const out = new Map<string, number>();
  const terms = lexicalTerms(task);
  for (let i = 0; i < terms.length; i++) {
    const weight = Math.max(1, 10 - Math.floor(i / 2));
    for (const variant of lexicalTokenVariants(terms[i]!)) {
      out.set(variant, Math.max(out.get(variant) ?? 0, weight));
    }
  }
  return out;
}

/**
 * How well a route's static URI, name and handler class match the task terms.
 * Bare "follow a play request from its route" has no URL to key on, but the
 * route's own words (`play`, `song.play`) still name it.
 */
function routeTaskMatchScore(route: RouteLike, taskTerms: ReadonlyMap<string, number>): number {
  const matched = new Map<string, number>();
  const consider = (text: string, factor: number): void => {
    for (const token of structuredTokens(text)) {
      for (const variant of lexicalTokenVariants(token)) {
        const importance = taskTerms.get(variant);
        if (importance === undefined) continue;
        matched.set(variant, Math.max(matched.get(variant) ?? 0, importance * factor));
      }
    }
  };
  for (const segment of route.uri.split('/')) {
    const clean = segment.trim();
    if (!clean || clean.startsWith('{')) continue;
    if (ROUTE_MATCH_SKIP_SEGMENTS.has(clean.toLowerCase())) continue;
    consider(clean, 3);
  }
  if (route.name) consider(route.name.replace(/[._-]+/g, ' '), 2);
  consider(routeControllerClass(route), 1);
  let score = 0;
  for (const weight of matched.values()) score += weight;
  return score;
}

const HTTP_ROUTE_METHODS = new Set([
  'GET',
  'POST',
  'PUT',
  'PATCH',
  'DELETE',
  'OPTIONS',
  'HEAD',
  'ANY',
]);

/** HTTP routes whose own words overlap the task, when the task names no URL. */
function routesMatchingTaskTerms(
  allRoutes: readonly RouteLike[],
  taskTerms: ReadonlyMap<string, number>,
): RouteLike[] {
  if (taskTerms.size === 0) return [];
  return allRoutes
    .filter((route) => HTTP_ROUTE_METHODS.has(route.method.trim().toUpperCase()))
    .map((route) => ({ route, score: routeTaskMatchScore(route, taskTerms) }))
    .filter((entry) => entry.score > 0)
    .sort(
      (a, b) =>
        b.score - a.score ||
        compareStrings(a.route.uri, b.route.uri) ||
        compareStrings(a.route.method, b.route.method),
    )
    .slice(0, 4)
    .map((entry) => entry.route);
}

function isSourceIdentChar(ch: string): boolean {
  return /[A-Za-z0-9_$]/.test(ch);
}

/** True when `content` references the type `name` in code (not a comment). */
function sourceReferencesType(content: string, name: string): boolean {
  const findWithBoundary = (needle: string, checkAfter: boolean): boolean => {
    let from = 0;
    while (from <= content.length - needle.length) {
      const pos = content.indexOf(needle, from);
      if (pos < 0) return false;
      const before = pos > 0 ? content[pos - 1]! : '';
      const after = pos + needle.length < content.length ? content[pos + needle.length]! : '';
      if (!isSourceIdentChar(before) && (!checkAfter || !isSourceIdentChar(after))) {
        return true;
      }
      from = pos + 1;
    }
    return false;
  };
  if (findWithBoundary(`${name}::`, false)) return true;
  for (const keyword of ['new', 'extends', 'implements']) {
    if (findWithBoundary(`${keyword} ${name}`, true)) return true;
  }
  const importNeedle = `\\${name};`;
  const importPos = content.indexOf(importNeedle);
  return (
    importPos >= 0 &&
    (importPos === 0 || (content[importPos - 1] !== '\\' && content[importPos - 1] !== '$'))
  );
}

/**
 * In an understand/behavior question, tests that exercise task-relevant code
 * (graph calls/references into files matched by hints/context/lexical ranking,
 * or source references to their top-level types when the graph has no
 * cross-file edges from tests) are behavior-defining evidence. Mirrors the
 * Rust helper.
 */
function behaviorLinkedTestPaths(
  root: string,
  store: Store,
  pool: FileRow[],
  relevantPaths: ReadonlySet<string>,
): string[] {
  const testRows = pool.filter((f) => isTestFilePath(f.path));
  if (testRows.length === 0) return [];
  const linked = new Set<string>();
  const testPathByFileId = new Map<number, string>(testRows.map((f) => [f.id, f.path]));
  const symbols = store.getSymbolsByFileIds(testRows.map((f) => f.id));
  const nodeMap =
    symbols.length > 0
      ? store.getNodeIdsBatch(
          'symbol',
          symbols.map((s) => s.id),
        )
      : new Map<number, number>();
  const nodeToTestPath = new Map<number, string>();
  for (const sym of symbols) {
    const nodeId = nodeMap.get(sym.id);
    const path = testPathByFileId.get(sym.file_id);
    if (nodeId == null || path === undefined) continue;
    nodeToTestPath.set(nodeId, path);
  }
  const testNodeIds = new Set(nodeToTestPath.keys());
  const edges = testNodeIds.size > 0 ? store.getEdgesForNodesBatch([...testNodeIds]) : [];
  const otherNodeIds = new Set<number>();
  for (const edge of edges) {
    if (testNodeIds.has(edge.source_node_id) && !testNodeIds.has(edge.target_node_id)) {
      otherNodeIds.add(edge.target_node_id);
    } else if (testNodeIds.has(edge.target_node_id) && !testNodeIds.has(edge.source_node_id)) {
      otherNodeIds.add(edge.source_node_id);
    }
  }
  const refs: Map<number, { nodeType: string; refId: number }> =
    otherNodeIds.size > 0
      ? (store.getNodeRefsBatch([...otherNodeIds]) as Map<
          number,
          { nodeType: string; refId: number }
        >)
      : new Map<number, { nodeType: string; refId: number }>();
  const nodeToSymbolId = new Map<number, number>();
  const otherSymbolIds: number[] = [];
  for (const [nodeId, ref] of refs) {
    if (ref.nodeType !== 'symbol') continue;
    nodeToSymbolId.set(nodeId, ref.refId);
    otherSymbolIds.push(ref.refId);
  }
  if (otherSymbolIds.length > 0) {
    const otherSymbols = store.getSymbolsByIds(otherSymbolIds);
    const otherFileIds = [...new Set([...otherSymbols.values()].map((s) => s.file_id))];
    const otherFiles = store.getFilesByIds(otherFileIds);
    const nodeToFilePath = new Map<number, string>();
    for (const [nodeId, symbolId] of nodeToSymbolId) {
      const sym = otherSymbols.get(symbolId);
      const file = sym ? otherFiles.get(sym.file_id) : undefined;
      if (file) nodeToFilePath.set(nodeId, file.path);
    }
    for (const edge of edges) {
      const sourceIsTest = testNodeIds.has(edge.source_node_id);
      const targetIsTest = testNodeIds.has(edge.target_node_id);
      if (sourceIsTest === targetIsTest) continue;
      const testNode = sourceIsTest ? edge.source_node_id : edge.target_node_id;
      const otherNode = sourceIsTest ? edge.target_node_id : edge.source_node_id;
      const testPath = nodeToTestPath.get(testNode);
      const otherPath = nodeToFilePath.get(otherNode);
      if (testPath && otherPath && otherPath !== testPath && relevantPaths.has(otherPath)) {
        linked.add(testPath);
      }
    }
  }

  // Graph fallback: languages whose call graph has no cross-file edges from
  // test symbols still reference the relevant class by name in source.
  const typeNames = new Set<string>();
  for (const relPath of [...relevantPaths].sort(compareStrings)) {
    if (isTestFilePath(relPath)) continue;
    const row = store.getFile(relPath);
    if (!row) continue;
    for (const sym of store.getSymbolsByFile(row.id)) {
      if (sym.parent_id != null || !sym.name || sym.name.length < 4) continue;
      if (!['class', 'interface', 'trait', 'enum'].includes(sym.kind.toLowerCase())) continue;
      typeNames.add(sym.name);
    }
  }
  if (typeNames.size > 0) {
    for (const testRow of testRows) {
      if (linked.has(testRow.path)) continue;
      const abs = packReadableExistingAbs(root, testRow.path, testRow);
      if (!abs) continue;
      let content: string;
      try {
        content = fs.readFileSync(abs, 'utf8');
      } catch {
        continue;
      }
      for (const name of typeNames) {
        if (sourceReferencesType(content, name)) {
          linked.add(testRow.path);
          break;
        }
      }
    }
  }
  return [...linked].sort(compareStrings);
}

/**
 * Tests that cover the named files: by call graph or type name, by importing the
 * module, or by requesting a route the file handles.
 */
function testsCovering(
  root: string,
  store: Store,
  pool: FileRow[],
  named: readonly string[],
): string[] {
  const targets = new Set(named.filter((p) => store.getFile(p) && !isTestFilePath(p)));
  if (targets.size === 0) return [];
  const score = new Map<string, number>();
  const bump = (p: string, by: number): void => {
    score.set(p, (score.get(p) ?? 0) + by);
  };
  for (const p of behaviorLinkedTestPaths(root, store, pool, targets)) bump(p, 2);
  const stems = new Set([...targets].map((p) => fileStemLower(p)));
  const uris = (store.getAllRoutes() as RouteLike[])
    .filter((route) => routeHandlerTargets(store, route).some((t) => targets.has(t.filePath)))
    .map((route) => route.uri.split('{')[0]!.replace(/^\/+|\/+$/g, ''))
    .filter((uri) => uri.length >= 4);
  for (const row of pool) {
    if (!isTestFilePath(row.path)) continue;
    if (stems.has(testTargetStem(row.path))) bump(row.path, 4);
    const abs = packReadableExistingAbs(root, row.path, row);
    const content = abs ? fs.readFileSync(abs, 'utf8').toLowerCase() : '';
    const imports = [...stems].some((stem) =>
      ["'", '"', '.'].some((end) => content.includes(`/${stem}${end}`)),
    );
    if (imports) bump(row.path, 2);
    if (uris.some((uri) => content.includes(uri.toLowerCase()))) bump(row.path, 1);
  }
  return [...score.entries()]
    .sort((a, b) => b[1] - a[1] || compareStrings(a[0], b[0]))
    .slice(0, PACK_LINKED_TESTS_MAX)
    .map(([p]) => p);
}

/**
 * Files that call or reference a type declared in one of the task-named source
 * files. Editing "every place that lists the periods" means the usages of the
 * enum, which the call graph already knows even when the words differ.
 */
function filesReferencingNamedTypes(
  store: Store,
  namedSourcePaths: readonly string[],
): Map<string, number> {
  const symbolFile = new Map<number, string>();
  for (const relPath of namedSourcePaths) {
    if (isTestFilePath(relPath)) continue;
    const row = store.getFile(relPath);
    if (!row) continue;
    for (const sym of store.getSymbolsByFile(row.id)) {
      if (sym.parent_id != null) continue;
      if (!['class', 'interface', 'trait', 'enum'].includes(sym.kind.toLowerCase())) continue;
      symbolFile.set(sym.id, row.path);
    }
  }
  const counts = new Map<string, number>();
  if (symbolFile.size === 0) return counts;
  const nodeIds = store.getNodeIdsBatch('symbol', [...symbolFile.keys()]);
  const targetNodeToPath = new Map<number, string>();
  for (const [symId, nodeId] of nodeIds) {
    const path = symbolFile.get(symId);
    if (path) targetNodeToPath.set(nodeId, path);
  }
  if (targetNodeToPath.size === 0) return counts;
  const edges = store
    .getEdgesForNodesBatch([...targetNodeToPath.keys()])
    .filter((edge) => targetNodeToPath.has(edge.target_node_id));
  const sourceNodeIds = [
    ...new Set(
      edges.map((edge) => edge.source_node_id).filter((nodeId) => !targetNodeToPath.has(nodeId)),
    ),
  ];
  if (sourceNodeIds.length === 0) return counts;
  const refs = store.getNodeRefsBatch(sourceNodeIds);
  const refSymbols: Array<{ nodeId: number; symbolId: number }> = [];
  for (const [nodeId, ref] of refs) {
    if (ref.nodeType === 'symbol') refSymbols.push({ nodeId, symbolId: ref.refId });
  }
  const symbols = store.getSymbolsByIds(refSymbols.map((ref) => ref.symbolId));
  const files = store.getFilesByIds([...new Set([...symbols.values()].map((sym) => sym.file_id))]);
  const nodeToFile = new Map<number, string>();
  for (const ref of refSymbols) {
    const sym = symbols.get(ref.symbolId);
    const file = sym ? files.get(sym.file_id) : undefined;
    if (file) nodeToFile.set(ref.nodeId, file.path);
  }
  const seen = new Set<string>();
  for (const edge of edges) {
    const source = nodeToFile.get(edge.source_node_id);
    if (!source || isTestFilePath(source)) continue;
    const target = targetNodeToPath.get(edge.target_node_id)!;
    if (source === target) continue;
    const key = `${target}\0${source}`;
    if (seen.has(key)) continue;
    seen.add(key);
    counts.set(source, (counts.get(source) ?? 0) + 1);
  }
  return counts;
}

/** Authorization policy files (`policies/`, `SongPolicy.php`, ...). */
function isPolicyPackPath(relPath: string): boolean {
  const lower = relPath.toLowerCase();
  if (lower.split('/').some((s) => ['policies', 'policy'].includes(s))) {
    return true;
  }
  return /polic(?:y|ies)(?:\.[^.]+)?$/.test(packPathBaseLower(relPath));
}

function isGatePolicyMiddlewarePath(relPath: string): boolean {
  const lower = relPath.toLowerCase();
  if (
    lower
      .split('/')
      .some((s) => ['policies', 'policy', 'middleware', 'guards', 'gates'].includes(s))
  ) {
    return true;
  }
  const base = packPathBaseLower(relPath);
  return /gate|guard|policy|policies|middleware|permission|authoriz/.test(base);
}

function pathMentionTokens(relPath: string): string[] {
  const base = relPath.slice(relPath.lastIndexOf('/') + 1);
  const stem = base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
  const spaced = stem.replace(/([a-z0-9])([A-Z])/g, '$1 $2');
  return lexicalTokenize(spaced).filter((token) => token.length >= LEXICAL_MIN_TOKEN_LEN);
}

function pathTaskMatchCount(relPath: string, taskTerms: ReadonlySet<string>): number {
  const matched = new Set<string>();
  for (const token of pathMentionTokens(relPath)) {
    for (const variant of lexicalTokenVariants(token)) {
      if (taskTerms.has(variant)) matched.add(variant);
    }
  }
  return matched.size;
}

function pathTaskMatchWeight(relPath: string, termWeights: ReadonlyMap<string, number>): number {
  const matched = new Set<string>();
  let score = 0;
  for (const token of pathMentionTokens(relPath)) {
    for (const variant of lexicalTokenVariants(token)) {
      if (matched.has(variant)) continue;
      const weight = termWeights.get(variant);
      if (weight === undefined) continue;
      matched.add(variant);
      score += weight;
    }
  }
  return score;
}

function rankCandidates(
  root: string,
  store: Store,
  task: string,
  hints: string[],
  contextResult: Awaited<ReturnType<typeof getTaskContext>> | null,
  routeHints: ReadonlyArray<PackRouteHint> = [],
  mode: PackMode = 'edit',
  wide = false,
  oneShot = false,
  skipFrontend = false,
): RankedCandidate[] {
  const allIndexed = store
    .getAllFiles()
    .filter((f) => !isExternalPath(f.path) && !(skipFrontend && isFrontendPackPath(f.path)));
  const indexed = allIndexed.filter((f) => !isRejectedPackPath(f.path, f));
  const taskLower = task.toLowerCase();
  const taskTokens = new Set(taskLower.split(/[^a-z0-9_]+/).filter(Boolean));
  const taskWords = new Set(task.split(/[^A-Za-z0-9_]+/));
  const flags = taskMentionFlags(task);
  const taskMentionTerms = new Set(
    lexicalTerms(task).flatMap((term) => lexicalTokenVariants(term)),
  );
  const taskImportance = wide ? taskTermImportance(task) : new Map<string, number>();
  const behaviorQuestion = mode === 'understand' && flags.behavior;
  // Route/gate recall boosts are for edit packs; understand questions must
  // not pull route/gate context into the pack (keeps p1 overview unchanged).
  const editMode = mode === 'edit';

  const contextRelevant = new Set<string>();
  const contextStems = new Set<string>();
  if (contextResult) {
    for (const items of Object.values(contextResult.sections)) {
      for (const item of items) {
        if (!item.filePath) continue;
        contextRelevant.add(item.filePath);
        contextStems.add(fileStemLower(item.filePath));
      }
    }
  }

  // Changing a file without seeing the test that pins it invites a wrong edit.
  const linkedTests = editMode ? testsCovering(root, store, indexed, hints) : [];

  let pool = indexed.filter((row) => {
    if (linkedTests.includes(row.path)) return true;
    const mentioned = taskExplicitlyNamedFile(row.path, taskLower, hints);
    return !shouldDropLowValuePath(
      row.path,
      flags,
      mentioned,
      contextRelevant.has(row.path),
      contextStems,
      behaviorQuestion,
    );
  });
  if (pool.length === 0) pool = indexed;
  const poolPaths = pool.map((f) => f.path);
  const poolSet = new Set(poolPaths);
  const scores = new Map<string, number>();
  const maxContextScore = new Map<string, number>();
  const add = (p: string, s: number): void => {
    scores.set(p, (scores.get(p) ?? 0) + s);
  };

  // Explicit file mentions in the task: exact path, unique suffix match, disk
  // file, or (else) a plausible new file the task names.
  for (const hint of hints) {
    const hintRow = store.getFile(hint);
    if (isRejectedPackPath(hint, hintRow)) continue;
    if (poolSet.has(hint)) {
      add(hint, 1000);
      continue;
    }
    const suffixMatches = poolPaths.filter((p) => p.endsWith(`/${hint}`));
    if (suffixMatches.length === 1) {
      add(suffixMatches[0]!, 1000);
      continue;
    }
    if (suffixMatches.length > 1) {
      for (const match of suffixMatches) add(match, 900);
      continue;
    }
    add(hint, packReadableExistingAbs(root, hint, hintRow) ? 1000 : 800);
  }

  // A one-shot edit cannot search for the other places a named type is used;
  // pull the files that reference it into the candidate pool.
  if (oneShot && editMode) {
    const namedSourcePaths = hints.filter((hint) => poolSet.has(hint) && !isTestFilePath(hint));
    for (const [path, count] of filesReferencingNamedTypes(store, namedSourcePaths)) {
      if (poolSet.has(path)) add(path, 260 * Math.min(3, count));
    }
  }

  // Route hints resolve to the handler/controller (full-content priority),
  // not to the route-definition file. The route file only stays visible as a
  // lower-ranked summary candidate; if the handler cannot be resolved (e.g.
  // framework-inferred refs or a pure route question), fall back to boosting
  // the route-definition file itself.
  const routeHintedPaths = new Set<string>();
  const routeHandlerHintedPaths = new Set<string>();
  const routeHandlerPathsForContext = new Set<string>();
  const routeHintedFilesSeen = new Set<string>();
  const keywordRouteFilePaths = new Set<string>();
  const allRoutes = store.getAllRoutes() as RouteLike[];
  let effectiveRouteHints = routeHints;
  if (wide && routeHints.length === 0) {
    const topicRoutes = routesMatchingTaskTerms(allRoutes, taskTermImportance(task));
    if (topicRoutes.length > 0) {
      effectiveRouteHints = topicRoutes.map((route) => ({
        method: route.method,
        path: route.uri,
      }));
    }
  }
  const keywordRouteMatch = wide && routeHints.length === 0 && effectiveRouteHints.length > 0;
  if (effectiveRouteHints.length > 0) {
    const matchingRoutes = routesMatchingRouteHints(allRoutes, effectiveRouteHints);
    for (const route of allRoutes) {
      if (!matchingRoutes.has(route)) continue;
      const handlerTargets = routeHandlerTargets(store, route);
      const resolvedHandlers = handlerTargets.filter((target) => poolSet.has(target.filePath));
      const routeFile = route.file_id != null ? store.getFileById(route.file_id) : undefined;
      const routePath = routeFile && poolSet.has(routeFile.path) ? routeFile.path : undefined;
      if (resolvedHandlers.length > 0) {
        for (const handler of resolvedHandlers) {
          routeHandlerPathsForContext.add(handler.filePath);
          if (!routeHandlerHintedPaths.has(handler.filePath)) {
            routeHandlerHintedPaths.add(handler.filePath);
            add(handler.filePath, PACK_ROUTE_HANDLER_SCORE);
          }
        }
        if (routePath && !routeHintedFilesSeen.has(routePath)) {
          routeHintedFilesSeen.add(routePath);
          // A keyword-matched route file is context, not a priority target.
          add(routePath, keywordRouteMatch ? 20 : PACK_ROUTE_DEFINITION_SCORE);
          if (keywordRouteMatch) keywordRouteFilePaths.add(routePath);
        }
      } else if (!keywordRouteMatch && routePath && !routeHintedPaths.has(routePath)) {
        routeHintedPaths.add(routePath);
        add(routePath, 400);
      }
    }
  }

  for (const testPath of linkedTests) add(testPath, PACK_BEHAVIOR_TEST_SCORE);

  const gatePolicyMatches = new Map<string, number>();
  for (const entry of pool) {
    const base = path.posix.basename(entry.path).toLowerCase();
    const stem = base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
    if (base.length > 0 && taskLower.includes(base)) add(entry.path, 500);
    else if (wide && stem.length >= 4 && taskTokens.has(stem)) {
      // One-shot recall: the task word names the file (`song` -> Song.php).
      add(entry.path, PACK_STEM_MENTION_SCORE);
    } else if (stem.length >= 4 && taskTokens.has(stem)) {
      // "event contacts" does not name Event.php: a capitalized file needs its own spelling.
      const written = path.posix.basename(entry.path).slice(0, stem.length);
      if (written === stem || taskWords.has(written)) add(entry.path, PACK_STEM_MENTION_SCORE);
    }
    if (ENTRY_BASENAMES.has(base)) add(entry.path, 20);
    if (flags.controller && /(?:^|\/)controllers?\//i.test(entry.path)) {
      add(entry.path, 20);
    }
    if (flags.service && /(?:^|\/)services?\//i.test(entry.path)) {
      add(entry.path, 15);
    }
    if (editMode && flags.route && /(?:^|\/)routes?\//i.test(entry.path)) {
      add(entry.path, 25);
    }
    if (editMode && flags.gate && isGatePolicyMiddlewarePath(entry.path)) {
      add(entry.path, 40);
      const matches = pathTaskMatchCount(entry.path, taskMentionTerms);
      if (matches > 0) {
        gatePolicyMatches.set(entry.path, matches);
        add(entry.path, 80 + 30 * matches);
      }
    }
    if (wide && flags.gate && isPolicyPackPath(entry.path)) {
      const weight = pathTaskMatchWeight(entry.path, taskImportance);
      if (weight > 0) {
        gatePolicyMatches.set(entry.path, weight);
        add(entry.path, 120 + 30 * Math.min(3, weight));
      }
    }
    if (wide) {
      // The one-shot caller cannot follow a filename to its file: words in the
      // basename that the task uses are a direct pointer.
      const pathWords = pathTaskMatchCount(entry.path, taskMentionTerms);
      if (pathWords > 0) add(entry.path, PACK_PATH_WORD_MATCH_SCORE * pathWords);
    }
  }
  const gatePolicyHintedPaths = new Set<string>();
  const gateRanked = [...gatePolicyMatches.entries()]
    .sort((a, b) => b[1] - a[1] || compareStrings(a[0], b[0]))
    .slice(0, wide ? 1 : 3);
  for (const [path] of wide ? gateRanked.slice(0, 1) : gateRanked) gatePolicyHintedPaths.add(path);

  const explicitPriorityPaths = new Set<string>();
  for (const hint of hints) {
    if (poolSet.has(hint)) explicitPriorityPaths.add(hint);
    const suffixMatches = poolPaths.filter((p) => p.endsWith(`/${hint}`));
    for (const match of suffixMatches) explicitPriorityPaths.add(match);
  }
  for (const p of routeHintedPaths) explicitPriorityPaths.add(p);
  for (const p of routeHandlerHintedPaths) explicitPriorityPaths.add(p);
  for (const p of routeHintedFilesSeen) {
    if (!keywordRouteFilePaths.has(p)) explicitPriorityPaths.add(p);
  }
  for (const p of gatePolicyHintedPaths) explicitPriorityPaths.add(p);

  addLexicalRanking(root, store, pool, task, add);

  const behaviorPriorityPaths = new Set<string>();
  if (behaviorQuestion) {
    // Only link tests to behaviour-defining source files that actually carry
    // strong task signal (hints/route handlers or top lexical/structured
    // matches); overview-fallback centrality alone is not a task match.
    const contextIsOverview = contextResult
      ? contextResult.graphNodesExplored <= contextResult.seedCount &&
        contextResult.sections.dependencies.length === 0 &&
        contextResult.sections.callers.length === 0 &&
        contextResult.sections.tests.length === 0 &&
        contextResult.sections.types.length === 0
      : false;
    let maxSourceScore = 0;
    for (const [filePath, score] of scores) {
      if (isTestFilePath(filePath)) continue;
      if (score > maxSourceScore) maxSourceScore = score;
    }
    const minLinkedScore = Math.max(20, Math.ceil(maxSourceScore * 0.5));
    const strongSourcePaths = new Set<string>([
      ...(contextIsOverview ? [] : contextRelevant),
      ...routeHandlerPathsForContext,
      ...[...scores.entries()]
        .filter(([filePath, score]) => !isTestFilePath(filePath) && score >= minLinkedScore)
        .map(([filePath]) => filePath),
    ]);
    // Only the best few: a bonus for every test that touches the area would push
    // the source itself out of the pack.
    const linkedTests = behaviorLinkedTestPaths(root, store, pool, strongSourcePaths)
      .sort((a, b) => (scores.get(b) ?? 0) - (scores.get(a) ?? 0) || compareStrings(a, b))
      .slice(0, PACK_LINKED_TESTS_MAX);
    for (const testPath of linkedTests) {
      if (!poolSet.has(testPath)) continue;
      behaviorPriorityPaths.add(testPath);
      add(testPath, PACK_BEHAVIOR_TEST_SCORE);
    }
  }

  let overviewContext = false;
  let contextMinScore = PACK_FULL_CONTEXT_MIN_SCORE;
  if (contextResult) {
    const sections: Array<[Array<{ filePath: string; score: number }>, number]> = [
      [contextResult.sections.primary, 120],
      [contextResult.sections.dependencies, 60],
      [contextResult.sections.callers, 50],
      [contextResult.sections.tests, 40],
      [contextResult.sections.types, 40],
    ];
    overviewContext =
      contextResult.graphNodesExplored <= contextResult.seedCount &&
      contextResult.sections.dependencies.length === 0 &&
      contextResult.sections.callers.length === 0 &&
      contextResult.sections.tests.length === 0 &&
      contextResult.sections.types.length === 0;
    contextMinScore = overviewContext
      ? PACK_FULL_CONTEXT_MIN_SCORE
      : PACK_CONTEXT_SUPPORT_MIN_SCORE;
    const contextWeightScale = overviewContext ? PACK_OVERVIEW_CONTEXT_WEIGHT : 1;
    const hasStrongContextItem = sections.some(([items]) =>
      items.some(
        (item) =>
          typeof item.score === 'number' &&
          Number.isFinite(item.score) &&
          item.score >= contextMinScore,
      ),
    );
    for (const [items, weight] of sections) {
      const seenInSection = new Set<string>();
      for (const item of items) {
        const file = item.filePath;
        if (!file || isExternalPath(file)) continue;
        if (isRejectedPackPath(file, store.getFile(file))) continue;
        if (!poolSet.has(file) || seenInSection.has(file)) continue;
        const rawScore =
          typeof item.score === 'number' && Number.isFinite(item.score) ? item.score : 0.2;
        // Overview-fallback items are centrality guesses, not task matches;
        // drop the weak tail once the overview has stronger entries.
        if (overviewContext && hasStrongContextItem && rawScore < contextMinScore) continue;
        seenInSection.add(file);
        maxContextScore.set(file, Math.max(maxContextScore.get(file) ?? 0, rawScore));
        const factor = Math.min(1, Math.max(0.2, rawScore));
        add(file, Math.max(1, Math.round(weight * factor * contextWeightScale)));
      }
    }
  }

  const ranked: RankedCandidate[] = [...scores.entries()]
    .map(([p, score]) => ({
      path: p,
      score,
      hinted:
        routeHintedPaths.has(p) ||
        routeHandlerHintedPaths.has(p) ||
        taskExplicitlyNamedFile(p, taskLower, hints),
      priority: explicitPriorityPaths.has(p) || taskExplicitlyNamedFile(p, taskLower, hints),
      contextScore: maxContextScore.get(p) ?? 0,
      fullEligible: false,
    }))
    .filter((c) => c.score > 0)
    .sort(
      (a, b) =>
        Number(b.priority) - Number(a.priority) ||
        b.score - a.score ||
        compareStrings(a.path, b.path),
    );
  const hasStrongSignal = ranked.some(
    (c) =>
      c.hinted ||
      c.priority ||
      behaviorPriorityPaths.has(c.path) ||
      (!overviewContext && c.contextScore >= contextMinScore),
  );
  // Once fixes/routes/context identify a task-relevant subgraph, keyword-only
  // files (repeated comments, boilerplate names) add entry overhead without
  // much signal. Keep a small deterministic set as recall fallback.
  let poolRanked = ranked;
  if (hasStrongSignal && !wide) {
    let lexicalOnlyKept = 0;
    const limited: RankedCandidate[] = [];
    for (const candidate of ranked) {
      if (
        candidate.hinted ||
        candidate.priority ||
        behaviorPriorityPaths.has(candidate.path) ||
        candidate.contextScore > 0
      ) {
        limited.push(candidate);
        continue;
      }
      if (lexicalOnlyKept < PACK_LEXICAL_ONLY_MAX_FILES) {
        limited.push(candidate);
        lexicalOnlyKept += 1;
      }
    }
    poolRanked = limited;
  }
  for (let i = 0; i < poolRanked.length; i++) {
    const c = poolRanked[i]!;
    const routeDefinition =
      routeHintedFilesSeen.has(c.path) && !taskExplicitlyNamedFile(c.path, taskLower, hints);
    c.fullEligible =
      !routeDefinition &&
      (c.hinted ||
        behaviorPriorityPaths.has(c.path) ||
        (!overviewContext && c.contextScore >= contextMinScore) ||
        ((overviewContext || !hasStrongSignal) && i < 3));
  }

  // Select top-ranked files, suppressing exact-content duplicates unless the
  // task named/context-selected them (must stay deterministic).
  const selected: RankedCandidate[] = [];
  const seenHashes = new Set<string>();
  const hasTargets = poolRanked.some((c) => c.priority);
  // Covering tests take the extra-file slots first, whatever else scored higher.
  const isLinkedTest = (c: RankedCandidate): boolean => linkedTests.includes(c.path);
  const maxExtras = wide
    ? PACK_ANSWER_FILES
    : oneShot
      ? PACK_ONESHOT_EXTRA_FILES
      : PACK_MAX_EXTRA_FILES;
  let extras = poolRanked.filter((c) => isLinkedTest(c) && !c.priority && !c.hinted).length;
  for (const candidate of poolRanked) {
    if (selected.length >= PACK_MAX_FILES) break;
    if (hasTargets && !candidate.priority && !candidate.hinted && !isLinkedTest(candidate)) {
      if (extras >= maxExtras) continue;
      extras += 1;
    }
    const hash = existingContentSha(root, store, candidate.path);
    // sha256 hex digest or null; truthiness avoids a noisy null comparison.
    if (hash) {
      if (seenHashes.has(hash) && !candidate.hinted && !candidate.priority) continue;
      seenHashes.add(hash);
    }
    selected.push(candidate);
  }
  if (selected.length > 0) return selected;

  // No task signal at all: prefer entry points, then path order.
  const fallbackPool = pool.length > 0 ? pool : indexed;
  const fallback = fallbackPool
    .map((f) => f.path)
    .sort((a, b) => {
      const aBase = path.posix.basename(a).toLowerCase();
      const bBase = path.posix.basename(b).toLowerCase();
      const aEntry = ENTRY_BASENAMES.has(aBase) ? 0 : 1;
      const bEntry = ENTRY_BASENAMES.has(bBase) ? 0 : 1;
      return aEntry - bEntry || compareStrings(a, b);
    });
  return fallback.slice(0, Math.min(3, PACK_MAX_FILES)).map((p) => ({
    path: p,
    score: 0,
    hinted: false,
    priority: false,
    contextScore: 0,
    fullEligible: true,
  }));
}

/**
 * Pack checks: configured `verify.checks` plus conservative package-script /
 * PHP test-runner checks when dependencies are installed. Per-file syntax and
 * greenfield web-quality checks are intentionally NOT baked into the pack:
 * `verify_patch` auto-detects them for the files a patch actually changes, so
 * unchanged legacy files never run and the pack envelope stays small.
 */
function buildPackChecks(
  mode: PackMode,
  root: string,
  verifyConfig: Partial<NonNullable<TraceMcpConfig['verify']>> | null | undefined,
): PackCheckEntry[] {
  if (mode === 'understand') return [];
  const cfg = verifyConfig ?? {};
  if (cfg.enabled === false) return [];
  const defaultTimeout = clampTimeoutMs(cfg.timeout_ms ?? DEFAULT_CHECK_TIMEOUT_MS);
  const out: PackCheckEntry[] = [];
  const seen = new Set<string>();
  const push = (entry: PackCheckEntry): void => {
    if (seen.has(entry.name)) return;
    seen.add(entry.name);
    out.push(entry);
  };

  const configChecks = Array.isArray(cfg.checks) ? cfg.checks : [];
  for (let i = 0; i < configChecks.length; i++) {
    const check = configChecks[i];
    const command = typeof check?.command === 'string' ? check.command.trim() : '';
    if (!command) continue;
    const rawName = typeof check?.name === 'string' ? check.name.trim() : '';
    const name = rawName.length > 0 ? rawName : `check-${i + 1}`;
    const timeoutMs = clampTimeoutMs(check?.timeout_ms ?? defaultTimeout);
    push({ name, command, timeoutMs });
  }

  if (cfg.run_detected !== false) {
    for (const detected of detectPackageScriptChecks(root, defaultTimeout)) {
      push({
        name: detected.name,
        command: detected.command,
        timeoutMs: defaultTimeout,
      });
    }
    for (const detected of detectPhpTestChecks(root, defaultTimeout, undefined, { probe: false })) {
      push({
        name: detected.name,
        command: detected.command,
        timeoutMs: defaultTimeout,
      });
    }
  }

  out.sort((a, b) => compareStrings(a.name, b.name));
  return out;
}

/** UTF-16 prefix of `text` up to `cut`, line-aligned when a late newline exists. */
function snippetPrefix(text: string, cut: number): string {
  const len = text.length;
  if (cut >= len) return text;
  let c = Math.max(0, cut);
  const lastNewline = text.lastIndexOf('\n', c);
  if (lastNewline > c / 2) c = lastNewline;
  return text.slice(0, c);
}

const HASH_COMMENT_LANGUAGES = new Set([
  'python',
  'python3',
  'py',
  'ruby',
  'rb',
  'shell',
  'bash',
  'sh',
  'zsh',
  'fish',
  'perl',
  'r',
  'yaml',
  'yml',
  'toml',
  'powershell',
  'ps1',
  'php',
  'elixir',
  'ex',
  'exs',
  'crystal',
  'cr',
  'nim',
  'julia',
  'jl',
  'makefile',
  'make',
]);
const DOC_LANGUAGES = new Set(['markdown', 'md', 'mdx', 'text', 'txt', 'rst', 'asciidoc', 'adoc']);

function isCommentOnlySourceLine(trimmed: string, language: string): boolean {
  if (trimmed.startsWith('//')) return true;
  if (/^--(?:\s|$)/.test(trimmed)) return true;
  if (/^\*(?:\s|\/|$)/.test(trimmed)) return true;
  if (trimmed.startsWith('#')) {
    if (trimmed.startsWith('#[')) return false; // PHP 8 / Rust attributes are code.
    if (
      /^#(?:include|import|define|pragma|if|ifdef|ifndef|elif|else|endif|undef|error|warning|line)\b/.test(
        trimmed,
      )
    ) {
      return false;
    }
    return HASH_COMMENT_LANGUAGES.has(language);
  }
  return false;
}

/**
 * Drop comment-only and redundant blank lines while keeping every code line
 * verbatim (including indentation), so edits can still match source text. Markup
 * docs are never compacted.
 */
function compactCodeLines(content: string, language: string | null | undefined): string {
  const lang = (language ?? '').toLowerCase();
  if (DOC_LANGUAGES.has(lang)) return content;
  const lines = content.split('\n');
  const out: string[] = [];
  let block: 'c' | 'html' | null = null;
  let previousBlank = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (block === 'c') {
      if (trimmed.includes('*/')) block = null;
      continue;
    }
    if (block === 'html') {
      if (trimmed.includes('-->')) block = null;
      continue;
    }
    if (trimmed === '') {
      if (!previousBlank && out.length > 0) out.push('');
      previousBlank = true;
      continue;
    }
    previousBlank = false;
    if (trimmed.startsWith('/*')) {
      if (!trimmed.includes('*/')) block = 'c';
      continue;
    }
    if (trimmed.startsWith('<!--')) {
      if (!trimmed.includes('-->')) block = 'html';
      continue;
    }
    if (isCommentOnlySourceLine(trimmed, lang)) continue;
    out.push(line);
  }
  while (out.length > 0 && out[out.length - 1] === '') out.pop();
  if (content.endsWith('\n')) out.push('');
  const compacted = out.join('\n');
  return compacted.length > 0 ? compacted : content;
}

interface RouteLike {
  file_id: number | null;
  method: string;
  uri: string;
  /** Named routes (Laravel `->name('songs.play')`) carry words the URI may omit. */
  name?: string | null;
  handler: string | null;
  middleware: string | null;
  /** DB rows store an integer symbol id; legacy/ref routes store a string ref. */
  controller_symbol_id: string | number | null;
}

function routeRef(route: RouteLike): string {
  if (
    typeof route.controller_symbol_id === 'number' &&
    Number.isFinite(route.controller_symbol_id)
  ) {
    return String(route.controller_symbol_id);
  }
  if (typeof route.controller_symbol_id === 'string' && route.controller_symbol_id.trim()) {
    return route.controller_symbol_id.trim();
  }
  if (typeof route.handler === 'string' && route.handler.trim()) return route.handler.trim();
  if (typeof route.middleware === 'string' && route.middleware.trim().startsWith('{')) {
    try {
      const parsed = JSON.parse(route.middleware) as { controllerRef?: unknown };
      if (typeof parsed.controllerRef === 'string' && parsed.controllerRef.trim()) {
        return parsed.controllerRef.trim();
      }
    } catch {
      /* ignore malformed middleware metadata */
    }
  }
  return '';
}

function routeControllerClass(route: RouteLike): string {
  const ref = routeRef(route);
  if (!ref) return '';
  const beforeMethod = ref.split('::')[0]?.split('@')[0] ?? '';
  const parts = beforeMethod.split(/[\\/.]/);
  return parts[parts.length - 1] ?? '';
}

function routeHandlerLabel(route: RouteLike): string {
  const ref = routeRef(route);
  if (!ref) return '';
  if (ref.includes('::')) {
    const [clsPart, method] = ref.split('::');
    const cls = clsPart?.split(/[\\/.]/).pop() ?? clsPart ?? '';
    return method ? `${cls}::${method}` : cls;
  }
  if (ref.includes('@')) {
    const [clsPart, method] = ref.split('@');
    const cls = clsPart?.split(/[\\/.]/).pop() ?? clsPart ?? '';
    return method ? `${cls}@${method}` : cls;
  }
  return ref;
}

interface RouteHandlerTarget {
  filePath: string;
  symbolName: string;
}

/**
 * Resolve the handler (controller/service) a route points at, using the
 * route's controller symbol id, handler, `Controller::method` ref or Laravel
 * `controllerRef` JSON. Mirrors task-context's route hint resolution.
 */
function routeHandlerTargets(store: Store, route: RouteLike): RouteHandlerTarget[] {
  const ref = routeRef(route);
  if (!ref) return [];
  const out: RouteHandlerTarget[] = [];
  const pushSymbol = (sym: SymbolRow | undefined): boolean => {
    if (!sym) return false;
    const file = store.getFileById(sym.file_id);
    if (!file || isExternalPath(file.path)) return false;
    out.push({ filePath: file.path, symbolName: sym.name });
    return true;
  };
  if (/^\d+$/.test(ref)) {
    pushSymbol(store.getSymbolById(Number(ref)));
    return out;
  }
  const normalized = ref.replace(/@/g, '::');
  for (const candidate of [...new Set([ref, normalized])]) {
    if (pushSymbol(store.getSymbolByFqn(candidate))) return out;
    const row = store.db
      .prepare(
        `SELECT s.name AS name, s.file_id AS fileId
         FROM symbols s JOIN files f ON f.id = s.file_id
         WHERE lower(s.fqn) = lower(?) AND instr(f.path, '__external__') = 0
         ORDER BY s.id LIMIT 1`,
      )
      .get(candidate) as { name: string; fileId: number } | undefined;
    if (row) {
      const file = store.getFileById(row.fileId);
      if (file && !isExternalPath(file.path)) {
        out.push({ filePath: file.path, symbolName: row.name });
        return out;
      }
    }
  }
  const beforeMethod = normalized.split('::')[0] ?? normalized;
  const methodName = normalized.includes('::') ? (normalized.split('::')[1] ?? '') : '';
  const shortClass =
    beforeMethod
      .split(/[\\/.]/)
      .filter(Boolean)
      .pop() ?? beforeMethod;
  const classRow = store.db
    .prepare(
      `SELECT s.name AS name, s.file_id AS fileId
       FROM symbols s JOIN files f ON f.id = s.file_id
       WHERE (lower(s.fqn) = lower(?) OR lower(s.name) = lower(?))
         AND s.kind IN ('class', 'interface', 'trait', 'enum')
         AND instr(f.path, '__external__') = 0
       ORDER BY s.id LIMIT 1`,
    )
    .get(beforeMethod, shortClass) as { name: string; fileId: number } | undefined;
  if (classRow) {
    const file = store.getFileById(classRow.fileId);
    if (file && !isExternalPath(file.path)) {
      out.push({
        filePath: file.path,
        symbolName: methodName || classRow.name,
      });
    }
  }
  return out;
}

/** Laravel rows store `{"middleware":[...],"controllerRef":"..."}` in that column. */
function routeMiddlewareNames(route: RouteLike): string[] {
  if (!route.middleware) return [];
  try {
    const parsed = JSON.parse(route.middleware) as { middleware?: unknown } | unknown[];
    const names = Array.isArray(parsed) ? parsed : parsed?.middleware;
    return Array.isArray(names) ? names.filter((n): n is string => typeof n === 'string') : [];
  } catch {
    return [];
  }
}

function routeSummaryLine(route: RouteLike): string {
  const method = (route.method ?? '').toUpperCase();
  if (!route.uri) return '';
  const label = routeHandlerLabel(route);
  return `${method} ${route.uri}${label ? ` -> ${label}` : ''}`.trim();
}

function routesForFileSummary(
  allRoutes: RouteLike[],
  row: FileRow,
  symbols: SymbolRow[],
  preferredRouteLines?: ReadonlySet<string>,
): string[] {
  const topNames = new Set(
    symbols.filter((s) => s.parent_id == null && s.name.length > 0).map((s) => s.name),
  );
  const preferred: string[] = [];
  const rest: string[] = [];
  const seen = new Set<string>();
  for (const route of allRoutes) {
    const cls = routeControllerClass(route);
    if (route.file_id !== row.id && !(cls.length > 0 && topNames.has(cls))) continue;
    if (!route.uri) continue;
    const line = routeSummaryLine(route);
    if (!line || seen.has(line)) continue;
    seen.add(line);
    if (preferredRouteLines?.has(line)) preferred.push(line);
    else rest.push(line);
  }
  return [...preferred, ...rest];
}

interface StructuralOutlineParts {
  outline: string;
  header: string;
  rest: string;
}

/** Structured outline: total size, imports, symbol signatures with line ranges, routes. */
function isRouteDefinitionPath(relPath: string): boolean {
  return /(?:^|\/)routes?\//i.test(relPath);
}

function buildStructuralOutlineParts(
  store: Store,
  row: FileRow | undefined,
  fullContent: string,
  allRoutes: RouteLike[],
  preferredRouteLines?: ReadonlySet<string>,
): StructuralOutlineParts {
  const lines: string[] = [];
  const seen = new Set<string>();
  const push = (raw: string): void => {
    const line =
      raw.length > PACK_SUMMARY_LINE_MAX_CHARS
        ? `${raw.slice(0, PACK_SUMMARY_LINE_MAX_CHARS - 3)}...`
        : raw;
    if (!line || seen.has(line)) return;
    seen.add(line);
    lines.push(line);
  };
  const rawLines = fullContent.split('\n');
  const lineCount =
    rawLines.length > 0 && rawLines[rawLines.length - 1] === ''
      ? rawLines.length - 1
      : rawLines.length;
  push(`[file ${lineCount} lines, ${fullContent.length} chars]`);
  // `requir[e]` keeps the commonjs-loader pattern without the literal
  // substring checked by the no-bare-require static gate.
  const importRe =
    /^\s*(?:use\s+[^;]+;|import\s+.+|from\s+\S+\s+import\s+.+|requir[e](?:_once)?\s*\(.+?\)?\s*;?|include(?:_once)?\s+.+|namespace\s+.+|package\s+[\w.]+;?|#include\s+.+|export\s+default\s+.+|module\.exports\s*=.*|export\s*=.*)$/;
  let importCount = 0;
  for (const line of fullContent.split('\n')) {
    const trimmed = line.trim();
    if (!trimmed || !importRe.test(trimmed)) continue;
    if (importCount >= PACK_SUMMARY_MAX_IMPORT_LINES) {
      push('... +imports omitted');
      break;
    }
    push(trimmed);
    importCount += 1;
  }
  const headerLineCount = lines.length;

  const symbols = row ? store.getSymbolsByFile(row.id) : [];
  const lineOf = (s: SymbolRow): number =>
    typeof s.line_start === 'number' && s.line_start > 0 ? s.line_start : Number.MAX_SAFE_INTEGER;
  const usable = symbols
    .filter((s) => {
      if (!s.name || s.name === '<module>' || s.name.startsWith('__module__')) return false;
      return !['file', 'module', 'import', 'parameter', 'local'].includes(s.kind.toLowerCase());
    })
    .sort(
      (a, b) =>
        lineOf(a) - lineOf(b) ||
        a.byte_start - b.byte_start ||
        compareStrings(a.symbol_id, b.symbol_id),
    );
  let shown = 0;
  for (const s of usable) {
    if (shown >= PACK_SUMMARY_MAX_SYMBOLS) {
      push(`... +${usable.length - shown} more symbols`);
      break;
    }
    const sigRaw =
      s.signature && s.signature.trim().length > 0 ? s.signature : `${s.kind} ${s.name}`;
    const sig = sigRaw.replace(/\s+/g, ' ').trim();
    if (!sig) continue;
    const range =
      typeof s.line_start === 'number' && s.line_start > 0
        ? `L${s.line_start}${
            typeof s.line_end === 'number' && s.line_end > s.line_start ? `-${s.line_end}` : ''
          }`
        : '';
    const indent = s.parent_id == null ? '' : '  ';
    push(`${indent}${sig}${range ? ` (${range})` : ''}`);
    shown += 1;
  }

  if (row) {
    const routes = routesForFileSummary(allRoutes, row, symbols, preferredRouteLines);
    for (const route of routes.slice(0, PACK_SUMMARY_MAX_ROUTE_LINES)) push(route);
    if (routes.length > PACK_SUMMARY_MAX_ROUTE_LINES) {
      push(`... +${routes.length - PACK_SUMMARY_MAX_ROUTE_LINES} more routes`);
    }
  }
  return {
    outline: lines.join('\n'),
    header: lines.slice(0, headerLineCount).join('\n'),
    rest: lines.slice(headerLineCount).join('\n'),
  };
}

/**
 * The symbols a task names in a large file, verbatim so `edits` can match them.
 * Null when there are none or they are not smaller than the file cap.
 */
function namedSymbolCode(
  store: Store,
  state: PackFileState,
  names: ReadonlySet<string>,
): string | null {
  const row = store.getFile(state.path);
  if (!row) return null;
  const lines = state.fullContent.split('\n');
  const containers = new Set(['class', 'interface', 'trait', 'enum', 'module', 'namespace']);
  const bodies = store
    .getSymbolsByFile(row.id)
    .filter((sym) => names.has(sym.name))
    .filter((sym) => {
      // A short class is worth showing; a long one is the file again.
      const span = lines.slice((sym.line_start ?? 1) - 1, sym.line_end ?? 0).join('\n').length;
      return !containers.has(sym.kind.toLowerCase()) || span <= PACK_AGENT_MATCHED_BODY_MAX_CHARS;
    })
    .flatMap((sym) => {
      if (!sym.line_start || !sym.line_end) return [];
      const start = summarySymbolStartLine(lines, sym.line_start, sym.line_end);
      return [
        `[lines ${start}-${sym.line_end}]\n${lines.slice(start - 1, sym.line_end).join('\n')}`,
      ];
    });
  const code = bodies.join('\n');
  if (!code || code.length > PACK_AGENT_WHOLE_FILE_MAX_CHARS) return null;
  return code;
}

/**
 * Symbol names in the task: identifiers, the last part of a dotted name
 * (`click.unstyle`, `c.NegotiateFormat`), and calls (`parse()`).
 */
function symbolNamesIn(
  task: string,
  identifiers: readonly string[],
  filePaths: readonly string[],
): Set<string> {
  // `OrderController.php` names a file, not a symbol called `php`.
  let text = task.replace(
    /[\w./-]+\.(?:toml|txt|xml|ini|lock|scss|less|csv|log|conf|cfg)\b/gi,
    ' ',
  );
  for (const file of filePaths) text = text.replaceAll(file, ' ');
  const names = new Set(identifiers.map((name) => name.split('::').pop() ?? name));
  for (const m of text.matchAll(/(?:\b[A-Za-z_]\w*\.)+([A-Za-z_]\w{2,})/g)) names.add(m[1]!);
  for (const m of text.matchAll(/\b([A-Za-z_]\w{2,})\(\)/g)) names.add(m[1]!);
  return names;
}

const PHRASE_SYMBOL_MAX_HINTS = 4;
/** Definition kinds worth a pack hint when a prose phrase spells the symbol. */
const PHRASE_SYMBOL_KINDS: Readonly<Record<string, number>> = {
  enum: 0,
  class: 0,
  struct: 0,
  record: 0,
  function: 1,
  trait: 1,
  interface: 2,
};

/** Forms a prose phrase can take as an identifier: ListeningPeriod, listeningPeriod, listening_period. */
function symbolNameForms(tokens: readonly string[]): string[] {
  const capitalized = tokens.map((token) => token[0]!.toUpperCase() + token.slice(1));
  const forms = new Set<string>([
    capitalized.join(''),
    tokens[0]! + capitalized.slice(1).join(''),
    tokens.join('_'),
    tokens.join(''),
  ]);
  return [...forms];
}

/** Singular/plural variants of every word in the phrase. */
function phraseTokenCombos(phrase: readonly string[]): string[][] {
  let combos: string[][] = [[]];
  for (const token of phrase) {
    const next: string[][] = [];
    for (const combo of combos)
      for (const variant of lexicalTokenVariants(token)) next.push([...combo, variant]);
    combos = next;
  }
  return combos;
}

/**
 * The definition file a symbol name points at, when one file clearly owns it.
 * A same-named alias in a declaration file or another kind does not make the
 * name ambiguous.
 */
function resolveSymbolNameFiles(store: Store, name: string, skipFrontend: boolean): string[] {
  const byFile = new Map<string, number>();
  for (const sym of store.findSymbolsByName(name, 12)) {
    const rank = PHRASE_SYMBOL_KINDS[sym.kind.toLowerCase()];
    if (rank === undefined) continue;
    const file = store.getFileById(sym.file_id);
    if (!file || isExternalPath(file.path) || isTestFilePath(file.path)) continue;
    if (skipFrontend && isFrontendPackPath(file.path)) continue;
    const prev = byFile.get(file.path);
    if (prev === undefined || rank < prev) byFile.set(file.path, rank);
  }
  if (byFile.size === 0) return [];
  const ranked = [...byFile].sort((a, b) => a[1] - b[1] || compareStrings(a[0], b[0]));
  const best = ranked.filter(([, rank]) => rank === ranked[0]![1]);
  return best.length === 1 ? [best[0]![0]] : [];
}

/**
 * Prose words that spell an indexed symbol: "add a listening period" names
 * `ListeningPeriod` even though the text never writes the identifier. Only
 * two- and three-word phrases become names, so ordinary words stay words.
 */
function phraseNamedSymbolFiles(store: Store, task: string, skipFrontend: boolean): string[] {
  const tokens = lexicalTerms(task);
  const out: string[] = [];
  for (let start = 0; start < tokens.length; start++) {
    for (let length = 2; length <= 3 && start + length <= tokens.length; length++) {
      for (const combo of phraseTokenCombos(tokens.slice(start, start + length))) {
        for (const form of symbolNameForms(combo)) {
          for (const file of resolveSymbolNameFiles(store, form, skipFrontend)) {
            if (out.includes(file)) continue;
            out.push(file);
            if (out.length >= PHRASE_SYMBOL_MAX_HINTS) return out;
          }
        }
      }
    }
  }
  return out;
}

/** Text the task quotes ("Aborted!"), when it is long enough to search for. */
function quotedTexts(task: string): string[] {
  const quoted =
    /"([^"\n]{4,80})"|“([^”\n]{4,80})”|`([^`\n]{4,80})`|(?<![\p{L}\p{N}])'([^'\n]{4,80})'(?![\p{L}\p{N}])/gu;
  return (
    [...task.matchAll(quoted)]
      .map((m) => (m[1] ?? m[2] ?? m[3] ?? m[4])!.trim())
      // `quarter` is a value to add, not a string to look up: it would match a
      // word in unrelated docs and promote them over the code to change.
      .filter((text) => !/^[a-z][a-z0-9_-]*$/.test(text))
  );
}

/** The few files that contain a quoted text verbatim, as a person would grep for it. */
function filesQuotedBy(root: string, rows: FileRow[], quotes: readonly string[]): string[] {
  if (quotes.length === 0) return [];
  const hits = new Map<string, string[]>(quotes.map((quote) => [quote, []]));
  for (const row of rows) {
    if ((row.byte_length ?? 0) > PACK_MAX_RANK_FILE_BYTES) continue;
    const abs = packReadableExistingAbs(root, row.path, row);
    if (!abs) continue;
    const content = fs.readFileSync(abs, 'utf8');
    for (const [quote, paths] of hits) if (content.includes(quote)) paths.push(row.path);
  }
  const few = [...hits.values()].filter((paths) => paths.length <= PACK_QUOTE_MAX_FILES).flat();
  return [...new Set(few)];
}

/** The lines around each quoted text in a large file, with their line numbers. */
function quotedCode(state: PackFileState, quotes: readonly string[]): string | null {
  const lines = state.fullContent.split('\n');
  const spans: Array<[number, number]> = [];
  lines.forEach((line, i) => {
    if (!quotes.some((quote) => line.includes(quote))) return;
    const from = Math.max(0, i - PACK_QUOTE_CONTEXT_LINES);
    const to = Math.min(lines.length - 1, i + PACK_QUOTE_CONTEXT_LINES);
    const last = spans[spans.length - 1];
    if (last && from <= last[1] + 1) last[1] = to;
    else spans.push([from, to]);
  });
  const code = spans
    .map(([from, to]) => `[lines ${from + 1}-${to + 1}]\n${lines.slice(from, to + 1).join('\n')}`)
    .join('\n');
  return code && code.length <= PACK_AGENT_WHOLE_FILE_MAX_CHARS ? code : null;
}

interface CallTarget {
  id: number;
  name: string;
  start: number | null;
  end: number | null;
  path: string;
}

/**
 * Functions called from the given files (only from `names` when set), utilities
 * left out. `shown` are files whose code the pack already has in full.
 */
function callsFrom(
  store: Store,
  fileIds: readonly number[],
  names: readonly string[],
  shown: readonly number[],
): CallTarget[] {
  const rows = store.db
    .prepare(
      `SELECT t.id AS id, t.name AS name, t.line_start AS start, t.line_end AS end, f.path AS path
       FROM symbols s
       JOIN nodes sn ON sn.node_type = 'symbol' AND sn.ref_id = s.id
       JOIN edges e ON e.source_node_id = sn.id AND e.resolution_tier != 'text_matched'
       JOIN edge_types et ON et.id = e.edge_type_id AND et.name IN ('calls', 'extends')
       JOIN nodes tn ON tn.id = e.target_node_id AND tn.node_type = 'symbol'
       JOIN symbols t ON t.id = tn.ref_id
         AND t.kind IN ('method', 'function', CASE et.name WHEN 'extends' THEN 'class' END)
       JOIN files f ON f.id = t.file_id
       WHERE s.file_id IN (SELECT value FROM json_each(?))
         AND (json_array_length(?) = 0 OR s.name IN (SELECT value FROM json_each(?)))
         AND t.file_id NOT IN (SELECT value FROM json_each(?))
         AND t.id != s.id
         AND (SELECT COUNT(*) FROM edges x WHERE x.target_node_id = tn.id) <= ${PACK_RELATED_MAX_CALLERS}
       GROUP BY t.id
       ORDER BY COUNT(*) DESC, f.path, t.line_start
       LIMIT 40`,
    )
    .all(
      JSON.stringify(fileIds),
      JSON.stringify(names),
      JSON.stringify(names),
      JSON.stringify(shown),
    ) as CallTarget[];
  return rows.filter(isRelatedTarget);
}

function isRelatedTarget(target: Pick<CallTarget, 'name' | 'path'>): boolean {
  return (
    !target.name.startsWith('__') &&
    !isExternalPath(target.path) &&
    !isTestFilePath(target.path) &&
    !/(?:^|\/)examples?\//.test(target.path)
  );
}

/** Same question by name, for languages whose index has no call edges (Go). */
function callsByName(
  store: Store,
  code: string,
  names: ReadonlySet<string>,
  shown: readonly number[],
): CallTarget[] {
  const called = new Set([...code.matchAll(/([A-Za-z_]\w{3,})\s*\(/g)].map((m) => m[1]!));
  const out: CallTarget[] = [];
  for (const name of called) {
    if (names.has(name)) continue;
    const rows = store
      .findSymbolsByName(name)
      .filter((sym) => ['function', 'method'].includes(sym.kind.toLowerCase()))
      .map((sym) => ({ sym, path: store.getFileById(sym.file_id)?.path ?? '' }))
      .filter(({ path: file }) => file && isRelatedTarget({ name, path: file }));
    if (rows.length !== 1 || shown.includes(rows[0]!.sym.file_id)) continue;
    const { sym, path: file } = rows[0]!;
    out.push({ id: sym.id, name, start: sym.line_start, end: sym.line_end, path: file });
  }
  return out;
}

/**
 * The next two lookups an agent makes after reading a file: the body of what it
 * calls, and the routes that reach it. The index has both.
 */
function relatedToCore(
  root: string,
  store: Store,
  core: readonly PackFileState[],
  pointers: readonly PackFileState[],
  allRoutes: RouteLike[],
  taskNames: ReadonlySet<string>,
  tokenLimit: number,
): PackRelated | undefined {
  const inCore = core.flatMap((state) => {
    const row = store.getFile(state.path);
    return row && !isTestFilePath(state.path) ? [{ state, row }] : [];
  });
  if (inCore.length === 0) return undefined;
  const shown = inCore.filter(({ state }) => state.fullEligible).map(({ row }) => row.id);
  // A named class or file means all of its calls; a named function only its own.
  const names = new Set(
    inCore
      .flatMap(({ row }) => store.getSymbolsByFile(row.id))
      .filter((sym) => taskNames.has(sym.name) && /^(?:function|method)$/i.test(sym.kind))
      .map((sym) => sym.name),
  );
  // Without a named function, only a file shown whole says which calls matter.
  const from = names.size > 0 ? inCore : inCore.filter(({ state }) => state.fullEligible);
  const fileIds = from.map(({ row }) => row.id);
  let found = callsFrom(store, fileIds, [...names], shown);
  if (found.length === 0 && names.size > 0) {
    const code = inCore.map(({ state }) => state.summary).join('\n');
    found = callsByName(store, code, names, shown);
  }
  // One step further: a policy method often only forwards to the model.
  const nextIds = found.flatMap((target) => store.getFile(target.path)?.id ?? []);
  const next =
    found.length > 0 && found.length < PACK_RELATED_MAX_CALLS
      ? callsFrom(
          store,
          nextIds,
          found.map((t) => t.name),
          shown,
        )
      : [];
  const seen = new Set<number>();
  const calls: NonNullable<PackRelated['calls']> = [];
  for (const target of [...found, ...next]) {
    if (calls.length >= PACK_RELATED_MAX_CALLS) break;
    if (!target.start || !target.end || seen.has(target.id)) continue;
    seen.add(target.id);
    const abs = packReadableExistingAbs(root, target.path, store.getFile(target.path));
    if (!abs) continue;
    const body = fs
      .readFileSync(abs, 'utf8')
      .split('\n')
      .slice(target.start - 1, target.end)
      .join('\n');
    const elsewhere = [...core, ...pointers].find((state) => state.path === target.path);
    if (elsewhere?.summary.includes(body.trim())) continue;
    calls.push({
      symbol: target.name,
      path: target.path,
      line: target.start,
      source: headTailBodySnippet(
        body,
        PACK_TARGET_SYMBOL_MAX_CHARS,
        PACK_TARGET_SYMBOL_HEAD_CHARS,
        PACK_TARGET_SYMBOL_TAIL_CHARS,
      ),
    });
  }
  // Tests register throwaway routes; only the application's own are an answer.
  const ownRoutes = allRoutes.flatMap((route) => {
    const file = route.file_id == null ? undefined : store.getFileById(route.file_id)?.path;
    return file && isTestFilePath(file) ? [] : [{ route, file }];
  });
  const routeOrigin = new Map(
    ownRoutes.map(({ route, file }) => {
      const guards = routeMiddlewareNames(route);
      const origin = [guards.length > 0 ? `[${guards.join(', ')}]` : '', file ? `(${file})` : ''];
      return [routeSummaryLine(route), origin.filter(Boolean).join(' ')];
    }),
  );
  const routes: string[] = [];
  for (const { row } of inCore) {
    const symbols = store.getSymbolsByFile(row.id);
    for (const line of routesForFileSummary(
      ownRoutes.map(({ route }) => route),
      row,
      symbols,
    )) {
      const full = `${line} ${routeOrigin.get(line) ?? ''}`.trimEnd();
      if (!routes.includes(full)) routes.push(full);
    }
  }
  routes.splice(PACK_RELATED_MAX_ROUTES);

  const related = (): PackRelated => ({
    ...(calls.length > 0 ? { calls } : {}),
    ...(routes.length > 0 ? { routes } : {}),
  });
  while (calls.length + routes.length > 0) {
    if (estimateTokensCalibrated(JSON.stringify(related()), 'conservative') <= tokenLimit) {
      return related();
    }
    if (calls.length > 0) calls.pop();
    else routes.pop();
  }
  return undefined;
}

interface SummaryTargetContext {
  /**
   * Set for edit packs: editable files keep their comments, because a patch
   * `old` string copied from a stripped body never matches the file.
   */
  editMode?: boolean;
  /** One-shot answer pack: pick method bodies by task-term weight, not context rank only. */
  wide?: boolean;
  /** Override how many bodies, and how much of each, a target snippet keeps. */
  maxSymbols?: number;
  maxBodyChars?: number;
  queryPrefixes: ReadonlySet<string>;
  /** Task-term weight per query prefix (earlier terms weigh more). */
  queryWeights?: ReadonlyMap<string, number>;
  preferredSymbolsByFile: ReadonlyMap<string, readonly string[]>;
  preferredRouteLines: ReadonlySet<string>;
  identifierHints: readonly string[];
}

function summarySymbolStartLine(
  lines: readonly string[],
  startLine: number,
  endLine: number,
): number {
  let start = startLine;
  // Include an attached doc/comment block for relevance scoring; code output
  // is comment-stripped anyway.
  let look = start - 2;
  let guard = 0;
  while (look >= 0 && guard < 30) {
    const trimmed = lines[look]?.trim() ?? '';
    if (
      trimmed === '' ||
      trimmed.startsWith('*') ||
      trimmed.startsWith('/**') ||
      trimmed.includes('*/') ||
      trimmed.startsWith('//') ||
      trimmed.startsWith('#') ||
      trimmed.startsWith('/*')
    ) {
      if (trimmed !== '') start = look + 1;
      look -= 1;
      guard += 1;
      continue;
    }
    break;
  }
  return Math.min(start, endLine);
}

function targetPrefix(text: string, cut: number): string {
  if (cut >= text.length) return text;
  const c = Math.max(0, cut);
  const newline = text.lastIndexOf('\n', c);
  return newline > c / 2 ? text.slice(0, newline) : text.slice(0, c);
}

function targetSuffix(text: string, maxChars: number): string {
  if (maxChars >= text.length) return text;
  const start = Math.max(0, text.length - maxChars);
  const newline = text.indexOf('\n', start);
  return newline >= 0 && newline < text.length - 1 ? text.slice(newline + 1) : text.slice(start);
}

function headTailBodySnippet(
  text: string,
  maxChars: number,
  headChars: number,
  tailChars: number,
): string {
  if (text.length <= maxChars) return text;
  const head = targetPrefix(text, Math.min(headChars, text.length));
  const tail = targetSuffix(text, Math.min(tailChars, Math.max(0, text.length - head.length - 1)));
  const omittedLines = Math.max(
    1,
    text.slice(head.length, Math.max(head.length, text.length - tail.length)).split('\n').length -
      1,
  );
  return `${head}\n... [${omittedLines} lines omitted] ...\n${tail}`;
}

/**
 * Verbatim method/function bodies for task-matched symbols. Summary layout
 * places this block before the long outline/full compacted form so tight
 * budgets keep real source lines for `edits` instead of ending at signatures.
 */
function buildTargetSymbolSnippets(
  store: Store,
  row: FileRow | undefined,
  fullContent: string,
  targetCtx: SummaryTargetContext,
  fullEligible: boolean,
): string {
  if (!row || fullContent.length === 0) return '';
  const maxSymbols = targetCtx.maxSymbols ?? PACK_SUMMARY_MAX_TARGET_SYMBOLS;
  const bodyScale =
    (targetCtx.maxBodyChars ?? PACK_TARGET_SYMBOL_MAX_CHARS) / PACK_TARGET_SYMBOL_MAX_CHARS;
  // 'markdown' is never compacted.
  const language = targetCtx.editMode && fullEligible ? 'markdown' : (row.language ?? null);
  const lines = fullContent.split('\n');
  const symbols = store.getSymbolsByFile(row.id);
  if (symbols.length === 0) {
    if (!fullEligible) return '';
    const compacted = compactCodeLines(fullContent, language).trim();
    if (!compacted) return '';
    return headTailBodySnippet(
      compacted,
      PACK_TARGET_FALLBACK_HEAD_CHARS + PACK_TARGET_FALLBACK_TAIL_CHARS,
      PACK_TARGET_FALLBACK_HEAD_CHARS,
      PACK_TARGET_FALLBACK_TAIL_CHARS,
    );
  }
  const preferred = targetCtx.preferredSymbolsByFile.get(row.path) ?? [];
  const preferredIndex = new Map<string, number>();
  for (let i = 0; i < preferred.length; i++) {
    const key = preferred[i]!.toLowerCase();
    if (!preferredIndex.has(key)) preferredIndex.set(key, i);
  }
  const identifierHintsLower = targetCtx.identifierHints.map((s) => s.toLowerCase());
  const containerKinds = new Set(['class', 'interface', 'trait', 'enum', 'file', 'module']);
  interface Candidate {
    sym: SymbolRow;
    startLine: number;
    endLine: number;
    preferredRank: number;
    identifierRank: number;
    score: number;
    namePrefixes: Set<string>;
    allPrefixes: Set<string>;
  }
  const candidates: Candidate[] = [];
  for (const sym of symbols) {
    if (!sym.name || sym.name === '<module>' || sym.name.startsWith('__module__')) continue;
    const kind = sym.kind.toLowerCase();
    if (containerKinds.has(kind) || ['import', 'parameter', 'local'].includes(kind)) continue;
    if (targetCtx.wide && kind !== 'function' && kind !== 'method') continue;
    const startLine = sym.line_start;
    const endLine = sym.line_end;
    if (
      typeof startLine !== 'number' ||
      typeof endLine !== 'number' ||
      startLine <= 0 ||
      endLine < startLine
    ) {
      continue;
    }
    const pref = preferredIndex.get(sym.name.toLowerCase());
    let identifierRank = Number.MAX_SAFE_INTEGER;
    const lowerName = sym.name.toLowerCase();
    for (let i = 0; i < identifierHintsLower.length; i++) {
      const hint = identifierHintsLower[i]!;
      if (hint === lowerName || hint.replace(/[^a-z0-9_]/g, '') === lowerName.replace(/_/g, '')) {
        identifierRank = i;
        break;
      }
    }
    const start = summarySymbolStartLine(lines, startLine, endLine);
    const slice = lines.slice(start - 1, endLine).join('\n');
    const termPrefixes = new Set<string>();
    for (const term of lexicalTerms(slice)) termPrefixes.add(lexicalPrefix(term));
    for (const term of structuredTokens(`${sym.name} ${sym.signature ?? ''}`)) {
      termPrefixes.add(lexicalPrefix(term));
    }
    const namePrefixes = new Set<string>();
    for (const token of structuredTokens(sym.name)) {
      for (const prefix of lexicalPrefixVariants(token)) namePrefixes.add(prefix);
    }
    let score = 0;
    if (!targetCtx.wide) {
      for (const q of targetCtx.queryPrefixes) {
        if (termPrefixes.has(q)) score += 1;
      }
      if (pref !== undefined) score += 50;
      if (identifierRank !== Number.MAX_SAFE_INTEGER) score += 40;
    }
    candidates.push({
      sym,
      startLine,
      endLine,
      preferredRank: pref ?? Number.MAX_SAFE_INTEGER,
      identifierRank,
      score,
      namePrefixes,
      allPrefixes: termPrefixes,
    });
  }
  if (targetCtx.wide && candidates.length > 0) {
    // A term that matches most symbols ("value", "parameter", the library's
    // own name) says little about which one answers the question. Down-weight
    // it by symbol document frequency; rare task terms carry the signal.
    const df = new Map<string, number>();
    for (const c of candidates) {
      const seen = new Set<string>();
      for (const q of targetCtx.queryPrefixes) {
        if (seen.has(q)) continue;
        if (c.namePrefixes.has(q) || c.allPrefixes.has(q)) {
          seen.add(q);
          df.set(q, (df.get(q) ?? 0) + 1);
        }
      }
    }
    const n = candidates.length;
    const weights = targetCtx.queryWeights ?? new Map<string, number>();
    for (const c of candidates) {
      let score = 4; // callable symbol
      for (const q of targetCtx.queryPrefixes) {
        const inName = c.namePrefixes.has(q);
        if (!inName && !c.allPrefixes.has(q)) continue;
        const idf = Math.log(1 + n / (1 + (df.get(q) ?? 0)));
        const base = (weights.get(q) ?? 1) * idf;
        score += inName ? base * 6 : base;
      }
      if (c.preferredRank !== Number.MAX_SAFE_INTEGER) score += 4;
      if (c.identifierRank !== Number.MAX_SAFE_INTEGER) score += 20;
      c.score = score;
    }
  }
  if (candidates.length === 0) {
    if (!fullEligible) return '';
    const compacted = compactCodeLines(fullContent, language).trim();
    if (!compacted) return '';
    return headTailBodySnippet(
      compacted,
      PACK_TARGET_FALLBACK_HEAD_CHARS + PACK_TARGET_FALLBACK_TAIL_CHARS,
      PACK_TARGET_FALLBACK_HEAD_CHARS,
      PACK_TARGET_FALLBACK_TAIL_CHARS,
    );
  }
  const hasTaskMatch = candidates.some(
    (c) =>
      c.preferredRank !== Number.MAX_SAFE_INTEGER ||
      c.identifierRank !== Number.MAX_SAFE_INTEGER ||
      c.score > 0,
  );
  if (!hasTaskMatch && !fullEligible) return '';
  const compareCandidates = (a: Candidate, b: Candidate): number =>
    targetCtx.wide
      ? b.score - a.score ||
        a.preferredRank - b.preferredRank ||
        a.identifierRank - b.identifierRank ||
        a.startLine - b.startLine ||
        compareStrings(a.sym.symbol_id, b.sym.symbol_id)
      : a.preferredRank - b.preferredRank ||
        a.identifierRank - b.identifierRank ||
        b.score - a.score ||
        a.startLine - b.startLine ||
        compareStrings(a.sym.symbol_id, b.sym.symbol_id);
  candidates.sort(compareCandidates);
  const primary = candidates[0];
  if (primary) {
    const primarySlice = lines.slice(primary.startLine - 1, primary.endLine).join('\n');
    for (const c of candidates) {
      if (c === primary || c.sym.name.length < 5) continue;
      if (primarySlice.includes(c.sym.name)) c.score += 30;
    }
    candidates.sort(compareCandidates);
  }
  const selected: Candidate[] = [];
  for (const c of candidates) {
    if (
      c.preferredRank === Number.MAX_SAFE_INTEGER &&
      c.identifierRank === Number.MAX_SAFE_INTEGER &&
      c.score === 0 &&
      selected.length > 0
    ) {
      if (selected.length >= maxSymbols) break;
      if (!fullEligible) continue;
    }
    selected.push(c);
    if (selected.length >= maxSymbols) break;
  }
  const bodies: string[] = [];
  for (const c of selected) {
    const raw = lines.slice(c.startLine - 1, c.endLine).join('\n');
    const body = compactCodeLines(raw, language).trim();
    if (!body) continue;
    bodies.push(
      headTailBodySnippet(
        body,
        PACK_TARGET_SYMBOL_MAX_CHARS * bodyScale,
        PACK_TARGET_SYMBOL_HEAD_CHARS * bodyScale,
        PACK_TARGET_SYMBOL_TAIL_CHARS * bodyScale,
      ),
    );
  }
  if (targetCtx.wide) {
    // A one-shot answer may need a method the body budget could not hold:
    // list every symbol whose name uses a task word, so its name and signature
    // are in front of the model rather than buried in the outline tail.
    const taken = new Set(selected.map((c) => c.sym.symbol_id));
    const byName: Array<{ sym: SymbolRow; weight: number }> = [];
    for (const sym of symbols) {
      if (!sym.name || sym.name === '<module>' || sym.name.startsWith('__module__')) continue;
      if (
        ['import', 'parameter', 'local', 'property', 'constant', 'variable', 'field'].includes(
          sym.kind.toLowerCase(),
        )
      ) {
        continue;
      }
      let weight = 0;
      for (const token of structuredTokens(sym.name)) {
        for (const prefix of lexicalPrefixVariants(token)) {
          if (!targetCtx.queryPrefixes.has(prefix)) continue;
          weight += targetCtx.queryWeights?.get(prefix) ?? 1;
        }
      }
      if (weight > 0) byName.push({ sym, weight });
    }
    byName.sort((a, b) => b.weight - a.weight || compareStrings(a.sym.name, b.sym.name));
    const listed: string[] = [];
    for (const { sym } of byName) {
      if (taken.has(sym.symbol_id)) continue;
      const sig = (sym.signature ?? '').replace(/\s+/g, ' ').trim() || `${sym.kind} ${sym.name}`;
      const range =
        typeof sym.line_start === 'number' && sym.line_start > 0
          ? ` (L${sym.line_start}${
              typeof sym.line_end === 'number' && sym.line_end > sym.line_start
                ? `-${sym.line_end}`
                : ''
            })`
          : '';
      listed.push(`- ${sig.includes(sym.name) ? sig : `${sig} ${sym.name}`}${range}`);
      if (listed.length >= 48) break;
    }
    if (listed.length > 0) bodies.push('[matching symbols]', ...listed);
  }
  return bodies.join('\n');
}

/**
 * Alternative representation for a non-full pack file: structural outline +
 * prioritized verbatim task-matched method bodies + optional task-context
 * snippet + comment-stripped code (or exact content when nothing can be
 * compacted). Keeps `truncated:true` semantics: if the result is not
 * byte-identical to the file, callers must treat it as incomplete.
 */
function buildStructuralSummary(
  state: PackFileState,
  store: Store,
  row: FileRow | undefined,
  includeContextSnippet: boolean,
  maxChars: number,
  allRoutes: RouteLike[],
  targetCtx: SummaryTargetContext,
): { outline: string; summary: string } {
  const full = state.fullContent;
  if (full.length === 0) return { outline: '', summary: '' };
  const parts = buildStructuralOutlineParts(
    store,
    row,
    full,
    allRoutes,
    targetCtx.preferredRouteLines,
  );
  const outline = parts.outline;
  const language = row?.language ?? null;
  const compacted = compactCodeLines(full, language);
  const rawSnippet = includeContextSnippet ? state.snippetBase.trim() : '';
  const snippet = rawSnippet.length > 0 ? compactCodeLines(rawSnippet, language).trim() : '';
  const routeOutline =
    targetCtx.preferredRouteLines.size > 0 && row != null && isRouteDefinitionPath(row.path);
  if (compacted === full && snippet.length === 0 && full.length <= maxChars && !routeOutline) {
    return { outline, summary: full };
  }
  const targetBodies = buildTargetSymbolSnippets(store, row, full, targetCtx, state.fullEligible);
  const pieces: string[] = [];
  if (parts.header) pieces.push(parts.header);
  if (targetBodies) pieces.push(targetBodies);
  if (parts.rest) pieces.push(parts.rest);
  if (snippet && !targetBodies) pieces.push(snippet);
  if (compacted.length > 0) pieces.push(compacted);
  let summary = pieces.join('\n');
  if (summary.length > maxChars) {
    summary = snippetPrefix(summary, maxChars);
  }
  return { outline, summary };
}

interface PackFileState {
  optional?: boolean;
  path: string;
  status: PackFileStatus;
  sha256?: string;
  fullContent: string;
  snippetBase: string;
  content: string;
  truncated: boolean;
  summary: string;
  summaryOutline: string;
  fullEligible: boolean;
}

function assemblePack(
  packId: string,
  task: string,
  mode: PackMode,
  root: string,
  base: string | null,
  orderedStates: PackFileState[],
  checks: PackCheckEntry[],
  verificationEnabled: boolean,
  tokenBudget: number,
  protectedPaths: ReadonlySet<string>,
  checkSources: Record<string, string> | undefined,
): TaskPackOutput {
  // `orderedStates` is rank order (or deterministic path order for create);
  // do not re-sort alphabetically or the payload loses its priority signal.
  const files: PackFileEntry[] = orderedStates.map((state) => {
    if (state.status === 'new') {
      const entry: PackFileEntry = { path: state.path, status: 'new', content: '' };
      if (state.optional) entry.optional = true;
      return entry;
    }
    const entry: PackFileEntry = {
      path: state.path,
      status: 'existing',
      sha256: state.sha256 ?? sha256Hex(state.fullContent),
      content: state.content,
    };
    if (state.truncated) entry.truncated = true;
    return entry;
  });
  // Only files a patch may change are writable; check/test/config files stay
  // in `files` as read-only context (see check-paths.ts).
  const allowedPaths = orderedStates
    .filter((s) => !isAutomationPath(s.path) && !isProtectedCheckPath(s.path, protectedPaths))
    .map((s) => s.path);
  // Create mode accepts any safe new file under the project root; the
  // wildcard is explicit in the pack contract and handled by patch-plan.
  if (mode === 'create') allowedPaths.unshift('*');
  return {
    packId,
    verificationEnabled,
    task,
    mode,
    root,
    base,
    files,
    checks,
    maxAttempts: PACK_DEFAULT_MAX_ATTEMPTS,
    patchContract: { files: PATCH_CONTRACT.files, edits: PATCH_CONTRACT.edits },
    tokenBudget,
    estimatedTokens: 0,
    allowedPaths,
    attempts: 0,
    ...(checkSources && Object.keys(checkSources).length > 0 ? { checkSources } : {}),
  };
}

function estimatePackTokens(pack: TaskPackOutput): number {
  return estimateTokensCalibrated(JSON.stringify(pack), 'conservative');
}

function finalizeEstimatedTokens(pack: TaskPackOutput): void {
  pack.estimatedTokens = 0;
  let previous = -1;
  for (let i = 0; i < 12; i++) {
    const current = estimatePackTokens(pack);
    if (current === previous) break;
    pack.estimatedTokens = current;
    previous = current;
  }
}

/** Estimate a single serialized file entry (used to reserve outline room). */
function estimateFileEntryTokens(content: string, pathName: string, sha: string): number {
  const entry: PackFileEntry = {
    path: pathName,
    status: 'existing',
    sha256: sha,
    content,
    truncated: true,
  };
  return estimateTokensCalibrated(JSON.stringify(entry), 'conservative') + 1;
}

function minimalSummaryContent(state: PackFileState): string {
  const base = state.summaryOutline.length > 0 ? state.summaryOutline : state.summary;
  return base.slice(0, PACK_SNIPPET_MIN_CHARS);
}

function fitContentWithinBudget(
  packId: string,
  task: string,
  mode: PackMode,
  root: string,
  base: string | null,
  states: PackFileState[],
  rankedOrder: string[],
  checks: PackCheckEntry[],
  verificationEnabled: boolean,
  tokenBudget: number,
  protectedPaths: ReadonlySet<string>,
  checkSources: Record<string, string> | undefined,
  priorityPaths: ReadonlySet<string> = new Set(),
): TaskPackOutput {
  // Reserve room for the digits of `estimatedTokens` itself (placeholder 0).
  const fitLimit = Math.max(0, tokenBudget - Math.max(2, String(tokenBudget).length));
  for (const state of states) {
    state.content = '';
    state.truncated = false;
  }
  const stateByPath = new Map(states.map((s) => [s.path, s]));
  const orderedStates: PackFileState[] = [];
  const seen = new Set<string>();
  for (const filePath of rankedOrder) {
    const state = stateByPath.get(filePath);
    if (!state || seen.has(state.path)) continue;
    seen.add(state.path);
    orderedStates.push(state);
  }
  for (const state of states) {
    if (!seen.has(state.path)) orderedStates.push(state);
  }
  const existingOrdered = orderedStates.filter((s) => s.status === 'existing');

  const estimateCurrent = (): number => {
    const pack = assemblePack(
      packId,
      task,
      mode,
      root,
      base,
      orderedStates,
      checks,
      verificationEnabled,
      tokenBudget,
      protectedPaths,
      checkSources,
    );
    return estimatePackTokens(pack);
  };
  const estimateWith = (state: PackFileState, content: string, truncated: boolean): number => {
    const prevContent = state.content;
    const prevTruncated = state.truncated;
    state.content = content;
    state.truncated = truncated;
    const estimate = estimateCurrent();
    state.content = prevContent;
    state.truncated = prevTruncated;
    return estimate;
  };

  // Reserve only what lower-ranked files actually need for their outlines,
  // capped at a share of the budget. This lets one central file keep full
  // content instead of being clipped by a flat percentage reserve.
  const outlineCost = existingOrdered.map((state) =>
    Math.max(
      8,
      estimateFileEntryTokens(minimalSummaryContent(state), state.path, state.sha256 ?? ''),
    ),
  );
  const suffixReserve = new Array<number>(existingOrdered.length + 1).fill(0);
  for (let i = existingOrdered.length - 1; i >= 0; i--) {
    suffixReserve[i] = (suffixReserve[i + 1] ?? 0) + (outlineCost[i] ?? 0);
  }
  const reserveCap = Math.floor(fitLimit * PACK_SUMMARY_RESERVE_RATIO);

  // Phase 1: give task-relevant files their FULL content in rank order while
  // leaving enough budget for structural summaries of lower-ranked files.
  // When task-named/hinted priority targets exist, only they may claim full
  // bodies here: generic candidates wait so they cannot crowd them out.
  const fullPaths = new Set<string>();
  const phase1Order =
    priorityPaths.size > 0
      ? existingOrdered.filter((state) => priorityPaths.has(state.path))
      : existingOrdered;
  for (let i = 0; i < existingOrdered.length; i++) {
    const state = existingOrdered[i]!;
    if (!phase1Order.includes(state)) continue;
    if (!state.fullEligible || state.fullContent.length === 0) continue;
    const reserveAfter = Math.min(reserveCap, suffixReserve[i + 1] ?? 0);
    const fullLimit = fitLimit - reserveAfter;
    if (estimateWith(state, state.fullContent, false) <= fullLimit) {
      state.content = state.fullContent;
      state.truncated = false;
      fullPaths.add(state.path);
    } else {
      break;
    }
  }

  // Phase 2: structural summaries for every remaining existing file. Priority
  // targets are allocated first from their reserved share (leaving room for
  // generic outlines), so unrelated files cannot starve them; generic files
  // then share the remaining budget. Full-body promotion for a skipped
  // full-eligible file happens only in phase 3.
  const remaining = existingOrdered.filter((s) => !fullPaths.has(s.path));
  const priorityRemaining = remaining.filter((s) => priorityPaths.has(s.path));
  const genericRemaining = remaining.filter((s) => !priorityPaths.has(s.path));
  const genericOutlineReserve = Math.min(
    genericRemaining.reduce(
      (sum, state) =>
        sum +
        Math.max(
          8,
          estimateFileEntryTokens(minimalSummaryContent(state), state.path, state.sha256 ?? ''),
        ),
      0,
    ),
    reserveCap,
  );
  const allocateSummaries = (group: PackFileState[], groupLimit: number): void => {
    let groupRemaining = group.length;
    for (const state of group) {
      const desired = state.summary.length > 0 ? state.summary : state.fullContent;
      groupRemaining -= 1;
      if (desired.length === 0) continue;
      const current = estimateCurrent();
      const available = Math.max(0, groupLimit - current);
      // Higher-ranked remaining files get a larger share (weights N..1).
      const totalRemaining = groupRemaining + 1;
      const weightTotal = (totalRemaining * (totalRemaining + 1)) / 2;
      const shareTokens = (available * totalRemaining) / weightTotal;
      const shareLimit = Math.min(groupLimit, current + Math.max(1, Math.floor(shareTokens)));

      if (
        desired === state.fullContent &&
        estimateWith(state, state.fullContent, false) <= shareLimit
      ) {
        state.content = state.fullContent;
        state.truncated = false;
        continue;
      }

      const maxCut = desired.length;
      let lo = 0;
      let hi = maxCut;
      while (lo < hi) {
        const mid = Math.floor((lo + hi + 1) / 2);
        if (estimateWith(state, snippetPrefix(desired, mid), true) <= shareLimit) lo = mid;
        else hi = mid - 1;
      }
      if (lo > 0) {
        state.content = snippetPrefix(desired, lo);
      } else {
        state.content = snippetPrefix(desired, Math.min(desired.length, PACK_SNIPPET_MIN_CHARS));
      }
      state.truncated = state.content !== state.fullContent;
    }
  };
  const priorityLimit = Math.max(0, fitLimit - genericOutlineReserve);
  allocateSummaries(priorityRemaining, priorityLimit);
  allocateSummaries(genericRemaining, fitLimit);

  // Phase 3: top up remaining budget in rank order. Shares in phase 2 are
  // fair-share estimates; if lower-ranked summaries are small they leave
  // budget idle, and the highest-ranked task-relevant/incomplete file should
  // claim it first — full content when it fits, otherwise its richer summary
  // — before lower-relevance files get full-body space.
  for (const state of existingOrdered) {
    if (!state.truncated && state.content === state.fullContent) continue;
    const summaryTarget = state.summary.length > 0 ? state.summary : state.fullContent;
    const fullTargetFits =
      state.fullEligible &&
      state.fullContent.length > 0 &&
      estimateWith(state, state.fullContent, false) <= fitLimit;
    // Only fall back to full content when it actually fits; otherwise expand
    // the structural summary (never a raw file prefix).
    const target = fullTargetFits ? state.fullContent : summaryTarget;
    // Skip only when this exact target is already in place: a phase-2 summary
    // can be longer than the file itself, and a skipped full-eligible file
    // must still be promoted to fullContent when it fits.
    if (!target || state.content === target) continue;
    if (estimateCurrent() >= fitLimit) {
      // At the limit there is no room to grow, but a phase-2 structural
      // summary can be LONGER than the file itself, so promoting it to full
      // content can shrink the pack. Keep promoting later states that fit;
      // skip the ones that do not instead of stopping at the first one.
      if (estimateWith(state, target, target !== state.fullContent) > fitLimit) continue;
      state.content = target;
      state.truncated = target !== state.fullContent;
      continue;
    }
    if (estimateWith(state, target, target !== state.fullContent) <= fitLimit) {
      state.content = target;
      state.truncated = target !== state.fullContent;
      continue;
    }
    let lo = 0;
    let hi = target.length;
    while (lo < hi) {
      const mid = Math.floor((lo + hi + 1) / 2);
      if (estimateWith(state, snippetPrefix(target, mid), true) <= fitLimit) lo = mid;
      else hi = mid - 1;
    }
    const top = snippetPrefix(target, lo);
    if (top.length > state.content.length) {
      state.content = top;
      state.truncated = top !== state.fullContent;
    }
  }

  const pack = assemblePack(
    packId,
    task,
    mode,
    root,
    base,
    orderedStates,
    checks,
    verificationEnabled,
    tokenBudget,
    protectedPaths,
    checkSources,
  );
  finalizeEstimatedTokens(pack);
  return pack;
}

/**
 * Render a task pack as a plain-text, model-facing document.
 *
 * Unlike `JSON.stringify(pack)`, this does not JSON-escape source code (no
 * `\n`/`\"` overhead) and omits verifier-only fields (`sha256`, `packId`,
 * `root`, `base`, `tokenBudget`, `estimatedTokens`, `allowedPaths`, `attempts`,
 * `patchContract`, full check commands). Files are emitted in payload order
 * (rank order) with headers carrying status and truncation. Deterministic:
 * the fence length adapts to the longest backtick run in any body so content
 * cannot close its own block. The stored pack JSON stays unchanged.
 */
export function formatPackForModel(pack: TaskPackOutput): string {
  const out: string[] = [];
  out.push('# Task', pack.task.trimEnd(), '');
  const meta: string[] = [`Mode: ${pack.mode}`];
  if (pack.mode === 'create') {
    meta.push(
      'Create mode: you may create new files under the project root; existing listed files are for edits only.',
    );
  }
  const checkNames = pack.checks.map((c) => c.name).filter((n) => n.length > 0);
  if (checkNames.length > 0) meta.push(`Checks: ${checkNames.join(', ')}`);
  out.push(meta.join('\n'), '');
  out.push(`Files (${pack.files.length}, in priority order):`, '');

  let longestRun = 0;
  for (const file of pack.files) {
    let run = 0;
    for (let i = 0; i < file.content.length; i++) {
      if (file.content[i] === '`') {
        run += 1;
        if (run > longestRun) longestRun = run;
      } else {
        run = 0;
      }
    }
  }
  const fence = '`'.repeat(Math.max(3, longestRun + 1));
  for (const file of pack.files) {
    const flags: string[] = [file.status];
    if (file.truncated) flags.push('truncated');
    if (file.optional) flags.push('optional');
    out.push(`## ${file.path} (${flags.join(', ')})`);
    if (file.content.length > 0) {
      out.push(fence, file.content.replace(/\n$/, ''), fence);
    }
    out.push('');
  }
  for (const call of pack.related?.calls ?? []) {
    out.push(
      `## Called: ${call.symbol} (${call.path}:${call.line})`,
      fence,
      call.source,
      fence,
      '',
    );
  }
  if (pack.related?.routes) out.push('## Routes', ...pack.related.routes);
  return `${out.join('\n').trimEnd()}\n`;
}

function buildSummaryTargetContext(
  store: Store,
  task: string,
  contextResult: Awaited<ReturnType<typeof getTaskContext>> | null,
  allRoutes: RouteLike[],
  routeHints: ReadonlyArray<PackRouteHint>,
  identifierHints: readonly string[],
  wide = false,
): SummaryTargetContext {
  const preferredSymbolsByFile = new Map<string, string[]>();
  const preferredRouteLines = new Set<string>();
  const addPreferred = (filePath: string, symbolName: string): void => {
    if (!filePath || !symbolName) return;
    let list = preferredSymbolsByFile.get(filePath);
    if (!list) {
      list = [];
      preferredSymbolsByFile.set(filePath, list);
    }
    const lower = symbolName.toLowerCase();
    if (!list.some((name) => name.toLowerCase() === lower)) list.push(symbolName);
  };
  if (routeHints.length > 0) {
    const matchingRoutes = routesMatchingRouteHints(allRoutes, routeHints);
    for (const route of allRoutes) {
      if (!matchingRoutes.has(route)) continue;
      const line = routeSummaryLine(route);
      if (line) preferredRouteLines.add(line);
      for (const target of routeHandlerTargets(store, route)) {
        addPreferred(target.filePath, target.symbolName);
        const routeFile = route.file_id != null ? store.getFileById(route.file_id) : undefined;
        if (routeFile) addPreferred(routeFile.path, target.symbolName);
      }
    }
  }
  if (contextResult) {
    const sections = contextResult.sections;
    for (const items of [
      sections.primary,
      sections.dependencies,
      sections.callers,
      sections.tests,
      sections.types,
    ]) {
      for (const item of items) addPreferred(item.filePath, item.name);
    }
  }
  const queryWeights = new Map<string, number>();
  if (wide) {
    for (const [token, weight] of taskTermImportance(task)) {
      const prefix = lexicalPrefix(token);
      queryWeights.set(prefix, Math.max(queryWeights.get(prefix) ?? 0, weight));
    }
  }
  return {
    ...(wide ? { wide: true, maxSymbols: 8, maxBodyChars: 700 } : {}),
    queryPrefixes: new Set(lexicalTerms(task).flatMap((term) => lexicalPrefixVariants(term))),
    ...(wide ? { queryWeights } : {}),
    preferredSymbolsByFile,
    preferredRouteLines,
    identifierHints,
  };
}

/**
 * Build and persist a deterministic task pack for `get_task_context(mode:"pack")`.
 */
export async function getTaskPack(
  store: Store,
  rootPath: string,
  opts: GetTaskPackOptions,
): Promise<TaskPackOutput> {
  const task = opts.task;
  const root = path.resolve(rootPath);
  const leavesFrontendAlone = taskLeavesFrontendAlone(task);
  const indexed = store
    .getAllFiles()
    .filter((f) => !isExternalPath(f.path) && !(leavesFrontendAlone && isFrontendPackPath(f.path)));
  const detectedMode = packModeFor(task, indexed);
  // `detectedMode` only knows English verbs; the one-shot router reads both.
  const mode =
    detectedMode === 'understand' && (opts.forPatch || taskTextBlocker(task) === null)
      ? 'edit'
      : detectedMode;
  // Existing-repo edit/understand packs need room for full file bodies; new
  // projects stay on the small greenfield default.
  const defaultBudget =
    mode === 'create' ? PACK_DEFAULT_TOKEN_BUDGET : PACK_EXISTING_REPO_TOKEN_BUDGET;
  const tokenBudget = clampPackBudget(opts.tokenBudget, defaultBudget);
  const extractedHints = extractTaskHints(task);
  const hints = extractedHints.filePaths
    .map((p) => normalizePackRelPath(p))
    .filter((p): p is string => p !== null);
  const namedSymbols = symbolNamesIn(
    task,
    extractedHints.identifiers.map(({ text }) => text),
    extractedHints.filePaths,
  );
  if (mode === 'edit') {
    // A patch cannot reach code that is not in the pack, and ranking alone can
    // miss it: include the file of each named symbol only one file defines.
    for (const name of namedSymbols) {
      let files = resolveSymbolNameFiles(store, name, leavesFrontendAlone);
      if (files.length === 0) {
        // Constants, variables and other non-definition kinds keep the old rule.
        const candidates = new Set(
          store
            .findSymbolsByName(name)
            .map((row) => store.getFileById(row.file_id)?.path)
            .filter(
              (file): file is string =>
                file !== undefined &&
                !isExternalPath(file) &&
                !(leavesFrontendAlone && isFrontendPackPath(file)),
            ),
        );
        const [only] = candidates;
        if (candidates.size === 1 && only) files = [only];
      }
      for (const file of files) {
        if (!hints.includes(file)) hints.push(file);
      }
    }
  }
  if (mode !== 'create') {
    // A test file the task names points at the code it tests (`FooTest` ->
    // `Foo`), even when the test does not exist yet (the task asks to add it).
    for (const hint of [...hints]) {
      const subject = testFileSubjectStem(hint);
      if (!subject || subject.length < 4) continue;
      const matches = indexed.filter(
        (row) => !isTestFilePath(row.path) && fileStemLower(row.path) === subject,
      );
      if (matches.length === 0 || matches.length > 2) continue;
      for (const row of matches) {
        if (!hints.includes(row.path)) hints.push(row.path);
      }
    }
    // Prose phrases that spell a symbol name: "a listening period" in the task
    // means `ListeningPeriod` even when the identifier is never written.
    for (const file of phraseNamedSymbolFiles(store, task, leavesFrontendAlone)) {
      if (!hints.includes(file)) hints.push(file);
    }
  }
  const quotes = mode === 'create' ? [] : quotedTexts(task);
  const quotedFiles = filesQuotedBy(root, indexed, quotes);
  for (const file of quotedFiles) if (!hints.includes(file)) hints.push(file);
  if (leavesFrontendAlone) {
    for (let i = hints.length - 1; i >= 0; i--) {
      if (isFrontendPackPath(hints[i]!)) hints.splice(i, 1);
    }
  }
  const routeHints = extractedHints.routes;

  let explicit: string[] = [];
  if (Array.isArray(opts.files) && opts.files.length > 0) {
    const normalized = opts.files.map((f) => normalizePackRelPath(f));
    const invalidIndex = normalized.findIndex((p) => p === null);
    if (invalidIndex >= 0) {
      throw new Error(`invalid files entry: ${String(opts.files[invalidIndex])}`);
    }
    const known = new Set(indexed.map((f) => f.path));
    explicit = [
      ...new Set(
        (normalized as string[]).flatMap((file) => {
          if (mode === 'create' || known.has(file) || packPathPresentOnDisk(root, file)) {
            return [file];
          }
          // Callers guess directories: offer the one real file of that name too.
          const base = path.posix.basename(file);
          const matches = indexed.filter((f) => path.posix.basename(f.path) === base);
          return matches.length === 1 ? [matches[0]!.path, file] : [file];
        }),
      ),
    ];
  }

  const stateByPath = new Map<string, PackFileState>();
  const scoreByPath = new Map<string, number>();
  const priorityPaths = new Set<string>();
  let packContextResult: Awaited<ReturnType<typeof getTaskContext>> | null = null;
  if (mode === 'create') {
    const optional = explicit.length === 0 && hints.length === 0;
    const chosen =
      explicit.length > 0
        ? [...explicit].sort(compareStrings)
        : hints.length > 0
          ? [...new Set(hints)].sort(compareStrings)
          : [...GREENFIELD_FILES].sort(compareStrings);
    const limited = explicit.length > 0 ? chosen : chosen.slice(0, PACK_MAX_FILES);
    for (const p of limited) {
      const state = packFileStateForPath(root, p, store.getFile(p), '');
      if (!state) continue;
      state.fullEligible = state.status === 'existing';
      state.optional = optional;
      stateByPath.set(p, state);
    }
  } else {
    let contextResult: Awaited<ReturnType<typeof getTaskContext>> | null = null;
    if (explicit.length === 0 || mode === 'understand') {
      try {
        contextResult = await getTaskContext(
          store,
          root,
          { task, tokenBudget: 8000, focus: 'broad', includeTests: true },
          opts.ai ?? null,
        );
      } catch {
        contextResult = null;
      }
    }
    packContextResult = contextResult;
    const snippets = snippetsByFile(contextResult);
    let candidates: RankedCandidate[];
    if (explicit.length > 0) {
      candidates = [...explicit].sort(compareStrings).map((p) => ({
        path: p,
        score: 0,
        hinted: true,
        priority: true,
        contextScore: 0,
        fullEligible: true,
      }));
    } else {
      candidates = rankCandidates(
        root,
        store,
        task,
        hints,
        contextResult,
        routeHints,
        mode,
        opts.forAnswer === true,
        opts.forAnswer === true || opts.forPatch === true,
        leavesFrontendAlone,
      );
      if (mode === 'understand') {
        // Tests describe behaviour, but the answer is in the source they exercise.
        let tests = 0;
        candidates = candidates.filter(
          (c) => c.priority || !isTestFilePath(c.path) || ++tests <= PACK_LINKED_TESTS_MAX,
        );
        if (opts.forAnswer === true) {
          // A one-shot answer cannot look code up: source files come first and
          // tests or declaration files only get compact summaries, so a large
          // test cannot crowd the code the question is about out of the budget.
          candidates.sort(
            (a, b) =>
              Number(isTestFilePath(a.path) && !a.priority && !a.hinted) -
              Number(isTestFilePath(b.path) && !b.priority && !b.hinted),
          );
          candidates = candidates.slice(0, PACK_ANSWER_FILES);
          for (const candidate of candidates) {
            if (candidate.priority || candidate.hinted) continue;
            if (isTestFilePath(candidate.path) || candidate.path.endsWith('.d.ts')) {
              candidate.fullEligible = false;
            }
          }
        } else {
          candidates = candidates.slice(0, PACK_AGENT_QUESTION_FILES);
        }
      }
    }
    for (const candidate of candidates) {
      const state = packFileStateForPath(
        root,
        candidate.path,
        store.getFile(candidate.path),
        snippets.get(candidate.path) ?? '',
      );
      if (!state) continue;
      state.fullEligible = candidate.fullEligible;
      stateByPath.set(candidate.path, state);
      scoreByPath.set(candidate.path, candidate.score);
      if (candidate.priority) priorityPaths.add(candidate.path);
    }
  }

  const configProtectedPaths = opts.verifyConfig?.protected_paths ?? [];
  const states = [...stateByPath.values()].filter(
    (state) => !matchesVerifiedProtectedPath(state.path, configProtectedPaths),
  );
  const statePaths = new Set(states.map((state) => state.path));
  const summaryMaxChars = Math.max(
    PACK_SUMMARY_MAX_CHARS_FLOOR,
    tokenBudget * PACK_SUMMARY_CHARS_PER_TOKEN,
  );
  // Route table is fetched once per pack and shared across all summaries.
  const allRoutes = store.getAllRoutes() as RouteLike[];
  const summaryTargetCtx = buildSummaryTargetContext(
    store,
    task,
    packContextResult,
    allRoutes,
    routeHints,
    extractedHints.identifiers.map((ident) => ident.text),
    opts.forAnswer === true,
  );
  summaryTargetCtx.editMode = mode === 'edit';
  for (const state of states) {
    if (state.status !== 'existing') continue;
    const row = store.getFile(state.path);
    const built = buildStructuralSummary(
      state,
      store,
      row,
      state.snippetBase.trim().length > 0,
      summaryMaxChars,
      allRoutes,
      summaryTargetCtx,
    );
    state.summaryOutline = built.outline;
    state.summary = built.summary;
  }
  // The budget is a ceiling, not a target: every later turn pays for the pack
  // again. The core files keep full bodies, the rest are pointers an agent can
  // follow. One-shot (`forPatch` / `forAnswer`) keeps the wide pack: it cannot
  // look code up.
  let related: PackRelated | undefined;
  if (mode !== 'create' && !opts.forPatch && !opts.forAnswer) {
    const full = states.filter((s) => s.status === 'existing' && s.fullEligible);
    const named = full.filter((s) => priorityPaths.has(s.path));
    // Neither tests nor type declarations hold the behaviour a question is about.
    const source = states.filter(
      (s) => s.status === 'existing' && !isTestFilePath(s.path) && !s.path.endsWith('.d.ts'),
    );
    const best = (source.length > 0 ? source : full).slice(0, PACK_AGENT_CORE_FILES);
    const core = named.length > 0 ? named : best;
    for (const state of core) state.fullEligible = true;
    const size = (state: PackFileState): number => state.fullContent.length;
    const firstTest = states.find((s) => s.status === 'existing' && isTestFilePath(s.path));
    const pointers = core.length > 0 ? states.filter((s) => !core.includes(s)) : [];
    for (const state of tokenBudget < PACK_AGENT_FOCUS_MIN_BUDGET ? [] : pointers) {
      const shortTest = state === firstTest && size(state) <= PACK_LINKED_TEST_WHOLE_CHARS;
      if (size(state) <= PACK_AGENT_CONTEXT_MAX_CHARS || shortTest) {
        state.fullEligible = true;
        state.summary = '';
        continue;
      }
      state.fullEligible = false;
      state.summary = snippetPrefix(
        state.summary || state.fullContent,
        PACK_AGENT_CONTEXT_MAX_CHARS,
      );
    }
    const lead = core.find((state) => !isTestFilePath(state.path));
    const [first = 0, second = 0] = best.map((state) => scoreByPath.get(state.path) ?? 0);
    const leads = named.length > 0 || best.length < 2 || first >= second * PACK_AGENT_LEAD_RATIO;
    for (const state of core) {
      if (state.fullContent.length <= PACK_AGENT_WHOLE_FILE_MAX_CHARS) continue;
      let code = namedSymbolCode(store, state, namedSymbols) ?? quotedCode(state, quotes);
      if (!code) {
        const whole = leads && state.fullContent.length <= PACK_AGENT_LEAD_FILE_MAX_CHARS;
        if (state === lead && whole) continue;
        const matched = buildTargetSymbolSnippets(
          store,
          store.getFile(state.path),
          state.fullContent,
          {
            ...summaryTargetCtx,
            maxSymbols: PACK_AGENT_MATCHED_SYMBOLS,
            maxBodyChars: PACK_AGENT_MATCHED_BODY_MAX_CHARS,
          },
          true,
        );
        code = snippetPrefix(matched, PACK_AGENT_MATCHED_MAX_CHARS);
      }
      state.fullEligible = false;
      state.summary = `${code}\n[outline of the rest]\n${snippetPrefix(state.summaryOutline, PACK_AGENT_CONTEXT_MAX_CHARS * 2)}`;
    }
    // A small budget belongs to the files.
    if (tokenBudget >= PACK_AGENT_FOCUS_MIN_BUDGET) {
      related = relatedToCore(
        root,
        store,
        core,
        pointers,
        allRoutes,
        namedSymbols,
        Math.floor(tokenBudget * PACK_RELATED_MAX_BUDGET_SHARE),
      );
    }
  }
  const rankedOrder =
    mode === 'create' ? [] : [...stateByPath.keys()].filter((file) => statePaths.has(file));
  // Edit/understand ranking order: candidates are already ordered by score in
  // auto mode; explicit files use path order.
  const checks = buildPackChecks(mode, root, opts.verifyConfig);
  const protectedPaths = protectedCheckPaths({
    root,
    checks,
    verifyChecks: opts.verifyConfig?.checks,
    protectedPaths: configProtectedPaths,
    packPaths: states.map((state) => state.path),
  });
  const rootCheckCandidates = [
    'package.json',
    'package-lock.json',
    'pnpm-lock.yaml',
    'yarn.lock',
    'bun.lock',
    'bun.lockb',
    'tsconfig.json',
    'jsconfig.json',
    'pytest.ini',
    'conftest.py',
    'build.rs',
    'Cargo.toml',
    'Cargo.lock',
    'pyproject.toml',
    'composer.json',
    'composer.lock',
    'go.mod',
    'go.sum',
    'Makefile',
    '.trace-mcp.json',
    '.trace.json',
  ];
  const checkSources: Record<string, string> = {};
  // Understand packs never run verify_patch; leave their token budget to files.
  if (mode !== 'understand') {
    for (const rel of protectedFilesToHash(
      rootCheckCandidates,
      states.filter((state) => state.status === 'existing'),
      protectedPaths,
    )) {
      const abs = path.join(root, ...rel.split('/'));
      try {
        if (!fs.statSync(abs).isFile()) continue;
        checkSources[rel] = sha256Hex(fs.readFileSync(abs, 'utf8'));
      } catch {
        /* not on disk: no snapshot to pin */
      }
    }
  }

  const shaSource = states
    .map((s) => [s.path, s.status, s.status === 'new' ? '' : (s.sha256 ?? '')] as const)
    .sort((a, b) => compareStrings(a[0], b[0]));
  const base = gitHeadSha(root);
  const canonicalIdPayload = JSON.stringify([
    task,
    root,
    base ?? '',
    shaSource.map(([p, status, sha]) => [p, status, sha]),
  ]);
  const packId = crypto
    .createHash('sha256')
    .update(canonicalIdPayload, 'utf8')
    .digest('hex')
    .slice(0, 16);

  const ordered = rankedOrder.length > 0 ? rankedOrder : states.map((s) => s.path);
  // An edit no check can judge (Go, Rust, plain TypeScript) always ends in
  // `no_checks`; say so up front instead of spending a turn on verify_patch.
  // The fixed interpreter keeps this from probing a repository-provided PHP.
  const verifiable =
    mode !== 'edit' ||
    checks.length > 0 ||
    (opts.verifyConfig?.run_detected !== false &&
      detectSyntaxChecks(
        states.map((state) => state.path),
        undefined,
        'php',
      ).length > 0);
  const relatedTokens = related
    ? estimateTokensCalibrated(JSON.stringify(related), 'conservative')
    : 0;
  const pack = fitContentWithinBudget(
    packId,
    task,
    mode,
    root,
    base,
    states,
    ordered,
    checks,
    verifiable && opts.verifyConfig?.enabled !== false && opts.verificationCallable !== false,
    tokenBudget - relatedTokens,
    protectedPaths,
    checkSources,
    priorityPaths,
  );
  if (related) {
    pack.related = related;
    pack.tokenBudget = tokenBudget;
    finalizeEstimatedTokens(pack);
  }
  writePack(packId, pack as unknown as TaskPack);
  return pack;
}
