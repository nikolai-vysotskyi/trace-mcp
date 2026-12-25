/**
 * Benchmark Lab — measured comparisons, run in the app (TRA-1951).
 *
 * Pick modes (the no-trace-mcp file-reading baseline, the minimal and
 * standard presets), run the pinned battery against the selected project's
 * index, read the measured result, export the markdown the docs pages quote.
 * The renderer computes nothing: `POST /api/benchmark-lab/run` measures,
 * persists to `~/benchmark-runs`, and returns the record every visual below
 * prints from.
 *
 * The result view leads with a plain-language headline, then proportional
 * token bars per mode, answered/missed counts, a secondary cost row, and an
 * expandable list of the actual questions with per-mode results. The method
 * is an expander instead of a wall of text before the first run.
 *
 * Four states, all designed, none of them a spinner:
 *   loading  — skeleton rows at the final geometry
 *   failed   — the daemon is down, with its restart affordance
 *   no runs  — an empty state that explains the first run
 *   results  — the visual summary, per-question rows, history, export
 * While a run is in flight the setup card shows an honest running state and
 * any previous result is cleared, so a failed re-run never leaves a stale
 * table on screen. The battery executes in one daemon call, so there is no
 * per-fixture progress to report — only that it is running and for how long.
 */
import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { DaemonDownPane } from '../components/DaemonDownPane';
import { BASE, DAEMON_TOOL_TIMEOUT_MS, daemonFetch } from '../daemon-fetch';
import { useDaemon } from '../hooks/useDaemon';
import { formatList, formatNumber } from '../i18n/format';
import { Icon } from '../lattice/icons';
import {
  Badge,
  Button,
  Card,
  Checkbox,
  EmptyState,
  Section,
  SkeletonRows,
  Toolbar,
} from '../lattice/ui';
import { useUsefulPaint } from '../perf';

interface LabArm {
  id: string;
  label: string;
  description: string;
  tools: string[];
}

interface LabFixtureInfo {
  id: string;
  kind: string;
  query: string;
  k: number;
}

interface LabArmMeasurement {
  calls: number;
  tokens: number;
  success: boolean;
  ms: number;
  recall_at_k: number | null;
  note?: string;
}

interface LabArmAggregate {
  arm: string;
  fixtures: number;
  success_count: number;
  success_rate: number;
  total_tokens: number;
  total_calls: number;
  total_ms: number;
  median_tokens_per_fixture: number;
  /** Paired-success fixture count (absent on runs stored before it existed). */
  comparable_fixtures?: number;
  savings_vs_baseline_pct: number | null;
  cost_usd: number;
}

interface LabRun {
  schema_version: number;
  run_id: string;
  started_at: string;
  finished_at: string;
  project_root: string;
  battery: { source: string; fixtures_sha: string; fixture_count: number };
  measured_build: { version: string; commit: string; dirty?: boolean };
  model: { name: string; input_usd_per_mtok: number };
  arms: string[];
  results: {
    fixture_id: string;
    kind: string;
    query: string;
    k: number;
    baseline: number;
    arms: Record<string, LabArmMeasurement | undefined>;
  }[];
  aggregates: LabArmAggregate[];
}

interface LabRunSummary {
  run_id: string;
  file: string;
  started_at: string;
  project_root: string;
  fixture_count: number;
  fixtures_sha: string;
  arms: string[];
  build: string;
  aggregates: LabArmAggregate[];
}

type LabError = { kind: 'run' | 'open' | 'export'; detail: string };

type Translate = (key: string, options?: Record<string, unknown>) => string;

/** Published runs of this same pinned battery — reachable when the local
 *  project list has no trace-mcp checkout to measure. */
export const LAB_RESULTS_URL = 'https://trace-mcp.com/perf/prereg-benchmark-lab/';

function openInBrowser(url: string): void {
  const api = window.electronAPI;
  if (api?.openExternal) {
    void api.openExternal(url);
    return;
  }
  window.open(url, '_blank', 'noopener,noreferrer');
}

async function responseError(res: Response): Promise<string> {
  try {
    const json = (await res.json()) as { error?: string };
    if (json.error) return json.error;
  } catch {
    // Not JSON — fall through to the HTTP status.
  }
  return `HTTP ${res.status}`;
}

/** Display name for a known arm id; unknown ids fall back (picker: the
 *  daemon label, result tables: the id itself). */
export function armDisplayLabel(arm: string, t: Translate, fallback: string = arm): string {
  switch (arm) {
    case 'file-reading':
      return t('armFileReading');
    case 'minimal':
      return t('armMinimal');
    case 'standard':
      return t('armStandard');
    default:
      return fallback;
  }
}

/** Compact mode name for the per-question badges where the full label would
 *  dominate the row. Unknown arms keep their identifier. */
export function armShortLabel(arm: string, t: Translate, fallback: string = arm): string {
  switch (arm) {
    case 'file-reading':
      return t('controlNote');
    case 'minimal':
      return t('armMinimal');
    case 'standard':
      return t('armStandard');
    default:
      return fallback;
  }
}

/** Localized picker description for a known arm id; unknown arms fall back
 *  to the daemon-provided description. */
export function armDescription(arm: string, t: Translate, fallback: string): string {
  switch (arm) {
    case 'file-reading':
      return t('armFileReadingDesc');
    case 'minimal':
      return t('armMinimalDesc');
    case 'standard':
      return t('armStandardDesc');
    default:
      return fallback;
  }
}

/** Savings wording with an obvious direction: "80.0% saved" / "12.0% more". */
function formatSavings(savings: number, t: Translate): string {
  const pct = `${Math.abs(savings).toFixed(1)}%`;
  if (savings > 0) return t('savingsSaved', { pct });
  if (savings < 0) return t('savingsMore', { pct });
  return pct;
}

/** `version@commit`, omitting the suffix when the commit is unknown. */
export function formatBuild(version: string, commit?: string | null): string {
  return commit && commit !== 'unknown' ? `${version}@${commit}` : version;
}

/** A stored summary build string may still carry "@unknown" — drop it. */
function stripUnknownBuild(build: string): string {
  return build.endsWith('@unknown') ? build.slice(0, -'@unknown'.length) : build;
}

/** Readable fixture name from its slug id ("01-search-indexer" → "Search indexer"). */
export function fixtureTitle(id: string): string {
  const slug = id
    .replace(/^\d+[-_]/, '')
    .replace(/[-_]+/g, ' ')
    .trim();
  return slug ? slug.charAt(0).toUpperCase() + slug.slice(1) : id;
}

/** Plain-language label for a fixture kind; unknown kinds pass through. */
export function fixtureKindLabel(kind: string, t: Translate): string {
  switch (kind) {
    case 'symbol':
      return t('kindSymbol');
    case 'file':
      return t('kindFile');
    case 'decision':
      return t('kindDecision');
    default:
      return kind;
  }
}

/** Last path segment of a project root, separator-agnostic. */
export function projectBasename(root: string): string {
  return root.split(/[\\/]/).filter(Boolean).pop() ?? root;
}

/**
 * The battery's questions are about trace-mcp's own codebase, so the run
 * should default to the trace-mcp project when one is registered — not to
 * whichever project happens to be first in the daemon's list (the default
 * that produced a 0/6 "benchmark" against an unrelated project). An exact
 * `trace-mcp` basename wins over similarly named projects (`trace-mcp-docs`
 * registered first must not shadow the checkout itself); the substring
 * match is only a fallback for worktree-style names.
 */
export function defaultLabProject(projects: { root: string }[]): string | null {
  const exact = projects.find((p) => projectBasename(p.root) === 'trace-mcp');
  const similar = projects.find((p) => projectBasename(p.root).includes('trace-mcp'));
  return (exact ?? similar ?? projects[0])?.root ?? null;
}

/**
 * Whether a selection is verifiably the battery's own project. Anything
 * short of an exact `trace-mcp` basename (a `trace-mcp-docs` sibling, a
 * worktree, an unrelated project) is unverified and gets the setup
 * warning — the substring alone must not silence it.
 */
export function isVerifiedLabProject(root: string): boolean {
  return projectBasename(root) === 'trace-mcp';
}

/** Paired comparison derived from a run's per-fixture results: fixtures
 *  where this arm and the file-reading control both succeeded, and their
 *  token sums. Used for the verdict lines (and for runs stored before the
 *  daemon computed `comparable_fixtures`), never to re-measure anything. */
export function pairedComparison(
  run: LabRun,
  arm: string,
): { count: number; armTokens: number; controlTokens: number } {
  let count = 0;
  let armTokens = 0;
  let controlTokens = 0;
  for (const r of run.results) {
    const mine = r.arms[arm];
    const control = r.arms['file-reading'];
    if (!mine?.success || !control?.success) continue;
    count++;
    armTokens += mine.tokens;
    controlTokens += control.tokens;
  }
  return { count, armTokens, controlTokens };
}

/**
 * The savings figure to print for an arm. Runs stored before the daemon
 * computed savings over paired successes carry the old all-fixtures
 * number, which credits failed arms with their ~0 tokens — recompute it
 * from the stored per-fixture results rather than republish it. Returns
 * null when no paired comparison exists.
 */
export function effectiveSavings(run: LabRun, agg: LabArmAggregate): number | null {
  if (agg.arm === 'file-reading') return null;
  if (agg.comparable_fixtures !== undefined) return agg.savings_vs_baseline_pct;
  const paired = pairedComparison(run, agg.arm);
  if (paired.count === 0 || paired.controlTokens === 0) return null;
  return Math.round(((paired.controlTokens - paired.armTokens) / paired.controlTokens) * 1000) / 10;
}

/** How many non-decision fixtures no arm answered, when that is all of
 *  them (the battery ran against a project that is not its subject);
 *  0 when at least one code question was answered by some arm. */
export function allCodeMissedCount(run: LabRun): number {
  const code = run.results.filter((r) => r.kind !== 'decision');
  if (code.length === 0) return 0;
  const anySuccess = code.some((r) => run.arms.some((arm) => r.arms[arm]?.success));
  return anySuccess ? 0 : code.length;
}

/** Rows this arm did not answer. Drives the "Missed: …" line under each mode. */
export function missedQuestionsForArm(run: LabRun, arm: string): LabRun['results'] {
  return run.results.filter((r) => {
    const measurement = r.arms[arm];
    return measurement !== undefined && !measurement.success;
  });
}

/** A short, plain-language question for a fixture row. The query is the
 *  expected symbol/file/decision name, so showing it is showing what was
 *  asked — no jargon or raw fixture ids. */
export function questionPrompt(
  row: Pick<LabRun['results'][number], 'kind' | 'query'>,
  t: Translate,
): string {
  switch (row.kind) {
    case 'symbol':
      return t('questionPromptSymbol', { query: row.query });
    case 'file':
      return t('questionPromptFile', { query: row.query });
    case 'decision':
      return t('questionPromptDecision', { query: row.query });
    default:
      return row.query;
  }
}

/** "75" / "1.4" — ratio of baseline tokens to this mode's tokens. The
 *  multiplier ("× fewer", "倍少ない", "в N раз меньше") lives in the
 *  translated sentence so each language can phrase it naturally. */
export function formatRatio(ratio: number): string {
  if (!Number.isFinite(ratio) || ratio <= 0) return '—';
  return formatNumber(ratio, { maximumFractionDigits: ratio >= 10 ? 0 : 1 });
}

function formatPrice(price: number): string {
  return formatNumber(price, { maximumFractionDigits: 2 });
}

export type RunHeadline =
  | { kind: 'none' }
  | { kind: 'baseline'; totalTokens: number; fixtures: number }
  | {
      kind: 'tool';
      arm: string;
      success: number;
      fixtures: number;
      totalTokens: number;
      ratio: number | null;
      paired: { armTokens: number; controlTokens: number; count: number } | null;
    };

/**
 * What the headline should say about a run. With several trace-mcp modes,
 * lead with the one that answered the most questions (cheaper wins a tie);
 * the paired ratio only exists when both modes answered at least one shared
 * question, so a mode full of misses can never advertise a fake saving.
 */
export function runHeadline(run: LabRun): RunHeadline {
  const control = run.aggregates.find((a) => a.arm === 'file-reading');
  const toolArms = run.aggregates.filter((a) => a.arm !== 'file-reading');
  if (toolArms.length === 0) {
    if (!control) return { kind: 'none' };
    return { kind: 'baseline', totalTokens: control.total_tokens, fixtures: control.fixtures };
  }
  const featured = [...toolArms].sort(
    (a, b) =>
      b.success_count - a.success_count ||
      a.total_tokens - b.total_tokens ||
      (b.savings_vs_baseline_pct ?? -Infinity) - (a.savings_vs_baseline_pct ?? -Infinity),
  )[0];
  const raw = pairedComparison(run, featured.arm);
  const paired =
    control && raw.count > 0
      ? { armTokens: raw.armTokens, controlTokens: raw.controlTokens, count: raw.count }
      : null;
  // The headline sentence says "fewer tokens than reading files", so only
  // expose a ratio when the paired token sum is strictly smaller. At parity
  // or when the mode spent more (a context pack can cost more than the one
  // small file the baseline read) leave ratio null and use the neutral
  // headline; the savings badge carries the "more" direction instead.
  const ratio =
    paired && paired.armTokens > 0 && paired.controlTokens > paired.armTokens
      ? paired.controlTokens / paired.armTokens
      : null;
  return {
    kind: 'tool',
    arm: featured.arm,
    success: featured.success_count,
    fixtures: featured.fixtures,
    totalTokens: featured.total_tokens,
    ratio,
    paired,
  };
}

function headlineText(headline: RunHeadline, t: Translate): string {
  switch (headline.kind) {
    case 'none':
      return t('headlineNone');
    case 'baseline':
      return t('headlineBaselineOnly', {
        tokens: formatNumber(headline.totalTokens),
        fixtures: formatNumber(headline.fixtures),
      });
    case 'tool':
      if (headline.ratio !== null) {
        return t('headlineTool', {
          arm: armDisplayLabel(headline.arm, t),
          tokens: formatNumber(headline.totalTokens),
          ratio: formatRatio(headline.ratio),
          success: formatNumber(headline.success),
          fixtures: formatNumber(headline.fixtures),
        });
      }
      return t('headlineToolNoBaseline', {
        arm: armDisplayLabel(headline.arm, t),
        tokens: formatNumber(headline.totalTokens),
        success: formatNumber(headline.success),
        fixtures: formatNumber(headline.fixtures),
      });
  }
}

type Timer = ReturnType<typeof setInterval>;

export function BenchmarkLab() {
  const { t } = useTranslation('benchmarklab');
  const { projects, restarting, restartDaemon } = useDaemon();
  const [arms, setArms] = useState<LabArm[] | null>(null);
  const [fixtures, setFixtures] = useState<LabFixtureInfo[] | null>(null);
  const [runs, setRuns] = useState<LabRunSummary[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [scrolled, setScrolled] = useState(false);

  const [project, setProject] = useState<string | null>(null);
  const [pickedArms, setPickedArms] = useState<string[]>([]);
  const [running, setRunning] = useState(false);
  const [elapsed, setElapsed] = useState(0);
  const [error, setError] = useState<LabError | null>(null);
  const [selected, setSelected] = useState<LabRun | null>(null);
  const [markdown, setMarkdown] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const runTimer = useRef<Timer | null>(null);

  const load = useCallback(async () => {
    try {
      const [armsRes, fixturesRes, runsRes] = await Promise.all([
        daemonFetch(`${BASE}/api/benchmark-lab/arms`),
        daemonFetch(`${BASE}/api/benchmark-lab/fixtures`),
        daemonFetch(`${BASE}/api/benchmark-lab/runs`),
      ]);
      if (!armsRes.ok || !fixturesRes.ok || !runsRes.ok) throw new Error('lab endpoints');
      const armsJson = (await armsRes.json()) as { arms: LabArm[] };
      const fixturesJson = (await fixturesRes.json()) as { fixtures: LabFixtureInfo[] };
      const runsJson = (await runsRes.json()) as { runs: LabRunSummary[] };
      setArms(armsJson.arms);
      setPickedArms((prev) => {
        if (prev.length === 0) return armsJson.arms.map((a) => a.id);
        const known = new Set(armsJson.arms.map((a) => a.id));
        return prev.filter((id) => known.has(id));
      });
      setFixtures(fixturesJson.fixtures);
      setRuns(runsJson.runs);
      setFailed(false);
    } catch {
      setFailed(true);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    return () => {
      if (runTimer.current) clearInterval(runTimer.current);
    };
  }, []);

  // Default the project picker to this battery's own project (trace-mcp)
  // when registered, else the first project — never a silent unrelated one.
  useEffect(() => {
    if (project === null && projects.length > 0) setProject(defaultLabProject(projects));
  }, [projects, project]);

  const verifiedProject = project !== null && isVerifiedLabProject(project);

  const loaded = arms !== null && fixtures !== null && runs !== null;
  useUsefulPaint('benchmark-lab', loaded || failed);

  const openRun = useCallback(async (id: string) => {
    setError(null);
    try {
      const res = await daemonFetch(`${BASE}/api/benchmark-lab/runs?id=${encodeURIComponent(id)}`);
      if (!res.ok) throw new Error(await responseError(res));
      const json = (await res.json()) as { run: LabRun };
      setSelected(json.run);
      setMarkdown(null);
      setCopied(false);
      setError(null);
    } catch (err) {
      setError({ kind: 'open', detail: err instanceof Error ? err.message : String(err) });
    }
  }, []);

  const startRun = useCallback(async () => {
    if (running || pickedArms.length === 0) return;
    setRunning(true);
    setError(null);
    // A new run must never show the previous result while it runs or if it
    // fails: the old table under a fresh "Run failed" line reads as if the
    // new measurement produced it.
    setSelected(null);
    setMarkdown(null);
    setCopied(false);
    const t0 = Date.now();
    setElapsed(0);
    runTimer.current = setInterval(() => setElapsed(Math.round((Date.now() - t0) / 1000)), 500);
    try {
      const res = await daemonFetch(
        `${BASE}/api/benchmark-lab/run`,
        {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ project: project ?? undefined, arms: pickedArms }),
        },
        DAEMON_TOOL_TIMEOUT_MS,
      );
      const json = (await res.json().catch(() => ({}))) as { run?: LabRun; error?: string };
      if (!res.ok || !json.run) {
        throw new Error(json.error ?? `HTTP ${res.status}`);
      }
      const run = json.run;
      setSelected(run);
      setRuns((prev) =>
        prev === null
          ? prev
          : [
              {
                run_id: run.run_id,
                file: '',
                started_at: run.started_at,
                project_root: run.project_root,
                fixture_count: run.battery.fixture_count,
                fixtures_sha: run.battery.fixtures_sha,
                arms: run.arms,
                build: formatBuild(run.measured_build.version, run.measured_build.commit),
                aggregates: run.aggregates,
              },
              ...prev.filter((r) => r.run_id !== run.run_id),
            ],
      );
    } catch (err) {
      setError({ kind: 'run', detail: err instanceof Error ? err.message : String(err) });
    } finally {
      if (runTimer.current) clearInterval(runTimer.current);
      runTimer.current = null;
      setRunning(false);
    }
  }, [running, pickedArms, project]);

  const exportMarkdown = useCallback(async () => {
    if (!selected) return;
    setError(null);
    try {
      const res = await daemonFetch(
        `${BASE}/api/benchmark-lab/export?id=${encodeURIComponent(selected.run_id)}`,
      );
      if (!res.ok) throw new Error(await responseError(res));
      setMarkdown(await res.text());
      setCopied(false);
      setError(null);
    } catch (err) {
      setError({ kind: 'export', detail: err instanceof Error ? err.message : String(err) });
    }
  }, [selected]);

  const copyMarkdown = useCallback(async () => {
    if (!markdown) return;
    try {
      await navigator.clipboard.writeText(markdown);
      setCopied(true);
    } catch {
      // Clipboard needs a focused document; the <pre> below stays selectable.
    }
  }, [markdown]);

  const toggleArm = useCallback((id: string, on: boolean) => {
    setPickedArms((prev) => (on ? [...prev, id] : prev.filter((a) => a !== id)));
  }, []);

  const actionError = error?.kind === 'export' ? error : null;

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
          <div className="flex flex-col gap-6 px-4 py-4 mx-auto w-full" style={{ maxWidth: 720 }}>
            {!loaded || arms === null || fixtures === null || runs === null ? (
              <Card>
                <SkeletonRows rows={5} />
              </Card>
            ) : (
              <>
                <Section title={t('sectionSetup')}>
                  <Card>
                    <div className="flex flex-col gap-4 px-4 py-4">
                      <div className="flex flex-col gap-2">
                        <p
                          className="text-[13px] leading-[18px]"
                          style={{ color: 'var(--label)', margin: 0 }}
                        >
                          {t('scopeNote')}
                        </p>
                        <div>
                          <Button size="small" onClick={() => openInBrowser(LAB_RESULTS_URL)}>
                            {t('publishedResults')}
                          </Button>
                        </div>
                      </div>
                      <div style={{ height: 0.5, background: 'var(--separator)' }} />
                      <label
                        className="flex flex-col gap-1.5 text-[12px] leading-4"
                        style={{ color: 'var(--label-secondary)' }}
                      >
                        {t('projectLabel')}
                        {projects.length === 0 ? (
                          <span
                            className="text-[13px] leading-[18px]"
                            style={{ color: 'var(--status-orange)' }}
                          >
                            {t('noProjects')}
                          </span>
                        ) : (
                          <select
                            value={project ?? ''}
                            onChange={(e) => setProject(e.target.value)}
                            disabled={running}
                            className="text-[13px] leading-[18px] rounded-md px-2 py-1"
                            style={{
                              color: 'var(--label)',
                              background: 'var(--fill-tertiary)',
                              border: '0.5px solid var(--separator)',
                            }}
                          >
                            {projects.map((p) => (
                              <option key={p.root} value={p.root}>
                                {p.root}
                              </option>
                            ))}
                          </select>
                        )}
                      </label>
                      {project && !verifiedProject && (
                        <div
                          role="status"
                          className="px-3 py-2 rounded-lg text-[12px] leading-[16px]"
                          style={{
                            background: 'color-mix(in srgb, var(--status-orange) 9%, transparent)',
                            color: 'var(--label)',
                            border:
                              '0.5px solid color-mix(in srgb, var(--status-orange) 30%, transparent)',
                          }}
                        >
                          {t('wrongProject')}
                        </div>
                      )}
                      <div className="flex flex-col gap-2">
                        <span
                          className="text-[12px] leading-4"
                          style={{ color: 'var(--label-secondary)' }}
                        >
                          {t('armsLabel')} ·{' '}
                          {t('batteryNote', {
                            count: formatNumber(fixtures.length),
                            arms: formatNumber(pickedArms.length),
                          })}
                        </span>
                        <div className="flex flex-col gap-2">
                          {arms.map((arm) => (
                            <label
                              key={arm.id}
                              className="flex items-start gap-2.5 rounded-lg px-2.5 py-2 text-[13px] leading-[18px]"
                              style={{
                                color: 'var(--label)',
                                background: 'var(--fill-quaternary)',
                              }}
                            >
                              <Checkbox
                                checked={pickedArms.includes(arm.id)}
                                onChange={(next) => toggleArm(arm.id, next)}
                                aria-label={armDisplayLabel(arm.id, t, arm.label)}
                                disabled={running}
                              />
                              <span className="min-w-0 flex-1">
                                <span className="font-medium">
                                  {armDisplayLabel(arm.id, t, arm.label)}
                                </span>
                                <span style={{ color: 'var(--label-secondary)' }}>
                                  {' '}
                                  — {armDescription(arm.id, t, arm.description)}
                                </span>
                              </span>
                            </label>
                          ))}
                        </div>
                      </div>
                      <div className="flex items-center gap-3">
                        <Button
                          variant="prominent"
                          onClick={() => void startRun()}
                          disabled={
                            running ||
                            pickedArms.length === 0 ||
                            projects.length === 0 ||
                            !verifiedProject
                          }
                        >
                          {running ? t('running') : t('run')}
                        </Button>
                      </div>
                      {error?.kind === 'run' && (
                        <p
                          role="alert"
                          className="text-[13px] leading-[18px]"
                          style={{ color: 'var(--status-red)', margin: 0 }}
                        >
                          {t('runFailed')}: {error.detail}
                        </p>
                      )}
                      <details
                        className="border-t pt-3"
                        style={{ borderColor: 'var(--separator)' }}
                      >
                        <summary
                          className="cursor-pointer select-none list-none text-[12px] leading-4 font-medium"
                          style={{ color: 'var(--label-secondary)' }}
                        >
                          {t('howMeasured')}
                        </summary>
                        <ul
                          className="m-0 mt-2 flex list-disc flex-col gap-1 pl-5 text-[12px] leading-[17px]"
                          style={{ color: 'var(--label-secondary)' }}
                        >
                          <li>{t('methodExact')}</li>
                          <li>{t('methodBaseline')}</li>
                          <li>{t('methodSavings')}</li>
                          <li>{t('methodCost')}</li>
                        </ul>
                      </details>
                    </div>
                  </Card>
                </Section>

                {error?.kind === 'open' && (
                  <p
                    role="alert"
                    className="px-1 text-[12px] leading-[16px]"
                    style={{ color: 'var(--status-red)', margin: 0 }}
                  >
                    {t('openFailed')}: {error.detail}
                  </p>
                )}

                {running ? (
                  <Section title={t('sectionResults')}>
                    <Card>
                      <div
                        role="status"
                        className="flex items-center gap-3 px-4 py-4 text-[13px] leading-[18px]"
                        style={{ color: 'var(--label-secondary)' }}
                      >
                        {t('runningNote')} ({elapsed}s)
                      </div>
                    </Card>
                  </Section>
                ) : selected ? (
                  <LabResult
                    run={selected}
                    markdown={markdown}
                    copied={copied}
                    actionError={actionError}
                    onExport={() => void exportMarkdown()}
                    onCopy={() => void copyMarkdown()}
                  />
                ) : (
                  <EmptyState
                    icon="monitoring"
                    title={runs.length > 0 ? t('noSelectionTitle') : t('noRunsTitle')}
                    subtitle={runs.length > 0 ? t('noSelectionSubtitle') : t('noRunsSubtitle')}
                  />
                )}

                {runs.length > 0 && (
                  <Section title={t('sectionHistory')}>
                    <Card>
                      {runs.map((r, i) => (
                        <button
                          key={r.run_id}
                          type="button"
                          onClick={() => void openRun(r.run_id)}
                          className="group flex w-full items-center gap-3 px-4 py-3 text-left transition-colors hover:bg-[var(--fill-quaternary)] focus-visible:bg-[var(--fill-quaternary)]"
                          style={{
                            minHeight: 56,
                            border: 'none',
                            borderBottom:
                              i === runs.length - 1 ? 'none' : '0.5px solid var(--separator)',
                            cursor: 'default',
                          }}
                        >
                          <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                            <span
                              className="text-[13px] leading-[18px] font-medium"
                              style={{ color: 'var(--label)' }}
                            >
                              {r.started_at.slice(0, 10)} · {stripUnknownBuild(r.build)}
                            </span>
                            <span
                              className="truncate text-[12px] leading-4"
                              style={{ color: 'var(--label-secondary)' }}
                            >
                              {r.arms.map((arm) => armDisplayLabel(arm, t)).join(' + ')} ·{' '}
                              {t('fixturesCount', { count: formatNumber(r.fixture_count) })}
                            </span>
                          </span>
                          <span
                            className="shrink-0"
                            style={{ display: 'flex', color: 'var(--label-tertiary)' }}
                          >
                            <Icon name="chevron_right" size={16} />
                          </span>
                        </button>
                      ))}
                    </Card>
                  </Section>
                )}
              </>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

function LabResult({
  run,
  markdown,
  copied,
  actionError,
  onExport,
  onCopy,
}: {
  run: LabRun;
  markdown: string | null;
  copied: boolean;
  actionError: LabError | null;
  onExport: () => void;
  onCopy: () => void;
}) {
  const { t } = useTranslation('benchmarklab');
  const control = run.aggregates.find((a) => a.arm === 'file-reading');
  const toolAggregates = run.aggregates.filter((a) => a.arm !== 'file-reading');
  const headline = runHeadline(run);
  const maxTokens = Math.max(1, ...run.aggregates.map((a) => a.total_tokens));
  const price = run.model?.input_usd_per_mtok ?? 0;

  return (
    <Section title={t('sectionResults')}>
      <Card>
        <div className="flex flex-col gap-4 px-4 py-4">
          <div className="flex flex-col gap-1">
            <p
              className="text-[15px] leading-5 font-semibold"
              style={{ color: 'var(--label)', margin: 0 }}
            >
              {headlineText(headline, t)}
            </p>
            {headline.kind === 'tool' && headline.ratio !== null && headline.paired && (
              <p
                className="text-[12px] leading-[17px]"
                style={{ color: 'var(--label-secondary)', margin: 0 }}
              >
                {t('headlinePairedDetail', {
                  count: formatNumber(headline.paired.count),
                  armTokens: formatNumber(headline.paired.armTokens),
                  controlTokens: formatNumber(headline.paired.controlTokens),
                })}
              </p>
            )}
          </div>

          <div className="flex flex-col gap-4">
            {run.aggregates.map((a) => {
              const savings = a.arm === 'file-reading' ? null : effectiveSavings(run, a);
              const label = armDisplayLabel(a.arm, t);
              const pct = maxTokens > 0 ? (a.total_tokens / maxTokens) * 100 : 0;
              const missed = missedQuestionsForArm(run, a.arm);
              const tone =
                savings !== null && savings > 0
                  ? 'green'
                  : savings !== null && savings < 0
                    ? 'orange'
                    : 'neutral';
              return (
                <div key={a.arm} className="flex flex-col gap-1.5">
                  <div className="flex items-baseline justify-between gap-3">
                    <span
                      className="text-[13px] leading-[18px] font-medium"
                      style={{ color: 'var(--label)' }}
                    >
                      {label}
                    </span>
                    <span className="flex items-baseline gap-2 whitespace-nowrap">
                      <span
                        className="text-[15px] leading-5 font-semibold tabular-nums"
                        style={{ color: 'var(--label)' }}
                      >
                        {formatNumber(a.total_tokens)}
                      </span>
                      <span
                        className="text-[12px] leading-4"
                        style={{ color: 'var(--label-secondary)' }}
                      >
                        {t('tokensUnit')}
                      </span>
                      {a.arm === 'file-reading' ? null : savings !== null ? (
                        <Badge tone={tone}>{formatSavings(savings, t)}</Badge>
                      ) : (
                        <span
                          className="text-[12px] leading-4"
                          style={{ color: 'var(--label-secondary)' }}
                        >
                          {t('notComparable')}
                        </span>
                      )}
                    </span>
                  </div>
                  <div
                    role="img"
                    aria-label={`${label}: ${formatNumber(a.total_tokens)} ${t('tokensUnit')}`}
                    style={{
                      height: 12,
                      borderRadius: 999,
                      background: 'var(--fill-quaternary)',
                      overflow: 'hidden',
                    }}
                  >
                    <div
                      style={{
                        height: '100%',
                        width: `${Math.min(100, Math.max(0, pct))}%`,
                        minWidth: a.total_tokens > 0 ? 4 : 0,
                        borderRadius: 999,
                        background:
                          a.arm === 'file-reading' ? 'var(--label-tertiary)' : 'var(--accent)',
                        transition: 'width var(--dur-standard) var(--ease-out)',
                      }}
                    />
                  </div>
                  <div
                    className="flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] leading-4"
                    style={{ color: 'var(--label-secondary)' }}
                  >
                    <span
                      style={{
                        color:
                          a.success_count < a.fixtures
                            ? 'var(--status-orange)'
                            : 'var(--label-secondary)',
                      }}
                    >
                      {formatNumber(a.success_count)}/{formatNumber(a.fixtures)}{' '}
                      {t('statusAnswered')}
                    </span>
                    <span>
                      {a.arm === 'file-reading' ? t('fileReads') : t('tableCalls')}:{' '}
                      {formatNumber(a.total_calls)}
                    </span>
                    {missed.length > 0 && (
                      <span style={{ color: 'var(--status-orange)' }}>
                        {t('missedQuestions', {
                          questions: formatList(missed.map((r) => fixtureTitle(r.fixture_id))),
                        })}
                      </span>
                    )}
                  </div>
                </div>
              );
            })}
          </div>

          <div
            className="flex flex-col gap-1 border-t pt-3"
            style={{ borderColor: 'var(--separator)' }}
          >
            <div
              className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[12px] leading-4"
              style={{ color: 'var(--label-secondary)' }}
            >
              <span className="font-medium">
                {t('costRowLabel', { price: formatPrice(price) })}
              </span>
              {run.aggregates.map((a) => (
                <span key={a.arm} className="inline-flex items-baseline gap-1 tabular-nums">
                  <span>{armShortLabel(a.arm, t)}</span>
                  <span>${a.cost_usd.toFixed(4)}</span>
                </span>
              ))}
            </div>
            <p
              className="text-[11px] leading-[15px]"
              style={{ color: 'var(--label-secondary)', margin: 0 }}
            >
              {t('provenance', {
                date: run.started_at.slice(0, 10),
                build: run.measured_build.version,
              })}
            </p>
          </div>

          {!control &&
            toolAggregates.map((a) => (
              <p
                key={a.arm}
                className="text-[12px] leading-[16px]"
                style={{ color: 'var(--status-orange)', margin: 0 }}
              >
                {t('verdictNoControl', {
                  arm: armDisplayLabel(a.arm, t),
                  success: formatNumber(a.success_count),
                  fixtures: formatNumber(a.fixtures),
                })}
              </p>
            ))}
          {control &&
            toolAggregates.map((a) => {
              const paired = pairedComparison(run, a.arm);
              const savings = effectiveSavings(run, a);
              if (paired.count > 0 && savings !== null) return null;
              return (
                <p
                  key={a.arm}
                  className="text-[12px] leading-[16px]"
                  style={{ color: 'var(--status-orange)', margin: 0 }}
                >
                  {t('verdictNone', {
                    arm: armDisplayLabel(a.arm, t),
                    success: formatNumber(a.success_count),
                    fixtures: formatNumber(a.fixtures),
                  })}
                </p>
              );
            })}
          {allCodeMissedCount(run) > 0 && (
            <p
              className="text-[12px] leading-[16px] font-medium"
              style={{ color: 'var(--status-orange)', margin: 0 }}
            >
              {t('allCodeMissed', { count: formatNumber(allCodeMissedCount(run)) })}
            </p>
          )}
          {actionError && (
            <p
              role="alert"
              className="text-[12px] leading-[16px]"
              style={{ color: 'var(--status-red)', margin: 0 }}
            >
              {actionError.kind === 'open' ? t('openFailed') : t('exportFailed')}:{' '}
              {actionError.detail}
            </p>
          )}
        </div>
      </Card>

      <Card>
        <details className="group">
          <summary
            className="flex cursor-pointer list-none select-none items-center justify-between gap-2 px-4 py-3 text-[13px] leading-[18px] font-medium"
            style={{ color: 'var(--label)' }}
          >
            <span>{t('questionsToggle', { count: formatNumber(run.results.length) })}</span>
            <span style={{ display: 'flex', color: 'var(--label-tertiary)', flexShrink: 0 }}>
              <Icon name="chevron_right" size={16} />
            </span>
          </summary>
          <ol className="m-0 list-none p-0">
            {run.results.map((r, idx) => {
              const failed = run.arms
                .map((arm) => ({ arm, measurement: r.arms[arm] }))
                .filter(
                  (
                    entry,
                  ): entry is {
                    arm: string;
                    measurement: LabArmMeasurement;
                  } => entry.measurement !== undefined && !entry.measurement.success,
                );
              return (
                <li
                  key={r.fixture_id}
                  className="flex flex-col gap-1.5 px-4 py-3"
                  style={{ borderTop: '0.5px solid var(--separator)' }}
                >
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                      <span
                        className="text-[13px] leading-[18px] font-medium"
                        style={{ color: 'var(--label)' }}
                      >
                        <span
                          className="tabular-nums"
                          style={{ color: 'var(--label-secondary)', marginRight: 6 }}
                        >
                          {formatNumber(idx + 1)}.
                        </span>
                        <span>{fixtureTitle(r.fixture_id)}</span>
                      </span>
                      <span
                        className="text-[12px] leading-[17px]"
                        style={{ color: 'var(--label-secondary)' }}
                      >
                        {questionPrompt(r, t)}
                      </span>
                    </div>
                    <div className="flex flex-wrap items-center justify-end gap-1.5">
                      {run.arms.map((arm) => {
                        const measurement = r.arms[arm];
                        if (!measurement) return null;
                        const fullLabel = armDisplayLabel(arm, t);
                        const note = measurement.note ? ` · ${measurement.note}` : '';
                        return (
                          <Badge
                            key={arm}
                            tone={measurement.success ? 'green' : 'red'}
                            title={`${fullLabel} · ${formatNumber(measurement.tokens)} ${t('tokensUnit')}${note}`}
                            aria-label={`${fullLabel}: ${
                              measurement.success ? t('statusAnswered') : t('statusMissed')
                            }`}
                          >
                            {measurement.success ? '✓' : '✗'} {armShortLabel(arm, t)}
                          </Badge>
                        );
                      })}
                    </div>
                  </div>
                  {failed.length > 0 && (
                    <div className="flex flex-col gap-0.5">
                      {failed.map(({ arm, measurement }) => (
                        <span
                          key={arm}
                          className="text-[11px] leading-[15px]"
                          style={{ color: 'var(--status-red)' }}
                        >
                          {armShortLabel(arm, t)}: {measurement.note ?? t('missedDefault')}
                        </span>
                      ))}
                    </div>
                  )}
                </li>
              );
            })}
          </ol>
        </details>
      </Card>

      <div className="flex items-center gap-2 px-1">
        <Button size="small" onClick={onExport}>
          {t('exportMarkdown')}
        </Button>
        {markdown && (
          <Button size="small" onClick={onCopy}>
            {copied ? t('copied') : t('copyMarkdown')}
          </Button>
        )}
      </div>
      {markdown && (
        <Card>
          <pre
            className="px-3 py-3 text-[12px] leading-[16px] overflow-x-auto whitespace-pre-wrap"
            style={{ color: 'var(--label)' }}
          >
            {markdown}
          </pre>
        </Card>
      )}
    </Section>
  );
}
