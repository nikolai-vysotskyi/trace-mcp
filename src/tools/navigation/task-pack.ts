/**
 * Deterministic task pack producer for `get_task_context(mode: "pack")`.
 *
 * The pack is the contract between the one-shot delegated workflow and
 * `verify_patch`: it lists the allowed files (ranked by task mentions, graph
 * relevance and entry-point heuristics), their pre-image sha256/content within
 * the token budget, conservative checks, and is persisted to
 * `<trace data dir>/task_packs/<packId>.json` (packId = 16 lowercase hex,
 * deterministic from task + root + base + file hashes). The Rust server
 * mirrors this module byte-for-byte (see
 * `rust/crates/trace-mcp/src/tools/navigation/task_context.rs`).
 */
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import type { EmbeddingService, VectorStore } from '../../ai/interfaces.js';
import type { TraceMcpConfig } from '../../config.js';
import type { FileRow } from '../../db/types.js';
import type { Store } from '../../db/store.js';
import { isSensitiveFile } from '../../utils/security.js';
import { estimateTokens } from '../../utils/token-counter.js';
import {
  DEFAULT_CHECK_TIMEOUT_MS,
  clampTimeoutMs,
  detectPackageScriptChecks,
} from '../verification/checks.js';
import { writePack } from '../verification/pack-store.js';
import type { TaskPack } from '../verification/types.js';
import { classifyIntent, extractTaskHints, getTaskContext } from './task-context.js';

export const PACK_DEFAULT_TOKEN_BUDGET = 3000;
export const PACK_EXISTING_REPO_TOKEN_BUDGET = 16_000;
export const PACK_MIN_TOKEN_BUDGET = 100;
export const PACK_MAX_TOKEN_BUDGET = 30_000;
export const PACK_DEFAULT_MAX_ATTEMPTS = 3;
export const PACK_MAX_FILES = 20;

/** Share of the pack budget reserved for full content of top-ranked files. */
const PACK_FULL_RESERVE_RATIO = 0.65;
/** Compact snippets for non-full files stay within these bounds (UTF-16 chars). */
const PACK_SNIPPET_MIN_CHARS = 160;
const PACK_SNIPPET_MAX_CHARS = 1600;
/** Files larger than this are skipped by the lexical ranker (cost guard). */
const PACK_MAX_RANK_FILE_BYTES = 300_000;

/**
 * Lexical ranking (BM25 over task terms matched to file contents) constants.
 * Mirrored verbatim in Rust (`task_context.rs`).
 */
const LEXICAL_MIN_TOKEN_LEN = 4;
const LEXICAL_PREFIX_LEN = 5;
const LEXICAL_BM25_K1 = 1.2;
const LEXICAL_BM25_B = 0.75;
const LEXICAL_STEM_BONUS = 2.0;
const LEXICAL_SCALE = 10;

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
  'файл',
  'контрол',
  'котор',
  'как',
  'поля',
  'поле',
  'класс',
  'услов',
  'откры',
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
  files: PackFileEntry[];
  checks: PackCheckEntry[];
  maxAttempts: number;
  patchContract: { files: string; edits: string };
  tokenBudget: number;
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

/**
 * Add BM25 lexical scores from task terms over eligible indexed file contents.
 * This lets natural-language (including Russian) tasks surface key files even
 * when no path/route hint resolves (e.g. comprehension questions).
 */
function addLexicalRanking(
  root: string,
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
    let size: number;
    try {
      size = fs.lstatSync(abs).size;
    } catch {
      continue;
    }
    if (size > PACK_MAX_RANK_FILE_BYTES) continue;
    let text: string;
    try {
      text = fs.readFileSync(abs, 'utf8');
    } catch {
      continue;
    }
    const terms = lexicalTerms(text);
    if (terms.length === 0) continue;
    const tf = new Map<string, number>();
    for (const term of terms) {
      const prefix = lexicalPrefix(term);
      tf.set(prefix, (tf.get(prefix) ?? 0) + 1);
    }
    docs.set(row.path, { tf, len: terms.length });
  }
  if (docs.size === 0) return;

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
    add(filePath, Math.round(score * LEXICAL_SCALE));
  }
}

function rankCandidates(
  root: string,
  store: Store,
  task: string,
  hints: string[],
  contextResult: Awaited<ReturnType<typeof getTaskContext>> | null,
): string[] {
  const allIndexed = store.getAllFiles().filter((f) => !isExternalPath(f.path));
  const indexed = allIndexed.filter((f) => !isRejectedPackPath(f.path, f));
  const indexedPaths = indexed.map((f) => f.path);
  const indexedSet = new Set(indexedPaths);
  const scores = new Map<string, number>();
  const add = (p: string, s: number): void => {
    scores.set(p, (scores.get(p) ?? 0) + s);
  };

  // Explicit file mentions in the task: exact path, unique suffix match, disk
  // file, or (else) a plausible new file the task names.
  for (const hint of hints) {
    const hintRow = store.getFile(hint);
    if (isRejectedPackPath(hint, hintRow)) continue;
    if (indexedSet.has(hint)) {
      add(hint, 1000);
      continue;
    }
    const suffixMatches = indexedPaths.filter((p) => p.endsWith(`/${hint}`));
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

  const taskLower = task.toLowerCase();
  const taskTokens = new Set(taskLower.split(/[^a-z0-9_]+/).filter(Boolean));
  const scoredSections = new Set<string>();
  for (const entry of indexed) {
    const base = path.posix.basename(entry.path).toLowerCase();
    const stem = base.includes('.') ? base.slice(0, base.lastIndexOf('.')) : base;
    if (base.length > 0 && taskLower.includes(base)) add(entry.path, 500);
    else if (stem.length >= 4 && taskTokens.has(stem)) add(entry.path, 300);
    if (ENTRY_BASENAMES.has(base)) add(entry.path, 20);
  }

  addLexicalRanking(root, indexed, task, add);

  if (contextResult) {
    const sections: Array<[Array<{ filePath: string }>, number]> = [
      [contextResult.sections.primary, 120],
      [contextResult.sections.dependencies, 60],
      [contextResult.sections.callers, 50],
      [contextResult.sections.tests, 40],
      [contextResult.sections.types, 40],
    ];
    for (const [items, weight] of sections) {
      for (const item of items) {
        const file = item.filePath;
        if (!file || isExternalPath(file)) continue;
        if (isRejectedPackPath(file, store.getFile(file))) continue;
        const key = `${weight}\u0000${file}`;
        if (scoredSections.has(key)) continue;
        scoredSections.add(key);
        add(file, weight);
      }
    }
  }

  const ranked: RankedCandidate[] = [...scores.entries()]
    .map(([p, score]) => ({ path: p, score }))
    .filter((c) => c.score > 0)
    .sort((a, b) => b.score - a.score || compareStrings(a.path, b.path));
  const selected = ranked.slice(0, PACK_MAX_FILES).map((c) => c.path);
  if (selected.length > 0) return selected;

  // No task signal at all: prefer entry points, then path order.
  const fallback = indexed
    .map((f) => f.path)
    .sort((a, b) => {
      const aBase = path.posix.basename(a).toLowerCase();
      const bBase = path.posix.basename(b).toLowerCase();
      const aEntry = ENTRY_BASENAMES.has(aBase) ? 0 : 1;
      const bEntry = ENTRY_BASENAMES.has(bBase) ? 0 : 1;
      return aEntry - bEntry || compareStrings(a, b);
    });
  return fallback.slice(0, Math.min(3, PACK_MAX_FILES));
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

interface PackFileState {
  path: string;
  status: PackFileStatus;
  sha256?: string;
  fullContent: string;
  snippetBase: string;
  content: string;
  truncated: boolean;
}

function assemblePack(
  packId: string,
  task: string,
  mode: PackMode,
  root: string,
  base: string | null,
  states: PackFileState[],
  checks: PackCheckEntry[],
  tokenBudget: number,
): TaskPackOutput {
  const sorted = [...states].sort((a, b) => compareStrings(a.path, b.path));
  const files: PackFileEntry[] = sorted.map((state) => {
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
    allowedPaths: sorted.map((s) => s.path),
    attempts: 0,
  };
}

function estimatePackTokens(pack: TaskPackOutput): number {
  return estimateTokens(JSON.stringify(pack));
}

function finalizeEstimatedTokens(pack: TaskPackOutput): void {
  pack.estimatedTokens = 0;
  let previous = -1;
  for (let i = 0; i < 8; i++) {
    const current = estimatePackTokens(pack);
    if (current === previous) break;
    pack.estimatedTokens = current;
    previous = current;
  }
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
  // Reserve two tokens for the digits of `estimatedTokens` itself (placeholder 0).
  const fitLimit = Math.max(0, tokenBudget - 2);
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
    const pack = assemblePack(packId, task, mode, root, base, states, checks, tokenBudget);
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

  // Phase 1: give top-ranked files their FULL content while staying within the
  // reserved share of the budget, so lower-ranked files still get snippets.
  const reserveLimit = Math.floor(fitLimit * PACK_FULL_RESERVE_RATIO);
  const fullPaths = new Set<string>();
  for (const state of existingOrdered) {
    if (state.fullContent.length === 0) continue;
    if (estimateWith(state, state.fullContent, false) <= reserveLimit) {
      state.content = state.fullContent;
      state.truncated = false;
      fullPaths.add(state.path);
    }
  }

  // Phase 2: compact head/outline snippets for every remaining existing file.
  // Never leave a truncated file with empty content: fall back to a minimal
  // (still meaningful) head snippet when the budget cannot hold more.
  const remaining = existingOrdered.filter((s) => !fullPaths.has(s.path));
  let remainingCount = remaining.length;
  for (const state of remaining) {
    const desired =
      mode === 'understand' && state.snippetBase.length > 0 ? state.snippetBase : state.fullContent;
    remainingCount -= 1;
    if (desired.length === 0) continue;
    const available = fitLimit - estimateCurrent();
    const shareTokens =
      remainingCount > 0 ? Math.max(0, available) / (remainingCount + 1) : Math.max(0, available);
    const shareChars = Math.floor((shareTokens * 4) / 1.15);
    const capChars = Math.min(PACK_SNIPPET_MAX_CHARS, Math.max(PACK_SNIPPET_MIN_CHARS, shareChars));
    const maxCut = Math.min(desired.length, capChars);
    let lo = 0;
    let hi = maxCut;
    while (lo < hi) {
      const mid = Math.floor((lo + hi + 1) / 2);
      if (estimateWith(state, snippetPrefix(desired, mid), true) <= fitLimit) lo = mid;
      else hi = mid - 1;
    }
    if (lo > 0) {
      state.content = snippetPrefix(desired, lo);
      state.truncated = state.content !== state.fullContent;
    } else {
      // Even the smallest fitting prefix is impossible (budget below envelope):
      // still emit a non-empty head, and `estimatedTokens` reflects payload.
      state.content = snippetPrefix(desired, Math.min(desired.length, PACK_SNIPPET_MIN_CHARS));
      state.truncated = state.content !== state.fullContent;
    }
  }

  const pack = assemblePack(packId, task, mode, root, base, states, checks, tokenBudget);
  finalizeEstimatedTokens(pack);
  return pack;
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
  const hints = extractTaskHints(task)
    .filePaths.map((p) => normalizePackRelPath(p))
    .filter((p): p is string => p !== null);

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
          : [...GREENFIELD_FILES];
    const limited = explicit.length > 0 ? chosen : chosen.slice(0, PACK_MAX_FILES);
    for (const p of limited) {
      const state = packFileStateForPath(root, p, store.getFile(p), '');
      if (state) stateByPath.set(p, state);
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
    const snippets =
      mode === 'understand' ? snippetsByFile(contextResult) : new Map<string, string>();
    let candidates: string[];
    if (explicit.length > 0) {
      candidates = [...explicit].sort(compareStrings);
    } else {
      candidates = rankCandidates(root, store, task, hints, contextResult);
    }
    for (const p of candidates) {
      const state = packFileStateForPath(root, p, store.getFile(p), snippets.get(p) ?? '');
      if (state) stateByPath.set(p, state);
    }
  }

  const states = [...stateByPath.values()];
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
