/**
 * Compact `--brief`-style summary for a focused work packet.
 *
 * The summary is a projection of the packet plus an optional run outcome. It
 * is deterministic, bounded in size, and never carries source text or raw
 * check logs: checks reduce to name/status/code/ms, usage to non-negative
 * integer token counts, and a failure to a single sanitized line.
 *
 * `keys` carries the packet hash plus the reuse and resume keys so a caller
 * can skip an identical packet (reuse) or continue an interrupted run
 * (resume) without re-reading the full packet.
 */
import type { WorkPacket, WorkPacketKeys } from './packing.js';
import type { SelectionStrategy } from './selection.js';

export const WORK_BRIEF_VERSION = 1 as const;

export const BRIEF_PREVIEW_LIMITS = {
  goal: 80,
  failure: 120,
} as const;

export interface WorkUsageInput {
  inputTokens?: number | null;
  outputTokens?: number | null;
  cachedInputTokens?: number | null;
}

export interface WorkUsageSummary {
  inputTokens: number | null;
  outputTokens: number | null;
  cachedInputTokens: number | null;
  /** input + output when both are known; otherwise the sum of known parts. */
  totalTokens: number | null;
}

export interface WorkCheckInput {
  name: string;
  ok?: boolean;
  code?: number | null;
  ms?: number | null;
  slot?: string | null;
}

export interface WorkCheckSummary {
  name: string;
  slot: string | null;
  status: 'ok' | 'fail' | 'unknown';
  code: number | null;
  ms: number | null;
}

export interface WorkOutcomeInput {
  ok: boolean;
  checks?: readonly WorkCheckInput[];
  usage?: WorkUsageInput | null;
  failure?: string | null;
}

export type WorkBriefResult = 'ok' | 'failed' | 'pending';

export interface WorkBriefSummary {
  version: typeof WORK_BRIEF_VERSION;
  profile: string;
  goal: string;
  result: WorkBriefResult;
  failure: string | null;
  strategy: SelectionStrategy;
  files: { selected: number; total: number; omitted: number };
  lines: { selected: number; total: number };
  tokens: { prompt: number; baseline: number; saved: number; savedPercent: number };
  checks: WorkCheckSummary[];
  usage: WorkUsageSummary | null;
  keys: WorkPacketKeys;
}

export interface BuildBriefSummaryOptions {
  /** Goal preview length (default `BRIEF_PREVIEW_LIMITS.goal`). */
  goalPreviewLength?: number;
}

function isNonNegativeInt(value: unknown): value is number {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0;
}

/** Collapse whitespace, drop control chars, and truncate with an ellipsis. */
export function previewText(raw: string, maxLength: number): string {
  const cleaned = raw
    .replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
  if (cleaned.length <= maxLength) return cleaned;
  if (maxLength <= 1) return cleaned.slice(0, Math.max(0, maxLength));
  return `${cleaned.slice(0, maxLength - 1)}…`;
}

/** Project usage onto bounded non-negative integers; unknown fields become null. */
export function normalizeUsage(usage: WorkUsageInput | null | undefined): WorkUsageSummary | null {
  if (!usage) return null;
  const inputTokens = isNonNegativeInt(usage.inputTokens) ? usage.inputTokens : null;
  const outputTokens = isNonNegativeInt(usage.outputTokens) ? usage.outputTokens : null;
  const cachedInputTokens = isNonNegativeInt(usage.cachedInputTokens)
    ? usage.cachedInputTokens
    : null;
  let totalTokens: number | null = null;
  if (inputTokens !== null && outputTokens !== null) totalTokens = inputTokens + outputTokens;
  else if (inputTokens !== null) totalTokens = inputTokens;
  else if (outputTokens !== null) totalTokens = outputTokens;
  return { inputTokens, outputTokens, cachedInputTokens, totalTokens };
}

function normalizeCheck(check: WorkCheckInput): WorkCheckSummary {
  const code = isNonNegativeInt(check.code) ? check.code : null;
  let status: WorkCheckSummary['status'];
  if (typeof check.ok === 'boolean') status = check.ok ? 'ok' : 'fail';
  else if (code !== null) status = code === 0 ? 'ok' : 'fail';
  else status = 'unknown';
  return {
    name: previewText(check.name, 64),
    slot: check.slot ? previewText(check.slot, 32) : null,
    status,
    code,
    ms: isNonNegativeInt(check.ms) ? check.ms : null,
  };
}

/**
 * Build the compact brief summary for a packet, optionally with the run
 * outcome (check results, token usage, failure line).
 */
export function buildBriefSummary(
  packet: WorkPacket,
  outcome?: WorkOutcomeInput | null,
  opts: BuildBriefSummaryOptions = {},
): WorkBriefSummary {
  const goalPreviewLength = opts.goalPreviewLength ?? BRIEF_PREVIEW_LIMITS.goal;
  const result: WorkBriefResult = outcome ? (outcome.ok ? 'ok' : 'failed') : 'pending';
  const checks = (outcome?.checks ?? []).map(normalizeCheck);
  const failure =
    outcome && !outcome.ok && typeof outcome.failure === 'string'
      ? previewText(outcome.failure, BRIEF_PREVIEW_LIMITS.failure)
      : null;

  return {
    version: WORK_BRIEF_VERSION,
    profile: packet.profile.name,
    goal: previewText(packet.goal, goalPreviewLength),
    result,
    failure,
    strategy: packet.selection.strategy,
    files: {
      selected: packet.stats.filesSelected,
      total: packet.stats.filesTotal,
      omitted: packet.stats.omittedFiles,
    },
    lines: { selected: packet.stats.linesSelected, total: packet.stats.linesTotal },
    tokens: {
      prompt: packet.stats.promptTokens,
      baseline: packet.stats.baselinePromptTokens,
      saved: packet.stats.savedTokens,
      savedPercent: packet.stats.savedPercent,
    },
    checks,
    usage: normalizeUsage(outcome?.usage),
    keys: { ...packet.keys },
  };
}

/** Short key form for display; full keys stay in the summary object. */
export function shortKey(key: string): string {
  return key.length <= 12 ? key : key.slice(0, 12);
}

function formatTokens(n: number): string {
  return `~${n}`;
}

function formatSavedPercent(savedPercent: number): string {
  if (savedPercent >= 0) return `${savedPercent}% saved`;
  return `${Math.abs(savedPercent)}% larger`;
}

function formatChecks(checks: readonly WorkCheckSummary[]): string | null {
  if (checks.length === 0) return null;
  const ok = checks.filter((check) => check.status === 'ok').length;
  const fail = checks.filter((check) => check.status === 'fail').length;
  const unknown = checks.length - ok - fail;
  const counts: string[] = [];
  if (ok > 0) counts.push(`${ok} ok`);
  if (fail > 0) counts.push(`${fail} failed`);
  if (unknown > 0) counts.push(`${unknown} unknown`);
  const names = checks.map((check) => {
    const mark = check.status === 'ok' ? 'ok' : check.status === 'fail' ? 'fail' : '?';
    const code = check.status === 'fail' && check.code !== null ? `(exit ${check.code})` : '';
    return `${check.name}:${mark}${code}`;
  });
  return `${counts.join(', ')} — ${names.join(', ')}`;
}

function formatUsage(usage: WorkUsageSummary | null): string | null {
  if (!usage) return null;
  const parts: string[] = [];
  parts.push(`in ${usage.inputTokens ?? '?'}`);
  parts.push(`out ${usage.outputTokens ?? '?'}`);
  if (usage.cachedInputTokens !== null && usage.cachedInputTokens > 0) {
    parts.push(`cached ${usage.cachedInputTokens}`);
  }
  parts.push(`total ${usage.totalTokens ?? '?'}`);
  return `usage: ${parts.join(', ')}`;
}

/** Multi-line brief report; each line is compact and deterministic. */
export function formatBriefSummaryLines(summary: WorkBriefSummary): string[] {
  const lines: string[] = [];
  const headline = `work-profile ${summary.profile} — ${summary.result}`;
  lines.push(summary.failure ? `${headline}: ${summary.failure}` : headline);
  lines.push(`goal: ${summary.goal}`);
  lines.push(
    `context: ${summary.strategy}, ${summary.files.selected}/${summary.files.total} files` +
      `${summary.files.omitted > 0 ? ` (${summary.files.omitted} omitted)` : ''}, ` +
      `${summary.lines.selected}/${summary.lines.total} lines, ` +
      `${formatTokens(summary.tokens.prompt)} tokens vs ${formatTokens(summary.tokens.baseline)} whole-profile ` +
      `(${formatSavedPercent(summary.tokens.savedPercent)})`,
  );
  const checks = formatChecks(summary.checks);
  if (checks) lines.push(`checks: ${checks}`);
  const usage = formatUsage(summary.usage);
  if (usage) lines.push(usage);
  lines.push(
    `keys: packet=${shortKey(summary.keys.packet)} reuse=${shortKey(summary.keys.reuse)} resume=${shortKey(summary.keys.resume)}`,
  );
  return lines;
}

/** Single-line `--brief` rendering of the summary. */
export function formatBriefSummary(summary: WorkBriefSummary): string {
  return formatBriefSummaryLines(summary).join(' · ');
}
