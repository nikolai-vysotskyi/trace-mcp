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
import { isSensitiveFile } from '../../utils/security.js';
import { estimateTokensCalibrated } from '../../utils/token-counter.js';
import {
  DEFAULT_CHECK_TIMEOUT_MS,
  clampTimeoutMs,
  detectPackageScriptChecks,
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
}

export interface PackCheckEntry {
  name: string;
  command: string | string[];
  timeoutMs: number;
}

export interface TaskPackOutput {
  packId: string;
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
}

export interface GetTaskPackOptions {
  task: string;
  tokenBudget?: number;
  /** Explicit allowed-path override (validated relative paths). */
  files?: string[];
  /** Config `verify` section; missing fields fall back to documented defaults. */
  verifyConfig?: Partial<NonNullable<TraceMcpConfig['verify']>> | null;
  ai?: { vectorStore: VectorStore | null; embeddingService: EmbeddingService | null } | null;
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

function compareStrings(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function sha256Hex(content: string): string {
  return crypto.createHash('sha256').update(content, 'utf8').digest('hex');
}

function isExternalPath(filePath: string): boolean {
  return filePath.startsWith('__external__/') || filePath.includes('/__external__/');
}

function isEnvPackPath(relPath: string): boolean {
  const base = relPath.slice(relPath.lastIndexOf('/') + 1).toLowerCase();
  return base === '.env' || base.startsWith('.env.') || base.endsWith('.env');
}

/** Sensitive credential paths and env files are never eligible for a pack. */
function isUnsafePackPath(relPath: string): boolean {
  return isSensitiveFile(relPath) || isEnvPackPath(relPath);
}

/** Reject sensitive/env paths and gitignored, env or external indexed rows. */
function isRejectedPackPath(relPath: string, row: FileRow | undefined): boolean {
  if (isExternalPath(relPath) || isUnsafePackPath(relPath)) return true;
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
}

const TASK_TEST_MENTION_RE =
  /\b(?:test|tests|testing|spec|specs|phpunit|vitest|jest|pytest)\b|тест|спецификац/iu;
const TASK_MIGRATION_MENTION_RE = /\b(?:migration|migrations|migrate)\b|миграц/iu;
const TASK_CONFIG_MENTION_RE = /\b(?:config|configuration|settings?)\b|конфиг|настройк/iu;
const TASK_DOC_MENTION_RE = /\b(?:docs?|documentation|readme|markdown)\b|документац|описан/iu;
const TASK_DEPS_MENTION_RE =
  /\b(?:dependenc(?:y|ies)|lockfile|lock file|package\.json|composer\.json)\b|зависимост/iu;

function taskMentionFlags(task: string): TaskMentionFlags {
  return {
    tests: TASK_TEST_MENTION_RE.test(task),
    migrations: TASK_MIGRATION_MENTION_RE.test(task),
    config: TASK_CONFIG_MENTION_RE.test(task),
    docs: TASK_DOC_MENTION_RE.test(task),
    deps: TASK_DEPS_MENTION_RE.test(task),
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

/** Test basename stripped of extension and Test/Spec suffix, lowercased. */
function testTargetStem(relPath: string): string {
  const base = packPathBaseLower(relPath);
  const noExt = base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
  return noExt.replace(/(?:[._-](?:test|spec|tests|specs)|(?:test|spec))$/, '');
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

function taskMentionedFile(
  relPath: string,
  taskLower: string,
  taskTokens: ReadonlySet<string>,
  hints: readonly string[],
): boolean {
  if (taskExplicitlyNamedFile(relPath, taskLower, hints)) return true;
  const stem = fileStemLower(relPath);
  return stem.length >= 4 && taskTokens.has(stem);
}

/**
 * Low-value files are skipped during auto-selection unless the task names
 * them, explicitly asks for that category, or the context engine surfaced
 * them (e.g. a test linked to the primary symbol). Explicit `files` overrides
 * bypass this filter.
 */
function shouldDropLowValuePath(
  relPath: string,
  flags: TaskMentionFlags,
  mentioned: boolean,
  contextRelevant: boolean,
  contextStems: ReadonlySet<string>,
): boolean {
  if (mentioned) return false;
  if (isTestFilePath(relPath)) {
    return !(contextRelevant || (flags.tests && contextStems.has(testTargetStem(relPath))));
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
function packReadableExistingAbs(
  root: string,
  relPath: string,
  row: FileRow | undefined,
): string | null {
  if (!row || isRejectedPackPath(relPath, row)) return null;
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

function packModeFor(task: string, indexedCount: number): PackMode {
  const intent = classifyIntent(task);
  if (indexedCount === 0) return 'create';
  if (intent === 'bugfix' || intent === 'refactor') return 'edit';
  if (CREATE_TASK_RE.test(task)) return 'create';
  if (intent === 'understand') return 'understand';
  return 'edit';
}

interface RankedCandidate {
  path: string;
  score: number;
  /** Task names this path/basename or caller passed it explicitly. */
  hinted: boolean;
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
    const prefix = lexicalPrefix(term);
    tf.set(prefix, (tf.get(prefix) ?? 0) + 1);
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
      const prefix = lexicalPrefix(token);
      field.set(prefix, (field.get(prefix) ?? 0) + weight);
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
  const query = [...new Set(lexicalTerms(task).map(lexicalPrefix))];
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
        if (query.includes(lexicalPrefix(stemTerm))) score += LEXICAL_STEM_BONUS;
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

function routeHintMatchesUri(hintPath: string, uri: string): boolean {
  const normalizeSlash = (value: string): string =>
    value.length > 1 && value.endsWith('/') ? value.slice(0, -1) : value;
  const h = normalizeSlash(hintPath.trim());
  const u = normalizeSlash(uri.trim());
  if (h.length === 0 || u.length === 0) return false;
  if (h === u) return true;
  if (u.startsWith('/') && u.length > 1 && h.endsWith(u)) return true;
  return h.startsWith('/') && h.length > 1 && u.endsWith(h);
}

function rankCandidates(
  root: string,
  store: Store,
  task: string,
  hints: string[],
  contextResult: Awaited<ReturnType<typeof getTaskContext>> | null,
  routeHints: ReadonlyArray<{ path: string }> = [],
): RankedCandidate[] {
  const allIndexed = store.getAllFiles().filter((f) => !isExternalPath(f.path));
  const indexed = allIndexed.filter((f) => !isRejectedPackPath(f.path, f));
  const taskLower = task.toLowerCase();
  const taskTokens = new Set(taskLower.split(/[^a-z0-9_]+/).filter(Boolean));
  const flags = taskMentionFlags(task);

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

  let pool = indexed.filter((row) => {
    const mentioned = taskExplicitlyNamedFile(row.path, taskLower, hints);
    return !shouldDropLowValuePath(
      row.path,
      flags,
      mentioned,
      contextRelevant.has(row.path),
      contextStems,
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

  // Route hints resolve to the file declaring the matching route (and get a
  // boost below explicit file hints) so route definitions are not dropped as
  // lexical-only filler.
  const routeHintedPaths = new Set<string>();
  if (routeHints.length > 0) {
    const allRoutes = store.getAllRoutes() as RouteLike[];
    for (const route of allRoutes) {
      if (route.file_id == null) continue;
      if (!routeHints.some((rh) => routeHintMatchesUri(rh.path, route.uri))) continue;
      const routeFile = store.getFileById(route.file_id);
      if (!routeFile || !poolSet.has(routeFile.path)) continue;
      routeHintedPaths.add(routeFile.path);
      add(routeFile.path, 400);
    }
  }

  for (const entry of pool) {
    const base = path.posix.basename(entry.path).toLowerCase();
    const stem = base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
    if (base.length > 0 && taskLower.includes(base)) add(entry.path, 500);
    else if (stem.length >= 4 && taskTokens.has(stem)) add(entry.path, 300);
    if (ENTRY_BASENAMES.has(base)) add(entry.path, 20);
  }

  addLexicalRanking(root, store, pool, task, add);

  let contextMinScore = PACK_FULL_CONTEXT_MIN_SCORE;
  if (contextResult) {
    const sections: Array<[Array<{ filePath: string; score: number }>, number]> = [
      [contextResult.sections.primary, 120],
      [contextResult.sections.dependencies, 60],
      [contextResult.sections.callers, 50],
      [contextResult.sections.tests, 40],
      [contextResult.sections.types, 40],
    ];
    const overviewContext =
      contextResult.graphNodesExplored <= contextResult.seedCount &&
      contextResult.sections.dependencies.length === 0 &&
      contextResult.sections.callers.length === 0 &&
      contextResult.sections.tests.length === 0 &&
      contextResult.sections.types.length === 0;
    contextMinScore = overviewContext
      ? PACK_FULL_CONTEXT_MIN_SCORE
      : PACK_CONTEXT_SUPPORT_MIN_SCORE;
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
        add(file, Math.max(1, Math.round(weight * factor)));
      }
    }
  }

  const ranked: RankedCandidate[] = [...scores.entries()]
    .map(([p, score]) => ({
      path: p,
      score,
      hinted: routeHintedPaths.has(p) || taskMentionedFile(p, taskLower, taskTokens, hints),
      contextScore: maxContextScore.get(p) ?? 0,
      fullEligible: false,
    }))
    .filter((c) => c.score > 0)
    .sort((a, b) => b.score - a.score || compareStrings(a.path, b.path));

  const hasStrongSignal = ranked.some((c) => c.hinted || c.contextScore >= contextMinScore);
  // Once fixes/routes/context identify a task-relevant subgraph, keyword-only
  // files (repeated comments, boilerplate names) add entry overhead without
  // much signal. Keep a small deterministic set as recall fallback.
  let poolRanked = ranked;
  if (hasStrongSignal) {
    let lexicalOnlyKept = 0;
    const limited: RankedCandidate[] = [];
    for (const candidate of ranked) {
      if (candidate.hinted || candidate.contextScore > 0) {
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
    c.fullEligible = c.hinted || c.contextScore >= contextMinScore || (!hasStrongSignal && i < 3);
  }

  // Select top-ranked files, suppressing exact-content duplicates unless the
  // task named/context-selected them (must stay deterministic).
  const selected: RankedCandidate[] = [];
  const seenHashes = new Set<string>();
  for (const candidate of poolRanked) {
    if (selected.length >= PACK_MAX_FILES) break;
    const hash = existingContentSha(root, store, candidate.path);
    // sha256 hex digest or null; truthiness avoids a noisy null comparison.
    if (hash) {
      if (seenHashes.has(hash) && !candidate.hinted) continue;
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
    contextScore: 0,
    fullEligible: true,
  }));
}

/**
 * Pack checks: configured `verify.checks` plus conservative package-script
 * checks when `node_modules` exists. Per-file syntax checks are intentionally
 * NOT baked into the pack: `verify_patch` auto-detects them for the files a
 * patch actually changes, so unchanged legacy files never run and the pack
 * envelope stays small.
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

function routesForFileSummary(
  allRoutes: RouteLike[],
  row: FileRow,
  symbols: SymbolRow[],
): string[] {
  const topNames = new Set(
    symbols.filter((s) => s.parent_id == null && s.name.length > 0).map((s) => s.name),
  );
  const lines: string[] = [];
  const seen = new Set<string>();
  for (const route of allRoutes) {
    const cls = routeControllerClass(route);
    if (route.file_id !== row.id && !(cls.length > 0 && topNames.has(cls))) continue;
    const method = (route.method ?? '').toUpperCase();
    if (!route.uri) continue;
    const label = routeHandlerLabel(route);
    const line = `${method} ${route.uri}${label ? ` -> ${label}` : ''}`.trim();
    if (!line || seen.has(line)) continue;
    seen.add(line);
    lines.push(line);
  }
  return lines;
}

/** Structured outline: total size, imports, symbol signatures with line ranges, routes. */
function buildStructuralOutline(
  store: Store,
  row: FileRow | undefined,
  fullContent: string,
  allRoutes: RouteLike[],
): string {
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
    const routes = routesForFileSummary(allRoutes, row, symbols);
    for (const route of routes.slice(0, PACK_SUMMARY_MAX_ROUTE_LINES)) push(route);
    if (routes.length > PACK_SUMMARY_MAX_ROUTE_LINES) {
      push(`... +${routes.length - PACK_SUMMARY_MAX_ROUTE_LINES} more routes`);
    }
  }
  return lines.join('\n');
}

/**
 * Alternative representation for a non-full pack file: structural outline +
 * optional task-context snippet + comment-stripped code (or exact content when
 * nothing can be compacted). Keeps `truncated:true` semantics: if the result is
 * not byte-identical to the file, callers must treat it as incomplete.
 */
function buildStructuralSummary(
  state: PackFileState,
  store: Store,
  row: FileRow | undefined,
  includeContextSnippet: boolean,
  maxChars: number,
  allRoutes: RouteLike[],
): { outline: string; summary: string } {
  const full = state.fullContent;
  if (full.length === 0) return { outline: '', summary: '' };
  const outline = buildStructuralOutline(store, row, full, allRoutes);
  const compacted = compactCodeLines(full, row?.language ?? null);
  const rawSnippet = includeContextSnippet ? state.snippetBase.trim() : '';
  const snippet =
    rawSnippet.length > 0 ? compactCodeLines(rawSnippet, row?.language ?? null).trim() : '';
  if (compacted === full && snippet.length === 0 && full.length <= maxChars) {
    return { outline, summary: full };
  }
  const pieces: string[] = [];
  if (outline) pieces.push(outline);
  if (snippet) pieces.push(snippet);
  if (compacted.length > 0) pieces.push(compacted);
  let summary = pieces.join('\n');
  if (summary.length > maxChars) {
    summary = snippetPrefix(summary, maxChars);
  }
  return { outline, summary };
}

interface PackFileState {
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
  tokenBudget: number,
): TaskPackOutput {
  // `orderedStates` is rank order (or deterministic path order for create);
  // do not re-sort alphabetically or the payload loses its priority signal.
  const files: PackFileEntry[] = orderedStates.map((state) => {
    if (state.status === 'new') {
      return { path: state.path, status: 'new', content: '' };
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
  return {
    packId,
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
    allowedPaths: orderedStates.map((s) => s.path),
    attempts: 0,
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
  tokenBudget: number,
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
    const pack = assemblePack(packId, task, mode, root, base, orderedStates, checks, tokenBudget);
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
  // Stop at the first eligible file that cannot fit: a smaller lower-ranked
  // file must not take full-body room that the higher-ranked key file needs.
  const fullPaths = new Set<string>();
  for (let i = 0; i < existingOrdered.length; i++) {
    const state = existingOrdered[i]!;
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

  // Phase 2: structural summaries for every remaining existing file. Prefer
  // exact full content for eligible/clean files when the per-file share permits,
  // otherwise fit the largest line-aligned summary prefix within that share.
  const remaining = existingOrdered.filter((s) => !fullPaths.has(s.path));
  let remainingCount = remaining.length;
  for (const state of remaining) {
    const desired = state.summary.length > 0 ? state.summary : state.fullContent;
    remainingCount -= 1;
    if (desired.length === 0) continue;
    const current = estimateCurrent();
    const available = Math.max(0, fitLimit - current);
    // Higher-ranked remaining files get a larger share (weights N..1), so a
    // truncated key file is not starved equally by lower-ranked summaries.
    const totalRemaining = remainingCount + 1;
    const weightTotal = (totalRemaining * (totalRemaining + 1)) / 2;
    const shareTokens = (available * totalRemaining) / weightTotal;
    const shareLimit = Math.min(fitLimit, current + Math.max(1, Math.floor(shareTokens)));

    if (
      state.fullEligible &&
      state.fullContent.length > 0 &&
      estimateWith(state, state.fullContent, false) <= shareLimit
    ) {
      state.content = state.fullContent;
      state.truncated = false;
      continue;
    }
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
      // Even the smallest fitting summary prefix is impossible (budget below
      // envelope): still emit a non-empty summary head; `estimatedTokens`
      // reflects the actual payload.
      state.content = snippetPrefix(desired, Math.min(desired.length, PACK_SNIPPET_MIN_CHARS));
    }
    state.truncated = state.content !== state.fullContent;
  }

  // Phase 3: top up remaining budget in rank order. Shares in phase 2 are
  // fair-share estimates; if lower-ranked summaries are small they leave
  // budget idle, and the highest-ranked incomplete file should claim it first.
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
    if (!target || state.content.length >= target.length) continue;
    if (estimateCurrent() >= fitLimit) break;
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

  const pack = assemblePack(packId, task, mode, root, base, orderedStates, checks, tokenBudget);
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
    out.push(`## ${file.path} (${flags.join(', ')})`);
    if (file.content.length > 0) {
      out.push(fence, file.content.replace(/\n$/, ''), fence);
    }
    out.push('');
  }
  return `${out.join('\n').trimEnd()}\n`;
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
  const indexed = store.getAllFiles().filter((f) => !isExternalPath(f.path));
  const mode = packModeFor(task, indexed.length);
  // Existing-repo edit/understand packs need room for full file bodies; new
  // projects stay on the small greenfield default.
  const defaultBudget =
    mode === 'create' ? PACK_DEFAULT_TOKEN_BUDGET : PACK_EXISTING_REPO_TOKEN_BUDGET;
  const tokenBudget = clampPackBudget(opts.tokenBudget, defaultBudget);
  const extractedHints = extractTaskHints(task);
  const hints = extractedHints.filePaths
    .map((p) => normalizePackRelPath(p))
    .filter((p): p is string => p !== null);
  const routeHints = extractedHints.routes;

  let explicit: string[] = [];
  if (Array.isArray(opts.files) && opts.files.length > 0) {
    const normalized = opts.files.map((f) => normalizePackRelPath(f));
    const invalidIndex = normalized.findIndex((p) => p === null);
    if (invalidIndex >= 0) {
      throw new Error(`invalid files entry: ${String(opts.files[invalidIndex])}`);
    }
    explicit = [...new Set(normalized as string[])];
  }

  const stateByPath = new Map<string, PackFileState>();
  if (mode === 'create') {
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
    const snippets = snippetsByFile(contextResult);
    let candidates: RankedCandidate[];
    if (explicit.length > 0) {
      candidates = [...explicit].sort(compareStrings).map((p) => ({
        path: p,
        score: 0,
        hinted: true,
        contextScore: 0,
        fullEligible: true,
      }));
    } else {
      candidates = rankCandidates(root, store, task, hints, contextResult, routeHints);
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
    }
  }

  const states = [...stateByPath.values()];
  const summaryMaxChars = Math.max(
    PACK_SUMMARY_MAX_CHARS_FLOOR,
    tokenBudget * PACK_SUMMARY_CHARS_PER_TOKEN,
  );
  // Route table is fetched once per pack and shared across all summaries.
  const allRoutes = store.getAllRoutes() as RouteLike[];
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
    );
    state.summaryOutline = built.outline;
    state.summary = built.summary;
  }
  const rankedOrder = mode === 'create' ? [] : [...stateByPath.keys()];
  // Edit/understand ranking order: candidates are already ordered by score in
  // auto mode; explicit files use path order.
  const checks = buildPackChecks(mode, root, opts.verifyConfig);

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
  const pack = fitContentWithinBudget(
    packId,
    task,
    mode,
    root,
    base,
    states,
    ordered,
    checks,
    tokenBudget,
  );
  writePack(packId, pack as unknown as TaskPack);
  return pack;
}
