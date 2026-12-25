// @vitest-environment jsdom
import { render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { Savings } from '../Savings';

vi.mock('../../hooks/useDaemon', () => ({
  useDaemon: () => ({
    restarting: false,
    restartDaemon: vi.fn(),
  }),
}));

const REPORT = {
  enough_data: true,
  calls: 42,
  unmeasured_calls: 0,
  baseline_tokens: 4_200_000,
  response_tokens: 2_100_000,
  tokens_saved: 2_100_000,
  reduction_pct: 50,
  usd_saved: 8.4,
  usd_saved_floor: 8.4,
  price_model: 'claude-opus-5-5',
  price_per_mtok_usd: 4,
  model_source: 'reference',
  since: '2026-09-01T00:00:00.000Z',
  methodology_url: 'https://trace-mcp.com/perf/response-tokens/',
  redirect_active: true,
  periods: [
    {
      id: 'all',
      days: null,
      enough_data: true,
      tracked: true,
      calls: 42,
      baseline_tokens: 4_200_000,
      response_tokens: 2_100_000,
      tokens_saved: 2_100_000,
      reduction_pct: 50,
      usd_saved: 8.4,
    },
  ],
  daily: [
    {
      date: '2026-09-07',
      calls: 10,
      baseline_tokens: 1_000_000,
      response_tokens: 500_000,
      tokens_saved: 500_000,
      reduction_pct: 50,
    },
  ],
  daily_since: '2026-09-01',
  as_of: '2026-09-07',
  min_measured_calls: 25,
  value: {
    measured_tokens_saved: 2_100_000,
    estimated_tokens_saved: 3_400_000,
    measured_calls: 42,
    packs_used: 3,
    packs_verified: 2,
    verify_passed: 2,
    verify_failed: 1,
    verify_attempts: 5,
    per_tool: [
      { tool: 'search', calls: 30, tokens_saved: 1_500_000, share_pct: 71.4 },
      { tool: 'get_symbol', calls: 12, tokens_saved: 600_000, share_pct: 28.6 },
    ],
  },
};

function mockFetch(report: unknown) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => ({
      ok: true,
      status: 200,
      json: async () => report,
    })),
  );
}

beforeEach(() => {
  localStorage.clear();
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('Savings value metrics', () => {
  it('shows measured and estimated tokens, calls, packs, verify results and per-tool savings', async () => {
    mockFetch(REPORT);
    render(<Savings />);

    expect(await screen.findByText('Value delivered')).toBeTruthy();

    const measured = screen.getByRole('group', { name: /Measured tokens saved/ });
    expect(measured.textContent).toContain('2.1M');
    const estimated = screen.getByRole('group', { name: /Estimated tokens saved/ });
    expect(estimated.textContent).toContain('3.4M');
    const calls = screen.getByRole('group', { name: /Measured calls/ });
    expect(calls.textContent).toContain('42');
    expect(estimated.getAttribute('aria-label')).toContain(
      'includes the measured calls above, not an additional amount.',
    );
    expect(
      screen.getByText(/estimated tokens are the all-time total, not additional/),
    ).toBeTruthy();
    const packs = screen.getByRole('group', { name: /Task packs used/ });
    expect(packs.textContent).toContain('3');
    const verify = screen.getByRole('group', { name: /verify_patch passed/ });
    expect(verify.textContent).toContain('2');

    expect(screen.getByText('2 passed · 1 failed · 5 attempts')).toBeTruthy();
    expect(screen.getByText('Each bar is tokens saved on that day (or week).')).toBeTruthy();

    const chart = screen.getByRole('img', { name: 'Tokens saved by tool' });
    expect(within(chart).getByText('search')).toBeTruthy();
    const searchRow = within(chart).getByText('search').parentElement as HTMLElement;
    expect(searchRow.getAttribute('title')).toBe('search: 1,500,000 tokens · 30 calls · 71.4%');
    expect(within(chart).getByText('1.5M')).toBeTruthy();
  });

  it('uses empty states instead of zeros and explains how to fill them', async () => {
    mockFetch({
      ...REPORT,
      value: {
        measured_tokens_saved: 0,
        estimated_tokens_saved: 0,
        measured_calls: 0,
        packs_used: 0,
        packs_verified: 0,
        verify_passed: 0,
        verify_failed: 0,
        verify_attempts: 0,
        per_tool: [],
      },
    });
    render(<Savings />);

    expect(await screen.findByText('Value delivered')).toBeTruthy();
    expect(screen.getAllByText('None yet').length).toBeGreaterThanOrEqual(4);
    expect(
      screen.getByText('No task packs yet — call get_task_context with mode "pack" to build one.'),
    ).toBeTruthy();
    expect(
      screen.getByText('Per-tool savings appear here after trace-mcp has measured tool calls.'),
    ).toBeTruthy();
  });

  it('explains in the empty state what is counted and how far along it is', async () => {
    mockFetch({
      ...REPORT,
      enough_data: false,
      calls: 8,
      min_measured_calls: 25,
      value: undefined,
    });
    render(<Savings />);

    expect(await screen.findByText('Not enough measured calls yet')).toBeTruthy();
    expect(screen.getByText('8 of 25 measured calls recorded so far.')).toBeTruthy();
    expect(
      screen.getByText(/MCP tool calls your agent makes to trace-mcp, not from clicks in this app/),
    ).toBeTruthy();
    expect(
      screen.getByText(/The figure is a floor: the file-reading baseline is estimated/),
    ).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Read the method' })).toBeTruthy();
  });

  it('falls back to the report totals on a daemon that predates the value block', async () => {
    const { value: _drop, ...legacy } = REPORT;
    mockFetch(legacy);
    render(<Savings />);

    expect(await screen.findByText('Value delivered')).toBeTruthy();
    const measured = screen.getByRole('group', { name: /Measured tokens saved/ });
    expect(measured.textContent).toContain('2.1M');
    const calls = screen.getByRole('group', { name: /Measured calls/ });
    expect(calls.textContent).toContain('42');
    await waitFor(() => expect(screen.getAllByText('None yet').length).toBeGreaterThanOrEqual(3));
  });
});
