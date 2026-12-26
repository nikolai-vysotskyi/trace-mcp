/**
 * The single source of truth for "is this tool part of the surface this client
 * session asked for" — preset + tools.include + tools.exclude.
 *
 * Two callers:
 *  - the registration-time gate (src/server/tool-gate.ts), which never
 *    registers a filtered-out tool on a local McpServer;
 *  - the daemon proxy (src/daemon/router/proxy-backend.ts), which cannot filter
 *    at registration — one daemon serves many sessions with different presets —
 *    so it filters `tools/list` and rejects `tools/call` per session instead.
 *
 * Before TRA-250 only the first existed, so every daemon-backed session (the
 * default path) saw the full surface regardless of its preset.
 */
import type { TraceMcpConfig } from '../config.js';
import { logger } from '../logger.js';
import { listPresets, resolvePreset } from '../tools/project/presets.js';

/**
 * Tools registered through `_originalTool` in src/tools/register/session.ts —
 * deliberately outside the preset gate, so any session can inspect its own
 * preset/usage and use `batch`. The proxy-side filter has to let them through
 * as well, otherwise the daemon-backed surface would be smaller than the local
 * one for the same preset. Kept honest by tool-filter.test.ts.
 */
export const UNGATED_META_TOOLS: ReadonlySet<string> = new Set([
  'get_preset_info',
  'get_session_analytics',
  'get_optimization_report',
  'get_coverage_report',
  'get_real_savings',
  'get_usage_trends',
  'get_session_stats',
  'plan_turn',
  'batch',
  // TRA-402: escalation itself can never be gated — a preset that hides
  // load_tools would make its own deferred half permanently unreachable.
  'load_tools',
]);

/**
 * Session meta-tools every preset keeps on the wire (ablation A1).
 *
 * `load_tools` is the escalation hatch itself and `batch` is its dispatch door:
 * a preset that deferred either would make its deferred half unreachable.
 */
export const ALWAYS_ADVERTISED_META_TOOLS: ReadonlySet<string> = new Set(['batch', 'load_tools']);

/**
 * Session meta-tools deferred from the default (`minimal`) surface (ablation A1).
 *
 * None of these was called once across the harness runs in the token audit
 * (OpenCode 21, Codex 8, Claude 6), yet together they cost 3,330 chars on every
 * Claude request. They stay registered and recorded; `load_tools` turns any of
 * them on mid-session, and `batch` dispatches them by name without loading.
 * Other presets keep advertising them — `full` advertises everything, role
 * presets keep their existing surface, and an explicit preset member (e.g.
 * `perf` lists the analytics four) is honoured through `activePreset.has()`.
 */
export const DEFERRED_META_TOOLS: ReadonlySet<string> = new Set(
  [...UNGATED_META_TOOLS].filter((name) => !ALWAYS_ADVERTISED_META_TOOLS.has(name)),
);

/**
 * Session-scoped meta-tools whose answer depends on *this session's* surface,
 * not the server's registry (ablation A1).
 *
 * The proxy answers both from the client session's filter on the daemon path
 * (TRA-951 / TRA-402), so a shared full-surface server must not also make them
 * batch-dispatchable against daemon-wide state: `batch` would return the
 * daemon's registry and empty `deferred_tools`, or claim tools are loaded that
 * the session filter still rejects. Kept out of the batch handler map on
 * `serveFullSurface` servers; local servers (including a local `full` preset)
 * keep them batch-reachable against their own correct state.
 */
export const SESSION_SCOPED_META_TOOLS: ReadonlySet<string> = new Set([
  'get_preset_info',
  'load_tools',
]);

/**
 * Preset name this session runs with: env beats config, default `minimal`.
 *
 * The default was `standard` (55 tools, ~64.6k serialized chars) until TRA-402
 * gave presets an escape hatch. Until then a preset was permanent — anything
 * outside it was unreachable for the whole session — so a small default meant
 * silently taking capabilities away. With `load_tools` the deferred half is one
 * call away, which makes the cheap surface the right default: `minimal` is
 * ~30.5k chars, roughly half of `standard` and a fifth of `full`, paid by every
 * session before it asks its first question.
 */
export function resolvePresetName(config: TraceMcpConfig): string {
  return process.env.TRACE_MCP_PRESET ?? config.tools?.preset ?? DEFAULT_PRESET;
}

/**
 * Extract preset name from command-line arguments if present.
 * Supports both `--preset <name>` and `--preset=<name>`.
 */
export function parsePresetArg(argv: string[]): string | undefined {
  const presetIdx = argv.indexOf('--preset');
  if (presetIdx !== -1 && presetIdx + 1 < argv.length) {
    const val = argv[presetIdx + 1];
    return val && !val.startsWith('-') ? val : undefined;
  }
  const presetEq = argv.find((arg) => arg.startsWith('--preset='));
  if (presetEq) {
    const val = presetEq.slice('--preset='.length);
    return val.length > 0 ? val : undefined;
  }
  return undefined;
}

/** The shipped default, and the surface an unresolvable preset name falls back to. */
export const DEFAULT_PRESET = 'minimal';

/** Unknown names already warned about, so the warning is once per process, not once per filter. */
const warnedUnknownPresets = new Set<string>();

/**
 * Resolve the session's preset, failing toward the *cheap* surface (TRA-648).
 *
 * This used to fall back to `all` when the name didn't resolve, which turned a
 * typo in `TRACE_MCP_PRESET` — or a preset that only exists in a newer version
 * than the one installed — into a silent 7.2x cost increase (`design` is 21
 * tools / 5,042 tokens; `full` is 151 / 36,277), landing on exactly the session
 * that asked to be cheap. Since TRA-402 gave presets `load_tools`, guessing
 * small costs one escalation round-trip and guessing large costs ~31k tokens
 * per session, so the cheap surface is the right way to fail. The name is
 * reported too, because callers log it and `get_preset_info` reports it — a
 * session must not claim to be running a preset it isn't.
 */
export function resolveSessionPreset(
  config: TraceMcpConfig,
  /**
   * Preset this session asked for, when it is not this process's own config —
   * the daemon resolves the *client's* preset, which travels with the request
   * (TRA-951). Unknown names fall back the same way as a local one.
   */
  requestedName?: string,
): {
  name: string;
  tools: Set<string> | 'all';
  unknownName?: string;
} {
  const requested = requestedName ?? resolvePresetName(config);
  const resolved = resolvePreset(requested);
  if (resolved) return { name: requested, tools: resolved };

  if (!warnedUnknownPresets.has(requested)) {
    warnedUnknownPresets.add(requested);
    logger.warn(
      { preset: requested, fallback: DEFAULT_PRESET, available: listPresets().map((p) => p.name) },
      `Unknown tool preset "${requested}" — using "${DEFAULT_PRESET}" instead. ` +
        'Anything outside it is one `load_tools` call away.',
    );
  }
  // Non-null: DEFAULT_PRESET is a key of TOOL_PRESETS, pinned by tool-filter.test.ts.
  return { name: DEFAULT_PRESET, tools: resolvePreset(DEFAULT_PRESET)!, unknownName: requested };
}

/** Resolved preset set; unknown names fall back to the default surface. */
export function resolveActivePreset(config: TraceMcpConfig): Set<string> | 'all' {
  return resolveSessionPreset(config).tools;
}

/**
 * Build the per-session predicate. `activePreset` is injectable because the
 * server resolves it once and logs it; everyone else can let us resolve it.
 *
 * `presetName` is optional only for callers that already resolve the preset
 * from `config`; the daemon path passes the *client's* requested name because
 * the daemon's own config may say `minimal` while the session asked for
 * `standard`. The only preset-specific rule is the default `minimal` surface's
 * deferral of {@link DEFERRED_META_TOOLS}.
 */
export function createToolFilter(
  config: TraceMcpConfig,
  activePreset: Set<string> | 'all' = resolveActivePreset(config),
  presetName?: string,
): (name: string) => boolean {
  const includeSet = config.tools?.include ? new Set(config.tools.include) : null;
  const excludeSet = config.tools?.exclude ? new Set(config.tools.exclude) : null;
  const resolvesToMinimal = (presetName ?? resolveSessionPreset(config).name) === DEFAULT_PRESET;
  return (name: string): boolean => {
    if (excludeSet?.has(name)) return false;
    if (includeSet?.has(name)) return true;
    if (activePreset === 'all') return true;
    if (activePreset.has(name)) return true;
    // The shipped default defers the eight on-demand meta-tools (ablation A1);
    // every other preset keeps advertising the ungated meta-tools as before.
    if (resolvesToMinimal) return ALWAYS_ADVERTISED_META_TOOLS.has(name);
    // Meta-tools are never registered through the gate, so this branch only
    // matters for the proxy filter — it keeps both surfaces identical.
    return UNGATED_META_TOOLS.has(name);
  };
}
