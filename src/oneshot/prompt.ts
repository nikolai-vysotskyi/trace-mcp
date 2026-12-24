/**
 * System/user prompts and compact verification feedback for the one-shot
 * runner. Each model call gets ONLY [system, user] (no transcript); retries
 * append a compact failure block (error string + failing check names/failures)
 * without the previous patch or file contents.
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
  "You are a code editor. Reply with ONLY one JSON object matching the task pack's " +
  'patchContract: {"files": {"path": "complete content"}, "edits": [{"file": "path", ' +
  '"old": "exact unique text", "new": "replacement"}]}. Use only paths listed in the ' +
  'pack\'s files. Put complete contents for new/create files in "files". Never use ' +
  '"files" for existing files, and never rewrite an entry marked "truncated": true ' +
  '(its pack content is incomplete) — use "edits" for those. ' +
  'No markdown, no explanation.';

export interface UserPromptBlocks {
  task: string;
  pack: TaskPackOutput;
  /** Previous-attempt feedback (compact verify failure). */
  feedback?: string;
  /** Parse/repair error from the last assistant response. */
  parseError?: string;
}

/** Build the single user message: task + full pack JSON (+ optional compact blocks). */
export function buildUserMessage({ task, pack, feedback, parseError }: UserPromptBlocks): string {
  const parts = [`Task:\n${task}`, `Task pack (JSON):\n${JSON.stringify(pack)}`];
  if (feedback) parts.push(feedback);
  if (parseError) {
    parts.push(
      `Your previous response was not a valid patch JSON: ${parseError}. ` +
        'Reply with ONLY the JSON object.',
    );
  }
  return parts.join('\n\n');
}

function compactLine(text: string): string {
  return text.replace(/\s+/g, ' ').trim();
}

/**
 * Compact failure block for the next attempt: error string and failing check
 * names/failures only. Never includes the previous patch or file content.
 */
export function compactVerifyFeedback(result: VerifyPatchResult): string {
  const lines: string[] = [];
  if (typeof result.error === 'string' && result.error.trim().length > 0) {
    lines.push(`error: ${compactLine(result.error).slice(0, 240)}`);
  }
  const checks = Array.isArray(result.checks) ? result.checks : [];
  for (const check of checks) {
    if (!check || check.ok) continue;
    const name = typeof check.name === 'string' && check.name.trim() ? check.name.trim() : 'check';
    const failure =
      typeof check.failure === 'string' && check.failure.trim().length > 0
        ? `: ${compactLine(check.failure).slice(0, 240)}`
        : '';
    lines.push(`check failed: ${name}${failure}`);
  }
  if (lines.length === 0) {
    const next = typeof result.next === 'string' && result.next ? result.next : 'fix';
    lines.push(`verification failed (next: ${next})`);
  }
  const text = `Previous attempt failed:\n${lines.join('\n')}`;
  if (text.length > MAX_FEEDBACK_CHARS) {
    return `${text.slice(0, MAX_FEEDBACK_CHARS - 3)}...`;
  }
  return text;
}
