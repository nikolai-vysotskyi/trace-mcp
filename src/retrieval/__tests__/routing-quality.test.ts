import { describe, expect, it } from 'vitest';
import { isPathShapedQuery, selectRetrievalMode } from '../../ai/retrieval-modes.js';
import {
  classifyQuery,
  classifyQueryDetailed,
} from '../../retrieval/retrievers/feeling-lucky-retriever.js';

describe('routing quality — dotted identifiers are not file paths', () => {
  it.each([
    ['User.profile', false],
    ['App.Models.User', false],
    ['auth.service', false],
    ['com.example.UserService', false],
    ['src/db/store.ts', true],
    ['app/Http/Controllers/UserController.php', true],
    ['store.ts', true],
    ['README.md', true],
    ['main.py', true],
    ['ts:src/foo.ts:10:0:bar', true],
    ['src/foo', true],
    ['foo.', false],
  ])('isPathShapedQuery(%s) → %s', (query, expected) => {
    expect(isPathShapedQuery(query)).toBe(expected);
  });

  it('routes member-access / namespace queries to normal search, not exact get', () => {
    expect(selectRetrievalMode('User.profile')).toBe('single');
    expect(selectRetrievalMode('App.Models.User')).toBe('single');
    expect(selectRetrievalMode('store.ts')).toBe('get');
  });
});

describe('routing quality — feeling-lucky lexical shapes', () => {
  it('routes path-shaped, symbol-id and kebab-case queries to lexical', () => {
    expect(classifyQuery('src/auth/auth-service.ts')).toBe('lexical');
    expect(classifyQuery('ts:src/foo.ts:10:0:bar')).toBe('lexical');
    expect(classifyQuery('auth-service')).toBe('lexical');
    expect(classifyQuery('README.md')).toBe('lexical');
  });

  it('emits specific match reasons for new shapes', () => {
    expect(classifyQueryDetailed('src/auth/auth-service.ts')).toEqual({
      route: 'lexical',
      reason: 'path_shaped',
    });
    expect(classifyQueryDetailed('auth-service')).toEqual({
      route: 'lexical',
      reason: 'kebab_case',
    });
    expect(classifyQueryDetailed('ts:src/foo.ts:10:0:bar')).toEqual({
      route: 'lexical',
      reason: 'symbol_id',
    });
  });

  it('keeps natural-language phrases on hybrid', () => {
    expect(classifyQuery('where does auth fail')).toBe('hybrid');
    expect(classifyQuery('how to validate input')).toBe('hybrid');
  });

  it('classifies adversarial slash runs in linear time (ReDoS regression)', () => {
    const hostile = `!/${'/'.repeat(20_000)}`;
    const started = Date.now();
    expect(classifyQueryDetailed(hostile)).toEqual({
      route: 'lexical',
      reason: 'path_shaped',
    });
    expect(Date.now() - started).toBeLessThan(1_000);
  });

  it('still recognizes symbol ids with path and line/column segments', () => {
    expect(classifyQueryDetailed('ts:src/foo.ts:10:0:bar')).toEqual({
      route: 'lexical',
      reason: 'symbol_id',
    });
  });

  it.each([
    'index.ts::App#class',
    'README.md::Overview#heading',
    'src/auth/provider.ts::AuthProvider#class',
    'src/a.ts::Foo::bar#method',
  ])('recognizes native trace-mcp symbol id %s as lexical', (id) => {
    expect(classifyQueryDetailed(id)).toEqual({ route: 'lexical', reason: 'symbol_id' });
  });
});
