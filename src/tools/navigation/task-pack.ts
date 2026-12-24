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
  detectSyntaxChecks,
} from '../verification/checks.js';
import { writePack } from '../verification/pack-store.js';
import type { TaskPack } from '../verification/types.js';
import { classifyIntent, extractTaskHints, getTaskContext } from './task-context.js';

export const PACK_DEFAULT_TOKEN_BUDGET = 3000;
export const PACK_MIN_TOKEN_BUDGET = 100;
export const PACK_MAX_TOKEN_BUDGET = 30_000;
export const PACK_DEFAULT_MAX_ATTEMPTS = 3;
export const PACK_MAX_FILES = 12;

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

export function clampPackBudget(value: number | undefined): number {
  const n =
    typeof value === 'number' && Number.isFinite(value)
      ? Math.round(value)
      : PACK_DEFAULT_TOKEN_BUDGET;
  if (n < PACK_MIN_TOKEN_BUDGET) return PACK_MIN_TOKEN_BUDGET;
  if (n > PACK_MAX_TOKEN_BUDGET) return PACK_MAX_TOKEN_BUDGET;
  return n;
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
    else if (stem.length > 1 && taskTokens.has(stem)) add(entry.path, 300);
    if (ENTRY_BASENAMES.has(base)) add(entry.path, 20);
  }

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

function buildPackChecks(
  mode: PackMode,
  filePaths: string[],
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
    for (const detected of detectSyntaxChecks(filePaths)) {
      push({
        name: detected.name,
        command: detected.command,
        timeoutMs: defaultTimeout,
      });
    }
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
  for (const state of states) state.content = '';
  const stateByPath = new Map(states.map((s) => [s.path, s]));

  const fits = (state: PackFileState, content: string, truncated: boolean): boolean => {
    const prevContent = state.content;
    const prevTruncated = state.truncated;
    state.content = content;
    state.truncated = truncated;
    const pack = assemblePack(packId, task, mode, root, base, states, checks, tokenBudget);
    const estimate = estimatePackTokens(pack);
    state.content = prevContent;
    state.truncated = prevTruncated;
    return estimate <= fitLimit;
  };

  const applyTruncated = (state: PackFileState, text: string): void => {
    const len = text.length;
    if (!fits(state, snippetPrefix(text, 0), true)) {
      state.content = '';
      state.truncated = true;
      return;
    }
    let lo = 0;
    let hi = len;
    while (lo < hi) {
      const mid = Math.floor((lo + hi + 1) / 2);
      if (fits(state, snippetPrefix(text, mid), true)) lo = mid;
      else hi = mid - 1;
    }
    state.content = snippetPrefix(text, lo);
    state.truncated = true;
  };

  for (const filePath of rankedOrder) {
    const state = stateByPath.get(filePath);
    if (!state || state.status === 'new') continue;
    if (mode === 'understand') {
      const desired = state.snippetBase.length > 0 ? state.snippetBase : state.fullContent;
      if (desired === state.fullContent) {
        if (fits(state, desired, false)) {
          state.content = desired;
          state.truncated = false;
        } else {
          applyTruncated(state, desired);
        }
      } else if (fits(state, desired, true)) {
        state.content = desired;
        state.truncated = true;
      } else {
        applyTruncated(state, desired);
      }
      continue;
    }
    if (fits(state, state.fullContent, false)) {
      state.content = state.fullContent;
      state.truncated = false;
    } else {
      applyTruncated(state, state.fullContent);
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
  const tokenBudget = clampPackBudget(opts.tokenBudget);
  const indexed = store.getAllFiles().filter((f) => !isExternalPath(f.path));
  const mode = packModeFor(task, indexed.length);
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
  const checks = buildPackChecks(
    mode,
    states.map((s) => s.path).sort(compareStrings),
    root,
    opts.verifyConfig,
  );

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
