import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, describe, expect, it, vi } from 'vitest';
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

  it('strips secrets and parent-agent markers from the claude environment', async () => {
    const bin = fake(
      'claude-env',
      `if (args[0] === 'auth') {
  console.log(JSON.stringify({ loggedIn: true, authMethod: 'claude.ai' }));
  process.exit(0);
}
console.log(JSON.stringify({ result: JSON.stringify(process.env), usage: { input_tokens: 1, output_tokens: 1 } }));`,
    );
    const env = {
      TRACE_MCP_CLAUDE_BIN: bin,
      TRACE_MCP_KEEP_ME: 'yes',
      PATH: '/usr/bin:/bin',
      HOME: '/home/tester',
      USERPROFILE: 'C:\\Users\\tester',
      APPDATA: 'C:\\AppData',
      LOCALAPPDATA: 'C:\\LocalAppData',
      XDG_CONFIG_HOME: '/xdg/config',
      HTTPS_PROXY: 'http://proxy:8080',
      http_proxy: 'http://proxy:8080',
      NO_PROXY: 'localhost',
      SSL_CERT_FILE: '/certs/ca.pem',
      NODE_EXTRA_CA_CERTS: '/certs/extra.pem',
      CLAUDE_CONFIG_DIR: '/claude-config',
      CODEX_HOME: '/codex-home',
      LANG: 'en_US.UTF-8',
      CLAUDE_CODE_OAUTH_TOKEN: 'oauth-token',
      CLAUDECODE: '1',
      CLAUDE_CODE_ENTRYPOINT: 'cli',
      CLAUDE_CODE_USE_BEDROCK: '1',
      ANTHROPIC_API_KEY: 'secret',
      ANTHROPIC_BASE_URL: 'https://api.anthropic.com',
      OPENAI_API_KEY: 'secret',
      AWS_BEARER_TOKEN_BEDROCK: 'secret',
      GITHUB_TOKEN: 'secret',
      MY_SECRET: 'secret',
      MY_PASSWORD: 'secret',
      MY_APIKEY: 'secret',
      TRACE_MCP_ONESHOT_API_KEY: 'secret',
    };
    const res = await runCliCompletion({ ...request, cli: 'claude', env });
    const childEnv = JSON.parse(res.content) as Record<string, string>;
    for (const name of [
      'CLAUDECODE',
      'CLAUDE_CODE_ENTRYPOINT',
      'CLAUDE_CODE_USE_BEDROCK',
      'ANTHROPIC_API_KEY',
      'ANTHROPIC_BASE_URL',
      'OPENAI_API_KEY',
      'AWS_BEARER_TOKEN_BEDROCK',
      'GITHUB_TOKEN',
      'MY_SECRET',
      'MY_PASSWORD',
      'MY_APIKEY',
      'TRACE_MCP_ONESHOT_API_KEY',
    ]) {
      expect(childEnv[name], name).toBeUndefined();
    }
    expect(childEnv).toMatchObject({
      PATH: '/usr/bin:/bin',
      HOME: '/home/tester',
      USERPROFILE: 'C:\\Users\\tester',
      APPDATA: 'C:\\AppData',
      LOCALAPPDATA: 'C:\\LocalAppData',
      XDG_CONFIG_HOME: '/xdg/config',
      HTTPS_PROXY: 'http://proxy:8080',
      http_proxy: 'http://proxy:8080',
      NO_PROXY: 'localhost',
      SSL_CERT_FILE: '/certs/ca.pem',
      NODE_EXTRA_CA_CERTS: '/certs/extra.pem',
      CLAUDE_CONFIG_DIR: '/claude-config',
      CODEX_HOME: '/codex-home',
      LANG: 'en_US.UTF-8',
      TRACE_MCP_KEEP_ME: 'yes',
      TRACE_MCP_CLAUDE_BIN: bin,
      CLAUDE_CODE_OAUTH_TOKEN: 'oauth-token',
      DISABLE_TELEMETRY: '1',
      DISABLE_ERROR_REPORTING: '1',
      DISABLE_AUTOUPDATER: '1',
    });
  });

  it('strips secrets from the codex environment without dropping config', async () => {
    const bin = fake(
      'codex-env',
      `console.log(JSON.stringify({ type: 'item.completed', item: { type: 'agent_message', text: JSON.stringify(process.env) } }));
console.log(JSON.stringify({ type: 'turn.completed', usage: { input_tokens: 1, output_tokens: 1 } }));`,
    );
    const env = {
      TRACE_MCP_CODEX_BIN: bin,
      PATH: '/usr/bin:/bin',
      HOME: '/home/tester',
      HTTP_PROXY: 'http://proxy:8080',
      CODEX_HOME: '/codex-home',
      OPENAI_API_KEY: 'secret',
      CODEX_API_KEY: 'secret',
      CLAUDE_CODE_OAUTH_TOKEN: 'oauth-token',
      CLAUDECODE: '1',
    };
    const res = await runCliCompletion({ ...request, cli: 'codex', env });
    const childEnv = JSON.parse(res.content) as Record<string, string>;
    expect(childEnv.OPENAI_API_KEY).toBeUndefined();
    expect(childEnv.CODEX_API_KEY).toBeUndefined();
    expect(childEnv.CLAUDE_CODE_OAUTH_TOKEN).toBeUndefined();
    expect(childEnv.CLAUDECODE).toBeUndefined();
    expect(childEnv).toMatchObject({
      PATH: '/usr/bin:/bin',
      HOME: '/home/tester',
      HTTP_PROXY: 'http://proxy:8080',
      CODEX_HOME: '/codex-home',
      TRACE_MCP_CODEX_BIN: bin,
      DISABLE_TELEMETRY: '1',
      DISABLE_ERROR_REPORTING: '1',
      DISABLE_AUTOUPDATER: '1',
    });
  });

  it('checks claude auth status before the model call', async () => {
    const bin = fake(
      'claude-auth-ok',
      `if (args[0] === 'auth') {
  if (!args.includes('--json')) process.exit(2);
  console.log(JSON.stringify({ loggedIn: true, authMethod: 'claude.ai' }));
  process.exit(0);
}
console.log(JSON.stringify({ result: 'ok', usage: {} }));`,
    );
    const res = await runCliCompletion({
      ...request,
      cli: 'claude',
      env: { ...process.env, TRACE_MCP_CLAUDE_BIN: bin },
    });
    expect(res.content).toBe('ok');
  });

  it('fails with an auth category when claude reports loggedIn false', async () => {
    const bin = fake(
      'claude-auth-false',
      `if (args[0] === 'auth') {
  console.log(JSON.stringify({ loggedIn: false }));
  process.exit(1);
}
console.log(JSON.stringify({ result: 'must not run', usage: {} }));`,
    );
    await expect(
      runCliCompletion({
        ...request,
        cli: 'claude',
        env: { ...process.env, TRACE_MCP_CLAUDE_BIN: bin },
      }),
    ).rejects.toThrow(/Auth: claude CLI is not logged in/);
  });

  it('continues with a warning when claude auth status uses an old format', async () => {
    const plain = fake(
      'claude-auth-old-plain',
      `if (args[0] === 'auth') {
  console.log('Logged in as old@example.com');
  process.exit(0);
}
console.log(JSON.stringify({ result: 'ok', usage: {} }));`,
    );
    await expect(
      runCliCompletion({
        ...request,
        cli: 'claude',
        env: { ...process.env, TRACE_MCP_CLAUDE_BIN: plain },
      }),
    ).resolves.toMatchObject({ content: 'ok' });

    const otherJson = fake(
      'claude-auth-old-json',
      `if (args[0] === 'auth') {
  console.log(JSON.stringify({ authenticated: true }));
  process.exit(0);
}
console.log(JSON.stringify({ result: 'ok', usage: {} }));`,
    );
    await expect(
      runCliCompletion({
        ...request,
        cli: 'claude',
        env: { ...process.env, TRACE_MCP_CLAUDE_BIN: otherJson },
      }),
    ).resolves.toMatchObject({ content: 'ok' });
  });

  it('warns but does not fail when claude is logged in through another auth method', async () => {
    const bin = fake(
      'claude-auth-console',
      `if (args[0] === 'auth') {
  console.log(JSON.stringify({ loggedIn: true, authMethod: 'console' }));
  process.exit(0);
}
console.log(JSON.stringify({ result: 'ok', usage: {} }));`,
    );
    await expect(
      runCliCompletion({
        ...request,
        cli: 'claude',
        env: { ...process.env, TRACE_MCP_CLAUDE_BIN: bin },
      }),
    ).resolves.toMatchObject({ content: 'ok' });
  });

  it('classifies claude and codex failures', () => {
    expect(() =>
      parseCliOutput('claude', JSON.stringify({ is_error: true, result: 'usage limit reached' })),
    ).toThrow(/Limited/);
    expect(() =>
      parseCliOutput('claude', JSON.stringify({ is_error: true, result: 'HTTP 401 unauthorized' })),
    ).toThrow(/Auth/);
    expect(() =>
      parseCliOutput(
        'claude',
        JSON.stringify({ is_error: true, subtype: 'error_during_execution', result: 'boom' }),
      ),
    ).toThrow(/Refused/);
    expect(() =>
      parseCliOutput('claude', JSON.stringify({ stop_reason: 'refusal', result: 'cannot help' })),
    ).toThrow(/Safety/);
    expect(() =>
      parseCliOutput(
        'claude',
        JSON.stringify({
          type: 'rate_limit_event',
          rate_limit_info: { status: 'rejected', rateLimitType: 'five_hour' },
        }),
      ),
    ).toThrow(/Limited/);
    expect(() =>
      parseCliOutput(
        'claude',
        JSON.stringify({ type: 'rate_limit_event', status: 'rejected', message: 'slow down' }),
      ),
    ).toThrow(/Limited/);

    expect(() =>
      parseCliOutput(
        'codex',
        JSON.stringify({ type: 'turn.failed', error: { message: 'quota exceeded' } }),
      ),
    ).toThrow(/Limited/);
    expect(() =>
      parseCliOutput(
        'codex',
        JSON.stringify({
          type: 'turn.failed',
          error: { code: 'usageLimitExceeded', message: 'limit' },
        }),
      ),
    ).toThrow(/Limited/);
    expect(() =>
      parseCliOutput(
        'codex',
        JSON.stringify({ type: 'turn.failed', error: { message: 'unauthorized' } }),
      ),
    ).toThrow(/Auth/);
    expect(() =>
      parseCliOutput(
        'codex',
        JSON.stringify({ type: 'error', message: 'cybersecurity policy violation' }),
      ),
    ).toThrow(/Safety/);
    expect(() =>
      parseCliOutput('codex', JSON.stringify({ type: 'turn.failed', error: { message: 'boom' } })),
    ).toThrow(/Refused/);
  });

  it('shares one timeout budget between the claude auth preflight and the model call', async () => {
    const bin = fake(
      'claude-slow-auth',
      `if (args[0] === 'auth') {
  await new Promise((resolve) => setTimeout(resolve, 250));
  console.log(JSON.stringify({ loggedIn: true, authMethod: 'claude.ai' }));
  process.exit(0);
}
await new Promise((resolve) => setTimeout(resolve, 250));
console.log(JSON.stringify({ result: 'late', usage: {} }));`,
    );
    await expect(
      runCliCompletion({
        ...request,
        cli: 'claude',
        timeoutMs: 400,
        env: { ...process.env, TRACE_MCP_CLAUDE_BIN: bin },
      }),
    ).rejects.toThrow(/model request timed out after 400ms/);
  });

  it('does not mask the completion error when temp cleanup fails', async () => {
    const bin = fake(
      'claude-slow-cleanup',
      `if (args[0] === 'auth') {
  await new Promise((resolve) => setTimeout(resolve, 250));
  console.log(JSON.stringify({ loggedIn: true, authMethod: 'claude.ai' }));
  process.exit(0);
}
await new Promise((resolve) => setTimeout(resolve, 250));
console.log(JSON.stringify({ result: 'late', usage: {} }));`,
    );
    let cleanupTarget: string | undefined;
    const rm = vi.spyOn(fs, 'rmSync').mockImplementationOnce((target) => {
      cleanupTarget = String(target);
      const err = new Error(
        `EBUSY: resource busy or locked, rmdir '${cleanupTarget}'`,
      ) as NodeJS.ErrnoException;
      err.code = 'EBUSY';
      throw err;
    });
    try {
      await expect(
        runCliCompletion({
          ...request,
          cli: 'claude',
          timeoutMs: 400,
          env: { ...process.env, TRACE_MCP_CLAUDE_BIN: bin },
        }),
      ).rejects.toThrow(/model request timed out after 400ms/);
      expect(rm).toHaveBeenCalledTimes(1);
      expect(rm.mock.calls[0]?.[1]).toMatchObject({
        recursive: true,
        force: true,
        maxRetries: 5,
        retryDelay: 100,
      });
    } finally {
      rm.mockRestore();
      if (cleanupTarget) {
        fs.rmSync(cleanupTarget, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
      }
    }
  });

  it('adds a failure category to categorized stderr errors', async () => {
    const codex = fake(
      'codex-429',
      `process.stderr.write('HTTP 429 Too Many Requests: rate limit exceeded');
process.exit(1);`,
    );
    await expect(
      runCliCompletion({
        ...request,
        cli: 'codex',
        env: { ...process.env, TRACE_MCP_CODEX_BIN: codex },
      }),
    ).rejects.toThrow(/Limited.*429/);

    const claude = fake(
      'claude-401',
      `if (args[0] === 'auth') {
  console.log(JSON.stringify({ loggedIn: true, authMethod: 'claude.ai' }));
  process.exit(0);
}
process.stderr.write('error: 401 Unauthorized');
process.exit(1);`,
    );
    await expect(
      runCliCompletion({
        ...request,
        cli: 'claude',
        env: { ...process.env, TRACE_MCP_CLAUDE_BIN: claude },
      }),
    ).rejects.toThrow(/Auth.*401/);
  });
});
