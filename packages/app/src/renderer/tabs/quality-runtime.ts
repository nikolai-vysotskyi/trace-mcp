/**
 * Pure runtime for the Quality tab.
 *
 * The React-free pieces of the surface, following the Insights split
 * (Insights.tsx vs insights-runtime.ts): the daemon payload types, the
 * QualityClient contract the component renders against, and the mapping
 * from the desktop app's client reports to the four engine rows the screen
 * shows. Keeping the mapping here makes it testable without a DOM and
 * keeps Quality.tsx to rendering.
 *
 * The default client reads the quality payload and the live-session list
 * from the daemon (through daemonFetch, so the read carries its usual
 * ceiling) and the configured-client reports over the Electron bridge.
 */

import { BASE, daemonFetch } from '../daemon-fetch';

// ── Daemon payload (GET /api/projects/quality) ───────────────────────

export type ToolFamily = 'task' | 'context' | 'retrieval' | 'other';
export type AlertSeverity = 'info' | 'warning' | 'critical';

export type QualityAlertCode =
  | 'index_missing'
  | 'index_old'
  | 'index_git_stale'
  | 'index_truncated'
  | 'budget_pressure'
  | 'budget_high'
  | 'budget_critical'
  | 'context_errors'
  | 'low_evidence'
  | 'no_context_runs'
  | 'redirect_inactive'
  | 'savings_insufficient'
  | 'no_activity';

export interface QualityAlert {
  code: QualityAlertCode;
  severity: AlertSeverity;
  value?: number;
  value2?: number;
  threshold?: number;
}

export interface QualityRecentRun {
  ts: number;
  session_id: string;
  tool: string;
  family: ToolFamily;
  params_summary: string;
  result_count: number;
  result_tokens?: number;
  latency_ms?: number;
  is_error: boolean;
  has_evidence: boolean;
}

export interface QualityRoutingEntry {
  tool: string;
  family: ToolFamily;
  calls: number;
  share_pct: number;
  avg_latency_ms: number;
  error_count: number;
}

export interface QualitySavings {
  available: true;
  enough_data: boolean;
  calls: number;
  tokens_saved: number;
  reduction_pct: number;
  usd_saved: number;
  price_model: string;
  price_per_mtok_usd: number;
  model_source: string;
  redirect_active: boolean | null;
  min_measured_calls: number;
  since: string | null;
}

export interface ProjectQualityPayload {
  project: string;
  generated_at: string;
  window_ms: number;
  window_end: number;
  recording_since: number | null;
  activity: {
    total_calls: number;
    task_runs: number;
    context_runs: number;
    error_calls: number;
    error_rate: number;
    context_share_pct: number | null;
  };
  recent_runs: QualityRecentRun[];
  routing: QualityRoutingEntry[];
  families: Array<{ family: ToolFamily; calls: number; share_pct: number | null }>;
  savings: QualitySavings | null;
  evidence: {
    evidence_runs: number;
    evidence_rate: number | null;
    zero_result_runs: number;
    error_runs: number;
    avg_sources_per_run: number | null;
    avg_result_tokens: number | null;
    context_success_rate: number | null;
  };
  quality: null | {
    files: number;
    symbols: number;
    edges: number;
    last_indexed: string | null;
    edge_confidence: number | null;
    resolution_tiers: Array<{ tier: string; edges: number; share_pct: number }>;
    complexity_hotspots: number;
    truncated: null | { found: number; limit: number };
  };
  freshness: {
    last_indexed: string | null;
    age_ms: number | null;
    stale_after_ms: number;
    index_age_stale: boolean;
    index_head_sha: string | null;
    current_head_sha: string | null;
    repo_is_stale: boolean | null;
  };
  alerts: QualityAlert[];
}

// ── Client / engine rows ─────────────────────────────────────────────

export const CLIENT_KEYS = ['claude-code', 'codex', 'opencode', 'orchestrator'] as const;
export type ClientKey = (typeof CLIENT_KEYS)[number];

/** Product names: the same in every locale. */
export const CLIENT_DEFS: ReadonlyArray<{ key: ClientKey; product: string }> = [
  { key: 'claude-code', product: 'Claude Code' }, // i18n-exempt — product name
  { key: 'codex', product: 'Codex' }, // i18n-exempt — product name
  { key: 'opencode', product: 'OpenCode' }, // i18n-exempt — product name
  { key: 'orchestrator', product: 'Orchestrator' }, // i18n-exempt — product name
];

export type QualityClientStatus =
  | 'configured'
  | 'stale'
  | 'legacy'
  | 'manual'
  | 'missing'
  | 'unknown'
  | 'not_detected';

export interface QualityClientRow {
  key: ClientKey;
  product: string;
  status: QualityClientStatus;
  configPath: string | null;
  hook?: 'active' | 'missing' | 'na' | null;
  pickup?: 'hot-reload' | 'reload-window' | 'restart-session' | 'restart-app' | null;
  staleReason?: string;
  activeNow: boolean;
}

export interface RichClientStatus {
  client: string;
  configPath: string | null;
  status: 'missing' | 'up_to_date' | 'stale' | 'legacy' | 'unmanageable' | 'unknown';
  staleReason?: string;
  hook?: 'active' | 'missing' | 'na' | null;
  pickup?: 'hot-reload' | 'reload-window' | 'restart-session' | 'restart-app' | null;
}

export interface DetectedClientRow {
  name: string;
  configPath: string;
  hasTraceMcp: boolean;
}

/**
 * The four engine rows from the two desktop reports plus the live-session
 * names. Rich status wins; detection fills the gap; neither is
 * "not detected" — a claim about this machine, never a guess about the
 * entry. `orchestrator` rides the same reports: its rich status is its
 * connector state, and detection just says the `ao` CLI is installed.
 */
export function buildClientRows(
  statuses: ReadonlyArray<RichClientStatus> | undefined,
  detected: ReadonlyArray<DetectedClientRow> | undefined,
  liveNames: ReadonlyArray<string>,
): QualityClientRow[] {
  const live = new Set(
    liveNames.map((n) => n.trim().toLowerCase()).filter(Boolean),
  );
  return CLIENT_DEFS.map((def) => {
    const rich = statuses?.find((s) => s.client === def.key);
    const det = detected?.find((d) => d.name === def.key);
    let status: QualityClientStatus;
    if (rich) {
      switch (rich.status) {
        case 'up_to_date':
          status = 'configured';
          break;
        case 'stale':
          status = 'stale';
          break;
        case 'legacy':
          status = 'legacy';
          break;
        case 'unmanageable':
          status = 'manual';
          break;
        case 'missing':
          status = det ? 'missing' : 'not_detected';
          break;
        default:
          status = 'unknown';
      }
    } else if (det) {
      status = det.hasTraceMcp ? 'configured' : 'missing';
    } else {
      status = 'not_detected';
    }
    return {
      key: def.key,
      product: def.product,
      status,
      configPath: rich?.configPath ?? det?.configPath ?? null,
      hook: rich?.hook,
      pickup: rich?.pickup,
      staleReason: rich?.staleReason,
      activeNow: live.has(def.key) || live.has(def.product.toLowerCase()),
    };
  });
}

// ── Labels and small derivations ─────────────────────────────────────

/** MCP tool id → quality catalogue key. Unknown tools fall back to the raw id. */
const TOOL_LABEL_KEYS: Record<string, string> = {
  get_task_context: 'toolTaskContext',
  get_feature_context: 'toolFeatureContext',
  get_context_bundle: 'toolContextBundle',
  pack_context: 'toolPackContext',
  plan_turn: 'toolTurnPlan',
};

export function toolLabelKey(tool: string): string | null {
  return TOOL_LABEL_KEYS[tool] ?? null;
}

/** Family → quality catalogue key (`task` reuses the task-context wording). */
export function familyLabelKey(family: ToolFamily): string {
  switch (family) {
    case 'task':
      return 'toolTaskContext';
    case 'context':
      return 'familyContext';
    case 'retrieval':
      return 'familyRetrieval';
    default:
      return 'familyOther';
  }
}

/**
 * The payload carries no explicit peak-session figure; the budget alert's
 * `value` is the peak that tripped it. No budget alert means no session
 * crossed the first threshold.
 */
export function peakTokensFromAlerts(alerts: ReadonlyArray<QualityAlert>): number | null {
  const hit = alerts.find((a) => a.code.startsWith('budget_'));
  return hit && typeof hit.value === 'number' ? hit.value : null;
}

/**
 * The daemon's `_rate` fields may arrive as a 0–1 fraction or a 0–100
 * percent depending on the field; anything at most 1 is read as a
 * fraction. (A true 1% rate would read as 100% — the one ambiguous point,
 * accepted rather than guessing per field.)
 */
export function percentFromRate(value: number | null | undefined): number | null {
  if (value === null || value === undefined || Number.isNaN(value)) return null;
  return value >= 0 && value <= 1 ? value * 100 : value;
}

// ── Client contract + default implementation ─────────────────────────

export type QualityClientsResult =
  | {
      available: true;
      rows: QualityClientRow[];
      activeSessions: number | null;
      canManage: boolean;
    }
  | { available: false };

export interface QualityClient {
  loadQuality(root: string, windowMs: number): Promise<ProjectQualityPayload>;
  loadClients(): Promise<QualityClientsResult>;
}

export const defaultQualityClient: QualityClient = {
  async loadQuality(root, windowMs) {
    const res = await daemonFetch(
      `${BASE}/api/projects/quality?project=${encodeURIComponent(root)}&window=${windowMs}`,
    );
    if (!res.ok) throw new Error(String(res.status));
    return (await res.json()) as ProjectQualityPayload;
  },

  async loadClients() {
    const api = typeof window !== 'undefined' ? window.electronAPI : undefined;
    const getStatuses = api?.getMcpClientStatuses;
    const detect = api?.detectMcpClients;
    /* No bridge at all: the desktop app is what reports client status, and
       a browser tab cannot invent it. */
    if (!getStatuses && !detect) return { available: false };

    let statuses: RichClientStatus[] | undefined;
    let detected: DetectedClientRow[] | undefined;
    let answered = false;
    if (getStatuses) {
      try {
        const rich = await getStatuses('global');
        if (rich?.ok && rich.statuses) {
          statuses = rich.statuses;
          answered = true;
        }
      } catch {
        /* fall through to detection */
      }
    }
    if (detect) {
      try {
        const rows = await detect();
        if (Array.isArray(rows)) {
          detected = rows;
          answered = true;
        }
      } catch {
        /* both reports failed → unavailable below */
      }
    }
    if (!answered) return { available: false };

    /* Live sessions are best-effort: their absence must not blank the
       configured rows, so a failed read leaves the count unknown. */
    let liveNames: string[] = [];
    let activeSessions: number | null = null;
    try {
      const res = await daemonFetch(`${BASE}/api/clients`);
      if (res.ok) {
        const data = (await res.json()) as {
          clients?: Array<{ id?: string; name?: string }>;
        };
        const clients = data.clients ?? [];
        liveNames = clients
          .map((c) => c.name ?? c.id ?? '')
          .filter((n) => n !== '');
        activeSessions = clients.length;
      }
    } catch {
      /* configured rows still render */
    }

    return {
      available: true,
      rows: buildClientRows(statuses, detected, liveNames),
      activeSessions,
      canManage: typeof api?.openClients === 'function',
    };
  },
};
