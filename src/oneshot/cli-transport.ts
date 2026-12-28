/**
 * One chat completion through a logged-in `claude` or `codex` CLI, so one-shot
 * works on a subscription without an API key. Tools are off: the CLI only turns
 * the system and user prompts into text.
 */
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export type OneshotCli = 'claude' | 'codex';

export interface CliCompletionRequest {
  cli: OneshotCli;
  /** Empty string keeps the CLI's own default model. */
  model: string;
  system: string;
  user: string;
  effort?: string;
  timeoutMs: number;
  env?: NodeJS.ProcessEnv;
}

export interface CliCompletion {
  content: string;
  usage: { prompt_tokens: number; completion_tokens: number; total_tokens: number };
  truncated: boolean;
}

export function cliFromBaseUrl(baseUrl: string): OneshotCli | undefined {
  return baseUrl === 'cli:claude' ? 'claude' : baseUrl === 'cli:codex' ? 'codex' : undefined;
}

// Drop context a one-shot call cannot use (agent tools, permission, environment
// and skill text): about 4.5k fewer input tokens per codex call. Codex's base
// instructions stay: replacing them lost features in the generated output.
const CODEX_LEAN = [
  'agents.enabled=false',
  'include_permissions_instructions=false',
  'include_environment_context=false',
  'skills.include_instructions=false',
].flatMap((setting) => ['-c', setting]);

export function cliArgs(req: CliCompletionRequest, systemFile: string, lean = true): string[] {
  if (req.cli === 'claude') {
    return [
      '-p',
      '--system-prompt-file',
      systemFile,
      '--tools',
      '',
      '--setting-sources',
      'project,local',
      '--strict-mcp-config',
      '--no-session-persistence',
      '--output-format',
      'json',
      ...(req.model ? ['--model', req.model] : []),
      ...(req.effort ? ['--effort', req.effort] : []),
    ];
  }
  const off = ['shell_tool', 'unified_exec', 'apps', 'plugins', 'multi_agent', 'browser_use'];
  return [
    'exec',
    '--json',
    '--ephemeral',
    '--skip-git-repo-check',
    '--ignore-user-config',
    '--ignore-rules',
    '-s',
    'read-only',
    ...off.flatMap((feature) => ['--disable', feature]),
    ...(lean ? CODEX_LEAN : []),
    ...(req.model ? ['-m', req.model] : []),
    ...(req.effort ? ['-c', `model_reasoning_effort=${req.effort}`] : []),
    '-',
  ];
}

const num = (value: unknown): number => (typeof value === 'number' && value > 0 ? value : 0);

function completion(
  content: string,
  prompt: number,
  done: number,
  truncated: boolean,
): CliCompletion {
  return {
    content,
    usage: { prompt_tokens: prompt, completion_tokens: done, total_tokens: prompt + done },
    truncated,
  };
}

export function parseCliOutput(cli: OneshotCli, stdout: string): CliCompletion {
  if (cli === 'claude') {
    const out = JSON.parse(stdout) as Record<string, unknown>;
    if (out.is_error) throw new Error(String(out.result ?? 'claude reported an error'));
    const u = (out.usage ?? {}) as Record<string, unknown>;
    return completion(
      String(out.result ?? ''),
      num(u.input_tokens) + num(u.cache_creation_input_tokens) + num(u.cache_read_input_tokens),
      num(u.output_tokens),
      out.stop_reason === 'max_tokens',
    );
  }
  let text = '';
  let failure = '';
  let usage: Record<string, unknown> = {};
  for (const line of stdout.split('\n')) {
    if (!line.startsWith('{')) continue;
    const event = JSON.parse(line) as {
      type?: string;
      usage?: Record<string, unknown>;
      item?: { type?: string; text?: string };
      error?: { message?: string };
      message?: string;
    };
    if (event.type === 'item.completed' && event.item?.type === 'agent_message') {
      text = event.item.text ?? '';
    } else if (event.type === 'turn.completed') {
      usage = event.usage ?? {};
    } else if (event.type === 'turn.failed' || event.type === 'error') {
      failure = event.error?.message ?? event.message ?? 'codex reported an error';
    }
  }
  if (!text) throw new Error(failure || 'codex returned no message');
  return completion(text, num(usage.input_tokens), num(usage.output_tokens), false);
}

export async function runCliCompletion(req: CliCompletionRequest): Promise<CliCompletion> {
  const env: NodeJS.ProcessEnv = {
    ...(req.env ?? process.env),
    CLAUDE_CODE_DISABLE_AUTO_MEMORY: '1',
    ENABLE_CLAUDEAI_MCP_SERVERS: 'false',
  };
  // Markers of a parent Claude Code session; auth variables stay.
  delete env.CLAUDECODE;
  delete env.CLAUDE_CODE_ENTRYPOINT;
  // An empty directory: no project instructions, settings or MCP servers load.
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-oneshot-'));
  try {
    const systemFile = path.join(cwd, 'system.txt');
    fs.writeFileSync(systemFile, req.system);
    const bin =
      env[req.cli === 'claude' ? 'TRACE_MCP_CLAUDE_BIN' : 'TRACE_MCP_CODEX_BIN'] ?? req.cli;
    const input = req.cli === 'claude' ? req.user : `${req.system}\n\n${req.user}`;
    const run = (args: string[]) =>
      new Promise<string>((resolve, reject) => {
        const script = /\.[cm]?js$/i.test(bin);
        // Windows installs these CLIs as .cmd files, which need a shell.
        const shell = process.platform === 'win32' && !script;
        const quote = (arg: string) => (shell && (arg === '' || /\s/.test(arg)) ? `"${arg}"` : arg);
        const child = spawn(
          script ? process.execPath : quote(bin),
          script ? [bin, ...args] : args.map(quote),
          { cwd, env, shell, stdio: ['pipe', 'pipe', 'pipe'] },
        );
        let out = '';
        let err = '';
        const timer = setTimeout(() => {
          child.kill('SIGKILL');
          reject(new Error(`model request timed out after ${req.timeoutMs}ms`));
        }, req.timeoutMs);
        child.stdout.setEncoding('utf8').on('data', (d: string) => {
          out += d;
        });
        child.stderr.setEncoding('utf8').on('data', (d: string) => {
          err += d;
        });
        child.on('error', (e) => {
          clearTimeout(timer);
          reject(new Error(`cannot run ${req.cli}: ${e.message}`));
        });
        child.on('close', (code) => {
          clearTimeout(timer);
          // Both CLIs report API errors in their JSON with a non-zero exit.
          if (out.trim()) resolve(out);
          else reject(new Error(`${req.cli} exited ${code}: ${err.trim().slice(-400)}`));
        });
        child.stdin.on('error', () => {});
        child.stdin.end(input);
      });
    const stdout = await run(cliArgs(req, systemFile)).catch((e: Error) => {
      // A codex version without one of the lean settings rejects it before any model call.
      if (req.cli !== 'codex' || !/unknown configuration field/i.test(e.message)) throw e;
      return run(cliArgs(req, systemFile, false));
    });
    return parseCliOutput(req.cli, stdout);
  } finally {
    fs.rmSync(cwd, { recursive: true, force: true });
  }
}
