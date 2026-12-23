import { describe, expect, it } from 'vitest';
import {
  analyzeQueryIntent,
  MAX_EXPANSION_TERMS,
  planExpansionQueries,
  prefixMatchExpression,
  tokenizeQuery,
} from '../query-expansion.js';

describe('tokenizeQuery', () => {
  it('trims surrounding punctuation and keeps inner identifier characters', () => {
    expect(tokenizeQuery('  "where" does auth_service fail?! ')).toEqual([
      'where',
      'does',
      'auth_service',
      'fail',
    ]);
    expect(tokenizeQuery('')).toEqual([]);
    expect(tokenizeQuery('   ')).toEqual([]);
  });
});

describe('analyzeQueryIntent', () => {
  it('classifies empty, identifier, path and phrase shapes', () => {
    expect(analyzeQueryIntent('').shape).toBe('empty');
    expect(analyzeQueryIntent('AuthService').shape).toBe('identifier');
    expect(analyzeQueryIntent('src/auth/auth-service.ts').shape).toBe('path');
    expect(analyzeQueryIntent('how does auth fail').shape).toBe('phrase');
  });

  it('strips stopwords and filler words from natural language', () => {
    const intent = analyzeQueryIntent('where does auth fail');
    expect(intent.terms).toEqual(['auth', 'fail']);
    expect(intent.removed).toEqual(['where', 'does']);
    expect(intent.isNaturalLanguage).toBe(true);
  });

  it('keeps a filler-only query searchable', () => {
    const intent = analyzeQueryIntent('function');
    expect(intent.terms).toEqual(['function']);
  });

  it('drops filler words only when a content term remains', () => {
    const intent = analyzeQueryIntent('find the class User');
    expect(intent.terms).toEqual(['User']);
  });

  it('marks single-token symbol lookups as symbol lookups', () => {
    expect(analyzeQueryIntent('UserController').isSymbolLookup).toBe(true);
    expect(analyzeQueryIntent('User.profile').isSymbolLookup).toBe(true);
    expect(analyzeQueryIntent('find user profile').isSymbolLookup).toBe(false);
  });
});

describe('planExpansionQueries', () => {
  it('plans content terms for a natural-language phrase, identifiers first', () => {
    const plan = planExpansionQueries('where does getUserProfile fail');
    expect(plan.map((p) => p.term)).toEqual(['getUserProfile', 'fail']);
    expect(plan[0].weight).toBeGreaterThan(plan[1].weight);
    expect(plan[0].kind).toBe('identifier');
  });

  it('splits path/snake tokens into segments and expands abbreviations', () => {
    const plan = planExpansionQueries('src/auth/user_service.ts');
    const terms = plan.map((p) => p.term);
    expect(terms).toContain('src');
    expect(terms).toContain('auth');
    expect(terms).toContain('user');
    expect(terms).toContain('service');
    // Synonym expansion for `svc`.
    const svc = planExpansionQueries('svc');
    expect(svc.map((p) => p.term)).toContain('service');
    expect(svc.find((p) => p.term === 'service')?.kind).toBe('synonym');
  });

  it('caps the number of probes', () => {
    const plan = planExpansionQueries(
      'alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu',
    );
    expect(plan.length).toBeLessThanOrEqual(MAX_EXPANSION_TERMS);
  });

  it('dedupes case-insensitively and returns [] for empty input', () => {
    expect(planExpansionQueries('Auth auth AUTH')).toEqual([
      expect.objectContaining({ term: 'Auth' }),
    ]);
    expect(planExpansionQueries('')).toEqual([]);
    expect(planExpansionQueries('the and of')).toEqual([]);
  });

  it('does not produce single-character probes', () => {
    expect(planExpansionQueries('a b c')).toEqual([]);
  });
});

describe('prefixMatchExpression', () => {
  it('quotes each segment and adds prefix matching', () => {
    expect(prefixMatchExpression('AuthService')).toBe('"AuthService"*');
    expect(prefixMatchExpression('get_user_id')).toBe('"get"* "user"* "id"*');
  });

  it('neutralises FTS syntax in adversarial terms', () => {
    expect(prefixMatchExpression('foo" OR bar')).toBe('"foo"* "OR"* "bar"*');
    expect(prefixMatchExpression('***')).toBeNull();
    expect(prefixMatchExpression('')).toBeNull();
  });
});
