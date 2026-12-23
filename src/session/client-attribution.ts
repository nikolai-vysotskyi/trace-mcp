/**
 * Canonical client attribution for the quality-economy ledger.
 *
 * The quality ledger can be fed from three different places — a live MCP
 * session's environment, the MCP `initialize` client name, or a session log
 * provider id — and every one of them spells the same client differently.
 * Normalising here keeps the per-client breakdown comparable across them.
 *
 * Attribution is categorical only: no versions, arguments, workspace paths or
 * user identifiers are kept on the ledger. Unknown clients collapse to
 * `unknown` rather than being dropped.
 */

export const QUALITY_CLIENTS = [
  'claude-code',
  'codex',
  'opencode',
  'orchestrator',
  'claw-code',
  'hermes',
  'cursor',
  'vscode',
  'antigravity',
  'generic',
  'unknown',
] as const;

export type QualityClient = (typeof QUALITY_CLIENTS)[number];

/** Ordered substring rules; earlier entries win. */
const CLIENT_ALIASES: ReadonlyArray<[string, QualityClient]> = [
  ['claude-code', 'claude-code'],
  ['claude_code', 'claude-code'],
  ['claudecode', 'claude-code'],
  ['claude', 'claude-code'],
  ['claw-code', 'claw-code'],
  ['claw_code', 'claw-code'],
  ['clawcode', 'claw-code'],
  ['codex', 'codex'],
  ['opencode', 'opencode'],
  ['open-code', 'opencode'],
  ['open_code', 'opencode'],
  ['orchestrator', 'orchestrator'],
  ['orchestrator-agent', 'orchestrator'],
  ['agent-orchestrator', 'orchestrator'],
  ['trace-mcp-orchestrator', 'orchestrator'],
  ['hermes', 'hermes'],
  ['cursor', 'cursor'],
  ['visual-studio-code', 'vscode'],
  ['vscode', 'vscode'],
  ['copilot', 'vscode'],
  ['antigravity', 'antigravity'],
  ['generic', 'generic'],
];

function canonical(raw: string): string {
  return raw
    .trim()
    .toLowerCase()
    .replace(/[\s_.]+/g, '-');
}

/**
 * Map a free-form client name, provider id or env marker to the ledger
 * vocabulary. Empty/unknown values become `unknown`.
 */
export function normalizeClient(raw: string | null | undefined): QualityClient {
  if (!raw || typeof raw !== 'string') return 'unknown';
  const name = canonical(raw);
  if (!name) return 'unknown';
  // Exact match first so e.g. "opencode" isn't shadowed by a shorter alias.
  if ((QUALITY_CLIENTS as readonly string[]).includes(name)) return name as QualityClient;
  if (name === 'ao' || name === 'orchestrator-cli') return 'orchestrator';
  for (const [needle, client] of CLIENT_ALIASES) {
    if (name.includes(needle)) return client;
  }
  return 'unknown';
}

/**
 * Detect the driving client from the process environment. Explicit host markers
 * in the environment are the only signal available on the live path; callers
 * that know the MCP `initialize` client name should pass it via
 * {@link resolveClientAttribution} so it wins over env hints.
 *
 * Orchestrator markers are checked first: an Orchestrator-managed session also
 * runs under an underlying agent (often OpenCode) and the requested attribution
 * is the orchestrator that owns the session.
 */
export function detectClientFromEnv(env: NodeJS.ProcessEnv = process.env): QualityClient {
  if (env.AO_SESSION_ID || env.ORCHESTRATOR_SESSION_ID || env.AO_OWNER || env.AO_PROJECT_ID) {
    return 'orchestrator';
  }
  if (env.CLAUDECODE || env.CLAUDE_CODE_ENTRYPOINT || env.CLAUDE_CODE_SSE_PORT) {
    return 'claude-code';
  }
  if (env.CODEX_HOME || env.CODEX_SANDBOX || env.OPENAI_CODEX) return 'codex';
  if (env.OPENCODE || env.OPENCODE_SESSION_ID || env.OPENCODE_CLIENT) return 'opencode';
  return 'unknown';
}

/**
 * Best-effort orchestrator detection from a project path. Orchestrator keeps
 * managed worktrees under `<data dir>/worktrees/<project>/<session>`; this is a
 * fallback for historical logs, where the process environment no longer exists.
 */
export function detectClientFromProjectPath(projectPath: string | null | undefined): QualityClient {
  if (!projectPath) return 'unknown';
  if (/[/\\]\.ao[/\\]data[/\\]worktrees[/\\]/i.test(projectPath)) return 'orchestrator';
  return 'unknown';
}

export interface ClientAttributionInput {
  /** MCP `initialize` clientInfo.name or a log record's client field. */
  clientName?: string | null;
  /** Session provider id, e.g. `codex`, `claude-code`, `hermes`. */
  providerId?: string | null;
  /** Project path for the historical-log fallback. */
  projectPath?: string | null;
  /** Environment for live sessions. Defaults to `process.env`. Pass `{}` to disable. */
  env?: NodeJS.ProcessEnv;
}

/**
 * Resolve attribution in priority order:
 *   1. explicit client name (MCP initialize / log metadata)
 *   2. session provider id
 *   3. live environment markers (Orchestrator, Claude Code, Codex, OpenCode)
 *   4. Orchestrator worktree path heuristic
 *   5. `unknown`
 */
export function resolveClientAttribution(input: ClientAttributionInput = {}): QualityClient {
  const byName = normalizeClient(input.clientName);
  if (byName !== 'unknown') return byName;
  const byProvider = normalizeClient(input.providerId);
  if (byProvider !== 'unknown') return byProvider;
  const env = input.env === undefined ? process.env : input.env;
  const byEnv = detectClientFromEnv(env);
  if (byEnv !== 'unknown') return byEnv;
  return detectClientFromProjectPath(input.projectPath);
}
