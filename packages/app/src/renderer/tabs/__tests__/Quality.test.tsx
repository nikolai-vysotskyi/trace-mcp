// @vitest-environment jsdom
/**
 * Quality surface invariants.
 *
 * The screen is a visibility dashboard over the daemon payload: alerts with
 * an action, four engine rows with status words (never colour alone),
 * friendly run names (never raw tool ids), routing shares with labelled
 * bars, savings only when measured, and designed empty/error states. The
 * client is injected, so these tests are deterministic with no network.
 */
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Quality } from '../Quality';
import type {
  ProjectQualityPayload,
  QualityClient,
  QualityClientsResult,
} from '../quality-runtime';

const NOW = Date.now();
const HOUR = 3_600_000;

function fullPayload(overrides: Partial<ProjectQualityPayload> = {}): ProjectQualityPayload {
  return {
    project: '/tmp/p',
    generated_at: new Date(NOW).toISOString(),
    window_ms: 86_400_000,
    window_end: NOW,
    recording_since: null,
    activity: {
      total_calls: 42,
      task_runs: 10,
      context_runs: 22,
      error_calls: 2,
      error_rate: 0.05,
      context_share_pct: 52.4,
    },
    recent_runs: [
      {
        ts: NOW - 60_000,
        session_id: 's1',
        tool: 'get_task_context',
        family: 'context',
        params_summary: 'fix the login redirect bug',
        result_count: 5,
        result_tokens: 1200,
        latency_ms: 240,
        is_error: false,
        has_evidence: true,
      },
      {
        ts: NOW - 120_000,
        session_id: 's1',
        tool: 'get_feature_context',
        family: 'context',
        params_summary: 'billing page',
        result_count: 0,
        is_error: true,
        has_evidence: false,
      },
      {
        ts: NOW - 180_000,
        session_id: 's2',
        tool: 'plan_turn',
        family: 'task',
        params_summary: 'refactor the parser',
        result_count: 0,
        latency_ms: 90,
        is_error: false,
        has_evidence: false,
      },
    ],
    routing: [
      {
        tool: 'get_task_context',
        family: 'context',
        calls: 10,
        share_pct: 23.8,
        avg_latency_ms: 240,
        error_count: 0,
      },
      {
        tool: 'search_code',
        family: 'retrieval',
        calls: 5,
        share_pct: 11.9,
        avg_latency_ms: 80,
        error_count: 1,
      },
    ],
    families: [
      { family: 'task', calls: 10, share_pct: 23.8 },
      { family: 'context', calls: 12, share_pct: 28.6 },
      { family: 'retrieval', calls: 20, share_pct: 47.6 },
      { family: 'other', calls: 0, share_pct: 0 },
    ],
    savings: {
      available: true,
      enough_data: true,
      calls: 120,
      tokens_saved: 48_000,
      reduction_pct: 42,
      usd_saved: 1.23,
      price_model: 'claude-opus-4-1',
      price_per_mtok_usd: 15,
      model_source: 'reference',
      redirect_active: true,
      min_measured_calls: 25,
      since: '2026-01-01T00:00:00Z',
    },
    evidence: {
      evidence_runs: 18,
      evidence_rate: 0.818,
      zero_result_runs: 4,
      error_runs: 2,
      avg_sources_per_run: 3.4,
      avg_result_tokens: 1250,
      context_success_rate: 0.91,
    },
    quality: {
      files: 1234,
      symbols: 5678,
      edges: 91011,
      last_indexed: new Date(NOW - 30 * HOUR).toISOString(),
      edge_confidence: 0.87,
      resolution_tiers: [
        { tier: 'direct', edges: 8000, share_pct: 87.9 },
        { tier: 'inferred', edges: 2911, share_pct: 12.1 },
      ],
      complexity_hotspots: 42,
      truncated: { found: 12_000, limit: 10_000 },
    },
    freshness: {
      last_indexed: new Date(NOW - 30 * HOUR).toISOString(),
      age_ms: 30 * HOUR,
      stale_after_ms: 86_400_000,
      index_age_stale: true,
      index_head_sha: 'abc1234deadbeef',
      current_head_sha: 'def5678cafebabe',
      repo_is_stale: true,
    },
    alerts: [
      { code: 'index_old', severity: 'warning', value: 30 * HOUR, threshold: 86_400_000 },
      { code: 'budget_high', severity: 'warning', value: 120_000 },
      { code: 'index_git_stale', severity: 'warning' },
    ],
    ...overrides,
  };
}

function emptyPayload(): ProjectQualityPayload {
  return fullPayload({
    activity: {
      total_calls: 0,
      task_runs: 0,
      context_runs: 0,
      error_calls: 0,
      error_rate: 0,
      context_share_pct: null,
    },
    recent_runs: [],
    routing: [],
    families: [
      { family: 'task', calls: 0, share_pct: 0 },
      { family: 'context', calls: 0, share_pct: 0 },
      { family: 'retrieval', calls: 0, share_pct: 0 },
      { family: 'other', calls: 0, share_pct: 0 },
    ],
    savings: null,
    quality: null,
    alerts: [{ code: 'no_activity', severity: 'info' }],
  });
}

const CLIENTS_OK: QualityClientsResult = {
  available: true,
  activeSessions: 1,
  canManage: true,
  rows: [
    {
      key: 'claude-code',
      product: 'Claude Code',
      status: 'configured',
      configPath: '/Users/x/.claude.json',
      hook: 'active',
      pickup: 'restart-session',
      activeNow: true,
    },
    {
      key: 'codex',
      product: 'Codex',
      status: 'stale',
      configPath: '/Users/x/.codex/config.toml',
      activeNow: false,
    },
    {
      key: 'opencode',
      product: 'OpenCode',
      status: 'missing',
      configPath: null,
      activeNow: false,
    },
    {
      key: 'orchestrator',
      product: 'Orchestrator',
      status: 'not_detected',
      configPath: null,
      activeNow: false,
    },
  ],
};

function fakeClient(
  payload: ProjectQualityPayload,
  clients: QualityClientsResult = CLIENTS_OK,
): QualityClient {
  return {
    loadQuality: vi.fn().mockResolvedValue(payload),
    loadClients: vi.fn().mockResolvedValue(clients),
  };
}

afterEach(() => {
  delete (window as unknown as { electronAPI?: unknown }).electronAPI;
});

describe('Quality', () => {
  it('renders the toolbar, every section, alerts, clients, runs, routing, savings, evidence, freshness', async () => {
    const openClients = vi.fn().mockResolvedValue({ ok: true });
    (window as unknown as { electronAPI: unknown }).electronAPI = { openClients };
    const client = fakeClient(fullPayload());
    render(<Quality root="/tmp/p" client={client} />);

    // Toolbar: heading + labelled refresh.
    expect(await screen.findByRole('heading', { name: 'Quality', level: 2 })).toBeTruthy();
    const refresh = screen.getByRole('button', { name: 'Refresh' });
    expect(refresh.getAttribute('title')).toBe('Refresh');

    // Section headings.
    for (const name of [
      'Needs attention',
      'Active clients & engines',
      'Recent context & task runs',
      'Tool routing & savings',
      'Evidence, relevance & quality signals',
      'Freshness & session budget',
    ]) {
      expect(screen.getByRole('heading', { name, level: 3 })).toBeTruthy();
    }

    // Alerts: severity word + interpolated explanation.
    expect(screen.getByText('Index is old')).toBeTruthy();
    expect(screen.getByText(/Last indexed about 30 hours ago/)).toBeTruthy();
    expect(screen.getByText('Session budget high')).toBeTruthy();
    expect(screen.getByText(/120[.,\s\u202f]?000 raw tokens/)).toBeTruthy();
    expect(screen.getAllByText('Warning').length).toBeGreaterThan(0);

    // Clients: four engines, status words, active session, hook helper.
    expect(await screen.findByText('Claude Code')).toBeTruthy();
    expect(screen.getByText('Codex')).toBeTruthy();
    expect(screen.getByText('OpenCode')).toBeTruthy();
    expect(screen.getByText('Orchestrator')).toBeTruthy();
    expect(screen.getByText('Configured')).toBeTruthy();
    expect(screen.getByText('Needs update')).toBeTruthy();
    expect(screen.getByText('Not connected')).toBeTruthy();
    expect(screen.getByText('Not detected')).toBeTruthy();
    expect(screen.getByText('Active sessions: 1')).toBeTruthy();
    expect(screen.getByText('Active now')).toBeTruthy();
    expect(screen.getByText(/Redirect hook active/)).toBeTruthy();

    // Manage clients reaches the desktop bridge when it exists.
    fireEvent.click(screen.getByRole('button', { name: 'Manage clients' }));
    expect(openClients).toHaveBeenCalledTimes(1);

    // Runs: friendly names, never the raw tool id; params + badges shown.
    expect(document.body.textContent).not.toContain('get_task_context');
    expect(screen.getAllByText('Task context').length).toBeGreaterThan(0);
    expect(screen.getByText('fix the login redirect bug')).toBeTruthy();
    expect(screen.getByText('Evidence')).toBeTruthy();
    expect(screen.getByText('Error')).toBeTruthy();
    expect(screen.getByText('No sources')).toBeTruthy();
    expect(screen.getByText('Turn plan')).toBeTruthy();

    // Routing: shares, calls, latency, errors; savings figures.
    expect(screen.getByText('search_code')).toBeTruthy();
    expect(document.body.textContent).toContain('24% · 10 calls · 240 ms');
    expect(document.body.textContent).toContain('42%');
    expect(document.body.textContent).toContain('$1.23');
    expect(screen.getByText('Token savings')).toBeTruthy();

    // Evidence + quality signals.
    expect(screen.getByText('91%')).toBeTruthy();
    expect(screen.getByText(/82% \(18 of 22\)/)).toBeTruthy();
    expect(screen.getByText('3.4')).toBeTruthy();
    expect(document.body.textContent).toMatch(/1[.,\s\u202f]?234/);
    expect(screen.getByText('direct')).toBeTruthy();

    // Freshness + budget: stale index, newer HEAD, derived peak.
    expect(screen.getByText('Stale')).toBeTruthy();
    expect(screen.getByText(/Newer than index/)).toBeTruthy();
    expect(document.body.textContent).toMatch(/120[.,\s\u202f]?000 tokens/);

    // Accessibility: every share bar is a labelled progressbar with a value.
    const bars = screen.getAllByRole('progressbar');
    expect(bars.length).toBeGreaterThanOrEqual(4);
    for (const bar of bars) {
      expect(bar.getAttribute('aria-valuenow')).not.toBeNull();
      expect(bar.getAttribute('aria-valuemin')).toBe('0');
      expect(bar.getAttribute('aria-valuemax')).toBe('100');
      expect(bar.getAttribute('aria-label')).toBeTruthy();
    }
  });

  it('shows the healthy state when there are no alerts', async () => {
    render(<Quality root="/tmp/p" client={fakeClient(fullPayload({ alerts: [] }))} />);
    expect(await screen.findByText('No alerts')).toBeTruthy();
    expect(screen.getByText('Nothing in this window needs attention.')).toBeTruthy();
  });

  it('shows the insufficient-savings message instead of a savings figure', async () => {
    const payload = fullPayload({
      savings: {
        available: true,
        enough_data: false,
        calls: 7,
        tokens_saved: 0,
        reduction_pct: 0,
        usd_saved: 0,
        price_model: 'claude-opus-4-1',
        price_per_mtok_usd: 15,
        model_source: 'reference',
        redirect_active: null,
        min_measured_calls: 25,
        since: null,
      },
    });
    render(<Quality root="/tmp/p" client={fakeClient(payload)} />);
    expect(
      await screen.findByText(/7 measured calls so far; savings appear after 25\./),
    ).toBeTruthy();
    expect(screen.getByText(/Not enough measured calls for savings/)).toBeTruthy();
  });

  it('renders designed empty states for an empty payload and does not crash', async () => {
    render(<Quality root="/tmp/p" client={fakeClient(emptyPayload())} />);
    expect(await screen.findByText('No activity in this window')).toBeTruthy();
    expect(screen.getByText('No context or task runs yet')).toBeTruthy();
    expect(screen.getByText('No tool calls in this window')).toBeTruthy();
    expect(screen.getByText('Savings unavailable')).toBeTruthy();
    expect(screen.getByText('Index details unavailable')).toBeTruthy();
  });

  it('shows the daemon-down pane when the quality read fails', async () => {
    const client: QualityClient = {
      loadQuality: vi.fn().mockRejectedValue(new Error('down')),
      loadClients: vi.fn().mockResolvedValue<QualityClientsResult>({ available: false }),
    };
    render(<Quality root="/tmp/p" client={client} />);
    expect(await screen.findByText("The daemon isn't running")).toBeTruthy();
  });

  it('shows the clients-unavailable state without losing the quality data', async () => {
    render(
      <Quality root="/tmp/p" client={fakeClient(fullPayload(), { available: false })} />,
    );
    expect(await screen.findByText('Client status unavailable')).toBeTruthy();
    expect(screen.getByText('Needs attention')).toBeTruthy();
    expect(screen.getByText(/Last indexed about 30 hours ago/)).toBeTruthy();
  });

  it('refetches with the chosen window and on refresh', async () => {
    const client = fakeClient(fullPayload());
    render(<Quality root="/tmp/p" client={client} />);
    await screen.findByText('Index is old');
    expect(client.loadQuality).toHaveBeenCalledWith('/tmp/p', 86_400_000);

    fireEvent.click(screen.getByRole('button', { name: '1h' }));
    await waitFor(() => expect(client.loadQuality).toHaveBeenCalledWith('/tmp/p', 3_600_000));

    const before = vi.mocked(client.loadQuality).mock.calls.length;
    fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
    await waitFor(() =>
      expect(vi.mocked(client.loadQuality).mock.calls.length).toBeGreaterThan(before),
    );
  });
});
