/**
 * Pure runtime for the Insights tab.
 *
 * This file contains the React-free pieces of the insights surface:
 *   - the report catalog (3 reports for slice 1)
 *   - the JSON-RPC request envelope helper
 *   - per-report result flatteners that normalise tool payloads into a
 *     uniform { rows: Array<{ primary, secondary, badge? }> } shape
 *   - an InsightsClient contract + defaultInsightsClient that opens an
 *     ephemeral MCP session per call (same pattern as notebook-runtime.ts)
 *
 * Why is this split out from Insights.tsx? Same reason as notebook-runtime.ts:
 * the project-root vitest config has no React/jsdom toolchain, and pnpm
 * --frozen-lockfile on CI does not hoist `react` to the root node_modules.
 * Keeping the testable surface React-free avoids the import trap.
 *
 * Keep this file free of React COMPONENTS and DOM types. It does import the
 * i18n runtime (TRA-384), which reaches react-i18next: the row text these
 * flatteners build is read by a person and cannot stay English. The report
 * catalogue holds catalogue KEYS rather than resolved strings, so the picker
 * re-renders when the language changes rather than freezing whatever language
 * was active at import.
 */

import { DAEMON_TOOL_TIMEOUT_MS, daemonFetch } from '../daemon-fetch';
import { t } from '../i18n';
import { formatNumber } from '../i18n/format';

const BASE = 'http://127.0.0.1:3741';

// ── Report catalog ───────────────────────────────────────────────────
// Three high-signal reports for slice 1. Extending this catalogue is a
// deliberate decision — do not auto-add tools just because they are
// read-only. Each entry maps a report id to the MCP tool it calls and
// (optionally) a transform that produces the tool arguments.

export type ReportId = 'claudemd_drift' | 'pagerank' | 'risk_hotspots' | 'startup_context';

export interface ReportDef {
  id: ReportId;
  /** Catalogue keys, not words — see the note at the top of this file. */
  titleKey: string;
  descriptionKey: string;
  mcpTool: string;
  /**
   * Build the `arguments` object for the JSON-RPC `tools/call` envelope.
   * The project root is passed through so reports that scope to a path
   * can wire it in; trace-mcp itself reads the active project from the
   * `?project=` query string so most reports take no arguments.
   */
  argTransform: (projectRoot: string) => Record<string, unknown>;
}

export const INSIGHT_REPORTS: ReportDef[] = [
  {
    id: 'claudemd_drift',
    titleKey: 'insights:reportDriftTitle',
    descriptionKey: 'insights:reportDriftDescription',
    mcpTool: 'check_claudemd_drift',
    argTransform: () => ({}),
  },
  {
    id: 'pagerank',
    titleKey: 'insights:reportPagerankTitle',
    descriptionKey: 'insights:reportPagerankDescription',
    mcpTool: 'get_pagerank',
    argTransform: () => ({ limit: 20 }),
  },
  {
    id: 'risk_hotspots',
    titleKey: 'insights:reportRiskTitle',
    descriptionKey: 'insights:reportRiskDescription',
    mcpTool: 'get_risk_hotspots',
    argTransform: () => ({ limit: 20 }),
  },
  {
    id: 'startup_context',
    titleKey: 'insights:reportStartupTitle',
    descriptionKey: 'insights:reportStartupDescription',
    mcpTool: 'get_startup_context_audit',
    argTransform: () => ({}),
  },
];

export const REPORT_BY_ID: Record<ReportId, ReportDef> = INSIGHT_REPORTS.reduce(
  (acc, r) => {
    acc[r.id] = r;
    return acc;
  },
  {} as Record<ReportId, ReportDef>,
);

// ── Row shape ────────────────────────────────────────────────────────
// Every report flattens to the same row shape so the renderer can use a
// single component. `primary` is the dominant label (file path / line),
// `secondary` is supporting context, and `badge` is the small chip on
// the right (severity, score, etc.).

export interface InsightRow {
  primary: string;
  secondary?: string;
  badge?: string;
}

export interface InsightRows {
  rows: InsightRow[];
}

// ── Request shaping ──────────────────────────────────────────────────

interface JsonRpcCall {
  jsonrpc: '2.0';
  id: number;
  method: 'tools/call';
  params: {
    name: string;
    arguments: Record<string, unknown>;
  };
}

/**
 * Build the JSON-RPC `tools/call` envelope for a given report. Pure —
 * does not touch the network. Used by the default client AND by tests
 * to assert request shape without mocking fetch.
 */
export function buildRpcCall(reportId: ReportId, projectRoot: string, id: number = 2): JsonRpcCall {
  const def = REPORT_BY_ID[reportId];
  // A programmer assertion, not a message: the picker cannot produce an id
  // this map does not have, so this never reaches the error box.
  if (!def) throw new Error(`Unknown report id: ${reportId}`);
  return {
    jsonrpc: '2.0',
    id,
    method: 'tools/call',
    params: {
      name: def.mcpTool,
      arguments: def.argTransform(projectRoot),
    },
  };
}

/**
 * Every report calls a tool that is outside the daemon's default preset, and a
 * tool outside the preset is registered-but-disabled: `tools/call` comes back
 * `Tool <name> disabled` rather than running. `load_tools` is the escape hatch
 * (TRA-402) — it is ungated precisely so a session can pull in what it needs.
 * Sending it before the report call is what makes the Insights tab work
 * against a stock daemon.
 */
export function buildLoadToolsCall(reportId: ReportId, id: number = 2): JsonRpcCall {
  const def = REPORT_BY_ID[reportId];
  if (!def) throw new Error(`Unknown report id: ${reportId}`);
  return {
    jsonrpc: '2.0',
    id,
    method: 'tools/call',
    params: { name: 'load_tools', arguments: { tools: [def.mcpTool] } },
  };
}

// ── Result shaping ───────────────────────────────────────────────────
// Each MCP tool returns a slightly different payload. The renderer needs
// a uniform shape, so we flatten here. A missing/`null` payload (the daemon
// truly has nothing to say) flattens to zero rows — that's the real empty
// state. A payload that IS present but doesn't match any shape we know
// throws instead (TRA-1068): five bugs in production were a mapping
// silently returning [] on a field-name mismatch and the renderer drawing
// "nothing to report" over what was actually broken parsing.

function shortFile(file: string): string {
  // Strip a leading project root if it leaked through (the tool usually
  // returns repo-relative paths but we play it safe).
  return file.replace(/^.*?\/(?=src\/|packages\/|tests\/|plans\/|docs\/)/, '');
}

/** Nullish payload = genuinely nothing to report; anything else must resolve to a real shape. */
function unrecognizedShape(): never {
  throw new Error(t('insights:errorUnrecognizedShape'));
}

export function flattenDriftRows(payload: unknown): InsightRows {
  if (payload === null || payload === undefined) return { rows: [] };
  const p = payload as {
    issues?: Array<{
      file?: string;
      line?: number;
      category?: string;
      issue?: string;
      severity?: string;
      fix?: string;
    }>;
  };
  if (!Array.isArray(p.issues)) {
    if (Object.keys(p).length === 0) return { rows: [] };
    return unrecognizedShape();
  }
  const rows = p.issues.map((it) => {
    const location = it.line ? `${shortFile(it.file ?? '?')}:${it.line}` : shortFile(it.file ?? '?');
    return {
      primary: t('insights:rowIssue', {
        location,
        issue: it.issue ?? t('insights:noDescription'),
      }),
      secondary: it.fix ? t('insights:rowFix', { fix: it.fix }) : it.category,
      badge: it.severity,
    };
  });
  return { rows };
}

export function flattenPagerankRows(payload: unknown): InsightRows {
  if (payload === null || payload === undefined) return { rows: [] };
  // get_pagerank's own code returns a bare array, but the tool-gate layer
  // (src/server/tool-gate-helpers.ts:rewriteResponseJson) wraps any
  // non-object top-level result as `{ data: [...] }` when it attaches hints
  // or budget metadata — which happens on effectively every call. `items` is
  // kept as a second envelope for tools that wrap that way natively.
  let arr: Array<{ file?: string; score?: number }>;
  if (Array.isArray(payload)) {
    arr = payload;
  } else if (typeof payload === 'object') {
    const obj = payload as { data?: unknown; items?: unknown };
    if (Array.isArray(obj.data)) arr = obj.data as Array<{ file?: string; score?: number }>;
    else if (Array.isArray(obj.items)) arr = obj.items as Array<{ file?: string; score?: number }>;
    else if (Object.keys(obj).length === 0) arr = [];
    else return unrecognizedShape();
  } else {
    return unrecognizedShape();
  }
  const rows = arr.map((it) => ({
    primary: shortFile(it.file ?? '?'),
    secondary:
      typeof it.score === 'number'
        ? t('insights:rowScore', { score: it.score.toFixed(4) })
        : undefined,
    badge: typeof it.score === 'number' ? it.score.toFixed(3) : undefined,
  }));
  return { rows };
}

export function flattenRiskHotspotRows(payload: unknown): InsightRows {
  if (payload === null || payload === undefined) return { rows: [] };
  if (typeof payload !== 'object') return unrecognizedShape();
  const p = payload as {
    hotspots?: Array<{
      file?: string;
      score?: number;
      max_cyclomatic?: number;
      commits?: number | null;
      assessment?: string;
    }>;
    // get_risk_hotspots' own "nothing found" shape (src/tools/register/git.ts)
    // has no `hotspots` key at all — a real empty result, not a parse miss.
    message?: string;
  };
  let hotspots: NonNullable<typeof p.hotspots>;
  if (Array.isArray(p.hotspots)) hotspots = p.hotspots;
  else if (typeof p.message === 'string') hotspots = [];
  else if (Object.keys(p).length === 0) hotspots = [];
  else return unrecognizedShape();
  const rows = hotspots.map((it) => ({
    primary: shortFile(it.file ?? '?'),
    secondary: t(it.assessment ? 'insights:rowHotspotConfidence' : 'insights:rowHotspot', {
      complexity: it.max_cyclomatic ?? '?',
      commits: it.commits === null ? 'n/a' : (it.commits ?? '?'),
      confidence: it.assessment,
    }),
    badge: typeof it.score === 'number' ? it.score.toFixed(1) : undefined,
  }));
  return { rows };
}

// ── Startup context audit (TRA-759) ──────────────────────────────────
// The one report that is about the user's whole machine rather than this
// project: the block of context every session pays for before the first
// message. Rows read top-down as the story — how big, what it cost, what it
// is made of, what made it get paid twice, and which MCP servers are in it.

const SOURCE_LABEL: Record<string, string> = {
  systemPromptToolSchemasAndInstructions: 'insights:sourceResidual',
  skills: 'insights:sourceSkills',
  deferredToolListing: 'insights:sourceDeferredTools',
  agentListing: 'insights:sourceAgentListing',
  mcpInstructions: 'insights:sourceMcpInstructions',
  memory: 'insights:sourceMemory',
  other: 'insights:sourceOther',
};

/* One label per recommendation kind. The payload also carries a ready-made
   English `evidence` sentence for the MCP consumer (an agent), but the app
   rebuilds the same claim from the structured fields so it speaks the user's
   language rather than the tool's. */
const RECOMMENDATION_LABEL: Record<string, string> = {
  unusedMcpServer: 'insights:recUnusedMcpServer',
  unusedSkill: 'insights:recUnusedSkill',
  duplicateInstructions: 'insights:recDuplicateInstructions',
};

const CAUSE_LABEL: Record<string, string> = {
  compact: 'insights:causeCompact',
  ttlExpiry: 'insights:causeTtlExpiry',
  modelSwitch: 'insights:causeModelSwitch',
  toolsChanged: 'insights:causeToolsChanged',
  listingChanged: 'insights:causeListingChanged',
  unexplained: 'insights:causeUnexplained',
};

/** A hook's own name is the actionable part, so it is kept verbatim. */
function sourceLabel(source: string): string {
  if (source.startsWith('hook:')) {
    return t('insights:sourceHook', { name: source.slice('hook:'.length) });
  }
  const key = SOURCE_LABEL[source];
  return key ? t(key) : source;
}

interface StartupAudit {
  days?: number;
  sessions?: { fresh?: number };
  startupTokens?: { p10?: number; median?: number; p90?: number };
  sources?: Array<{
    source?: string;
    meanTokens?: number;
    pctOfStartup?: number;
    sessions?: number;
    itemised?: boolean;
  }>;
  cost?: { startupUsd?: number; inputSideUsd?: number; pctOfInputBill?: number };
  recommendations?: Array<{
    kind?: string;
    target?: string;
    tokensPerSession?: number;
    usdOverWindow?: number;
    sessionsObserved?: number;
  }>;
  cacheBreakers?: Array<{ cause?: string; events?: number; extraUsd?: number }>;
  mcpServers?: Array<{ server?: string; sessionsPresent?: number; toolCalls?: number }>;
}

export function flattenStartupContextRows(payload: unknown): InsightRows {
  const p = (payload ?? {}) as StartupAudit;
  const days = p.days ?? 0;
  const num = (n: number | undefined) => formatNumber(n ?? 0);
  const usd = (n: number | undefined) => `$${formatNumber(Math.round(n ?? 0))}`;
  const rows: InsightRow[] = [];

  if (p.startupTokens?.median) {
    rows.push({
      primary: t('insights:startupBlockRow', { tokens: num(p.startupTokens.median) }),
      secondary: t('insights:startupBlockDetail', {
        p10: num(p.startupTokens.p10),
        p90: num(p.startupTokens.p90),
        sessions: num(p.sessions?.fresh),
        days,
      }),
    });
  }
  if (p.cost?.startupUsd) {
    rows.push({
      primary: t('insights:startupCostRow', { usd: usd(p.cost.startupUsd) }),
      secondary: t('insights:startupCostDetail', { total: usd(p.cost.inputSideUsd), days }),
      badge: `${p.cost.pctOfInputBill ?? 0}%`,
    });
  }
  /* Suggestions lead: they are the only rows the reader can act on, and each
     one names the observation it rests on rather than just a number. */
  for (const r of p.recommendations ?? []) {
    const key = RECOMMENDATION_LABEL[r.kind ?? ''];
    if (!key) continue;
    rows.push({
      primary: t(key, { target: r.target ?? '?' }),
      secondary: t('insights:recDetail', {
        sessions: num(r.sessionsObserved),
        total: num(p.sessions?.fresh),
        days,
        tokens: num(r.tokensPerSession),
        usd: usd(r.usdOverWindow),
      }),
      badge: t('insights:recBadge'),
    });
  }
  for (const s of p.sources ?? []) {
    rows.push({
      primary: t('insights:startupSourceRow', {
        source: sourceLabel(s.source ?? '?'),
        tokens: num(s.meanTokens),
      }),
      secondary:
        s.itemised === false
          ? t('insights:startupResidualDetail')
          : t('insights:startupSourceDetail', { sessions: num(s.sessions) }),
      badge: `${s.pctOfStartup ?? 0}%`,
    });
  }
  for (const b of p.cacheBreakers ?? []) {
    const key = CAUSE_LABEL[b.cause ?? ''];
    rows.push({
      primary: t('insights:startupRebuildRow', {
        cause: key ? t(key) : (b.cause ?? '?'),
        events: num(b.events),
      }),
      secondary: t('insights:startupRebuildDetail', { usd: usd(b.extraUsd) }),
    });
  }
  for (const m of p.mcpServers ?? []) {
    if (!m.sessionsPresent) continue;
    rows.push({
      primary: t('insights:startupServerRow', {
        server: m.server ?? '?',
        sessions: num(m.sessionsPresent),
      }),
      secondary: t('insights:startupServerDetail', { calls: num(m.toolCalls) }),
    });
  }
  return { rows };
}

export function flattenReport(reportId: ReportId, payload: unknown): InsightRows {
  switch (reportId) {
    case 'claudemd_drift':
      return flattenDriftRows(payload);
    case 'pagerank':
      return flattenPagerankRows(payload);
    case 'risk_hotspots':
      return flattenRiskHotspotRows(payload);
    case 'startup_context':
      return flattenStartupContextRows(payload);
  }
}

// ── Daemon client ────────────────────────────────────────────────────
// Mirrors the JSON-RPC dance in notebook-runtime.ts: initialize → send
// notifications/initialized → tools/call. We use a fresh session per
// call — cheap enough for occasional report refreshes. Replace with a
// pooled session if Insights becomes a heavy surface.

export interface InsightsClient {
  runReport(reportId: ReportId, root: string): Promise<InsightRows>;
}

export const defaultInsightsClient: InsightsClient = {
  async runReport(reportId, root) {
    const initRes = await daemonFetch(`${BASE}/mcp?project=${encodeURIComponent(root)}`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Accept: 'application/json, text/event-stream',
      },
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: 1,
        method: 'initialize',
        params: {
          protocolVersion: '2024-11-05',
          capabilities: {},
          clientInfo: { name: 'trace-mcp-insights', version: '0.1.0' },
        },
      }),
    }, DAEMON_TOOL_TIMEOUT_MS);
    if (!initRes.ok) throw new Error(t('insights:errorInit', { status: initRes.status }));
    const sessionId = initRes.headers.get('mcp-session-id') ?? '';
    if (!sessionId) throw new Error(t('insights:errorNoSession'));
    await initRes.text().catch(() => '');
    await daemonFetch(`${BASE}/mcp?project=${encodeURIComponent(root)}`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Accept: 'application/json, text/event-stream',
        'mcp-session-id': sessionId,
      },
      body: JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized', params: {} }),
    }, DAEMON_TOOL_TIMEOUT_MS).then((r) => r.text().catch(() => ''));

    // Escalate into the report's tool before calling it — see buildLoadToolsCall.
    // A failure here is not fatal: if the tool was already in the preset the
    // call below simply runs, and if it was not, that call reports the real error.
    await daemonFetch(`${BASE}/mcp?project=${encodeURIComponent(root)}`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Accept: 'application/json, text/event-stream',
        'mcp-session-id': sessionId,
      },
      body: JSON.stringify(buildLoadToolsCall(reportId)),
    }, DAEMON_TOOL_TIMEOUT_MS)
      .then((r) => r.text().catch(() => ''))
      .catch(() => '');

    const callRes = await daemonFetch(`${BASE}/mcp?project=${encodeURIComponent(root)}`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Accept: 'application/json, text/event-stream',
        'mcp-session-id': sessionId,
      },
      body: JSON.stringify(buildRpcCall(reportId, root, 3)),
    }, DAEMON_TOOL_TIMEOUT_MS);
    if (!callRes.ok) {
      throw new Error(
        t('insights:errorHttp', {
          status: callRes.status,
          detail: await callRes.text().catch(() => ''),
        }),
      );
    }
    const ct = callRes.headers.get('content-type') ?? '';
    let payload: unknown;
    if (ct.includes('text/event-stream')) {
      const raw = await callRes.text();
      for (const line of raw.split('\n')) {
        const frame = line.trim();
        if (!frame.startsWith('data:')) continue;
        try {
          payload = JSON.parse(frame.slice(5).trim());
          break;
        } catch {
          // skip non-JSON frames
        }
      }
    } else {
      payload = await callRes.json();
    }
    const rpc = payload as {
      error?: { message?: string };
      result?: { content?: Array<{ type: string; text?: string }> };
    };
    if (rpc?.error) throw new Error(rpc.error.message ?? t('insights:errorToolFailed'));
    const first = rpc?.result?.content?.[0];
    let toolResult: unknown = rpc?.result ?? payload;
    if (first?.type === 'text' && typeof first.text === 'string') {
      try {
        toolResult = JSON.parse(first.text);
      } catch {
        toolResult = first.text;
      }
    }
    return flattenReport(reportId, toolResult);
  },
};
