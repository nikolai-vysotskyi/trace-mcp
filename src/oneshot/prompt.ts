/**
 * System/user prompts and compact verification feedback for the one-shot
 * runner. Each model call gets ONLY [system, user] (no transcript); retries
 * append a compact failure block (error string + failing check names/failures)
 * without the previous patch or file contents.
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

export const ONESHOT_SYSTEM_PROMPT =
  'You are a code editor. Reply with ONLY one JSON object, no markdown or explanation: ' +
  '{"files":{"path":"complete content"},"edits":[{"file":"path","old":"exact unique text","new":"replacement"}]}. ' +
  'Use only paths listed in the pack. Every pack file with status:"new" MUST appear in ' +
  '"files" with complete content; a missing new file fails verification. Never use "files" ' +
  'for existing files, and never rewrite an entry marked "truncated": true (its pack content ' +
  'is incomplete) — use "edits" for those. For edits, use the smallest unique "old" snippet ' +
  'that contains the change (1-5 lines) and do not touch unrelated lines.';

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
    sections.push(`Allowed paths (only these):\n${allowed.map((p) => `- ${p}`).join('\n')}`);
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
    sections.push(`${header}\n${fence}\n${body}${fence}`);
  }
  return sections.join('\n\n');
}

export interface UserPromptBlocks {
  task: string;
  pack: TaskPackOutput;
  /** Answer mode: send only task + file paths/contents (no allowed-paths header). */
  answer?: boolean;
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
  for (const check of checks) {
    if (!check || check.ok) continue;
    const name = typeof check.name === 'string' && check.name.trim() ? check.name.trim() : 'check';
    const exit = typeof check.exitCode === 'number' ? ` (exit ${check.exitCode})` : '';
    const failure =
      typeof check.failure === 'string' && check.failure.trim().length > 0
        ? `: ${clipLines(compactDiagnostic(check.failure), 240)}`
        : '';
    lines.push(`check failed: ${name}${exit}${failure}`);
  }
  if (lines.length === 0) {
    const next = typeof result.next === 'string' && result.next ? result.next : 'fix';
    lines.push(`verification failed (next: ${next})`);
  }
  const header =
    typeof opts.attempt === 'number' && typeof opts.maxAttempts === 'number'
      ? `Previous attempt failed (attempt ${opts.attempt}/${opts.maxAttempts}):`
      : 'Previous attempt failed:';
  const text = `${header}\n${lines.join('\n')}`;
  return clipLines(text, MAX_FEEDBACK_CHARS);
}
