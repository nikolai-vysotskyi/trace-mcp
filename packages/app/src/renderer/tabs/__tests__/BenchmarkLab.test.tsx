// @vitest-environment jsdom
/**
 * Benchmark Lab — the TRA-1951 contract at the UI level: the tab opens
 * against a live-looking daemon, a run executes and its table renders from
 * the returned record, a failed run says so, and the export path shows the
 * markdown the docs pages quote.
 */
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  allCodeMissedCount,
  BenchmarkLab,
  defaultLabProject,
  effectiveSavings,
  fixtureTitle,
  formatBuild,
  isVerifiedLabProject,
} from '../BenchmarkLab';

// U+2011 (non-breaking hyphen) keeps "no trace-mcp" from splitting across
// two lines at the hyphen in the results table.
const BASELINE_LABEL = 'File reading — no trace\u2011mcp (baseline)';

const ARMS = {
  arms: [
    {
      id: 'file-reading',
      label: 'File reading — no trace-mcp (baseline)',
      description: 'Raw reads.',
      tools: [],
    },
    { id: 'minimal', label: 'minimal preset', description: 'Default surface.', tools: ['search'] },
    { id: 'standard', label: 'standard preset', description: 'Wider surface.', tools: ['search'] },
  ],
};

const FIXTURES = {
  fixtures: [
    { id: 'fx-one', kind: 'symbol', query: 'foo', k: 5 },
    { id: 'fx-two', kind: 'file', query: 'bar', k: 5 },
  ],
};

const RUN = {
  run_id: 'lab-20260926-000000-aaaaaa',
  schema_version: 1,
  started_at: '2026-09-26T00:05:00.000Z',
  finished_at: '2026-09-26T00:06:00.000Z',
  project_root: '/tmp/proj',
  battery: { source: 'tests/recall-harness/fixtures', fixtures_sha: 'abc123', fixture_count: 2 },
  measured_build: { version: '3.33.0', commit: 'deadbeef' },
  model: { name: 'claude-sonnet-4-5', input_usd_per_mtok: 3 },
  arms: ['file-reading', 'minimal'],
  results: [
    {
      fixture_id: 'fx-one',
      kind: 'symbol',
      query: 'foo',
      k: 5,
      baseline: 1,
      arms: {
        'file-reading': { calls: 1, tokens: 1000, success: true, ms: 3, recall_at_k: null },
        minimal: { calls: 1, tokens: 200, success: true, ms: 12, recall_at_k: 1 },
      },
    },
  ],
  aggregates: [
    {
      arm: 'file-reading',
      fixtures: 1,
      success_count: 1,
      success_rate: 100,
      total_tokens: 1000,
      total_calls: 1,
      total_ms: 3,
      median_tokens_per_fixture: 1000,
      savings_vs_baseline_pct: null,
      cost_usd: 0.003,
    },
    {
      arm: 'minimal',
      fixtures: 1,
      success_count: 1,
      success_rate: 100,
      total_tokens: 200,
      total_calls: 1,
      total_ms: 12,
      median_tokens_per_fixture: 200,
      savings_vs_baseline_pct: 80,
      cost_usd: 0.0006,
    },
  ],
};

vi.mock('../../hooks/useDaemon', () => ({
  useDaemon: () => ({
    projects: [
      { root: '/tmp/proj', status: 'ready' },
      { root: '/tmp/trace-mcp', status: 'ready' },
    ],
    restarting: false,
    restartDaemon: vi.fn(),
  }),
}));

function mockFetch(handler: (url: string, init?: RequestInit) => unknown) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      const body = handler(url, init);
      if (body instanceof Response) return body;
      if (typeof body === 'string') return new Response(body, { status: 200 });
      return new Response(JSON.stringify(body), { status: 200 });
    }),
  );
}

const okReads = () =>
  mockFetch((url) => {
    if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
    if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
    if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [] };
    throw new Error(`unexpected GET ${url}`);
  });

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe('BenchmarkLab', () => {
  it('opens with the arm picker and an empty state', async () => {
    okReads();
    render(<BenchmarkLab />);
    expect(await screen.findByRole('heading', { name: 'Benchmarks', level: 2 })).toBeTruthy();
    expect(screen.getByText(BASELINE_LABEL)).toBeTruthy();
    expect(screen.getByText('minimal preset')).toBeTruthy();
    // Picker descriptions come from the catalog for known modes, not the
    // daemon's untranslated strings.
    expect(screen.getByText(/Shipped preset: search, outlines/)).toBeTruthy();
    expect(screen.queryByText(/Default surface\./)).toBeNull();
    expect(await screen.findByText('No runs yet')).toBeTruthy();
    // The battery's scope and method are stated before the first run, with a
    // link to runs that were already published.
    expect(
      screen.getByText(/This battery measures trace-mcp on its own codebase/),
    ).toBeTruthy();
    expect(screen.getByText(/Every figure is measured/)).toBeTruthy();
    expect(screen.getByRole('button', { name: 'View published results' })).toBeTruthy();
    // The trace-mcp checkout is preselected when it is registered.
    expect((screen.getByRole('combobox') as HTMLSelectElement).value).toBe('/tmp/trace-mcp');
  });

  it('disables the run and explains why when the selected project is not trace-mcp', async () => {
    okReads();
    render(<BenchmarkLab />);
    await screen.findByText('No runs yet');
    fireEvent.change(screen.getByRole('combobox'), { target: { value: '/tmp/proj' } });
    expect(screen.getByText(/Pick the trace-mcp project/)).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Run benchmark' }).hasAttribute('disabled')).toBe(
      true,
    );
  });

  it('runs the battery and renders the returned record, not a recomputation', async () => {
    okReads();
    const seen: { url: string; init?: RequestInit }[] = [];
    (fetch as ReturnType<typeof vi.fn>).mockImplementation(async (url: string, init?: RequestInit) => {
      seen.push({ url, init });
      if (url.endsWith('/api/benchmark-lab/run')) return new Response(JSON.stringify({ run: RUN, file: 'x.json' }), { status: 200 });
      if (url.endsWith('/api/benchmark-lab/arms')) return new Response(JSON.stringify(ARMS), { status: 200 });
      if (url.endsWith('/api/benchmark-lab/fixtures')) return new Response(JSON.stringify(FIXTURES), { status: 200 });
      if (url.endsWith('/api/benchmark-lab/runs')) return new Response(JSON.stringify({ runs: [] }), { status: 200 });
      throw new Error(`unexpected ${url}`);
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: 'Run benchmark' }));

    // The aggregate table prints the daemon's numbers verbatim, with savings
    // worded so the direction is obvious ("80.0% saved", not a signed delta).
    expect(await screen.findByText('80.0% saved')).toBeTruthy();
    expect(screen.getByText('$0.0006')).toBeTruthy();
    // Modes are named, never bare arm ids; the baseline says so explicitly.
    // (Picker, aggregate row and per-fixture header all carry the label.)
    const baselineLabels = screen.getAllByText(BASELINE_LABEL);
    expect(baselineLabels.length).toBeGreaterThan(0);
    for (const label of baselineLabels) {
      expect(label.textContent).toContain('trace\u2011mcp');
      expect(label.textContent).not.toContain('trace-mcp');
    }
    expect(screen.getAllByText('minimal preset').length).toBeGreaterThan(0);
    expect(screen.queryByText('file-reading')).toBeNull();
    // Provenance in the UI is trimmed to date + version; the battery sha and
    // project path stay in the exported markdown only.
    expect(screen.getByText(/Measured 2026-09-26 · build 3\.33\.0$/)).toBeTruthy();
    expect(screen.queryByText(/battery abc123/)).toBeNull();
    // Per-fixture row from the same record, readable without the slug id.
    expect(screen.getByText('Fx one')).toBeTruthy();
    expect(screen.getByText(/“foo” · code symbol/)).toBeTruthy();

    const post = seen.find((s) => s.url.endsWith('/api/benchmark-lab/run'));
    expect(post?.init?.method).toBe('POST');
    expect(JSON.parse(String(post?.init?.body))).toMatchObject({
      project: '/tmp/trace-mcp',
      arms: ['file-reading', 'minimal', 'standard'],
    });
  });

  it('says the control was omitted instead of printing "file reading: 0"', async () => {
    const noControl = {
      ...RUN,
      arms: ['minimal'],
      aggregates: [RUN.aggregates[1]],
      results: RUN.results.map((r) => ({
        fixture_id: r.fixture_id,
        kind: r.kind,
        query: r.query,
        k: r.k,
        baseline: r.baseline,
        arms: { minimal: r.arms.minimal },
      })),
    };
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/run'))
        return new Response(JSON.stringify({ run: noControl, file: 'x.json' }), { status: 200 });
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [] };
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: 'Run benchmark' }));
    expect(await screen.findByText(/no baseline \(file reading, no trace-mcp\) was run/)).toBeTruthy();
    expect(screen.queryByText(/file reading: 0/)).toBeNull();
  });

  it('says the run failed instead of printing a stale table', async () => {
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/run'))
        return new Response(JSON.stringify({ error: 'no index DB' }), { status: 500 });
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      return { runs: [] };
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: 'Run benchmark' }));
    expect(await screen.findByText(/Run failed/)).toBeTruthy();
    expect(screen.queryByText('80.0% saved')).toBeNull();
  });

  it('exports the daemon markdown and offers it for copy', async () => {
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/run'))
        return new Response(JSON.stringify({ run: RUN, file: 'x.json' }), { status: 200 });
      if (url.includes('/api/benchmark-lab/export')) return '## Benchmark Lab run x\n';
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      return { runs: [] };
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: 'Run benchmark' }));
    fireEvent.click(await screen.findByRole('button', { name: 'Export markdown' }));
    await waitFor(() => expect(screen.getByText(/Benchmark Lab run x/)).toBeTruthy());
    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy();
  });

  it('defaults the project picker to the trace-mcp project, not the first registered', () => {
    expect(
      defaultLabProject([{ root: '/Users/me/general/thewed' }, { root: '/Users/me/trace-mcp' }]),
    ).toBe('/Users/me/trace-mcp');
    expect(defaultLabProject([{ root: '/Users/me/general/thewed' }])).toBe(
      '/Users/me/general/thewed',
    );
    expect(defaultLabProject([])).toBeNull();
    // A similarly named project registered first must not shadow the
    // checkout itself: exact basename beats the substring fallback.
    expect(
      defaultLabProject([{ root: '/work/trace-mcp-docs' }, { root: '/work/trace-mcp' }]),
    ).toBe('/work/trace-mcp');
    expect(defaultLabProject([{ root: '/work/trace-mcp-docs' }])).toBe('/work/trace-mcp-docs');
    // Only the exact basename counts as verified for the setup warning.
    expect(isVerifiedLabProject('/work/trace-mcp')).toBe(true);
    expect(isVerifiedLabProject('/work/trace-mcp-docs')).toBe(false);
    expect(isVerifiedLabProject('/work/trace-mcp-5')).toBe(false);
  });

  it('recomputes savings over paired successes for runs stored before the daemon did', () => {
    const run = {
      ...RUN,
      results: [
        RUN.results[0],
        {
          fixture_id: 'fx-two',
          kind: 'symbol',
          query: 'bar',
          k: 5,
          baseline: 1,
          arms: {
            'file-reading': { calls: 1, tokens: 500, success: true, ms: 3, recall_at_k: null },
            minimal: { calls: 1, tokens: 0, success: false, ms: 3, recall_at_k: 0 },
          },
        },
      ],
    };
    // Stored aggregate says 86.7 (all-fixture totals: the failed fixture's
    // 0 tokens counted as thrift). Paired-only it is 80% on the one shared
    // success; with no shared success there is no figure at all.
    const agg = { ...RUN.aggregates[1], savings_vs_baseline_pct: 86.7 };
    expect(effectiveSavings(run as never, agg as never)).toBe(80);
    const noShared = {
      ...RUN,
      results: run.results.map((r) => ({
        ...r,
        arms: { ...r.arms, minimal: { ...r.arms.minimal, success: false } },
      })),
    };
    expect(effectiveSavings(noShared as never, agg as never)).toBeNull();
    // A daemon-computed paired figure passes through untouched.
    expect(
      effectiveSavings(run as never, {
        ...agg,
        comparable_fixtures: 1,
        savings_vs_baseline_pct: 80,
      } as never),
    ).toBe(80);
  });

  it('counts all code fixtures missed when no arm answered any of them', () => {
    const missed = {
      ...RUN,
      results: RUN.results.map((r) => ({
        ...r,
        arms: {
          'file-reading': { ...r.arms['file-reading'], success: false },
          minimal: { ...r.arms.minimal, success: false },
        },
      })),
    };
    expect(allCodeMissedCount(missed as never)).toBe(1);
    expect(allCodeMissedCount(RUN as never)).toBe(0);
  });

  it('omits the commit suffix when the build commit is unknown', () => {
    expect(formatBuild('3.47.0', 'unknown')).toBe('3.47.0');
    expect(formatBuild('3.47.0')).toBe('3.47.0');
    expect(formatBuild('3.47.0', 'deadbeef')).toBe('3.47.0@deadbeef');
    expect(fixtureTitle('01-search-indexer-entry-point')).toBe('Search indexer entry point');
    expect(fixtureTitle('fx-one')).toBe('Fx one');
  });

  it('renders daemon down pane if fixtures endpoint fails (TRA-2298)', async () => {
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures'))
        return new Response(JSON.stringify({ error: 'Benchmark Lab battery not found' }), {
          status: 500,
        });
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [] };
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    expect(await screen.findByText("The daemon isn't running")).toBeTruthy();
  });
});
