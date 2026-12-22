/**
 * Behavioural coverage for `getChangedSymbols()` in
 * `src/tools/quality/changed-symbols.ts` (the implementation behind the
 * `get_changed_symbols` MCP tool). Maps git diff hunks to indexed symbols
 * and reports added/modified/removed change kinds plus optional blast radius.
 * Git is mocked via `node:child_process.execFileSync` so tests run offline.
 *
 * Complements the existing injection-only suite
 * (tests/tools/changed-symbols-injection.test.ts) — this file covers the
 * happy-path shape, filter semantics, change-type classification, and the
 * content_hash freshness gate (TRA-1075).
 */

import { execFileSync } from 'node:child_process';
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Store } from '../../../src/db/store.js';
import { getChangedSymbols } from '../../../src/tools/quality/changed-symbols.js';
import { contentHash, initContentHasher } from '../../../src/util/hash.js';
import { createTestStore } from '../../test-utils.js';

vi.mock('node:child_process', () => ({
  execFileSync: vi.fn(),
}));

const mockExec = vi.mocked(execFileSync);

interface GitMock {
  /** Optional merge-base output returned for `git merge-base <base> <ref>`. */
  mergeBase?: string;
  /** Output for `git diff --name-status …`. */
  nameStatus?: string;
  /** Output for `git diff --unified=0 …`. */
  unified?: string;
  /** Output for `git symbolic-ref --short refs/remotes/origin/HEAD`, or throws if unset. */
  originHead?: string;
  /** Output for `git rev-parse --abbrev-ref --symbolic-full-name @{upstream}`, or throws if unset. */
  upstream?: string;
  /** Base-branch names that fail merge-base (simulates "branch doesn't exist"). */
  mergeBaseFailsFor?: string[];
  /** Blob content returned for `git show <ref>:<path>`, keyed by path. */
  show?: Record<string, string>;
}

function mockGit(g: GitMock): void {
  mockExec.mockImplementation(((_cmd: string, args: readonly string[] | undefined) => {
    const a = (args ?? []) as string[];
    if (a[0] === 'symbolic-ref') {
      if (g.originHead === undefined) throw new Error('no origin HEAD');
      return g.originHead;
    }
    if (a[0] === 'rev-parse' && a.includes('@{upstream}')) {
      if (g.upstream === undefined) throw new Error('no upstream');
      return g.upstream;
    }
    if (a[0] === 'merge-base') {
      const candidate = a[1];
      if (g.mergeBaseFailsFor?.includes(candidate))
        throw new Error(`unknown revision: ${candidate}`);
      return g.mergeBase ?? 'abc1234';
    }
    if (a[0] === 'show') {
      // args[1] is "<ref>:<path>" — match by path only, mock ignores the ref.
      const spec = a[1] ?? '';
      const path = spec.slice(spec.indexOf(':') + 1);
      if (!g.show || !(path in g.show)) throw new Error(`no blob mocked for "${spec}"`);
      return Buffer.from(g.show[path]);
    }
    if (a[0] === 'diff' && a.includes('--name-status')) return g.nameStatus ?? '';
    if (a[0] === 'diff' && a.includes('--unified=0')) return g.unified ?? '';
    return '';
  }) as never);
}

// Real file contents, hashed for real via the same xxh64 hasher the indexer
// uses — so the freshness check in getChangedSymbols sees a genuine match
// unless a test deliberately mocks a different `show` blob.
const LOGIN_CONTENT = 'export function login() {}\nexport function logout() {}\n';
const SSO_CONTENT = 'export function ssoEntry() {}\n';
const OLD_CONTENT = 'export function oldFn() {}\n';

let LOGIN_HASH: string;
let SSO_HASH: string;
let OLD_HASH: string;

beforeAll(async () => {
  await initContentHasher();
  LOGIN_HASH = contentHash(Buffer.from(LOGIN_CONTENT));
  SSO_HASH = contentHash(Buffer.from(SSO_CONTENT));
  OLD_HASH = contentHash(Buffer.from(OLD_CONTENT));
});

function seedFiles(store: Store): void {
  // Modified file with two symbols
  const modFile = store.insertFile('src/auth/login.ts', 'typescript', LOGIN_HASH, 500);
  store.insertSymbol(modFile, {
    symbolId: 'src/auth/login.ts::login#function',
    name: 'login',
    kind: 'function',
    byteStart: 0,
    byteEnd: 100,
    lineStart: 5,
    lineEnd: 15,
    signature: 'function login()',
  });
  store.insertSymbol(modFile, {
    symbolId: 'src/auth/login.ts::logout#function',
    name: 'logout',
    kind: 'function',
    byteStart: 110,
    byteEnd: 200,
    lineStart: 40,
    lineEnd: 50,
    signature: 'function logout()',
  });

  // Added file
  const addFile = store.insertFile('src/auth/sso.ts', 'typescript', SSO_HASH, 300);
  store.insertSymbol(addFile, {
    symbolId: 'src/auth/sso.ts::ssoEntry#function',
    name: 'ssoEntry',
    kind: 'function',
    byteStart: 0,
    byteEnd: 80,
    lineStart: 1,
    lineEnd: 10,
    signature: 'function ssoEntry()',
  });

  // Removed file
  const delFile = store.insertFile('src/legacy/old.ts', 'typescript', OLD_HASH, 200);
  store.insertSymbol(delFile, {
    symbolId: 'src/legacy/old.ts::oldFn#function',
    name: 'oldFn',
    kind: 'function',
    byteStart: 0,
    byteEnd: 50,
    lineStart: 1,
    lineEnd: 8,
    signature: 'function oldFn()',
  });
}

describe('getChangedSymbols() — behavioural contract', () => {
  let store: Store;

  beforeEach(() => {
    vi.clearAllMocks();
    store = createTestStore();
    seedFiles(store);
  });

  it('classifies adds/modifies/removes from git diff into changeKind', async () => {
    mockGit({
      nameStatus: 'A\tsrc/auth/sso.ts\nM\tsrc/auth/login.ts\nD\tsrc/legacy/old.ts',
      unified:
        '+++ b/src/auth/sso.ts\n@@ -0,0 +1,10 @@\n' + '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      show: {
        'src/auth/sso.ts': SSO_CONTENT,
        'src/auth/login.ts': LOGIN_CONTENT,
        'src/legacy/old.ts': OLD_CONTENT,
      },
    });

    const result = await getChangedSymbols(store, '/proj', { since: 'main', until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    const kinds = result.value.changedSymbols.map((s) => s.changeKind).sort();
    expect(kinds).toContain('added');
    expect(kinds).toContain('modified');
    expect(kinds).toContain('removed');

    // Summary mirrors the per-symbol counts
    const summary = result.value.summary;
    expect(summary.added).toBeGreaterThanOrEqual(1);
    expect(summary.modified).toBeGreaterThanOrEqual(1);
    expect(summary.removed).toBeGreaterThanOrEqual(1);
    expect(result.value.staleFiles).toEqual([]);
  });

  it('result envelope carries since/until/changedFiles/changedSymbols/summary/staleFiles', async () => {
    mockGit({
      nameStatus: 'M\tsrc/auth/login.ts',
      unified: '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      show: { 'src/auth/login.ts': LOGIN_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', { since: 'main', until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.since).toBe('main');
    expect(result.value.until).toBe('HEAD');
    expect(typeof result.value.changedFiles).toBe('number');
    expect(Array.isArray(result.value.changedSymbols)).toBe(true);
    expect(Array.isArray(result.value.staleFiles)).toBe(true);
    expect(result.value.summary).toMatchObject({
      added: expect.any(Number),
      modified: expect.any(Number),
      removed: expect.any(Number),
      renamed: expect.any(Number),
    });

    // Each symbol entry has the documented shape.
    for (const s of result.value.changedSymbols) {
      expect(typeof s.symbolId).toBe('string');
      expect(typeof s.name).toBe('string');
      expect(typeof s.kind).toBe('string');
      expect(typeof s.file).toBe('string');
      expect(['added', 'modified', 'removed', 'renamed']).toContain(s.changeKind);
    }
  });

  it('includeBlastRadius=true populates blastRadius on each changed symbol', async () => {
    mockGit({
      nameStatus: 'M\tsrc/auth/login.ts',
      unified: '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      show: { 'src/auth/login.ts': LOGIN_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', {
      since: 'main',
      until: 'HEAD',
      includeBlastRadius: true,
      maxBlastDepth: 2,
    });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.changedSymbols.length).toBeGreaterThan(0);
    for (const s of result.value.changedSymbols) {
      expect(typeof s.blastRadius).toBe('number');
    }
  });

  it('empty diff (since == until) yields zero changed symbols + zero summary', async () => {
    mockGit({ nameStatus: '', unified: '' });

    const result = await getChangedSymbols(store, '/proj', { since: 'HEAD', until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.changedSymbols).toEqual([]);
    expect(result.value.changedFiles).toBe(0);
    expect(result.value.staleFiles).toEqual([]);
    expect(result.value.summary).toEqual({ added: 0, modified: 0, removed: 0, renamed: 0 });
  });

  it('auto-detects base branch when "since" is omitted (calls git merge-base)', async () => {
    mockGit({
      mergeBase: 'merge-base-sha',
      nameStatus: 'M\tsrc/auth/login.ts',
      unified: '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      show: { 'src/auth/login.ts': LOGIN_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', { until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    // merge-base was invoked to resolve the implicit base
    const mergeBaseCall = mockExec.mock.calls.find((c) => {
      const a = (c[1] ?? []) as string[];
      return a[0] === 'merge-base';
    });
    expect(mergeBaseCall).toBeDefined();
    expect(result.value.since).toBe('merge-base-sha');
  });

  it('falls back to origin/HEAD when default branch is neither main nor master', async () => {
    mockGit({
      originHead: 'origin/trunk',
      mergeBase: 'trunk-merge-base',
      nameStatus: 'M\tsrc/auth/login.ts',
      unified: '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      show: { 'src/auth/login.ts': LOGIN_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', { until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.since).toBe('trunk-merge-base');
    const mergeBaseCall = mockExec.mock.calls.find((c) => (c[1] as string[])[0] === 'merge-base');
    expect((mergeBaseCall?.[1] as string[])[1]).toBe('origin/trunk');
  });

  it('falls back to the upstream branch when origin/HEAD is unset', async () => {
    mockGit({
      // no originHead → symbolic-ref throws
      upstream: 'origin/develop',
      mergeBase: 'develop-merge-base',
      nameStatus: 'M\tsrc/auth/login.ts',
      unified: '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      show: { 'src/auth/login.ts': LOGIN_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', { until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.since).toBe('develop-merge-base');
    const mergeBaseCall = mockExec.mock.calls.find((c) => (c[1] as string[])[0] === 'merge-base');
    expect((mergeBaseCall?.[1] as string[])[1]).toBe('origin/develop');
  });

  it('still falls back to main/master when origin/HEAD and upstream are both unset', async () => {
    mockGit({
      // no originHead, no upstream → both probes throw
      mergeBaseFailsFor: ['main'],
      mergeBase: 'master-merge-base',
      nameStatus: 'M\tsrc/auth/login.ts',
      unified: '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      show: { 'src/auth/login.ts': LOGIN_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', { until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.since).toBe('master-merge-base');
  });

  it('an explicit defaultBaseBranch config is tried exclusively (no main/master fallback)', async () => {
    mockGit({
      mergeBaseFailsFor: ['release'],
      nameStatus: '',
      unified: '',
    });

    const result = await getChangedSymbols(store, '/proj', {
      until: 'HEAD',
      defaultBaseBranch: 'release',
    });
    expect(result.isErr()).toBe(true);
    if (!result.isErr()) return;
    expect(result.error.message).toContain('"release"');
    expect(result.error.message).not.toContain('"main"');
  });

  // --- Freshness gate (TRA-1075) ---
  // The bug this test class catches: an indexed symbol's line_start/line_end
  // reflect the tree at the last reindex, not necessarily the tree at
  // `until`. Without a content_hash check, a diff hunk silently resolves to
  // whatever symbol used to occupy that line range.

  it('excludes a modified file from changedSymbols and reports it in staleFiles when its blob no longer matches the indexed content_hash', async () => {
    mockGit({
      nameStatus: 'M\tsrc/auth/login.ts',
      unified: '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      // Blob at `until` no longer matches LOGIN_HASH recorded at index time —
      // e.g. 20 lines were inserted above `login()` since the last reindex.
      show: { 'src/auth/login.ts': 'totally different content now\n' },
    });

    const result = await getChangedSymbols(store, '/proj', { since: 'main', until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.staleFiles).toEqual(['src/auth/login.ts']);
    expect(result.value.changedSymbols.some((s) => s.file === 'src/auth/login.ts')).toBe(false);
  });

  it('excludes an added file whose blob at "until" cannot be resolved (git show fails)', async () => {
    mockGit({
      nameStatus: 'A\tsrc/auth/sso.ts',
      unified: '+++ b/src/auth/sso.ts\n@@ -0,0 +1,10 @@\n',
      show: {}, // no blob mocked → git show throws → treated as stale, not dropped silently
    });

    const result = await getChangedSymbols(store, '/proj', { since: 'main', until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.staleFiles).toEqual(['src/auth/sso.ts']);
    expect(result.value.changedSymbols).toEqual([]);
  });

  it('still joins a fresh file normally when content_hash matches the blob at "until"', async () => {
    mockGit({
      nameStatus: 'M\tsrc/auth/login.ts',
      unified: '+++ b/src/auth/login.ts\n@@ -5,3 +5,5 @@\n',
      show: { 'src/auth/login.ts': LOGIN_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', { since: 'main', until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;

    expect(result.value.staleFiles).toEqual([]);
    expect(result.value.changedSymbols.some((s) => s.file === 'src/auth/login.ts')).toBe(true);
  });

  it('reports the method changed by a hunk, not its enclosing class and module wrapper', async () => {
    const NESTED_CONTENT = [
      'export class Auth {',
      '  login() {',
      '    return 1;',
      '  }',
      '  logout() {',
      '    return 2;',
      '  }',
      '}',
      '',
    ].join('\n');
    const NESTED_HASH = contentHash(Buffer.from(NESTED_CONTENT));
    const nestedFile = store.insertFile('src/auth/nested.ts', 'typescript', NESTED_HASH, 900);
    store.insertSymbol(nestedFile, {
      symbolId: 'src/auth/nested.ts::__module__#namespace',
      name: '__module__:nested',
      kind: 'namespace',
      fqn: '__module__:nested',
      byteStart: 0,
      byteEnd: NESTED_CONTENT.length,
      lineStart: 1,
      lineEnd: 8,
      signature: '(module body) src/auth/nested.ts',
      metadata: JSON.stringify({ synthetic: true }),
    });
    store.insertSymbol(nestedFile, {
      symbolId: 'src/auth/nested.ts::Auth#class',
      name: 'Auth',
      kind: 'class',
      fqn: 'Auth',
      byteStart: 0,
      byteEnd: NESTED_CONTENT.length,
      lineStart: 1,
      lineEnd: 8,
      signature: 'class Auth',
    });
    store.insertSymbol(nestedFile, {
      symbolId: 'src/auth/nested.ts::Auth.login#method',
      name: 'login',
      kind: 'method',
      fqn: 'Auth.login',
      byteStart: 19,
      byteEnd: 55,
      lineStart: 2,
      lineEnd: 4,
      signature: 'login()',
    });
    mockGit({
      nameStatus: 'M\tsrc/auth/nested.ts',
      unified: '+++ b/src/auth/nested.ts\n@@ -2,3 +2,3 @@\n',
      show: { 'src/auth/nested.ts': NESTED_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', { since: 'main', until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;
    expect(result.value.changedSymbols.map((s) => s.symbolId)).toEqual([
      'src/auth/nested.ts::Auth.login#method',
    ]);
  });

  it('keeps a real enclosing class while filtering synthetic wrappers for an added file', async () => {
    const CLASS_CONTENT = [
      'export class Child extends Base {',
      '  run() {',
      '    return 1;',
      '  }',
      '}',
      '',
    ].join('\n');
    const CLASS_HASH = contentHash(Buffer.from(CLASS_CONTENT));
    const addedFile = store.insertFile('src/child.ts', 'typescript', CLASS_HASH, 1200);
    store.insertSymbol(addedFile, {
      symbolId: 'src/child.ts::__module__#namespace',
      name: '__module__:child',
      kind: 'namespace',
      fqn: '__module__:child',
      byteStart: 0,
      byteEnd: CLASS_CONTENT.length,
      lineStart: 1,
      lineEnd: 5,
      signature: '(module body) src/child.ts',
      metadata: JSON.stringify({ synthetic: true }),
    });
    store.insertSymbol(addedFile, {
      symbolId: 'src/child.ts::Child#class',
      name: 'Child',
      kind: 'class',
      fqn: 'Child',
      byteStart: 0,
      byteEnd: CLASS_CONTENT.length,
      lineStart: 1,
      lineEnd: 5,
      signature: 'class Child extends Base',
    });
    store.insertSymbol(addedFile, {
      symbolId: 'src/child.ts::Child.run#method',
      name: 'run',
      kind: 'method',
      fqn: 'Child.run',
      byteStart: CLASS_CONTENT.indexOf('  run()'),
      byteEnd: CLASS_CONTENT.lastIndexOf('  }') + 3,
      lineStart: 2,
      lineEnd: 4,
      signature: 'run()',
    });
    mockGit({
      nameStatus: 'A\tsrc/child.ts',
      unified: '',
      show: { 'src/child.ts': CLASS_CONTENT },
    });

    const result = await getChangedSymbols(store, '/proj', { since: 'main', until: 'HEAD' });
    expect(result.isOk()).toBe(true);
    if (result.isErr()) return;
    const ids = result.value.changedSymbols.map((s) => s.symbolId);
    expect(ids).toContain('src/child.ts::Child#class');
    expect(ids).toContain('src/child.ts::Child.run#method');
    expect(ids).not.toContain('src/child.ts::__module__#namespace');
  });
});
