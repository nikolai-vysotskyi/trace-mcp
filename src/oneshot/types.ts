/**
 * Shared result shapes for the headless one-shot runner
 * (`pack -> ONE model completion -> verify_patch`).
 */

export interface OneshotTokens {
  prompt: number;
  completion: number;
  reasoning: number;
  total: number;
}

export interface OneshotVerifySummary {
  ok: boolean;
  applied: boolean;
  changedFiles: string[];
  checks: Array<{
    name: string;
    ok: boolean;
    exitCode: number | null;
    failure?: string;
    note?: string;
  }>;
  next: string;
  error?: string;
}

export interface OneshotResult {
  ok: boolean;
  packId?: string;
  packPath?: string;
  modelCalls: number;
  attempts: number;
  tokens: OneshotTokens;
  verify?: OneshotVerifySummary;
  /** Checks that also fail without the patch, so they did not judge it. */
  skippedChecks?: string[];
  /** Answer-mode plain-text reply (verify is omitted in this mode). */
  answer?: string;
  wallMs: number;
  error?: string;
}

export type OneshotEffort = 'low' | 'medium' | 'high' | 'max';

/** `patch` (default): JSON patch -> verify_patch; `answer`: one plain-text answer from the pack. */
export type OneshotMode = 'patch' | 'answer';

export interface RunOneshotOptions {
  /** Natural-language task description (required). */
  task: string;
  /** Runner mode (default: `patch`). */
  mode?: OneshotMode;
  /** Project root directory (default: process.cwd()). */
  root?: string;
  /** Explicit allowed-paths override for the pack. */
  files?: string[];
  /** Pack token budget; clamped by the pack builder. */
  tokenBudget?: number;
  /** Max verify attempts; defaults to the pack's `maxAttempts`. */
  maxAttempts?: number;
  /** Model id (default: TRACE_MCP_ONESHOT_MODEL or `deepseek-v4.1-flash`). */
  model?: string;
  /** OpenAI-compatible base URL (default: TRACE_MCP_ONESHOT_BASE_URL or OpenCode inference). */
  baseUrl?: string;
  /** reasoning_effort sent to the model (default: `high` for create+HTML, else `low`). */
  effort?: OneshotEffort | string;
  /** When true, verify only: pass `apply_on_pass: false` to verify_patch. */
  noApply?: boolean;
  /** Env var holding the API key (default: TRACE_MCP_ONESHOT_API_KEY, then OPENCODE_API_KEY). */
  apiKeyEnv?: string;
  /** Disable read-only local OpenCode credential discovery for opencode.ai base URLs. */
  noAutoKey?: boolean;
  /**
   * Proceed with a remote endpoint without persisting the automatic consent
   * grant (--no-consent-persist). The shared consent store is not written.
   */
  noConsentPersist?: boolean;
  /** Receives the one-line human-mode consent notice (never called for --json). */
  onConsentNotice?: (notice: string) => void;
  /** Use one non-streaming POST instead of the default SSE stream (--no-stream). */
  noStream?: boolean;
  /**
   * Receives a progress line every TRACE_MCP_ONESHOT_HEARTBEAT_MS (default 15000,
   * 0 disables) while a model request is in flight. The CLI writes it to stderr.
   */
  onHeartbeat?: (line: string) => void;
  /** Request timeout in ms (default: 600000; env TRACE_MCP_ONESHOT_TIMEOUT_MS overrides). */
  timeoutMs?: number;
  /** Stable OpenCode Go session id (default: TRACE_MCP_ONESHOT_SESSION_ID or a per-run UUID). */
  sessionId?: string;
  /** Environment map used for key/model/base-url defaults (default: process.env). */
  env?: NodeJS.ProcessEnv;
}
