/**
 * Progressive tool disclosure (TRA-402): the shared vocabulary for "this tool
 * exists but this session hasn't paid for its schema yet".
 *
 * A preset used to be a permanent restriction — a tool outside it was never
 * registered and could never be reached. That made the small presets a bad
 * trade: the session saved schema tokens up front but lost the tool for good,
 * so most users ran `full` and paid the whole surface on every session.
 *
 * With `load_tools` a preset becomes a *deferral* instead. The tools outside
 * it are registered but disabled, invisible to `tools/list`, and one call away.
 * `tools.exclude` keeps its old meaning — a hard restriction that escalation
 * must not be able to undo.
 *
 * Both surfaces need the same name resolution: the local server (tool-gate.ts,
 * which owns the RegisteredTool objects) and the daemon proxy
 * (daemon/router/proxy-backend.ts, which can only filter frames). This module
 * is the piece they share so they cannot drift apart.
 */
import { resolvePreset } from '../tools/project/presets.js';

/** Outcome of resolving a `load_tools` request against the deferred surface. */
export interface ToolLoadPlan {
  /** Deferred tools the request names, which this session may load. */
  load: string[];
  /** Named tools that are already part of the live surface. */
  alreadyLoaded: string[];
  /** Names that match no tool this server knows about. */
  unknown: string[];
  /** Named tools held back by `tools.exclude` — escalation must not undo that. */
  blocked: string[];
}

/**
 * Expand a `load_tools` request into concrete tool names.
 *
 * `preset` contributes that preset's membership; `tools` contributes explicit
 * names. Passing both unions them — an agent that wants "the review preset plus
 * taint_analysis" shouldn't need two round-trips. `full`/`all` means every
 * deferred tool.
 */
export function expandLoadRequest(
  request: { preset?: string; tools?: string[] },
  deferred: readonly string[],
): string[] {
  const names = new Set<string>(request.tools ?? []);
  if (request.preset) {
    const resolved = resolvePreset(request.preset);
    if (resolved === 'all') {
      for (const name of deferred) names.add(name);
    } else if (resolved) {
      for (const name of resolved) names.add(name);
    } else {
      // An unknown preset name is a caller error, not a silent no-op — surface
      // it through `unknown` rather than quietly loading nothing.
      names.add(`preset:${request.preset}`);
    }
  }
  // Sorted so the same request produces the same order on both the local
  // server and the daemon proxy path (and the prefix stays stable across
  // repeated calls). Discovery `deferred_tools` order is left untouched — it
  // mirrors the registration order the Rust contract pins.
  return [...names].sort();
}

/**
 * Sort the requested names into the four buckets `load_tools` reports back.
 *
 * `known` is every tool this server registered (loaded or deferred), so a
 * typo lands in `unknown` instead of looking like a permissions problem.
 */
export function planToolLoad(
  requested: readonly string[],
  known: {
    isLoaded: (name: string) => boolean;
    isDeferred: (name: string) => boolean;
    isExcluded: (name: string) => boolean;
  },
): ToolLoadPlan {
  const plan: ToolLoadPlan = { load: [], alreadyLoaded: [], unknown: [], blocked: [] };
  for (const name of requested) {
    if (known.isExcluded(name)) plan.blocked.push(name);
    else if (known.isLoaded(name)) plan.alreadyLoaded.push(name);
    else if (known.isDeferred(name)) plan.load.push(name);
    else plan.unknown.push(name);
  }
  // Deterministic bucket order regardless of request order.
  plan.load.sort();
  plan.alreadyLoaded.sort();
  plan.unknown.sort();
  plan.blocked.sort();
  return plan;
}

/**
 * The escalation hint every deferred-surface response carries. Written once
 * here because the local server and the daemon proxy both emit it, and an
 * agent that only ever sees one of them must get the same instructions.
 */
export const LOAD_TOOLS_HINT =
  'Tools loaded. If your client re-reads tools/list on notifications/tools/list_changed they are now callable directly; ' +
  'otherwise call them through `batch` ({ calls: [{ tool, args }] }) using the schemas returned above.';
