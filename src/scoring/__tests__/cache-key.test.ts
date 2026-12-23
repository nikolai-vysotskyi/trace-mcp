import { describe, expect, it } from 'vitest';
import { buildSearchCacheKey } from '../search-cache.js';

describe('search cache key — raw query safety', () => {
  it('keeps formatting/case variants separate because scoring reads the raw query', () => {
    // `computeIdentityScore` does not trim or collapse whitespace, so a cached
    // result for `AuthService` must not serve a search for ` AuthService ` or
    // `Auth   Service`.
    const concise = buildSearchCacheKey({
      query: 'AuthService',
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    const spaced = buildSearchCacheKey({
      query: ' AuthService ',
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    const widened = buildSearchCacheKey({
      query: 'Auth   Service',
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    expect(new Set([concise, spaced, widened]).size).toBe(3);
  });

  it('separates module-body guard case variants', () => {
    // `queryWantsModuleBodies` checks for lowercase `__module__`; `__MODULE__`
    // takes the normal filtering path and must not reuse its cached result.
    const lower = buildSearchCacheKey({ query: '__module__', limit: 10, offset: 0, mode: 'fts' });
    const upper = buildSearchCacheKey({ query: '__MODULE__', limit: 10, offset: 0, mode: 'fts' });
    expect(lower).not.toBe(upper);
  });

  it('still separates genuinely different queries', () => {
    const a = buildSearchCacheKey({ query: 'user controller', limit: 10, offset: 0, mode: 'fts' });
    const b = buildSearchCacheKey({
      query: 'usercontroller',
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    expect(a).not.toBe(b);
  });

  it('keeps filters in canonical key order and distinguishes values', () => {
    const a = buildSearchCacheKey({
      query: 'User',
      filters: { language: 'python', kind: 'function' },
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    const b = buildSearchCacheKey({
      query: 'User',
      filters: { kind: 'function', language: 'python' },
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    expect(a).toBe(b);
    const c = buildSearchCacheKey({
      query: 'User',
      filters: { kind: 'class', language: 'python' },
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    expect(a).not.toBe(c);
  });
});
