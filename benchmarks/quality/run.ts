#!/usr/bin/env tsx
/**
 * Deterministic context-quality and token-economy benchmark for trace-mcp.
 *
 * Usage:
 *   tsx benchmarks/quality/run.ts --snapshot HEAD --out benchmarks/quality/baseline.json
 *   tsx benchmarks/quality/run.ts --repo /path/to/repo --engines ts,rust
 *   tsx benchmarks/quality/run.ts --snapshot HEAD --only search-indexing-pipeline,decision-search-wal
 *
 * By default the benchmark exports the tracked files of HEAD with `git archive`
 * into a clean snapshot directory (no .git, no node_modules) and indexes that
 * snapshot with both engines. This keeps the comparison reproducible and avoids
 * the TypeScript server's linked-worktree rule (it shares the main checkout's
 * index when run from a git worktree).
 */

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { benchRepoRoot, runHarness, type QualityReport } from './harness.js';

const THIS_FILE = fileURLToPath(import.meta.url);
import type { EngineName, GroupSummary, QualityDataset } from './scoring.js';

interface CliOptions {
  repo?: string;
  snapshot?: string;
  workDir?: string;
  out?: string;
  dataset: string;
  engines: EngineName[];
  only?: string[];
  rustBin?: string;
  tsEntry?: string;
  keep: boolean;
  json: boolean;
  warmup: boolean;
  help: boolean;
}

function usage(): string {
  return `Usage: tsx benchmarks/quality/run.ts [options]

Options:
  --repo <path>        Benchmark an existing checkout (default: snapshot of HEAD)
  --snapshot <ref>     Export tracked files at git ref to a clean snapshot (default: HEAD)
  --work-dir <dir>     Keep indexes/snapshot in this directory (default: temp dir, removed)
  --keep               Keep the temp working directory and print its path
  --out <file>         Write the JSON report to this file
  --dataset <file>     Dataset JSON (default: benchmarks/quality/dataset.json)
  --engines <list>     Comma-separated engines: ts,rust (default: ts,rust)
  --only <ids>         Comma-separated task ids to run
  --ts-entry <file>    Built TS CLI entry (default: dist/cli.js)
  --rust-bin <file>    Rust CLI binary (default: $TRACE_BIN or rust/target/{release,debug}/trace)
  --no-warmup          Skip the throwaway warmup search call
  --json               Print the full JSON report to stdout
  -h, --help           Show this help
`;
}

function parseArgs(argv: string[]): CliOptions {
  const opts: CliOptions = {
    dataset: path.join(benchRepoRoot(), 'benchmarks', 'quality', 'dataset.json'),
    engines: ['ts', 'rust'],
    keep: false,
    json: false,
    warmup: true,
    help: false,
  };
  const valueFlags = new Set([
    '--repo',
    '--snapshot',
    '--work-dir',
    '--out',
    '--dataset',
    '--engines',
    '--only',
    '--ts-entry',
    '--rust-bin',
  ]);
  for (let i = 0; i < argv.length; i++) {
    let arg = argv[i];
    let inlineValue: string | undefined;
    const eq = arg.indexOf('=');
    if (arg.startsWith('--') && eq > 0) {
      inlineValue = arg.slice(eq + 1);
      arg = arg.slice(0, eq);
    }
    const takeValue = (): string => {
      if (inlineValue !== undefined) return inlineValue;
      const next = argv[++i];
      if (next === undefined) throw new Error(`Missing value for ${arg}`);
      return next;
    };
    switch (arg) {
      case '--repo':
        opts.repo = path.resolve(takeValue());
        break;
      case '--snapshot':
        opts.snapshot = takeValue();
        break;
      case '--work-dir':
        opts.workDir = path.resolve(takeValue());
        break;
      case '--out':
        opts.out = path.resolve(takeValue());
        break;
      case '--dataset':
        opts.dataset = path.resolve(takeValue());
        break;
      case '--engines': {
        const names = takeValue()
          .split(',')
          .map((name) => name.trim())
          .filter(Boolean);
        if (names.length === 0) throw new Error('--engines needs at least one engine');
        for (const name of names) {
          if (name !== 'ts' && name !== 'rust') throw new Error(`Unknown engine: ${name}`);
        }
        opts.engines = names as EngineName[];
        break;
      }
      case '--only':
        opts.only = takeValue()
          .split(',')
          .map((id) => id.trim())
          .filter(Boolean);
        break;
      case '--ts-entry':
        opts.tsEntry = path.resolve(takeValue());
        break;
      case '--rust-bin':
        opts.rustBin = path.resolve(takeValue());
        break;
      case '--keep':
        opts.keep = true;
        break;
      case '--json':
        opts.json = true;
        break;
      case '--no-warmup':
        opts.warmup = false;
        break;
      case '-h':
      case '--help':
        opts.help = true;
        break;
      default:
        throw new Error(`Unknown argument: ${arg}`);
    }
    if (valueFlags.has(arg) && inlineValue === undefined && i >= argv.length) {
      throw new Error(`Missing value for ${arg}`);
    }
  }
  return opts;
}

function gitOutput(args: string[], cwd: string): string {
  return execFileSync('git', args, { cwd, encoding: 'utf8', timeout: 60_000 }).trim();
}

function exportSnapshot(ref: string, destDir: string): { commit: string; repoName: string } {
  const cwd = process.cwd();
  const gitRoot = gitOutput(['rev-parse', '--show-toplevel'], cwd);
  const commit = gitOutput(['rev-parse', '--verify', `${ref}^{commit}`], gitRoot);
  // In a linked worktree --show-toplevel is the worktree directory; use the
  // shared git dir's parent so the target label names the repository itself.
  let repoName = path.basename(gitRoot);
  try {
    const commonDir = path.resolve(gitRoot, gitOutput(['rev-parse', '--git-common-dir'], gitRoot));
    repoName = path.basename(path.dirname(commonDir));
  } catch {
    // fall back to the toplevel basename
  }
  fs.rmSync(destDir, { recursive: true, force: true });
  fs.mkdirSync(destDir, { recursive: true });
  const tarPath = `${destDir}.tar`;
  try {
    execFileSync('git', ['-C', gitRoot, 'archive', '--format=tar', '-o', tarPath, commit], {
      timeout: 120_000,
      maxBuffer: 32 * 1024 * 1024,
    });
    execFileSync('tar', ['-xf', tarPath, '-C', destDir], {
      timeout: 120_000,
      maxBuffer: 32 * 1024 * 1024,
    });
  } finally {
    fs.rmSync(tarPath, { force: true });
  }
  return { commit, repoName };
}

function loadDataset(datasetPath: string): QualityDataset {
  const raw = JSON.parse(fs.readFileSync(datasetPath, 'utf8')) as QualityDataset;
  if (!raw || !Array.isArray(raw.tasks) || raw.tasks.length === 0) {
    throw new Error(`Dataset has no tasks: ${datasetPath}`);
  }
  const ids = new Set<string>();
  for (const task of raw.tasks) {
    if (ids.has(task.id)) throw new Error(`Duplicate task id in dataset: ${task.id}`);
    ids.add(task.id);
  }
  return raw;
}

function pct(value: number | null | undefined): string {
  return typeof value === 'number' && Number.isFinite(value) ? `${(value * 100).toFixed(1)}%` : '—';
}

function num(value: number | null | undefined, digits = 2): string {
  return typeof value === 'number' && Number.isFinite(value) ? value.toFixed(digits) : '—';
}

function int(value: number | null | undefined): string {
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.round(value).toLocaleString('en-US')
    : '—';
}

function summaryRow(label: string, summary: GroupSummary): string {
  return [
    label,
    `${summary.ok}/${summary.tasks}`,
    pct(summary.mean_evidence_recall),
    pct(summary.mean_source_grounded),
    pct(summary.mean_citation_valid_rate),
    pct(summary.mean_precision_at_k),
    pct(summary.mean_mrr),
    num(summary.latency_ms.median, 1),
    num(summary.latency_ms.p95, 1),
    int(summary.output_tokens.mean),
    int(summary.output_tokens.total),
  ].join(' | ');
}

export function formatReport(report: QualityReport): string {
  const lines: string[] = [];
  const { meta, summary } = report;
  const engines = Object.keys(summary) as EngineName[];
  lines.push(
    `# Quality benchmark — ${meta.target.label ?? 'target'}` +
      (meta.target.commit ? ` (${meta.target.commit.slice(0, 12)})` : ''),
  );
  lines.push('');
  lines.push(
    `Tasks: ${meta.task_count} · Tokenizer: ${meta.tokenizer} · Platform: ${meta.platform} · Node: ${meta.node}`,
  );
  for (const engine of engines) {
    const em = meta.engines[engine];
    if (!em) continue;
    lines.push(
      `Engine ${engine}: binary=${em.binary} version=${em.version ?? '—'} tools=${em.tool_count} ` +
        `index=${em.index.duration_ms}ms` +
        (em.decisions_seeded.length > 0
          ? ` seeds=${em.decisions_seeded.map((s) => s.review_status ?? s.error ?? '?').join('/')}`
          : ''),
    );
  }
  lines.push('');
  lines.push(
    '| Group | ok/tasks | Evidence recall | Source grounded | Citation valid | Precision@k | MRR | p50 ms | p95 ms | Mean out tok | Total out tok |',
  );
  lines.push('|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|');
  for (const engine of engines) {
    const s = summary[engine];
    if (!s) continue;
    lines.push(summaryRow(`${engine} · overall`, s.overall));
    for (const [category, group] of Object.entries(s.by_category)) {
      lines.push(summaryRow(`${engine} · ${category}`, group));
    }
  }
  lines.push('');
  lines.push('Task results:');
  lines.push(
    '| Task | Category | Engine | Status | Latency ms | Out tok | Evidence | Source | Citation | P@k | MRR |',
  );
  lines.push('|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|');
  for (const r of report.results) {
    const evidence =
      r.evidence_recall === null
        ? '—'
        : `${r.evidence_matched}/${r.evidence_total} (${pct(r.evidence_recall)})`;
    lines.push(
      [
        r.task_id,
        r.category,
        r.engine,
        r.status,
        num(r.latency_ms, 1),
        int(r.output_tokens),
        evidence,
        r.source_grounded === null ? '—' : pct(r.source_grounded),
        r.citation_valid_rate === null ? '—' : pct(r.citation_valid_rate),
        r.precision_at_k === null ? '—' : pct(r.precision_at_k),
        r.mrr === null ? '—' : pct(r.mrr),
      ].join(' | '),
    );
  }
  return lines.join('\n');
}

async function main(): Promise<void> {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    process.stdout.write(`${usage()}\n`);
    return;
  }
  if (opts.repo && opts.snapshot) {
    throw new Error('Pass either --repo or --snapshot, not both');
  }
  const dataset = loadDataset(opts.dataset);

  const ownsWorkDir = !opts.workDir;
  const workDir = opts.workDir ?? fs.mkdtempSync(path.join(os.tmpdir(), 'trace-quality-'));
  fs.mkdirSync(workDir, { recursive: true });

  let targetRoot: string;
  let targetLabel: string;
  let targetCommit: string | null = null;
  let snapshot = false;

  if (opts.repo) {
    targetRoot = opts.repo;
    let commit: string | null = null;
    try {
      commit = gitOutput(['rev-parse', 'HEAD'], opts.repo);
    } catch {
      commit = null;
    }
    targetCommit = commit;
    targetLabel = `${path.basename(fs.realpathSync(opts.repo))}${commit ? `@${commit.slice(0, 8)}` : ''}`;
  } else {
    const ref = opts.snapshot ?? 'HEAD';
    const snapshotDir = path.join(workDir, 'snapshot');
    const exported: { commit: string; repoName: string } = exportSnapshot(ref, snapshotDir);
    targetRoot = snapshotDir;
    targetCommit = exported.commit;
    targetLabel = `${exported.repoName}@${exported.commit.slice(0, 8)} (git snapshot ${ref})`;
    snapshot = true;
  }

  try {
    const report = await runHarness({
      targetRoot,
      dataset,
      workDir,
      engines: opts.engines,
      only: opts.only,
      tsEntry: opts.tsEntry,
      rustBin: opts.rustBin,
      warmup: opts.warmup,
      targetLabel,
      targetCommit,
      snapshot,
      onProgress: (message) => process.stderr.write(`${message}\n`),
    });

    if (opts.out) {
      fs.mkdirSync(path.dirname(opts.out), { recursive: true });
      fs.writeFileSync(opts.out, `${JSON.stringify(report, null, 2)}\n`);
      process.stderr.write(`\nReport written to ${opts.out}\n`);
    }
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
    } else {
      process.stdout.write(`${formatReport(report)}\n`);
    }
  } finally {
    if (ownsWorkDir && !opts.keep) {
      fs.rmSync(workDir, { recursive: true, force: true });
    } else if (opts.keep) {
      process.stderr.write(`Work directory kept at ${workDir}\n`);
    }
  }
}

const invokedDirectly =
  process.argv[1] !== undefined && path.resolve(process.argv[1]) === path.resolve(THIS_FILE);

if (invokedDirectly) {
  main().catch((error) => {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exit(1);
  });
}
