/**
 * Usage savings — what trace-mcp gave back to this install (TRA-1091).
 *
 * The screen leads with the percent of input tokens saved, then the tokens
 * and dollars at the Opus reference rate, over a selectable period (last
 * 7/30/90 days or all time) with a per-day chart. Eleven free tools measure
 * what an agent *spends*; none shows what anything gave back, and trace-mcp
 * had the number and showed it to nobody — it went into the usage ping and
 * stopped there.
 *
 * The renderer computes nothing about savings itself. `GET /api/savings`
 * returns `src/savings-report.ts`'s report — periods, daily series and all —
 * and every field below is printed from it, because the reason this screen
 * exists is that the previous figure was `calls x constant` (TRA-880) and a
 * second implementation is how that comes back. The only arithmetic here is
 * shaping the daily series into chart points (zero-filling a window,
 * grouping old days by week), which never changes a printed total.
 *
 * States, all designed, none of them a spinner:
 *   loading        — skeleton rows at the final geometry
 *   enough_data    — the figure for the selected period, its parts, its chart
 *   !enough_data   — an empty state that says "not enough measured calls yet"
 *                    and prints no number. Not a zero, not an extrapolation.
 * A windowed period on a store that predates daily tracking reads as
 * untracked ("recorded from now on"), never as a zero week.
 */
import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { DaemonDownPane } from '../components/DaemonDownPane';
import { InfoNote } from '../components/InfoNote';
import { PerToolChart } from '../components/PerToolChart';
import { ValueMetricTile } from '../components/ValueMetricTile';
import { daemonFetch, BASE } from '../daemon-fetch';
import { useDaemon } from '../hooks/useDaemon';
import { compactNumber, formatNumber } from '../i18n/format';
import {
  Button,
  Card,
  EmptyState,
  ListRow,
  Section,
  SegmentedControl,
  SkeletonRows,
  Toolbar,
} from '../lattice/ui';
import { useUsefulPaint } from '../perf';

type PeriodId = '7d' | '30d' | '90d' | 'all';

interface SavingsPeriod {
  id: PeriodId;
  days: number | null;
  enough_data: boolean;
  tracked: boolean;
  /** Daily tracking began inside this window (older daemon: absent). */
  partial?: boolean;
  /** First day with daily buckets. */
  tracked_from?: string | null;
  calls: number;
  baseline_tokens: number;
  response_tokens: number;
  tokens_saved: number;
  reduction_pct: number;
  usd_saved: number;
}

interface SavingsDay {
  date: string;
  calls: number;
  baseline_tokens: number;
  response_tokens: number;
  tokens_saved: number;
  reduction_pct: number;
}

export interface ValueToolRow {
  tool: string;
  calls: number;
  tokens_saved: number;
  share_pct: number;
}

export interface ValueMetrics {
  measured_tokens_saved: number;
  estimated_tokens_saved: number;
  measured_calls: number;
  packs_used: number;
  packs_verified: number;
  verify_passed: number;
  verify_failed: number;
  verify_attempts: number;
  per_tool: ValueToolRow[];
}

export interface SavingsReport {
  enough_data: boolean;
  calls: number;
  unmeasured_calls: number;
  baseline_tokens: number;
  response_tokens: number;
  tokens_saved: number;
  reduction_pct: number;
  usd_saved?: number;
  usd_saved_floor: number;
  price_model: string;
  price_per_mtok_usd: number;
  model_source?: string;
  since: string | null;
  methodology_url: string;
  redirect_active?: boolean;
  reason?: string;
  /** Absent on an older daemon — synthesized from the top-level fields below. */
  periods?: SavingsPeriod[];
  daily?: SavingsDay[];
  daily_since?: string | null;
  /** UTC date the server aggregated the periods as of — the chart window ends here. Absent on an older daemon. */
  as_of?: string;
  min_measured_calls?: number;
  /** App-only value block (packs, verify_patch, per-tool). Absent on an older daemon. */
  value?: ValueMetrics;
}

/**
 * The report's periods, or — against a daemon from before periods existed —
 * the single all-time slice synthesized from the top-level fields. Windowed
 * periods cannot be synthesized (the aggregate does not know its own dates),
 * so an old daemon simply has no 7/30/90-day choices to offer.
 */
export function periodsOf(r: SavingsReport): SavingsPeriod[] {
  if (r.periods && r.periods.length > 0) return r.periods;
  return [
    {
      id: 'all',
      days: null,
      enough_data: r.enough_data,
      tracked: true,
      calls: r.calls,
      baseline_tokens: r.baseline_tokens,
      response_tokens: r.response_tokens,
      tokens_saved: r.tokens_saved,
      reduction_pct: r.reduction_pct,
      usd_saved: r.usd_saved ?? r.usd_saved_floor,
    },
  ];
}

const WINDOW_ORDER: PeriodId[] = ['7d', '30d', '90d'];

/**
 * When daily tracking began inside this period, the date it began — the
 * period's figures cover only the days since then. Null for fully covered
 * windows, untracked windows, and daemons predating the flag.
 */
export function partialSince(p: SavingsPeriod): string | null {
  return p.partial && p.tracked_from ? p.tracked_from : null;
}

/** The shortest window with enough measured calls, else all time. */
export function defaultPeriodId(periods: SavingsPeriod[]): PeriodId {
  for (const id of WINDOW_ORDER) {
    const p = periods.find((x) => x.id === id);
    if (p?.tracked && p.enough_data) return id;
  }
  return 'all';
}

export interface ChartPoint {
  date: string;
  tokens_saved: number;
}

/** Every day of an N-day window ending `todayKey`, zero-filled where unmeasured. */
export function windowedPoints(
  daily: SavingsDay[],
  days: number,
  todayKey: string,
): ChartPoint[] {
  const byDate = new Map(daily.map((d) => [d.date, d.tokens_saved]));
  const end = Date.parse(`${todayKey}T00:00:00Z`);
  const points: ChartPoint[] = [];
  for (let i = days - 1; i >= 0; i--) {
    const date = new Date(end - i * 86_400_000).toISOString().slice(0, 10);
    points.push({ date, tokens_saved: byDate.get(date) ?? 0 });
  }
  return points;
}

/** Monday (UTC) of the calendar week containing a `YYYY-MM-DD` day key. */
function utcMondayKey(dateKey: string): string {
  const date = new Date(`${dateKey}T00:00:00Z`);
  date.setUTCDate(date.getUTCDate() - ((date.getUTCDay() + 6) % 7));
  return date.toISOString().slice(0, 10);
}

/**
 * Daily points for the all-time chart. Past `maxPoints` days the bars group
 * by UTC calendar week — a year of daily bars is noise; a year of weekly
 * bars is a trend, and every bar then measures the week the UI claims,
 * gaps in measurement notwithstanding. Bars are labelled by their Monday.
 */
export function bucketizeDaily(daily: SavingsDay[], maxPoints = 93): ChartPoint[] {
  if (daily.length <= maxPoints) {
    return daily.map((d) => ({ date: d.date, tokens_saved: d.tokens_saved }));
  }
  const byWeek = new Map<string, ChartPoint>();
  for (const d of daily) {
    const monday = utcMondayKey(d.date);
    const cur = byWeek.get(monday) ?? { date: monday, tokens_saved: 0 };
    cur.tokens_saved += d.tokens_saved;
    byWeek.set(monday, cur);
  }
  return [...byWeek.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([, point]) => point);
}

/**
 * Which hero subline names the pricing basis. Only a `reference` source may
 * call the rate Opus — an older daemon's `fallback` response still carries
 * its Haiku floor figure, and a dev build can read one, so anything that is
 * not `detected`/`reference` gets the neutral wording that just prints the
 * reported model and rate.
 */
export function heroCopyKey(modelSource: string | undefined): string {
  if (modelSource === 'detected') return 'heroUsdDetected';
  if (modelSource === 'reference') return 'heroUsd';
  return 'heroUsdLegacy';
}

export function Savings() {
  const { t } = useTranslation('savings');
  const { restarting, restartDaemon } = useDaemon();
  const [report, setReport] = useState<SavingsReport | null>(null);
  const [failed, setFailed] = useState(false);
  const [scrolled, setScrolled] = useState(false);
  const [chosen, setChosen] = useState<PeriodId | null>(null);

  const load = useCallback(async () => {
    try {
      const res = await daemonFetch(`${BASE}/api/savings`);
      if (!res.ok) throw new Error(String(res.status));
      setReport((await res.json()) as SavingsReport);
      setFailed(false);
    } catch {
      setFailed(true);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useUsefulPaint('savings', report !== null || failed);

  const periodId: PeriodId =
    chosen ?? (report ? defaultPeriodId(periodsOf(report)) : 'all');

  return (
    <div className="flex flex-col h-full min-h-0">
      <Toolbar scrolled={scrolled} className="gap-3">
        <h2
          className="flex-1 min-w-0 text-[15px] leading-5 font-semibold truncate"
          style={{ color: 'var(--label)', letterSpacing: '-0.01em' }}
        >
          {t('title')}
        </h2>
        <Button
          variant="icon"
          icon="refresh"
          onClick={() => void load()}
          aria-label={t('refresh')}
          title={t('refresh')}
        />
      </Toolbar>

      <div
        className="flex-1 overflow-auto"
        onScroll={(e) => setScrolled((e.target as HTMLElement).scrollTop > 0)}
      >
        {failed ? (
          <div className="flex items-center justify-center h-full">
            <DaemonDownPane restarting={restarting} onRestart={() => void restartDaemon()} />
          </div>
        ) : (
          <div className="flex flex-col gap-6 px-4 py-4 mx-auto w-full" style={{ maxWidth: 640 }}>
            {report === null ? (
              <Card>
                <SkeletonRows rows={5} />
              </Card>
            ) : report.enough_data ? (
              <SavingsFigure
                report={report}
                periodId={periodId}
                onPeriodChange={setChosen}
              />
            ) : (
              <EmptyState
                icon="savings"
                title={t('notEnoughTitle')}
                subtitle={report.reason ?? t('notEnoughSubtitle')}
              >
                <div className="flex flex-col items-center gap-2 px-4 pb-2">
                  <p
                    className="text-[13px] leading-[18px] tabular-nums"
                    style={{ color: 'var(--label)', margin: 0 }}
                  >
                    {t('notEnoughCount', {
                      calls: formatNumber(report.calls),
                      min: formatNumber(report.min_measured_calls ?? 25),
                    })}
                  </p>
                  <div className="max-w-[420px] text-left">
                    <InfoNote>{t('notEnoughHow')}</InfoNote>
                  </div>
                  {report.methodology_url && (
                    <Button
                      size="small"
                      onClick={() => window.open(report.methodology_url, '_blank')}
                    >
                      {t('methodLink')}
                    </Button>
                  )}
                </div>
              </EmptyState>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function SavingsFigure({
  report: r,
  periodId,
  onPeriodChange,
}: {
  report: SavingsReport;
  periodId: PeriodId;
  onPeriodChange: (id: PeriodId) => void;
}) {
  const { t } = useTranslation('savings');
  const periods = useMemo(() => periodsOf(r), [r]);
  const period =
    periods.find((p) => p.id === periodId) ?? periods[periods.length - 1];
  const daily = useMemo(() => r.daily ?? [], [r]);

  const periodOptions = useMemo(
    () =>
      periods.map((p) => ({
        value: p.id,
        label:
          p.id === '7d'
            ? t('period7d')
            : p.id === '30d'
              ? t('period30d')
              : p.id === '90d'
                ? t('period90d')
                : t('periodAll'),
      })),
    [periods, t],
  );

  const selector = periods.length > 1 && (
    <div className="flex justify-end">
      <SegmentedControl
        options={periodOptions}
        value={period?.id ?? 'all'}
        onChange={onPeriodChange}
        aria-label={t('periodLabel')}
      />
    </div>
  );

  if (!period?.enough_data) {
    const since = period ? partialSince(period) : null;
    return (
      <>
        {selector}
        <Card>
          <p
            className="px-4 py-4 text-[13px] leading-[18px]"
            style={{ color: 'var(--label-secondary)' }}
          >
            {period?.tracked
              ? since
                ? // Daily tracking is younger than this window: the honest
                  // sentence is when recording started and where the rest
                  // of the history is — not a bare call count that reads
                  // as near-zero usage on a heavily used install.
                  t('periodPartial', {
                    date: since,
                    calls: formatNumber(period.calls),
                    allCalls: formatNumber(r.calls),
                  })
                : t('periodNotEnough', {
                    calls: formatNumber(period?.calls ?? 0),
                    min: formatNumber(r.min_measured_calls ?? 25),
                  })
              : t('chartEmpty')}
          </p>
        </Card>
        <ValueSection report={r} />
        <MethodSection report={r} />
      </>
    );
  }

  const usd = period.usd_saved;
  const chart = chartPointsFor(period, daily, r.as_of);
  const weekly = period.id === 'all' && daily.length > 93;

  return (
    <>
      {selector}

      {/* The figure. One idea: the percent saved, then tokens and dollars at
          the Opus reference rate. */}
      <Card>
        <div className="flex flex-col gap-1 px-4 py-4">
          <span
            className="text-[11px] leading-[13px] font-semibold"
            style={{ color: 'var(--label-secondary)' }}
          >
            {t('heroLabel')}
          </span>
          <span
            className="text-[32px] leading-9 font-semibold tabular-nums"
            style={{ color: 'var(--label)', letterSpacing: '-0.01em' }}
          >
            {t('heroValue', { pct: formatNumber(period.reduction_pct) })}
          </span>
          <span className="text-[13px] leading-4" style={{ color: 'var(--label-secondary)' }}>
            {t(heroCopyKey(r.model_source), {
              tokens: compactNumber(period.tokens_saved),
              usd: `$${usd.toFixed(2)}`,
              model: r.price_model,
              rate: `$${r.price_per_mtok_usd.toFixed(2)}`,
            })}
          </span>
        </div>
      </Card>

      {partialSince(period) && (
        <p
          className="text-[11px] leading-[15px] px-1"
          style={{ color: 'var(--label-secondary)' }}
        >
          {t('periodPartialFigure', { date: partialSince(period) })}
        </p>
      )}

      <ValueSection report={r} />

      {/* The trend — tokens saved per day in the selected period. */}
      <Section title={t('sectionTrend')}>
        <Card>
          {chart.length > 0 ? (
            <div className="px-3 pt-3 pb-2">
              <div className="flex items-center gap-1.5 mb-1.5">
                <span
                  aria-hidden="true"
                  className="inline-block rounded-sm"
                  style={{ width: 8, height: 8, background: 'var(--accent)' }}
                />
                <span
                  className="text-[11px] leading-[15px]"
                  style={{ color: 'var(--label-secondary)' }}
                >
                  {t('chartTrendLegend')}
                </span>
              </div>
              <SavingsChart points={chart} label={t('sectionTrend')} />
              <div
                className="flex justify-between text-[11px] leading-[15px] tabular-nums"
                style={{ color: 'var(--label-secondary)' }}
              >
                <span>{chart[0]?.date}</span>
                <span>{chart[chart.length - 1]?.date}</span>
              </div>
              {(weekly || r.daily_since) && (
                <div
                  className="flex justify-between text-[11px] leading-[15px]"
                  style={{ color: 'var(--label-secondary)' }}
                >
                  <span>{weekly ? t('chartWeekly') : ''}</span>
                  <span>
                    {r.daily_since ? t('dailySince', { date: r.daily_since }) : ''}
                  </span>
                </div>
              )}
            </div>
          ) : (
            <p
              className="px-4 py-4 text-[13px] leading-[18px]"
              style={{ color: 'var(--label-secondary)' }}
            >
              {t('chartEmpty')}
            </p>
          )}
        </Card>
      </Section>

      {/* Compared to what — the subtraction, spelled out for this period. */}
      <Section title={t('sectionBreakdown')}>
        <Card>
          <ListRow label={t('rowBaseline')} value={compactNumber(period.baseline_tokens)} />
          <ListRow label={t('rowReturned')} value={compactNumber(period.response_tokens)} />
          <ListRow label={t('rowReduction')} value={`${formatNumber(period.reduction_pct)}%`} />
          <ListRow label={t('rowCalls')} value={formatNumber(period.calls)} />
          <ListRow
            label={t('rowPricedAt')}
            value={`${r.price_model} · $${r.price_per_mtok_usd.toFixed(2)}/Mtok`}
          />
          {r.redirect_active !== undefined && (
            <ListRow
              label={t('rowRedirect')}
              value={
                r.redirect_active ? (
                  t('redirectOn')
                ) : (
                  <span style={{ color: 'var(--status-orange)' }}>{t('redirectOff')}</span>
                )
              }
            />
          )}
          {period.id === 'all' && r.unmeasured_calls > 0 && (
            <ListRow label={t('rowExcluded')} value={formatNumber(r.unmeasured_calls)} />
          )}
          {period.id === 'all' ? (
            <ListRow
              label={t('rowSince')}
              value={r.since ? r.since.slice(0, 10) : t('unknown')}
              last
            />
          ) : (
            <ListRow
              label={t('rowPeriod')}
              value={
                period.id === '7d'
                  ? t('periodRange7d')
                  : period.id === '30d'
                    ? t('periodRange30d')
                    : t('periodRange90d')
              }
              last
            />
          )}
        </Card>
        {/* TRA-1698: without the redirect this screen used to print the figure
            as the result. It is the floor — say so next to the number. */}
        {r.redirect_active === false && (
          <p
            className="text-[11px] leading-[15px] px-1"
            style={{ color: 'var(--label-secondary)' }}
          >
            {t('redirectOffBody')}
          </p>
        )}
      </Section>

      <MethodSection report={r} />
    </>
  );
}

/**
 * Value delivered — measured vs estimated token savings, calls served from the
 * graph, task packs used and verify_patch outcomes, then the per-tool
 * breakdown. Older daemons that predate the `value` block still get the
 * measured tokens and calls derived from the report; everything else shows
 * its empty state instead of inventing a zero.
 */
export function valueForDisplay(
  report: Pick<SavingsReport, 'value' | 'tokens_saved' | 'calls'>,
): ValueMetrics {
  if (report.value) return report.value;
  return {
    measured_tokens_saved: report.tokens_saved,
    estimated_tokens_saved: 0,
    measured_calls: report.calls,
    packs_used: 0,
    packs_verified: 0,
    verify_passed: 0,
    verify_failed: 0,
    verify_attempts: 0,
    per_tool: [],
  };
}

function ValueSection({ report: r }: { report: SavingsReport }) {
  const { t } = useTranslation('savings');
  const value = valueForDisplay(r);
  const measuredEmpty = value.measured_tokens_saved === 0;
  const estimatedEmpty = value.estimated_tokens_saved === 0;
  const measuredCallsEmpty = value.measured_calls === 0;
  const packsEmpty = value.packs_used === 0;
  const hasVerify =
    value.verify_attempts > 0 || value.verify_passed > 0 || value.verify_failed > 0;

  return (
    <>
      <Section title={t('sectionValue')}>
        <InfoNote>{t('valueCaption')}</InfoNote>
        <div
          className="grid gap-2"
          style={{ gridTemplateColumns: 'repeat(auto-fit, minmax(170px, 1fr))' }}
        >
          <ValueMetricTile
            label={t('metricMeasuredLabel')}
            value={measuredEmpty ? t('metricNone') : compactNumber(value.measured_tokens_saved)}
            unit={t('metricUnitTokens')}
            help={t('metricMeasuredHelp')}
            empty={measuredEmpty}
          />
          <ValueMetricTile
            label={t('metricEstimatedLabel')}
            value={estimatedEmpty ? t('metricNone') : compactNumber(value.estimated_tokens_saved)}
            unit={t('metricUnitTokens')}
            help={t('metricEstimatedHelp')}
            empty={estimatedEmpty}
          />
          <ValueMetricTile
            label={t('metricCallsLabel')}
            value={measuredCallsEmpty ? t('metricNone') : formatNumber(value.measured_calls)}
            unit={t('metricUnitCalls')}
            help={t('metricCallsHelp')}
            empty={measuredCallsEmpty}
          />
          <ValueMetricTile
            label={t('metricPacksLabel')}
            value={packsEmpty ? t('metricNone') : formatNumber(value.packs_used)}
            unit={t('metricUnitPacks')}
            help={t('metricPacksHelp')}
            empty={packsEmpty}
          />
          <ValueMetricTile
            label={t('metricVerifyLabel')}
            value={hasVerify ? formatNumber(value.verify_passed) : t('metricNone')}
            unit={t('metricUnitPassed')}
            help={t('metricVerifyHelp')}
            empty={!hasVerify}
          />
        </div>
        <InfoNote>
          {packsEmpty && !hasVerify
            ? t('metricPacksEmpty')
            : hasVerify
              ? t('metricVerifySummary', {
                  passed: formatNumber(value.verify_passed),
                  failed: formatNumber(value.verify_failed),
                  attempts: formatNumber(value.verify_attempts),
                })
              : t('metricVerifyEmpty')}
        </InfoNote>
      </Section>

      <Section title={t('sectionPerTool')}>
        <Card>
          <PerToolChart
            rows={value.per_tool}
            ariaLabel={t('chartToolAria')}
            caption={t('perToolCaption')}
            empty={t('perToolEmpty')}
            unit={t('metricUnitTokens')}
            callsLabel={t('metricUnitCalls')}
          />
        </Card>
      </Section>
    </>
  );
}

function MethodSection({ report: r }: { report: SavingsReport }) {
  const { t } = useTranslation('savings');
  return (
    <Section title={t('sectionMethod')}>
      <Card>
        <p
          className="px-3 py-3 text-[13px] leading-[18px]"
          style={{ color: 'var(--label-secondary)' }}
        >
          {t('methodBody')}
        </p>
        <div className="px-3 pb-3">
          <Button size="small" onClick={() => window.open(r.methodology_url, '_blank')}>
            {t('methodLink')}
          </Button>
        </div>
      </Card>
    </Section>
  );
}

/**
 * Chart points for a period. A windowed chart ends on the report's `as_of`
 * date — the UTC day the server aggregated the period totals as of — never
 * on the renderer's current date, so switching periods after midnight
 * without a refresh cannot shift the bars a day past their totals. The
 * current date is only the fallback for an older daemon without `as_of`.
 */
export function chartPointsFor(
  period: SavingsPeriod,
  daily: SavingsDay[],
  asOfKey?: string,
): ChartPoint[] {
  if (period.id === 'all') return bucketizeDaily(daily);
  const points = windowedPoints(
    daily,
    period.days ?? 7,
    asOfKey ?? new Date().toISOString().slice(0, 10),
  );
  // A partial window's untracked days are not zero days — nothing was
  // recorded then because recording had not started. Clip the chart at
  // the first tracked day instead of zero-filling (and labelling from)
  // days nobody measured.
  const since = partialSince(period);
  return since ? points.filter((p) => p.date >= since) : points;
}

/** One bar per day (or per week, all-time): tokens saved, accent on a hairline axis. */
function SavingsChart({ points, label }: { points: ChartPoint[]; label: string }) {
  const W = 600;
  const H = 112;
  const BASE = 104;
  const max = Math.max(1, ...points.map((p) => p.tokens_saved));
  const slot = W / Math.max(1, points.length);
  const gap = points.length > 30 ? 1 : 2;
  return (
    <svg
      viewBox={`0 0 ${W} ${H}`}
      preserveAspectRatio="none"
      className="w-full"
      style={{ height: 112 }}
      role="img"
      aria-label={label}
    >
      <rect x={0} y={BASE} width={W} height={1} fill="var(--separator)" />
      {points.map((p, i) => {
        const h = (p.tokens_saved / max) * (BASE - 8);
        return (
          <rect
            key={`${p.date}-${i}`}
            x={i * slot + gap / 2}
            y={BASE - h}
            width={Math.max(1, slot - gap)}
            height={Math.max(p.tokens_saved > 0 ? 2 : 0, h)}
            rx={1}
            fill="var(--accent)"
          >
            <title>{`${p.date}: ${compactNumber(p.tokens_saved)}`}</title>
          </rect>
        );
      })}
    </svg>
  );
}
