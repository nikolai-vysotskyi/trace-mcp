import fs from 'node:fs';
import type http from 'node:http';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { Store } from '../../db/store.js';
import {
  GRAPH_HTML_ROUTE_PATH,
  GRAPH_ROUTE_PATH,
  SMELLS_ROUTE_PATH,
  type GraphProjectResolution,
  type GraphSmellsRouteDeps,
  handleGraphSmellsRequest,
} from '../rest/graph-smells-routes.js';
import { __resetRestResponseCacheForTests, getRestResponseCache } from '../rest/response-cache.js';
import { createTestStore, createTmpDir, removeTmpDir } from '../../../tests/test-utils.js';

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
  json<T = unknown>(): T {
    return JSON.parse(this.body?.toString('utf8') ?? 'null') as T;
  }
}

function fakeReq(headers: Record<string, string> = {}, method = 'GET'): http.IncomingMessage {
  return { method, headers } as unknown as http.IncomingMessage;
}

function makeDeps(store: Store, knownRoot: string): GraphSmellsRouteDeps {
  return {
    resolveProject: (root: string): GraphProjectResolution =>
      root === knownRoot
        ? { ok: true, managed: { store } }
        : {
            ok: false,
            status: 404,
            reason: 'not_registered',
            message: `unknown ${root}`,
          },
    writeProjectResolutionError: (res, resolution, contentType = 'json') => {
      const headers: Record<string, string> = {
        'Content-Type': contentType === 'json' ? 'application/json' : 'text/plain',
      };
      if (resolution.retryAfterSec != null)
        headers['Retry-After'] = String(resolution.retryAfterSec);
      res.writeHead(resolution.status, headers);
      res.end(
        contentType === 'json'
          ? JSON.stringify({ error: resolution.message, reason: resolution.reason })
          : resolution.message,
      );
    },
  };
}

function get(
  urlPath: string,
  deps: GraphSmellsRouteDeps,
  headers: Record<string, string> = {},
): { handled: boolean; res: FakeResponse } {
  const res = new FakeResponse();
  const url = new URL(`http://127.0.0.1:3741${urlPath}`);
  const handled = handleGraphSmellsRequest(
    fakeReq(headers),
    res as unknown as http.ServerResponse,
    url,
    deps,
  );
  return { handled, res };
}

function addSymbol(store: Store, file: string): number {
  const fileId = store.insertFile(file, 'typescript', file, 100);
  const symbolId = store.insertSymbol(fileId, {
    symbolId: `${file}::run#function`,
    name: 'run',
    kind: 'function',
    byteStart: 0,
    byteEnd: 50,
    lineStart: 1,
    lineEnd: 5,
  });
  return store.getNodeId('symbol', symbolId)!;
}

describe('graph/smells REST routes', () => {
  let store: Store;
  let projectRoot: string;
  let deps: GraphSmellsRouteDeps;

  beforeEach(() => {
    __resetRestResponseCacheForTests();
    store = createTestStore();
    projectRoot = createTmpDir('trace-rest-routes-');
    deps = makeDeps(store, projectRoot);
  });

  afterEach(() => {
    store.db.close();
    removeTmpDir(projectRoot);
    __resetRestResponseCacheForTests();
  });

  it('returns false for non-GET methods and unrelated paths', () => {
    const post = get(`${SMELLS_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}`, deps);
    expect(post.handled).toBe(true);
    const postReq = handleGraphSmellsRequest(
      fakeReq({}, 'POST'),
      new FakeResponse() as unknown as http.ServerResponse,
      new URL(`http://127.0.0.1:3741${SMELLS_ROUTE_PATH}`),
      deps,
    );
    expect(postReq).toBe(false);
    const other = handleGraphSmellsRequest(
      fakeReq(),
      new FakeResponse() as unknown as http.ServerResponse,
      new URL('http://127.0.0.1:3741/api/projects/other'),
      deps,
    );
    expect(other).toBe(false);
  });

  it('caches smells responses by scope+version, serves ETag/304, and keeps the legacy shape', () => {
    fs.mkdirSync(path.join(projectRoot, 'src'), { recursive: true });
    const content = '// TODO: one\n// TODO: two\n// TODO: three\n';
    fs.writeFileSync(path.join(projectRoot, 'src', 'a.ts'), content);
    store.insertFile('src/a.ts', 'typescript', 'h-a', content.length);

    const url = `${SMELLS_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}&category=todo_comment`;
    const first = get(url, deps);
    expect(first.res.status).toBe(200);
    expect(first.res.headers['x-cache']).toBe('MISS');
    expect(first.res.headers['cache-control']).toBe('private, max-age=0, must-revalidate');
    expect(first.res.headers.etag).toBeTruthy();
    expect(first.res.headers['x-total-count']).toBe('3');
    const firstBody = first.res.json<{
      files_scanned: number;
      findings: unknown[];
      summary: Record<string, number>;
      total: number;
    }>();
    expect(Object.keys(firstBody).sort()).toEqual([
      'files_scanned',
      'findings',
      'summary',
      'total',
    ]);
    expect(firstBody.total).toBe(3);
    expect(firstBody.findings).toHaveLength(3);

    const second = get(url, deps);
    expect(second.res.status).toBe(200);
    expect(second.res.headers['x-cache']).toBe('HIT');
    expect(second.res.body?.equals(first.res.body!)).toBe(true);

    // Conditional GET revalidates to 304 with no body.
    const etag = String(first.res.headers.etag);
    const third = get(url, deps, { 'if-none-match': etag });
    expect(third.res.status).toBe(304);
    expect(third.res.body).toBeNull();
    expect(third.res.headers['x-cache']).toBe('HIT');
    expect(third.res.headers.etag).toBe(etag);

    const stats = getRestResponseCache().stats();
    expect(stats.hits).toBe(2);
    expect(stats.bytes).toBe(second.res.body!.byteLength);
  });

  it('invalidates cached smells when the store version changes', () => {
    fs.mkdirSync(path.join(projectRoot, 'src'), { recursive: true });
    const content = '// TODO: one\n';
    fs.writeFileSync(path.join(projectRoot, 'src', 'a.ts'), content);
    store.insertFile('src/a.ts', 'typescript', 'h-a', content.length);

    const url = `${SMELLS_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}&category=todo_comment`;
    const first = get(url, deps);
    expect(first.res.json<{ total: number }>().total).toBe(1);
    expect(first.res.headers['x-cache']).toBe('MISS');

    const content2 = '// TODO: one\n// TODO: two\n';
    fs.writeFileSync(path.join(projectRoot, 'src', 'b.ts'), content2);
    store.insertFile('src/b.ts', 'typescript', 'h-b', content2.length);

    const second = get(url, deps);
    expect(second.res.headers['x-cache']).toBe('MISS');
    expect(second.res.json<{ total: number }>().total).toBe(3);
  });

  it('paginates smells findings additively with offset/limit and has_more', () => {
    fs.mkdirSync(path.join(projectRoot, 'src'), { recursive: true });
    const content = '// TODO: one\n// TODO: two\n// TODO: three\n';
    fs.writeFileSync(path.join(projectRoot, 'src', 'a.ts'), content);
    store.insertFile('src/a.ts', 'typescript', 'h-a', content.length);

    const base = `${SMELLS_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}&category=todo_comment`;
    const full = get(`${base}&limit=50`, deps).res.json<{ findings: Array<{ line: number }> }>();
    expect(full.findings).toHaveLength(3);

    const page0 = get(`${base}&limit=1&offset=0`, deps).res.json<{
      findings: Array<{ line: number }>;
      total: number;
    }>();
    // offset=0 keeps the legacy shape (no offset/has_more keys).
    expect(Object.hasOwn(page0, 'offset')).toBe(false);

    const page1Res = get(`${base}&limit=1&offset=1`, deps).res;
    expect(page1Res.status).toBe(200);
    const page1 = page1Res.json<{
      findings: Array<{ line: number }>;
      total: number;
      offset: number;
      limit: number;
      has_more: boolean;
    }>();
    expect(page1.offset).toBe(1);
    expect(page1.limit).toBe(1);
    expect(page1.total).toBe(3);
    expect(page1.has_more).toBe(true);
    expect(page1.findings[0]?.line).toBe(full.findings[1]?.line);

    const page2 = get(`${base}&limit=1&offset=2`, deps).res.json<{
      findings: Array<{ line: number }>;
      has_more: boolean;
    }>();
    expect(page2.findings[0]?.line).toBe(full.findings[2]?.line);
    expect(page2.has_more).toBe(false);

    const badOffset = get(`${base}&offset=-1`, deps).res;
    expect(badOffset.status).toBe(400);
    expect(badOffset.json<{ error: string }>().error).toBe('Invalid offset (non-negative integer)');
    const badLimit = get(`${base}&limit=1&offset=9999999`, deps).res;
    expect(badLimit.status).toBe(400);
  });

  it('returns errors for missing project, unknown project and invalid smell query', () => {
    const missing = get(SMELLS_ROUTE_PATH, deps).res;
    expect(missing.status).toBe(400);
    expect(missing.json<{ error: string }>().error).toBe('Missing ?project= query param');

    const unknown = get(`${SMELLS_ROUTE_PATH}?project=%2Fnope`, deps).res;
    expect(unknown.status).toBe(404);
    expect(unknown.json<{ error: string }>().error).toContain('unknown /nope');

    const invalid = get(
      `${SMELLS_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}&priority_threshold=bogus`,
      deps,
    ).res;
    expect(invalid.status).toBe(400);
    expect(invalid.json<{ error: string }>().error).toBe(
      'Invalid priority_threshold (high|medium|low)',
    );
  });

  it('serves graph JSON with legacy shape, cache HIT, and 304 revalidation', () => {
    const a = addSymbol(store, 'src/a.ts');
    const b = addSymbol(store, 'src/b.ts');
    store.insertEdge(a, b, 'calls');

    const url = `${GRAPH_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}`;
    const first = get(url, deps);
    expect(first.res.status).toBe(200);
    expect(first.res.headers['x-cache']).toBe('MISS');
    const body = first.res.json<{
      nodes: unknown[];
      edges: unknown[];
      communities: unknown[];
      page?: unknown;
    }>();
    expect(Object.keys(body).sort()).toEqual(['communities', 'edges', 'nodes']);
    expect(body.page).toBeUndefined();
    expect(body.nodes).toHaveLength(2);
    expect(body.edges).toHaveLength(1);

    const second = get(url, deps);
    expect(second.res.headers['x-cache']).toBe('HIT');
    expect(second.res.body?.equals(first.res.body!)).toBe(true);

    const third = get(url, deps, { 'if-none-match': String(first.res.headers.etag) });
    expect(third.res.status).toBe(304);
    expect(third.res.body).toBeNull();
  });

  it('paginates graph nodes and filters edges to the returned page when offset/limit is given', () => {
    const a = addSymbol(store, 'src/a.ts');
    const b = addSymbol(store, 'src/b.ts');
    store.insertEdge(a, b, 'calls');

    const base = `${GRAPH_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}`;
    const full = get(base, deps).res.json<{
      nodes: Array<{ id: string }>;
      edges: Array<{ id?: string }>;
    }>();
    expect(full.nodes).toHaveLength(2);

    const page = get(`${base}&limit=1&offset=0`, deps).res.json<{
      nodes: Array<{ id: string }>;
      edges: unknown[];
      communities: unknown[];
      page: { offset: number; limit: number; total_nodes: number; has_more: boolean };
    }>();
    expect(page.nodes).toHaveLength(1);
    expect(page.edges).toHaveLength(0);
    expect(page.page).toMatchObject({ offset: 0, limit: 1, total_nodes: 2, has_more: true });
    expect(page.communities.length).toBeGreaterThanOrEqual(0);

    const second = get(`${base}&limit=1&offset=1`, deps).res.json<{
      nodes: Array<{ id: string }>;
      page: { has_more: boolean };
    }>();
    expect(second.nodes[0]?.id).toBe(full.nodes[1]?.id);
    expect(second.page.has_more).toBe(false);

    // The paginated payload is NOT the cached full-graph key: the full key
    // still returns the unpaginated shape.
    const again = get(base, deps).res.json<{ nodes: unknown[]; page?: unknown }>();
    expect(again.nodes).toHaveLength(2);
    expect(again.page).toBeUndefined();
  });

  it('serves cached graph HTML with X-Graph-* headers and text/html errors', () => {
    const a = addSymbol(store, 'src/a.ts');
    const b = addSymbol(store, 'src/b.ts');
    store.insertEdge(a, b, 'calls');

    const url = `${GRAPH_HTML_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}`;
    const first = get(url, deps);
    expect(first.res.status).toBe(200);
    expect(first.res.headers['content-type']).toBe('text/html');
    expect(first.res.headers['x-graph-nodes']).toBe('2');
    expect(first.res.headers['x-graph-edges']).toBe('1');
    expect(first.res.headers['x-cache']).toBe('MISS');
    expect(first.res.body?.toString('utf8')).toContain('<!DOCTYPE html');

    const second = get(url, deps);
    expect(second.res.headers['x-cache']).toBe('HIT');
    expect(second.res.headers['x-graph-nodes']).toBe('2');

    const missing = get(GRAPH_HTML_ROUTE_PATH, deps).res;
    expect(missing.status).toBe(400);
    expect(missing.headers['content-type']).toBe('text/plain');
    expect(missing.body?.toString('utf8')).toBe('Missing ?project= query param');

    const unknown = get(`${GRAPH_HTML_ROUTE_PATH}?project=%2Fnope`, deps).res;
    expect(unknown.status).toBe(404);
    expect(unknown.headers['content-type']).toBe('text/plain');
  });

  it('normalizes malformed numeric graph params so they cannot poison the default cache entry', () => {
    const a = addSymbol(store, 'src/a.ts');
    const b = addSymbol(store, 'src/b.ts');
    store.insertEdge(a, b, 'calls');

    const base = `${GRAPH_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}`;
    const malformed = get(
      `${base}&depth=abc&maxFiles=abc&maxNodes=abc&highlightDepth=abc`,
      deps,
    ).res;
    expect(malformed.status).toBe(200);
    const normal = get(base, deps).res;
    expect(normal.headers['x-cache']).toBe('HIT');
    expect(normal.body?.equals(malformed.body!)).toBe(true);

    const htmlBase = `${GRAPH_HTML_ROUTE_PATH}?project=${encodeURIComponent(projectRoot)}`;
    const htmlMalformed = get(`${htmlBase}&highlightDepth=abc`, deps).res;
    expect(htmlMalformed.status).toBe(200);
    expect(htmlMalformed.body?.toString('utf8')).not.toContain('highlightDepth = NaN');
    const htmlNormal = get(htmlBase, deps).res;
    expect(htmlNormal.headers['x-cache']).toBe('HIT');
    expect(htmlNormal.body?.equals(htmlMalformed.body!)).toBe(true);
  });
});
