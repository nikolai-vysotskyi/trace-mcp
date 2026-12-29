/**
 * Headless one-shot runner: deterministic pack -> ONE model completion ->
 * deterministic verify_patch. Retries only on verification failure with a
 * compact error block (never the transcript), using a single [system, user]
 * message pair per call. A failed set of new files goes back with the errors,
 * so the retry fixes it instead of writing everything again.
 */
import fs from 'node:fs';
import path from 'node:path';
import { loadConfig, TraceMcpConfigSchema, type TraceMcpConfig } from '../config.js';
import { initializeDatabase } from '../db/schema.js';
import { Store } from '../db/store.js';
import { resolveDbPath } from '../registry.js';
import {
  PACK_DEFAULT_MAX_ATTEMPTS,
  getTaskPack,
  type TaskPackOutput,
} from '../tools/navigation/task-pack.js';
import { protectedCheckPaths } from '../tools/verification/check-paths.js';
import {
  allowedPathsFor,
  normalizeRelPath,
  planPatch,
  sha256Hex,
  validatePatch,
} from '../tools/verification/patch-plan.js';
import { packFilePath, writePack } from '../tools/verification/pack-store.js';
import type { PatchSpec, TaskPack, VerifyPatchResult } from '../tools/verification/types.js';
import { checksFailingWithoutPatch, verifyPatch } from '../tools/verification/verify-patch.js';
import { type SecretFinding, scanSecrets } from '../utils/secret-scanner.js';
import {
  OneshotModelError,
  ensureOneshotOutboundConsent,
  errorMessage,
  isOpencodeBaseUrl,
  requestChatCompletion,
  resolveOneshotSessionId,
  type ChatCompletionResponse,
  type ModelProgress,
  type OneshotChatMessage,
} from './client.js';
import { cliFromBaseUrl } from './cli-transport.js';
import { discoverOpencodeApiKey } from './credentials.js';
import { canonicalPatchHash, findTruncatedFileRewrites, parsePatchResponse } from './parse.js';
import {
  ONESHOT_ANSWER_SYSTEM_PROMPT,
  buildOneshotSystemPrompt,
  buildUserMessage,
  compactVerifyFeedback,
  shouldIncludeQualityBar,
} from './prompt.js';
import { decideOneshotRoute, type OneshotRoute } from './route.js';
import {
  generateSplitFiles,
  isMultiFileCreatePack,
  isTimeoutOrGatewayError,
  resolveOneshotFileConcurrency,
} from './split.js';
import { accumulateUsage, createOneshotTokens } from './usage.js';
import type {
  OneshotEffort,
  OneshotMode,
  OneshotResult,
  OneshotSplitSummary,
  OneshotTokens,
  OneshotVerifySummary,
  RunOneshotOptions,
} from './types.js';

export const DEFAULT_ONESHOT_MODEL = 'deepseek-v4.1-flash';
export const DEFAULT_ONESHOT_BASE_URL = 'https://opencode.ai/inference/go/openai/v1';
export const DEFAULT_ONESHOT_EFFORT: OneshotEffort = 'low';
export const DEFAULT_ONESHOT_TIMEOUT_MS = 600_000;
export const DEFAULT_ONESHOT_HEARTBEAT_MS = 15_000;
export const DEFAULT_API_KEY_ENV_ORDER = ['TRACE_MCP_ONESHOT_API_KEY', 'OPENCODE_API_KEY'] as const;

const VALID_EFFORTS = new Set<OneshotEffort>(['low', 'medium', 'high', 'max']);
const MAX_ATTEMPTS_LIMIT = 10;

/**
 * Effective reasoning effort for a run. An explicit caller effort always wins;
 * with none, greenfield create+HTML patch asks (the same gate as the quality
 * bar) default to `high`, while edits, non-HTML packs, and answer mode keep
 * the cheaper `low` default.
 */
export function resolveOneshotEffort(
  explicit: OneshotEffort | undefined,
  pack: Pick<TaskPackOutput, 'mode' | 'files'>,
  mode: OneshotMode = 'patch',
): OneshotEffort {
  if (explicit) return explicit;
  if (mode === 'patch' && shouldIncludeQualityBar(pack)) return 'high';
  return DEFAULT_ONESHOT_EFFORT;
}

function parsePositiveIntOption(value: unknown): number | undefined {
  if (typeof value === 'number' && Number.isFinite(value)) {
    const n = Math.floor(value);
    return n > 0 ? n : undefined;
  }
  if (typeof value === 'string' && /^\d+$/.test(value.trim())) {
    const n = Number.parseInt(value.trim(), 10);
    return n > 0 ? n : undefined;
  }
  return undefined;
}

/**
 * Resolve the per-request model timeout: explicit option, then
 * `TRACE_MCP_ONESHOT_TIMEOUT_MS` (positive integer ms), then the 600 s default.
 * Invalid / zero values fall through to the next source.
 */
export function resolveOneshotTimeoutMs(
  timeoutMs?: unknown,
  env: NodeJS.ProcessEnv = process.env,
): number {
  return (
    parsePositiveIntOption(timeoutMs) ??
    parsePositiveIntOption(env.TRACE_MCP_ONESHOT_TIMEOUT_MS) ??
    DEFAULT_ONESHOT_TIMEOUT_MS
  );
}

/** Interval from `TRACE_MCP_ONESHOT_HEARTBEAT_MS`; 0 disables, invalid values use the default. */
export function resolveOneshotHeartbeatMs(env: NodeJS.ProcessEnv = process.env): number {
  const raw = env.TRACE_MCP_ONESHOT_HEARTBEAT_MS?.trim() ?? '';
  if (!/^\d+$/.test(raw)) return DEFAULT_ONESHOT_HEARTBEAT_MS;
  // Node fires timers above 2^31-1 ms immediately.
  return Math.min(Number(raw), 2 ** 31 - 1);
}

function formatHeartbeat(elapsedMs: number, progress: ModelProgress | undefined): string {
  const elapsed = `${Math.round(elapsedMs / 1000)}s`;
  if (!progress) return `oneshot: waiting ${elapsed}...`;
  return (
    `oneshot: receiving ${elapsed}: ${progress.bytes} bytes, ` +
    `reasoning ${progress.reasoningChars} chars, content ${progress.contentChars} chars`
  );
}

function clampAttempts(value: number | undefined, fallback: number): number {
  const n = value ?? fallback;
  if (!Number.isFinite(n)) return 1;
  if (n < 1) return 1;
  if (n > MAX_ATTEMPTS_LIMIT) return MAX_ATTEMPTS_LIMIT;
  return Math.floor(n);
}

interface ResolvedCredentials {
  ok: true;
  apiKey: string;
  envName: string;
}

interface CredentialsFailure {
  ok: false;
  error: string;
}

function resolveApiKey(
  opts: RunOneshotOptions,
  env: NodeJS.ProcessEnv,
  baseUrl: string,
): ResolvedCredentials | CredentialsFailure {
  // The CLI transports use the CLI's own login.
  if (cliFromBaseUrl(baseUrl)) return { ok: true, apiKey: '', envName: baseUrl };
  const explicit = typeof opts.apiKeyEnv === 'string' ? opts.apiKeyEnv.trim() : '';
  if (explicit) {
    const value = env[explicit];
    if (typeof value !== 'string' || value.trim().length === 0) {
      return {
        ok: false,
        error: `Missing API key: environment variable ${explicit} is not set or empty`,
      };
    }
    return { ok: true, apiKey: value.trim(), envName: explicit };
  }
  for (const name of DEFAULT_API_KEY_ENV_ORDER) {
    const value = env[name];
    if (typeof value === 'string' && value.trim().length > 0) {
      return { ok: true, apiKey: value.trim(), envName: name };
    }
  }
  if (opts.noAutoKey !== true && isOpencodeBaseUrl(baseUrl)) {
    const discovered = discoverOpencodeApiKey(env);
    if (discovered) {
      return { ok: true, apiKey: discovered, envName: 'opencode-credential' };
    }
  }
  return {
    ok: false,
    error:
      'Missing API key: set TRACE_MCP_ONESHOT_API_KEY or OPENCODE_API_KEY ' +
      '(or pass --api-key-env <NAME>)',
  };
}

interface ResolvedModelConfig {
  model: string;
  baseUrl: string;
  /** Explicit `--effort` / option value, or undefined for the per-pack default. */
  explicitEffort: OneshotEffort | undefined;
  timeoutMs: number;
}

function resolveModelConfig(
  opts: RunOneshotOptions,
  env: NodeJS.ProcessEnv,
): { ok: true; config: ResolvedModelConfig } | { ok: false; error: string } {
  const baseUrl =
    (typeof opts.baseUrl === 'string' && opts.baseUrl.trim()) ||
    (typeof env.TRACE_MCP_ONESHOT_BASE_URL === 'string' && env.TRACE_MCP_ONESHOT_BASE_URL.trim()) ||
    DEFAULT_ONESHOT_BASE_URL;
  // A CLI transport keeps the CLI's own model unless one is passed here: the
  // env default names an API model the CLI would not know.
  const model = cliFromBaseUrl(baseUrl)
    ? (opts.model?.trim() ?? '')
    : (typeof opts.model === 'string' && opts.model.trim()) ||
      (typeof env.TRACE_MCP_ONESHOT_MODEL === 'string' && env.TRACE_MCP_ONESHOT_MODEL.trim()) ||
      DEFAULT_ONESHOT_MODEL;
  const rawEffort =
    typeof opts.effort === 'string' && opts.effort.trim().length > 0
      ? opts.effort.trim()
      : undefined;
  if (rawEffort !== undefined && !VALID_EFFORTS.has(rawEffort as OneshotEffort)) {
    return {
      ok: false,
      error: `Invalid effort "${rawEffort}": expected low, medium, high, or max`,
    };
  }
  const timeoutMs = resolveOneshotTimeoutMs(opts.timeoutMs, env);
  return {
    ok: true,
    config: {
      model,
      baseUrl,
      explicitEffort: rawEffort as OneshotEffort | undefined,
      timeoutMs,
    },
  };
}

type ProjectOpenResult =
  | {
      ok: true;
      absRoot: string;
      store: Store;
      config: TraceMcpConfig;
      close: () => void;
    }
  | { ok: false; error: string };

async function openIndexedProject(rootPath: string): Promise<ProjectOpenResult> {
  const absRoot = path.resolve(rootPath);
  let stat: fs.Stats;
  try {
    stat = fs.statSync(absRoot);
  } catch {
    return { ok: false, error: `Project root does not exist: ${absRoot}` };
  }
  if (!stat.isDirectory()) {
    return { ok: false, error: `Project root is not a directory: ${absRoot}` };
  }

  let config: TraceMcpConfig;
  const loaded = await loadConfig(absRoot);
  if (loaded.isOk()) {
    config = loaded.value;
  } else {
    config = TraceMcpConfigSchema.parse({ root: absRoot });
  }

  const dbPath = resolveDbPath(absRoot);
  if (!fs.existsSync(dbPath)) {
    return {
      ok: false,
      error:
        `Project not indexed: ${absRoot}. ` +
        `Run \`trace add ${absRoot}\` or \`trace index ${absRoot}\` first.`,
    };
  }

  // A present-but-corrupt / unreadable / incompatible index DB must surface as a
  // structured error, not reject out of runOneshot and blank the CLI --json path.
  let db: ReturnType<typeof initializeDatabase> | undefined;
  try {
    db = initializeDatabase(dbPath);
    const store = new Store(db);
    const openDb = db;
    return {
      ok: true,
      absRoot,
      store,
      config,
      close: () => {
        try {
          openDb.close();
        } catch {
          /* already closed */
        }
      },
    };
  } catch (err) {
    try {
      db?.close();
    } catch {
      /* nothing to close */
    }
    return {
      ok: false,
      error: `Failed to open project index ${dbPath}: ${errorMessage(err)}`,
    };
  }
}

/** Model-free verdict for `--auto` and `--decide`; an unusable project goes to the agent. */
export async function routeOneshotTask(task: string, root = process.cwd()): Promise<OneshotRoute> {
  const project = await openIndexedProject(root);
  if (!project.ok) return { route: 'agent', reason: project.error };
  try {
    return decideOneshotRoute(task, project);
  } finally {
    project.close();
  }
}

function summarizeVerify(result: VerifyPatchResult): OneshotVerifySummary {
  return {
    ok: result.ok === true,
    applied: result.applied === true,
    changedFiles: Array.isArray(result.changedFiles) ? result.changedFiles : [],
    checks: Array.isArray(result.checks) ? result.checks : [],
    next: typeof result.next === 'string' ? result.next : 'fix',
    ...(typeof result.error === 'string' && result.error.length > 0 ? { error: result.error } : {}),
  };
}

function copyTokens(tokens: OneshotTokens): OneshotTokens {
  return {
    prompt: tokens.prompt,
    completion: tokens.completion,
    reasoning: tokens.reasoning,
    total: tokens.total,
  };
}

const MAX_SECRET_FINDINGS = 5;

function isSecretFindingAllowed(
  filePath: string,
  finding: SecretFinding,
  allowlist: readonly string[] | undefined,
): boolean {
  if (!allowlist || allowlist.length === 0) return false;
  const normalized = filePath.replace(/\\/g, '/');
  for (const raw of allowlist) {
    const entry = raw.trim();
    if (!entry) continue;
    if (entry === finding.kind) return true;
    if (entry === normalized || entry === `./${normalized}`) return true;
    if (entry === `${normalized}:${finding.line}`) return true;
  }
  return false;
}

/** Secret-like hits in pack files, minus the caller's allow-list. */
function findPackSecrets(
  pack: Pick<TaskPackOutput, 'files'>,
  allowlist?: readonly string[],
): Array<{ path: string; finding: SecretFinding }> {
  const found: Array<{ path: string; finding: SecretFinding }> = [];
  for (const file of pack.files) {
    if (typeof file.content !== 'string' || file.content.length === 0) continue;
    for (const finding of scanSecrets(file.content)) {
      if (isSecretFindingAllowed(file.path, finding, allowlist)) continue;
      found.push({ path: file.path, finding });
    }
  }
  return found;
}

/** Hide the random isolated-copy directory so the same failure hashes equally. */
function normalizeFailureForSignature(text: string): string {
  return text.replace(/trace-verify-[A-Za-z0-9]+/g, 'trace-verify-<copy>');
}

/** Stable signature of a retryable verification failure (checks, output, error). */
function verifyFailureSignature(result: VerifyPatchResult): string {
  const checks = (Array.isArray(result.checks) ? result.checks : [])
    .filter((check) => !check.ok)
    .map(
      (check) =>
        `${check.name}\u0000${check.exitCode ?? ''}\u0000${normalizeFailureForSignature(check.failure ?? '')}`,
    )
    .sort();
  return sha256Hex(
    JSON.stringify({ error: normalizeFailureForSignature(result.error ?? ''), checks }),
  );
}

interface RunState {
  packId?: string;
  packPath?: string;
  modelCalls: number;
  attempts: number;
  tokens: OneshotTokens;
  lastVerify?: VerifyPatchResult;
  /** Set after the first failed attempt; empty when the project itself is healthy. */
  skippedChecks?: string[];
  split?: OneshotSplitSummary;
}

function buildResult(
  startedAt: number,
  state: RunState,
  ok: boolean,
  error?: string,
  answer?: string,
): OneshotResult {
  const result: OneshotResult = {
    ok,
    ...(state.packId ? { packId: state.packId } : {}),
    ...(state.packPath ? { packPath: state.packPath } : {}),
    modelCalls: state.modelCalls,
    attempts: state.attempts,
    tokens: copyTokens(state.tokens),
    ...(answer !== undefined ? { answer } : {}),
    ...(state.split ? { split: state.split } : {}),
    ...(state.lastVerify ? { verify: summarizeVerify(state.lastVerify) } : {}),
    ...(state.skippedChecks?.length ? { skippedChecks: state.skippedChecks } : {}),
    wallMs: Math.max(0, Date.now() - startedAt),
  };
  if (error) result.error = error;
  return result;
}

/** Build a failure result for CLI/API callers before the runner starts. */
export function emptyOneshotFailure(error: string): OneshotResult {
  return {
    ok: false,
    modelCalls: 0,
    attempts: 0,
    tokens: createOneshotTokens(),
    wallMs: 0,
    error,
  };
}

export async function runOneshot(opts: RunOneshotOptions): Promise<OneshotResult> {
  const startedAt = Date.now();
  const env = opts.env ?? process.env;
  const state: RunState = {
    modelCalls: 0,
    attempts: 0,
    tokens: createOneshotTokens(),
  };

  const task = typeof opts.task === 'string' ? opts.task.trim() : '';
  if (!task) {
    return buildResult(startedAt, state, false, 'Missing task');
  }

  const mode: OneshotMode = opts.mode ?? 'patch';
  if (mode !== 'patch' && mode !== 'answer') {
    return buildResult(
      startedAt,
      state,
      false,
      `Invalid mode "${String(opts.mode)}": expected patch or answer`,
    );
  }

  const modelConfig = resolveModelConfig(opts, env);
  if (!modelConfig.ok) {
    return buildResult(startedAt, state, false, modelConfig.error);
  }

  const credentials = resolveApiKey(opts, env, modelConfig.config.baseUrl);
  if (!credentials.ok) {
    return buildResult(startedAt, state, false, credentials.error);
  }

  const project = await openIndexedProject(opts.root ?? process.cwd());
  if (!project.ok) {
    return buildResult(startedAt, state, false, project.error);
  }

  try {
    let pack: TaskPackOutput;
    try {
      pack = await getTaskPack(project.store, project.absRoot, {
        task,
        tokenBudget: opts.tokenBudget,
        files: opts.files,
        verifyConfig: project.config.verify,
        forPatch: mode === 'patch',
        ...(mode === 'answer' ? { forAnswer: true } : {}),
      });
    } catch (err) {
      return buildResult(startedAt, state, false, errorMessage(err));
    }

    state.packId = pack.packId;
    state.packPath = packFilePath(pack.packId);

    // Never send secret-like file content to the model: gate before consent
    // and before any HTTP. Findings carry path:line (kind) only — no value.
    if (opts.allowSecrets !== true) {
      const findings = findPackSecrets(pack, opts.secretAllowlist);
      if (findings.length > 0) {
        const shown = findings
          .slice(0, MAX_SECRET_FINDINGS)
          .map(({ path: filePath, finding }) => `${filePath}:${finding.line} (${finding.kind})`);
        const more =
          findings.length > MAX_SECRET_FINDINGS
            ? ` (+${findings.length - MAX_SECRET_FINDINGS} more)`
            : '';
        return buildResult(
          startedAt,
          state,
          false,
          `secret-like content in pack: ${shown.join(', ')}${more}. ` +
            'Remove it, or pass --allow-secret / --secret-allowlist <path[:line]|kind> to proceed.',
        );
      }
    }

    const requestedMax = parsePositiveIntOption(opts.maxAttempts);
    const maxAttempts = clampAttempts(
      requestedMax,
      clampAttempts(parsePositiveIntOption(pack.maxAttempts), PACK_DEFAULT_MAX_ATTEMPTS),
    );
    if (requestedMax !== undefined && requestedMax !== pack.maxAttempts) {
      pack.maxAttempts = maxAttempts;
      try {
        writePack(pack.packId, pack as unknown as TaskPack);
      } catch (err) {
        return buildResult(
          startedAt,
          state,
          false,
          `failed to persist maxAttempts override: ${errorMessage(err)}`,
        );
      }
    }

    const effort = resolveOneshotEffort(modelConfig.config.explicitEffort, pack, mode);

    if (opts.splitFiles === true && (mode !== 'patch' || pack.mode !== 'create')) {
      return buildResult(
        startedAt,
        state,
        false,
        '--split-files requires a create-mode patch pack (new files only)',
      );
    }

    const sessionId = resolveOneshotSessionId(opts.sessionId, env);

    // Auto-consent only after this invocation has passed project/pack
    // validation, right before the first model call. A remote endpoint with
    // no prior consent gets a persisted grant (unless --no-consent-persist);
    // locally failing runs never write consent or emit a notice. The shared
    // explicit gate still applies before any HTTP unless auto-approved here.
    const consent = await ensureOneshotOutboundConsent(modelConfig.config.baseUrl, {
      env,
      persist: opts.noConsentPersist !== true,
      onNotice: opts.onConsentNotice,
    });

    const TRUNCATED_RESPONSE_ERROR =
      'model response was truncated (finish_reason: length); ' +
      'increase the output limit or shorten the task';

    const heartbeatMs = resolveOneshotHeartbeatMs(env);
    const callModel = async (
      systemContent: string,
      userContent: string,
    ): Promise<ChatCompletionResponse> => {
      state.modelCalls += 1;
      const messages: [OneshotChatMessage, OneshotChatMessage] = [
        { role: 'system', content: systemContent },
        { role: 'user', content: userContent },
      ];
      const requestedAt = Date.now();
      let progress: ModelProgress | undefined;
      const heartbeat =
        opts.onHeartbeat && heartbeatMs > 0
          ? setInterval(
              () => opts.onHeartbeat?.(formatHeartbeat(Date.now() - requestedAt, progress)),
              heartbeatMs,
            )
          : undefined;
      const response = await requestChatCompletion({
        baseUrl: modelConfig.config.baseUrl,
        apiKey: credentials.apiKey,
        model: modelConfig.config.model,
        messages,
        reasoningEffort: effort,
        timeoutMs: modelConfig.config.timeoutMs,
        sessionId,
        env,
        consentResolved: consent.autoApproved,
        stream: opts.noStream !== true,
        onProgress: (current) => {
          progress = current;
        },
      }).finally(() => clearInterval(heartbeat));
      accumulateUsage(state.tokens, response.usage);
      return response;
    };

    // Existing pack entries whose content was clipped: the model never saw the
    // rest, so a full `files` rewrite would silently delete the missing tail
    // when verify_patch applies it. Reject before verify_patch; the repair call
    // (or next attempt) must use `edits` instead.
    const truncatedPaths = new Set<string>();
    for (const file of pack.files) {
      if (file.truncated !== true) continue;
      const normalized = normalizeRelPath(file.path);
      if (normalized !== null) truncatedPaths.add(normalized);
    }
    // New files of the last failed attempt: they exist nowhere on disk, so the
    // reply's edits to them are merged here into one complete patch.
    let draft: Map<string, string> | undefined;
    const protectedPaths = protectedCheckPaths({
      root: project.absRoot,
      checks: pack.checks,
      verifyChecks: project.config.verify?.checks,
      protectedPaths: project.config.verify?.protected_paths,
      packPaths: pack.files.map((file) => file.path),
    });
    const patchRules = {
      root: project.absRoot,
      allowed: allowedPathsFor(pack as unknown as TaskPack),
      protectedPaths,
      mode: pack.mode,
    };
    const mergeDraft = (patch: PatchSpec): ReturnType<typeof parsePatchResponse> => {
      if (!draft) return { ok: true, patch };
      const edits = patch.edits ?? [];
      const known = new Set([
        ...draft.keys(),
        ...Object.keys(patch.files ?? {}).map((file) => normalizeRelPath(file) ?? file),
      ]);
      const own = edits.filter((edit) => known.has(normalizeRelPath(edit.file) ?? edit.file));
      const merged = planPatch(draft, { files: patch.files, edits: own }, patchRules);
      if (!merged.ok) return merged;
      return {
        ok: true,
        patch: {
          files: Object.fromEntries([...draft, ...merged.plan.writes]),
          edits: edits.filter((edit) => !own.includes(edit)),
        },
      };
    };
    const validateResponse = (content: string): ReturnType<typeof parsePatchResponse> => {
      const parsed = parsePatchResponse(content);
      if (!parsed.ok) return parsed;
      const forbidden = findTruncatedFileRewrites(parsed.patch, truncatedPaths);
      if (forbidden.length === 0) return mergeDraft(parsed.patch);
      return {
        ok: false,
        error:
          `patch.files must not rewrite truncated pack file(s): ${forbidden.join(', ')}. ` +
          'Their pack content is incomplete — use edits (old/new) instead of files.',
      };
    };
    // Split patches bypass parsePatchResponse, so run the same truncated-file
    // guard before verify_patch in both the initial and fallback branches.
    const buildSplitPatch = (
      files: ReadonlyMap<string, string>,
    ): ReturnType<typeof parsePatchResponse> => {
      const patch: PatchSpec = { files: Object.fromEntries(files), edits: [] };
      const forbidden = findTruncatedFileRewrites(patch, truncatedPaths);
      if (forbidden.length === 0) return { ok: true, patch };
      return {
        ok: false,
        error:
          `patch.files must not rewrite truncated pack file(s): ${forbidden.join(', ')}. ` +
          'Their pack content is incomplete — use edits (old/new) instead of files.',
      };
    };

    if (mode === 'answer') {
      // One plain-text answer from the pack: no verify_patch, no file writes.
      try {
        const response = await callModel(
          ONESHOT_ANSWER_SYSTEM_PROMPT,
          buildUserMessage({ task, pack, answer: true }),
        );
        if (response.truncated) {
          return buildResult(startedAt, state, false, TRUNCATED_RESPONSE_ERROR);
        }
        if (response.content.trim().length === 0) {
          return buildResult(startedAt, state, false, 'model returned an empty answer', '');
        }
        return buildResult(startedAt, state, true, undefined, response.content);
      } catch (err) {
        return buildResult(startedAt, state, false, errorMessage(err));
      }
    }

    const applyOnPass = opts.noApply !== true;
    const timeoutError = (): OneshotModelError =>
      new OneshotModelError(`model request timed out after ${modelConfig.config.timeoutMs}ms`);

    // One model call plus parsing its response share the request timeout
    // budget: a response that used up the budget is not parsed, and parsing
    // that overruns the deadline is reported as a timeout.
    const systemPrompt = buildOneshotSystemPrompt(pack);
    const callAndParse = async (
      userContent: string,
    ): Promise<ReturnType<typeof parsePatchResponse>> => {
      const deadline = Date.now() + modelConfig.config.timeoutMs;
      const reply = await callModel(systemPrompt, userContent);
      if (Date.now() > deadline) throw timeoutError();
      if (reply.truncated) {
        // Truncated output is not malformed JSON: report it clearly instead of
        // spending a repair call that would be truncated the same way.
        throw new OneshotModelError(TRUNCATED_RESPONSE_ERROR);
      }
      const parsed = validateResponse(reply.content);
      if (Date.now() > deadline) throw timeoutError();
      return parsed;
    };

    const runSplit = async (
      splitMode: OneshotSplitSummary['mode'],
      existingFiles: ReadonlyMap<string, string> | undefined,
    ) => {
      const result = await generateSplitFiles({
        task,
        pack,
        existingFiles,
        concurrency: resolveOneshotFileConcurrency(opts.fileConcurrency),
        callModel,
      });
      if (result.ok) {
        state.split = {
          mode: splitMode,
          files: [...result.files.keys()].sort(),
          ...(Object.keys(result.parts).length > 0 ? { parts: { ...result.parts } } : {}),
        };
      }
      return result;
    };

    let pendingPatch: PatchSpec | undefined;
    let splitFallbackUsed = false;

    if (opts.splitFiles === true) {
      const split = await runSplit('initial', draft);
      if (!split.ok) return buildResult(startedAt, state, false, split.error);
      const built = buildSplitPatch(split.files);
      if (!built.ok) return buildResult(startedAt, state, false, built.error);
      pendingPatch = built.patch;
      splitFallbackUsed = true;
    }

    const canAutoFallback =
      opts.splitFallback !== false &&
      opts.splitFiles !== true &&
      pack.mode === 'create' &&
      isMultiFileCreatePack(pack);

    let feedback: string | undefined;
    let finalError: string | undefined;
    let lastAttempt:
      | { patchHash: string; failureSignature: string; result: VerifyPatchResult }
      | undefined;

    while (true) {
      const baseUser = buildUserMessage({ task, pack, draft, feedback });
      let parsed: ReturnType<typeof parsePatchResponse>;
      if (pendingPatch) {
        parsed = { ok: true, patch: pendingPatch };
        pendingPatch = undefined;
      } else {
        try {
          parsed = await callAndParse(baseUser);
        } catch (err) {
          if (!splitFallbackUsed && canAutoFallback && isTimeoutOrGatewayError(err)) {
            // Never re-send the same huge request: plan a contract and
            // generate the files (or their smaller parts) in parallel,
            // keeping any files already received in the draft.
            splitFallbackUsed = true;
            const split = await runSplit('fallback', draft);
            if (split.ok) {
              const built = buildSplitPatch(split.files);
              if (built.ok) {
                parsed = built;
              } else {
                finalError = `split fallback failed: ${built.error} (original: ${errorMessage(err)})`;
                break;
              }
            } else {
              finalError = `split fallback failed: ${split.error} (original: ${errorMessage(err)})`;
              break;
            }
          } else {
            finalError = errorMessage(err);
            break;
          }
        }
      }

      if (!parsed.ok) {
        // One repair call: same system + user (+ draft and verify feedback when
        // retrying) + the parse error; no previous assistant content.
        const repairUser = buildUserMessage({
          task,
          pack,
          draft,
          feedback,
          parseError: parsed.error,
        });
        try {
          parsed = await callAndParse(repairUser);
        } catch (err) {
          finalError = errorMessage(err);
          break;
        }
        if (!parsed.ok && draft) {
          // The model cannot patch its draft: spend an attempt on a fresh start.
          draft = undefined;
          state.attempts += 1;
          if (state.attempts < maxAttempts) continue;
        }
        if (!parsed.ok) {
          finalError = `model returned invalid patch JSON after repair: ${parsed.error}`;
          break;
        }
      }

      const { patch } = parsed;
      const patchHash = canonicalPatchHash(patch);
      // lastAttempt is only recorded after a failed verify whose feedback was
      // sent to the model, so the same patch repeats the same failure.
      if (lastAttempt && lastAttempt.patchHash === patchHash) {
        const repeatError =
          'the same patch again after the same verification failure; stopping without another attempt';
        state.lastVerify = { ...lastAttempt.result, next: 'agent', error: repeatError };
        finalError = repeatError;
        break;
      }
      state.attempts += 1;
      const verify = (): Promise<VerifyPatchResult> =>
        verifyPatch(
          { packId: pack.packId, patch, applyOnPass, lastAttempt: state.attempts >= maxAttempts },
          { projectRoot: project.absRoot, config: project.config, requireProvingCheck: true },
        );
      let verifyResult: VerifyPatchResult;
      try {
        verifyResult = await verify();
        const failedChecks = (verifyResult.checks ?? []).filter((c) => !c.ok);
        // Timeout/spawn failures did not judge the patch, and a zero-test run
        // stays a hard failure (the baseline copy would also run zero tests).
        const baselineFailed = failedChecks
          .filter((c) => c.zeroTests !== true && c.timedOut !== true && c.exitCode !== 127)
          .map((c) => c.name);
        if (baselineFailed.length > 0 && !state.skippedChecks) {
          state.skippedChecks = await checksFailingWithoutPatch(
            pack as unknown as TaskPack,
            new Set(baselineFailed),
            project.absRoot,
            project.config.verify,
          );
          if (state.skippedChecks.length > 0) {
            // No patch can pass these: judge it by the remaining checks.
            const skipped = new Set(state.skippedChecks);
            pack.checks = pack.checks.filter((check) => !skipped.has(check.name));
            // Tests detected at verification time are not in pack.checks, so
            // remember the skip on the pack to keep them out of later attempts.
            pack.skippedChecks = [...skipped];
            // Only give up when every check that actually ran is already
            // failing without the patch. A Python or Go pack has no static
            // checks of its own, so pack.checks can be empty while detected
            // tests still verify the patch.
            const hasRemainingChecks = (verifyResult.checks ?? []).some(
              (check) => !skipped.has(check.name),
            );
            if (!hasRemainingChecks) {
              state.lastVerify = verifyResult;
              finalError =
                `every project check already fails without the patch: ${[...skipped].join(', ')}. ` +
                'Fix them or set verify.checks to ones that pass';
              break;
            }
            writePack(pack.packId, pack as unknown as TaskPack);
            if (baselineFailed.every((name) => skipped.has(name))) {
              verifyResult = await verify();
            }
          }
        }
      } catch (err) {
        finalError = `verify_patch failed: ${errorMessage(err)}`;
        break;
      }
      state.lastVerify = verifyResult;

      if (verifyResult.ok === true) {
        if (!applyOnPass || verifyResult.applied === true) {
          return buildResult(startedAt, state, true);
        }
        finalError = 'verification passed but the patch was not applied';
        break;
      }

      if (verifyResult.exhausted === true || verifyResult.next === 'exhausted') break;
      if (verifyResult.next === 'agent') {
        // Retrying cannot add the missing proof; let an agent take over.
        finalError ??= verifyResult.error ?? 'verification could not judge the change';
        break;
      }
      if (state.attempts >= maxAttempts) break;
      draft = undefined;
      if (pack.mode === 'create' && !patch.edits?.length) {
        // The retry cannot drop a file, so one the pack forbids must not get in.
        const kept = Object.entries(patch.files ?? {}).filter(
          ([file, content]) => validatePatch({ files: { [file]: content } }, patchRules).ok,
        );
        if (kept.length > 0) draft = new Map(kept.map(([k, v]) => [normalizeRelPath(k) ?? k, v]));
      }
      feedback = compactVerifyFeedback(verifyResult, {
        attempt: state.attempts,
        maxAttempts,
      });
      const failureSignature = verifyFailureSignature(verifyResult);
      lastAttempt = { patchHash, failureSignature, result: verifyResult };
    }

    return buildResult(startedAt, state, false, finalError);
  } finally {
    project.close();
  }
}

/** Human-readable summary for the CLI (machine output uses --json). */
export function formatOneshotHuman(result: OneshotResult): string[] {
  const packLabel = result.packId ? `pack ${result.packId}` : 'no pack';
  if (result.answer !== undefined) {
    const lines: string[] = [
      `oneshot ${result.ok ? 'ok' : 'failed'}: ${packLabel}, ` +
        `${result.modelCalls} model call(s), answer mode`,
    ];
    if (result.error) lines.push(`error: ${result.error}`);
    if (result.answer.trim().length > 0) lines.push(result.answer);
    const t = result.tokens;
    lines.push(
      `tokens: prompt ${t.prompt}, completion ${t.completion}, ` +
        `reasoning ${t.reasoning}, total ${t.total} (${result.wallMs}ms)`,
    );
    return lines;
  }
  const lines: string[] = [
    `oneshot ${result.ok ? 'ok' : 'failed'}: ${packLabel}, ` +
      `${result.modelCalls} model call(s), ${result.attempts} attempt(s)`,
  ];
  const verify = result.verify;
  if (!result.ok && result.error) {
    // A later model call can fail after an earlier failed verification; the
    // final error is the outcome, not the stale verify summary.
    lines.push(`error: ${result.error}`);
  } else if (verify) {
    if (verify.ok) {
      const fileList = verify.changedFiles.length ? `: ${verify.changedFiles.join(', ')}` : '';
      if (verify.applied) {
        lines.push(`applied: ${verify.changedFiles.length} file(s)${fileList}`);
      } else {
        lines.push(`verified: ${verify.changedFiles.length} file(s) not applied${fileList}`);
      }
      const notes = verify.checks.flatMap((check) => (check.note ? [check.note] : []));
      if (notes.length > 0) lines.push(`note: ${notes.join('; ').replace(/\s+/g, ' ')}`);
    } else {
      const failedChecks = verify.checks
        .filter((check) => !check.ok)
        .map((check) => check.name)
        .join(', ');
      const reason =
        verify.error ?? (failedChecks ? `checks failed: ${failedChecks}` : `next: ${verify.next}`);
      lines.push(`verify failed: ${reason}`);
    }
  } else if (result.error) {
    lines.push(`error: ${result.error}`);
  }
  const t = result.tokens;
  lines.push(
    `tokens: prompt ${t.prompt}, completion ${t.completion}, ` +
      `reasoning ${t.reasoning}, total ${t.total} (${result.wallMs}ms)`,
  );
  return lines.slice(0, 4);
}

export { OneshotModelError };
