/**
 * Minimal HTTP/HTTPS POST transport for the one-shot runner.
 *
 * Deliberately uses node:http/node:https instead of global fetch: Node's
 * built-in undici fetch enforces a 300 s headersTimeout/bodyTimeout by
 * default, which killed long non-streaming completions with `fetch failed`
 * even when TRACE_MCP_ONESHOT_TIMEOUT_MS was raised. Here the caller's
 * timeoutMs is the only request deadline (plus normal OS TCP timeouts).
 */
import http from 'node:http';
import https from 'node:https';
import { checkOutboundUrl, type SsrfGuardOptions } from '../utils/ssrf-guard.js';

export interface OneshotHttpPostRequest {
  url: string;
  headers: Record<string, string>;
  body: string;
  timeoutMs: number;
  /** SSRF guard options; local base URLs may opt into private networks. */
  guard?: SsrfGuardOptions;
  /**
   * Sees each body chunk as it arrives. Return true to finish the response early
   * (the body read so far is returned); throw to abort the request with that error.
   */
  onChunk?: (chunk: Buffer, status: number) => boolean;
}

export interface OneshotHttpPostResponse {
  status: number;
  body: string;
}

export class OneshotHttpTimeoutError extends Error {
  constructor(timeoutMs: number) {
    super(`request timed out after ${timeoutMs}ms`);
    this.name = 'OneshotHttpTimeoutError';
  }
}

/** POST a body, read the full response, and enforce timeoutMs end-to-end. */
export async function httpPost(req: OneshotHttpPostRequest): Promise<OneshotHttpPostResponse> {
  const guard = await checkOutboundUrl(req.url, req.guard ?? {});
  if (!guard.ok) {
    throw new Error(`SSRF guard refused ${req.url}: ${guard.reason ?? 'blocked'}`);
  }

  let parsed: URL;
  try {
    parsed = new URL(req.url);
  } catch {
    throw new Error(`invalid URL: ${req.url}`);
  }
  const transport =
    parsed.protocol === 'https:' ? https : parsed.protocol === 'http:' ? http : null;
  if (!transport) throw new Error(`unsupported protocol: ${parsed.protocol}`);

  const payload = Buffer.from(req.body, 'utf8');
  const headers: Record<string, string> = {
    ...req.headers,
    'Content-Length': String(payload.length),
  };
  const timeoutMs = Number.isFinite(req.timeoutMs) ? Math.max(1, Math.floor(req.timeoutMs)) : 1;

  return new Promise<OneshotHttpPostResponse>((resolve, reject) => {
    let settled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let responseStream: http.IncomingMessage | undefined;
    const settle = (fn: () => void): void => {
      if (settled) return;
      settled = true;
      if (timer !== undefined) clearTimeout(timer);
      fn();
    };

    const request = transport.request(parsed, { method: 'POST', headers, agent: false }, (res) => {
      responseStream = res;
      const chunks: Buffer[] = [];
      const status = res.statusCode ?? 0;
      const finish = (): void =>
        settle(() => resolve({ status, body: Buffer.concat(chunks).toString('utf8') }));
      res.on('data', (data: Buffer | string) => {
        if (settled) return;
        const chunk = typeof data === 'string' ? Buffer.from(data) : data;
        chunks.push(chunk);
        try {
          if (req.onChunk?.(chunk, status) !== true) return;
          finish();
        } catch (err) {
          settle(() => reject(err));
        }
        request.destroy();
      });
      res.on('end', finish);
      res.on('error', (err) =>
        settle(() => reject(new Error(`response ended prematurely: ${err.message}`))),
      );
      res.on('close', () => {
        if (!res.complete) settle(() => reject(new Error('response ended prematurely')));
      });
    });

    timer = setTimeout(() => {
      settle(() => reject(new OneshotHttpTimeoutError(timeoutMs)));
      request.destroy();
      responseStream?.destroy();
    }, timeoutMs);

    request.on('error', (err) => settle(() => reject(err)));
    request.end(payload);
  });
}
