/**
 * Fallback expansion tests for `searchFtsExpanded`.
 *
 * Contract:
 *   1. When the exact `searchFts` query returns rows, output is identical.
 *   2. When it returns zero rows, bounded per-term prefix probes recover
 *      natural-language and camelCase/abbreviation matches.
 *   3. Filters (kind / language / filePattern / markdown / module-body guards)
 *      and pagination offsets behave like the exact path.
 */
import { describe, expect, it } from 'vitest';
import { searchFts } from '../../db/fts.js';
import { initializeDatabase } from '../../db/schema.js';
import { Store } from '../../db/store.js';
import { searchFtsExpression, searchFtsExpanded } from '../expanded-fts.js';

function createStore(): Store {
  return new Store(initializeDatabase(':memory:'));
}

function seed(): Store {
  const store = createStore();
  const tsFile = store.insertFile('src/auth/auth.ts', 'typescript', 'h1', 300);
  const pyFile = store.insertFile('src/auth/service.py', 'python', 'h2', 200);
  const mdFile = store.insertFile('docs/auth.md', 'markdown', 'h3', 100);

  store.insertSymbol(tsFile, {
    symbolId: 'ts::AuthService',
    name: 'AuthService',
    kind: 'class',
    fqn: 'mod::AuthService',
    byteStart: 0,
    byteEnd: 80,
    signature: 'class AuthService',
  });
  store.insertSymbol(pyFile, {
    symbolId: 'py::auth_service',
    name: 'auth_service',
    kind: 'function',
    fqn: 'src.auth.service::auth_service',
    byteStart: 0,
    byteEnd: 60,
    signature: 'def auth_service(token):',
  });
  store.insertSymbol(pyFile, {
    symbolId: 'py::failed_login',
    name: 'failed_login',
    kind: 'function',
    fqn: 'src.auth.service::failed_login',
    byteStart: 70,
    byteEnd: 120,
    signature: 'def failed_login(user):',
  });
  store.insertSymbol(tsFile, {
    symbolId: 'ts::configuration',
    name: 'configuration',
    kind: 'function',
    fqn: 'mod::configuration',
    byteStart: 90,
    byteEnd: 140,
    signature: 'function configuration(): Config',
  });
  store.insertSymbol(tsFile, {
    symbolId: 'ts::__module__src-auth-auth-ts-function',
    name: '__module__auth',
    kind: 'function',
    fqn: 'mod::__module__auth',
    byteStart: 150,
    byteEnd: 180,
    signature: '(module body)',
  });
  store.insertSymbol(mdFile, {
    symbolId: 'md::heading-auth',
    name: 'auth heading',
    kind: 'heading',
    fqn: 'docs/auth.md::auth heading',
    byteStart: 0,
    byteEnd: 20,
    signature: 'auth heading',
  });
  return store;
}

describe('searchFtsExpanded — exact parity', () => {
  it('returns the exact searchFts result unchanged when the primary query hits', () => {
    const store = seed();
    const direct = searchFts(store.db, 'AuthService', 10);
    const expanded = searchFtsExpanded(store.db, 'AuthService', 10);
    expect(direct.length).toBeGreaterThan(0);
    expect(expanded).toEqual(direct);
  });

  it('empty query returns []', () => {
    const store = seed();
    expect(searchFtsExpanded(store.db, '')).toEqual([]);
    expect(searchFtsExpanded(store.db, '   ')).toEqual([]);
  });

  it('single nonsense token still returns [] (no noisy probes)', () => {
    const store = seed();
    expect(searchFtsExpanded(store.db, 'zzzznonexistent999')).toEqual([]);
  });

  it('does not synthesize results for pagination offsets', () => {
    const store = seed();
    expect(searchFtsExpanded(store.db, 'where does auth fail', 10, 10)).toEqual([]);
  });

  it('can be disabled with expand:false', () => {
    const store = seed();
    expect(
      searchFtsExpanded(store.db, 'where does auth fail', 10, 0, undefined, { expand: false }),
    ).toEqual([]);
  });
});

describe('searchFtsExpanded — recall fallback', () => {
  it('recovers symbols for a natural-language question that exact FTS misses', () => {
    const store = seed();
    expect(searchFts(store.db, 'where does auth fail', 10)).toEqual([]);

    const results = searchFtsExpanded(store.db, 'where does auth fail', 10);
    const names = results.map((r) => r.name);
    expect(names).toContain('AuthService');
    expect(names).toContain('failed_login');
  });

  it('bridges partial camelCase tokens via prefix matching', () => {
    const store = seed();
    // Exact phrase query requires both tokens in the same row; AuthService's
    // camelCase name is one FTS token, so primary misses.
    expect(searchFts(store.db, 'auth service overview', 10)).toEqual([]);

    const results = searchFtsExpanded(store.db, 'auth service overview', 10);
    expect(results.map((r) => r.name)).toContain('AuthService');
  });

  it('expands abbreviations (cfg → configuration)', () => {
    const store = seed();
    expect(searchFts(store.db, 'cfg values', 10)).toEqual([]);
    const results = searchFtsExpanded(store.db, 'cfg values', 10);
    expect(results.map((r) => r.name)).toContain('configuration');
  });

  it('fuses per-term probes by weighted rank (multiple matching terms rank higher)', () => {
    const store = seed();
    const results = searchFtsExpanded(store.db, 'auth service configuration', 10);
    // auth_service matches both `auth` and `service`; configuration matches
    // `configuration` (synonym-less) — multi-term symbol should lead.
    expect(results.length).toBeGreaterThan(1);
    expect(results[0]!.name).toBe('auth_service');
    // Fused scores are returned as negative ranks: ascending = best first.
    for (let i = 1; i < results.length; i++) {
      expect(results[i - 1]!.rank).toBeLessThanOrEqual(results[i]!.rank);
    }
  });

  it('respects kind / language / filePattern filters during fallback', () => {
    const store = seed();
    const functionsOnly = searchFtsExpanded(store.db, 'where does auth fail', 10, 0, {
      kind: 'function',
    });
    expect(functionsOnly.length).toBeGreaterThan(0);
    expect(functionsOnly.every((r) => r.kind === 'function')).toBe(true);

    const pythonOnly = searchFtsExpanded(store.db, 'where does auth fail', 10, 0, {
      language: 'python',
    });
    expect(pythonOnly.map((r) => r.name)).toContain('auth_service');
    expect(pythonOnly.every((r) => r.name !== 'AuthService')).toBe(true);

    const tsFileOnly = searchFtsExpanded(store.db, 'where does auth fail', 10, 0, {
      filePattern: 'src/auth/auth.ts',
    });
    expect(tsFileOnly.map((r) => r.name)).toContain('AuthService');
    expect(tsFileOnly.map((r) => r.name)).not.toContain('auth_service');
  });

  it('excludes markdown headings and module bodies by default guards during fallback', () => {
    const store = seed();
    const guarded = searchFtsExpanded(store.db, 'where does auth fail', 10, 0, {
      excludeMarkdown: true,
      excludeModuleBodies: true,
    });
    expect(guarded.map((r) => r.name)).not.toContain('auth heading');
    expect(guarded.map((r) => r.name)).not.toContain('__module__auth');
    expect(guarded.map((r) => r.name)).toContain('AuthService');
  });

  it('searchFtsExpression only accepts pre-built match expressions', () => {
    const store = seed();
    const rows = searchFtsExpression(store.db, '"auth"*', 10);
    expect(rows.length).toBeGreaterThan(0);
    expect(searchFtsExpression(store.db, '', 10)).toEqual([]);
  });
});
