// Stands in for `claude` or `codex` while `trace-mcp oneshot --via` runs (TRACE_MCP_CLAUDE_BIN / TRACE_MCP_CODEX_BIN).
// It calls the real CLI with the same arguments and keeps the raw output, because oneshot itself reports only
// prompt and completion totals. The model sees no difference.
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { claudeEffortFlags, jsonLines } from './lib.mjs';

const { BENCH_CLI: cli, BENCH_CALLS: dir } = process.env;
let args = process.argv.slice(2);
// The auth preflight is not a model call: pass it through unrecorded and untransformed.
if (cli === 'claude' && args[0] === 'auth') {
  const result = spawnSync(cli, args, { stdio: 'inherit', env: process.env });
  if (result.error) process.stderr.write(`${result.error.message}\n`);
  process.exit(result.status ?? 1);
}
const n = fs.readdirSync(dir).filter((f) => f.endsWith('.out')).length + 1;
const file = (ext) => path.join(dir, `call-${n}.${ext}`);
if (cli === 'claude') {
  // Streamed output adds the subscription limit state; the last event equals the plain JSON output.
  const [e, f] = [args.indexOf('--effort'), args.indexOf('--output-format')];
  const effort = args[e + 1];
  args = args.with(f + 1, 'stream-json').toSpliced(e, 2);
  args.push('--verbose', ...claudeEffortFlags(effort, file('hook')));
}
const out = fs.createWriteStream(file('out'));
const err = fs.createWriteStream(file('err'));
const child = spawn(cli, args, {
  stdio: ['inherit', 'pipe', 'pipe'],
  env: { ...process.env, RUST_LOG: 'codex_otel=info' },
});
let stdout = '';
child.stdout.setEncoding('utf8').on('data', (d) => {
  stdout += d;
  out.write(d);
});
child.stderr.on('data', (d) => err.write(d));
child.on('close', (code) => {
  const result = cli === 'claude' && jsonLines(stdout).findLast((e) => e.type === 'result');
  process.stdout.write(result ? JSON.stringify(result) : stdout);
  process.exitCode = code ?? 1;
});
