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

export type CliFailureCategory = 'Auth' | 'Limited' | 'Safety' | 'Refused';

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

const SCRUB_EXACT = new Set(['CLAUDECODE', 'CLAUDE_CODE_ENTRYPOINT']);
const SCRUB_PREFIXES = ['ANTHROPIC_', 'OPENAI_', 'CLAUDE_CODE_USE_', 'AWS_BEARER_TOKEN'];
const OAUTH_TOKEN_EXCEPTION = 'CLAUDE_CODE_OAUTH_TOKEN';
const SECRET_NAME = /API_KEY|APIKEY|TOKEN|SECRET|PASSWORD/i;

/**
 * Build the child environment without secrets or parent-agent markers, while
 * keeping normal shell, proxy, certificate, config and trace-mcp variables.
 */
function sanitizedEnv(source: NodeJS.ProcessEnv, cli: OneshotCli): NodeJS.ProcessEnv {
  const keepOauthToken = cli === 'claude';
  const env: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(source)) {
    if (value === undefined) continue;
    const upper = name.toUpperCase();
    if (SCRUB_EXACT.has(upper)) continue;
    if (SCRUB_PREFIXES.some((prefix) => upper.startsWith(prefix))) continue;
    if (SECRET_NAME.test(upper) && !(keepOauthToken && upper === OAUTH_TOKEN_EXCEPTION)) continue;
    env[name] = value;
  }
  env.CLAUDE_CODE_DISABLE_AUTO_MEMORY = '1';
  env.ENABLE_CLAUDEAI_MCP_SERVERS = 'false';
  env.DISABLE_TELEMETRY = '1';
  env.DISABLE_ERROR_REPORTING = '1';
  env.DISABLE_AUTOUPDATER = '1';
  return env;
}

const AUTH_MARKERS =
  /\b(?:401|403)\b|unauthori[sz]ed|unauthenticated|authentication|invalid api key|api key (?:is )?(?:invalid|expired|missing|required)|not logged in|login required|forbidden/i;
const LIMITED_MARKERS =
  /\b429\b|rate[\s_-]?limit|usage[\s_-]?limit|quota|too many requests|\bbudget\b|sessionbudgetexceeded|limit reached|overloaded/i;
const SAFETY_MARKERS =
  /cyber[\s_-]?security|\bsafety\b|content policy|policy violation|harmful|moderation|blocked by (?:policy|safety)/i;

function classifyText(text: string | undefined): CliFailureCategory | undefined {
  if (!text) return undefined;
  if (SAFETY_MARKERS.test(text)) return 'Safety';
  if (AUTH_MARKERS.test(text)) return 'Auth';
  if (LIMITED_MARKERS.test(text)) return 'Limited';
  return undefined;
}

function cliFailure(category: CliFailureCategory, message: string): Error {
  return new Error(`${category}: ${message}`);
}

function errorText(value: unknown): string | undefined {
  if (typeof value === 'string' && value.trim()) return value;
  if (value && typeof value === 'object') {
    const message = (value as { message?: unknown }).message;
    if (typeof message === 'string' && message.trim()) return message;
  }
  return undefined;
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
    const subtype = typeof out.subtype === 'string' ? out.subtype : '';
    const rateLimitInfo =
      out.rate_limit_info && typeof out.rate_limit_info === 'object'
        ? (out.rate_limit_info as Record<string, unknown>)
        : undefined;
    const rateLimitStatus =
      typeof rateLimitInfo?.status === 'string' ? rateLimitInfo.status : out.status;
    if (out.type === 'rate_limit_event' && rateLimitStatus === 'rejected') {
      const limitType =
        typeof rateLimitInfo?.rateLimitType === 'string' ? rateLimitInfo.rateLimitType : undefined;
      const message =
        errorText(out.message) ??
        errorText(rateLimitInfo?.message) ??
        (limitType ? `claude ${limitType} rate limit exceeded` : 'claude rate limit exceeded');
      throw cliFailure('Limited', message);
    }
    if (out.stop_reason === 'refusal' || out.refusal) {
      throw cliFailure(
        'Safety',
        errorText(out.result) ?? errorText(out.refusal) ?? 'claude refused the request',
      );
    }
    if (out.is_error || (subtype && subtype !== 'success')) {
      const message =
        errorText(out.result) ??
        errorText(out.error) ??
        (subtype ? `claude reported ${subtype}` : 'claude reported an error');
      const category = classifyText(message) ?? (subtype === 'refusal' ? 'Safety' : 'Refused');
      throw cliFailure(category, message);
    }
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
  let failureDetail = '';
  let usage: Record<string, unknown> = {};
  for (const line of stdout.split('\n')) {
    if (!line.startsWith('{')) continue;
    const event = JSON.parse(line) as {
      type?: string;
      usage?: Record<string, unknown>;
      item?: { type?: string; text?: string };
      error?: { message?: string; code?: string; type?: string } | string;
      message?: string;
      code?: string;
      status?: string;
    };
    if (event.type === 'item.completed' && event.item?.type === 'agent_message') {
      text = event.item.text ?? '';
    } else if (event.type === 'turn.completed') {
      usage = event.usage ?? {};
    } else if (event.type === 'turn.failed' || event.type === 'error') {
      failure = errorText(event.error) ?? event.message ?? 'codex reported an error';
      const errorObject = event.error && typeof event.error === 'object' ? event.error : undefined;
      failureDetail = [errorObject?.code, errorObject?.type, failure, event.code, event.type]
        .filter((value): value is string => typeof value === 'string')
        .join(' ');
    }
  }
  if (!text) {
    if (!failure) throw new Error('codex returned no message');
    const category = classifyText(failureDetail) ?? 'Refused';
    throw cliFailure(category, failure);
  }
  return completion(text, num(usage.input_tokens), num(usage.output_tokens), false);
}

const AUTH_STATUS_TIMEOUT_MS = 10_000;

function warn(message: string): void {
  process.stderr.write(`oneshot: ${message}\n`);
}

/**
 * Ask claude whether a login exists before paying for a model call. Anything
 * unexpected (old CLI, custom binary, timeout) is a warning, only an explicit
 * "not logged in" result is fatal.
 */
async function checkClaudeAuth(
  run: (args: string[], timeoutMs: number, stdin: string) => Promise<string>,
  timeoutMs: number,
): Promise<void> {
  let stdout: string;
  try {
    stdout = await run(['auth', 'status', '--json'], timeoutMs, '');
  } catch (err) {
    warn(
      `could not read claude login status (${err instanceof Error ? err.message : String(err)}); continuing`,
    );
    return;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(stdout.trim());
  } catch {
    warn('claude auth status returned an unrecognized format; continuing');
    return;
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
    warn('claude auth status returned an unrecognized format; continuing');
    return;
  }
  const status = parsed as Record<string, unknown>;
  if (!('loggedIn' in status)) {
    warn('claude auth status has no login flag; continuing');
    return;
  }
  if (status.loggedIn !== true) {
    throw cliFailure(
      'Auth',
      'claude CLI is not logged in; run `claude auth login` first and retry',
    );
  }
  const method = typeof status.authMethod === 'string' ? status.authMethod : undefined;
  if (method && method !== 'claude.ai') {
    warn(`claude CLI auth method is "${method}", not "claude.ai"; continuing`);
  }
}

export async function runCliCompletion(req: CliCompletionRequest): Promise<CliCompletion> {
  const env = sanitizedEnv(req.env ?? process.env, req.cli);
  // An empty directory: no project instructions, settings or MCP servers load.
  const cwd = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-oneshot-'));
  try {
    const systemFile = path.join(cwd, 'system.txt');
    fs.writeFileSync(systemFile, req.system);
    const bin =
      env[req.cli === 'claude' ? 'TRACE_MCP_CLAUDE_BIN' : 'TRACE_MCP_CODEX_BIN'] ?? req.cli;
    const input = req.cli === 'claude' ? req.user : `${req.system}\n\n${req.user}`;
    const run = (args: string[], timeoutMs = req.timeoutMs, stdin = input) =>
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
        }, timeoutMs);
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
          else {
            const message = `${req.cli} exited ${code}: ${err.trim().slice(-400)}`;
            const category = classifyText(err);
            reject(new Error(category ? `${category}: ${message}` : message));
          }
        });
        child.stdin.on('error', () => {});
        child.stdin.end(stdin);
      });
    const deadline = Date.now() + req.timeoutMs;
    const remainingMs = (): number => {
      const remaining = deadline - Date.now();
      if (remaining <= 0) throw new Error(`model request timed out after ${req.timeoutMs}ms`);
      return remaining;
    };
    if (req.cli === 'claude') {
      const authTimeout = Math.min(AUTH_STATUS_TIMEOUT_MS, remainingMs());
      await checkClaudeAuth(run, authTimeout);
    }
    const stdout = await (async () => {
      const firstTimeout = remainingMs();
      try {
        return await run(cliArgs(req, systemFile), firstTimeout);
      } catch (e) {
        // A codex version without one of the lean settings rejects it before any model call.
        if (req.cli !== 'codex' || !/unknown configuration field/i.test((e as Error).message)) {
          throw e;
        }
        return run(cliArgs(req, systemFile, false), remainingMs());
      }
    })();
    return parseCliOutput(req.cli, stdout);
  } finally {
    // On Windows a just-killed child can hold the temp cwd for a moment
    // (EBUSY); cleanup must be best-effort so it never masks the real result.
    try {
      fs.rmSync(cwd, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    } catch {
      /* best-effort temp cleanup */
    }
  }
}
