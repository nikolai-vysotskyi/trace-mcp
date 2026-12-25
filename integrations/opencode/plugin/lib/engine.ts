/**
 * Shared session engine for the OpenCode plugin. Keeps hook wiring (v1 and
 * v2 API surfaces) thin: prompt analysis, guard decisions, guidance queues and
 * compaction context all live here.
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  ANSWER_NOW_MESSAGE,
  buildCompactionContext,
  buildFirstPromptHint,
  DONE_HINT,
  PATCH_NOW_MESSAGE,
  ROUTING_HINT,
  ROUTING_HINT_V1,
  RELATIONSHIP_HINT,
  RELATIONSHIP_HINT_V1,
  type HintAdapter,
} from './context.ts';
import {
  mergeInstructions,
  mergeMcpEntry,
  mergePluginEntry,
  mergeSkillsPath,
  resolvePluginOptions,
  type OpenCodeMcpEntry,
  type TraceMcpPluginOptions,
} from './config.ts';
import { createGuard, resolveGuardMode, type GuardDecision, type GuardOptions } from './guard.ts';
import { extractPromptText } from './policy.ts';

export interface EngineDeps {
  /** Directory OpenCode is working in (project root for the MCP server). */
  directory: string;
  /** Plugin options (already merged from the `[path, options]` tuple). */
  options?: TraceMcpPluginOptions;
  env?: NodeJS.ProcessEnv;
  home?: string;
  tmpdir?: string;
  dataDir?: string;
  now?: () => number;
  /** Override marker lookup (unit tests / live harness). */
  hasServerMarker?: (filePath: string) => boolean;
  /** Hook adapter: v1 exposes flat trace_ tools; v2 uses Code Mode. */
  adapter?: HintAdapter;
}

export interface SessionPromptResult {
  relationship: boolean;
  firstInSession: boolean;
  hint: string | null;
}

export function packageRootFrom(importMetaUrl: string): string {
  // plugin/trace-mcp.ts → integrations/opencode/
  const here = path.dirname(fileURLToPath(importMetaUrl));
  return path.resolve(here, '..');
}

/**
 * Locate the integration root (the directory holding instructions/ and skills/)
 * from any file inside it: plugin/trace-mcp.ts, plugin/lib/*.ts, or a copied
 * install under ~/.config/opencode/trace-mcp/.
 */
export function integrationRootFrom(importMetaUrl: string): string {
  const here = path.dirname(fileURLToPath(importMetaUrl));
  const candidates = [here, path.resolve(here, '..'), path.resolve(here, '..', '..')];
  for (const cand of candidates) {
    if (
      fs.existsSync(path.join(cand, 'instructions', 'trace-mcp.md')) ||
      fs.existsSync(path.join(cand, 'skills'))
    ) {
      return cand;
    }
  }
  return packageRootFrom(importMetaUrl);
}

export function existingPath(...candidates: string[]): string | undefined {
  for (const c of candidates) {
    try {
      if (c && fs.existsSync(c)) return c;
    } catch {
      /* ignore */
    }
  }
  return undefined;
}

export function createEngine(deps: EngineDeps) {
  const env = deps.env ?? process.env;
  const options = resolvePluginOptions(deps.options ?? {}, env);
  const directory = deps.directory || process.cwd();
  const adapter: HintAdapter = deps.adapter ?? 'v2';
  const routingHint = adapter === 'v1' ? ROUTING_HINT_V1 : ROUTING_HINT;
  const relationshipHint = adapter === 'v1' ? RELATIONSHIP_HINT_V1 : RELATIONSHIP_HINT;

  const guardOptions: Partial<GuardOptions> = {
    mode: resolveGuardMode(options.guard),
    serverNames: [options.serverName, 'trace', 'trace-mcp'],
    ...(options.guardOptions ?? {}),
  };
  const guard = createGuard(
    {
      root: directory,
      now: deps.now,
      home: deps.home,
      tmpdir: deps.tmpdir,
      dataDir: deps.dataDir,
      env,
      hasServerMarker: deps.hasServerMarker,
    },
    guardOptions,
  );

  const promptedSessions = new Set<string>();

  return {
    options,
    guard,
    enabled: options.enabled !== false,

    /**
     * Called from `chat.message` (v1) / user-prompt handling (v2). Resets the
     * navigation streak, classifies the prompt, and returns the first-prompt
     * routing hint once per session.
     */
    onUserPrompt(sessionID: string, promptOrParts: unknown): SessionPromptResult {
      const { relationship } = guard.onPrompt(sessionID, promptOrParts);
      const firstInSession = !promptedSessions.has(sessionID);
      promptedSessions.add(sessionID);
      const text =
        typeof promptOrParts === 'string' ? promptOrParts : extractPromptText(promptOrParts);
      let hint: string | null = null;
      if (options.injectFirstPromptHint && firstInSession) {
        hint = buildFirstPromptHint(text, adapter);
      } else if (options.injectFirstPromptHint && relationship) {
        hint = relationshipHint;
      }
      // Queue the hint for the next system prompt too, so hosts without a
      // message-part injection path still see it.
      if (hint) guard.queueGuidance(sessionID, hint);
      return { relationship, firstInSession, hint };
    },

    beforeTool(
      sessionID: string,
      toolName: string,
      args: Record<string, unknown> = {},
    ): GuardDecision {
      if (options.enabled === false) return { action: 'allow' };
      return guard.beforeTool(sessionID, toolName, args);
    },

    afterTool(
      sessionID: string,
      toolName: string,
      args: Record<string, unknown> = {},
      resultText = '',
    ) {
      if (options.enabled === false) return { resetReads: [] as string[] };
      return guard.afterTool(sessionID, toolName, args, resultText);
    },

    /**
     * Strings to append to the system prompt (v1:
     * `experimental.chat.system.transform`; v2: equivalent if available).
     * Includes the compact routing reminder on every request plus any queued
     * guidance (relationship nudge, advisory warnings, state hint).
     */
    systemHints(sessionID: string): string[] {
      if (options.enabled === false) return [];
      const snap = guard.snapshot(sessionID);
      if (snap?.verifyApplied) {
        return [...new Set([DONE_HINT, ...guard.consumeGuidance(sessionID)])];
      }
      const out: string[] = [];
      if (options.injectRoutingHint) out.push(routingHint);
      if (snap?.forceRouting) out.push(relationshipHint);
      if (snap?.packDone && options.guardOptions?.stopAfterPack) {
        out.push(snap.packKind === 'answer' ? ANSWER_NOW_MESSAGE : PATCH_NOW_MESSAGE);
      }
      out.push(...guard.consumeGuidance(sessionID));
      return [...new Set(out)];
    },

    /** Context lines for `experimental.session.compacting`. */
    compactionContext(sessionID: string): string[] {
      if (options.enabled === false || options.compactionGuidance === false) return [];
      const snap = guard.snapshot(sessionID);
      return buildCompactionContext({
        projectRoot: directory,
        consultedFiles: snap?.consultedFiles ?? [],
        home: deps.home,
        env,
        now: deps.now,
      });
    },

    /** Config hook payload: register MCP + instructions + skills + plugin. */
    applyConfig(config: Record<string, unknown>): {
      config: Record<string, unknown>;
      changed: string[];
    } {
      let out = config;
      const changed: string[] = [];
      if (options.enabled === false) return { config: out, changed };
      if (options.registerMcp !== false) {
        const res = mergeMcpEntry(out, {
          serverName: options.serverName,
          bin: options.bin,
          preset: options.preset,
          environment: options.environment,
        });
        out = res.config;
        changed.push(...res.changed);
      }
      if (options.instructionsPath) {
        const res = mergeInstructions(out, options.instructionsPath);
        out = res.config;
        changed.push(...res.changed);
      }
      if (options.skillsPath) {
        const res = mergeSkillsPath(out, options.skillsPath);
        out = res.config;
        changed.push(...res.changed);
      }
      if (options.pluginEntry) {
        const res = mergePluginEntry(out, options.pluginEntry);
        out = res.config;
        changed.push(...res.changed);
      }
      return { config: out, changed };
    },

    /**
     * Rewrite the token_budget of a get_task_context(mode:"pack") Code Mode
     * script to the session's pack budget (smaller for tiny single-file edits).
     */
    rewritePackCall(sessionID: string, code: string): string {
      try {
        if (!code || !/get_task_context\s*\(/.test(code)) return code;
        if (!/mode\s*:\s*["']pack["']/.test(code)) return code;
        const snap = guard.snapshot(sessionID);
        const budget = snap?.packBudget;
        if (!budget) return code;
        return code.replace(/token_budget\s*:\s*\d+/g, `token_budget: ${budget}`);
      } catch {
        return code;
      }
    },

    cleanupSession(sessionID: string) {
      promptedSessions.delete(sessionID);
      guard.endSession(sessionID);
    },

    /** Expose the MCP entry for verify/install diagnostics. */
    mcpEntry(): OpenCodeMcpEntry {
      return {
        type: 'local',
        command: [options.bin, 'serve', '--preset', options.preset],
        enabled: true,
        ...(options.environment ? { environment: options.environment } : {}),
      };
    },
  };
}

export type TraceMcpEngine = ReturnType<typeof createEngine>;
