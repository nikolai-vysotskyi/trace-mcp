// Pass-through proxy in front of a local OpenAI-compatible server. It records the effort and the usage of every
// request, for both arms. Two changes only: streams are asked to report usage, and `max` becomes the cell's effort,
// because oneshot has no `xhigh`.
import http from 'node:http';
import { jsonLines } from './lib.mjs';

export async function startProxy(baseUrl, effort) {
  const target = new URL(baseUrl);
  const calls = [];
  const server = http.createServer((req, res) => {
    const chunks = [];
    req.on('data', (d) => chunks.push(d));
    req.on('end', () => {
      let body = Buffer.concat(chunks);
      let sent;
      if (req.method === 'POST') {
        sent = JSON.parse(body.toString());
        if (sent.stream) sent.stream_options = { include_usage: true };
        if (sent.reasoning_effort === 'max') sent.reasoning_effort = effort;
        body = Buffer.from(JSON.stringify(sent));
      }
      const { 'content-length': _l, host: _h, ...headers } = req.headers;
      const upstream = http.request(
        {
          hostname: target.hostname,
          port: target.port,
          path: req.url,
          method: req.method,
          headers: { ...headers, 'content-length': body.length },
        },
        (up) => {
          res.writeHead(up.statusCode, {
            'content-type': up.headers['content-type'] ?? 'application/json',
          });
          let text = '';
          let tail = '';
          let saved = !sent;
          const save = () => {
            if (saved) return;
            saved = true;
            calls.push(record(sent, up.statusCode, text, headers['user-agent']));
          };
          up.setEncoding('utf8').on('data', (d) => {
            text += d;
            // oneshot hangs up on [DONE], which can come before the upstream ends.
            tail = tail.slice(-20) + d;
            if (/\ndata: ?\[DONE\]/.test(tail)) save();
            res.write(d);
          });
          up.on('end', () => {
            res.end();
            save();
          });
        },
      );
      upstream.on('error', (e) => {
        res.writeHead(502).end(String(e));
        if (sent) calls.push(record(sent, 502, String(e), headers['user-agent']));
      });
      res.on('close', () => upstream.destroy());
      upstream.end(body);
    });
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}${target.pathname.replace(/\/$/, '')}`,
    stop: () => {
      server.closeAllConnections();
      return new Promise((resolve) => server.close(() => resolve(calls)));
    },
  };
}

export function record(sent, status, text, userAgent = '') {
  const events = text.startsWith('{')
    ? [JSON.parse(text)]
    : jsonLines(text.replaceAll(/^data: /gm, ''));
  const usage = events.findLast((e) => e.usage)?.usage ?? {};
  // opencode names a session with one small call without tools, always at low effort. Its tokens count, its effort does not.
  // oneshot streams without tools too, but every call it makes is real work.
  const title = sent.stream && !sent.tools?.length && !userAgent.startsWith('trace-mcp/');
  return {
    input_tokens: usage.prompt_tokens ?? 0,
    cached_input_tokens: usage.prompt_tokens_details?.cached_tokens ?? 0,
    cache_write_tokens: 0,
    output_tokens: usage.completion_tokens ?? 0,
    usage_known: usage.prompt_tokens !== undefined,
    cost_usd: null,
    ...(title && { title }),
    effort_seen: title ? [] : [String(sent.reasoning_effort)],
    models_seen: [sent.model],
    limit: null,
    error: status === 200 ? null : text.slice(-400),
  };
}
