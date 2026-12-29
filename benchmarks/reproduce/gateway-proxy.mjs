// Pass-through proxy in front of a hosted OpenAI-compatible gateway. It records the reasoning
// effort, usage and provider-reported cost of every request for both arms: the Responses API
// (opencode) and Chat Completions (trace-mcp oneshot). Requests and responses pass through
// unchanged, except that 429/5xx and transient transport failures are retried with backoff, and
// the gateway's required x-opencode-session header is supplied when the client (oneshot, whose
// base URL is the local proxy rather than opencode.ai) did not send one.
import { randomUUID } from 'node:crypto';
import http from 'node:http';
import https from 'node:https';
import { jsonLines } from './lib.mjs';

const TITLE = /You name conversations so the user can find them later/i;
const RETRYABLE_STATUS = new Set([429, 500, 502, 503, 504]);
const MAX_BACKOFF_MS = 30_000;
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * SSE responses end with `data: [DONE]` (Chat Completions) or a complete `response.completed`
 * data line (Responses API). trace-mcp oneshot hangs up on `[DONE]` before the upstream ends.
 */
function streamTerminated(text) {
  return (
    /(?:^|\n)data:\s*\[DONE\]/.test(text) || /"type"\s*:\s*"response\.completed"[^\n]*\n/.test(text)
  );
}

function eventsOf(text) {
  const trimmed = text.trim();
  if (!trimmed) return [];
  if (trimmed.startsWith('{')) {
    try {
      return [JSON.parse(trimmed)];
    } catch {
      return [];
    }
  }
  return jsonLines(text.replaceAll(/^data: /gm, ''));
}

/** Turns one exchanged gateway request/response into the same record shape `local-proxy.mjs` uses. */
export function recordGateway(sent, status, text) {
  const events = eventsOf(text);
  const completed = events.findLast((e) => e?.type === 'response.completed')?.response;
  const payload = events.findLast((e) => e?.type !== 'response.completed' && e?.usage);
  const usage = completed?.usage ?? payload?.usage ?? {};
  const inTok = usage.input_tokens ?? usage.prompt_tokens;
  const outTok = usage.output_tokens ?? usage.completion_tokens;
  const cached =
    usage.input_tokens_details?.cached_tokens ?? usage.prompt_tokens_details?.cached_tokens ?? 0;
  const reasoning =
    usage.output_tokens_details?.reasoning_tokens ??
    usage.completion_tokens_details?.reasoning_tokens ??
    0;
  const providerCost = usage.opencode?.list_cost;
  const effort =
    sent.reasoning?.effort ?? sent.reasoning_effort ?? sent.chat_template_kwargs?.reasoning_effort;
  const title =
    Boolean(sent.stream) && !(sent.tools ?? []).length && TITLE.test(JSON.stringify(sent));
  const model = completed?.model ?? payload?.model ?? sent.model;
  return {
    input_tokens: inTok ?? 0,
    cached_input_tokens: cached,
    cache_write_tokens: 0,
    output_tokens: outTok ?? 0,
    reasoning_tokens: reasoning,
    usage_known: typeof inTok === 'number' && typeof outTok === 'number',
    cost_usd: typeof providerCost === 'number' ? providerCost : null,
    provider_list_cost_usd: typeof providerCost === 'number' ? providerCost : null,
    provider_billing_source: usage.opencode?.billing_source ?? null,
    provider_allowance_usd:
      typeof usage.opencode?.allowance === 'number' ? usage.opencode.allowance : null,
    api: Array.isArray(sent.input) ? 'responses' : 'chat-completions',
    ...(title && { title }),
    effort_seen: title || effort === undefined ? [] : [String(effort)],
    models_seen: [sent.model],
    response_models: model ? [String(model)] : [],
    limit: null,
    error: status === 200 ? null : text.slice(-400),
  };
}

/** A request whose client disconnected before a response arrived. No usage or cost is known. */
export function abortedGatewayRecord(sent, { started_at, elapsed, attempts, retry_statuses }) {
  return {
    ...recordGateway(sent, 0, ''),
    attempts,
    ...(retry_statuses.length && { retry_statuses }),
    aborted: true,
    started_at,
    elapsed,
    input_tokens: null,
    cached_input_tokens: null,
    cache_write_tokens: null,
    output_tokens: null,
    reasoning_tokens: null,
    usage_known: false,
    cost_usd: null,
    provider_list_cost_usd: null,
    provider_billing_source: null,
    provider_allowance_usd: null,
    response_models: [],
    error: 'client disconnected before the response completed',
  };
}

export async function startGatewayProxy(baseUrl, options = {}) {
  const target = new URL(baseUrl);
  const basePath = target.pathname.replace(/\/$/, '');
  const client = target.protocol === 'https:' ? https : http;
  const maxAttempts = options.maxAttempts ?? 8;
  const backoffMs = options.backoffMs ?? 1_000;
  const calls = [];
  /** Abort handlers of requests that have not finished; `stop()` closes them out as aborted. */
  const active = new Set();
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (d) => chunks.push(d));
    req.on('end', () => {
      const body = Buffer.concat(chunks);
      let sent;
      if (req.method === 'POST') {
        try {
          sent = JSON.parse(body.toString());
        } catch {
          sent = undefined;
        }
      }
      const rest = /^\/v1(\/.*)$/.exec(req.url ?? '')?.[1] ?? req.url ?? '/';
      const upstreamUrl = `${target.origin}${basePath}${rest}`;
      const headers = { ...req.headers };
      delete headers.host;
      delete headers['content-length'];
      headers['content-length'] = body.length;
      if (!headers['x-opencode-session']) headers['x-opencode-session'] = randomUUID();
      const retryStatuses = [];
      const started_at = new Date().toISOString();
      const startedMs = performance.now();
      let attempts = 0;
      let done = false;
      let current;
      const elapsed = () => Math.round((performance.now() - startedMs) / 100) / 10;
      function finish(status, text, extra = {}) {
        if (done) return;
        done = true;
        active.delete(abort);
        if (sent !== undefined)
          calls.push({
            ...recordGateway(sent, status, text),
            attempts,
            ...(retryStatuses.length && { retry_statuses: retryStatuses }),
            ...extra,
          });
      }
      function abort() {
        if (done) return;
        done = true;
        active.delete(abort);
        if (sent === undefined) return;
        calls.push(
          abortedGatewayRecord(sent, {
            started_at,
            elapsed: elapsed(),
            attempts,
            retry_statuses: retryStatuses,
          }),
        );
      }
      active.add(abort);
      const waitThen = (fn) => {
        const delay = Math.min(backoffMs * 2 ** (attempts - 1), MAX_BACKOFF_MS);
        sleep(delay).then(() => {
          if (!res.destroyed && !done) fn();
        });
      };
      res.on('close', () => {
        if (!done && !res.writableEnded) abort();
        current?.destroy();
      });
      const attempt = () => {
        attempts++;
        const upstream = client.request(upstreamUrl, { method: req.method, headers }, (up) => {
          const status = up.statusCode ?? 502;
          if (done) {
            up.resume();
            return;
          }
          if (RETRYABLE_STATUS.has(status) && attempts < maxAttempts) {
            up.resume();
            up.on('end', () => {
              retryStatuses.push(status);
              waitThen(attempt);
            });
            return;
          }
          const contentType = up.headers['content-type'] ?? 'application/json';
          res.writeHead(status, { 'content-type': contentType });
          const isStream = contentType.includes('text/event-stream');
          let text = '';
          up.setEncoding('utf8');
          up.on('data', (d) => {
            if (done) return;
            text += d;
            // Finish before forwarding the terminal chunk: oneshot destroys its request on [DONE],
            // so the close that follows must not be recorded as an abort.
            if (isStream && streamTerminated(text)) finish(status, text);
            res.write(d);
          });
          up.on('end', () => {
            if (!res.writableEnded) res.end();
            finish(status, text);
          });
        });
        current = upstream;
        upstream.on('error', (e) => {
          if (done) return;
          if (res.headersSent) {
            res.end();
            finish(502, String(e));
            return;
          }
          if (attempts < maxAttempts) {
            retryStatuses.push(String(e.code ?? 'error'));
            waitThen(attempt);
            return;
          }
          res.writeHead(502).end(String(e));
          finish(502, String(e));
        });
        upstream.end(body);
      };
      attempt();
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}/v1`,
    stop: () => {
      for (const abort of [...active]) abort();
      server.closeAllConnections();
      return new Promise((resolve) => server.close(() => resolve(calls)));
    },
  };
}
