// @vitest-environment jsdom
/**
 * Benchmark Lab — the TRA-1951 contract at the UI level: the tab opens
 * against a live-looking daemon, a run executes and its table renders from
 * the returned record, a failed run says so, and the export path shows the
 * markdown the docs pages quote.
 */
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { t } from '../../i18n';
import {
  allCodeMissedCount,
  armShortLabel,
  BenchmarkLab,
  defaultLabProject,
  effectiveSavings,
  fixtureTitle,
  formatBuild,
  formatRatio,
  isVerifiedLabProject,
  missedQuestionsForArm,
  questionPrompt,
  runHeadline,
} from '../BenchmarkLab';

/** Bind the bare test translator to the screen's namespace, matching the
 *  component's own `useTranslation('benchmarklab')`. */
const tb = (key: string, options?: Record<string, unknown>): string =>
  t(`benchmarklab:${key}`, options);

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

const SUMMARY = {
  run_id: RUN.run_id,
  file: 'x.json',
  started_at: RUN.started_at,
  project_root: RUN.project_root,
  fixture_count: 2,
  fixtures_sha: 'abc123',
  arms: RUN.arms,
  build: '3.33.0@deadbeef',
  aggregates: RUN.aggregates,
};

const RUN_WITH_MISSES = {
  ...RUN,
  arms: ['file-reading', 'minimal', 'standard'],
  results: [
    {
      ...RUN.results[0],
      arms: {
        'file-reading': { calls: 1, tokens: 1000, success: true, ms: 3, recall_at_k: null },
        minimal: { calls: 1, tokens: 200, success: true, ms: 12, recall_at_k: 1 },
        standard: { calls: 2, tokens: 200, success: true, ms: 14, recall_at_k: 1 },
      },
    },
    {
      fixture_id: 'fx-two',
      kind: 'file',
      query: 'bar',
      k: 5,
      baseline: 1,
      arms: {
        'file-reading': { calls: 1, tokens: 1000, success: true, ms: 4, recall_at_k: null },
        minimal: { calls: 1, tokens: 25, success: false, ms: 4, recall_at_k: 0 },
        standard: {
          calls: 1,
          tokens: 30,
          success: false,
          ms: 4,
          recall_at_k: 0,
          note: 'packContext included no files',
        },
      },
    },
  ],
  aggregates: [
    {
      ...RUN.aggregates[0],
      fixtures: 2,
      success_count: 2,
      total_tokens: 2000,
      total_calls: 2,
      median_tokens_per_fixture: 1000,
      comparable_fixtures: 2,
      cost_usd: 0.008,
    },
    {
      ...RUN.aggregates[1],
      fixtures: 2,
      success_count: 1,
      total_tokens: 225,
      total_calls: 2,
      median_tokens_per_fixture: 112,
      comparable_fixtures: 1,
      savings_vs_baseline_pct: 80,
      cost_usd: 0.0009,
    },
    {
      arm: 'standard',
      fixtures: 2,
      success_count: 1,
      success_rate: 50,
      total_tokens: 230,
      total_calls: 3,
      total_ms: 18,
      median_tokens_per_fixture: 115,
      comparable_fixtures: 1,
      savings_vs_baseline_pct: 80,
      cost_usd: 0.0009,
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
    expect(screen.getByText(/This battery measures trace-mcp on its own codebase/)).toBeTruthy();
    // The method is a short expander now, not a wall of text above the run.
    expect(screen.getByText('How this is measured')).toBeTruthy();
    expect(screen.getByText(/Token counts are exact/)).toBeTruthy();
    expect(screen.queryByText(/o200k_base/)).toBeNull();
    expect(screen.queryByText(/pinned battery/)).toBeNull();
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
    (fetch as ReturnType<typeof vi.fn>).mockImplementation(
      async (url: string, init?: RequestInit) => {
        seen.push({ url, init });
        if (url.endsWith('/api/benchmark-lab/run'))
          return new Response(JSON.stringify({ run: RUN, file: 'x.json' }), { status: 200 });
        if (url.endsWith('/api/benchmark-lab/arms'))
          return new Response(JSON.stringify(ARMS), { status: 200 });
        if (url.endsWith('/api/benchmark-lab/fixtures'))
          return new Response(JSON.stringify(FIXTURES), { status: 200 });
        if (url.endsWith('/api/benchmark-lab/runs'))
          return new Response(JSON.stringify({ runs: [] }), { status: 200 });
        throw new Error(`unexpected ${url}`);
      },
    );
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: 'Run benchmark' }));

    // The aggregate is presented visually: a plain-language headline, exact
    // token counts, a savings badge, and bars whose widths are proportional.
    expect(await screen.findByText('80.0% saved')).toBeTruthy();
    expect(screen.getByText('$0.0006')).toBeTruthy();
    expect(
      screen.getByText(
        'minimal preset returned 200 tokens (5× fewer than reading files on shared questions) — answered 1/1 questions.',
      ),
    ).toBeTruthy();
    const baselineBar = screen.getByRole('img', { name: `${BASELINE_LABEL}: 1,000 tokens` });
    const minimalBar = screen.getByRole('img', { name: 'minimal preset: 200 tokens' });
    expect((baselineBar.firstElementChild as HTMLElement).style.width).toBe('100%');
    expect((minimalBar.firstElementChild as HTMLElement).style.width).toBe('20%');
    // Modes are named, never bare arm ids; the baseline says so explicitly.
    // (Picker, aggregate row and per-question header all carry the label.)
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
    // Per-question row from the same record, readable without the slug id.
    expect(screen.getByText('Fx one')).toBeTruthy();
    expect(screen.getByText(/Find the code symbol “foo”/)).toBeTruthy();
    expect(screen.getByText(/See the 1 questions that were tested/)).toBeTruthy();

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
    expect(
      await screen.findByText(/no baseline \(file reading, no trace-mcp\) was run/),
    ).toBeTruthy();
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
    expect(defaultLabProject([{ root: '/work/trace-mcp-docs' }, { root: '/work/trace-mcp' }])).toBe(
      '/work/trace-mcp',
    );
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
      effectiveSavings(
        run as never,
        {
          ...agg,
          comparable_fixtures: 1,
          savings_vs_baseline_pct: 80,
        } as never,
      ),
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

  it('shows a running state instead of the previous table while a re-run is in flight', async () => {
    let resolveRun: (r: Response) => void = () => {};
    vi.stubGlobal(
      'fetch',
      vi.fn((url: string) => {
        if (url.endsWith('/api/benchmark-lab/arms')) {
          return Promise.resolve(new Response(JSON.stringify(ARMS), { status: 200 }));
        }
        if (url.endsWith('/api/benchmark-lab/fixtures')) {
          return Promise.resolve(new Response(JSON.stringify(FIXTURES), { status: 200 }));
        }
        if (url.includes('/api/benchmark-lab/runs?id=')) {
          return Promise.resolve(new Response(JSON.stringify({ run: RUN }), { status: 200 }));
        }
        if (url.endsWith('/api/benchmark-lab/runs')) {
          return Promise.resolve(
            new Response(JSON.stringify({ runs: [SUMMARY] }), { status: 200 }),
          );
        }
        if (url.endsWith('/api/benchmark-lab/run')) {
          return new Promise<Response>((resolve) => {
            resolveRun = resolve;
          });
        }
        throw new Error(`unexpected ${url}`);
      }),
    );
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: /2026-09-26/ }));
    expect(await screen.findByText(/minimal preset returned 200 tokens/)).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Run benchmark' }));
    expect(await screen.findByText(/The battery runs against the local index/)).toBeTruthy();
    expect(screen.queryByText(/minimal preset returned 200 tokens/)).toBeNull();

    resolveRun(new Response(JSON.stringify({ run: RUN, file: 'x.json' }), { status: 200 }));
    expect(await screen.findByText(/minimal preset returned 200 tokens/)).toBeTruthy();
  });

  it('clears a selected result when a re-run is in flight and when it fails', async () => {
    let failRun = false;
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      if (url.includes('/api/benchmark-lab/runs?id=')) return { run: RUN };
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [SUMMARY] };
      if (url.endsWith('/api/benchmark-lab/run')) {
        if (failRun) {
          return new Response(JSON.stringify({ error: 'no index DB' }), { status: 500 });
        }
        return new Response(JSON.stringify({ run: RUN, file: 'x.json' }), { status: 200 });
      }
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    // A past run exists, so the idle state says "No run selected", not "No runs yet".
    expect(await screen.findByText('No run selected')).toBeTruthy();
    expect(screen.queryByText('No runs yet')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: /2026-09-26/ }));
    expect(await screen.findByText(/minimal preset returned 200 tokens/)).toBeTruthy();

    failRun = true;
    fireEvent.click(screen.getByRole('button', { name: 'Run benchmark' }));
    expect(await screen.findByText(/Run failed: no index DB/)).toBeTruthy();
    // The old table is gone: it must not sit under a fresh failure message
    // looking like the result of this failed run.
    expect(screen.queryByText(/minimal preset returned 200 tokens/)).toBeNull();
    expect(screen.queryByText('80.0% saved')).toBeNull();
  });

  it('reports a failed history open as an open error, not a failed benchmark run', async () => {
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      if (url.includes('/api/benchmark-lab/runs?id=')) {
        return new Response(JSON.stringify({ error: 'run file is gone' }), { status: 404 });
      }
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [SUMMARY] };
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: /2026-09-26/ }));
    expect(await screen.findByText(/Couldn.t open that run: run file is gone/)).toBeTruthy();
    expect(screen.queryByText(/Run failed/)).toBeNull();
  });

  it('reports a failed export without claiming the run itself failed', async () => {
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [] };
      if (url.endsWith('/api/benchmark-lab/run')) {
        return new Response(JSON.stringify({ run: RUN, file: 'x.json' }), { status: 200 });
      }
      if (url.includes('/api/benchmark-lab/export')) {
        return new Response(JSON.stringify({ error: 'disk full' }), { status: 500 });
      }
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: 'Run benchmark' }));
    await screen.findByText(/minimal preset returned 200 tokens/);
    fireEvent.click(screen.getByRole('button', { name: 'Export markdown' }));
    expect(await screen.findByText(/Couldn.t export the run: disk full/)).toBeTruthy();
    expect(screen.queryByText(/Run failed/)).toBeNull();
  });

  it('clears a prior export error when another history run is opened', async () => {
    const second = {
      ...RUN,
      run_id: 'lab-20260925-000000-bbbbbb',
      started_at: '2026-09-25T00:05:00.000Z',
      results: [
        {
          ...RUN.results[0],
          arms: {
            'file-reading': { ...RUN.results[0].arms['file-reading'], tokens: 1000 },
            minimal: { ...RUN.results[0].arms.minimal, tokens: 300 },
          },
        },
      ],
      aggregates: [
        { ...RUN.aggregates[0], total_tokens: 1000 },
        { ...RUN.aggregates[1], total_tokens: 300 },
      ],
    };
    const secondSummary = {
      ...SUMMARY,
      run_id: second.run_id,
      started_at: second.started_at,
      aggregates: second.aggregates,
    };
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [SUMMARY, secondSummary] };
      if (url.includes(`/api/benchmark-lab/runs?id=${encodeURIComponent(second.run_id)}`)) {
        return { run: second };
      }
      if (url.includes('/api/benchmark-lab/runs?id=')) return { run: RUN };
      if (url.includes('/api/benchmark-lab/export')) {
        return new Response(JSON.stringify({ error: 'disk full' }), { status: 500 });
      }
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: /2026-09-26/ }));
    await screen.findByText(/minimal preset returned 200 tokens/);
    fireEvent.click(screen.getByRole('button', { name: 'Export markdown' }));
    expect(await screen.findByText(/Couldn.t export the run: disk full/)).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: /2026-09-25/ }));
    await screen.findByText(/minimal preset returned 300 tokens/);
    expect(screen.queryByText(/Couldn.t export the run/)).toBeNull();
  });

  it('clears a prior run error when a history run is opened', async () => {
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      if (url.includes('/api/benchmark-lab/runs?id=')) return { run: RUN };
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [SUMMARY] };
      if (url.endsWith('/api/benchmark-lab/run')) {
        return new Response(JSON.stringify({ error: 'no index DB' }), { status: 500 });
      }
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: 'Run benchmark' }));
    expect(await screen.findByText(/Run failed: no index DB/)).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: /2026-09-26/ }));
    await screen.findByText(/minimal preset returned 200 tokens/);
    expect(screen.queryByText(/Run failed/)).toBeNull();
  });

  it('clears an open error after a successful export', async () => {
    const secondSummary = {
      ...SUMMARY,
      run_id: 'lab-20260925-000000-bbbbbb',
      started_at: '2026-09-25T00:05:00.000Z',
    };
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [SUMMARY, secondSummary] };
      if (url.includes(`/api/benchmark-lab/runs?id=${encodeURIComponent(secondSummary.run_id)}`)) {
        return new Response(JSON.stringify({ error: 'run file is gone' }), { status: 500 });
      }
      if (url.includes('/api/benchmark-lab/runs?id=')) return { run: RUN };
      if (url.includes('/api/benchmark-lab/export')) return '## markdown';
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: /2026-09-26/ }));
    await screen.findByText(/minimal preset returned 200 tokens/);
    fireEvent.click(screen.getByRole('button', { name: /2026-09-25/ }));
    expect(await screen.findByText(/Couldn.t open that run: run file is gone/)).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Export markdown' }));
    await waitFor(() => expect(screen.queryByText(/Couldn.t open that run/)).toBeNull());
    expect(screen.getByText('## markdown')).toBeTruthy();
  });

  it('shows per-question answered/missed indicators and the reason a mode missed', async () => {
    mockFetch((url) => {
      if (url.endsWith('/api/benchmark-lab/arms')) return ARMS;
      if (url.endsWith('/api/benchmark-lab/fixtures')) return FIXTURES;
      if (url.endsWith('/api/benchmark-lab/runs')) return { runs: [] };
      if (url.endsWith('/api/benchmark-lab/run')) {
        return new Response(JSON.stringify({ run: RUN_WITH_MISSES, file: 'x.json' }), {
          status: 200,
        });
      }
      throw new Error(`unexpected GET ${url}`);
    });
    render(<BenchmarkLab />);
    fireEvent.click(await screen.findByRole('button', { name: 'Run benchmark' }));
    expect(await screen.findByText(/answered 1\/2 questions/)).toBeTruthy();
    // Both tool modes answered 1 of 2; the missed question is named.
    expect(screen.getAllByText('1/2 answered').length).toBeGreaterThanOrEqual(2);
    expect(screen.getAllByText('Missed: Fx two').length).toBeGreaterThanOrEqual(1);
    // The question list is expandable and explains what was asked.
    const details = screen
      .getByText('See the 2 questions that were tested')
      .closest('details') as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(screen.getByText('Fx two')).toBeTruthy();
    expect(screen.getByText(/Find the file for “bar” and include it in the context/)).toBeTruthy();
    // Every mode has its own indicator, and a miss carries a reason — the
    // daemon's note when present, an explicit default when it is not.
    expect(screen.getByLabelText('minimal preset: missed')).toBeTruthy();
    expect(screen.getByLabelText('standard preset: missed')).toBeTruthy();
    expect(screen.getByText('minimal preset: expected answer not found')).toBeTruthy();
    expect(screen.getByText('standard preset: packContext included no files')).toBeTruthy();
  });

  it('computes headline, ratio, missed rows and question prompts from the record', () => {
    const headline = runHeadline(RUN_WITH_MISSES as never);
    expect(headline.kind).toBe('tool');
    if (headline.kind === 'tool') {
      // minimal (1/2 answered, 225 tokens) beats standard (1/2, 230 tokens).
      expect(headline.arm).toBe('minimal');
      expect(headline.ratio).toBe(5);
      expect(headline.paired).toEqual({ armTokens: 200, controlTokens: 1000, count: 1 });
    }
    expect(
      runHeadline({ ...RUN, arms: ['file-reading'], aggregates: [RUN.aggregates[0]] } as never),
    ).toEqual({
      kind: 'baseline',
      totalTokens: 1000,
      fixtures: 1,
    });
    expect(formatRatio(60)).toBe('60');
    expect(formatRatio(1.44)).toBe('1.4');
    expect(formatRatio(0)).toBe('—');
    expect(
      missedQuestionsForArm(RUN_WITH_MISSES as never, 'minimal').map((r) => r.fixture_id),
    ).toEqual(['fx-two']);
    expect(questionPrompt({ kind: 'symbol', query: 'foo' }, tb)).toBe('Find the code symbol “foo”');
    expect(questionPrompt({ kind: 'file', query: 'bar' }, tb)).toBe(
      'Find the file for “bar” and include it in the context',
    );
    expect(questionPrompt({ kind: 'decision', query: 'baz' }, tb)).toBe(
      'Recall the decision matching “baz”',
    );
    expect(armShortLabel('file-reading', tb)).toBe('baseline');
  });

  it('omits the "fewer" ratio when the mode spent the same or more than reading files', () => {
    const result = RUN.results[0];
    const makeRun = (armTokens: number, controlTokens: number) => ({
      ...RUN,
      results: [
        {
          ...result,
          arms: {
            'file-reading': { ...result.arms['file-reading'], tokens: controlTokens },
            minimal: { ...result.arms.minimal, tokens: armTokens },
          },
        },
      ],
      aggregates: [
        { ...RUN.aggregates[0], total_tokens: controlTokens },
        { ...RUN.aggregates[1], total_tokens: armTokens },
      ],
    });

    const expensive = runHeadline(makeRun(1000, 200) as never);
    expect(expensive.kind).toBe('tool');
    if (expensive.kind === 'tool') {
      expect(expensive.ratio).toBeNull();
      expect(expensive.paired).toEqual({ armTokens: 1000, controlTokens: 200, count: 1 });
    }

    const parity = runHeadline(makeRun(500, 500) as never);
    expect(parity.kind).toBe('tool');
    if (parity.kind === 'tool') expect(parity.ratio).toBeNull();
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
