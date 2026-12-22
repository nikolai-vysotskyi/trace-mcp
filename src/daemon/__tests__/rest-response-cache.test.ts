import type http from 'node:http';
import { describe, expect, it } from 'vitest';
import {
  BoundedResponseCache,
  __resetRestResponseCacheForTests,
  appendExposedHeaders,
  buildResponseEtag,
  createResponseEntry,
  ifNoneMatchMatches,
  sendCachedEntry,
} from '../rest/response-cache.js';

class FakeResponse {
  status = 0;
  headers: Record<string, string | string[] | number> = {};
  body: Buffer | null = null;
  setHeader(name: string, value: string | string[] | number) {
    this.headers[name.toLowerCase()] = value;
    return this;
  }
  getHeader(name: string) {
    return this.headers[name.toLowerCase()];
  }
  writeHead(status: number, headers?: Record<string, string | number | string[]>) {
    this.status = status;
    for (const [k, v] of Object.entries(headers ?? {})) {
      this.headers[k.toLowerCase()] = v;
    }
    return this;
  }
  end(body?: string | Buffer) {
    if (body === undefined) this.body = null;
    else this.body = Buffer.isBuffer(body) ? body : Buffer.from(String(body));
    return this;
  }
}

function fakeReq(headers: Record<string, string> = {}): http.IncomingMessage {
  return { method: 'GET', headers } as unknown as http.IncomingMessage;
}

function entry(body: string, meta?: Partial<Parameters<typeof createResponseEntry>[1]>) {
  return createResponseEntry(Buffer.from(body), {
    contentType: 'application/json',
    scope: 'graph|/tmp/p',
    version: '1:0',
    ...meta,
  });
}

describe('BoundedResponseCache', () => {
  it('expires entries after their TTL using the injected clock', () => {
    let now = 1_000;
    const cache = new BoundedResponseCache({ ttlMs: 100, now: () => now });
    const e = createResponseEntry(Buffer.from('{}'), {
      contentType: 'application/json',
      scope: 's',
      version: 'v',
      ttlMs: 50,
    });
    expect(cache.set('k', e)).toBe(true);
    now = 1_049;
    expect(cache.get('k')).toBeDefined();
    now = 1_050;
    expect(cache.get('k')).toBeUndefined();
    const stats = cache.stats();
    expect(stats.expirations).toBe(1);
    expect(stats.entries).toBe(0);
    expect(stats.bytes).toBe(0);
    expect(stats.hits).toBe(1);
    expect(stats.misses).toBe(1);
  });

  it('evicts the least recently used entry when maxEntries is exceeded', () => {
    const cache = new BoundedResponseCache({ maxEntries: 2, maxBytes: 1024 });
    cache.set('a', entry('a'));
    cache.set('b', entry('b'));
    // Touch 'a' so 'b' becomes the LRU victim.
    expect(cache.get('a')).toBeDefined();
    cache.set('c', entry('c'));
    expect(cache.get('a')).toBeDefined();
    expect(cache.get('b')).toBeUndefined();
    expect(cache.get('c')).toBeDefined();
    expect(cache.stats().entries).toBe(2);
  });

  it('keeps total retained bytes within maxBytes', () => {
    const payload = 'x'.repeat(100);
    const cache = new BoundedResponseCache({ maxBytes: 250, maxEntryBytes: 200 });
    cache.set('a', entry(payload));
    cache.set('b', entry(payload));
    expect(cache.stats().bytes).toBe(200);
    cache.set('c', entry(payload));
    // Adding a third 100-byte entry pushes over 250 → 'a' is evicted.
    expect(cache.stats().bytes).toBeLessThanOrEqual(250);
    expect(cache.stats().entries).toBe(2);
    expect(cache.get('a')).toBeUndefined();
    expect(cache.get('c')).toBeDefined();
  });

  it('refuses to retain a single entry larger than maxEntryBytes', () => {
    const cache = new BoundedResponseCache({ maxBytes: 10_000, maxEntryBytes: 10 });
    expect(cache.set('big', entry('01234567890'))).toBe(false);
    expect(cache.stats().entries).toBe(0);
    expect(cache.stats().bytes).toBe(0);
    expect(cache.get('big')).toBeUndefined();
  });

  it('drops older-version entries for the same scope when a new version is stored', () => {
    const cache = new BoundedResponseCache();
    cache.set('old', entry('old', { version: '1:0' }));
    cache.set('other-scope', entry('keep', { scope: 'smells|/tmp/p', version: '1:0' }));
    cache.set('new', entry('new', { version: '2:0' }));
    expect(cache.get('old')).toBeUndefined();
    expect(cache.get('new')).toBeDefined();
    expect(cache.get('other-scope')).toBeDefined();
    expect(cache.stats().entries).toBe(2);
  });
});

describe('ETag and cache headers', () => {
  it('builds a deterministic ETag from the serialized bytes', () => {
    const a = Buffer.from('{"a":1}');
    const b = Buffer.from('{"a":1}');
    const c = Buffer.from('{"a":2}');
    expect(buildResponseEtag(a)).toBe(buildResponseEtag(b));
    expect(buildResponseEtag(a)).not.toBe(buildResponseEtag(c));
    expect(buildResponseEtag(a)).toMatch(/^"[0-9a-f]+-[0-9a-f]{16}"$/);
  });

  it('matches If-None-Match lists, weak validators and *', () => {
    const etag = '"abc-123"';
    expect(ifNoneMatchMatches(undefined, etag)).toBe(false);
    expect(ifNoneMatchMatches('"other", "abc-123"', etag)).toBe(true);
    expect(ifNoneMatchMatches('W/"abc-123"', etag)).toBe(true);
    expect(ifNoneMatchMatches('*', etag)).toBe(true);
    expect(ifNoneMatchMatches('"abc-124"', etag)).toBe(false);
  });

  it('serves 200 with cache headers on a miss and 304 on matching If-None-Match', () => {
    const e = entry('{"ok":true}');
    const missRes = new FakeResponse();
    sendCachedEntry(fakeReq(), missRes as unknown as http.ServerResponse, e, {
      hit: false,
      exposeHeaders: ['X-Cache', 'ETag'],
    });
    expect(missRes.status).toBe(200);
    expect(missRes.headers['x-cache']).toBe('MISS');
    expect(missRes.headers.etag).toBe(e.etag);
    expect(missRes.headers['cache-control']).toBe('private, max-age=0, must-revalidate');
    expect(missRes.headers['content-type']).toBe('application/json');
    expect(missRes.body?.toString('utf8')).toBe('{"ok":true}');

    const hitRes = new FakeResponse();
    sendCachedEntry(
      fakeReq({ 'if-none-match': e.etag }),
      hitRes as unknown as http.ServerResponse,
      e,
      { hit: true },
    );
    expect(hitRes.status).toBe(304);
    expect(hitRes.body).toBeNull();
    expect(hitRes.headers['x-cache']).toBe('HIT');
    expect(hitRes.headers.etag).toBe(e.etag);
  });

  it('merges exposed headers without dropping ones the daemon already set', () => {
    const res = new FakeResponse();
    res.setHeader('Access-Control-Expose-Headers', 'X-Graph-Nodes, X-Graph-Edges');
    appendExposedHeaders(res as unknown as http.ServerResponse, ['X-Cache', 'ETag']);
    expect(res.getHeader('access-control-expose-headers')).toBe(
      'X-Graph-Nodes, X-Graph-Edges, X-Cache, ETag',
    );
  });

  it('resets the process-wide cache for tests', () => {
    __resetRestResponseCacheForTests();
  });
});
