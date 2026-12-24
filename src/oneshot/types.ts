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
  /** Answer-mode plain-text reply (verify is omitted in this mode). */
  answer?: string;
  wallMs: number;
  error?: string;
}

export type OneshotEffort = 'low' | 'high' | 'max';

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
  /** reasoning_effort sent to the model (default: `low`). */
  effort?: OneshotEffort | string;
  /** When true, verify only: pass `apply_on_pass: false` to verify_patch. */
  noApply?: boolean;
  /** Env var holding the API key (default: TRACE_MCP_ONESHOT_API_KEY, then OPENCODE_API_KEY). */
  apiKeyEnv?: string;
  /** Request timeout in ms (default: 300000). */
  timeoutMs?: number;
  /** Stable OpenCode Go session id (default: TRACE_MCP_ONESHOT_SESSION_ID or a per-run UUID). */
  sessionId?: string;
  /** Environment map used for key/model/base-url defaults (default: process.env). */
  env?: NodeJS.ProcessEnv;
}
