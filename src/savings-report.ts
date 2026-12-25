/**
 * The one number trace-mcp shows a user about itself: how much input token
 * spend it gave back to *this* install (TRA-1091).
 *
 * Every surface that prints that number — `trace savings`, `trace doctor`,
 * `GET /api/savings`, the desktop app — calls {@link buildSavingsReport} and
 * prints what it returns. There is deliberately no second computation
 * anywhere: the reason this feature exists at all is that the previous
 * published figure was `calls x constant` (TRA-880), and a figure with two
 * implementations is a figure that will drift back into that.
 *
 * Rules this module enforces, not the callers:
 *
 * 1. **Measured only.** Reads {@link PersistentSavings.measured}, never
 *    `total_tokens_saved`. The totals include the pre-TRA-880 guess and every
 *    call whose response was never counted; the measured block is incremented
 *    from measured response wire bytes converted via a zero-overhead chars/4
 *    estimate (0.250 tokens/char, reflecting the 0.220–0.368 ratio spread
 *    observed on o200k_base across the busiest tools in harness benchmarks).
 * 2. **Priced at the Opus reference rate.** Dollars are computed at
 *    {@link OPUS_PRICE_MODEL}'s input rate ($4.00/Mtok for claude-opus-5-5,
 *    the current Opus) so installs compare alike and the figure reflects
 *    what the saved tokens are worth on the model class coding agents
 *    actually run — not the cheapest published rate (Haiku), which
 *    understated the same tokens and read as noise. An explicit
 *    `TRACE_SAVINGS_MODEL`/`TRACE_MODEL` override still wins and is
 *    labelled as detected. The token and percent figures never depend on
 *    the price model.
 * 3. **Say "not enough data".** Below {@link MIN_MEASURED_CALLS} the report is
 *    `enough_data: false` and carries no savings figure. Printing a 0, or
 *    extrapolating from four calls, is worse than printing nothing.
 * 4. **Periods come from daily buckets.** Last-7/30/90-days figures and the
 *    daily series are summed from {@link PersistentSavings.measured_daily}.
 *    Stores written before daily tracking have an all-time aggregate but no
 *    buckets; their windowed periods report `tracked: false` ("unknown")
 *    rather than pretending the aggregate happened this week. A store whose
 *    daily tracking started *inside* the window (the common case right
 *    after the update that introduced buckets: a 26k-call all-time total
 *    next to a 7-day window holding two days of data) reports
 *    `partial: true` with `tracked_from`, so surfaces can say "recorded
 *    since <date>" instead of a bare "not enough calls in this period".
 *
 * The baseline half is still `RAW_COST_ESTIMATES` — hand-written, unvalidated,
 * and named as such on every surface. See `docs/perf/response-tokens.md`.
 */

import { isGuardHookInstalled } from './init/hooks.js';
import {
  loadPersistentSavings,
  measuredDayKey,
  type MeasuredDaily,
  type MeasuredSavings,
  type PersistentSavings,
} from './savings.js';
import { buildValueMetrics, type ValueMetrics } from './value-metrics.js';

/**
 * The reference model dollars are priced at: Claude Opus input rate,
 * $4.00 per million input tokens (claude-opus-5-5, the current Opus since
 * 2026-09-22; replaced claude-opus-4-6 at $5.00 when 5.5 shipped $1
 * cheaper). This is the rate the saved tokens would have cost on the
 * model class most coding-agent sessions run, and the common yardstick
 * every install is compared at.
 */
export const OPUS_PRICE_MODEL = 'claude-opus-5-5';
export const OPUS_PRICE_PER_MTOK_USD = 4.0;

/**
 * Measured calls below which the report refuses to state a figure. Small
 * enough that a normal afternoon clears it, large enough that one unlucky
 * `get_dead_code` doesn't define the install's ratio.
 */
export const MIN_MEASURED_CALLS = 25;

export const METHODOLOGY_URL = 'https://trace-mcp.com/perf/response-tokens/';

/**
 * Probe whether the PreToolUse redirect (guard hook) is wired into any
 * Claude-family global settings. A probe failure reads as "no redirect",
 * never as a report failure (TRA-1698).
 */
export function detectRedirectActive(): boolean {
  try {
    return isGuardHookInstalled('.claude') || isGuardHookInstalled('.claw');
  } catch {
    return false;
  }
}

export interface DetectedModelInfo {
  model: string;
  price_per_mtok_usd: number;
  /** 'detected' = explicit env override; 'reference' = the default Opus rate. */
  source: 'detected' | 'reference';
}

export interface BuildSavingsReportOptions {
  modelInfo?: DetectedModelInfo;
  envModel?: string;
  /** Override the PreToolUse-redirect probe (tests / daemon). Omit to probe disk. */
  redirectActive?: boolean;
  /** "Today" for windowed periods (tests). Defaults to the current date (UTC). */
  now?: Date;
  /**
   * Include the per-day chart series (`daily`/`daily_since`). Default false:
   * the series exists for the app chart (`GET /api/savings` passes true);
   * MCP tool payloads carry the aggregates and period sums only, so a year
   * of daily history never lands in an agent's context unasked.
   */
  includeDaily?: boolean;
  /**
   * Include the app's value block (measured vs estimated tokens, calls saved,
   * packs used, verify_patch results, per-tool breakdown). Off by default so
   * CLI/tool callers that only print the figure don't scan task_packs.
   */
  includeValue?: boolean;
  /** Override task_packs directory for tests (used with `includeValue`). */
  packsDir?: string;
}

export type SavingsPeriodId = '7d' | '30d' | '90d' | 'all';

export interface SavingsPeriod {
  id: SavingsPeriodId;
  /** Window length in days, or null for all time. */
  days: number | null;
  enough_data: boolean;
  /** False for windowed periods on a legacy store with no daily buckets. */
  tracked: boolean;
  /**
   * True when daily tracking began after this window opened, so the
   * window's figures cover only part of it. The calls before
   * {@link tracked_from} are in the all-time aggregate but were never
   * bucketed by day. Always false for `all`.
   */
  partial: boolean;
  /** First day with daily buckets, or null when no daily tracking exists. */
  tracked_from: string | null;
  calls: number;
  baseline_tokens: number;
  response_tokens: number;
  tokens_saved: number;
  /** Share of the period's baseline given back, 1 decimal. */
  reduction_pct: number;
  /** `tokens_saved` at the report's price rate. */
  usd_saved: number;
}

export interface SavingsDay {
  /** UTC date, `YYYY-MM-DD`. */
  date: string;
  calls: number;
  baseline_tokens: number;
  response_tokens: number;
  tokens_saved: number;
  reduction_pct: number;
}

export interface SavingsReport {
  /** False when this install has too few measured calls to state anything. */
  enough_data: boolean;
  /** Measured calls behind the figure. Present even when `enough_data` is false. */
  calls: number;
  /** Calls recorded but never scored against a real response — excluded above. */
  unmeasured_calls: number;
  /** Estimated tokens the same questions would have cost as raw reads. */
  baseline_tokens: number;
  /** Estimated tokens trace-mcp's responses cost (chars/4 heuristic on wire text). */
  response_tokens: number;
  /** `baseline_tokens - response_tokens`, floored per call at zero. */
  tokens_saved: number;
  /** Share of the baseline given back, 1 decimal. */
  reduction_pct: number;
  /** `tokens_saved` at {@link price_per_mtok_usd} (the Opus reference rate unless overridden). */
  usd_saved: number;
  /** Back-compat alias of `usd_saved` for older readers of this report. */
  usd_saved_floor: number;
  price_model: string;
  price_per_mtok_usd: number;
  /** 'detected' when priced at an explicit env override, else 'reference' (Opus). */
  model_source: 'detected' | 'reference';
  /** ISO date of the first recorded session, or null when the store is empty. */
  since: string | null;
  /** Why the baseline is an estimate and the dollars are a floor. */
  methodology_url: string;
  /**
   * Whether the PreToolUse redirect (guard hook) is wired in. False means the
   * figure counts only voluntary trace-mcp calls while agents still read files
   * directly — a floor, not the loop's result (TRA-1698).
   */
  redirect_active: boolean;
  /** Windowed + all-time slices. `all` mirrors the top-level fields. */
  periods: SavingsPeriod[];
  /** Measured slice per UTC day, ascending. Empty on stores predating daily tracking. */
  daily: SavingsDay[];
  /** First day with daily buckets, or null when daily tracking has not started. */
  daily_since: string | null;
  /**
   * UTC date (`YYYY-MM-DD`) the windowed periods were aggregated as of. The
   * app builds its chart window ending on this date — not on the renderer's
   * current date — so switching periods after midnight without a refresh
   * cannot shift the chart a day past the totals it displays.
   */
  as_of: string;
  /** The {@link MIN_MEASURED_CALLS} gate behind every `enough_data` flag above. */
  min_measured_calls: number;
  /** App-only value block (packs, verify results, per-tool). Present when `includeValue` is set. */
  value?: ValueMetrics;
  /** Set when `enough_data` is false — the sentence to show instead of a number. */
  reason?: string;
}

/**
 * Resolves standard published input token price in USD per million tokens for a model.
 * Returns null if the model is unrecognized.
 */
export function resolveModelInputPrice(model: string): number | null {
  if (!model || typeof model !== 'string') return null;
  const m = model.toLowerCase().trim();
  // Claude Fable: 5.2 is $8.00/Mtok; 5 / 5.1 were $10.00/Mtok.
  if (m.includes('fable')) return m.includes('fable-5-2') ? 8.0 : 10.0;
  // Claude Opus: 5.5 is $4.00/Mtok (since 2026-09-22); 5 and 4.5–4.8 are
  // $5.00/Mtok; the retired Opus 4 / 4.1 were $15.00/Mtok.
  if (m.includes('opus')) {
    if (m.includes('opus-5-5')) return 4.0;
    if (m.includes('opus-4-1') || m.includes('opus-4-2025')) return 15.0;
    return 5.0;
  }
  // Claude Sonnet: 5 / 5.5 are $2.00/Mtok; 4.x was $3.00/Mtok.
  if (m.includes('sonnet')) return m.includes('sonnet-5') ? 2.0 : 3.0;
  // Claude Haiku: 5.5 is $0.10/Mtok for prompts up to 100k tokens and
  // $0.50/Mtok above that — coding-agent prompts are routinely past 100k,
  // and a single detected rate has to pick one tier, so it prices at the
  // long-context rate. 4.5 was a flat $1.00/Mtok.
  if (m.includes('haiku')) return m.includes('haiku-5-5') ? 0.5 : 1.0;
  // OpenAI mini
  if (m.includes('gpt-4o-mini')) return 0.15;
  // OpenAI 4o / 4.5
  if (m.includes('gpt-4o')) return 2.5;
  if (m.includes('gpt-4.5')) return 75.0;
  // OpenAI reasoning
  if (m.includes('o3-mini') || m.includes('o1-mini')) return 1.1;
  if (m.includes('o1') || m.includes('o3')) return 15.0;
  // DeepSeek
  if (m.includes('deepseek-r1') || m.includes('deepseek-reasoner')) return 0.55;
  if (m.includes('deepseek')) return 0.27;
  // Gemini
  if (m.includes('gemini') && m.includes('flash')) return 0.075;
  if (m.includes('gemini') && m.includes('pro')) return 1.25;
  // GLM
  if (m.includes('glm') && m.includes('flash')) return 0.1;
  if (m.includes('glm')) return 1.0;

  return null;
}

/**
 * The model dollars are priced at. An explicit `TRACE_SAVINGS_MODEL` /
 * `TRACE_MODEL` override wins (source 'detected'); otherwise the Opus
 * reference rate (`claude-opus-5-5`, $4.00/Mtok) — the yardstick every
 * install is compared at, instead of the cheapest Haiku floor.
 */
export function detectActiveModel(options?: { envModel?: string }): DetectedModelInfo {
  const envModel = options?.envModel ?? process.env.TRACE_SAVINGS_MODEL ?? process.env.TRACE_MODEL;
  if (envModel && envModel.trim().length > 0) {
    const trimmed = envModel.trim();
    const price = resolveModelInputPrice(trimmed);
    // An override we cannot price must not be labelled as that model's rate
    // while quietly charging Opus dollars — fall back to the reference record.
    if (price === null) {
      return {
        model: OPUS_PRICE_MODEL,
        price_per_mtok_usd: OPUS_PRICE_PER_MTOK_USD,
        source: 'reference',
      };
    }
    return { model: trimmed, price_per_mtok_usd: price, source: 'detected' };
  }
  return {
    model: OPUS_PRICE_MODEL,
    price_per_mtok_usd: OPUS_PRICE_PER_MTOK_USD,
    source: 'reference',
  };
}

function reductionPct(saved: number, baseline: number): number {
  return baseline > 0 ? Math.round((saved / baseline) * 1000) / 10 : 0;
}

function usdFor(tokensSaved: number, pricePerMtok: number): number {
  return Math.round((tokensSaved / 1_000_000) * pricePerMtok * 100) / 100;
}

/** UTC day key `daysAgo` days before `now` — the inclusive window start for a period. */
function windowStart(now: Date, days: number): string {
  return measuredDayKey(new Date(now.getTime() - (days - 1) * 86_400_000));
}

function periodFromMeasured(
  id: SavingsPeriodId,
  days: number | null,
  m: MeasuredSavings,
  tracked: boolean,
  pricePerMtok: number,
  coverage: { partial: boolean; trackedFrom: string | null } = {
    partial: false,
    trackedFrom: null,
  },
): SavingsPeriod {
  return {
    id,
    days,
    enough_data: tracked && m.calls >= MIN_MEASURED_CALLS,
    tracked,
    partial: coverage.partial,
    tracked_from: coverage.trackedFrom,
    calls: m.calls,
    baseline_tokens: m.raw_tokens,
    response_tokens: m.actual_tokens,
    tokens_saved: m.tokens_saved,
    reduction_pct: reductionPct(m.tokens_saved, m.raw_tokens),
    usd_saved: usdFor(m.tokens_saved, pricePerMtok),
  };
}

/**
 * Build the report from a persistent store. Pass `null`/omit to read
 * `~/.trace/savings.json`.
 */
export function buildSavingsReport(
  store: PersistentSavings | null = loadPersistentSavings(),
  options?: BuildSavingsReportOptions,
): SavingsReport {
  const measured: MeasuredSavings = store?.measured ?? {
    calls: 0,
    tokens_saved: 0,
    raw_tokens: 0,
    actual_tokens: 0,
  };
  const totalCalls = store?.total_calls ?? 0;
  const modelInfo = options?.modelInfo ?? detectActiveModel({ envModel: options?.envModel });

  const priceModel = modelInfo.model;
  const pricePerMtok = modelInfo.price_per_mtok_usd;
  const modelSource = modelInfo.source;
  const redirectActive = options?.redirectActive ?? detectRedirectActive();
  const now = options?.now ?? new Date();

  const usdSaved = usdFor(measured.tokens_saved, pricePerMtok);

  const dailyMap: MeasuredDaily = store?.measured_daily ?? {};
  const daily: SavingsDay[] = Object.keys(dailyMap)
    .sort()
    .map((date) => {
      const d = dailyMap[date] as MeasuredSavings;
      return {
        date,
        calls: d.calls,
        baseline_tokens: d.raw_tokens,
        response_tokens: d.actual_tokens,
        tokens_saved: d.tokens_saved,
        reduction_pct: reductionPct(d.tokens_saved, d.raw_tokens),
      };
    });
  const tracked = daily.length > 0;

  const sumWindow = (days: number): MeasuredSavings => {
    const start = windowStart(now, days);
    const acc: MeasuredSavings = { calls: 0, tokens_saved: 0, raw_tokens: 0, actual_tokens: 0 };
    for (const day of daily) {
      if (day.date < start) continue;
      acc.calls += day.calls;
      acc.raw_tokens += day.baseline_tokens;
      acc.actual_tokens += day.response_tokens;
      acc.tokens_saved += day.tokens_saved;
    }
    return acc;
  };

  const dailySince = daily[0]?.date ?? null;
  // A window is partial when daily tracking began after the window opened:
  // its sums silently cover only the days since `dailySince`, while the
  // all-time aggregate holds the installs' whole history. Naming that on
  // the period is what stops "16 of 25" reading as "you barely use it".
  const windowPeriod = (id: SavingsPeriodId, days: number): SavingsPeriod => {
    const start = windowStart(now, days);
    return periodFromMeasured(id, days, sumWindow(days), tracked, pricePerMtok, {
      partial: tracked && dailySince !== null && dailySince > start,
      trackedFrom: dailySince,
    });
  };

  const periods: SavingsPeriod[] = [
    windowPeriod('7d', 7),
    windowPeriod('30d', 30),
    windowPeriod('90d', 90),
    periodFromMeasured('all', null, measured, true, pricePerMtok, {
      partial: false,
      trackedFrom: dailySince,
    }),
  ];

  const base = {
    calls: measured.calls,
    unmeasured_calls: Math.max(0, totalCalls - measured.calls),
    baseline_tokens: measured.raw_tokens,
    response_tokens: measured.actual_tokens,
    tokens_saved: measured.tokens_saved,
    reduction_pct: reductionPct(measured.tokens_saved, measured.raw_tokens),
    usd_saved: usdSaved,
    usd_saved_floor: usdSaved,
    price_model: priceModel,
    price_per_mtok_usd: pricePerMtok,
    model_source: modelSource,
    since: store?.first_session ?? null,
    methodology_url: METHODOLOGY_URL,
    redirect_active: redirectActive,
    periods,
    daily: options?.includeDaily ? daily : [],
    daily_since: options?.includeDaily ? (daily[0]?.date ?? null) : null,
    as_of: measuredDayKey(now),
    min_measured_calls: MIN_MEASURED_CALLS,
    ...(options?.includeValue
      ? { value: buildValueMetrics(store, { packsDir: options.packsDir }) }
      : {}),
  };

  if (measured.calls < MIN_MEASURED_CALLS) {
    return {
      ...base,
      enough_data: false,
      reason:
        totalCalls > measured.calls
          ? `Not enough measured calls yet (${measured.calls} of ${MIN_MEASURED_CALLS}). ${base.unmeasured_calls} earlier calls were recorded before responses were measured and are not counted.`
          : `Not enough measured calls yet (${measured.calls} of ${MIN_MEASURED_CALLS}). Use trace-mcp from your agent for a while and check back.`,
    };
  }

  return { ...base, enough_data: true };
}

const fmt = (n: number) => n.toLocaleString('en-US');

/** Human-readable block for `trace savings` and `trace doctor`. */
export function formatSavingsReport(r: SavingsReport): string {
  if (!r.enough_data) {
    return `Token savings: not enough data yet.\n  ${r.reason}\n  Method: ${r.methodology_url}`;
  }
  const since = r.since ? ` since ${r.since.slice(0, 10)}` : '';
  const priceExplanation =
    r.model_source === 'detected'
      ? `"At least": dollars priced at detected ${r.price_model} ($${r.price_per_mtok_usd.toFixed(2)}/Mtok input)`
      : `"At least": dollars priced at the Opus reference rate ${r.price_model} ($${r.price_per_mtok_usd.toFixed(2)}/Mtok input)`;

  const windowLines = (r.periods ?? [])
    .filter((p) => p.id !== 'all' && p.tracked && p.enough_data)
    .map(
      (p) =>
        `  Last ${p.days} days: ${p.reduction_pct}% fewer input tokens (at least ${fmt(p.tokens_saved)} tokens, ~$${p.usd_saved.toFixed(2)}).` +
        (p.partial && p.tracked_from
          ? ` Daily tracking began ${p.tracked_from}, so this window is partial.`
          : ''),
    );

  // A window daily tracking only just started covering has no figure to
  // print, but silence reads as "no usage" — say what the window actually
  // holds and where the rest of the history lives (the all-time line above).
  const partialLines = (r.periods ?? [])
    .filter((p) => p.id !== 'all' && p.tracked && p.partial && !p.enough_data)
    .map(
      (p) =>
        `  Last ${p.days} days: daily tracking began ${p.tracked_from} — ${fmt(p.calls)} measured calls recorded so far; earlier calls are in the all-time figure above, not broken down by day.`,
    );

  return [
    `Token savings${since}: ${r.reduction_pct}% fewer input tokens — at least ${fmt(r.tokens_saved)} tokens (~$${r.usd_saved.toFixed(2)} at ${r.price_model} $${r.price_per_mtok_usd.toFixed(2)}/Mtok input)`,
    `  ${fmt(r.calls)} measured tool calls: ${fmt(r.response_tokens)} tokens returned against a ${fmt(r.baseline_tokens)}-token file-reading baseline — ${r.reduction_pct}% less.`,
    ...windowLines,
    ...partialLines,
    `  ${priceExplanation}; baseline is estimated, responses use chars/4 (~0.25 tokens/char; harness ratio spread 0.220–0.368).`,
    r.unmeasured_calls > 0
      ? `  ${fmt(r.unmeasured_calls)} calls are excluded — recorded before their responses were measured.`
      : null,
    !r.redirect_active
      ? `  Without the PreToolUse redirect hook this is a floor: agents still read files directly. Run \`trace-mcp setup-hooks --global\` to close the loop.`
      : null,
    `  Method: ${r.methodology_url}`,
  ]
    .filter((l): l is string => l !== null)
    .join('\n');
}
