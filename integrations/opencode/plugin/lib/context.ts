/**
 * Context injection builders: compact routing hints, relationship-question
 * nudges, and pre-compaction guidance (with the live trace-mcp snapshot when
 * the server wrote one).
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { looksLikeRelationshipQuestion } from './policy.ts';

export type HintAdapter = 'v1' | 'v2';

/** Compact system-level routing reminder for v2 Code Mode. */
export const PACK_ANSWER_HINT =
  '[trace-mcp guard] Pack delivered. Answer now from the pack; no more tool calls.';
export const PACK_PATCH_HINT =
  '[trace-mcp guard] Pack delivered - it contains every editable line (truncated summaries strip comments, so use single-line `old` anchors there). Native read/edit/grep/glob/shell are disabled. Now call ONE tools.trace.verify_patch({pack_id, patch:{edits:[{file,old,new}]} or {files:{path:"full content"}}, apply_on_pass:true}); no other tool calls. verify_patch runs php -l and reports mismatches.';
/**
 * Post-pack stop message, identical for comprehension and edit sessions: the
 * gate never relies on edit-intent classification. The model may answer with
 * no further tool calls, or (if it is editing) call verify_patch.
 */
export const PACK_STOP_MESSAGE =
  '[trace-mcp guard] Pack already delivered. Answer now from the pack with no more tool calls, or — if you are editing — call ONE tools.trace.verify_patch({pack_id, patch:{edits or files}, apply_on_pass:true}) now (for truncated summaries use single-line `old` anchors). No other tools.';

/** Compact system-level routing reminder for v2 Code Mode. */
export const ROUTING_HINT =
  'trace-mcp: in execute use tools.trace.*; pack first, then ONE verify_patch; ok:true→STOP.';

/** Compact system-level routing reminder for v1 flat trace_ tools. */
export const ROUTING_HINT_V1 =
  'trace-mcp connected. Code changes: FIRST trace_get_task_context({task,mode:"pack",token_budget:8000}), then ONE trace_verify_patch({pack_id,patch,apply_on_pass:true}) with ALL new files from pack.files; fix failures (max pack.maxAttempts); ok:true→STOP, 2-line summary. Never read .env—use trace_get_env_vars.';

/** Shown after a successful applied verify_patch: the task is done, stop spending tokens. */
export const DONE_HINT =
  '[trace-mcp guard] verify_patch applied. STOP: 2-line summary; no more tools.';

const FIRST_PROMPT_BASE: Record<HintAdapter, string> = {
  v2: '[trace-mcp] FIRST in execute: tools.trace.get_task_context({task:<task>, mode:"pack", token_budget:8000}). Then: edit task → ONE tools.trace.verify_patch({pack_id, patch:{files?/edits?}, apply_on_pass:true}) with ALL changes (no other calls); question → answer from the pack. ok:true→STOP.',
  v1: '[trace-mcp] FIRST trace_get_task_context({task:<task>, mode:"pack", token_budget:8000}), then ONE trace_verify_patch({pack_id, patch, apply_on_pass:true}) for edits or answer from the pack for questions; ok:true→STOP.',
};

const RELATIONSHIP_FIRST_SUFFIX: Record<HintAdapter, string> = {
  v2: ' This is a relationship question: call find_usages, get_call_graph, get_change_impact or get_tests_for directly.',
  v1: ' This is a relationship question: call trace_find_usages, trace_get_call_graph, trace_get_change_impact or trace_get_tests_for directly.',
};

/** Hint shown on the first user message of a session. */
export function buildFirstPromptHint(prompt: string, adapter: HintAdapter = 'v2'): string | null {
  const base = FIRST_PROMPT_BASE[adapter];
  if (looksLikeRelationshipQuestion(prompt)) {
    return base + RELATIONSHIP_FIRST_SUFFIX[adapter];
  }
  return base;
}

/** Relationship-question specific nudge, used when the prompt is reclassified. */
export const RELATIONSHIP_HINT =
  '[trace-mcp] Relationship: find_usages, get_call_graph, get_change_impact, get_tests_for or get_task_context(pack); no read/grep.';

/** Relationship-question nudge for v1 flat trace_ tools. */
export const RELATIONSHIP_HINT_V1 =
  '[trace-mcp] Relationship: trace_find_usages, trace_get_call_graph, trace_get_change_impact, trace_get_tests_for; no read/grep.';

const SNAPSHOT_MAX_AGE_MS = 10 * 60 * 1000;
const SNAPSHOT_MAX_CHARS = 6000;

export function projectHash(root: string): string {
  return crypto.createHash('sha256').update(path.resolve(root)).digest('hex').slice(0, 12);
}

export interface SnapshotSearchOptions {
  home?: string;
  env?: NodeJS.ProcessEnv;
}

/** Candidate snapshot paths written by the trace-mcp server for a project. */
export function snapshotCandidates(
  projectRoot: string,
  opts: SnapshotSearchOptions = {},
): string[] {
  const env = opts.env ?? process.env;
  const home = opts.home ?? env.HOME ?? '';
  const hash = projectHash(projectRoot);
  const homes = new Set<string>();
  const override = env.TRACE_MCP_DATA_DIR || env.TRACE_MCP_HOME || env.TRACE_HOME;
  if (override) {
    homes.add(path.resolve(override.replace(/^~(?=$|\/)/, home)));
  } else if (home) {
    homes.add(path.join(home, '.trace-mcp'));
    homes.add(path.join(home, '.trace'));
  }
  if (home) homes.add(path.join(home, '.trace-mcp'));
  return [...homes].map((h) => path.join(h, 'sessions', `${hash}-snapshot.json`));
}

export interface SnapshotReadResult {
  markdown: string;
  path: string;
  ageMs: number;
  truncated: boolean;
}

/** Read the freshest live snapshot for a project; null when none is fresh. */
export function readFreshSnapshot(
  projectRoot: string,
  opts: SnapshotSearchOptions & { maxAgeMs?: number; now?: () => number } = {},
): SnapshotReadResult | null {
  const now = opts.now ?? (() => Date.now());
  const maxAge = opts.maxAgeMs ?? SNAPSHOT_MAX_AGE_MS;
  let best: { path: string; mtime: number; raw: string } | null = null;

  for (const candidate of snapshotCandidates(projectRoot, opts)) {
    try {
      const stat = fs.statSync(candidate);
      if (now() - stat.mtimeMs > maxAge) continue;
      if (!best || stat.mtimeMs > best.mtime) {
        best = { path: candidate, mtime: stat.mtimeMs, raw: fs.readFileSync(candidate, 'utf-8') };
      }
    } catch {
      /* missing/unreadable — try next */
    }
  }
  if (!best) return null;

  let markdown = '';
  try {
    const parsed = JSON.parse(best.raw) as Record<string, unknown>;
    if (typeof parsed.markdown === 'string') markdown = parsed.markdown;
  } catch {
    /* malformed snapshot — fall back to raw text */
    markdown = best.raw;
  }
  markdown = markdown.trim();
  if (!markdown) return null;

  const truncated = markdown.length > SNAPSHOT_MAX_CHARS;
  return {
    markdown: truncated
      ? `${markdown.slice(0, SNAPSHOT_MAX_CHARS)}\n…(snapshot truncated)`
      : markdown,
    path: best.path,
    ageMs: Math.max(0, now() - best.mtime),
    truncated,
  };
}

export interface CompactionContextOptions extends SnapshotSearchOptions {
  projectRoot: string;
  consultedFiles?: string[];
  now?: () => number;
  maxAgeMs?: number;
  includeSnapshot?: boolean;
}

/**
 * Context strings appended to OpenCode's compaction prompt
 * (`experimental.session.compacting` → `output.context`). Preserves the
 * session's trace-mcp findings so the next turn does not restart exploration.
 */
export function buildCompactionContext(opts: CompactionContextOptions): string[] {
  const context: string[] = [
    [
      'trace-mcp was used in this session. In the summary, preserve:',
      '- findings from trace-mcp tools (symbols, files, call paths, impact analysis, decisions);',
      '- files already consulted via get_outline/get_symbol and files edited;',
      '- any trace_state goal/plan/dead ends (trace_state_get recovers them).',
      'After compaction, do NOT restart exploration with native Read/Grep: call get_task_context (task: current task, mode: "pack") first for code changes and send the patch via verify_patch, or get_project_map (summary_only=true) only if needed, and keep routing code exploration through trace-mcp.',
    ].join('\n'),
  ];

  const files = [...new Set((opts.consultedFiles ?? []).filter(Boolean))];
  if (files.length > 0) {
    context.push(
      `[trace-mcp consulted files]\n${files
        .slice(0, 40)
        .map((f) => `- ${f}`)
        .join('\n')}${files.length > 40 ? '\n- …' : ''}`,
    );
  }

  if (opts.includeSnapshot !== false) {
    const snap = readFreshSnapshot(opts.projectRoot, {
      home: opts.home,
      env: opts.env,
      now: opts.now,
      maxAgeMs: opts.maxAgeMs,
    });
    if (snap) {
      context.push(`[trace-mcp session snapshot]\n${snap.markdown}`);
    }
  }
  return context;
}

/** Prompt replacement for `experimental.session.compacting` (optional). */
export function buildCompactionPromptAppend(): string {
  return [
    'Preserve all trace-mcp findings verbatim where concise: consulted symbols and files, call-graph / impact results,',
    'decisions, and any trace_state goal/plan/dead ends. Do not discard tool outputs that established code behavior.',
  ].join(' ');
}
