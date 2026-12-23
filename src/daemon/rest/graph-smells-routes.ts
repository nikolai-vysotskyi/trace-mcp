/**
 * Daemon-owned REST handlers for the graph and code-smell endpoints:
 *
 *   GET /api/projects/graph       — D3 graph JSON { nodes, edges, communities }
 *   GET /api/projects/graph/html  — self-contained D3 HTML
 *   GET /api/projects/smells      — code-smell findings JSON
 *
 * `src/cli.ts` owns the HTTP server and project resolution; its request
 * handler delegates to {@link handleGraphSmellsRequest} (passing
 * `resolveProjectForRest` and `writeProjectResolutionError`) and returns when
 * this returns true. Keeping the route bodies here lets them share the
 * bounded response cache, ETag validation, cache headers and pagination
 * without touching the daemon's tool families or the CLI surface.
 *
 * Compatibility: with no new query params the JSON response bytes are
 * unchanged. Additive params:
 *   - `offset`, `limit` on /smells paginate `findings` (existing `total` and
 *     `summary` still describe the full scan); `offset`/`has_more` are added
 *     only when `offset > 0`.
 *   - `offset`, `limit` on /graph are opt-in: nodes are sliced and edges are
 *     kept only when both endpoints are on the page, with a `page` summary.
 *   - `ETag` + `If-None-Match` → 304; `X-Cache: HIT|MISS`; `Cache-Control:
 *     private, max-age=0, must-revalidate`.
 */

import fs from 'node:fs';
import type http from 'node:http';
import { parseProjectSmellsQuery } from '../../api/project-smells-query.js';
import type { Store } from '../../db/store.js';
import { TOPOLOGY_DB_PATH } from '../../global.js';
import { buildGraphData, generateHtml } from '../../tools/analysis/visualize.js';
import { scanCodeSmells } from '../../tools/quality/code-smells.js';
import { TopologyStore } from '../../topology/topology-db.js';
import {
  type CachedResponseEntry,
  createResponseEntry,
  getRestResponseCache,
  sendCachedEntry,
} from './response-cache.js';

export const GRAPH_ROUTE_PATH = '/api/projects/graph';
export const GRAPH_HTML_ROUTE_PATH = '/api/projects/graph/html';
export const SMELLS_ROUTE_PATH = '/api/projects/smells';

const GRAPH_CACHE_TTL_MS = 30_000;
const SMELLS_CACHE_TTL_MS = 10_000;
const MAX_PAGINATION_OFFSET = 1_000_000;

const CACHE_EXPOSED_HEADERS = ['X-Cache', 'ETag', 'X-Total-Count'] as const;

/** Shape expected from cli.ts's `resolveProjectForRest` error branch. */
export interface GraphProjectResolutionFailure {
  ok: false;
  status: 404 | 409 | 503;
  reason: 'not_registered' | 'folder_missing' | 'loading' | 'indexing' | 'quarantined';
  message: string;
  retryAfterSec?: number;
}

export type GraphProjectResolution =
  | { ok: true; managed: { store: Store } }
  | GraphProjectResolutionFailure;

export interface GraphSmellsRouteDeps {
  resolveProject: (root: string) => GraphProjectResolution;
  writeProjectResolutionError: (
    res: http.ServerResponse,
    resolution: GraphProjectResolutionFailure,
    contentType?: 'json' | 'text',
  ) => void;
}

interface GraphRouteParams {
  scope: string;
  depth: number;
  granularity: 'file' | 'symbol';
  layout: 'force' | 'hierarchical' | 'radial';
  hideIsolated: boolean;
  symbolKinds?: string[];
  maxFiles?: number;
  maxNodes?: number;
  includeBottlenecks: boolean;
  highlightDepth?: number;
  offset?: number;
  limit?: number;
}

interface ParsedIntParam {
  ok: true;
  value: number | undefined;
}

interface ParsedIntError {
  ok: false;
  error: string;
}

function parseIntParam(
  url: URL,
  name: string,
  opts: { max?: number } = {},
): ParsedIntParam | ParsedIntError {
  if (!url.searchParams.has(name)) return { ok: true, value: undefined };
  const raw = url.searchParams.get(name) ?? '';
  if (!/^\d+$/.test(raw)) {
    return { ok: false, error: `Invalid ${name} (non-negative integer)` };
  }
  const value = Number.parseInt(raw, 10);
  if (!Number.isSafeInteger(value) || value < 0) {
    return { ok: false, error: `Invalid ${name} (non-negative integer)` };
  }
  if (opts.max !== undefined && value > opts.max) {
    return { ok: false, error: `Invalid ${name} (maximum ${opts.max})` };
  }
  return { ok: true, value };
}

/** Strict optional integer param; malformed values fall back to "omitted". */
function parseOptionalInt(url: URL, name: string): number | undefined {
  const raw = url.searchParams.get(name);
  if (raw === null || raw === '') return undefined;
  if (!/^[+-]?\d+$/.test(raw)) return undefined;
  const value = Number.parseInt(raw, 10);
  return Number.isSafeInteger(value) ? value : undefined;
}

/**
 * Distinct cache-key encoding for numeric params. `JSON.stringify` turns NaN
 * and ±Infinity into `null`, which would collide with an omitted param; keep
 * non-finite values as a distinct string sentinel instead.
 */
function cacheNumberKey(value: number | undefined): number | string | null {
  if (value === undefined) return null;
  return Number.isFinite(value) ? value : `nonfinite:${String(value)}`;
}

function parseGraphParams(
  url: URL,
): { ok: true; value: GraphRouteParams } | { ok: false; error: string } {
  const offset = parseIntParam(url, 'offset', { max: MAX_PAGINATION_OFFSET });
  if (!offset.ok) return offset;
  const limit = parseIntParam(url, 'limit', { max: MAX_PAGINATION_OFFSET });
  if (!limit.ok) return limit;

  const layoutRaw = url.searchParams.get('layout') ?? 'force';
  const granularityRaw = url.searchParams.get('granularity') ?? 'file';
  return {
    ok: true,
    value: {
      scope: url.searchParams.get('scope') ?? 'project',
      depth: parseOptionalInt(url, 'depth') ?? 2,
      granularity: granularityRaw as 'file' | 'symbol',
      layout: layoutRaw as 'force' | 'hierarchical' | 'radial',
      hideIsolated: url.searchParams.get('hideIsolated') !== 'false',
      symbolKinds: url.searchParams.get('symbolKinds')?.split(',').filter(Boolean),
      maxFiles: parseOptionalInt(url, 'maxFiles'),
      maxNodes: parseOptionalInt(url, 'maxNodes'),
      includeBottlenecks: url.searchParams.get('includeBottlenecks') === 'true',
      highlightDepth: parseOptionalInt(url, 'highlightDepth'),
      offset: offset.value,
      limit: limit.value,
    },
  };
}

/**
 * Cheap change detector for the managed store. `total_changes()` counts rows
 * written on this connection (the daemon's indexing pipeline uses it) and
 * `PRAGMA data_version` bumps for commits from other connections; together
 * they invalidate cached routes on reindex without any write-path wiring.
 * Returns null when unavailable — callers then bypass the cache.
 */
export function computeStoreCacheVersion(store: Pick<Store, 'db'>): string | null {
  try {
    const db = store.db;
    const row = db.prepare('SELECT total_changes() AS c').get() as { c?: number } | undefined;
    const totalChanges = row?.c ?? 0;
    let dataVersion = 0;
    try {
      const raw = db.pragma('data_version', { simple: true });
      if (typeof raw === 'number' && Number.isFinite(raw)) dataVersion = raw;
    } catch {
      /* pragma unavailable — total_changes alone still invalidates our writes */
    }
    return `${totalChanges}:${dataVersion}`;
  } catch {
    return null;
  }
}

function graphCacheKey(
  route: string,
  projectRoot: string,
  version: string | null,
  params: GraphRouteParams,
  extra: readonly unknown[] = [],
): string | null {
  if (version === null) return null;
  return `${route}|${projectRoot}|${version}|${JSON.stringify([
    params.scope,
    cacheNumberKey(params.depth),
    params.granularity,
    params.layout,
    params.hideIsolated,
    params.symbolKinds ?? null,
    cacheNumberKey(params.maxFiles),
    cacheNumberKey(params.maxNodes),
    params.includeBottlenecks,
    cacheNumberKey(params.highlightDepth),
    cacheNumberKey(params.offset),
    cacheNumberKey(params.limit),
    ...extra,
  ])}`;
}

function withTopologyStore<T>(fn: (topoStore: TopologyStore | undefined) => T): T {
  let topoStore: TopologyStore | undefined;
  try {
    if (fs.existsSync(TOPOLOGY_DB_PATH)) topoStore = new TopologyStore(TOPOLOGY_DB_PATH);
  } catch {
    /* subproject support is optional */
  }
  try {
    return fn(topoStore);
  } finally {
    topoStore?.close();
  }
}

function buildGraphJsonBuffer(store: Store, projectRoot: string, params: GraphRouteParams): Buffer {
  const { nodes, edges, communities } = withTopologyStore((topoStore) =>
    buildGraphData(store, {
      scope: params.scope,
      depth: params.depth,
      granularity: params.granularity,
      layout: params.layout,
      hideIsolated: params.hideIsolated,
      symbolKinds: params.symbolKinds,
      maxFiles: params.maxFiles,
      maxNodes: params.maxNodes,
      topoStore,
      projectRoot,
      includeBottlenecks: params.includeBottlenecks,
    }),
  );

  const paginate = params.offset !== undefined || params.limit !== undefined;
  if (!paginate) {
    // Exact legacy shape; locals drop as soon as the serialized Buffer exists.
    return Buffer.from(JSON.stringify({ nodes, edges, communities }), 'utf8');
  }

  const offset = params.offset ?? 0;
  const end = params.limit === undefined ? undefined : offset + params.limit;
  const pageNodes = nodes.slice(offset, end);
  const pageIds = new Set(pageNodes.map((node) => node.id));
  const pageEdges = edges.filter((edge) => pageIds.has(edge.source) && pageIds.has(edge.target));
  return Buffer.from(
    JSON.stringify({
      nodes: pageNodes,
      edges: pageEdges,
      communities,
      page: {
        offset,
        limit: params.limit ?? null,
        total_nodes: nodes.length,
        total_edges: edges.length,
        has_more: offset + pageNodes.length < nodes.length,
      },
    }),
    'utf8',
  );
}

function buildGraphHtmlBuffer(
  store: Store,
  projectRoot: string,
  params: GraphRouteParams,
  opts: { embedded: boolean; theme: string },
): { body: Buffer; headers: Record<string, string> } {
  const { nodes, edges, communities } = withTopologyStore((topoStore) =>
    buildGraphData(store, {
      scope: params.scope,
      depth: params.depth,
      granularity: params.granularity,
      layout: params.layout,
      hideIsolated: params.hideIsolated,
      symbolKinds: params.symbolKinds,
      maxFiles: params.maxFiles,
      maxNodes: params.maxNodes,
      topoStore,
      projectRoot,
      highlightDepth: params.highlightDepth,
    }),
  );
  let html = generateHtml(nodes, edges, communities, params.layout, {
    highlightDepth: params.highlightDepth,
  });
  if (opts.embedded) {
    const bg = opts.theme === 'light' ? '#f0f0f0' : '#1c1c1e';
    const textColor = opts.theme === 'light' ? '#333' : '#ccc';
    const embeddedCSS = `<style>
                body { background: ${bg} !important; }
                #controls { display: none !important; }
                #stats { display: none !important; }
                .node text { fill: ${textColor} !important; }
              </style>`;
    html = html.replace('</head>', `${embeddedCSS}</head>`);
  }
  return {
    body: Buffer.from(html, 'utf8'),
    headers: {
      'X-Graph-Nodes': String(nodes.length),
      'X-Graph-Edges': String(edges.length),
      'X-Graph-Communities': String(communities.length),
    },
  };
}

type ProjectSmellsQueryValue = Extract<
  ReturnType<typeof parseProjectSmellsQuery>,
  { ok: true }
>['value'];

function buildSmellsJson(
  store: Store,
  projectRoot: string,
  parsed: ProjectSmellsQueryValue,
  offset: number,
): { body: Buffer; total: number } | { error: string; status: number } {
  const limit = parsed.limit;
  const result = scanCodeSmells(store, projectRoot, {
    category: parsed.category,
    priority_threshold: parsed.priorityThreshold,
    // Ask for enough rows to apply the offset locally; the scanner still
    // computes `total`/`summary` over the whole scan.
    limit: Math.min(offset + limit, MAX_PAGINATION_OFFSET),
  });
  if (result.isErr()) {
    const errObj = result.error;
    const message =
      'message' in errObj ? errObj.message : 'detail' in errObj ? errObj.detail : errObj.code;
    const status = errObj.code === 'VALIDATION_ERROR' ? 400 : 500;
    return { error: message, status };
  }
  const value = result.value;
  const findings = offset > 0 ? value.findings.slice(offset, offset + limit) : value.findings;
  const payload =
    offset > 0
      ? {
          files_scanned: value.files_scanned,
          findings,
          summary: value.summary,
          total: value.total,
          offset,
          limit,
          has_more: offset + findings.length < value.total,
        }
      : {
          files_scanned: value.files_scanned,
          findings,
          summary: value.summary,
          total: value.total,
        };
  return {
    body: Buffer.from(JSON.stringify(payload), 'utf8'),
    total: value.total,
  };
}

function writeJsonError(res: http.ServerResponse, status: number, error: string): void {
  res.writeHead(status, { 'Content-Type': 'application/json' });
  res.end(JSON.stringify({ error }));
}

function serveEntry(
  req: http.IncomingMessage,
  res: http.ServerResponse,
  entry: CachedResponseEntry,
  hit: boolean,
  exposeHeaders: readonly string[],
): void {
  sendCachedEntry(req, res, entry, { hit, exposeHeaders });
}

export function handleGraphRequest(
  req: http.IncomingMessage,
  res: http.ServerResponse,
  url: URL,
  deps: GraphSmellsRouteDeps,
): void {
  const projectRoot = url.searchParams.get('project');
  if (!projectRoot) {
    writeJsonError(res, 400, 'Missing ?project= query param');
    return;
  }
  const parsed = parseGraphParams(url);
  if (!parsed.ok) {
    writeJsonError(res, 400, parsed.error);
    return;
  }
  const resolution = deps.resolveProject(projectRoot);
  if (!resolution.ok) {
    deps.writeProjectResolutionError(res, resolution);
    return;
  }
  const params = parsed.value;
  try {
    const version = computeStoreCacheVersion(resolution.managed.store);
    const scope = `graph|${projectRoot}`;
    const key = graphCacheKey('graph', projectRoot, version, params);
    const cache = getRestResponseCache();
    if (key) {
      const cached = cache.get(key);
      if (cached) {
        serveEntry(req, res, cached, true, CACHE_EXPOSED_HEADERS);
        return;
      }
    }
    const body = buildGraphJsonBuffer(resolution.managed.store, projectRoot, params);
    const entry = createResponseEntry(body, {
      contentType: 'application/json',
      scope,
      version: version ?? 'bypass',
      ttlMs: GRAPH_CACHE_TTL_MS,
    });
    if (key) cache.set(key, entry);
    serveEntry(req, res, entry, false, CACHE_EXPOSED_HEADERS);
  } catch (e) {
    writeJsonError(res, 500, (e as Error & { stack?: string })?.message ?? 'Graph build failed');
  }
}

export function handleGraphHtmlRequest(
  req: http.IncomingMessage,
  res: http.ServerResponse,
  url: URL,
  deps: GraphSmellsRouteDeps,
): void {
  const projectRoot = url.searchParams.get('project');
  if (!projectRoot) {
    res.writeHead(400, { 'Content-Type': 'text/plain' });
    res.end('Missing ?project= query param');
    return;
  }
  const parsed = parseGraphParams(url);
  if (!parsed.ok) {
    res.writeHead(400, { 'Content-Type': 'text/plain' });
    res.end(parsed.error);
    return;
  }
  const resolution = deps.resolveProject(projectRoot);
  if (!resolution.ok) {
    deps.writeProjectResolutionError(res, resolution, 'text');
    return;
  }
  const params = parsed.value;
  const embedded = url.searchParams.get('embedded') === 'true';
  const theme = url.searchParams.get('theme') ?? 'dark';
  try {
    const version = computeStoreCacheVersion(resolution.managed.store);
    const scope = `graph-html|${projectRoot}`;
    const key = graphCacheKey('graph-html', projectRoot, version, params, [embedded, theme]);
    const cache = getRestResponseCache();
    if (key) {
      const cached = cache.get(key);
      if (cached) {
        serveEntry(req, res, cached, true, CACHE_EXPOSED_HEADERS);
        return;
      }
    }
    const { body, headers } = buildGraphHtmlBuffer(resolution.managed.store, projectRoot, params, {
      embedded,
      theme,
    });
    const entry = createResponseEntry(body, {
      contentType: 'text/html',
      headers,
      scope,
      version: version ?? 'bypass',
      ttlMs: GRAPH_CACHE_TTL_MS,
    });
    if (key) cache.set(key, entry);
    serveEntry(req, res, entry, false, CACHE_EXPOSED_HEADERS);
  } catch (e) {
    res.writeHead(500, { 'Content-Type': 'text/plain' });
    res.end((e as Error & { stack?: string })?.message ?? 'Graph build failed');
  }
}

export function handleSmellsRequest(
  req: http.IncomingMessage,
  res: http.ServerResponse,
  url: URL,
  deps: GraphSmellsRouteDeps,
): void {
  const projectRoot = url.searchParams.get('project');
  if (!projectRoot) {
    writeJsonError(res, 400, 'Missing ?project= query param');
    return;
  }
  const parsed = parseProjectSmellsQuery(url);
  if (!parsed.ok) {
    writeJsonError(res, 400, parsed.error);
    return;
  }
  const offsetParam = parseIntParam(url, 'offset', { max: MAX_PAGINATION_OFFSET });
  if (!offsetParam.ok) {
    writeJsonError(res, 400, offsetParam.error);
    return;
  }
  const resolution = deps.resolveProject(projectRoot);
  if (!resolution.ok) {
    deps.writeProjectResolutionError(res, resolution);
    return;
  }
  const offset = offsetParam.value ?? 0;
  const params = parsed.value;
  try {
    const version = computeStoreCacheVersion(resolution.managed.store);
    const scope = `smells|${projectRoot}`;
    const key =
      version === null
        ? null
        : `smells|${projectRoot}|${version}|${JSON.stringify([
            params.category ?? null,
            params.priorityThreshold ?? null,
            params.limit,
            offset,
          ])}`;
    const cache = getRestResponseCache();
    if (key) {
      const cached = cache.get(key);
      if (cached) {
        serveEntry(req, res, cached, true, CACHE_EXPOSED_HEADERS);
        return;
      }
    }
    const built = buildSmellsJson(resolution.managed.store, projectRoot, params, offset);
    if ('error' in built) {
      writeJsonError(res, built.status, built.error);
      return;
    }
    const entry = createResponseEntry(built.body, {
      contentType: 'application/json',
      headers: { 'X-Total-Count': String(built.total) },
      scope,
      version: version ?? 'bypass',
      ttlMs: SMELLS_CACHE_TTL_MS,
    });
    if (key) cache.set(key, entry);
    serveEntry(req, res, entry, false, CACHE_EXPOSED_HEADERS);
  } catch (e) {
    writeJsonError(
      res,
      500,
      (e as Error & { stack?: string })?.message ?? 'Failed to scan code smells',
    );
  }
}

/**
 * Route dispatcher for the daemon HTTP request handler. Returns true when the
 * request matched one of the graph/smells routes and a response was written.
 */
export function handleGraphSmellsRequest(
  req: http.IncomingMessage,
  res: http.ServerResponse,
  url: URL,
  deps: GraphSmellsRouteDeps,
): boolean {
  if (req.method !== 'GET') return false;
  if (url.pathname === GRAPH_ROUTE_PATH) {
    handleGraphRequest(req, res, url, deps);
    return true;
  }
  if (url.pathname === GRAPH_HTML_ROUTE_PATH) {
    handleGraphHtmlRequest(req, res, url, deps);
    return true;
  }
  if (url.pathname === SMELLS_ROUTE_PATH) {
    handleSmellsRequest(req, res, url, deps);
    return true;
  }
  return false;
}
