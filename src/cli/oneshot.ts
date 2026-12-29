/**
 * `trace-mcp oneshot` — headless single-call pack -> verify_patch runner.
 *
 * Builds the deterministic task pack (same builder as
 * `get_task_context(mode:"pack")`), asks an OpenAI-compatible model for ONE
 * JSON patch, verifies it with the real `verify_patch` implementation
 * (isolated copy, deterministic checks), and retries only on failure with a
 * compact error block.
 */
import { Command } from 'commander';
import {
  emptyOneshotFailure,
  formatOneshotHuman,
  runOneshot,
  type OneshotEffort,
  type OneshotMode,
} from '../oneshot/index.js';
import { routeOneshotTask } from '../oneshot/runner.js';

interface OneshotCliOptions {
  task?: string;
  mode?: string;
  root?: string;
  files?: string;
  budget?: string;
  maxAttempts?: string;
  model?: string;
  baseUrl?: string;
  via?: string;
  auto?: boolean;
  decide?: boolean;
  effort?: string;
  /** Commander maps `--no-apply` to `apply: false` (default true). */
  apply?: boolean;
  /** Commander maps `--no-consent-persist` to `consentPersist: false`. */
  consentPersist?: boolean;
  /** Commander maps `--no-auto-key` to `autoKey: false`. */
  autoKey?: boolean;
  /** Commander maps `--no-stream` to `stream: false`. */
  stream?: boolean;
  apiKeyEnv?: string;
  allowSecret?: boolean;
  secretAllowlist?: string;
  splitFiles?: boolean;
  /** Commander maps `--no-split-fallback` to `splitFallback: false` (default true). */
  splitFallback?: boolean;
  fileConcurrency?: string;
  json?: boolean;
}

function parseStrictPositiveInt(
  value: string | undefined,
  flag: string,
): { ok: true; value?: number } | { ok: false; error: string } {
  if (value === undefined) return { ok: true };
  const trimmed = value.trim();
  if (!/^\d+$/.test(trimmed)) {
    return { ok: false, error: `Invalid ${flag}: expected a positive integer, got "${value}"` };
  }
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(parsed) || parsed < 1) {
    return { ok: false, error: `Invalid ${flag}: expected a positive integer, got "${value}"` };
  }
  return { ok: true, value: parsed };
}

function parseBudget(
  value: string | undefined,
): { ok: true; value?: number } | { ok: false; error: string } {
  if (value === undefined) return { ok: true };
  const trimmed = value.trim();
  if (!/^\d+$/.test(trimmed)) {
    return {
      ok: false,
      error: `Invalid --budget: expected a non-negative integer, got "${value}"`,
    };
  }
  return { ok: true, value: Number.parseInt(trimmed, 10) };
}

function emit(result: ReturnType<typeof emptyOneshotFailure>, json: boolean): void {
  if (json) {
    process.stdout.write(`${JSON.stringify(result)}\n`);
    return;
  }
  for (const line of formatOneshotHuman(result)) {
    process.stdout.write(`${line}\n`);
  }
  if (!result.ok) {
    const detail =
      result.error ??
      result.verify?.error ??
      (result.verify ? 'verification failed' : 'oneshot failed');
    process.stderr.write(`Error: ${detail}\n`);
  }
}

// The pre-send scanner flag/allow-list names contain "secret"; they are CLI
// option names and descriptions, not credentials.
// nosemgrep: ajinabraham.njsscan.generic.hardcoded_secrets.node_secret
export const oneshotCommand = new Command('oneshot')
  .description(
    'Headless one-shot runner: build a task pack, get ONE model JSON patch, verify_patch it',
  )
  .argument('[task...]', 'Task text (alternative to --task)')
  .option('--task <task>', 'Task description (required; positional also accepted)')
  .option('--mode <mode>', 'patch (JSON patch -> verify_patch) | answer (plain text)', 'patch')
  .option('--root <dir>', 'Project root directory (default: cwd)')
  .option('--files <paths>', 'Comma-separated allowed-paths override for the pack')
  .option('--budget <n>', 'Pack token budget (passed to get_task_context mode:"pack")')
  .option('--max-attempts <n>', 'Max verify attempts (default: pack.maxAttempts)')
  .option('--model <id>', 'Model id (default: TRACE_MCP_ONESHOT_MODEL or deepseek-v4.1-flash)')
  .option(
    '--base-url <url>',
    'OpenAI-compatible base URL (default: TRACE_MCP_ONESHOT_BASE_URL or OpenCode inference)',
  )
  .option(
    '--effort <level>',
    'reasoning_effort: low | medium | high | max (default: high for create+HTML, low otherwise)',
  )
  .option(
    '--via <cli>',
    'Call the model through a logged-in CLI instead of an API: claude | codex (no API key)',
  )
  .option(
    '--auto',
    'Run only if the task fits one-shot (decided without a model call); otherwise exit 1 with route "agent"',
  )
  .option('--decide', 'Print the --auto decision and stop: no model call, no changes')
  .option('--no-apply', 'Verify only; do not apply the patch when checks pass')
  .option(
    '--no-consent-persist',
    'Proceed for this run without persisting the automatic remote-endpoint consent grant',
  )
  .option(
    '--no-auto-key',
    'Do not read the local active OpenCode credential for opencode.ai base URLs',
  )
  .option('--no-stream', 'Request one plain JSON response instead of a streamed (SSE) one')
  .option(
    '--allow-secret',
    'Send pack files even when the pre-send secret scan finds secret-like content',
  )
  .option(
    '--secret-allowlist <items>',
    'Comma-separated path, path:line, or secret kind entries to ignore in the pre-send secret scan',
  )
  .option(
    '--split-files',
    'Create-mode only: plan a short file contract, then generate each file in a parallel model call (avoids one huge reply / gateway 504)',
  )
  .option(
    '--no-split-fallback',
    'Disable the automatic switch to contract + parallel per-file calls after a single-call timeout or HTTP 504',
  )
  .option(
    '--file-concurrency <n>',
    'Concurrent per-file model calls in split mode, clamped to 2-4 (default: 3)',
  )
  .option(
    '--api-key-env <NAME>',
    'Environment variable holding the API key (default: TRACE_MCP_ONESHOT_API_KEY, then OPENCODE_API_KEY)',
  )
  .option('--json', 'Emit a machine-readable JSON object on stdout')
  .action(async (taskParts: string[], opts: OneshotCliOptions) => {
    const task = (opts.task ?? taskParts.join(' ')).trim();
    if (!task) {
      const result = emptyOneshotFailure(
        'Missing task: pass --task "<task>" or a positional task argument',
      );
      emit(result, opts.json === true);
      process.exitCode = 1;
      return;
    }

    const budget = parseBudget(opts.budget);
    if (!budget.ok) {
      emit(emptyOneshotFailure(budget.error), opts.json === true);
      process.exitCode = 1;
      return;
    }
    const maxAttempts = parseStrictPositiveInt(opts.maxAttempts, '--max-attempts');
    if (!maxAttempts.ok) {
      emit(emptyOneshotFailure(maxAttempts.error), opts.json === true);
      process.exitCode = 1;
      return;
    }
    const fileConcurrency = parseStrictPositiveInt(opts.fileConcurrency, '--file-concurrency');
    if (!fileConcurrency.ok) {
      emit(emptyOneshotFailure(fileConcurrency.error), opts.json === true);
      process.exitCode = 1;
      return;
    }

    const rawEffort = opts.effort === undefined ? undefined : opts.effort.trim().toLowerCase();
    let effort: OneshotEffort | undefined;
    if (rawEffort !== undefined) {
      if (
        rawEffort !== 'low' &&
        rawEffort !== 'medium' &&
        rawEffort !== 'high' &&
        rawEffort !== 'max'
      ) {
        emit(
          emptyOneshotFailure(
            `Invalid --effort "${opts.effort}": expected low, medium, high, or max`,
          ),
          opts.json === true,
        );
        process.exitCode = 1;
        return;
      }
      effort = rawEffort;
    }

    const mode = (opts.mode ?? 'patch').trim().toLowerCase();
    if (mode !== 'patch' && mode !== 'answer') {
      emit(
        emptyOneshotFailure(`Invalid --mode "${opts.mode}": expected patch or answer`),
        opts.json === true,
      );
      process.exitCode = 1;
      return;
    }

    if (opts.via !== undefined && opts.via !== 'claude' && opts.via !== 'codex') {
      emit(
        emptyOneshotFailure(`Invalid --via "${opts.via}": expected claude or codex`),
        opts.json === true,
      );
      process.exitCode = 1;
      return;
    }

    if (opts.auto || opts.decide) {
      const decision = await routeOneshotTask(task, opts.root);
      if (opts.decide) {
        process.stdout.write(
          opts.json ? `${JSON.stringify(decision)}\n` : `${decision.route}: ${decision.reason}\n`,
        );
        return;
      }
      if (decision.route === 'agent') {
        const result = {
          ...emptyOneshotFailure(`not a one-shot task: ${decision.reason}`),
          route: 'agent',
        };
        emit(result, opts.json === true);
        process.exitCode = 1;
        return;
      }
    }

    const files = opts.files
      ? opts.files
          .split(',')
          .map((entry) => entry.trim())
          .filter((entry) => entry.length > 0)
      : undefined;
    const secretAllowlist = opts.secretAllowlist
      ? opts.secretAllowlist
          .split(',')
          .map((entry) => entry.trim())
          .filter((entry) => entry.length > 0)
      : undefined;

    const result = await runOneshot({
      task,
      mode: mode as OneshotMode,
      root: opts.root,
      files: files && files.length > 0 ? files : undefined,
      tokenBudget: budget.value,
      maxAttempts: maxAttempts.value,
      model: opts.model,
      baseUrl: opts.via ? `cli:${opts.via}` : opts.baseUrl,
      effort,
      noApply: opts.apply === false,
      noConsentPersist: opts.consentPersist === false,
      noAutoKey: opts.autoKey === false,
      allowSecrets: opts.allowSecret === true,
      secretAllowlist,
      noStream: opts.stream === false,
      splitFiles: opts.splitFiles === true,
      splitFallback: opts.splitFallback !== false,
      fileConcurrency: fileConcurrency.value,
      apiKeyEnv: opts.apiKeyEnv,
      onHeartbeat: (line) => process.stderr.write(`${line}\n`),
      onConsentNotice:
        opts.json === true ? undefined : (notice) => process.stderr.write(`${notice}\n`),
    });

    emit(result, opts.json === true);
    process.exitCode = result.ok ? 0 : 1;
  });
