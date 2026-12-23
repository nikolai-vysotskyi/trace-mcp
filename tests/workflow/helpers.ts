/**
 * Fixtures for the work-profile / focused-packet tests.
 *
 * Repos are real temporary git worktrees (tracked files matter to validation),
 * created with argv-array git calls and `safeGitEnv()` so a developer's git
 * config cannot influence them.
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { WorkPacketError, WorkProfileValidationError } from '../../src/workflow/errors.js';
import type { WorkProfile } from '../../src/workflow/profile-schema.js';
import { safeGitEnv } from '../../src/utils/git-env.js';

const realpathFn: (p: string) => string =
  typeof fs.realpathSync.native === 'function' ? fs.realpathSync.native : fs.realpathSync;

/** Canonicalise like production (`realpathSync.native` when available). */
export function canonical(p: string): string {
  return realpathFn(p);
}

/** Run git in `cwd` with an isolated, non-interactive environment. */
export function git(cwd: string, ...args: string[]): string {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
    timeout: 15_000,
    env: safeGitEnv({
      GIT_CONFIG_NOSYSTEM: '1',
      GIT_AUTHOR_NAME: 'trace test',
      GIT_AUTHOR_EMAIL: 'trace-test@example.invalid',
      GIT_COMMITTER_NAME: 'trace test',
      GIT_COMMITTER_EMAIL: 'trace-test@example.invalid',
    }),
  }).trim();
}

/** Write a file, creating parent directories. */
export function writeFile(root: string, relPath: string, content: string): string {
  const abs = path.join(root, relPath);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, content, 'utf8');
  return abs;
}

/** Create a temp git repo from `files` and commit everything. */
export function createRepo(files: Record<string, string> = {}): string {
  const dir = canonical(fs.mkdtempSync(path.join(os.tmpdir(), 'trace-workflow-')));
  git(dir, 'init', '-q');
  for (const [relPath, content] of Object.entries(files)) writeFile(dir, relPath, content);
  if (Object.keys(files).length === 0) writeFile(dir, '.keep', 'keep\n');
  git(dir, 'add', '-A');
  git(dir, 'commit', '-q', '--no-gpg-sign', '-m', 'init');
  return dir;
}

/** Write files and commit them as one change. */
export function commitFiles(root: string, files: Record<string, string>, message = 'update'): void {
  for (const [relPath, content] of Object.entries(files)) writeFile(root, relPath, content);
  git(root, 'add', '-A');
  git(root, 'commit', '-q', '--no-gpg-sign', '-m', message);
}

/** Create a symlink inside `root`, creating its parent directory. */
export function symlink(
  root: string,
  relPath: string,
  target: string,
  type: 'file' | 'dir',
): string {
  const abs = path.join(root, relPath);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.symlinkSync(target, abs, type);
  return abs;
}

/** Remove a temporary repo (safe if already gone). */
export function removeRepo(dir: string): void {
  fs.rmSync(dir, { recursive: true, force: true });
}

/** Write a profile JSON file (object or raw text) and optionally commit it. */
export function writeProfile(
  root: string,
  profile: unknown,
  relPath = 'work-profiles/shop.json',
  opts: { commit?: boolean } = {},
): string {
  const content = typeof profile === 'string' ? profile : `${JSON.stringify(profile, null, 2)}\n`;
  writeFile(root, relPath, content);
  if (opts.commit !== false) {
    git(root, 'add', '--', relPath);
    git(root, 'commit', '-q', '--no-gpg-sign', '-m', `profile ${relPath}`);
  }
  return content;
}

export const DEFAULT_PROFILE_PATH = 'work-profiles/shop.json';

/**
 * A profile that matches `SHOP_FILES`: price.ts has the goal terms, cart.ts
 * has a weak `price` mention, other.ts is pure filler.
 */
export function shopProfile(overrides: Partial<WorkProfile> = {}): WorkProfile {
  const base: WorkProfile = {
    version: 1,
    name: 'shop',
    purpose: 'Fix shop pricing with the smallest possible edit.',
    files: ['src/price.ts', 'src/cart.ts', 'src/other.ts'],
    create: ['src/total.ts'],
    checks: [
      {
        name: 'units',
        slot: 'test',
        argv: ['node', 'check.mjs'],
        timeoutMs: 10_000,
      },
    ],
    tools: { test: 'node' },
  };
  return { ...base, ...overrides };
}

function filler(prefix: string, from: number, to: number): string {
  const lines: string[] = [];
  for (let i = from; i <= to; i++) {
    lines.push(`export const ${prefix}${i} = ${i};`);
  }
  return lines.join('\n');
}

export const PRICE_FILE = [
  'export interface CartItem {',
  '  sku: string;',
  '  price: number;',
  '}',
  '',
  '// calculateTotal adds item prices; rounding is currently wrong.',
  'export function calculateTotal(items: CartItem[], taxRate: number): number {',
  '  let total = 0;',
  '  for (const item of items) total += item.price;',
  '  return total;',
  '}',
  '',
  'export function formatCurrency(value: number): string {',
  '  return `$${value.toFixed(2)}`;',
  '}',
  '',
  filler('pf', 1, 60),
  '',
].join('\n');

export const CART_FILE = [
  '// Shopping cart storage. It does not compute totals.',
  '',
  'export interface CartLine {',
  '  sku: string;',
  '  quantity: number;',
  '}',
  '',
  'export function lineCount(lines: CartLine[]): number {',
  '  return lines.length;',
  '}',
  '',
  filler('cartFiller', 1, 40),
  '',
  '// The cart view shows the price column from the last row (weak goal match).',
  '',
].join('\n');

export const OTHER_FILE = [filler('otherFiller', 1, 80), ''].join('\n');

export const CHECK_FILE = [
  '// A tracked check script. It is named by the profile check argv and is frozen.',
  'console.log("ok");',
  '',
].join('\n');

export const SHOP_FILES: Record<string, string> = {
  'src/price.ts': PRICE_FILE,
  'src/cart.ts': CART_FILE,
  'src/other.ts': OTHER_FILE,
  'check.mjs': CHECK_FILE,
  '.gitignore': 'ignored.ts\n',
};

export const SHOP_GOAL = 'Fix calculateTotal rounding in the price module';

/** Catch a `WorkProfileValidationError` from `fn`, or fail the test. */
export function expectProfileError(fn: () => unknown): WorkProfileValidationError {
  try {
    fn();
  } catch (err) {
    if (err instanceof WorkProfileValidationError) return err;
    throw err;
  }
  throw new Error('expected WorkProfileValidationError, but the call succeeded');
}

/** Catch a `WorkPacketError` from `fn`, or fail the test. */
export function expectPacketError(fn: () => unknown): WorkPacketError {
  try {
    fn();
  } catch (err) {
    if (err instanceof WorkPacketError) return err;
    throw err;
  }
  throw new Error('expected WorkPacketError, but the call succeeded');
}

export function issueCodes(err: WorkProfileValidationError): string[] {
  return err.issues.map((issue) => issue.code);
}
