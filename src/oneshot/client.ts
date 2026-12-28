/**
 * Minimal OpenAI-compatible chat-completions client for the one-shot runner.
 *
 * Exactly one POST {baseUrl}/chat/completions per call: messages [system, user],
 * no tools/tool_choice. Never logs or embeds the API key in errors. The response
 * is streamed (SSE) by default; a server that answers with plain JSON still works.
 *
 * Non-local base URLs go through the shared outbound-LLM consent check
 * (`src/ai/consent.ts`). The one-shot runner treats an explicit `trace-mcp
 * oneshot` invocation as the request to send task + pack to the configured
 * endpoint and auto-records a persisted grant when none exists (unless the
 * caller opts out), while direct callers of `requestChatCompletion` still hit
 * the gate unchanged. Loopback / private-network endpoints are local.
 */
import { cliFromBaseUrl, runCliCompletion } from './cli-transport.js';
import { randomUUID } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { StringDecoder } from 'node:string_decoder';
import { fileURLToPath } from 'node:url';
import { checkConsent, consentInstruction, grantConsent, loadConsentFile } from '../ai/consent.js';
import { checkOutboundUrl, isExplicitlyLocalUrl } from '../utils/ssrf-guard.js';
import { OneshotHttpTimeoutError, httpPost } from './transport.js';

/** Env override for the per-run OpenCode Go session id (also used by tests). */
export const ONESHOT_SESSION_ID_ENV = 'TRACE_MCP_ONESHOT_SESSION_ID';

declare const PKG_VERSION_INJECTED: string | undefined;

let cachedPackageVersion: string | undefined;

function resolvePackageVersion(): string {
  if (cachedPackageVersion) return cachedPackageVersion;
  if (typeof PKG_VERSION_INJECTED === 'string' && PKG_VERSION_INJECTED.trim()) {
    cachedPackageVersion = PKG_VERSION_INJECTED.trim();
    return cachedPackageVersion;
  }
  // Source runs (tsx/vitest) have no build-time define; read the package
  // version next to the entry so it matches the published bundle's UA.
  try {
    const here = path.dirname(fileURLToPath(import.meta.url));
    for (const candidate of [
      path.resolve(here, '..', 'package.json'),
      path.resolve(here, '..', '..', 'package.json'),
    ]) {
      try {
        const pkg = JSON.parse(fs.readFileSync(candidate, 'utf8')) as {
          name?: unknown;
          version?: unknown;
        };
        if (pkg.name === 'trace-mcp' && typeof pkg.version === 'string' && pkg.version.trim()) {
          cachedPackageVersion = pkg.version.trim();
          return cachedPackageVersion;
        }
      } catch {
        /* try the next candidate */
      }
    }
  } catch {
    /* fall through to development placeholder */
  }
  cachedPackageVersion = '0.0.0-dev';
  return cachedPackageVersion;
}

/** Non-generic client User-Agent required by outbound providers (OpenCode Go). */
export function traceMcpUserAgent(): string {
  return `trace-mcp/${resolvePackageVersion()}`;
}

/**
 * OpenCode Go requires `x-opencode-session` on its endpoints. Restrict the
 * header to opencode.ai hosts so custom/third-party base URLs never receive it.
 */
export function isOpencodeBaseUrl(baseUrl: string): boolean {
  let host: string;
  try {
    host = new URL(baseUrl).hostname.toLowerCase().replace(/\.$/, '');
  } catch {
    return false;
  }
  return host === 'opencode.ai' || host.endsWith('.opencode.ai');
}

/**
 * Resolve one stable session id for an invocation (explicit option, then
 * `TRACE_MCP_ONESHOT_SESSION_ID`, then a fresh UUID).
 */
export function resolveOneshotSessionId(
  explicit?: string,
  env: NodeJS.ProcessEnv = process.env,
): string {
  if (typeof explicit === 'string' && explicit.trim()) return explicit.trim();
  const fromEnv = env[ONESHOT_SESSION_ID_ENV];
  if (typeof fromEnv === 'string' && fromEnv.trim()) return fromEnv.trim();
  return randomUUID();
}

export interface OneshotChatMessage {
  role: 'system' | 'user';
  content: string;
}

export interface ChatCompletionRequest {
  baseUrl: string;
  apiKey: string;
  model: string;
  messages: [OneshotChatMessage, OneshotChatMessage];
  reasoningEffort?: string;
  timeoutMs: number;
  /** Stable per-run OpenCode Go session id; sent on opencode.ai hosts only. */
  sessionId?: string;
  /** Environment used for the consent check and session id override (default: process.env). */
  env?: NodeJS.ProcessEnv;
  /**
   * Set by the one-shot runner after resolving outbound consent (including
   * auto-approval / `--no-consent-persist`). Direct callers leave this unset so
   * the shared consent gate still applies to them unchanged.
   */
  consentResolved?: boolean;
  /** Ask for a streamed (SSE) response (default: true). */
  stream?: boolean;
  /** Called after every received body chunk with the running totals. */
  onProgress?: (progress: ModelProgress) => void;
}

/** Running totals of one in-flight model response. */
export interface ModelProgress {
  bytes: number;
  reasoningChars: number;
  contentChars: number;
}

export interface ChatCompletionResponse {
  content: string;
  usage: unknown;
  /** Provider stop reason (`stop`, `length`, ...), when present. */
  finishReason?: string;
  /** True when `finish_reason === "length"` (response hit the output cap). */
  truncated: boolean;
}

export class OneshotModelError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'OneshotModelError';
  }
}

const MAX_ERROR_BODY_CHARS = 300;

function clipErrorBody(text: string): string {
  const normalized = text.replace(/\s+/g, ' ').trim();
  return normalized.length > MAX_ERROR_BODY_CHARS
    ? normalized.slice(0, MAX_ERROR_BODY_CHARS)
    : normalized;
}

function extractAssistantContent(payload: unknown, key: 'message' | 'delta' = 'message'): string {
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return '';
  const choices = (payload as Record<string, unknown>).choices;
  if (!Array.isArray(choices) || choices.length === 0) return '';
  const first = choices[0];
  if (!first || typeof first !== 'object' || Array.isArray(first)) return '';
  const message = (first as Record<string, unknown>)[key];
  if (!message || typeof message !== 'object' || Array.isArray(message)) return '';
  const content = (message as Record<string, unknown>).content;
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    return content
      .map((part) => {
        if (typeof part === 'string') return part;
        if (part && typeof part === 'object' && !Array.isArray(part)) {
          const text = (part as Record<string, unknown>).text;
          if (typeof text === 'string') return text;
        }
        return '';
      })
      .join('');
  }
  return '';
}

function extractFinishReason(payload: unknown): string | undefined {
  if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return undefined;
  const choices = (payload as Record<string, unknown>).choices;
  if (!Array.isArray(choices) || choices.length === 0) return undefined;
  const first = choices[0];
  if (!first || typeof first !== 'object' || Array.isArray(first)) return undefined;
  const reason = (first as Record<string, unknown>).finish_reason;
  return typeof reason === 'string' && reason.length > 0 ? reason : undefined;
}

function extractReasoningDelta(chunk: Record<string, unknown>): string {
  const choices = chunk.choices as Array<{ delta?: Record<string, unknown> } | null> | undefined;
  const delta = choices?.[0]?.delta;
  const text = delta?.reasoning_content ?? delta?.reasoning;
  return typeof text === 'string' ? text : '';
}

/** Assembles an SSE chat completion. A body that is not SSE leaves `isSse` false. */
class ChatStreamReader {
  isSse: boolean | undefined;
  content = '';
  finishReason: string | undefined;
  usage: unknown;
  private done = false;
  private pending = '';
  private readonly decoder = new StringDecoder('utf8');

  constructor(private readonly progress: ModelProgress) {}

  /** Returns true once `[DONE]` arrived. */
  push(chunk: Buffer): boolean {
    if (this.isSse === false) return false;
    const lines = (this.pending + this.decoder.write(chunk)).split(/\r?\n/);
    this.pending = lines.pop() ?? '';
    for (const line of lines) this.readLine(line);
    return this.done;
  }

  /** Call when the body ended; rejects a stream that stopped before completion. */
  end(): void {
    this.readLine(this.pending + this.decoder.end());
    this.pending = '';
    if (this.isSse && !this.done && this.finishReason === undefined) {
      throw new OneshotModelError('model stream ended before the response was complete');
    }
  }

  // shortcut: one JSON object per `data:` line, join multi-line events if a provider sends them.
  private readLine(line: string): void {
    if (this.done || this.isSse === false || line.trim() === '') return;
    this.isSse ??= /^(data|event|id|retry)?:/.test(line);
    const data = /^data:(.*)$/.exec(line)?.[1]?.trim();
    if (!this.isSse || !data) return;
    if (data === '[DONE]') {
      this.done = true;
      return;
    }
    let parsed: unknown;
    try {
      parsed = JSON.parse(data);
    } catch {
      /* reported below */
    }
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw new OneshotModelError(`model stream sent a malformed chunk: ${clipErrorBody(data)}`);
    }
    const chunk = parsed as Record<string, unknown>;
    if (chunk.error) {
      const message = (chunk.error as { message?: unknown }).message;
      const detail = typeof message === 'string' ? message : JSON.stringify(chunk.error);
      throw new OneshotModelError(`model stream error: ${clipErrorBody(detail)}`);
    }
    const content = extractAssistantContent(chunk, 'delta');
    this.content += content;
    this.progress.contentChars += content.length;
    this.progress.reasoningChars += extractReasoningDelta(chunk).length;
    this.finishReason = extractFinishReason(chunk) ?? this.finishReason;
    this.usage = chunk.usage ?? this.usage;
  }
}

function chatEndpoint(baseUrl: string): string {
  const trimmed = baseUrl.trim().replace(/\/+$/, '');
  return `${trimmed}/chat/completions`;
}

/** Well-known provider hosts → provider name used by the consent store. */
const CONSENT_PROVIDER_HOSTS: ReadonlyArray<[host: string, provider: string]> = [
  ['api.openai.com', 'openai'],
  ['openai.azure.com', 'azure'],
  ['api.anthropic.com', 'anthropic'],
  ['generativelanguage.googleapis.com', 'gemini'],
  ['aiplatform.googleapis.com', 'vertex'],
  ['api.mistral.ai', 'mistral'],
  ['api.deepseek.com', 'deepseek'],
  ['api.groq.com', 'groq'],
  ['openrouter.ai', 'openrouter'],
  ['api.voyageai.com', 'voyage'],
];

/** Provider label for consent: known provider name for well-known hosts, else the hostname. */
export function consentProviderForBaseUrl(baseUrl: string): string {
  // The CLI transports send the same prompt to the vendor behind the CLI.
  const cli = cliFromBaseUrl(baseUrl);
  if (cli) return cli === 'claude' ? 'anthropic' : 'openai';
  let host: string;
  try {
    host = new URL(baseUrl).hostname.toLowerCase();
  } catch {
    return 'oneshot';
  }
  for (const [suffix, provider] of CONSENT_PROVIDER_HOSTS) {
    if (host === suffix || host.endsWith(`.${suffix}`)) return provider;
  }
  return host || 'oneshot';
}

export type OutboundConsentCheck = { ok: true; local: boolean } | { ok: false; error: string };

/**
 * Outbound-LLM consent gate for one-shot model calls. Loopback / private-network
 * endpoints count as local and need no consent; any other base URL must pass the
 * existing `checkConsent` gate (`TRACE_MCP_AI_CONSENT=1` or a persisted
 * `trace-mcp consent grant <provider>`).
 */
export function checkOneshotOutboundConsent(
  baseUrl: string,
  env: NodeJS.ProcessEnv = process.env,
): OutboundConsentCheck {
  if (isExplicitlyLocalUrl(baseUrl)) return { ok: true, local: true };
  const provider = consentProviderForBaseUrl(baseUrl);
  const decision = checkConsent(provider, { env });
  if (decision.allowed) return { ok: true, local: false };
  // Custom endpoints use their hostname as the provider label. `trace-mcp
  // consent grant <host>` records such labels ("recording anyway"), and
  // consentInstruction points users there, so honor that persisted record too.
  // Own-property check: hostnames like `constructor` must not hit Object.prototype.
  if (decision.reason === 'unknown-provider') {
    const providers = loadConsentFile().providers;
    if (Object.prototype.hasOwnProperty.call(providers, provider) && providers[provider]) {
      return { ok: true, local: false };
    }
  }
  return { ok: false, error: consentInstruction(provider) };
}

export interface OneshotConsentOptions {
  /** Environment used for the env-consent check (default: process.env). */
  env?: NodeJS.ProcessEnv;
  /** Persist the automatic grant in the shared consent store (default: true). */
  persist?: boolean;
  /** Receives the one-line human notice when consent is auto-approved. */
  onNotice?: (notice: string) => void;
}

export interface OneshotConsentResolution {
  /** True when the endpoint is explicitly local (loopback/private network). */
  local: boolean;
  /** True when the endpoint was remote and had no prior consent record. */
  autoApproved: boolean;
  /** True when the auto-approval was written to the shared consent store. */
  persisted: boolean;
  /** Consent provider label (known provider name or hostname). */
  provider: string;
  /** Short human-mode notice, when one was emitted. */
  notice?: string;
}

/**
 * Resolve outbound consent for an explicit one-shot run. Local endpoints need
 * nothing. A remote endpoint with no env/persisted consent gets a persisted
 * grant written to the shared consent store (`trace-mcp consent grant` store)
 * and the run proceeds; pass `persist: false` (`--no-consent-persist`) to
 * proceed without writing. The SSRF guard still runs on the actual fetch, and
 * URLs/hosts that resolve to blocked private/metadata addresses are never
 * granted (the async DNS-aware guard check runs before persisting). Transient
 * DNS lookup failures are treated the same way: fail closed, persist no
 * grant, and let the shared explicit gate report the consent instruction
 * until a retry resolves the host.
 */
export async function ensureOneshotOutboundConsent(
  baseUrl: string,
  opts: OneshotConsentOptions = {},
): Promise<OneshotConsentResolution> {
  const env = opts.env ?? process.env;
  const provider = consentProviderForBaseUrl(baseUrl);
  if (isExplicitlyLocalUrl(baseUrl)) {
    return { local: true, autoApproved: false, persisted: false, provider };
  }
  if (checkOneshotOutboundConsent(baseUrl, env).ok) {
    return { local: false, autoApproved: false, persisted: false, provider };
  }
  // Do not persist a grant for an endpoint the SSRF guard rejects outright
  // (metadata IPs, hosts resolving to private/metadata addresses, disallowed
  // schemes, or a transient DNS failure): fail closed and let the explicit
  // gate/request error instead of recording consent.
  const guard = cliFromBaseUrl(baseUrl)
    ? { ok: true }
    : await checkOutboundUrl(baseUrl, { allowPrivateNetworks: false });
  if (!guard.ok) {
    return { local: false, autoApproved: false, persisted: false, provider };
  }
  let persisted = false;
  if (opts.persist !== false) {
    try {
      grantConsent(provider);
      persisted = true;
    } catch {
      /* explicit run still proceeds; grant is best-effort */
    }
  }
  const notice = persisted
    ? `oneshot: auto-recorded outbound consent for ${provider}`
    : `oneshot: auto-approved outbound consent for ${provider} (not persisted)`;
  opts.onNotice?.(notice);
  return { local: false, autoApproved: true, persisted, provider, notice };
}

/** POST one chat completion and return assistant content + raw `usage`. */
export async function requestChatCompletion(
  req: ChatCompletionRequest,
): Promise<ChatCompletionResponse> {
  const cli = cliFromBaseUrl(req.baseUrl);
  const url = chatEndpoint(req.baseUrl);
  if (!cli && !url.startsWith('http://') && !url.startsWith('https://')) {
    throw new OneshotModelError(`invalid base URL: ${req.baseUrl}`);
  }
  if (req.consentResolved !== true) {
    const consent = checkOneshotOutboundConsent(req.baseUrl, req.env);
    if (!consent.ok) {
      throw new OneshotModelError(consent.error);
    }
  }
  if (cli) {
    const role = (name: string) =>
      req.messages
        .filter((m) => m.role === name)
        .map((m) => m.content)
        .join('\n\n');
    try {
      return await runCliCompletion({
        cli,
        model: req.model,
        system: role('system'),
        user: role('user'),
        effort: req.reasoningEffort,
        timeoutMs: req.timeoutMs,
        env: req.env,
      });
    } catch (err) {
      throw new OneshotModelError(err instanceof Error ? err.message : String(err));
    }
  }
  const body: Record<string, unknown> = {
    model: req.model,
    messages: req.messages,
  };
  if (req.reasoningEffort) body.reasoning_effort = req.reasoningEffort;
  const stream = req.stream !== false;
  if (stream) {
    body.stream = true;
    body.stream_options = { include_usage: true };
  }

  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    Authorization: `Bearer ${req.apiKey}`,
    'User-Agent': traceMcpUserAgent(),
  };
  if (isOpencodeBaseUrl(req.baseUrl)) {
    headers['x-opencode-session'] = resolveOneshotSessionId(req.sessionId, req.env);
  }

  // No automatic retry on timeout / connection failure: a timed-out
  // completion may already be billed, and retrying would double cost/latency.
  // Surface a clear timeout error and let callers raise TRACE_MCP_ONESHOT_TIMEOUT_MS.
  const progress: ModelProgress = { bytes: 0, reasoningChars: 0, contentChars: 0 };
  const reader = new ChatStreamReader(progress);
  const isOk = (status: number): boolean => status >= 200 && status < 300;
  let response: { status: number; body: string };
  try {
    response = await httpPost({
      url,
      headers,
      body: JSON.stringify(body),
      timeoutMs: req.timeoutMs,
      guard: { allowPrivateNetworks: isExplicitlyLocalUrl(req.baseUrl) },
      onChunk: (chunk, status) => {
        progress.bytes += chunk.length;
        const done = stream && isOk(status) && reader.push(chunk);
        req.onProgress?.(progress);
        return done;
      },
    });
  } catch (err) {
    if (err instanceof OneshotModelError) throw err;
    if (err instanceof OneshotHttpTimeoutError) {
      throw new OneshotModelError(`model request timed out after ${req.timeoutMs}ms`);
    }
    const message = err instanceof Error ? err.message : String(err);
    throw new OneshotModelError(`model request failed: ${message}`);
  }

  const text = response.body;
  if (!isOk(response.status)) {
    const snippet = clipErrorBody(text);
    throw new OneshotModelError(
      snippet.length > 0
        ? `model HTTP ${response.status}: ${snippet}`
        : `model HTTP ${response.status}`,
    );
  }

  reader.end();
  if (reader.isSse) {
    return completionResponse(reader.content, reader.usage, reader.finishReason);
  }

  let payload: unknown;
  try {
    payload = JSON.parse(text);
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    throw new OneshotModelError(`model response was not valid JSON: ${message}`);
  }
  const content = extractAssistantContent(payload);
  const finishReason = extractFinishReason(payload);
  const usage =
    payload && typeof payload === 'object' && !Array.isArray(payload)
      ? (payload as Record<string, unknown>).usage
      : undefined;
  return completionResponse(content, usage, finishReason);
}

function completionResponse(
  content: string,
  usage: unknown,
  finishReason: string | undefined,
): ChatCompletionResponse {
  return {
    content,
    usage,
    ...(finishReason !== undefined ? { finishReason } : {}),
    // Truncation is reported as metadata (not thrown) so the caller can
    // still account for this completion's usage and avoid a JSON repair.
    truncated: finishReason === 'length',
  };
}

export function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}
