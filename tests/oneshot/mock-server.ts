/**
 * Tiny OpenAI-compatible mock server for one-shot runner tests — node:http on
 * an ephemeral loopback port, no network, no real model calls.
 */
import http from 'node:http';

export interface MockChatRequest {
  method: string;
  url: string;
  headers: http.IncomingHttpHeaders;
  body: Record<string, unknown>;
}

export interface MockReply {
  status?: number;
  /** Assistant message content (wrapped into an OpenAI chat completion). */
  content?: string;
  /** finish_reason for the synthetic choice (default: `stop`). */
  finishReason?: string;
  usage?: Record<string, unknown> | null;
  /** Raw response body (overrides `content`; used for non-JSON/error bodies). */
  rawBody?: string;
  delayMs?: number;
  /** Raw SSE pieces written one by one as `text/event-stream` (overrides the body). */
  sse?: Array<string | Buffer>;
  /** Delay before each `sse` piece after the first (default: 5 ms). */
  sseGapMs?: number;
  /** After the last piece: close cleanly (default), drop the socket, or stay open. */
  sseEnd?: 'end' | 'destroy' | 'hang';
}

/** One SSE `data:` event. */
export function sseData(payload: unknown): string {
  return `data: ${typeof payload === 'string' ? payload : JSON.stringify(payload)}\n\n`;
}

export function sseDelta(
  delta: Record<string, unknown>,
  finishReason: string | null = null,
): string {
  return sseData({ choices: [{ index: 0, delta, finish_reason: finishReason }], usage: null });
}

export type MockResponder = (
  request: MockChatRequest,
  index: number,
) => MockReply | Promise<MockReply>;

export interface MockChatServer {
  /** Base URL including trailing `/v1`. */
  url: string;
  requests: MockChatRequest[];
  close: () => Promise<void>;
}

export async function startMockChatServer(responder: MockResponder): Promise<MockChatServer> {
  const requests: MockChatRequest[] = [];
  const timers = new Set<ReturnType<typeof setTimeout>>();

  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (chunk) => {
      chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
    });
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8');
      let body: Record<string, unknown> = {};
      try {
        const parsed: unknown = raw.length > 0 ? JSON.parse(raw) : {};
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          body = parsed as Record<string, unknown>;
        }
      } catch {
        body = { _raw: raw };
      }
      const record: MockChatRequest = {
        method: req.method ?? '',
        url: req.url ?? '',
        headers: req.headers,
        body,
      };
      requests.push(record);
      const index = requests.length - 1;

      void Promise.resolve(responder(record, index))
        .then((reply) => {
          const send = (): void => {
            timers.delete(timer);
            if (res.writableEnded || res.destroyed) return;
            const status = reply.status ?? 200;
            if (reply.sse) {
              const pieces = [...reply.sse];
              res.writeHead(status, { 'Content-Type': 'text/event-stream' });
              const next = (): void => {
                if (res.destroyed) return;
                const piece = pieces.shift();
                if (piece !== undefined) res.write(piece);
                if (pieces.length > 0) {
                  const gap = setTimeout(() => {
                    timers.delete(gap);
                    next();
                  }, reply.sseGapMs ?? 5);
                  timers.add(gap);
                } else if (reply.sseEnd === 'destroy') {
                  // Let the last write flush so the client sees a cut stream, not a refusal.
                  setTimeout(() => res.destroy(), 5);
                } else if (reply.sseEnd !== 'hang') {
                  res.end();
                }
              };
              next();
              return;
            }
            let payload: string;
            if (reply.rawBody !== undefined) {
              payload = reply.rawBody;
            } else {
              const content = reply.content ?? '';
              payload = JSON.stringify({
                id: `mock-${index}`,
                object: 'chat.completion',
                choices: [
                  {
                    index: 0,
                    message: { role: 'assistant', content },
                    finish_reason: reply.finishReason ?? 'stop',
                  },
                ],
                ...(reply.usage !== undefined
                  ? { usage: reply.usage }
                  : {
                      usage: {
                        prompt_tokens: 1,
                        completion_tokens: 1,
                        total_tokens: 2,
                      },
                    }),
              });
            }
            res.writeHead(status, { 'Content-Type': 'application/json' });
            res.end(payload);
          };

          let timer: ReturnType<typeof setTimeout> | undefined;
          if (reply.delayMs && reply.delayMs > 0) {
            timer = setTimeout(send, reply.delayMs);
            timers.add(timer);
            res.on('close', () => {
              if (timer) {
                clearTimeout(timer);
                timers.delete(timer);
              }
            });
          } else {
            timer = setTimeout(send, 0);
            timers.add(timer);
          }
        })
        .catch((err: unknown) => {
          if (res.writableEnded || res.destroyed) return;
          res.writeHead(500, { 'Content-Type': 'text/plain' });
          res.end(err instanceof Error ? err.message : String(err));
        });
    });
  });

  await new Promise<void>((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => resolve());
  });
  const address = server.address();
  const port = typeof address === 'object' && address ? address.port : 0;
  return {
    url: `http://127.0.0.1:${port}/v1`,
    requests,
    close: () =>
      new Promise<void>((resolve) => {
        for (const timer of timers) clearTimeout(timer);
        timers.clear();
        server.closeAllConnections?.();
        server.close(() => resolve());
      }),
  };
}
