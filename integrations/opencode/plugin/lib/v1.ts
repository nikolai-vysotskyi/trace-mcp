/**
 * trace-mcp OpenCode plugin — classic (v1) hook surface.
 *
 * OpenCode 1.x calls the default export function (or a `server` method on a
 * default object) and expects a hooks object. See lib/v2.ts for the OpenCode
 * 2.x `setup(context)` surface.
 */

import path from 'node:path';
import {
  createEngine as createEngineImpl,
  existingPath,
  integrationRootFrom,
  type EngineDeps,
} from './engine.ts';
import type { TraceMcpPluginOptions } from './config.ts';

export interface OpenCodePluginInput {
  directory?: string;
  worktree?: string;
  project?: { id?: string; worktree?: string };
  client?: unknown;
  $?: unknown;
  [key: string]: unknown;
}

export interface OpenCodeHooks {
  config?: (config: Record<string, unknown>) => Promise<void>;
  event?: (input: { event: { type?: string; properties?: any } }) => Promise<void>;
  dispose?: () => Promise<void>;
  'chat.message'?: (
    input: {
      sessionID?: string;
      agent?: string;
      messageID?: string;
      [key: string]: unknown;
    },
    output: {
      message?: { id?: string; sessionID?: string };
      parts?: Array<Record<string, unknown>>;
      [key: string]: unknown;
    },
  ) => Promise<void>;
  'tool.execute.before'?: (
    input: { tool?: string; sessionID?: string; callID?: string; [key: string]: unknown },
    output: { args?: Record<string, unknown>; [key: string]: unknown },
  ) => Promise<void>;
  'tool.execute.after'?: (
    input: {
      tool?: string;
      sessionID?: string;
      callID?: string;
      args?: Record<string, unknown>;
      [key: string]: unknown;
    },
    output: { title?: string; output?: string; metadata?: unknown; [key: string]: unknown },
  ) => Promise<void>;
  'experimental.chat.system.transform'?: (
    input: { sessionID?: string; model?: unknown; [key: string]: unknown },
    output: { system?: string[]; [key: string]: unknown },
  ) => Promise<void>;
  'experimental.session.compacting'?: (
    input: { sessionID?: string; [key: string]: unknown },
    output: { context?: string[]; prompt?: string; [key: string]: unknown },
  ) => Promise<void>;
  [key: string]: unknown;
}

export interface V1FactoryDeps extends Partial<EngineDeps> {
  /** Explicit integration root (defaults to the directory containing this package). */
  assetRoot?: string;
}

export function defaultAssetPaths(importMetaUrl: string, assetRoot?: string) {
  const root = assetRoot ?? integrationRootFrom(importMetaUrl);
  return {
    instructionsPath: existingPath(path.join(root, 'instructions', 'trace-mcp.md')),
    skillsPath: existingPath(path.join(root, 'skills')),
  };
}

function assignTopKeys(
  target: Record<string, unknown>,
  source: Record<string, unknown>,
  changed: string[],
) {
  const top = new Set<string>();
  for (const c of changed) top.add(c.split('.')[0]);
  for (const key of top) {
    if (key === '__proto__' || key === 'constructor' || key === 'prototype') continue;
    if (key in source) target[key] = source[key];
  }
}

export async function createTraceMcpPlugin(
  input: OpenCodePluginInput = {},
  rawOptions: TraceMcpPluginOptions = {},
  deps: V1FactoryDeps = {},
  importMetaUrl: string = import.meta.url,
): Promise<OpenCodeHooks> {
  const directory =
    input.directory || input.project?.worktree || input.worktree || deps.directory || process.cwd();
  const defaults = defaultAssetPaths(importMetaUrl, deps.assetRoot);

  const engine = createEngineImpl({
    directory,
    env: deps.env,
    home: deps.home,
    tmpdir: deps.tmpdir,
    dataDir: deps.dataDir,
    now: deps.now,
    hasServerMarker: deps.hasServerMarker,
    adapter: 'v1',
    options: {
      ...rawOptions,
      instructionsPath: rawOptions.instructionsPath ?? defaults.instructionsPath,
      skillsPath: rawOptions.skillsPath ?? defaults.skillsPath,
      pluginEntry: rawOptions.pluginEntry,
    },
  });

  const pendingWarnings = new Map<string, string>();
  const sessionIDFromEvent = (event: any): string | undefined =>
    event?.properties?.sessionID ??
    event?.properties?.info?.id ??
    event?.properties?.info?.sessionID ??
    undefined;

  return {
    async config(config) {
      try {
        const res = engine.applyConfig((config ?? {}) as Record<string, unknown>);
        assignTopKeys(config, res.config, res.changed);
      } catch {
        /* never break OpenCode startup on config merge */
      }
    },

    async 'chat.message'(input, output) {
      try {
        const sessionID =
          input?.sessionID ?? output?.message?.sessionID ?? output?.message?.id ?? 'default';
        const parts = output?.parts ?? [];
        engine.onUserPrompt(sessionID, parts);
      } catch {
        /* prompt analysis must never block a message */
      }
    },

    async 'tool.execute.before'(input, output) {
      const sessionID = input?.sessionID ?? 'default';
      const tool = input?.tool ?? '';
      const decision = engine.beforeTool(sessionID, tool, output?.args ?? {});
      if (decision.action === 'deny' && decision.message) {
        // OpenCode blocks tool execution when a plugin throws from
        // tool.execute.before; the message is returned to the model.
        throw new Error(decision.message);
      }
      if (decision.action === 'warn' && decision.message) {
        pendingWarnings.set(`${sessionID}\u0000${input?.callID ?? ''}`, decision.message);
      }
    },

    async 'tool.execute.after'(input, output) {
      try {
        const sessionID = input?.sessionID ?? 'default';
        const key = `${sessionID}\u0000${input?.callID ?? ''}`;
        const warning = pendingWarnings.get(key);
        if (warning) {
          pendingWarnings.delete(key);
          if (output && typeof output.output === 'string') {
            output.output = `${output.output}\n\n[trace-mcp guard] ${warning}`;
          }
        }
        engine.afterTool(
          sessionID,
          input?.tool ?? '',
          input?.args ?? {},
          typeof output?.output === 'string' ? output.output : '',
        );
      } catch {
        /* post-hook is best-effort */
      }
    },

    async 'experimental.chat.system.transform'(input, output) {
      try {
        const sessionID = input?.sessionID;
        if (!sessionID || !output) return;
        const hints = engine.systemHints(sessionID);
        if (hints.length > 0) {
          output.system = [...(output.system ?? []), ...hints];
        }
      } catch {
        /* never break prompt construction */
      }
    },

    async 'experimental.session.compacting'(input, output) {
      try {
        const sessionID = input?.sessionID ?? 'default';
        const context = engine.compactionContext(sessionID);
        if (context.length > 0 && output) {
          output.context = [...(output.context ?? []), ...context];
        }
      } catch {
        /* never break compaction */
      }
    },

    async event({ event }) {
      try {
        if (!event?.type) return;
        if (event.type === 'session.deleted') {
          const id = sessionIDFromEvent(event);
          if (id) engine.cleanupSession(id);
        } else if (event.type === 'session.compacted') {
          const id = sessionIDFromEvent(event);
          if (id && engine.options.compactionGuidance !== false) {
            engine.guard.queueGuidance(
              id,
              '[trace-mcp] Session was compacted. Recover context with trace_get_task_context (task: current task, mode: "pack") first; send code changes via trace_verify_patch; trace_get_project_map only if needed.',
            );
          }
        }
      } catch {
        /* event side effects are best-effort */
      }
    },

    async dispose() {
      pendingWarnings.clear();
    },
  };
}

export default async function traceMcpPluginV1(
  input?: OpenCodePluginInput,
  options?: TraceMcpPluginOptions,
): Promise<OpenCodeHooks> {
  return createTraceMcpPlugin(input ?? {}, options ?? {});
}

export { createEngineImpl as createEngine };
export type { TraceMcpPluginOptions };
