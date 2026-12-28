import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, describe, expect, it } from 'vitest';
import { parseCliOutput, runCliCompletion } from '../../src/oneshot/cli-transport.js';

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'cli-transport-'));
afterAll(() => fs.rmSync(dir, { recursive: true, force: true }));

// A stand-in CLI that echoes what it received, in the real CLI's output shape.
function fake(name: string, body: string): string {
  const file = path.join(dir, `${name}.mjs`);
  fs.writeFileSync(
    file,
    `import fs from 'node:fs';
const args = process.argv.slice(2);
const input = fs.readFileSync(0, 'utf8');
${body}`,
  );
  return file;
}

const request = { model: '', system: 'SYS', user: 'USER', timeoutMs: 20_000 };

describe('one-shot CLI transport', () => {
  it('sends the system prompt and the task to claude with tools off', async () => {
    const bin = fake(
      'claude',
      `const system = fs.readFileSync(args[args.indexOf('--system-prompt-file') + 1], 'utf8');
const tools = args[args.indexOf('--tools') + 1];
console.log(JSON.stringify({ result: system + '|' + input + '|' + JSON.stringify(tools) + '|' + args.includes('--model'),
  usage: { input_tokens: 1, cache_creation_input_tokens: 2, cache_read_input_tokens: 3, output_tokens: 4 } }));`,
    );
    const res = await runCliCompletion({
      ...request,
      cli: 'claude',
      env: { ...process.env, TRACE_MCP_CLAUDE_BIN: bin },
    });
    expect(res.content).toBe('SYS|USER|""|false');
    expect(res.usage).toEqual({ prompt_tokens: 6, completion_tokens: 4, total_tokens: 10 });
  });

  it('reads the last codex message and its usage', async () => {
    const bin = fake(
      'codex',
      `console.log(JSON.stringify({ type: 'item.completed', item: { type: 'agent_message', text: input + '|' + args.includes('-m') } }));
console.log(JSON.stringify({ type: 'turn.completed', usage: { input_tokens: 7, output_tokens: 2 } }));`,
    );
    const res = await runCliCompletion({
      ...request,
      cli: 'codex',
      model: 'some-model',
      env: { ...process.env, TRACE_MCP_CODEX_BIN: bin },
    });
    expect(res.content).toBe('SYS\n\nUSER|true');
    expect(res.usage.total_tokens).toBe(9);
  });

  it('retries codex without the lean settings when this version rejects one', async () => {
    const bin = fake(
      'codex-old',
      `if (args.includes('agents.enabled=false')) {
  process.stderr.write('Error: unknown configuration field agents.enabled for -c/--config.');
  process.exit(1);
}
console.log(JSON.stringify({ type: 'item.completed', item: { type: 'agent_message', text: 'ok' } }));`,
    );
    const res = await runCliCompletion({
      ...request,
      cli: 'codex',
      env: { ...process.env, TRACE_MCP_CODEX_BIN: bin },
    });
    expect(res.content).toBe('ok');
  });

  it('reports CLI errors instead of returning them as an answer', () => {
    expect(() =>
      parseCliOutput('claude', JSON.stringify({ is_error: true, result: 'usage limit' })),
    ).toThrow('usage limit');
    expect(() =>
      parseCliOutput('codex', JSON.stringify({ type: 'turn.failed', error: { message: 'quota' } })),
    ).toThrow('quota');
  });
});
