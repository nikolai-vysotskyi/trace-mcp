/**
 * System/user prompts and compact verification feedback for the one-shot
 * runner. Each model call gets ONLY [system, user] (no transcript); retries
 * append a compact failure block (error string + failing check names/failures),
 * preceded by the new files of the failed attempt when there are any.
 *
 * The model-facing pack view is a plain-text envelope with raw fenced file
 * content instead of JSON.stringify(pack): source code is not escaped, verifier
 * fields stay server-side, and the stored task pack JSON is unchanged.
 */
import type { TaskPackOutput } from '../tools/navigation/task-pack.js';
import type { VerifyPatchResult } from '../tools/verification/types.js';

/** System prompt for `--mode answer`: plain text from the pack only, never JSON. */
export const ONESHOT_ANSWER_SYSTEM_PROMPT =
  'Answer the question using ONLY the provided task pack. Be concise. Reply in plain ' +
  'text or markdown, no JSON.';

/** Keep feedback blocks around <= ~400 tokens. */
export const MAX_FEEDBACK_CHARS = 1600;

/**
 * Base system prompt for patch mode: the JSON patch contract only. Edit
 * existing code and non-UI packs use this unchanged.
 */
export const ONESHOT_SYSTEM_PROMPT =
  'You are a code editor. Reply with ONLY one JSON object, no markdown or explanation: ' +
  '{"files":{"path":"complete content"},"edits":[{"file":"path","old":"exact unique text","new":"replacement"}]}. ' +
  'In edit packs use only paths listed in the pack; in create packs you may create new files ' +
  'under the project root and edit only the existing files listed in the pack. Pack files ' +
  'with status:"new" that the task requires MUST appear in "files" with complete content; ' +
  'a missing required new file fails verification. Never use "files" for existing files, ' +
  'and never rewrite an entry marked "truncated": true (its pack content is incomplete) — ' +
  'use "edits" for those. For edits, use the smallest unique "old" snippet that contains ' +
  'the change (1-5 lines) and do not touch unrelated lines.';

/**
 * Generic definition of done for greenfield UI/page creation tasks: how the
 * requested object or content should look, then fit, accessibility and feature
 * completeness. Task-agnostic: no example app or domain wording.
 *
 * Measured against the previous page-chrome wording (~310 extra prompt tokens):
 * - Phone task, 6 runs per arm: looked clearly better on Sonnet (+11% total
 *   tokens) and better on Haiku, but at +55% tokens; 2/6 Haiku outputs also
 *   ignored the focused button on Enter (0/6 before).
 * - Dashboard task: better on Sonnet (6 per arm), mildly on Opus (3 per arm), at
 *   about equal tokens per call; Sonnet cut text at 390 px in 2/6 (0/6 before).
 * Looks were judged by eye. Re-run both tasks before changing the wording.
 */
export const ONESHOT_QUALITY_BAR =
  'Quality bar (definition of done): deliver a finished page that looks designed, not a ' +
  'wireframe. The requested object or content is the hero: centred, filling about 90% of the ' +
  'viewport height, immediately recognisable. If it is a real-world thing, first recall its ' +
  'actual silhouette, proportions, colours, materials and list its parts; draw exactly those ' +
  'parts in their true shape and place and add none the original lacks. Use curved contours ' +
  '(SVG paths or asymmetric elliptical radii), layered gradients, highlights, bevels, seams and ' +
  'soft shadows; never settle for a plain rounded rectangle holding a grid of identical ' +
  'buttons. Page chrome is secondary: a small heading and one short line of control hints on a ' +
  'calm background that contrasts with the hero. Low-resolution screens use exactly two ' +
  'colours, whole-pixel shapes and image-rendering: pixelated, and their text must be easy to ' +
  'read: draw it with fillText in a bold sans-serif of at least 11px on a canvas large enough ' +
  'to hold it, then threshold every pixel to the two colours; hand-draw a bitmap font only if ' +
  'every glyph is certain to be right. Everything must fit 1280x720 without scrolling or ' +
  'clipping and work at 390 px width: nothing wider than the screen, no text cut off or covered. ' +
  'Write the interface in the language of the request. Use real <button> ' +
  'elements with aria-labels and support full keyboard control: page-wide key handlers leave ' +
  'Enter and Space to a focused button, and input acts on only the visible screen. Make every ' +
  'requested feature complete and interactive: start/stop and pause/restart where they apply, ' +
  'clear/delete and confirmation, plus score or status feedback wherever the feature implies ' +
  'one. Use no external assets or CDN links; leave no TODOs or placeholders. Plan briefly and ' +
  'write the code once; before replying, check every item above and fix any gap in the same ' +
  'response. Keep the JSON reply format unchanged.';

/**
 * The quality bar is gated to greenfield page creation: only `create`-mode
 * packs that include an HTML file are building a new UI from scratch. Edit
 * packs, non-UI scaffolding and `--mode answer` keep the shorter prompt so
 * they neither pay the extra tokens nor get nudged into adding page chrome.
 */
export function shouldIncludeQualityBar(pack: Pick<TaskPackOutput, 'mode' | 'files'>): boolean {
  if (pack.mode !== 'create') return false;
  return pack.files.some((file) => /\.html?$/i.test(file.path));
}

/**
 * Research-first discipline for greenfield UI/page creation: recall how the
 * real thing looks instead of inventing it, apply established UI/UX,
 * accessibility, responsive and SEO practice, and self-check every requirement
 * before replying. The call has no tools, so it must not ask for any.
 * Task-agnostic and cheap; gated with the quality bar below.
 */
export const ONESHOT_RESEARCH_FIRST =
  'Research-first: before coding, inspect the pack and existing patterns. You have no tools ' +
  'and one reply: never ask for a search or a file. When a real-world object, product or ' +
  'well-known UI is requested, recall how it looks and works; where you are unsure, do not ' +
  'invent it but follow established conventions. Apply UI/UX, accessibility (keyboard control, aria-labels), ' +
  'responsive and SEO best practices, and never ask the user questions you can answer yourself. ' +
  'Before replying, re-read every requirement, self-check your work and fix any gap.';

/**
 * Patch-mode system prompt for a pack: the base JSON contract, plus the
 * research-first discipline and generic quality bar (definition of done) only
 * for greenfield HTML page packs. Edit packs, non-UI scaffolding and answer
 * mode keep the short base prompt. The quality bar stays last so its
 * "Keep the JSON reply format unchanged" reminder ends the instructions.
 */
export function buildOneshotSystemPrompt(pack: Pick<TaskPackOutput, 'mode' | 'files'>): string {
  if (!shouldIncludeQualityBar(pack)) return ONESHOT_SYSTEM_PROMPT;
  return `${ONESHOT_SYSTEM_PROMPT} ${ONESHOT_RESEARCH_FIRST} ${ONESHOT_QUALITY_BAR}`;
}

export interface FormatPackForModelOptions {
  /** Include the allowed-paths list header (default true; answer mode omits it). */
  includeAllowedPaths?: boolean;
  /** Answer mode: emit `File: path | truncated | lines` headers (no status). */
  minimalHeaders?: boolean;
}

function countContentLines(content: string): number {
  if (content.length === 0) return 0;
  const normalized = content.endsWith('\n') ? content.slice(0, -1) : content;
  return normalized.split('\n').length;
}

/** Unique backtick fence longer than every backtick run in the content. */
function fenceForContent(content: string): string {
  let longest = 0;
  const runs = content.match(/`+/g);
  if (runs) {
    for (const run of runs) longest = Math.max(longest, run.length);
  }
  return '`'.repeat(Math.max(3, longest + 1));
}

/**
 * Plain-text, model-facing view of a task pack: task is rendered once by
 * `buildUserMessage`, then allowed paths + per-file `path | status | truncated
 * | lines` headers with raw fenced content. Verifier-only fields (sha256,
 * checks, patchContract, token metadata, ids/roots) are omitted.
 */
export function formatPackForModel(
  pack: TaskPackOutput,
  opts: FormatPackForModelOptions = {},
): string {
  const sections: string[] = [];
  if (opts.includeAllowedPaths !== false) {
    const allowed =
      Array.isArray(pack.allowedPaths) && pack.allowedPaths.length > 0
        ? pack.allowedPaths
        : pack.files.map((file) => file.path);
    if (pack.mode === 'create') {
      const listed = allowed.filter((p) => p !== '*');
      sections.push(
        `Allowed paths: create new files under the project root; edit only existing listed files. Include every required new file. Scaffold suggestions are optional:` +
          (listed.length > 0 ? `\n${listed.map((p) => `- ${p}`).join('\n')}` : ''),
      );
    } else {
      sections.push(`Allowed paths (only these):\n${allowed.map((p) => `- ${p}`).join('\n')}`);
    }
  }
  for (const file of pack.files) {
    const content = typeof file.content === 'string' ? file.content : '';
    const lines = countContentLines(content);
    const truncated = file.truncated === true ? 'true' : 'false';
    const lineRange = lines > 0 ? `1-${lines}` : '0';
    const header = opts.minimalHeaders
      ? `File: ${file.path} | truncated: ${truncated} | lines: ${lineRange}`
      : `File: ${file.path} | status: ${file.status ?? 'existing'} | ` +
        `truncated: ${truncated} | lines: ${lineRange}`;
    const fence = fenceForContent(content);
    const body = content.length === 0 || content.endsWith('\n') ? content : `${content}\n`;
    const optional = file.optional ? ' | optional: true' : '';
    sections.push(`${header}${optional}\n${fence}\n${body}${fence}`);
  }
  return sections.join('\n\n');
}

export interface UserPromptBlocks {
  task: string;
  pack: TaskPackOutput;
  /** Answer mode: send only task + file paths/contents (no allowed-paths header). */
  answer?: boolean;
  /** New files of the failed attempt, which the reply may edit. */
  draft?: ReadonlyMap<string, string>;
  /** Previous-attempt feedback (compact verify failure). */
  feedback?: string;
  /** Parse/repair error from the last assistant response. */
  parseError?: string;
}

/** Build the single user message: task once + raw-text pack (+ optional blocks). */
export function buildUserMessage({
  task,
  pack,
  answer,
  draft,
  feedback,
  parseError,
}: UserPromptBlocks): string {
  const parts = [
    `Task:\n${task}`,
    formatPackForModel(pack, {
      includeAllowedPaths: answer !== true,
      minimalHeaders: answer === true,
    }),
  ];
  if (draft) {
    parts.push(
      'Your previous files, not saved yet. Fix them and return only what changes: "edits" to ' +
        'these files, or "files" for a missing or fully rewritten one. Files you leave out stay ' +
        'as they are.',
    );
    for (const [file, content] of draft) {
      const fence = fenceForContent(content);
      parts.push(`Previous file: ${file}\n${fence}\n${content.replace(/\n?$/, '\n')}${fence}`);
    }
  }
  if (feedback) parts.push(feedback);
  if (parseError) {
    parts.push(
      `Your previous response was not a valid patch JSON: ${parseError}. ` +
        'Reply with ONLY the JSON object.',
    );
  }
  return parts.join('\n\n');
}

/** Collapse runs of spaces/tabs per line but preserve line breaks + line numbers. */
function compactDiagnostic(text: string): string {
  return text
    .replace(/\r\n?/g, '\n')
    .split('\n')
    .map((line) => line.replace(/[ \t]+/g, ' ').trim())
    .filter((line) => line.length > 0)
    .join('\n');
}

/** Clip text by whole lines (never mid-line) to at most maxChars. */
function clipLines(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  const lines = text.split('\n');
  const kept: string[] = [];
  let used = 0;
  for (const line of lines) {
    const cost = kept.length === 0 ? line.length : line.length + 1;
    if (used + cost > maxChars - 2) break;
    kept.push(line);
    used += cost;
  }
  if (kept.length === 0) return `${text.slice(0, Math.max(0, maxChars - 1))}…`;
  return `${kept.join('\n')}\n…`;
}

export interface VerifyFeedbackOptions {
  /** Completed attempt number (1-based) that failed. */
  attempt?: number;
  /** Maximum allowed attempts in this run. */
  maxAttempts?: number;
}

/**
 * Compact failure block for the next attempt: error string and failing check
 * names/failures only. Never includes the previous patch or file content.
 */
export function compactVerifyFeedback(
  result: VerifyPatchResult,
  opts: VerifyFeedbackOptions = {},
): string {
  const lines: string[] = [];
  if (typeof result.error === 'string' && result.error.trim().length > 0) {
    lines.push(`error: ${clipLines(compactDiagnostic(result.error), 240)}`);
  }
  const checks = Array.isArray(result.checks) ? result.checks : [];
  const notJudged = result.next === 'agent';
  for (const check of checks) {
    if (!check || check.ok) continue;
    const name = typeof check.name === 'string' && check.name.trim() ? check.name.trim() : 'check';
    const exit = typeof check.exitCode === 'number' ? ` (exit ${check.exitCode})` : '';
    const failure =
      typeof check.failure === 'string' && check.failure.trim().length > 0
        ? `: ${clipLines(compactDiagnostic(check.failure), 240)}`
        : '';
    const infra = notJudged || check.timedOut === true || check.exitCode === 127;
    lines.push(`${infra ? 'check not judged' : 'check failed'}: ${name}${exit}${failure}`);
  }
  if (lines.length === 0) {
    const next = typeof result.next === 'string' && result.next ? result.next : 'fix';
    lines.push(`verification failed (next: ${next})`);
  }
  const header =
    result.next === 'agent'
      ? 'Verification did not judge the patch:'
      : typeof opts.attempt === 'number' && typeof opts.maxAttempts === 'number'
        ? `Previous attempt failed (attempt ${opts.attempt}/${opts.maxAttempts}):`
        : 'Previous attempt failed:';
  const text = `${header}\n${lines.join('\n')}`;
  return clipLines(text, MAX_FEEDBACK_CHARS);
}
