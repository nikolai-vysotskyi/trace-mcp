/**
 * trace-mcp OpenCode plugin — v2 (`@opencode/plugin@2.x`) hook surface.
 *
 * OpenCode 2.x loads a default export `{ id, setup(context) }`, where setup
 * returns (or resolves to) a cleanup function. Relevant context domains:
 *
 *   context.location.directory        project working directory
 *   context.options                   plugin options from `{ package, options }`
 *   context.tool.hook("execute.before"|"execute.after", cb)
 *   context.session.hook("prompt"|"context"|"compaction", cb)
 *   context.event.subscribe({ types, signal }) → AsyncIterable<{type,data}>
 *
 * `execute.before` blocks a tool by throwing; `prompt` receives the mutable
 * prompt; `context` runs per model request with a mutable `system` array;
 * `compaction` runs before the summary request with a mutable `system` array.
 */

import path from 'node:path';
import {
  createEngine as createEngineImpl,
  existingPath,
  integrationRootFrom,
  type EngineDeps,
} from './engine.ts';
import type { TraceMcpPluginOptions } from './config.ts';

export interface V2Registration {
  dispose?: () => Promise<void> | void;
}

export interface V2Context {
  location?: { directory?: string; project?: { directory?: string } };
  options?: Record<string, unknown>;
  tool?: {
    hook?: (
      name: string,
      callback: (event: any) => any,
    ) => Promise<V2Registration> | V2Registration;
  };
  session?: {
    hook?: (
      name: string,
      callback: (event: any) => any,
    ) => Promise<V2Registration> | V2Registration;
  };
  event?: {
    subscribe?: (options?: { types?: string[]; signal?: AbortSignal }) => AsyncIterable<any>;
  };
  [key: string]: unknown;
}

export interface V2FactoryDeps extends Partial<EngineDeps> {
  assetRoot?: string;
}

export interface V2SetupBehavior {
  /** Called on session.deleted (and cleanup on dispose). */
  cleanupSession: (sessionID: string) => void;
}

function pushSystem(event: any, texts: string[]) {
  if (!event || !Array.isArray(event.system) || texts.length === 0) return;
  const stringy = event.system.some((p: any) => typeof p === 'string');
  for (const text of texts) {
    event.system.push(stringy ? text : { type: 'text', text });
  }
}

function appendWarningToResult(event: any, warning: string) {
  if (!event || event.status !== 'completed' || !event.result) return;
  const suffix = `\n\n[trace-mcp guard] ${warning}`;
  const result = event.result;
  if (typeof result === 'string') {
    event.result = `${result}${suffix}`;
    return;
  }
  if (result && typeof result === 'object') {
    if (typeof result.output === 'string') result.output += suffix;
    else if (typeof result.text === 'string') result.text += suffix;
    else if (Array.isArray(result.content)) {
      result.content.push({ type: 'text', text: `[trace-mcp guard] ${warning}` });
    }
  }
}

function toolArgs(input: unknown): Record<string, unknown> {
  if (input && typeof input === 'object' && !Array.isArray(input)) {
    return input as Record<string, unknown>;
  }
  return {};
}

/** Flatten an execute.after event's result/error into text for guard inspection. */
function resultText(event: any): string {
  if (!event) return '';
  const result = event.result;
  if (typeof result === 'string') return result;
  if (result && typeof result === 'object') {
    const parts: string[] = [];
    if (typeof result.output === 'string') parts.push(result.output);
    if (Array.isArray(result.content)) {
      for (const part of result.content) {
        if (typeof part === 'string') parts.push(part);
        else if (part && typeof part.text === 'string') parts.push(part.text);
      }
    }
    if (typeof result.text === 'string') parts.push(result.text);
    if (parts.length > 0) return parts.join('\n');
    try {
      return JSON.stringify(result);
    } catch {
      return '';
    }
  }
  const error = event.error;
  if (typeof error === 'string') return error;
  if (error && typeof error === 'object' && typeof error.message === 'string') return error.message;
  return '';
}

function promptText(prompt: unknown): string {
  if (typeof prompt === 'string') return prompt;
  if (prompt && typeof prompt === 'object') {
    const p = prompt as Record<string, unknown>;
    if (typeof p.text === 'string') return p.text;
    if (Array.isArray(p.parts)) {
      return p.parts
        .map((part: any) => (typeof part === 'string' ? part : (part?.text ?? '')))
        .join('\n');
    }
  }
  return '';
}

function eventSessionID(event: any): string | undefined {
  return (
    event?.data?.sessionID ??
    event?.data?.info?.id ??
    event?.properties?.sessionID ??
    event?.properties?.info?.id ??
    event?.sessionID
  );
}

/** Attach a v1-style session cleanup hook (exported for the dual entry). */
export async function setupTraceMcpV2(
  context: V2Context = {},
  deps: V2FactoryDeps = {},
): Promise<() => Promise<void>> {
  const directory =
    context.location?.directory ||
    context.location?.project?.directory ||
    deps.directory ||
    process.cwd();
  const root = deps.assetRoot ?? integrationRootFrom(import.meta.url);
  const rawOptions = (context.options ?? {}) as TraceMcpPluginOptions;
  const defaults = {
    instructionsPath:
      rawOptions.instructionsPath ?? existingPath(path.join(root, 'instructions', 'trace-mcp.md')),
    skillsPath: rawOptions.skillsPath ?? existingPath(path.join(root, 'skills')),
  };

  const engine = createEngineImpl({
    directory,
    env: deps.env,
    home: deps.home,
    tmpdir: deps.tmpdir,
    dataDir: deps.dataDir,
    now: deps.now,
    hasServerMarker: deps.hasServerMarker,
    adapter: 'v2',
    options: {
      ...rawOptions,
      instructionsPath: defaults.instructionsPath,
      skillsPath: defaults.skillsPath,
    },
  });

  const registrations: V2Registration[] = [];
  const pendingWarnings = new Map<string, string>();
  const controller = new AbortController();

  async function register(
    domain: { hook?: (name: string, cb: (event: any) => any) => any } | undefined,
    name: string,
    callback: (event: any) => any,
  ) {
    if (!domain || typeof domain.hook !== 'function') return;
    try {
      const reg = await domain.hook(name, callback);
      if (reg && typeof reg === 'object') registrations.push(reg as V2Registration);
    } catch {
      /* a missing/renamed hook in another OpenCode version must not break setup */
    }
  }

  // ── user prompt: streak reset + relationship detection ──────────────
  await register(context.session, 'prompt', (event) => {
    try {
      const sessionID = event?.sessionID ?? 'default';
      engine.onUserPrompt(sessionID, promptText(event?.prompt));
    } catch {
      /* never block prompt admission */
    }
  });

  // ── per-request context: routing hint + queued guidance ─────────────
  await register(context.session, 'context', (event) => {
    try {
      const sessionID = event?.sessionID ?? 'default';
      pushSystem(event, engine.systemHints(sessionID));
    } catch {
      /* never break model request assembly */
    }
  });

  // ── compaction: guidance + live snapshot ────────────────────────────
  await register(context.session, 'compaction', (event) => {
    try {
      const sessionID = event?.sessionID ?? 'default';
      pushSystem(event, engine.compactionContext(sessionID));
    } catch {
      /* never break compaction */
    }
  });

  // ── tool guard ──────────────────────────────────────────────────────
  await register(context.tool, 'execute.before', (event) => {
    const sessionID = event?.sessionID ?? 'default';
    const tool = event?.tool ?? '';
    const decision = engine.beforeTool(sessionID, tool, toolArgs(event?.input));
    if (decision.action === 'deny' && decision.message) {
      // Throwing blocks the tool call and surfaces the message to the model.
      throw new Error(decision.message);
    }
    if (decision.action === 'warn' && decision.message) {
      pendingWarnings.set(`${sessionID}\u0000${event?.id ?? ''}`, decision.message);
    }
  });

  await register(context.tool, 'execute.after', (event) => {
    try {
      const sessionID = event?.sessionID ?? 'default';
      const key = `${sessionID}\u0000${event?.id ?? ''}`;
      const warning = pendingWarnings.get(key);
      if (warning) {
        pendingWarnings.delete(key);
        appendWarningToResult(event, warning);
      }
      engine.afterTool(sessionID, event?.tool ?? '', toolArgs(event?.input), resultText(event));
    } catch {
      /* post-hook is best-effort */
    }
  });

  // ── session lifecycle events ────────────────────────────────────────
  const eventLoop = (async () => {
    try {
      const stream = context.event?.subscribe?.({
        types: [
          'session.created',
          'session.deleted',
          'session.compaction.ended',
          'session.compaction.failed',
          'session.idle',
        ],
        signal: controller.signal,
      });
      if (!stream) return;
      for await (const event of stream) {
        try {
          const type = event?.type;
          const sessionID = eventSessionID(event);
          if (!sessionID) continue;
          if (type === 'session.deleted') {
            engine.cleanupSession(sessionID);
          } else if (type === 'session.compaction.ended' || type === 'session.compaction.failed') {
            if (engine.options.compactionGuidance !== false) {
              engine.guard.queueGuidance(
                sessionID,
                '[trace-mcp] Session was compacted. Recover context with get_task_context (task: current task, mode: "pack") first; send code changes via verify_patch; get_project_map only if needed.',
              );
            }
          }
        } catch {
          /* per-event failures are best-effort */
        }
      }
    } catch {
      /* event delivery is best-effort */
    }
  })();

  return async () => {
    controller.abort();
    pendingWarnings.clear();
    for (const reg of registrations) {
      try {
        await reg.dispose?.();
      } catch {
        /* ignore dispose errors */
      }
    }
    try {
      await eventLoop;
    } catch {
      /* ignore */
    }
  };
}
