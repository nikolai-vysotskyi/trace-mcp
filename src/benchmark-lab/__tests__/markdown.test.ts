import { describe, expect, it } from 'vitest';
import { renderLabMarkdown } from '../markdown.js';
import type { LabRun } from '../runner.js';

function fakeRun(): LabRun {
  return {
    schema_version: 1,
    run_id: 'lab-20260926-000000-aaaaaa',
    started_at: '2026-09-26T00:05:00.000Z',
    finished_at: '2026-09-26T00:06:00.000Z',
    project_root: '/tmp/proj',
    battery: {
      source: 'tests/recall-harness/fixtures',
      fixtures_dir: '/tmp/fixtures',
      fixtures_sha: 'abc123def456',
      fixture_count: 2,
    },
    measured_build: { version: '3.33.0', commit: 'deadbeef' },
    model: { name: 'claude-sonnet-4-5', input_usd_per_mtok: 3 },
    arms: ['file-reading', 'minimal', 'standard'],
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
          standard: { calls: 2, tokens: 350, success: true, ms: 20, recall_at_k: 1 },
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
      {
        arm: 'standard',
        fixtures: 1,
        success_count: 1,
        success_rate: 100,
        total_tokens: 350,
        total_calls: 2,
        total_ms: 20,
        median_tokens_per_fixture: 350,
        savings_vs_baseline_pct: 65,
        cost_usd: 0.0011,
      },
    ],
  };
}

describe('lab markdown export', () => {
  it('renders the arm table with provenance, not prose', () => {
    const md = renderLabMarkdown(fakeRun());
    // Aggregate table: modes named in full, savings direction spelled out.
    expect(md).toContain('| minimal preset | 200 | 1 | 1/1 | 80.0% saved | $0.0006 |');
    expect(md).toContain('| standard preset | 350 | 2 | 1/1 | 65.0% saved | $0.0011 |');
    expect(md).toContain(
      '| File reading — no trace-mcp (baseline) | 1,000 | 1 | 1/1 | — (baseline) | $0.0030 |',
    );
    // Per-fixture rows
    expect(md).toContain('| fx-one | symbol | 1,000/✓ | 200/✓ | 350/✓ |');
    // Provenance: date, build, battery hash — the re-run contract.
    expect(md).toContain('2026-09-26');
    expect(md).toContain('3.33.0@deadbeef');
    expect(md).toContain('abc123def456');
    expect(md).toContain('claude-sonnet-4-5');
  });

  it('marks the control arm instead of printing a self-comparison', () => {
    const md = renderLabMarkdown(fakeRun());
    expect(md).not.toContain('NaN');
    expect(md).not.toContain('undefined');
  });

  it('spells out the verdict on the questions both arms answered', () => {
    const run = fakeRun();
    // A pre-fix stored aggregate (all-fixtures arithmetic, no
    // `comparable_fixtures`) must not be republished: the paired figure
    // recomputed from the stored results is what the table prints.
    run.aggregates[1] = { ...run.aggregates[1], savings_vs_baseline_pct: 12.3 };
    const md = renderLabMarkdown(run);
    expect(md).toContain(
      '- minimal preset answered 1/1 questions (baseline: 1/1). On the 1 question both answered, ' +
        "minimal preset spent 200 tokens to the baseline's 1,000 (80.0% saved).",
    );
    expect(md).toContain('Per-fixture cells are `tokens/✓`');
    // The export names the project, never the machine-local checkout path.
    expect(md).toContain('on `proj`');
    expect(md).not.toContain('/tmp/proj');
  });

  it('refuses a savings figure when no arm pair answered a common question', () => {
    // The wrong-project run shape: every code fixture unresolved on every
    // arm, token totals near zero because nothing was ever returned. The
    // old export printed this as a saving; it must print "not comparable",
    // the battery warning, and each failure's own reason.
    const run = fakeRun();
    run.project_root = '/somewhere/thewed';
    run.results = [
      {
        fixture_id: '01-search-indexer-entry-point',
        kind: 'symbol',
        query: 'IndexingPipeline',
        k: 5,
        baseline: 1,
        arms: {
          'file-reading': {
            calls: 1,
            tokens: 0,
            success: false,
            ms: 1,
            recall_at_k: null,
            note: 'unresolved files: /somewhere/thewed/src/indexer/pipeline.ts',
          },
          minimal: {
            calls: 1,
            tokens: 1,
            success: false,
            ms: 1,
            recall_at_k: 0,
            note: 'search returned nothing',
          },
        },
      },
    ];
    run.aggregates = [
      {
        arm: 'file-reading',
        fixtures: 1,
        success_count: 0,
        success_rate: 0,
        total_tokens: 0,
        total_calls: 1,
        total_ms: 1,
        median_tokens_per_fixture: 0,
        comparable_fixtures: 0,
        savings_vs_baseline_pct: null,
        cost_usd: 0,
      },
      {
        arm: 'minimal',
        fixtures: 1,
        success_count: 0,
        success_rate: 0,
        total_tokens: 1,
        total_calls: 1,
        total_ms: 1,
        median_tokens_per_fixture: 1,
        comparable_fixtures: 0,
        savings_vs_baseline_pct: null,
        cost_usd: 0,
      },
    ];
    const md = renderLabMarkdown(run);
    expect(md).toContain('| minimal preset | 1 | 1 | 0/1 | — (not comparable) | $0.0000 |');
    expect(md).toContain('No question was answered by both');
    expect(md).toContain('Warning: every code question (1) was missed by every mode');
    expect(md).toContain(
      '- 01-search-indexer-entry-point · minimal preset: search returned nothing',
    );
    expect(md).toContain(
      '- 01-search-indexer-entry-point · File reading — no trace-mcp (baseline): unresolved files: src/indexer/pipeline.ts',
    );
    // No machine-local path survives into the copyable export.
    expect(md).not.toContain('/somewhere/thewed');
    expect(md).toContain('on `thewed`');
  });

  it('keeps raw runner exceptions out of the export', () => {
    // A caught exception is stored as `error: <Node message>`, which embeds
    // the absolute temp path it failed on — outside the checkout and the
    // home directory. The export must render a generic phrase, not the
    // diagnostic (the stored run keeps it for the local view).
    const run = fakeRun();
    run.results[0].arms['minimal'] = {
      calls: 0,
      tokens: 0,
      success: false,
      ms: 1,
      recall_at_k: null,
      note: "error: EACCES: permission denied, mkdtemp '/custom-tmp/trace-lab-decision-abc123'",
    };
    run.results[0].arms['standard'] = {
      calls: 1,
      tokens: 3,
      success: false,
      ms: 1,
      recall_at_k: 0,
      note: 'looked in /opt/private-builds/secret-area/pipeline.ts',
    };
    const md = renderLabMarkdown(run);
    expect(md).toContain('- fx-one · minimal preset: runner error');
    expect(md).not.toContain('/custom-tmp');
    expect(md).not.toContain('mkdtemp');
    // A stray absolute path in an ordinary note keeps only its basename.
    expect(md).toContain('- fx-one · standard preset: looked in pipeline.ts');
    expect(md).not.toContain('/opt/private-builds');
  });

  it('omits the commit suffix when the build commit is unknown', () => {
    const run = fakeRun();
    run.measured_build = { version: '3.47.0', commit: 'unknown' };
    const md = renderLabMarkdown(run);
    expect(md).toContain('at build 3.47.0 on `proj`');
    expect(md).not.toContain('@unknown');
  });
});
