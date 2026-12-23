import { describe, expect, it } from 'vitest';
import { buildSearchCacheKey } from '../search-cache.js';

describe('search cache key normalization', () => {
  it('treats whitespace/case variants of the same FTS query as one key', () => {
    const a = buildSearchCacheKey({
      query: 'User  Controller ',
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    const b = buildSearchCacheKey({ query: 'user controller', limit: 10, offset: 0, mode: 'fts' });
    expect(a).toBe(b);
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
      query: 'user',
      filters: { kind: 'function', language: 'python' },
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    expect(a).toBe(b);
    const c = buildSearchCacheKey({
      query: 'user',
      filters: { kind: 'class', language: 'python' },
      limit: 10,
      offset: 0,
      mode: 'fts',
    });
    expect(a).not.toBe(c);
  });
});
