/**
 * Benchmark Lab markdown export (TRA-1951).
 *
 * One function renders the table the UI copies and the docs pages quote:
 * per-arm tokens, calls, success and price, plus the provenance line that
 * makes the numbers checkable (run date, build version + commit, battery
 * hash). Docs pages must quote this output via `docs/_data`, never retype
 * the figures — see docs/vs/tokensave.md.
 *
 * The tables alone did not explain themselves — a run against the wrong
 * project printed "−87.8%" over questions no arm answered, with the
 * failure reasons sitting unused in the record — so the export also
 * spells out, per arm, how many questions it answered and what its
 * tokens bought on the questions both arms answered, and lists every
 * failure with the runner's own note.
 */

import os from 'node:os';
import { getLabArm } from './arms.js';
import { formatMeasuredBuild, type LabRun } from './runner.js';

const fmt = (n: number): string => n.toLocaleString('en-US');

/**
 * Shareable stand-in for a machine-local checkout path: the export is
 * meant to be pasted into docs, so it names the project, never the
 * account or directory hierarchy it happened to live under. (The app's
 * local run view still shows the full `project_root`.)
 */
function projectLabel(projectRoot: string): string {
  return projectRoot.split(/[\\/]/).filter(Boolean).pop() ?? projectRoot;
}

/**
 * Failure notes are runner prose that can embed absolute paths (an
 * unresolved-file note carries the path it tried). Strip the checkout
 * prefix to a project-relative path and the home directory to `~`, so a
 * pasted export leaks no local directory layout.
 */
function redactLocalPaths(text: string, projectRoot: string): string {
  let out = text;
  const esc = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  if (projectRoot) {
    out = out.replace(new RegExp(`${esc(projectRoot)}/`, 'g'), '');
    out = out.replace(new RegExp(esc(projectRoot), 'g'), projectLabel(projectRoot));
  }
  const home = os.homedir();
  if (home && home !== '/') {
    out = out.split(`${home}/`).join('~/');
    out = out.split(home).join('~');
  }
  // Anything still wearing an absolute path (a temp dir outside both the
  // home and the checkout, say) keeps only its final segment. The leading
  // boundary keeps relative paths like `src/indexer/pipeline.ts` intact.
  out = out.replace(/(^|[\s'":(])\/(?:[\w.\-]+\/)+[\w.\-]+/g, (_match, prefix) => {
    const match = String(_match);
    return `${String(prefix)}${match.split('/').pop() ?? match}`;
  });
  return out;
}

/**
 * How a failure note prints in the export. Caught runner exceptions are
 * stored verbatim as `error: …` and Node messages embed the absolute path
 * they failed on — outside every prefix above — so they collapse to a
 * generic phrase here; the stored run (and the app's local view) keeps
 * the original diagnostic.
 */
function exportNote(note: string | undefined, projectRoot: string): string {
  if (!note) return 'missed the expected answer';
  if (note.startsWith('error:')) return 'runner error';
  return redactLocalPaths(note, projectRoot);
}

/** Display label for an arm id ("File reading — no trace-mcp (baseline)",
 *  "minimal preset", …); unknown ids pass through. */
function armLabel(arm: string): string {
  return getLabArm(arm)?.label ?? arm;
}

function savingsCell(arm: string, savings: number | null, hasControl: boolean): string {
  if (arm === 'file-reading') return '— (baseline)';
  if (!hasControl) return '— (no baseline)';
  if (savings === null) return '— (not comparable)';
  if (savings > 0) return `${savings.toFixed(1)}% saved`;
  if (savings < 0) return `${Math.abs(savings).toFixed(1)}% more`;
  return '0.0%';
}

/**
 * Paired token comparison for one arm: the fixtures where this arm and
 * the file-reading control both succeeded, and their token sums.
 * Derived from `results` so runs stored before `comparable_fixtures`
 * existed still export an honest verdict.
 */
function pairedComparison(
  run: LabRun,
  arm: string,
): { count: number; armTokens: number; controlTokens: number } {
  let count = 0;
  let armTokens = 0;
  let controlTokens = 0;
  for (const r of run.results) {
    const mine = r.arms[arm as keyof typeof r.arms];
    const control = r.arms['file-reading'];
    if (!mine?.success || !control?.success) continue;
    count++;
    armTokens += mine.tokens;
    controlTokens += control.tokens;
  }
  return { count, armTokens, controlTokens };
}

/**
 * The savings figure to print for one aggregate. Runs stored before the
 * runner computed savings over paired successes carry the old
 * all-fixtures number, which credits a failed arm with its ~0 tokens —
 * recompute it from the stored per-fixture results rather than republish
 * it. Newer runs carry `comparable_fixtures` and print as stored.
 */
function effectiveSavings(run: LabRun, arm: string, stored: number | null): number | null {
  if (arm === 'file-reading') return null;
  if (run.aggregates.find((a) => a.arm === arm)?.comparable_fixtures !== undefined) return stored;
  const paired = pairedComparison(run, arm);
  if (paired.count === 0 || paired.controlTokens === 0) return null;
  return Math.round(((paired.controlTokens - paired.armTokens) / paired.controlTokens) * 1000) / 10;
}

/** Render a run as a markdown section ready to paste into docs. Numbers are
 *  the run's own aggregates — this function computes no measurement, it only
 *  formats. */
export function renderLabMarkdown(run: LabRun): string {
  const lines: string[] = [];
  const control = run.aggregates.find((a) => a.arm === 'file-reading');
  lines.push(`## Benchmark Lab run ${run.run_id}`);
  lines.push('');
  lines.push(
    `Measured ${run.started_at.slice(0, 10)} at build ` +
      `${formatMeasuredBuild(run.measured_build)}` +
      `${run.measured_build.dirty ? ' (dirty tree)' : ''} ` +
      `on \`${projectLabel(run.project_root)}\`, ` +
      `battery \`${run.battery.source}\` (${run.battery.fixture_count} fixtures, ` +
      `sha \`${run.battery.fixtures_sha}\`), ` +
      `priced at ${run.model.name} ($${run.model.input_usd_per_mtok}/Mtok input). ` +
      `Tokens are exact (o200k_base), not estimated.`,
  );
  lines.push('');
  lines.push(
    '| mode | tokens returned | tool calls | questions answered | token savings vs baseline | cost (USD) |',
  );
  lines.push(
    '|------|----------------:|-----------:|---------------------:|--------------------------:|----------:|',
  );
  for (const a of run.aggregates) {
    lines.push(
      `| ${armLabel(a.arm)} | ${fmt(a.total_tokens)} | ${fmt(a.total_calls)} | ` +
        `${a.success_count}/${a.fixtures} | ${savingsCell(a.arm, effectiveSavings(run, a.arm, a.savings_vs_baseline_pct), !!control)} | ` +
        `$${a.cost_usd.toFixed(4)} |`,
    );
  }
  lines.push('');

  // The verdict, in words: answering is the headline, tokens the footnote.
  // Token savings above is computed over the questions both modes
  // answered; totals over different answered sets are not comparable.
  if (control) {
    for (const a of run.aggregates) {
      if (a.arm === 'file-reading') continue;
      const label = armLabel(a.arm);
      const paired = pairedComparison(run, a.arm);
      if (paired.count === 0) {
        lines.push(
          `- ${label} answered ${a.success_count}/${a.fixtures} questions ` +
            `(baseline: ${control.success_count}/${control.fixtures}). ` +
            `No question was answered by both, so their token costs are not comparable.`,
        );
      } else {
        const pct =
          paired.controlTokens === 0
            ? null
            : Math.round(
                ((paired.controlTokens - paired.armTokens) / paired.controlTokens) * 1000,
              ) / 10;
        const savings =
          pct === null || pct === 0
            ? ''
            : pct > 0
              ? ` (${pct.toFixed(1)}% saved)`
              : ` (${Math.abs(pct).toFixed(1)}% more)`;
        lines.push(
          `- ${label} answered ${a.success_count}/${a.fixtures} questions ` +
            `(baseline: ${control.success_count}/${control.fixtures}). ` +
            `On the ${paired.count} question${paired.count === 1 ? '' : 's'} both answered, ` +
            `${label} spent ${fmt(paired.armTokens)} tokens to the baseline's ${fmt(paired.controlTokens)}${savings}.`,
        );
      }
    }
    if (run.aggregates.some((a) => a.arm !== 'file-reading')) lines.push('');
  }

  // Every code fixture missed by every arm means the battery ran against a
  // project that is not its subject — say so instead of letting the tables
  // imply the arms were measured.
  const codeFixtures = run.results.filter((r) => r.kind !== 'decision');
  const anyCodeSuccess = codeFixtures.some((r) => run.arms.some((arm) => r.arms[arm]?.success));
  if (codeFixtures.length > 0 && !anyCodeSuccess) {
    lines.push(
      `Warning: every code question (${codeFixtures.length}) was missed by every mode. ` +
        `This battery asks about trace-mcp's own codebase; run it against the trace-mcp ` +
        `project — other projects answer none of the code questions.`,
    );
    lines.push('');
  }

  lines.push(
    'Per-fixture cells are `tokens/✓` (tokens returned / expected answer found) or `tokens/✗` (expected answer not found). Kind: symbol = a code symbol to find, file = a file to include, decision = a recorded decision to retrieve.',
  );
  lines.push('');
  lines.push(
    '| fixture | kind | ' + run.arms.map((a) => `${armLabel(a)} (tokens/✓✗)`).join(' | ') + ' |',
  );
  lines.push('|---------|------|' + run.arms.map(() => '-----------------').join('|') + '|');
  for (const r of run.results) {
    const cells = run.arms.map((arm) => {
      const m = r.arms[arm];
      if (!m) return '—';
      return `${fmt(m.tokens)}/${m.success ? '✓' : '✗'}`;
    });
    lines.push(`| ${r.fixture_id} | ${r.kind} | ${cells.join(' | ')} |`);
  }
  lines.push('');

  const failures: string[] = [];
  for (const r of run.results) {
    for (const arm of run.arms) {
      const m = r.arms[arm];
      if (m && !m.success)
        failures.push(
          `- ${r.fixture_id} · ${armLabel(arm)}: ${exportNote(m.note, run.project_root)}`,
        );
    }
  }
  if (failures.length > 0) {
    lines.push('Failures:');
    lines.push(...failures);
    lines.push('');
  }

  lines.push(
    `Re-run: open the Benchmark Lab tab in the trace-mcp app, pick the same arms, ` +
      `and compare against battery sha \`${run.battery.fixtures_sha}\`. ` +
      `Runs are stored under \`~/.trace/benchmark-runs/\` (see \`TRACE_MCP_DATA_DIR\`).`,
  );
  return `${lines.join('\n')}\n`;
}
