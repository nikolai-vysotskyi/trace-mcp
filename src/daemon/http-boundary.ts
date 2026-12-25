/**
 * Request boundary for the daemon's HTTP listener.
 *
 * Loopback is NOT an authentication boundary: any web page the user visits can
 * make the browser send requests to http://127.0.0.1:3741, and DNS rebinding
 * lets an attacker page address the daemon by its own hostname while the Host
 * header looks like the attacker's domain. This module makes the listener's
 * trust decisions explicit before any route runs:
 *
 * 1. Host must name loopback (127.0.0.1 / localhost / [::1]) unless the daemon
 *    was started with the explicit remote override.
 * 2. A browser Origin is rejected unless it is the desktop app's own origin.
 *    Requests with no Origin (CLI, stdio proxy, curl, MCP HTTP clients) are
 *    allowed when Host is loopback.
 * 3. Browser cross-site/same-site metadata is refused unless the Origin is the
 *    app origin; this catches browser requests that omit Origin.
 * 4. State-changing REST routes under /api/ require the per-install token.
 *    The token is delivered to the Electron renderer via preload and to Node
 *    callers via <data-dir>/daemon-token (mode 0600).
 */
import { timingSafeEqual } from 'node:crypto';
import { DAEMON_TOKEN_HEADER } from './daemon-token.js';

/** Origin of the Electron renderer, served from a registered custom scheme. */
export const APP_RENDERER_ORIGIN = 'trace-app://app';

export const DAEMON_TOKEN_MAX_LENGTH = 512;

const LOOPBACK_HOSTNAMES = new Set(['127.0.0.1', 'localhost', '::1', '::ffff:127.0.0.1']);

function isLoopbackHostname(hostname: string): boolean {
  const h = hostname.toLowerCase();
  if (LOOPBACK_HOSTNAMES.has(h)) return true;
  const v4 = /^127\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(h);
  return !!v4 && v4.slice(1).every((part) => Number(part) <= 255);
}

export type HeaderBag = Record<string, string | string[] | undefined>;

function headerValue(headers: HeaderBag, name: string): string | undefined {
  const raw = headers[name] ?? headers[name.toLowerCase()];
  if (Array.isArray(raw)) return raw.join(',');
  return raw;
}

/**
 * Parse and validate a Host header value. Accepts `host`, `host:port`,
 * `[::1]`, `[::1]:port`, `127.0.0.1:port`, `localhost:port`. Rejects userinfo,
 * suffix tricks, whitespace, and anything outside the loopback literals.
 */
export function isLoopbackHostHeader(value: string | undefined): boolean {
  if (typeof value !== 'string') return false;
  const raw = value.trim();
  if (raw.length === 0 || /\s/.test(raw) || raw.includes('@') || raw.includes('/')) return false;

  let hostname: string;
  if (raw.startsWith('[')) {
    const close = raw.indexOf(']');
    if (close < 0) return false;
    hostname = raw.slice(1, close);
    const rest = raw.slice(close + 1);
    if (rest.length > 0 && !/^:\d{1,5}$/.test(rest)) return false;
  } else if (raw.includes(':')) {
    // Unbracketed IPv6 (`::1`) or extra colons are not valid Host values.
    const lastColon = raw.lastIndexOf(':');
    if (raw.indexOf(':') !== lastColon) return false;
    const portPart = raw.slice(lastColon + 1);
    if (!/^\d{1,5}$/.test(portPart)) return false;
    hostname = raw.slice(0, lastColon);
  } else {
    hostname = raw;
  }
  return isLoopbackHostname(hostname);
}

/**
 * Exact Host values the MCP SDK's DNS-rebinding guard accepts for this
 * listener. The SDK compares Host strings verbatim, so this includes the
 * actual bind host (in bracketed IPv6 form when needed) alongside the standard
 * loopback aliases, each with and without the bound port. The outer boundary
 * already validates the Host; the SDK list must still cover the address the
 * daemon was started on (for example `--host 127.0.0.2`).
 */
export function buildMcpAllowedHosts(bindHost: string, port: number): string[] {
  const hosts = new Set<string>();
  const addHost = (hostname: string): void => {
    const bare = hostname
      .trim()
      .toLowerCase()
      .replace(/^\[|\]$/g, '');
    if (!bare) return;
    const formatted = bare.includes(':') ? `[${bare}]` : bare;
    hosts.add(formatted);
    hosts.add(`${formatted}:${port}`);
  };
  addHost(bindHost);
  for (const alias of ['127.0.0.1', 'localhost', '::1', '::ffff:127.0.0.1']) {
    addHost(alias);
  }
  return [...hosts];
}

/** True only for the desktop app's renderer origin. Never accepts `null`. */
export function isAllowedOrigin(origin: string | undefined): boolean {
  return typeof origin === 'string' && origin === APP_RENDERER_ORIGIN;
}

export function isStateChangingMethod(method: string): boolean {
  const upper = method.toUpperCase();
  return upper !== 'GET' && upper !== 'HEAD' && upper !== 'OPTIONS';
}

function tokensEqual(a: string, b: string): boolean {
  const ab = Buffer.from(a, 'utf-8');
  const bb = Buffer.from(b, 'utf-8');
  if (ab.length !== bb.length || ab.length === 0) return false;
  return timingSafeEqual(ab, bb);
}

/** Extract the token from `X-Trace-Token` or `Authorization: Bearer <token>`. */
export function extractRequestToken(headers: HeaderBag): string | null {
  const direct = headerValue(headers, DAEMON_TOKEN_HEADER)?.trim();
  if (direct) return direct.length <= DAEMON_TOKEN_MAX_LENGTH ? direct : null;
  const auth = headerValue(headers, 'authorization')?.trim();
  if (!auth) return null;
  const match = /^Bearer\s+(.+)$/i.exec(auth);
  if (!match) return null;
  const token = match[1].trim();
  return token.length > 0 && token.length <= DAEMON_TOKEN_MAX_LENGTH ? token : null;
}

export interface BoundaryRequest {
  method: string;
  /** Pathname without query string. */
  path: string;
  headers: HeaderBag;
}

export interface BoundaryOptions {
  /** Started with `--allow-remote` for a non-loopback bind. */
  allowRemote?: boolean;
  /** Current daemon token; null/empty fails closed for authenticated routes. */
  token: string | null;
}

export type BoundaryResult =
  | { ok: true; appOrigin: boolean }
  | { ok: false; status: 403; error: string };

export const ALLOWED_PREFLIGHT_METHODS = new Set(['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE']);
export const ALLOWED_PREFLIGHT_HEADERS = new Set([
  'accept',
  'authorization',
  'cache-control',
  'content-type',
  'if-none-match',
  'mcp-protocol-version',
  'mcp-session-id',
  'x-trace-project',
  'x-trace-token',
]);

export function evaluateHttpBoundary(
  request: BoundaryRequest,
  options: BoundaryOptions,
): BoundaryResult {
  const host = headerValue(request.headers, 'host');
  if (!options.allowRemote && !isLoopbackHostHeader(host)) {
    return { ok: false, status: 403, error: 'Invalid Host header' };
  }

  const origin = headerValue(request.headers, 'origin');
  const appOrigin = origin !== undefined;
  if (appOrigin && !isAllowedOrigin(origin)) {
    return { ok: false, status: 403, error: 'Origin not allowed' };
  }

  const fetchSite = headerValue(request.headers, 'sec-fetch-site')?.trim().toLowerCase();
  if ((fetchSite === 'cross-site' || fetchSite === 'same-site') && origin !== APP_RENDERER_ORIGIN) {
    return { ok: false, status: 403, error: 'Cross-site request rejected' };
  }

  if (
    (request.path === '/api' || request.path.startsWith('/api/')) &&
    isStateChangingMethod(request.method)
  ) {
    const supplied = extractRequestToken(request.headers);
    if (!options.token || !supplied || !tokensEqual(supplied, options.token)) {
      return { ok: false, status: 403, error: 'Missing or invalid daemon token' };
    }
  }

  return { ok: true, appOrigin };
}

export interface PreflightDecision {
  status: 204 | 403;
  headers: Record<string, string>;
}

/**
 * Validate an OPTIONS preflight. Only the app origin is allowed; it may ask
 * for the methods/headers the desktop UI actually uses, echoed individually
 * rather than as a blanket allow-list.
 */
export function evaluatePreflight(headers: HeaderBag, appOrigin: boolean): PreflightDecision {
  const origin = headerValue(headers, 'origin');
  if (origin === undefined) {
    return { status: 204, headers: {} };
  }
  if (!appOrigin || !isAllowedOrigin(origin)) {
    return { status: 403, headers: {} };
  }
  const requestedMethod = headerValue(headers, 'access-control-request-method')
    ?.trim()
    .toUpperCase();
  const requestedHeadersRaw = headerValue(headers, 'access-control-request-headers') ?? '';
  const requestedHeaders = requestedHeadersRaw
    .split(',')
    .map((item) => item.trim().toLowerCase())
    .filter(Boolean);

  const responseHeaders: Record<string, string> = {
    'Access-Control-Allow-Origin': APP_RENDERER_ORIGIN,
    'Access-Control-Allow-Headers':
      requestedHeaders.length > 0 ? requestedHeaders.join(', ') : 'content-type, x-trace-token',
    Vary: 'Origin',
  };
  if (requestedMethod) {
    if (!ALLOWED_PREFLIGHT_METHODS.has(requestedMethod)) {
      return { status: 403, headers: {} };
    }
    responseHeaders['Access-Control-Allow-Methods'] = requestedMethod;
  }
  if (requestedHeaders.some((name) => !ALLOWED_PREFLIGHT_HEADERS.has(name))) {
    return { status: 403, headers: {} };
  }
  // Chromium Private Network Access asks for this before a non-loopback
  // document reaches the loopback listener. Only the app origin is answered,
  // and it already owns the loopback channel.
  if (headerValue(headers, 'access-control-request-private-network') === 'true') {
    responseHeaders['Access-Control-Allow-Private-Network'] = 'true';
  }
  return { status: 204, headers: responseHeaders };
}
