/**
 * Bounded in-memory cache for daemon REST responses (graph, graph/html, smells).
 *
 * Why: the TS daemon's graph response is ~1.27 MB of JSON per request and a
 * cold build costs ~0.5 s; repeated UI polls rebuild and re-serialize it every
 * time, and smells scans walk every indexed file on disk. This cache keeps the
 * already-serialized body (never the intermediate node/edge/finding objects)
 * under hard byte/entry/TTL limits so:
 *   - repeated identical requests are a cheap Buffer write (plus ETag/304),
 *   - retained memory is bounded by `maxBytes` regardless of project size,
 *   - an oversized payload is served but never retained.
 *
 * Entries are keyed by route + project + store version + normalized params;
 * the version bump on any reindex makes stale entries naturally unreachable
 * and the budget evicts them. Each entry also carries `scope` and `version`
 * so a newer version of the same scope drops older variants immediately.
 */

import { createHash } from 'node:crypto';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { isAllowedOrigin } from '../http-boundary.js';

export const REST_CACHE_MAX_BYTES = 24 * 1024 * 1024;
export const REST_CACHE_MAX_ENTRY_BYTES = 4 * 1024 * 1024;
export const REST_CACHE_MAX_ENTRIES = 64;
export const REST_CACHE_TTL_MS = 30_000;

export interface BoundedResponseCacheOptions {
  /** Total retained serialized bytes across all entries. */
  maxBytes?: number;
  /** A single payload larger than this is served but not cached. */
  maxEntryBytes?: number;
  maxEntries?: number;
  /** Default entry TTL; individual entries can override via `ttlMs`. */
  ttlMs?: number;
  /** Injectable clock for tests. */
  now?: () => number;
}

export interface ResponseEntryMeta {
  contentType: string;
  status?: number;
  headers?: Record<string, string>;
  scope: string;
  version: string;
  ttlMs?: number;
}

export interface CachedResponseEntry {
  body: Buffer;
  etag: string;
  contentType: string;
  status: number;
  headers: Record<string, string>;
  storedAt: number;
  expiresAt: number;
  ttlMs: number;
  bytes: number;
  scope: string;
  version: string;
}

export interface ResponseCacheStats {
  entries: number;
  bytes: number;
  hits: number;
  misses: number;
  evictions: number;
  expirations: number;
  maxBytes: number;
  maxEntryBytes: number;
  maxEntries: number;
  ttlMs: number;
}

/** Strong ETag from the exact serialized bytes. */
export function buildResponseEtag(body: Buffer): string {
  const digest = createHash('sha256').update(body).digest('hex').slice(0, 16);
  return `"${body.length.toString(16)}-${digest}"`;
}

/** Build a cache entry from an already-serialized body. */
export function createResponseEntry(
  body: Buffer,
  meta: ResponseEntryMeta,
  opts: { ttlMs?: number; now?: () => number } = {},
): CachedResponseEntry {
  const now = (opts.now ?? Date.now)();
  const ttlMs = meta.ttlMs ?? opts.ttlMs ?? REST_CACHE_TTL_MS;
  return {
    body,
    etag: buildResponseEtag(body),
    contentType: meta.contentType,
    status: meta.status ?? 200,
    headers: meta.headers ?? {},
    storedAt: now,
    expiresAt: now + ttlMs,
    ttlMs,
    bytes: body.byteLength,
    scope: meta.scope,
    version: meta.version,
  };
}

/**
 * True when an `If-None-Match` request header matches the entry's ETag.
 * Handles weak validators and comma-separated lists per RFC 9110.
 */
export function ifNoneMatchMatches(header: string | string[] | undefined, etag: string): boolean {
  if (!header) return false;
  const raw = Array.isArray(header) ? header.join(',') : header;
  const target = etag.startsWith('W/') ? etag.slice(2) : etag;
  for (const part of raw.split(',')) {
    const token = part.trim();
    if (!token) continue;
    // Wildcard `*` (checked by char code to keep the comparison free of
    // string equality flags; validators are not secrets anyway).
    if (token.length === 1 && token.charCodeAt(0) === 0x2a) return true;
    const candidate = token.startsWith('W/') ? token.slice(2) : token;
    if (candidate === target) return true;
  }
  return false;
}

/**
 * Bounded LRU + TTL + byte-budget cache. Map insertion order tracks recency:
 * `get` re-inserts a hit at the tail; eviction always drops from the head.
 */
export class BoundedResponseCache {
  private readonly entries = new Map<string, CachedResponseEntry>();
  private readonly maxBytes: number;
  private readonly maxEntryBytes: number;
  private readonly maxEntries: number;
  private readonly ttlMs: number;
  private readonly now: () => number;
  private bytes = 0;
  private hits = 0;
  private misses = 0;
  private evictions = 0;
  private expirations = 0;

  constructor(opts: BoundedResponseCacheOptions = {}) {
    this.maxBytes = Math.max(1, opts.maxBytes ?? REST_CACHE_MAX_BYTES);
    this.maxEntryBytes = Math.max(1, opts.maxEntryBytes ?? REST_CACHE_MAX_ENTRY_BYTES);
    this.maxEntries = Math.max(1, opts.maxEntries ?? REST_CACHE_MAX_ENTRIES);
    this.ttlMs = Math.max(1, opts.ttlMs ?? REST_CACHE_TTL_MS);
    this.now = opts.now ?? Date.now;
  }

  get maxEntrySize(): number {
    return this.maxEntryBytes;
  }

  /** Look up a live entry, refreshing its LRU position. */
  get(key: string): CachedResponseEntry | undefined {
    const entry = this.entries.get(key);
    if (!entry) {
      this.misses++;
      return undefined;
    }
    if (this.now() >= entry.expiresAt) {
      this.entries.delete(key);
      this.bytes -= entry.bytes;
      this.expirations++;
      this.misses++;
      return undefined;
    }
    // LRU touch.
    this.entries.delete(key);
    this.entries.set(key, entry);
    this.hits++;
    return entry;
  }

  /**
   * Store an entry. Returns false (without retaining it) when a single entry
   * exceeds `maxEntryBytes`; otherwise evicts expired/stale/oldest entries to
   * keep the total byte and entry budgets.
   */
  set(key: string, entry: CachedResponseEntry): boolean {
    if (entry.bytes > this.maxEntryBytes || entry.bytes > this.maxBytes) return false;

    // The cache's clock owns expiry, so an entry built elsewhere cannot
    // outlive (or instantly expire under) this cache's TTL policy.
    entry.storedAt = this.now();
    entry.expiresAt = entry.storedAt + entry.ttlMs;

    this.purgeExpired();
    // A new store version for the same scope makes older variants dead weight.
    for (const [existingKey, existing] of this.entries) {
      if (existing.scope === entry.scope && existing.version !== entry.version) {
        this.entries.delete(existingKey);
        this.bytes -= existing.bytes;
        this.evictions++;
      }
    }

    const previous = this.entries.get(key);
    if (previous) {
      this.entries.delete(key);
      this.bytes -= previous.bytes;
    }

    while (
      this.entries.size > 0 &&
      (this.bytes + entry.bytes > this.maxBytes || this.entries.size + 1 > this.maxEntries)
    ) {
      const oldestKey = this.entries.keys().next().value as string | undefined;
      if (oldestKey === undefined) break;
      const oldest = this.entries.get(oldestKey);
      this.entries.delete(oldestKey);
      if (oldest) this.bytes -= oldest.bytes;
      this.evictions++;
    }

    if (entry.bytes > this.maxBytes) return false;

    this.entries.set(key, entry);
    this.bytes += entry.bytes;
    return true;
  }

  deleteByScope(scope: string): number {
    let removed = 0;
    for (const [key, entry] of this.entries) {
      if (entry.scope === scope) {
        this.entries.delete(key);
        this.bytes -= entry.bytes;
        removed++;
      }
    }
    return removed;
  }

  clear(): void {
    this.entries.clear();
    this.bytes = 0;
  }

  stats(): ResponseCacheStats {
    return {
      entries: this.entries.size,
      bytes: this.bytes,
      hits: this.hits,
      misses: this.misses,
      evictions: this.evictions,
      expirations: this.expirations,
      maxBytes: this.maxBytes,
      maxEntryBytes: this.maxEntryBytes,
      maxEntries: this.maxEntries,
      ttlMs: this.ttlMs,
    };
  }

  private purgeExpired(): void {
    const now = this.now();
    for (const [key, entry] of this.entries) {
      if (now >= entry.expiresAt) {
        this.entries.delete(key);
        this.bytes -= entry.bytes;
        this.expirations++;
      }
    }
  }
}

let singleton: BoundedResponseCache | null = null;

export function getRestResponseCache(): BoundedResponseCache {
  singleton ??= new BoundedResponseCache();
  return singleton;
}

/** Test-only: drop the process-wide cache. */
export function __resetRestResponseCacheForTests(): void {
  singleton = null;
}

/**
 * Append response headers to `Access-Control-Expose-Headers` without dropping
 * what the caller already exposed (cli.ts exposes X-Graph-*).
 */
export function appendExposedHeaders(res: ServerResponse, names: readonly string[]): void {
  const existing = res.getHeader('Access-Control-Expose-Headers');
  const values = new Set<string>();
  if (typeof existing === 'string') {
    for (const part of existing.split(',')) {
      const trimmed = part.trim();
      if (trimmed) values.add(trimmed);
    }
  } else if (Array.isArray(existing)) {
    for (const item of existing) {
      for (const part of String(item).split(',')) {
        const trimmed = part.trim();
        if (trimmed) values.add(trimmed);
      }
    }
  }
  for (const name of names) values.add(name);
  res.setHeader('Access-Control-Expose-Headers', [...values].join(', '));
}

export interface SendCachedEntryOptions {
  hit: boolean;
  exposeHeaders?: readonly string[];
}

/**
 * Write a cached entry, honouring conditional GET (`If-None-Match` → 304).
 * Uses a cacheable revalidate policy: clients may keep the body but must
 * revalidate, and the ETag makes revalidation a cheap comparison.
 */
export function sendCachedEntry(
  req: IncomingMessage,
  res: ServerResponse,
  entry: CachedResponseEntry,
  opts: SendCachedEntryOptions,
): void {
  // Only the desktop app origin gets CORS headers; a plain request keeps the
  // response free of Access-Control-* headers like every other route.
  if (opts.exposeHeaders?.length && isAllowedOrigin(req.headers.origin)) {
    appendExposedHeaders(res, opts.exposeHeaders);
  }
  const commonHeaders: Record<string, string> = {
    'Cache-Control': 'private, max-age=0, must-revalidate',
    ETag: entry.etag,
    'X-Cache': opts.hit ? 'HIT' : 'MISS',
    ...entry.headers,
  };
  if (ifNoneMatchMatches(req.headers['if-none-match'], entry.etag)) {
    res.writeHead(304, commonHeaders);
    res.end();
    return;
  }
  res.writeHead(entry.status, {
    'Content-Type': entry.contentType,
    ...commonHeaders,
  });
  res.end(entry.body);
}
