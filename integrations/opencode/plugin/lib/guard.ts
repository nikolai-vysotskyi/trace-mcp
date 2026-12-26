/**
 * Stateful navigation guard for the trace-mcp OpenCode plugin.
 *
 * Ports the core of `hooks/trace-mcp-guard.sh` (v0.20) into the plugin hook
 * lifecycle without spawning a shell per tool call:
 *
 *   - hard first-action routing (default navigationMin=1; raise for a streak)
 *   - relationship-question bypass of the gate (prompt analysis)
 *   - per-file consultation: session cache + server-owned marker files
 *   - `.env` protection (always routed to `get_env_vars`)
 *   - native source writes routed to `verify_patch`; shell writes classified
 *   - STOP after `verify_patch` returns ok:true + applied:true
 *   - repeat-read limit on unchanged files
 *   - auto-degrade after repeated denials with zero consultations
 *   - one-shot state hint after 30 navigation calls
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DONE_HINT, PACK_STOP_MESSAGE } from './context.ts';
import {
  bareTraceToolName,
  canonicalMarkerKey,
  classifyBash,
  extractCodeModeTraceCalls,
  extractConsultedFiles,
  extractPromptText,
  isCodePath,
  isCodeWritePath,
  isExploratoryShell,
  isNonCodePath,
  isSensitiveEnvPath,
  looksLikeEditTask,
  looksLikeRelationshipQuestion,
  matchTraceTool,
  mentionsSensitiveEnv,
  normalizeToolName,
  toProjectRelative,
  type BashViolation,
} from './policy.ts';

export type GuardMode = 'strict' | 'advisory' | 'off';

export interface GuardOptions {
  mode: GuardMode;
  /** Navigation attempts allowed before the guard routes a call. */
  navigationMin: number;
  navigationWindowMs: number;
  /** Denials with zero consultations before auto-degrade trips. */
  autoDegradeDenies: number;
  autoDegradeWindowMs: number;
  autoDegradeDurationMs: number;
  repeatReadLimit: number;
  /** Emit the trace_state_* hint after this many native navigation calls. */
  stateHintTurns: number;
  /**
   * After get_task_context(mode:"pack") succeeds, stop every tool call except
   * verify_patch (edit tasks) or every tool call (comprehension tasks).
   */
  stopAfterPack: boolean;
  /** Allow native `read` with offset/limit on source code (legacy leak). */
  allowTargetedReads: boolean;
  /** Pack token budget for comprehension / multi-file edit tasks. */
  packBudgetLarge: number;
  /** Pack token budget for small single-file edits. */
  packBudgetSmall: number;
  serverNames: string[];
}

export const DEFAULT_GUARD_OPTIONS: GuardOptions = {
  mode: 'strict',
  // Hard routing: the first native code action must wait for get_task_context.
  navigationMin: 1,
  navigationWindowMs: 300_000,
  autoDegradeDenies: 5,
  autoDegradeWindowMs: 300_000,
  autoDegradeDurationMs: 300_000,
  repeatReadLimit: 3,
  stateHintTurns: 30,
  stopAfterPack: false,
  allowTargetedReads: true,
  packBudgetLarge: 8000,
  packBudgetSmall: 4000,
  serverNames: ['trace-mcp', 'trace'],
};

const NATIVE_NAVIGATION_TOOLS = new Set([
  'read',
  'read_file',
  'grep',
  'glob',
  'list',
  'ls',
  'bash',
  'shell',
]);

const NATIVE_MUTATION_TOOLS = new Set([
  'write',
  'write_file',
  'edit',
  'edit_file',
  'multiedit',
  'multi-edit',
  'patch',
  'apply_patch',
]);

/** Patch-style mutation tools whose targets may only exist inside a diff/text. */
const PATCH_MUTATION_TOOLS = new Set(['patch', 'apply_patch', 'multiedit', 'multi-edit']);

/** Tools blocked once verify_patch has applied: the task is done. */
const POST_APPLY_BLOCKED_TOOLS = new Set([
  ...NATIVE_NAVIGATION_TOOLS,
  ...NATIVE_MUTATION_TOOLS,
  'task',
  'agent',
  'webfetch',
  'websearch',
]);

export interface GuardDeps {
  now?: () => number;
  /** Project root the MCP server indexes (OpenCode `directory`). */
  root: string;
  /** Override the server-marker lookup (tests). */
  hasServerMarker?: (filePath: string) => boolean;
  dataDir?: string;
  home?: string;
  tmpdir?: string;
  env?: NodeJS.ProcessEnv;
}

export interface GuardDecision {
  action: 'allow' | 'deny' | 'warn';
  category?:
    | 'env'
    | 'read'
    | 'grep'
    | 'glob'
    | 'list'
    | 'bash'
    | 'edit'
    | 'post-apply'
    | 'repeat-read'
    | 'auto-degrade'
    | 'state-hint';
  message?: string;
  /** Set when the call itself was a trace-mcp tool (consultation). */
  traceTool?: string;
  /** True when a trace tool call was matched (convenience). */
  consultation?: boolean;
}

interface ReadRecord {
  count: number;
  mtimeMs: number;
}

interface SessionState {
  navAttempts: number[];
  forceRouting: boolean;
  consultedAt: number | null;
  consultedFiles: Set<string>;
  /** True after a get_task_context(mode:"pack") call: the pack covers its files. */
  packActive: boolean;
  /** True once a pack call successfully returned a packId. */
  packDone: boolean;
  /** What the next response must be after the pack: a patch or the answer. */
  packKind: 'none' | 'answer' | 'patch';
  /** True when the user prompt asks for a source edit (pack -> verify_patch). */
  editIntent: boolean;
  /** Token budget the next pack call should use (small edits get a smaller pack). */
  packBudget: number;
  /** True between invoking a pack call and its result. */
  pendingPack: boolean;
  /** True after verify_patch returned ok:true + applied:true: the task is done. */
  verifyApplied: boolean;
  deniedAt: number[];
  mutationDenies: number[];
  autoDegradeUntil: number;
  readCounts: Map<string, ReadRecord>;
  guardedCalls: number;
  stateHintEmitted: boolean;
  pendingGuidance: string[];
}

function freshSession(): SessionState {
  return {
    navAttempts: [],
    forceRouting: false,
    consultedAt: null,
    consultedFiles: new Set(),
    packActive: false,
    packDone: false,
    packKind: 'none',
    editIntent: false,
    packBudget: 0,
    pendingPack: false,
    verifyApplied: false,
    deniedAt: [],
    mutationDenies: [],
    autoDegradeUntil: 0,
    readCounts: new Map(),
    guardedCalls: 0,
    stateHintEmitted: false,
    pendingGuidance: [],
  };
}

function sha256(input: string): string {
  return crypto.createHash('sha256').update(input).digest('hex');
}

export function projectHash(root: string): string {
  return sha256(path.resolve(root)).slice(0, 12);
}

export interface MarkerLookupOptions {
  root: string;
  env?: NodeJS.ProcessEnv;
  home?: string;
  tmpdir?: string;
  dataDir?: string;
}

/**
 * Check whether the trace-mcp server wrote a consultation marker for
 * `filePath` under `root` (mirrors src/server/consultation-markers.ts).
 */
export function hasServerConsultationMarker(
  filePath: string,
  opts: MarkerLookupOptions & { now?: () => number },
): boolean {
  try {
    const env = opts.env ?? process.env;
    const home = opts.home ?? env.HOME ?? os.homedir();
    const tmp = opts.tmpdir ?? env.TMPDIR ?? os.tmpdir();
    const root = path.resolve(opts.root);
    const key = canonicalMarkerKey(filePath, root);
    const fileHash = sha256(key);
    const project = projectHash(root);

    const override = opts.dataDir || env.TRACE_MCP_DATA_DIR || env.TRACE_MCP_HOME || env.TRACE_HOME;
    const dataHomes = new Set<string>();
    if (override) {
      dataHomes.add(path.resolve(override.replace(/^~(?=$|\/)/, home)));
    } else {
      dataHomes.add(path.join(home, '.trace'));
      dataHomes.add(path.join(home, '.trace-mcp'));
    }
    dataHomes.add(path.join(home, '.trace-mcp'));

    const dirs: string[] = [];
    for (const dataHome of dataHomes) {
      dirs.push(path.join(dataHome, 'status', `trace-mcp-consulted-${project}`));
    }
    dirs.push(path.join(tmp, `trace-mcp-consulted-${project}`));

    for (const dir of dirs) {
      try {
        if (fs.existsSync(path.join(dir, fileHash))) return true;
      } catch {
        /* ignore */
      }
    }
  } catch {
    /* marker checks are best-effort and never block the guard */
  }
  return false;
}

function fileMtime(filePath: string): number {
  try {
    return fs.statSync(filePath).mtimeMs;
  } catch {
    return 0;
  }
}

function argString(args: Record<string, unknown>, ...keys: string[]): string | undefined {
  for (const key of keys) {
    const v = args[key];
    if (typeof v === 'string' && v.length > 0) return v;
  }
  return undefined;
}

/** File paths named in a unified diff, OpenCode patchText or apply_patch payload. */
function pathsFromPatchText(text: string): string[] {
  const out: string[] = [];
  const add = (raw: string | undefined) => {
    if (!raw) return;
    const p = raw
      .trim()
      .replace(/^["']|["']$/g, '')
      .replace(/^[ab]\//, '')
      .split('\t')[0]
      .trim();
    if (!p || p === '/dev/null') return;
    out.push(p);
  };
  for (const line of String(text ?? '').split(/\r?\n/)) {
    const applyPatch = /^\*\*\* (?:Update|Add|Delete) File:\s*(.+)$/.exec(line);
    if (applyPatch) {
      add(applyPatch[1]);
      continue;
    }
    const unified = /^(?:\+\+\+|---)\s+(.+)$/.exec(line);
    if (unified) {
      add(unified[1]);
      continue;
    }
    const gitDiff = /^diff --git a\/.+ b\/(.+)$/.exec(line);
    if (gitDiff) {
      add(gitDiff[1]);
      continue;
    }
  }
  return [...new Set(out)];
}

/** File paths touched by a native write/edit/multiedit/patch call. */
function mutationPaths(args: Record<string, unknown>): string[] {
  const out: string[] = [];
  const add = (v: unknown) => {
    if (typeof v === 'string' && v.trim()) out.push(v);
  };
  const addText = (v: unknown) => {
    if (typeof v === 'string' && v.trim()) {
      for (const p of pathsFromPatchText(v)) out.push(p);
    }
  };
  add(argString(args, 'filePath', 'file_path', 'path', 'file'));
  addText(argString(args, 'patchText', 'patch_text', 'diff', 'input', 'patch'));

  const patch = args.patch;
  if (patch && typeof patch === 'object' && !Array.isArray(patch)) {
    const p = patch as Record<string, unknown>;
    add(argString(p, 'filePath', 'file_path', 'path', 'file'));
    addText(argString(p, 'patchText', 'patch_text', 'text', 'diff', 'input'));
    const files = p.files;
    if (Array.isArray(files)) {
      for (const entry of files) add(entry);
    } else if (files && typeof files === 'object') {
      for (const key of Object.keys(files as Record<string, unknown>)) add(key);
    }
    const edits = p.edits;
    if (Array.isArray(edits)) {
      for (const entry of edits) {
        if (entry && typeof entry === 'object') {
          add(argString(entry as Record<string, unknown>, 'filePath', 'file_path', 'path', 'file'));
        }
      }
    }
  }

  for (const key of ['edits', 'files']) {
    const list = args[key];
    if (Array.isArray(list)) {
      for (const entry of list) {
        if (entry && typeof entry === 'object') {
          add(argString(entry as Record<string, unknown>, 'filePath', 'file_path', 'path', 'file'));
          addText((entry as Record<string, unknown>).patchText);
        }
      }
    } else if (list && typeof list === 'object' && key === 'files') {
      for (const k of Object.keys(list as Record<string, unknown>)) add(k);
    }
  }
  if (Array.isArray(args.file_paths)) for (const p of args.file_paths) add(p);
  return [...new Set(out)];
}

function verifyPatchSucceeded(
  toolName: string,
  args: Record<string, unknown>,
  resultText: string | undefined,
  serverNames: string[],
): boolean {
  const text = String(resultText ?? '');
  if (!text) return false;
  if (!/["']?ok["']?\s*:\s*true\b/.test(text)) return false;
  if (!/["']?applied["']?\s*:\s*true\b/.test(text)) return false;
  const norm = normalizeToolName(toolName);
  if (matchTraceTool(norm, serverNames).bare === 'verify_patch') return true;
  if (norm === 'execute') {
    const code = argString(args ?? {}, 'code') ?? '';
    if (!code) return false;
    const calls = extractCodeModeTraceCalls(code, serverNames);
    if (calls.some((c) => c.tool === 'verify_patch')) return true;
    return /verify_patch\s*\(/.test(code);
  }
  return false;
}

function hasTargetedRead(args: Record<string, unknown>): boolean {
  for (const key of ['offset', 'limit', 'startLine', 'endLine', 'lineStart', 'lineEnd']) {
    const v = args[key];
    if (typeof v === 'number' && Number.isFinite(v)) return true;
    if (typeof v === 'string' && v.trim() !== '' && Number.isFinite(Number(v))) return true;
  }
  return false;
}

function isOutOfRepo(filePath: string, root: string): boolean {
  if (!path.isAbsolute(filePath)) return false;
  const rel = path.relative(root, filePath);
  return rel.startsWith('..') || path.isAbsolute(rel);
}

const EXCLUDED_PATH_RE = /(^|\/)(node_modules|vendor|dist|build|\.git|target|out|coverage)(\/|$)/;
const SOURCE_DIR_RE =
  /(^|\/)(src|lib|app|apps|pkg|packages|server|client|internal|modules|services|pipelines|cmd|tests?|specs?|features?|routes|config|database|resources|templates|migrations|bootstrap|public|traits|entities|domain|infra)(\/|$)/i;

export function createGuard(deps: GuardDeps, optionOverrides: Partial<GuardOptions> = {}) {
  const options: GuardOptions = { ...DEFAULT_GUARD_OPTIONS, ...optionOverrides };
  const now = deps.now ?? (() => Date.now());
  const root = path.resolve(deps.root || process.cwd());
  const sessions = new Map<string, SessionState>();

  const get = (sessionID: string): SessionState => {
    let s = sessions.get(sessionID);
    if (!s) {
      s = freshSession();
      sessions.set(sessionID, s);
    }
    return s;
  };

  const hasMarker = (filePath: string): boolean => {
    if (deps.hasServerMarker) return deps.hasServerMarker(filePath);
    return hasServerConsultationMarker(filePath, {
      root,
      dataDir: deps.dataDir,
      home: deps.home,
      tmpdir: deps.tmpdir,
      env: deps.env,
    });
  };

  const consultedFile = (s: SessionState, filePath: string): boolean => {
    if (s.consultedFiles.has(filePath)) return true;
    const rel = canonicalMarkerKey(filePath, root);
    for (const f of s.consultedFiles) {
      if (canonicalMarkerKey(f, root) === rel) return true;
    }
    return hasMarker(filePath);
  };

  const pruneAttempts = (s: SessionState, t: number) => {
    const cutoff = t - options.navigationWindowMs;
    while (s.navAttempts.length > 0 && s.navAttempts[0] < cutoff) s.navAttempts.shift();
  };

  const pruneDenials = (s: SessionState, t: number) => {
    const cutoff = t - options.autoDegradeWindowMs;
    while (s.deniedAt.length > 0 && s.deniedAt[0] < cutoff) s.deniedAt.shift();
  };

  const inAutoDegrade = (s: SessionState, t: number): boolean => {
    if (s.autoDegradeUntil > t) return true;
    if (s.autoDegradeUntil !== 0 && s.autoDegradeUntil <= t) s.autoDegradeUntil = 0;
    return false;
  };

  const belowStreakGate = (s: SessionState): boolean => {
    if (s.forceRouting) return false;
    if (options.navigationMin <= 1) return false;
    return s.navAttempts.length < options.navigationMin;
  };

  /**
   * Record a navigation attempt; returns whether the streak gate is armed
   * (i.e. the caller should intervene). Mirrors nav_hit: with the default
   * navigationMin=3 the first two attempts pass and the third is routed;
   * min<=1 or a relationship prompt routes from the first call.
   */
  const noteNavigation = (s: SessionState, t: number): boolean => {
    if (s.forceRouting) return true;
    if (options.navigationMin <= 1) return true;
    pruneAttempts(s, t);
    s.navAttempts.push(t);
    return !belowStreakGate(s);
  };

  const noteGuardedCall = (s: SessionState) => {
    s.guardedCalls += 1;
    if (!s.stateHintEmitted && s.guardedCalls >= options.stateHintTurns) {
      s.stateHintEmitted = true;
      s.pendingGuidance.push(
        `[trace-mcp] This session has passed ${s.guardedCalls} navigation calls (or tool steps). ` +
          'Past ~30 turns the ReAct transcript is the dominant prompt cost; carrying a compact state block instead measured 67% lower billed prompt tokens on real sessions of this length. ' +
          'To switch: load_tools({ tools: ["trace_state_init", "trace_state_patch", "trace_state_get", "trace_state_add_dead_end"] }), then trace_state_init with the goal and plan steps, and patch it per step instead of restating progress. Ignore this if the task is nearly done.',
      );
    }
  };

  const decide = (
    s: SessionState,
    category: NonNullable<GuardDecision['category']>,
    message: string,
    guidance: string,
    opts: { force?: boolean } = {},
  ): GuardDecision => {
    const t = now();
    if (options.mode === 'off') return { action: 'allow' };
    if (options.mode === 'advisory') {
      s.pendingGuidance.push(`[trace-mcp] ${message}\n${guidance}`);
      return { action: 'warn', category, message: `${message}\n${guidance}` };
    }
    // Strict mode. Security rules (.env) always block and never auto-degrade.
    if (opts.force) {
      return { action: 'deny', category, message: `${message}\n${guidance}` };
    }
    // Auto-degrade check before denying.
    pruneDenials(s, t);
    s.deniedAt.push(t);
    if (s.deniedAt.length > options.autoDegradeDenies && !anyRecentConsultation(s, t)) {
      s.autoDegradeUntil = t + options.autoDegradeDurationMs;
      s.deniedAt = [];
      return {
        action: 'allow',
        category: 'auto-degrade',
        message:
          `[trace-mcp guard] Auto-degraded after ${options.autoDegradeDenies} denies with no trace-mcp consultation; allowing native tools for ${Math.round(options.autoDegradeDurationMs / 60000)}min. ` +
          'If trace-mcp is unreachable, check the MCP server in OpenCode. The guard re-arms after the next trace tool call.',
      };
    }
    return { action: 'deny', category, message: `${message}\n${guidance}` };
  };

  const anyRecentConsultation = (s: SessionState, t: number): boolean => {
    if (s.consultedAt === null) return false;
    return t - s.consultedAt <= options.autoDegradeWindowMs;
  };

  // Narrow alias kept so future per-session overrides can be added cleanly.
  type SessionInternal = SessionState;

  const isPackContextCall = (tool: string, args: Record<string, unknown>, depth = 0): boolean => {
    const bare = bareTraceToolName(tool);
    if (bare === 'get_task_context') {
      const mode = args?.mode;
      return typeof mode === 'string' && mode.trim().toLowerCase() === 'pack';
    }
    if (bare === 'batch' && depth < 5 && Array.isArray(args?.calls)) {
      for (const entry of args.calls) {
        if (!entry || typeof entry !== 'object') continue;
        const call = entry as Record<string, unknown>;
        const nestedTool =
          typeof call.tool === 'string'
            ? call.tool
            : typeof call.name === 'string'
              ? call.name
              : '';
        if (!nestedTool) continue;
        const nestedArgs =
          call.args && typeof call.args === 'object' && !Array.isArray(call.args)
            ? (call.args as Record<string, unknown>)
            : {};
        if (isPackContextCall(nestedTool, nestedArgs, depth + 1)) return true;
      }
    }
    return false;
  };

  const noteTraceConsultation = (
    s: SessionState,
    tool: string,
    args: Record<string, unknown>,
    t: number,
  ) => {
    s.consultedAt = t;
    s.deniedAt = [];
    // A trace tool call re-arms the guard after auto-degrade.
    s.autoDegradeUntil = 0;
    if (isPackContextCall(tool, args)) {
      s.packActive = true;
      s.pendingPack = true;
    }
    for (const f of extractConsultedFiles(tool, args ?? {})) {
      s.consultedFiles.add(f);
    }
  };

  return {
    options,
    root,

    onPrompt(sessionID: string, promptOrParts: unknown): { relationship: boolean } {
      const s = get(sessionID);
      const text =
        typeof promptOrParts === 'string' ? promptOrParts : extractPromptText(promptOrParts);
      s.navAttempts = [];
      s.packActive = false;
      s.packDone = false;
      s.packKind = 'none';
      s.pendingPack = false;
      s.editIntent = looksLikeEditTask(text);
      // Soft choice only: default to the large budget on unclear prompts, and
      // use the small budget only for a clear single-file edit that does not
      // mention tests/features.
      const smallEdit = s.editIntent && !/(тест|test|feature|специф)/i.test(text);
      s.packBudget = smallEdit ? options.packBudgetSmall : options.packBudgetLarge;
      s.verifyApplied = false;
      s.mutationDenies = [];
      s.forceRouting = looksLikeRelationshipQuestion(text);
      if (s.forceRouting) {
        s.pendingGuidance.push(
          '[trace-mcp] Relationship question detected — route directly through trace tools: ' +
            'find_usages / get_call_graph / get_change_impact / get_tests_for instead of reading or grepping files. ' +
            'For context start with `get_task_context` (task: user prompt, mode: "pack"); answer from it without editing files.',
        );
      }
      return { relationship: s.forceRouting };
    },

    beforeTool(
      sessionID: string,
      toolName: string,
      args: Record<string, unknown> = {},
    ): GuardDecision {
      const s = get(sessionID);
      const t = now();
      const norm = normalizeToolName(toolName);

      const doneDeny = (): GuardDecision => decide(s, 'post-apply', DONE_HINT, '', { force: true });

      // Post-pack stop, independent of edit-intent classification: after a
      // pack is delivered the only allowed tool call is verify_patch; any
      // other call is blocked, and a final answer needs no tool call.
      if (options.mode !== 'off' && options.stopAfterPack && (s.packDone || s.verifyApplied)) {
        const code = argString(args && typeof args === 'object' ? args : {}, 'code') ?? '';
        const traceMatch = matchTraceTool(norm, options.serverNames);
        const isVerify =
          traceMatch.bare === 'verify_patch' ||
          (norm === 'execute' &&
            (extractCodeModeTraceCalls(code, options.serverNames).some(
              (c) => c.tool === 'verify_patch',
            ) ||
              /verify_patch\s*\(/.test(code)));
        if (s.verifyApplied) {
          if (!isVerify) return doneDeny();
        } else if (!isVerify) {
          // Classification does not gate follow-ups: for both comprehension
          // and edit sessions only verify_patch is allowed (or the model
          // answers with no tool call). Use decide() so advisory stays
          // non-blocking and strict denials count toward auto-degrade.
          return decide(s, 'post-apply', PACK_STOP_MESSAGE, '');
        }
      }

      const trace = matchTraceTool(norm, options.serverNames);
      if (trace.matched) {
        // After a passing apply only a corrective verify_patch is allowed:
        // if the applied content was wrong (e.g. a probe patch), the agent can
        // re-apply the real change instead of getting stuck with stubs.
        if (options.mode !== 'off' && s.verifyApplied && (trace.bare ?? norm) !== 'verify_patch') {
          return doneDeny();
        }
        noteTraceConsultation(s, trace.bare ?? norm, args ?? {}, t);
        return {
          action: 'allow',
          traceTool: trace.bare ?? norm,
          consultation: true,
        };
      }

      // Code Mode wraps trace calls in the host `execute` tool. Record them
      // from the script as well; OpenCode 2.x also emits nested tool events
      // for each call, which the branch above already counts.
      if (norm === 'execute') {
        const code = argString(args ?? {}, 'code');
        const calls = code ? extractCodeModeTraceCalls(code, options.serverNames) : [];
        if (options.mode !== 'off' && s.verifyApplied) {
          const corrective =
            calls.some((call) => call.tool === 'verify_patch') ||
            /verify_patch\s*\(/.test(code ?? '');
          if (!corrective) return doneDeny();
        }
        if (calls.length > 0) {
          for (const call of calls) {
            noteTraceConsultation(s, call.tool, call.args, t);
          }
          return {
            action: 'allow',
            traceTool: calls[0].tool,
            consultation: true,
          };
        }
        return { action: 'allow' };
      }

      if (options.mode === 'off') return { action: 'allow' };

      if (s.verifyApplied && POST_APPLY_BLOCKED_TOOLS.has(norm)) {
        return doneDeny();
      }

      const safeArgs = args && typeof args === 'object' ? args : {};

      // Native write/edit before the one-shot pack: require get_task_context,
      // and once a pack is active require verify_patch instead of file edits.
      if (NATIVE_MUTATION_TOOLS.has(norm)) return handleMutation(s, t, safeArgs, norm);

      if (!NATIVE_NAVIGATION_TOOLS.has(norm)) return { action: 'allow' };

      if (norm === 'read' || norm === 'read_file') {
        return handleRead(s, t, safeArgs);
      }
      if (norm === 'grep') return handleGrep(s, t, safeArgs);
      if (norm === 'glob') return handleGlob(s, t, safeArgs);
      if (norm === 'list' || norm === 'ls') return handleList(s, t, safeArgs);
      return handleBash(s, t, safeArgs);
    },

    afterTool(
      sessionID: string,
      toolName: string,
      args: Record<string, unknown> = {},
      resultText = '',
    ): { resetReads: string[]; note?: string } {
      const s = get(sessionID);
      const norm = normalizeToolName(toolName);
      const resetReads: string[] = [];
      if (
        norm === 'edit' ||
        norm === 'edit_file' ||
        norm === 'write' ||
        norm === 'write_file' ||
        norm === 'multiedit' ||
        norm === 'multi-edit' ||
        norm === 'patch' ||
        norm === 'apply_patch'
      ) {
        const safeArgs = args && typeof args === 'object' ? args : {};
        const files = [
          argString(safeArgs, 'filePath', 'file_path', 'path'),
          ...(Array.isArray(safeArgs.edits)
            ? safeArgs.edits.map((e) =>
                e && typeof e === 'object'
                  ? argString(e as Record<string, unknown>, 'filePath', 'file_path', 'path')
                  : undefined,
              )
            : []),
        ].filter((f): f is string => !!f);
        for (const f of files) {
          s.readCounts.delete(f);
          resetReads.push(f);
        }
      }
      let note: string | undefined;
      const code = argString(args && typeof args === 'object' ? args : {}, 'code') ?? '';
      const packCall =
        s.pendingPack ||
        isPackContextCall(norm, args ?? {}) ||
        (norm === 'execute' &&
          (extractCodeModeTraceCalls(code, options.serverNames).some(
            (c) => c.tool === 'get_task_context' && isPackContextCall(c.tool, c.args),
          ) ||
            (/get_task_context\s*\(/.test(code) && /mode\s*:\s*["']pack["']/.test(code))));
      if (packCall) {
        s.pendingPack = false;
        const ok = /["']?packId["']?\s*:\s*["'][0-9a-f]{8,}["']/.test(String(resultText ?? ''));
        if (ok) {
          const first = !s.packDone;
          if (first) {
            s.packDone = true;
            s.packKind = s.editIntent ? 'patch' : 'answer';
          }
          // Return the unified stop note on BOTH the nested trace event and
          // the outer execute event, so the model-visible tool result carries
          // it. The note never depends on edit-intent classification and is
          // not also queued as guidance: systemHints injects it once from the
          // packDone snapshot.
          if (options.mode !== 'off' && options.stopAfterPack) {
            note = PACK_STOP_MESSAGE;
          }
        }
      }
      if (
        options.mode !== 'off' &&
        !s.verifyApplied &&
        verifyPatchSucceeded(toolName, args ?? {}, resultText, options.serverNames)
      ) {
        s.verifyApplied = true;
        s.packActive = true;
        s.pendingGuidance.push(DONE_HINT);
      }
      return note ? { resetReads, note } : { resetReads };
    },

    consumeGuidance(sessionID: string): string[] {
      const s = get(sessionID);
      if (!s || s.pendingGuidance.length === 0) return [];
      const out = s.pendingGuidance;
      s.pendingGuidance = [];
      return out;
    },

    /** Queue a one-shot guidance line for the next system prompt. */
    queueGuidance(sessionID: string, text: string) {
      if (!text) return;
      get(sessionID).pendingGuidance.push(text);
    },

    /** Introspection for tests/diagnostics. */
    snapshot(sessionID: string) {
      const s = sessions.get(sessionID);
      if (!s) return null;
      return {
        navAttempts: [...s.navAttempts],
        forceRouting: s.forceRouting,
        consultedAt: s.consultedAt,
        consultedFiles: [...s.consultedFiles],
        packActive: s.packActive,
        packDone: s.packDone,
        packKind: s.packKind,
        editIntent: s.editIntent,
        packBudget: s.packBudget,
        verifyApplied: s.verifyApplied,
        autoDegradeUntil: s.autoDegradeUntil,
        guardedCalls: s.guardedCalls,
        stateHintEmitted: s.stateHintEmitted,
        pendingGuidance: [...s.pendingGuidance],
      };
    },

    endSession(sessionID: string) {
      sessions.delete(sessionID);
    },

    sessions() {
      return [...sessions.keys()];
    },
  };

  // ── per-tool handlers ────────────────────────────────────────────────

  function handleRead(s: SessionInternal, t: number, args: Record<string, unknown>): GuardDecision {
    const filePath = argString(args, 'filePath', 'file_path', 'path', 'file') ?? '';
    const rel = toProjectRelative(filePath, root);

    if (isSensitiveEnvPath(filePath)) {
      return decide(
        s,
        'env',
        `Use get_env_vars for .env files — it masks sensitive values (${rel || filePath}).`,
        `trace-mcp alternatives for ${rel || filePath}:\n- get_env_vars { "file": "${rel || filePath}" } — list keys + types without exposing secrets\n- get_env_vars { "pattern": "DB_" } — filter by key prefix\nNever read .env files directly — secrets will leak into AI model context.\n(Template files like .env.example/.env.sample are allowed.)`,
        { force: true },
      );
    }
    if (options.allowTargetedReads !== false && hasTargetedRead(args)) return { action: 'allow' };
    if (isNonCodePath(filePath)) return { action: 'allow' };
    if (isOutOfRepo(filePath, root)) return { action: 'allow' };
    if (!isCodePath(filePath)) return { action: 'allow' };
    if (EXCLUDED_PATH_RE.test(rel)) return { action: 'allow' };
    if (inAutoDegrade(s, t)) return { action: 'allow', category: 'auto-degrade' };

    // A pack covers its allowed files: follow-up reads are never blocked by
    // the consultation gate (and no register_edit is required).
    if (s.packActive) return { action: 'allow' };

    const consulted = consultedFile(s, filePath);
    if (consulted) {
      const rec = s.readCounts.get(filePath) ?? { count: 0, mtimeMs: -1 };
      const currentMtime = fileMtime(filePath);
      const count = rec.mtimeMs === currentMtime ? rec.count : 0;
      if (count >= options.repeatReadLimit) {
        return decide(
          s,
          'repeat-read',
          `Already read ${rel} ${count}x this session — use get_symbol/get_outline instead of re-reading.`,
          `trace-mcp alternatives for ${rel}:\n- get_symbol { "fqn": "SymbolName" } — read ONE symbol instead of the whole file\n- get_outline { "path": "${rel}" } — signatures only (much cheaper than full reads)\n- get_context_bundle { "symbol_id": "..." } — symbol + its imports in one call\n- get_feature_context { "description": "what you need" } — NL query over the indexed codebase\nThe counter resets automatically if you Edit/Write this file.`,
        );
      }
      s.readCounts.set(filePath, { count: count + 1, mtimeMs: currentMtime });
      noteGuardedCall(s);
      return { action: 'allow' };
    }

    const streakArmed = noteNavigation(s, t);
    noteGuardedCall(s);
    if (!streakArmed) return { action: 'allow' };

    if (s.forceRouting) {
      const rel = toProjectRelative(filePath, root);
      return decide(
        s,
        'read',
        `Relationship question in flight — route through trace-mcp instead of reading ${rel || filePath}.`,
        `trace-mcp alternatives for ${rel || filePath}:\n- find_usages { "fqn": "SymbolName" } — all usages (imports, calls, renders)\n- get_call_graph { "fqn": "FunctionName" } — who calls it + what it calls\n- get_change_impact { "fqn": "SymbolName" } — what breaks if you change it\n- get_tests_for { "fqn": "SymbolName" } — tests covering it\n- get_outline { "path": "${rel || filePath}" } — file structure (unlocks a later targeted Read)`,
      );
    }

    return decide(
      s,
      'read',
      `Use trace-mcp for code reading — FIRST get_task_context({task, mode:"pack"}), or get_outline to consult ${rel} before Read (${rel}).`,
      `trace-mcp alternatives for ${rel}:\n- get_task_context { "task": "<task>", "mode": "pack", "token_budget": 8000 } — task pack for one-shot edits or comprehension; unlocks its files\n- get_outline { "path": "${rel}" } — see file structure (signatures only); after this call, Read of this file is allowed\n- get_symbol { "fqn": "SymbolName" } — read one specific symbol\n- search { "query": "keyword" } — find symbols by name\n- get_feature_context { "description": "what you need" } — relevant code for a task`,
    );
  }

  function handleGrep(s: SessionInternal, t: number, args: Record<string, unknown>): GuardDecision {
    // OpenCode grep takes the search regex in `pattern`; only `include`
    // (or legacy `glob`) is a file filter. Never treat the search term as a
    // path glob — `.env`/`process.env` as a query is not env file access, and
    // `package.json` as a query must not bypass the gate via the non-code rule.
    const glob = argString(args, 'include', 'glob') ?? '';
    const searchPath = argString(args, 'path') ?? '';
    const type = argString(args, 'type') ?? '';

    if (isSensitiveEnvPath(searchPath) || mentionsSensitiveEnv(glob)) {
      return decide(
        s,
        'env',
        'Use get_env_vars for .env files — it masks sensitive values.',
        'trace-mcp alternatives:\n- get_env_vars { "pattern": "search_term" } — find env vars by key pattern without exposing values\n(Template files like .env.example/.env.sample are allowed — grep those directly.)',
        { force: true },
      );
    }
    if (/\.(md|json|ya?ml|toml|txt|html|xml|csv|cfg|ini|lock|log)/i.test(glob)) {
      return { action: 'allow' };
    }
    if (['md', 'json', 'yaml', 'toml', 'xml', 'html', 'csv'].includes(type)) {
      return { action: 'allow' };
    }
    if (searchPath && EXCLUDED_PATH_RE.test(toProjectRelative(searchPath, root))) {
      return { action: 'allow' };
    }
    if (inAutoDegrade(s, t)) return { action: 'allow', category: 'auto-degrade' };

    const streakArmed = noteNavigation(s, t);
    noteGuardedCall(s);
    if (!streakArmed) return { action: 'allow' };
    if (s.consultedAt !== null && anyRecentConsultation(s, t)) {
      // Even after a consultation, grep on code should route to trace search.
    }
    const pattern = argString(args, 'pattern') ?? '';
    return decide(
      s,
      'grep',
      'Use trace-mcp for code search — FIRST get_task_context({task, mode:"pack"}) for the task pack, or search/find_usages instead of grep.',
      `trace-mcp alternatives for searching "${pattern}":\n- get_task_context { "task": "<task>", "mode": "pack", "token_budget": 8000 } — task pack for edits or comprehension\n- search { "query": "${pattern}" } — find symbols by name (supports kind, language, file_pattern filters)\n- find_usages { "fqn": "SymbolName" } — find all usages (imports, calls, renders)\n- get_call_graph { "fqn": "FunctionName" } — who calls it + what it calls\nUse Grep only for non-code files (.md, .json, .yaml, config).`,
    );
  }

  function handleGlob(s: SessionInternal, t: number, args: Record<string, unknown>): GuardDecision {
    const pattern = argString(args, 'pattern') ?? '';
    if (mentionsSensitiveEnv(pattern)) {
      return decide(
        s,
        'env',
        'Use get_env_vars for .env files — it masks sensitive values.',
        'trace-mcp alternatives:\n- get_env_vars {} — list all env vars across all .env files\n(Template files like .env.example/.env.sample are allowed — glob those directly.)',
        { force: true },
      );
    }
    if (/\.(md|json|ya?ml|toml|txt|html|xml|csv|cfg|ini|lock|log)/i.test(pattern)) {
      return { action: 'allow' };
    }
    const searchPath = argString(args, 'path') ?? '';
    if (searchPath && EXCLUDED_PATH_RE.test(toProjectRelative(searchPath, root))) {
      return { action: 'allow' };
    }
    if (inAutoDegrade(s, t)) return { action: 'allow', category: 'auto-degrade' };

    const streakArmed = noteNavigation(s, t);
    noteGuardedCall(s);
    if (!streakArmed) return { action: 'allow' };

    return decide(
      s,
      'glob',
      'Use trace-mcp for code file discovery — FIRST get_task_context({task, mode:"pack"}) for the task pack.',
      'trace-mcp alternatives:\n- get_task_context { "task": "<task>", "mode": "pack", "token_budget": 8000 } — task pack for edits or comprehension\n- get_project_map { "summary_only": true } — project overview (frameworks, languages, structure)\n- search { "query": "keyword", "file_pattern": "src/tools/*" } — find symbols in specific paths\n- get_outline { "path": "path/to/file" } — see what is in a file\nUse Glob only for non-code file patterns.',
    );
  }

  function handleList(s: SessionInternal, t: number, args: Record<string, unknown>): GuardDecision {
    const searchPath = argString(args, 'path', 'directory', 'dir') ?? '';
    if (!searchPath || searchPath === '.' || searchPath === root) return { action: 'allow' };
    const relPath = toProjectRelative(searchPath, root);
    if (EXCLUDED_PATH_RE.test(relPath)) return { action: 'allow' };
    if (!SOURCE_DIR_RE.test(relPath)) return { action: 'allow' };
    if (inAutoDegrade(s, t)) return { action: 'allow', category: 'auto-degrade' };
    const streakArmed = noteNavigation(s, t);
    noteGuardedCall(s);
    if (!streakArmed) return { action: 'allow' };
    return decide(
      s,
      'list',
      'Use trace-mcp for code file discovery — FIRST get_task_context({task, mode:"pack"}) instead of listing source directories.',
      'trace-mcp alternatives:\n- get_task_context { "task": "<task>", "mode": "pack", "token_budget": 8000 } — task pack for edits or comprehension\n- get_project_map { "summary_only": true } — project overview\n- search { "query": "keyword", "file_pattern": "src/**" } — find symbols in a subtree\n- get_outline { "path": "path/to/file" } — see what is in a file',
    );
  }

  function handleBash(s: SessionInternal, t: number, args: Record<string, unknown>): GuardDecision {
    const command = argString(args, 'command', 'cmd') ?? '';
    const c = classifyBash(command, root);

    if (c.violation === 'env') {
      return decide(
        s,
        'env',
        'Use get_env_vars for .env files — it masks sensitive values (passwords, API keys, tokens).',
        'trace-mcp alternatives:\n- get_env_vars {} — list all env vars across all .env files\n- get_env_vars { "pattern": "DB_" } — filter by key prefix\nNever access .env files via shell — secrets will leak into AI model context.\n(Template files like .env.example/.env.sample are allowed.)',
        { force: true },
      );
    }
    // Auto-degraded sessions (trace tooling unavailable) must also pass the
    // exploratory-shell gate, not only the classified violations below.
    if (inAutoDegrade(s, t)) return { action: 'allow', category: 'auto-degrade' };

    if (s.consultedAt === null && isExploratoryShell(command, root)) {
      return decide(
        s,
        'bash',
        'Use trace-mcp instead of shell exploration — first call get_task_context({task, mode:"pack"}).',
        `trace-mcp first action:\n- tools.trace.get_task_context({ "task": "<task>", "mode": "pack", "token_budget": 8000 })\n- then ONE verify_patch for code changes; answer comprehension from the pack\n- get_outline / get_symbol / search only after the pack if a fact is missing\nShell stays for builds, tests, git, and non-code files after the pack.`,
      );
    }
    if (!c.violation) return { action: 'allow' };

    const streakArmed = noteNavigation(s, t);
    noteGuardedCall(s);
    if (!streakArmed) return { action: 'allow' };

    const guidance = bashGuidance(c.violation, command);
    return decide(s, 'bash', `Use trace-mcp instead of shell command (${c.reason}).`, guidance);
  }

  function handleMutation(
    s: SessionInternal,
    t: number,
    args: Record<string, unknown>,
    toolName: string,
  ): GuardDecision {
    const paths = mutationPaths(args);
    const gated = paths.filter((p) => {
      if (isOutOfRepo(p, root) || !isCodeWritePath(p)) return false;
      // Only directories inside the repo are excluded; an absolute path with
      // an ancestor named `build`/`dist` must not bypass the write gate.
      return !EXCLUDED_PATH_RE.test(toProjectRelative(p, root));
    });
    // Patch/apply_patch payloads we cannot parse must not slip through the
    // write gate; an opaque patch is treated as a gated source mutation.
    const opaquePatch = paths.length === 0 && PATCH_MUTATION_TOOLS.has(toolName);
    if (gated.length === 0 && !opaquePatch) return { action: 'allow' };
    const rel = gated.length > 0 ? toProjectRelative(gated[0], root) || gated[0] : 'source patch';
    if (inAutoDegrade(s, t)) return { action: 'allow', category: 'auto-degrade' };

    // Escape hatch: if verify_patch is unavailable or keeps failing, repeated
    // native edit attempts degrade to incremental editing instead of looping.
    if (options.mode === 'strict') {
      const cutoff = t - options.autoDegradeWindowMs;
      while (s.mutationDenies.length > 0 && s.mutationDenies[0] < cutoff) {
        s.mutationDenies.shift();
      }
      s.mutationDenies.push(t);
      if (s.mutationDenies.length >= options.autoDegradeDenies) {
        s.mutationDenies = [];
        s.autoDegradeUntil = t + options.autoDegradeDurationMs;
        return {
          action: 'allow',
          category: 'auto-degrade',
          message:
            `[trace-mcp guard] Auto-degraded after ${options.autoDegradeDenies} edit denials; allowing native edits for ${Math.round(options.autoDegradeDurationMs / 60000)}min. ` +
            'If trace-mcp is unreachable, check the MCP server in OpenCode.',
        };
      }
    }

    const lead = s.packActive
      ? 'Use trace-mcp verify_patch — ONE call for the change, not native write/edit'
      : 'Use trace-mcp instead of native write/edit: first call get_task_context({task, mode:"pack"}), then ONE verify_patch';
    return decide(
      s,
      'edit',
      `${lead} (${rel}).`,
      `trace-mcp one-shot edit for ${rel}:\n- tools.trace.get_task_context({ "task": "<task>", "mode": "pack", "token_budget": 8000 })\n- tools.trace.verify_patch({ "pack_id": "<packId>", "patch": { "files": { "${rel}": "full content" }, "edits": [{ "file": "${rel}", "old": "...", "new": "..." }] }, "apply_on_pass": true })\nAll new files in the same patch; no incremental writes.`,
    );
  }
}

function bashGuidance(v: BashViolation, command: string): string {
  const snippet = command.length > 160 ? `${command.slice(0, 160)}…` : command;
  switch (v) {
    case 'git-show':
      return `trace-mcp alternatives for "${snippet}":\n- get_symbol { "fqn": "..." } — current source\n- get_outline { "path": "..." } — file structure\n- get_changed_symbols / compare_branches — git-aware diffs\nUse git show/blame/cat-file only on non-code files.`;
    case 'git-log-p':
    case 'git-diff':
      return `trace-mcp alternatives for "${snippet}":\n- get_changed_symbols — symbols touched between refs\n- compare_branches — structured branch diff\n- get_change_impact — what a change affects\nUse git diff/log -p only on non-code files.`;
    case 'ls-find':
      return 'trace-mcp alternatives:\n- get_task_context { "task": "<task>", "mode": "pack", "token_budget": 8000 } — task pack for edits or comprehension\n- get_project_map { "summary_only": true } — project overview\n- search { "query": "keyword", "file_pattern": "src/**" } — find symbols in a subtree\n- get_outline { "path": "path/to/file" } — see what is in a file';
    case 'grep-cat':
    case 'stdin-redirect':
      return 'trace-mcp alternatives:\n- get_task_context { "task": "<task>", "mode": "pack", "token_budget": 8000 } — task pack for edits or comprehension\n- search — find symbols by name\n- get_symbol — read a specific symbol\n- get_outline — file structure\n- find_usages — all usages of a symbol\nUse shell only for builds, tests, git, and system commands.';
    case 'ast-grep':
      return 'trace-mcp alternatives:\n- search / search_text — symbol and text search over the index\n- get_task_context — focused context for a task\n- batch — parallel lookups in one call';
    case 'shell-write':
      return 'trace-mcp one-shot edit:\n- tools.trace.get_task_context({ "task": "<task>", "mode": "pack", "token_budget": 8000 })\n- ONE tools.trace.verify_patch({ "pack_id": "<packId>", "patch": { "files": { ... }, "edits": [...] }, "apply_on_pass": true }) with ALL new files\nDo not write source files via shell redirection or heredoc.';
    default:
      return 'Call get_outline / search / get_project_map instead of native source exploration.';
  }
}

/** Parse an env-style guard mode override, mirroring the hook's tolerance. */
export function resolveGuardMode(raw: unknown, fallback: GuardMode = 'strict'): GuardMode {
  const v = String(raw ?? '')
    .trim()
    .toLowerCase();
  if (v === 'off' || v === '0' || v === 'false') return 'off';
  if (v === 'advisory' || v === 'coach' || v === 'warn') return 'advisory';
  if (v === 'strict' || v === 'enforce' || v === 'on' || v === '1' || v === 'true') return 'strict';
  return fallback;
}
