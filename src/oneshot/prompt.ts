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

/**
 * Base system prompt for patch mode: the JSON patch contract only. Edit
 * existing code and non-UI packs use this unchanged.
 */
export const ONESHOT_SYSTEM_PROMPT =
  'You are a code editor. Reply with ONLY one JSON object, no markdown or explanation: ' +
  '{"files":{"path":"complete content"},"edits":[{"file":"path","old":"exact unique text","new":"replacement"}]}. ' +
  'Use only paths listed in the pack. Every pack file with status:"new" MUST appear in ' +
  '"files" with complete content; a missing new file fails verification. Never use "files" ' +
  'for existing files, and never rewrite an entry marked "truncated": true (its pack content ' +
  'is incomplete) — use "edits" for those. For edits, use the smallest unique "old" snippet ' +
  'that contains the change (1-5 lines) and do not touch unrelated lines.';

/**
 * Definition of done for greenfield UI/page creation tasks: measured prompt
 * text from the Nokia 3310 round-2 benchmark (`variant C`,
 * `report_exact_next.json`, 308 words) plus the appended self-critique clause.
 * The simulated-screen/pixel-art paragraph and the default home/menu item in
 * the self-check are scoped to tasks that request a simulated screen, device
 * or pixel art; other create+HTML packs get the generic variant below, which
 * keeps the composition, typography, legend, accessibility and feature rules
 * without nudging pages toward device chrome or a clock/menu screen.
 */
export const ONESHOT_QUALITY_BAR =
  'Quality bar (definition of done): deliver a finished, designed page, not a bare widget or ' +
  'generic dashboard card. Composition: an editorial hierarchy — small uppercase eyebrow, ' +
  'large bold display headline, short lead and short controls legend; on wide screens a ' +
  'two-column hero with the focal object at generous scale (about half the viewport height or ' +
  'taller) beside a fixed-width text column, the composition centred horizontally and ' +
  'vertically so 1280x720, 1440x900 and 2560x1440 look balanced, never top-anchored with a ' +
  'large empty band. Typography: left-align prose in a narrow column, measure about 55-75 ' +
  'characters per line; never stretch the lead across the page. Structure: present the ' +
  'controls legend as separate rows or cards (keycaps in a fixed label column plus one ' +
  'sentence each), never one paragraph or a wall of inline keycaps; card-style secondary ' +
  'panels. Craft: a restrained palette (one neutral background family, one accent), depth from ' +
  'gradients, inner shadows and highlights, only the focal object saturated. Simulated screens ' +
  'and pixel art: native pixel grid, integer bitmap font, integer upscaling, legible in every ' +
  "state; open on the product's own home or menu screen — a titled list of all its modes or " +
  'features with one row highlighted and soft-key labels — not a clock, blank or single-mode ' +
  'screen; match the real object or interface honestly from known reference details — ' +
  'proportions, casing silhouette, control layout and labels — never a generic lookalike. Use ' +
  'real <button> elements with aria-labels, full keyboard control and visible focus; make ' +
  'every requested feature complete and interactive: start/stop and pause/restart where they ' +
  'apply, clear/delete with confirmation, plus score or status feedback wherever the feature ' +
  'implies one. No external assets or CDN links; no TODOs or placeholders. Before replying, ' +
  'review the page as a screenshot and fix any empty band, over-long line, paragraph legend, ' +
  'grid-misaligned text, generic lookalike or competing accent. Keep the JSON reply format ' +
  'unchanged. Self-check: before finishing, score the page honestly 1-10 on each area — ' +
  'composition, hierarchy, legend as separate cards, reference fidelity including the default ' +
  'home/menu screen, craft, and fit at 1280/1440 and 390 wide — fix anything below 9, then ' +
  'finish. Optionally include the per-area scores in a top-level "selfScore" field; the patch ' +
  'parser ignores unknown fields.';

/** Simulated-screen/pixel-art paragraph from the measured variant C bar. */
const QUALITY_BAR_SIMULATED_SCREEN_CLAUSE =
  'Simulated screens and pixel art: native pixel grid, integer bitmap font, integer upscaling, ' +
  "legible in every state; open on the product's own home or menu screen — a titled list of " +
  'all its modes or features with one row highlighted and soft-key labels — not a clock, ' +
  'blank or single-mode screen; match the real object or interface honestly from known ' +
  'reference details — proportions, casing silhouette, control layout and labels — never a ' +
  'generic lookalike.';

/**
 * Generic create+HTML quality bar: the measured bar without the simulated-
 * screen/pixel-art paragraph and without the default home/menu item in the
 * self-check, so non-device pages are not nudged toward casing, soft-key menus
 * or clock screens.
 */
const ONESHOT_QUALITY_BAR_GENERIC = ONESHOT_QUALITY_BAR.replace(
  `${QUALITY_BAR_SIMULATED_SCREEN_CLAUSE} `,
  '',
).replace('reference fidelity including the default home/menu screen', 'reference fidelity');

/**
 * Task wording that requests a simulated screen, device or pixel art. Each
 * alternative requires screen/device context (simulated screen, pixel art,
 * retro phone, feature phone, smartwatch, brand name, ...) so a bare word like
 * "device", "console", "phone", "pager", "экран" or "устройство" does not
 * route an ordinary landing/docs/form page to the device quality bar.
 */
const SIMULATED_SCREEN_TASK_PATTERN = new RegExp(
  [
    // simulated/emulated screen, device, phone, console, display, ...
    '\\b(?:simulat|emulat)\\w*\\s+(?:(?:a|an|the|small|mini|pocket|retro|classic)\\s+)*(?:screen|display|device|phone|console|keypad|interface|pixel|hardware|gadget|handheld|watch)\\b',
    // pixel art / pixel screen / pixel grid / pixel-perfect display
    '\\bpixel[\\s-]?(?:art\\w*|screen|display|grid|graphics|perfect)\\b',
    // explicit device phrases: retro/feature/smart phones, handhelds, watches, brands
    '\\b(?:retro\\s+(?:phone|device|console|handheld|game|screen|computer|lcd|pager)|handheld\\s+(?:device|console|game|screen|phone)|feature[\\s-]?phone|smart[\\s-]?phone|flip[\\s-]?phone|cell[\\s-]?phone|mobile[\\s-]?phone|dumb[\\s-]?phone|smartwatch|digital[\\s-]?(?:watch|display|screen)|game[\\s-]?boy|game\\s+console|arcade\\s+(?:cabinet|machine)|android\\s+(?:phone|device|handset)|pager\\s+device|nokia|iphone|ipad|ipod|tamagotchi|walkman|discman)\\b',
    // Russian benchmark phrasing: pixel + screen near each other ("пиксельным экраном")
    'пиксел\\p{L}*[^.!?\\n]{0,30}экран',
    'экран\\p{L}*[^.!?\\n]{0,30}пиксел',
  ].join('|'),
  'iu',
);

function isSimulatedScreenTask(task: string | undefined): boolean {
  return typeof task === 'string' && SIMULATED_SCREEN_TASK_PATTERN.test(task);
}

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
 * Research-first discipline for greenfield UI/page creation: reproduce real
 * products/interfaces from authentic knowledge instead of inventing a generic
 * lookalike, apply established UI/UX, accessibility, responsive and SEO
 * practice, and self-check every requirement before replying. Task-agnostic
 * and measured in the Nokia 3310 round-2 benchmark (`variant C`,
 * `report_exact_next.json`, 98 words); gated with the quality bar below.
 */
export const ONESHOT_RESEARCH_FIRST =
  'Research-first: before coding, inspect the pack and existing patterns. When the task names ' +
  'a real product, device, brand, place or well-known interface, reproduce its authentic ' +
  'identity from real-world knowledge — true proportions, control layout and labels, palette, ' +
  'typography and default screen state — instead of a generic lookalike; if a detail is ' +
  'uncertain, follow the established convention or closest real reference rather than ' +
  'inventing. Apply UI/UX, accessibility (keyboard control, aria-labels, visible focus), ' +
  'responsive and SEO best practice; never ask the user questions you can answer yourself. ' +
  'Before replying, re-read every requirement, self-check your work and fix any gap.';

/**
 * Patch-mode system prompt for a pack: the base JSON contract, plus the
 * research-first discipline and quality bar (definition of done) only for
 * greenfield HTML page packs. Simulated-screen/device/pixel-art tasks get the
 * measured variant C bar; other create+HTML packs get the generic variant
 * (no simulated-screen paragraph or default home/menu self-check item). Edit
 * packs, non-UI scaffolding and answer mode keep the short base prompt. The
 * quality bar stays last so its final self-check / reply-format reminder ends
 * the instructions.
 */
export function buildOneshotSystemPrompt(
  pack: Pick<TaskPackOutput, 'mode' | 'files'> & { task?: string },
): string {
  if (!shouldIncludeQualityBar(pack)) return ONESHOT_SYSTEM_PROMPT;
  const bar = isSimulatedScreenTask(pack.task) ? ONESHOT_QUALITY_BAR : ONESHOT_QUALITY_BAR_GENERIC;
  return `${ONESHOT_SYSTEM_PROMPT} ${ONESHOT_RESEARCH_FIRST} ${bar}`;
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
