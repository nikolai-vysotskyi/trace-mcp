/**
 * Protection for check definitions, tests and build/test configs.
 *
 * A delegated patch must not redefine the checks that judge it: neither the
 * literal files a configured check command runs, nor test suites, manifests or
 * configs that select and configure checks. Those files stay readable in the
 * pack (context), but they are never editable through a pack patch.
 *
 * Literal command paths are protected conservatively except plain source
 * "targets" that a lint/syntax/run check names directly (for example
 * `node --check app.js` or `node app.js`): those are the files the task edits,
 * not check definitions. Directory arguments, test/config/helper script names,
 * and non-source files are always protected. Users can protect additional
 * paths with `verify.protected_paths`.
 */
import fs from 'node:fs';
import path from 'node:path';
import { isTestFilePath } from '../navigation/task-context.js';
import { isSourcePath } from './pack-path-policy.js';

export type ProtectedPathKind = 'check' | 'manifest';

/** Basenames that define how checks run/compile; never editable by a patch. */
const CHECK_CONFIG_BASENAMES = new Set([
  'pytest.ini',
  'conftest.py',
  'build.rs',
  'makefile',
  'gnumakefile',
  'justfile',
  'tox.ini',
  'setup.cfg',
  'noxfile.py',
  'tsconfig.json',
  '.trace-mcp.json',
  '.trace.json',
]);

/** Manifests/lockfiles: protected when they already exist. */
const MANIFEST_BASENAMES = new Set([
  'package.json',
  'package-lock.json',
  'npm-shrinkwrap.json',
  'pnpm-lock.yaml',
  'pnpm-workspace.yaml',
  'yarn.lock',
  'bun.lock',
  'bun.lockb',
  'jsconfig.json',
  'composer.json',
  'composer.lock',
  'pyproject.toml',
  'requirements.txt',
  'cargo.toml',
  'cargo.lock',
  'go.mod',
  'go.sum',
  'pipfile',
  'pipfile.lock',
  'setup.py',
  'gemfile',
  'gemfile.lock',
  'mix.exs',
  'mix.lock',
  'package.swift',
  'pubspec.yaml',
  'pubspec.lock',
  'build.gradle',
  'build.gradle.kts',
  'pom.xml',
]);

/**
 * Manifests a greenfield create pack may scaffold for the first time. Only
 * accepted when the file does not exist yet and the pack is in create mode.
 */
const SCAFFOLD_MANIFEST_BASENAMES = new Set([
  'package.json',
  'package-lock.json',
  'npm-shrinkwrap.json',
  'pnpm-lock.yaml',
  'yarn.lock',
  'bun.lock',
  'bun.lockb',
  'jsconfig.json',
  'composer.json',
  'composer.lock',
  'pyproject.toml',
  'cargo.toml',
  'cargo.lock',
  'go.mod',
  'pipfile',
]);

const TEST_DIR_SEGMENTS = new Set([
  'test',
  'tests',
  '__tests__',
  'spec',
  'specs',
  'testing',
  'e2e',
  'cypress',
  '__mocks__',
]);

const HELPER_DIR_SEGMENTS = new Set([
  'script',
  'scripts',
  'tool',
  'tools',
  'bin',
  'ci',
  'hack',
  'tasks',
  'task',
  'test',
  'tests',
  '@types',
  'fixtures',
  'fixture',
  'mocks',
  'mock',
  'helpers',
]);

const HELPER_NAME_RE =
  /(^|[-_.])(check|checks|verify|validate|lint|test|tests|spec|probe|guard|build|setup|fixture|mock|helper|runner|run|preinstall|postinstall|prebuild|postbuild|prepare)([-_.]|$)/i;

/** `*.config.js|ts|mjs|cjs|json` and `*.config.*.js` style configs. */
const CONFIG_FILE_RE = /\.config\.[cm]?[jt]sx?$|\.config\.json$/;
const TSCONFIG_RE = /^tsconfig(\..+)?\.json$/;

/** Linear trailing-slash trim (avoids regex backtracking on untrusted paths). */
function stripTrailingSlashes(value: string): string {
  let end = value.length;
  while (end > 0 && value[end - 1] === '/') end -= 1;
  return value.slice(0, end);
}

/** Linear surrounding-quote trim for command tokens. */
function stripSurroundingQuotes(value: string): string {
  let start = 0;
  let end = value.length;
  while (start < end && (value[start] === '"' || value[start] === "'")) start += 1;
  while (end > start && (value[end - 1] === '"' || value[end - 1] === "'")) end -= 1;
  return value.slice(start, end);
}

/** Trim shell punctuation stuck to a token (`;`, `)`, `,`, leading `(`). */
function trimShellEdgePunctuation(value: string): string {
  let start = 0;
  let end = value.length;
  while (start < end && value[start] === '(') start += 1;
  while (
    end > start &&
    (value[end - 1] === ';' || value[end - 1] === ')' || value[end - 1] === ',')
  ) {
    end -= 1;
  }
  return value.slice(start, end);
}

export function normalizeProtectedPath(raw: unknown): string | null {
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
  return out.length > 0 ? out.join('/') : null;
}

function basenameLower(relPath: string): string {
  const slash = relPath.lastIndexOf('/');
  return (slash >= 0 ? relPath.slice(slash + 1) : relPath).toLowerCase();
}

function globToRegExp(pattern: string): RegExp {
  let out = '';
  for (let i = 0; i < pattern.length; i++) {
    const ch = pattern[i] as string;
    if (ch === '*') {
      if (pattern[i + 1] === '*') {
        if (pattern[i + 2] === '/') {
          out += '(?:.*/)?';
          i += 2;
        } else {
          out += '.*';
          i += 1;
        }
      } else {
        out += '[^/]*';
      }
    } else if (ch === '?') {
      out += '[^/]';
    } else {
      out += ch.replace(/[.+^${}()|[\]\\]/g, '\\$&');
    }
  }
  return new RegExp(`^${out}$`);
}

/** True when `relPath` matches a literal path, directory prefix or glob entry. */
export function matchesProtectedEntry(relPath: string, entry: string): boolean {
  const raw = entry.trim().replace(/\\/g, '/');
  if (raw.length === 0) return false;
  if (/[*?]/.test(raw)) {
    const pattern = stripTrailingSlashes(raw.replace(/^\.\//, '').replace(/^\//, ''));
    if (pattern.length === 0) return false;
    const re = globToRegExp(pattern);
    return re.test(relPath) || re.test(`${relPath}/`);
  }
  const norm = normalizeProtectedPath(stripTrailingSlashes(raw));
  if (!norm) return false;
  return relPath === norm || relPath.startsWith(`${norm}/`);
}

/** True when a path matches the user's configured `verify.protected_paths`. */
export function matchesVerifiedProtectedPath(
  relPath: string,
  protectedPaths: readonly string[] | null | undefined,
): boolean {
  if (!Array.isArray(protectedPaths) || protectedPaths.length === 0) return false;
  const norm = normalizeProtectedPath(relPath);
  if (!norm) return false;
  return protectedPaths.some((entry) =>
    typeof entry === 'string' ? matchesProtectedEntry(norm, entry) : false,
  );
}

function isHelperLikePath(rel: string): boolean {
  const segments = rel.toLowerCase().split('/');
  const base = segments[segments.length - 1] ?? '';
  if (segments.slice(0, -1).some((segment) => HELPER_DIR_SEGMENTS.has(segment))) return true;
  return HELPER_NAME_RE.test(base);
}

function classifyStatic(rel: string): ProtectedPathKind | null {
  const lower = rel.toLowerCase();
  const segments = lower.split('/');
  const base = segments[segments.length - 1] ?? '';

  if (isTestFilePath(rel)) return 'check';
  if (segments.slice(0, -1).some((segment) => TEST_DIR_SEGMENTS.has(segment))) return 'check';

  if (CHECK_CONFIG_BASENAMES.has(base) || CONFIG_FILE_RE.test(base)) return 'check';
  if (TSCONFIG_RE.test(base)) return 'check';

  if (MANIFEST_BASENAMES.has(base) || base.endsWith('.lock')) {
    return SCAFFOLD_MANIFEST_BASENAMES.has(base) ? 'manifest' : 'check';
  }
  return null;
}

/**
 * Classify a path as a protected check/config definition. `manifest` means it
 * defines project scaffolding/checks but a greenfield create patch may create
 * it for the first time; `check` means never editable.
 */
export function protectedCheckKind(
  relPath: string,
  protectedPaths?: Iterable<string>,
): ProtectedPathKind | null {
  const norm = normalizeProtectedPath(relPath);
  if (!norm) return null;
  if (protectedPaths) {
    for (const entry of protectedPaths) {
      if (typeof entry === 'string' && matchesProtectedEntry(norm, entry)) return 'check';
    }
  }
  return classifyStatic(norm);
}

export function isProtectedCheckPath(relPath: string, protectedPaths?: Iterable<string>): boolean {
  return protectedCheckKind(relPath, protectedPaths) !== null;
}

function stripTokenDecorations(token: string): string {
  let out = token.trim();
  if (out.length === 0) return '';
  const equals = out.match(/^--?[^=]+=(.+)$/);
  if (equals) out = equals[1] as string;
  // Node/Vitest/Jest node ids: `tests/foo.test.ts::suite > case`.
  const nodeId = out.indexOf('::');
  if (nodeId > 0) out = out.slice(0, nodeId);
  // Position suffixes: `tests/foo.test.ts:42:7`.
  out = out.replace(/:\d+(?::\d+)?$/, '');
  // Surrounding quotes and shell punctuation from simple command splitting.
  out = stripSurroundingQuotes(out);
  return trimShellEdgePunctuation(out);
}

function isPathLikeToken(token: string): boolean {
  if (token.length === 0) return false;
  if (token === '.' || token === '..') return false;
  if (/^[A-Za-z]:/.test(token)) return false;
  if (token.startsWith('-') || token.startsWith('~') || token.startsWith('$')) return false;
  if (/[:|&;<>(){}[\]*?#]/.test(token)) return false;
  if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(token)) return false;
  const hasSlash = token.includes('/') || token.includes('\\');
  const hasExt = /\.[A-Za-z0-9]+$/.test(token);
  if (!hasSlash && !hasExt) {
    const lower = token.toLowerCase();
    return TEST_DIR_SEGMENTS.has(lower) || HELPER_DIR_SEGMENTS.has(lower);
  }
  return true;
}

function splitCommandWords(command: string): string[] {
  const words: string[] = [];
  const re = /"([^"]*)"|'([^']*)'|(\S+)/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(command)) !== null) {
    words.push(match[1] ?? match[2] ?? match[3] ?? '');
  }
  return words;
}

interface CommandToken {
  path: string;
  directory: boolean;
  configLike: boolean;
}

function tokensForCommand(command: unknown): CommandToken[] {
  let words: string[];
  let skipProgram = true;
  if (Array.isArray(command)) {
    words = command.filter((part): part is string => typeof part === 'string');
    if (words.length > 0) words = words.slice(1); // argv[0] is the program
    skipProgram = false;
  } else if (typeof command === 'string') {
    words = splitCommandWords(command);
  } else {
    return [];
  }
  const out: CommandToken[] = [];
  for (let i = 0; i < words.length; i += 1) {
    const word = words[i] as string;
    // `sh -c 'node tools/verify.js'`: expand the nested command word.
    if (
      (word === '-c' || word === '/c') &&
      i + 1 < words.length &&
      /\s/.test(words[i + 1] as string)
    ) {
      const nested = splitCommandWords(words[i + 1] as string);
      words.splice(i + 1, 1, ...nested);
      skipProgram = true;
      continue;
    }
    if (word === '&&' || word === '||' || word === ';' || word === '|') {
      skipProgram = true;
      continue;
    }
    if (skipProgram) {
      if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(word)) continue;
      skipProgram = false;
      continue;
    }
    if (word.startsWith('-') && !word.includes('=')) continue;
    const token = stripTokenDecorations(word);
    if (!isPathLikeToken(token)) continue;
    const directory = token.endsWith('/') || !/\.[A-Za-z0-9]+$/.test(token);
    const normalized = normalizeProtectedPath(stripTrailingSlashes(token));
    if (!normalized) continue;
    out.push({
      path: normalized,
      directory,
      configLike:
        !isSourcePath(normalized) &&
        /\.(?:json|jsonc|ya?ml|toml|ini|xml|cfg|conf)$/i.test(normalized),
    });
  }
  return out;
}

export interface ProtectedCheckSources {
  /** Project root, used to expand `package.json` scripts invoked by checks. */
  root?: string;
  /** Checks from the pack (`pack.checks`). */
  checks?: unknown;
  /** Checks from config (`verify.checks`). */
  verifyChecks?: unknown;
  /** `verify.protected_paths` globs/prefixes. */
  protectedPaths?: readonly string[];
  /** Paths listed in the pack; a source named by a check is a target when listed. */
  packPaths?: readonly string[];
}

const PACKAGE_MANAGERS = new Set(['npm', 'pnpm', 'yarn', 'bun']);
const PACKAGE_MANAGER_NON_SCRIPTS = new Set([
  'install',
  'i',
  'add',
  'remove',
  'rm',
  'uninstall',
  'update',
  'up',
  'upgrade',
  'ci',
  'init',
  'create',
  'exec',
  'x',
  'dlx',
  'publish',
  'pack',
  'config',
  'link',
  'unlink',
  'prune',
  'audit',
  'outdated',
  'why',
  'list',
  'ls',
  'info',
  'view',
  'help',
  'cache',
  'store',
  'workspace',
  'workspaces',
  'set',
  'get',
  'login',
  'logout',
  'whoami',
  'version',
  'rebuild',
  'fund',
]);

/** Script names referenced by `npm test` / `pnpm run check` style checks. */
function packageScriptNames(command: unknown): string[] {
  const words = Array.isArray(command)
    ? command.filter((part): part is string => typeof part === 'string')
    : typeof command === 'string'
      ? splitCommandWords(command)
      : [];
  const names: string[] = [];
  let i = 0;
  while (i < words.length) {
    const word = words[i] as string;
    if (word === '&&' || word === '||' || word === ';' || word === '|') {
      i += 1;
      continue;
    }
    if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(word)) {
      i += 1;
      continue;
    }
    const program = path.posix.basename(word.replace(/\\/g, '/')).toLowerCase();
    if (!PACKAGE_MANAGERS.has(program)) {
      i += 1;
      continue;
    }
    i += 1;
    while (i < words.length) {
      const next = words[i] as string;
      if (next === '&&' || next === '||' || next === ';' || next === '|') break;
      if (next.startsWith('-')) {
        i += 1;
        continue;
      }
      const lower = next.toLowerCase();
      if (lower === 'run' || lower === 'run-script') {
        i += 1;
        continue;
      }
      if (PACKAGE_MANAGER_NON_SCRIPTS.has(lower)) break;
      names.push(next);
      break;
    }
  }
  return names;
}

function shouldProtectToken(
  token: CommandToken,
  rel: string,
  packPaths: ReadonlySet<string>,
): boolean {
  if (token.directory || token.configLike) return true;
  if (isHelperLikePath(rel)) return true;
  if (classifyStatic(rel) !== null) return true;
  return !packPaths.has(rel);
}

/** Literal helper paths pulled out of `package.json` scripts run by checks. */
function packageScriptPaths(
  root: string | undefined,
  checks: readonly unknown[],
  packPaths: ReadonlySet<string>,
): string[] {
  if (!root) return [];
  let scripts: Record<string, unknown>;
  try {
    const parsed = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')) as {
      scripts?: unknown;
    };
    if (!parsed || typeof parsed.scripts !== 'object' || parsed.scripts === null) return [];
    scripts = parsed.scripts as Record<string, unknown>;
  } catch {
    return [];
  }
  const queue: string[] = [];
  const seenScripts = new Set<string>();
  for (const check of checks) {
    if (!check || typeof check !== 'object') continue;
    const command = (check as { command?: unknown }).command;
    for (const name of packageScriptNames(command)) queue.push(name);
  }
  const out: string[] = [];
  while (queue.length > 0) {
    const name = queue.shift() as string;
    if (seenScripts.has(name)) continue;
    seenScripts.add(name);
    for (const variant of [name, `pre${name}`, `post${name}`]) {
      const script = scripts[variant];
      if (typeof script !== 'string') continue;
      for (const token of tokensForCommand(script)) {
        if (shouldProtectToken(token, token.path, packPaths)) out.push(token.path);
      }
      for (const nested of packageScriptNames(script)) {
        if (!seenScripts.has(nested)) queue.push(nested);
      }
    }
  }
  return out;
}

function collectChecks(source: unknown, out: unknown[]): void {
  if (Array.isArray(source)) {
    for (const item of source) out.push(item);
  }
}

/**
 * Literal paths referenced by check commands plus configured protected paths.
 * The returned entries are matched by `isProtectedCheckPath` (exact, prefix or
 * glob). Plain source targets named directly by a check (for example
 * `node app.js`) stay editable when they are listed in the pack; helper
 * scripts, directories, config/data files and anything outside the pack are
 * protected.
 */
export function protectedCheckPaths(sources: ProtectedCheckSources): Set<string> {
  const out = new Set<string>();
  const packPaths = new Set<string>();
  for (const raw of sources.packPaths ?? []) {
    const norm = normalizeProtectedPath(raw);
    if (norm) packPaths.add(norm);
  }
  const checks: unknown[] = [];
  collectChecks(sources.checks, checks);
  collectChecks(sources.verifyChecks, checks);
  for (const check of checks) {
    if (!check || typeof check !== 'object') continue;
    const command = (check as { command?: unknown }).command;
    for (const token of tokensForCommand(command)) {
      if (shouldProtectToken(token, token.path, packPaths)) out.add(token.path);
    }
  }
  for (const helper of packageScriptPaths(sources.root, checks, packPaths)) {
    out.add(helper);
  }
  for (const raw of sources.protectedPaths ?? []) {
    if (typeof raw !== 'string') continue;
    const trimmed = raw.trim().replace(/\\/g, '/');
    if (trimmed.length === 0) continue;
    if (/[*?]/.test(trimmed)) {
      out.add(trimmed);
    } else {
      const norm = normalizeProtectedPath(stripTrailingSlashes(trimmed));
      if (norm) out.add(norm);
    }
  }
  return out;
}

/**
 * Paths to hash into the pack when it is built. Covers conventional root
 * check/config definitions plus protected files present in the pack and
 * literal helper scripts named by checks.
 */
export function protectedFilesToHash(
  rootFiles: readonly string[],
  packFiles: Array<{ path?: unknown }>,
  protectedPaths: Iterable<string>,
): string[] {
  const out = new Set<string>();
  for (const entry of protectedPaths) {
    if (/[*?]/.test(entry)) continue;
    const norm = normalizeProtectedPath(entry);
    if (norm) out.add(norm);
  }
  for (const file of packFiles) {
    const norm = normalizeProtectedPath(file?.path);
    if (norm && isProtectedCheckPath(norm, protectedPaths)) out.add(norm);
  }
  for (const entry of rootFiles) {
    const norm = normalizeProtectedPath(entry);
    if (norm && isProtectedCheckPath(norm)) out.add(norm);
  }
  return [...out].sort();
}
