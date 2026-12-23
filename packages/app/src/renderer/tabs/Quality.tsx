/**
 * Quality tab — a visibility dashboard for this project (TRA-1933 follow-up).
 *
 * Shows what agents ran and what came back: alerts that need action, the
 * clients/engines configured and live, recent context/task runs, tool
 * routing and token savings, evidence and index-quality signals, and
 * freshness against the session budget. The renderer computes nothing
 * about quality itself: `GET /api/projects/quality` returns the payload
 * and every field below is printed from it. The only derivations are
 * shaping the client reports into rows (quality-runtime.ts) and reading
 * the peak session size out of the budget alert, because the payload
 * carries no explicit peak field.
 *
 * States, all designed: skeleton while loading, the shared daemon-down
 * pane on failure, compact empty states per section, and a clear
 * "no alerts" card when the alert list is empty.
 */
import { useCallback, useEffect, useState } from 'react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { DaemonDownPane } from '../components/DaemonDownPane';
import { formatDate, formatNumber, relativeTime } from '../i18n/format';
import {
  Badge,
  Button,
  Card,
  EmptyState,
  ListRow,
  Section,
  SegmentedControl,
  SkeletonRows,
  StatusDot,
  Toolbar,
  type Tone,
} from '../lattice/ui';
import { useUsefulPaint } from '../perf';
import {
  defaultQualityClient,
  familyLabelKey,
  peakTokensFromAlerts,
  percentFromRate,
  toolLabelKey,
  type ProjectQualityPayload,
  type QualityAlert,
  type QualityClientRow,
  type QualityClientsResult,
  type QualityRecentRun,
  type QualityRoutingEntry,
} from './quality-runtime';
import type { QualityClient } from './quality-runtime';

// Re-exported so callers and tests have one import home for the contract.
export { defaultQualityClient } from './quality-runtime';
export type {
  ProjectQualityPayload,
  QualityAlert,
  QualityClient,
  QualityClientRow,
  QualityClientsResult,
} from './quality-runtime';

type WindowId = '1h' | '24h' | '7d';

const WINDOW_MS: Record<WindowId, number> = {
  '1h': 3_600_000,
  '24h': 86_400_000,
  '7d': 604_800_000,
};

const WINDOW_KEY: Record<WindowId, string> = {
  '1h': 'window1h',
  '24h': 'window24h',
  '7d': 'window7d',
};

/** "1.2M", "48K", "912" — a dashboard number, never a raw 1204831. */
function compact(n: number): string {
  if (n >= 1_000_000) return `${formatNumber(Math.round(n / 100_000) / 10)}M`;
  if (n >= 10_000) return `${formatNumber(Math.round(n / 1_000))}K`;
  return formatNumber(Math.round(n));
}

type Translate = (key: string, opts?: Record<string, string>) => string;

function friendlyTool(tool: string, t: Translate): string {
  const key = toolLabelKey(tool);
  return key ? t(key) : tool;
}

function pctText(value: number | null, t: Translate): string {
  return value === null ? t('noValue') : t('pctValue', { pct: formatNumber(Math.round(value)) });
}

function ratePctText(value: number | null | undefined, t: Translate): string {
  return pctText(percentFromRate(value), t);
}

function alertCopy(alert: QualityAlert, t: Translate): { title: string; body: string } {
  const num = (v: number | undefined) => formatNumber(v ?? 0);
  switch (alert.code) {
    case 'index_missing':
      return { title: t('alertIndexMissingTitle'), body: t('alertIndexMissingBody') };
    case 'index_old':
      return {
        title: t('alertIndexOldTitle'),
        body: t('alertIndexOldBody', {
          hours: formatNumber(Math.max(1, Math.round((alert.value ?? 0) / 3_600_000))),
        }),
      };
    case 'index_git_stale':
      return { title: t('alertIndexGitStaleTitle'), body: t('alertIndexGitStaleBody') };
    case 'index_truncated':
      return {
        title: t('alertIndexTruncatedTitle'),
        body: t('alertIndexTruncatedBody', { found: num(alert.value), limit: num(alert.value2) }),
      };
    case 'budget_pressure':
      return {
        title: t('alertBudgetPressureTitle'),
        body: t('alertBudgetPressureBody', { tokens: num(alert.value) }),
      };
    case 'budget_high':
      return {
        title: t('alertBudgetHighTitle'),
        body: t('alertBudgetHighBody', { tokens: num(alert.value) }),
      };
    case 'budget_critical':
      return {
        title: t('alertBudgetCriticalTitle'),
        body: t('alertBudgetCriticalBody', { tokens: num(alert.value) }),
      };
    case 'context_errors':
      return {
        title: t('alertContextErrorsTitle'),
        body: t('alertContextErrorsBody', { errors: num(alert.value), runs: num(alert.value2) }),
      };
    case 'low_evidence':
      return {
        title: t('alertLowEvidenceTitle'),
        body: t('alertLowEvidenceBody', {
          pct: formatNumber(Math.round(alert.value ?? 0)),
          runs: num(alert.value2),
        }),
      };
    case 'no_context_runs':
      return {
        title: t('alertNoContextRunsTitle'),
        body: t('alertNoContextRunsBody', { calls: num(alert.value) }),
      };
    case 'redirect_inactive':
      return { title: t('alertRedirectInactiveTitle'), body: t('alertRedirectInactiveBody') };
    case 'savings_insufficient':
      return {
        title: t('alertSavingsInsufficientTitle'),
        body: t('alertSavingsInsufficientBody', {
          calls: num(alert.value),
          min: num(alert.threshold),
        }),
      };
    default:
      return { title: t('alertNoActivityTitle'), body: t('alertNoActivityBody') };
  }
}

function severityTone(severity: QualityAlert['severity']): Tone {
  if (severity === 'critical') return 'red';
  if (severity === 'warning') return 'orange';
  return 'neutral';
}

function severityKey(severity: QualityAlert['severity']): string {
  if (severity === 'critical') return 'severityCritical';
  if (severity === 'warning') return 'severityWarning';
  return 'severityInfo';
}

function clientStatusTone(status: QualityClientRow['status']): Tone {
  if (status === 'configured') return 'green';
  if (status === 'stale' || status === 'legacy') return 'orange';
  return 'neutral';
}

function clientStatusKey(status: QualityClientRow['status']): string {
  switch (status) {
    case 'configured':
      return 'clientConfigured';
    case 'stale':
      return 'clientStale';
    case 'legacy':
      return 'clientLegacy';
    case 'manual':
      return 'clientManual';
    case 'missing':
      return 'clientMissing';
    case 'unknown':
      return 'unknown';
    default:
      return 'clientNotDetected';
  }
}

function pickupKey(pickup: QualityClientRow['pickup']): string | null {
  switch (pickup) {
    case 'hot-reload':
      return 'pickupHotReload';
    case 'restart-app':
      return 'pickupRestartApp';
    case 'restart-session':
      return 'pickupRestartSession';
    case 'reload-window':
      return 'pickupReloadWindow';
    default:
      return null;
  }
}

/** A short explanatory paragraph under a section title. */
function BodyText({ children }: { children: ReactNode }) {
  return (
    <p className="text-[11px] leading-[15px] px-1" style={{ color: 'var(--label-secondary)' }}>
      {children}
    </p>
  );
}

/** Labelled share bar: the word rides in the aria-label, never colour alone. */
function ShareBar({ label, pct }: { label: string; pct: number }) {
  const clamped = Math.max(0, Math.min(100, pct));
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(clamped)}
      className="h-1.5 w-full overflow-hidden rounded-full"
      style={{ background: 'var(--fill-tertiary)' }}
    >
      <div className="h-full" style={{ width: `${clamped}%`, background: 'var(--accent)' }} />
    </div>
  );
}

export function Quality({
  root,
  client = defaultQualityClient,
}: {
  root: string;
  client?: QualityClient;
}) {
  const { t } = useTranslation('quality');
  const [payload, setPayload] = useState<ProjectQualityPayload | null>(null);
  const [failed, setFailed] = useState(false);
  const [clients, setClients] = useState<QualityClientsResult | null>(null);
  const [scrolled, setScrolled] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [windowId, setWindowId] = useState<WindowId>('24h');

  const loadQuality = useCallback(async () => {
    try {
      const data = await client.loadQuality(root, WINDOW_MS[windowId]);
      setPayload(data);
      setFailed(false);
    } catch {
      setFailed(true);
    }
  }, [client, root, windowId]);

  const loadClients = useCallback(async () => {
    try {
      setClients(await client.loadClients());
    } catch {
      setClients({ available: false });
    }
  }, [client]);

  const reload = useCallback(() => {
    void loadQuality();
    void loadClients();
  }, [loadQuality, loadClients]);

  useEffect(() => {
    void loadQuality();
  }, [loadQuality]);

  useEffect(() => {
    void loadClients();
  }, [loadClients]);

  const restartDaemon = useCallback(async () => {
    const api = typeof window !== 'undefined' ? window.electronAPI : undefined;
    if (!api?.restartDaemon) return;
    setRestarting(true);
    try {
      await api.restartDaemon();
    } catch {
      /* the pane stays up; the reload below is the retry */
    } finally {
      setRestarting(false);
    }
    void loadQuality();
  }, [loadQuality]);

  useUsefulPaint('quality', payload !== null || failed);

  return (
    <div className="flex flex-col h-full min-h-0">
      <Toolbar scrolled={scrolled} className="gap-3">
        <h2
          className="flex-1 min-w-0 text-[15px] leading-5 font-semibold truncate"
          style={{ color: 'var(--label)', letterSpacing: '-0.01em' }}
        >
          {t('title')}
        </h2>
        <SegmentedControl
          options={(Object.keys(WINDOW_MS) as WindowId[]).map((id) => ({
            value: id,
            label: t(WINDOW_KEY[id]),
          }))}
          value={windowId}
          onChange={(id) => {
            setFailed(false);
            setWindowId(id);
          }}
          aria-label={t('windowLabel')}
        />
        <Button
          variant="icon"
          icon="refresh"
          onClick={reload}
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
        ) : payload === null ? (
          <div className="flex flex-col gap-6 px-4 py-4 mx-auto w-full" style={{ maxWidth: 720 }}>
            <Card>
              <SkeletonRows rows={5} />
            </Card>
          </div>
        ) : (
          <div className="flex flex-col gap-6 px-4 py-4 mx-auto w-full" style={{ maxWidth: 720 }}>
            <p className="text-[13px] leading-[18px] px-1" style={{ color: 'var(--label-secondary)' }}>
              {t('intro')}
            </p>
            <AlertsSection payload={payload} />
            <ClientsSection clients={clients} />
            <RunsSection payload={payload} />
            <RoutingSection payload={payload} />
            <EvidenceSection payload={payload} />
            <FreshnessSection payload={payload} />
          </div>
        )}
      </div>
    </div>
  );
}

// ── 1. Alerts ────────────────────────────────────────────────────────

function AlertsSection({ payload }: { payload: ProjectQualityPayload }) {
  const { t } = useTranslation('quality');
  return (
    <Section title={t('sectionAlerts')}>
      <BodyText>{t('sectionAlertsBody')}</BodyText>
      {payload.alerts.length === 0 ? (
        <Card>
          <EmptyState
            compact
            icon="check"
            title={t('alertsEmptyTitle')}
            subtitle={t('alertsEmptyBody')}
          />
        </Card>
      ) : (
        <Card>
          <ul aria-label={t('sectionAlerts')} className="flex flex-col">
            {payload.alerts.map((alert, i) => {
              const copy = alertCopy(alert, t);
              return (
                <li
                  key={`${alert.code}-${i}`}
                  className="flex items-start gap-2.5 px-3 py-2.5"
                  style={{
                    borderBottom:
                      i === payload.alerts.length - 1 ? 'none' : '0.5px solid var(--separator)',
                  }}
                >
                  <Badge tone={severityTone(alert.severity)} className="shrink-0 mt-px">
                    {t(severityKey(alert.severity))}
                  </Badge>
                  <div className="flex-1 min-w-0">
                    <div
                      className="text-[13px] leading-4 font-medium"
                      style={{ color: 'var(--label)' }}
                    >
                      {copy.title}
                    </div>
                    <div
                      className="text-[11px] leading-[15px] mt-0.5"
                      style={{ color: 'var(--label-secondary)' }}
                    >
                      {copy.body}
                    </div>
                  </div>
                </li>
              );
            })}
          </ul>
        </Card>
      )}
    </Section>
  );
}

// ── 2. Active clients & engines ──────────────────────────────────────

function ClientsSection({ clients }: { clients: QualityClientsResult | null }) {
  const { t } = useTranslation('quality');
  const openClients = () => {
    void (typeof window !== 'undefined' ? window.electronAPI?.openClients?.() : undefined);
  };
  return (
    <Section title={t('sectionClients')}>
      <BodyText>{t('sectionClientsBody')}</BodyText>
      {clients === null ? (
        <Card>
          <SkeletonRows rows={4} />
        </Card>
      ) : clients.available ? (
        <>
          {clients.activeSessions !== null && (
            <BodyText>
              {t('activeSessions', { sessions: formatNumber(clients.activeSessions) })}
            </BodyText>
          )}
          <Card>
            {clients.rows.map((row, i) => (
              <ClientRow key={row.key} row={row} last={i === clients.rows.length - 1} />
            ))}
          </Card>
          {clients.canManage && (
            <div className="px-1">
              <Button onClick={openClients}>{t('manageClients')}</Button>
            </div>
          )}
        </>
      ) : (
        <Card>
          <EmptyState
            compact
            icon="cable"
            title={t('clientsUnavailableTitle')}
            subtitle={t('clientsUnavailableBody')}
          />
        </Card>
      )}
    </Section>
  );
}

function ClientRow({ row, last }: { row: QualityClientRow; last: boolean }) {
  const { t } = useTranslation('quality');
  const captions: string[] = [];
  if (row.configPath) captions.push(row.configPath);
  if (row.hook === 'active') captions.push(t('hookActive'));
  if (row.hook === 'missing') captions.push(t('hookMissing'));
  const pickup = pickupKey(row.pickup);
  if (pickup) captions.push(t(pickup));
  const caption = captions.join(' · ');
  return (
    <div
      className="flex items-center gap-2.5 px-3"
      style={{
        minHeight: 44,
        borderBottom: last ? 'none' : '0.5px solid var(--separator)',
      }}
    >
      <div className="flex-1 min-w-0">
        <div className="flex items-center gap-2">
          <span className="text-[13px] leading-4 truncate" style={{ color: 'var(--label)' }}>
            {row.product}
          </span>
          {row.activeNow && <Badge tone="green">{t('activeNow')}</Badge>}
        </div>
        {caption && (
          <div
            className="text-[11px] leading-[13px] truncate mt-0.5"
            style={{ color: 'var(--label-secondary)' }}
            title={caption}
          >
            {caption}
          </div>
        )}
      </div>
      {/* The dot is decoration next to the word — colour never carries it alone. */}
      <span
        className="flex items-center gap-1.5 shrink-0 text-[13px] leading-4"
        style={{ color: 'var(--label-secondary)' }}
      >
        <span aria-hidden="true" className="flex">
          <StatusDot tone={clientStatusTone(row.status)} />
        </span>
        {t(clientStatusKey(row.status))}
      </span>
    </div>
  );
}

// ── 3. Recent context & task runs ────────────────────────────────────

function runMeta(run: QualityRecentRun, t: Translate): string {
  const parts: string[] = [
    t('runSources', { sources: formatNumber(run.result_count) }),
    relativeTime(run.ts),
  ];
  if (typeof run.result_tokens === 'number') {
    parts.push(t('runTokens', { tokens: formatNumber(run.result_tokens) }));
  }
  if (typeof run.latency_ms === 'number') {
    parts.push(t('runLatency', { ms: formatNumber(Math.round(run.latency_ms)) }));
  }
  return parts.join(' · ');
}

function RunsSection({ payload }: { payload: ProjectQualityPayload }) {
  const { t } = useTranslation('quality');
  return (
    <Section title={t('sectionRuns')}>
      <BodyText>{t('sectionRunsBody')}</BodyText>
      {payload.recent_runs.length === 0 ? (
        <Card>
          <EmptyState
            compact
            icon="search"
            title={t('runsEmptyTitle')}
            subtitle={t('runsEmptyBody')}
          />
        </Card>
      ) : (
        <Card>
          {payload.recent_runs.map((run, i) => (
            <div
              key={`${run.ts}-${run.tool}-${i}`}
              className="px-3 py-2"
              style={{
                borderBottom:
                  i === payload.recent_runs.length - 1 ? 'none' : '0.5px solid var(--separator)',
              }}
            >
              <div className="flex items-start gap-2">
                <div className="flex-1 min-w-0">
                  <div
                    className="text-[13px] leading-4 truncate"
                    style={{ color: 'var(--label)' }}
                    title={run.params_summary || undefined}
                  >
                    {friendlyTool(run.tool, t)}
                  </div>
                  {run.params_summary && (
                    <div
                      className="text-[11px] leading-[15px] truncate"
                      style={{ color: 'var(--label-secondary)' }}
                      title={run.params_summary}
                    >
                      {run.params_summary}
                    </div>
                  )}
                  <div
                    className="text-[11px] leading-[15px] tabular-nums"
                    style={{ color: 'var(--label-secondary)' }}
                  >
                    {runMeta(run, t)}
                  </div>
                </div>
                <span className="shrink-0">
                  {run.is_error ? (
                    <Badge tone="red">{t('badgeError')}</Badge>
                  ) : run.has_evidence ? (
                    <Badge tone="green">{t('badgeEvidence')}</Badge>
                  ) : run.result_count === 0 ? (
                    <Badge tone="orange">{t('badgeNoSources')}</Badge>
                  ) : null}
                </span>
              </div>
            </div>
          ))}
        </Card>
      )}
    </Section>
  );
}

// ── 4. Tool routing & savings ────────────────────────────────────────

function RoutingSection({ payload }: { payload: ProjectQualityPayload }) {
  const { t } = useTranslation('quality');
  const total = payload.activity.total_calls;
  return (
    <Section title={t('sectionRouting')}>
      <BodyText>{t('sectionRoutingBody')}</BodyText>
      <Card>
        {payload.families.map((fam, i) => (
          <ListRow
            key={fam.family}
            label={t(familyLabelKey(fam.family))}
            value={t('familyValue', {
              calls: formatNumber(fam.calls),
              pct:
                fam.share_pct === null
                  ? t('noValue')
                  : formatNumber(Math.round(fam.share_pct)),
            })}
            last={
              i === payload.families.length - 1 && total > 0 && payload.routing.length === 0
            }
          />
        ))}
        {total === 0 ? (
          <EmptyState
            compact
            icon="monitoring"
            title={t('routingEmptyTitle')}
            subtitle={t('routingEmptyBody')}
          />
        ) : (
          payload.routing.map((entry, i) => (
            <RoutingRow
              key={`${entry.tool}-${i}`}
              entry={entry}
              last={i === payload.routing.length - 1}
            />
          ))
        )}
      </Card>
      <SavingsBlock payload={payload} />
    </Section>
  );
}

function RoutingRow({ entry, last }: { entry: QualityRoutingEntry; last: boolean }) {
  const { t } = useTranslation('quality');
  const name = friendlyTool(entry.tool, t);
  const meta =
    t('routingMeta', {
      pct: formatNumber(Math.round(entry.share_pct)),
      calls: formatNumber(entry.calls),
      ms: formatNumber(Math.round(entry.avg_latency_ms)),
    }) +
    (entry.error_count > 0
      ? ` · ${t('routingErrors', { errors: formatNumber(entry.error_count) })}`
      : '');
  return (
    <div
      className="px-3 py-2.5"
      style={{ borderBottom: last ? 'none' : '0.5px solid var(--separator)' }}
    >
      <div className="flex items-baseline justify-between gap-3">
        <span className="text-[13px] leading-4 truncate" style={{ color: 'var(--label)' }}>
          {name}
        </span>
        <span
          className="text-[11px] leading-[15px] tabular-nums shrink-0"
          style={{ color: 'var(--label-secondary)' }}
        >
          {t('pctValue', { pct: formatNumber(Math.round(entry.share_pct)) })}
        </span>
      </div>
      <div className="mt-1.5">
        <ShareBar label={t('shareBarLabel', { name })} pct={entry.share_pct} />
      </div>
      <div
        className="mt-1 text-[11px] leading-[15px] tabular-nums"
        style={{ color: 'var(--label-secondary)' }}
      >
        {meta}
      </div>
    </div>
  );
}

function SavingsBlock({ payload }: { payload: ProjectQualityPayload }) {
  const { t } = useTranslation('quality');
  const savings = payload.savings;
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-col gap-1 px-1">
        <h4 className="text-[13px] leading-4 font-semibold" style={{ color: 'var(--label)' }}>
          {t('savingsTitle')}
        </h4>
        <BodyText>{t('savingsBody')}</BodyText>
        <BodyText>{t('savingsInstallWide')}</BodyText>
      </div>
      {savings === null ? (
        <Card>
          <EmptyState
            compact
            icon="savings"
            title={t('savingsUnavailableTitle')}
            subtitle={t('savingsUnavailableBody')}
          />
        </Card>
      ) : !savings.enough_data ? (
        <Card>
          <p
            className="px-3 py-3 text-[13px] leading-[18px]"
            style={{ color: 'var(--label-secondary)' }}
          >
            {t('alertSavingsInsufficientTitle')}{' '}
            {t('alertSavingsInsufficientBody', {
              calls: formatNumber(savings.calls),
              min: formatNumber(savings.min_measured_calls),
            })}
          </p>
        </Card>
      ) : (
        <Card>
          <ListRow
            label={t('rowInputTokensSaved')}
            value={`${t('pctValue', { pct: formatNumber(Math.round(savings.reduction_pct)) })} · ${t('runTokens', { tokens: compact(savings.tokens_saved) })}`}
          />
          <ListRow
            label={t('rowValueSaved')}
            value={`$${savings.usd_saved.toFixed(2)}`}
          />
          <ListRow label={t('rowMeasuredCalls')} value={formatNumber(savings.calls)} />
          <ListRow
            label={t('rowPriceModel')}
            value={t('priceRate', {
              model: savings.price_model,
              rate: savings.price_per_mtok_usd.toFixed(2),
            })}
          />
          <ListRow
            label={t('rowRedirect')}
            value={
              savings.redirect_active === null
                ? t('noValue')
                : savings.redirect_active
                  ? t('redirectOn')
                  : t('redirectOff')
            }
            last
          />
        </Card>
      )}
    </div>
  );
}

// ── 5. Evidence, relevance & quality signals ─────────────────────────

function EvidenceSection({ payload }: { payload: ProjectQualityPayload }) {
  const { t } = useTranslation('quality');
  const ev = payload.evidence;
  // The evidence block carries no run total of its own: context/task runs
  // are the task plus context families from the activity block.
  const totalRuns = payload.activity.task_runs + payload.activity.context_runs;
  const q = payload.quality;
  const evidenceRate = percentFromRate(ev.evidence_rate);
  return (
    <Section title={t('sectionEvidence')}>
      <BodyText>{t('sectionEvidenceBody')}</BodyText>
      <Card>
        <ListRow label={t('rowContextSuccess')} value={ratePctText(ev.context_success_rate, t)} />
        <ListRow
          label={t('rowRunsWithSources')}
          value={
            evidenceRate === null
              ? t('noValue')
              : t('runsWithSourcesValue', {
                  pct: formatNumber(Math.round(evidenceRate)),
                  withSources: formatNumber(ev.evidence_runs),
                  total: formatNumber(totalRuns),
                })
          }
        />
        <ListRow label={t('rowZeroResult')} value={formatNumber(ev.zero_result_runs)} />
        <ListRow
          label={t('rowAvgSources')}
          value={
            ev.avg_sources_per_run === null
              ? t('noValue')
              : formatNumber(ev.avg_sources_per_run, {
                  minimumFractionDigits: 1,
                  maximumFractionDigits: 1,
                })
          }
        />
        <ListRow
          label={t('rowAvgTokens')}
          value={
            ev.avg_result_tokens === null
              ? t('noValue')
              : formatNumber(Math.round(ev.avg_result_tokens))
          }
        />
        <ListRow label={t('rowContextRuns')} value={formatNumber(totalRuns)} last />
      </Card>
      {q === null ? (
        <Card>
          <EmptyState
            compact
            icon="description"
            title={t('indexUnavailableTitle')}
            subtitle={t('indexUnavailableBody')}
          />
        </Card>
      ) : (
        <>
          <Card>
            <ListRow label={t('rowFiles')} value={formatNumber(q.files)} />
            <ListRow label={t('rowSymbols')} value={formatNumber(q.symbols)} />
            <ListRow label={t('rowEdges')} value={formatNumber(q.edges)} />
            <ListRow label={t('rowEdgeConfidence')} value={ratePctText(q.edge_confidence, t)} />
            <ListRow
              label={t('rowComplexHotspots')}
              value={formatNumber(q.complexity_hotspots)}
              last={q.resolution_tiers.length === 0}
            />
            {q.resolution_tiers.map((tier, i) => (
              <div
                key={`${tier.tier}-${i}`}
                className="px-3 py-2.5"
                style={{
                  borderTop: '0.5px solid var(--separator)',
                  borderBottom:
                    i === q.resolution_tiers.length - 1 ? 'none' : '0.5px solid var(--separator)',
                }}
              >
                <div className="flex items-baseline justify-between gap-3">
                  <span
                    className="text-[13px] leading-4 truncate"
                    style={{ color: 'var(--label)' }}
                  >
                    {tier.tier}
                  </span>
                  <span
                    className="text-[11px] leading-[15px] tabular-nums shrink-0"
                    style={{ color: 'var(--label-secondary)' }}
                  >
                    {t('pctValue', { pct: formatNumber(Math.round(tier.share_pct)) })}
                  </span>
                </div>
                <div className="mt-1.5">
                  <ShareBar
                    label={t('shareBarLabel', { name: tier.tier })}
                    pct={tier.share_pct}
                  />
                </div>
              </div>
            ))}
          </Card>
          {q.truncated && (
            <BodyText>
              {t('truncatedNote', {
                found: formatNumber(q.truncated.found),
                limit: formatNumber(q.truncated.limit),
              })}
            </BodyText>
          )}
        </>
      )}
    </Section>
  );
}

// ── 6. Freshness & session budget ────────────────────────────────────

function FreshnessSection({ payload }: { payload: ProjectQualityPayload }) {
  const { t } = useTranslation('quality');
  const fr = payload.freshness;
  const lastTs = fr.last_indexed ? Date.parse(fr.last_indexed) : Number.NaN;
  const lastIndexedValue = Number.isNaN(lastTs)
    ? t('never')
    : `${relativeTime(lastTs)} · ${formatDate(lastTs)}`;
  const shortSha = (sha: string | null) => (sha ? sha.slice(0, 7) : t('noValue'));
  const gitWord =
    fr.repo_is_stale === null
      ? t('gitUnavailable')
      : fr.repo_is_stale
        ? t('gitNewer')
        : t('gitMatches');
  const gitValue =
    fr.index_head_sha || fr.current_head_sha
      ? `${gitWord} · ${t('gitShaCaption', {
          indexSha: shortSha(fr.index_head_sha),
          currentSha: shortSha(fr.current_head_sha),
        })}`
      : gitWord;
  const peak = peakTokensFromAlerts(payload.alerts);
  return (
    <Section title={t('sectionFreshness')}>
      <BodyText>{t('sectionFreshnessBody')}</BodyText>
      <Card>
        <ListRow label={t('rowLastIndexed')} value={lastIndexedValue} />
        <ListRow
          label={t('rowIndexStatus')}
          value={
            <Badge tone={fr.index_age_stale ? 'orange' : 'green'}>
              {fr.index_age_stale ? t('indexStale') : t('indexFresh')}
            </Badge>
          }
        />
        <ListRow label={t('rowGitHead')} value={gitValue} />
        <ListRow
          label={t('rowPeakBudget')}
          value={
            peak === null
              ? t('budgetBelow')
              : t('runTokens', { tokens: formatNumber(Math.round(peak)) })
          }
          last
        />
      </Card>
      <BodyText>{t('budgetBody')}</BodyText>
    </Section>
  );
}
