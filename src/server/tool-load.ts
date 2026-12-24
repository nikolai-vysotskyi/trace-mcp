/**
 * Local-server half of progressive tool disclosure (TRA-402): the body of
 * `load_tools` and the zod→JSON-Schema conversion it returns inline.
 *
 * Kept out of `tool-surface.ts` on purpose. The daemon proxy
 * (daemon/router/proxy-backend.ts) shares only the pure name-resolution
 * vocabulary with the local server, and its responses carry schemas the
 * daemon already serialized — it never converts a zod schema. Keeping
 * `zod/v4`'s JSON-Schema generator behind this module means the thin stdio
 * proxy (src/proxy-entry.ts) never bundles or evaluates it.
 */
import * as z from 'zod/v4';
import { expandLoadRequest, LOAD_TOOLS_HINT, planToolLoad } from './tool-surface.js';

/**
 * Convert a RegisteredTool's stored input schema into JSON Schema, the shape a
 * client would have received from `tools/list`. Returning it inline is what
 * makes escalation work for clients that ignore `tools/list_changed`: they get
 * the schema in the `load_tools` response and can drive the tool via `batch`.
 * Anything unconvertible yields `undefined` rather than failing the load.
 */
export function toJsonSchemaOrUndefined(schema: unknown): unknown {
  if (!schema) return undefined;
  try {
    const json = z.toJSONSchema(schema as z.ZodType) as unknown;
    // The daemon schema shim strips `$schema` from `tools/list` frames; strip
    // it here too so a schema returned inline by `load_tools` is byte-for-byte
    // the same document the client gets from `tools/list`. `$schema` is purely
    // informational and costs tokens on every load. Never mutate the source
    // output's prototype — a shallow copy keeps this safe for any shape.
    if (json !== null && typeof json === 'object' && !Array.isArray(json)) {
      const copy = { ...(json as Record<string, unknown>) };
      delete copy.$schema;
      return copy;
    }
    return json;
  } catch {
    return undefined;
  }
}

/** A deferred tool as the gate records it (see server/tool-gate.ts). */
export interface DeferredToolEntry<H = unknown> {
  registered: { enabled: boolean; description?: string; inputSchema?: unknown };
  handler: H;
}

/** Everything `runLoadTools` mutates or consults on the local-server path. */
export interface LoadToolsDeps<H = unknown> {
  deferredTools: Map<string, DeferredToolEntry<H>>;
  toolHandlers: Map<string, H>;
  registeredToolNames: string[];
  isExcluded: (name: string) => boolean;
  /** Emit exactly one notifications/tools/list_changed for the whole batch. */
  notifyListChanged: () => void;
}

/**
 * Body of the `load_tools` tool, as a pure-ish function so it can be tested
 * without standing up a full server context. Enables the requested deferred
 * tools, installs their handlers (so `batch` reaches them too), and returns the
 * response payload — including each loaded tool's schema, which is what makes
 * escalation work on clients that ignore `tools/list_changed`.
 */
export function runLoadTools<H>(
  deps: LoadToolsDeps<H>,
  args: { preset?: string; tools?: string[] },
): Record<string, unknown> {
  const deferredNames = [...deps.deferredTools.keys()];

  // No arguments is the discovery call, not an error: it lists what this
  // session deferred. Discovery has to work from inside the smallest preset
  // without depending on any other tool being registered.
  if (!args.preset && !(args.tools && args.tools.length > 0)) {
    return {
      loaded: [],
      deferred_tools: deferredNames,
      hint: 'Names only — the schemas are what this session is not paying for. Call load_tools again with `tools` or `preset` to pull any of them in.',
    };
  }

  const plan = planToolLoad(expandLoadRequest(args, deferredNames), {
    isLoaded: (n) => deps.toolHandlers.has(n),
    isDeferred: (n) => deps.deferredTools.has(n),
    isExcluded: deps.isExcluded,
  });

  const tools: Array<{ name: string; description?: string; input_schema?: unknown }> = [];
  for (const name of plan.load) {
    const entry = deps.deferredTools.get(name);
    if (!entry) continue;
    entry.registered.enabled = true;
    deps.toolHandlers.set(name, entry.handler);
    deps.registeredToolNames.push(name);
    deps.deferredTools.delete(name);
    tools.push({
      name,
      description: entry.registered.description,
      input_schema: toJsonSchemaOrUndefined(entry.registered.inputSchema),
    });
  }

  if (plan.load.length > 0) deps.notifyListChanged();

  return {
    loaded: plan.load,
    already_loaded: plan.alreadyLoaded,
    unknown: plan.unknown,
    blocked: plan.blocked,
    tools,
    still_deferred: deps.deferredTools.size,
    hint: plan.load.length > 0 ? LOAD_TOOLS_HINT : undefined,
  };
}
