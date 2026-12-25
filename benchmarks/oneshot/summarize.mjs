#!/usr/bin/env node
/**
 * Render the one-shot runner benchmark tables from results-rc10.json.
 *
 * Deterministic and dependency-free. No LLM, no network.
 *
 *   node benchmarks/oneshot/summarize.mjs
 *   node benchmarks/oneshot/summarize.mjs --measurement rc10
 *   node benchmarks/oneshot/summarize.mjs --results results-rc8.json --measurement rc8
 */
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));

function parseArgs(argv) {
  let measurement;
  let results;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--measurement') measurement = argv[++i];
    else if (argv[i] === '--results') results = argv[++i];
    else if (argv[i] === '--help' || argv[i] === '-h') {
      process.stdout.write(
        'Usage: node benchmarks/oneshot/summarize.mjs [--results results-rc10.json] [--measurement rc10]\n',
      );
      process.exit(0);
    } else throw new Error(`Unknown argument: ${argv[i]}`);
  }
  return { measurement, results };
}

const options = parseArgs(process.argv.slice(2));
const resultsFile = options.results
  ? resolve(HERE, options.results)
  : join(HERE, 'results-rc10.json');
const data = JSON.parse(readFileSync(resultsFile, 'utf8'));

function fmt(n) {
  const rounded = Math.round(n * 100) / 100;
  const [whole, frac] = String(rounded).split('.');
  return `${whole.replace(/\B(?=(\d{3})+(?!\d))/g, ',')}${frac ? `.${frac}` : ''}`;
}

function pct(n) {
  return `${n.toFixed(2)}%`;
}

function savedPct(baseline, arm) {
  if (baseline === 0) return 0;
  return Math.round(((baseline - arm) / baseline) * 100 * 100) / 100;
}

function mean(values) {
  return values.reduce((sum, value) => sum + value, 0) / values.length;
}

function median(values) {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

function naturalCompare(a, b) {
  return a.localeCompare(b, 'en', { numeric: true });
}

function verifyLabel(run) {
  if (run.rc !== 0) {
    return /timeout|timed out/i.test(run.note ?? '') ? 'failed (300 s model timeout)' : 'failed';
  }
  if (!run.verify) return run.taskType === 'comprehension' ? 'n/a (answer)' : 'n/a';
  if (!run.verify.ok) return 'failed';
  const files = Array.isArray(run.verify.changedFiles) ? run.verify.changedFiles.length : 0;
  return `ok, applied (${files} file${files === 1 ? '' : 's'})`;
}

function evalLabel(run) {
  if (run.rc !== 0) {
    if (typeof run.eval?.score === 'string') return `${run.eval.score} (failed)`;
    if (run.eval?.passedStatic !== undefined || run.eval?.totalStatic !== undefined) {
      return `${run.eval?.passedStatic ?? 0}/${run.eval?.totalStatic ?? 0} (failed)`;
    }
    return 'failed';
  }
  if (typeof run.eval?.score === 'string') return run.eval.score;
  if (run.eval?.staticPass === true) return `${run.eval.passedStatic}/${run.eval.totalStatic}`;
  if (run.eval?.staticPassingReference === true) return 'static-passing ref (legacy)';
  if (run.eval?.pass === false && run.eval?.passedStatic !== undefined) {
    return `${run.eval.passedStatic}/${run.eval.totalStatic} (static fail)`;
  }
  return run.eval?.pass ? 'pass' : 'fail';
}

function sortedRuns(suite, measurement, arm) {
  return suite.runs
    .filter((run) => run.measurement === measurement && (arm ? run.arm === arm : true))
    .sort((a, b) => {
      const taskCmp = String(a.task ?? '').localeCompare(String(b.task ?? ''));
      if (taskCmp !== 0) return taskCmp;
      const variantCmp = String(a.variant ?? '').localeCompare(String(b.variant ?? ''));
      if (variantCmp !== 0) return variantCmp;
      const budgetCmp = (b.budgetEffective ?? 0) - (a.budgetEffective ?? 0);
      if (budgetCmp !== 0) return budgetCmp;
      return (a.run ?? 0) - (b.run ?? 0);
    });
}

function findRecord(suite, id) {
  const record = [...suite.runs, ...suite.baselines].find((entry) => entry.id === id);
  if (!record) throw new Error(`missing run/baseline: ${id}`);
  return record;
}

function scenarioCSection(suite, measurement) {
  const cmp = data.comparisons.scenarioC;
  const runs = sortedRuns(suite, measurement, 'runner');
  const failed = runs.filter((run) => run.rc !== 0);
  const okRuns = runs.filter((run) => run.rc === 0);
  const baselines = Object.entries(cmp.baselineByTask).map(([task, id]) => ({
    task,
    record: findRecord(suite, id),
  }));
  const baselineByTask = Object.fromEntries(baselines.map(({ task, record }) => [task, record]));
  const lines = [];
  lines.push('## Scenario C — existing Laravel repo (626 files)');
  lines.push('');
  lines.push(
    `Runner ${measurement} vs same-session fresh WITHOUT (${cmp.baselineMeasurement}): ` +
      baselines
        .map(
          ({ task, record }) =>
            `${task} = ${fmt(record.tokens.total)} tokens (${evalLabel(record)})`,
        )
        .join('; ') +
      '.',
  );
  lines.push('');
  lines.push(
    '| Task | Budget | Run | Total | Prompt | Output | Reasoning | Calls | Attempts | Verify | Eval | Saved vs WITHOUT |',
  );
  lines.push('| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- | ---: |');
  for (const run of runs) {
    const budget = `${Math.round(run.budgetEffective / 1000)}k${run.budgetRequested == null ? ' (default)' : ''}`;
    const base = baselineByTask[run.task];
    const saved = run.rc === 0 ? pct(savedPct(base.tokens.total, run.tokens.total)) : '—';
    lines.push(
      `| ${run.task} | ${budget} | \`${run.id}\` | ${fmt(run.tokens.total)} | ${fmt(run.tokens.prompt)} | ${fmt(run.tokens.output)} | ${fmt(run.tokens.reasoning)} | ${run.modelCalls} | ${run.attempts} | ${verifyLabel(run)} | ${evalLabel(run)} | ${saved} |`,
    );
  }
  lines.push('');
  lines.push('### Scenario C aggregates');
  lines.push('');
  lines.push('| Scope | WITHOUT | Runner 16k | Saved 16k | Runner 8k | Saved 8k |');
  lines.push('| --- | ---: | ---: | ---: | ---: | ---: |');
  const tasks = ['p1', 'p2'];
  const cellMean = (task, budget) => {
    const cell = okRuns.filter((run) => run.task === task && run.budgetEffective === budget);
    return cell.length === 0 ? null : mean(cell.map((run) => run.tokens.total));
  };
  const cellValue = (value) => (value === null ? 'not reported (0 ok)' : fmt(value));
  const cellSaved = (baseTotal, value) => (value === null ? '—' : pct(savedPct(baseTotal, value)));
  let hasMissingCell = false;
  for (const task of tasks) {
    const baseTotal = baselineByTask[task].tokens.total;
    const r16 = cellMean(task, cmp.defaultBudget);
    const r8 = cellMean(task, cmp.alternateBudget);
    if (r16 === null || r8 === null) hasMissingCell = true;
    lines.push(
      `| ${task} | ${fmt(baseTotal)} | ${cellValue(r16)} | ${cellSaved(baseTotal, r16)} | ${cellValue(r8)} | ${cellSaved(baseTotal, r8)} |`,
    );
  }
  const combinedMean = (budget) => {
    const values = tasks.map((task) => cellMean(task, budget));
    return values.some((value) => value === null) ? null : mean(values);
  };
  const meanValue = (value) => (value === null ? 'not reported' : fmt(value));
  const meanSaved = (baseTotal, value) => (value === null ? '—' : pct(savedPct(baseTotal, value)));
  const meanBase = mean(tasks.map((task) => baselineByTask[task].tokens.total));
  const mean16 = combinedMean(cmp.defaultBudget);
  const mean8 = combinedMean(cmp.alternateBudget);
  lines.push(
    `| mean (p1+p2, default budget) | ${fmt(meanBase)} | ${meanValue(mean16)} | ${meanSaved(meanBase, mean16)} | — | — |`,
  );
  lines.push(
    `| mean (p1+p2, 8k budget) | ${fmt(meanBase)} | — | — | ${meanValue(mean8)} | ${meanSaved(meanBase, mean8)} |`,
  );
  if (failed.length > 0) {
    lines.push('');
    lines.push(
      `Failed runs (${failed.map((run) => `\`${run.id}\``).join(', ')}) are listed above and excluded from cell means; a cell with no successful run is reported as not reported (0 ok) with no savings figure.`,
    );
  }
  if (hasMissingCell) {
    lines.push('');
    lines.push(
      'Combined means are reported only when both cells have successful runs; a missing cell shows not reported (0 ok) and no combined mean or savings figure is computed.',
    );
  }
  return lines;
}

function nokiaSection(suite, measurement) {
  const cmp = data.comparisons.nokia;
  const runs = sortedRuns(suite, measurement, 'runner');
  const freshByVariant = Object.fromEntries(
    Object.entries(cmp.freshBaselineByVariant).map(([variant, id]) => [
      variant,
      findRecord(suite, id),
    ]),
  );
  const archived = findRecord(suite, cmp.archivedBaseline);
  const lines = [];
  lines.push('## Nokia 3310 — greenfield repo (plain + zodchi-prompt)');
  lines.push('');
  lines.push(
    `Fresh same-variant WITHOUT (${cmp.agenticWithMeasurement}): ` +
      Object.entries(freshByVariant)
        .map(
          ([variant, record]) =>
            `${variant} = ${fmt(record.tokens.total)} tokens (${evalLabel(record)})`,
        )
        .join('; ') +
      `. Archived plain WITHOUT (\`${archived.id}\`): ${fmt(archived.tokens.total)} tokens.`,
  );
  lines.push('');
  lines.push(
    '| Variant | Run | Total | Prompt | Output | Reasoning | Calls | Attempts | Verify | Eval | Saved vs same-variant WITHOUT | Saved vs archived |',
  );
  lines.push('| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- | --- | ---: | ---: |');
  for (const run of runs) {
    if (run.rc !== 0) {
      lines.push(
        `| ${run.variant} | \`${run.id}\` | ${fmt(run.tokens.total)} | ${fmt(run.tokens.prompt)} | ${fmt(run.tokens.output)} | ${fmt(run.tokens.reasoning)} | ${run.modelCalls} | ${run.attempts} | ${verifyLabel(run)} | ${evalLabel(run)} | — | — |`,
      );
      continue;
    }
    const fresh = freshByVariant[run.variant];
    const savedFresh = savedPct(fresh.tokens.total, run.tokens.total);
    const savedArchived = savedPct(archived.tokens.total, run.tokens.total);
    lines.push(
      `| ${run.variant} | \`${run.id}\` | ${fmt(run.tokens.total)} | ${fmt(run.tokens.prompt)} | ${fmt(run.tokens.output)} | ${fmt(run.tokens.reasoning)} | ${run.modelCalls} | ${run.attempts} | ${verifyLabel(run)} | ${evalLabel(run)} | ${pct(savedFresh)} | ${pct(savedArchived)} |`,
    );
  }
  lines.push('');
  lines.push('### Nokia aggregates');
  lines.push('');
  lines.push(
    '| Group | n | Mean | Median | Saved vs same-variant WITHOUT | Saved vs fresh plain WITHOUT | Saved vs archived |',
  );
  lines.push('| --- | ---: | ---: | ---: | ---: | ---: | ---: |');
  const groups = [
    ['plain', runs.filter((run) => run.variant === 'plain')],
    ['zodchi', runs.filter((run) => run.variant === 'zodchi')],
    ['all', runs],
  ];
  const plainBaseline = freshByVariant.plain.tokens.total;
  for (const [name, groupRuns] of groups) {
    if (groupRuns.length === 0) continue;
    const okRuns = groupRuns.filter((run) => run.rc === 0);
    if (okRuns.length === 0) {
      lines.push(
        `| ${name} | 0/${groupRuns.length} ok | — | — | not reported (upstream model timeouts) | — | — |`,
      );
      continue;
    }
    const totals = okRuns.map((run) => run.tokens.total);
    const groupMean = mean(totals);
    const groupMedian = median(totals);
    const nLabel =
      okRuns.length === groupRuns.length
        ? `${okRuns.length}`
        : `${okRuns.length}/${groupRuns.length} ok`;
    const sameVariantBaseline =
      name === 'plain' || name === 'zodchi' ? freshByVariant[name].tokens.total : Number.NaN;
    lines.push(
      `| ${name} | ${nLabel} | ${fmt(groupMean)} | ${fmt(groupMedian)} | ${Number.isNaN(sameVariantBaseline) ? '—' : pct(savedPct(sameVariantBaseline, groupMean))} | ${pct(savedPct(plainBaseline, groupMean))} | ${pct(savedPct(archived.tokens.total, groupMean))} |`,
    );
  }
  const failed = runs.filter((run) => run.rc !== 0);
  if (failed.length > 0) {
    lines.push('');
    lines.push(
      `Failed runs (${failed.map((run) => `\`${run.id}\``).join(', ')}) are listed above and excluded from means; no token-saving figure is reported for a variant with zero successful runs.`,
    );
  }
  return lines;
}

function agenticContextSection(scenarioC, nokia) {
  const cCmp = data.comparisons.scenarioC;
  const nCmp = data.comparisons.nokia;
  const cBase = Object.fromEntries(
    Object.entries(cCmp.baselineByTask).map(([task, id]) => [
      task,
      findRecord(scenarioC, id).tokens.total,
    ]),
  );
  const cWith = (task) => findRecord(scenarioC, `C_${task}_fixed_with_r5`).tokens.total;
  const nPlainBase = findRecord(nokia, nCmp.freshBaselineByVariant.plain).tokens.total;
  const nZodchiBase = findRecord(nokia, nCmp.freshBaselineByVariant.zodchi).tokens.total;
  const plainWith = nokia.baselines
    .filter(
      (run) => run.measurement === 'rc6' && run.arm === 'agentic-with' && run.variant === 'plain',
    )
    .map((run) => run.tokens.total);
  const zodchiWith = nokia.baselines.find(
    (run) => run.measurement === 'rc6' && run.arm === 'agentic-with' && run.variant === 'zodchi',
  ).tokens.total;
  const lines = [];
  lines.push(`## rc.6 agentic arm (context, ${nCmp.agenticWithMeasurement}; not the runner)`);
  lines.push('');
  lines.push('| Suite / group | WITHOUT | WITH (rc.6) | Saved vs WITHOUT |');
  lines.push('| --- | ---: | ---: | ---: |');
  lines.push(
    `| Scenario C p1 | ${fmt(cBase.p1)} | ${fmt(cWith('p1'))} | ${pct(savedPct(cBase.p1, cWith('p1')))} |`,
  );
  lines.push(
    `| Scenario C p2 | ${fmt(cBase.p2)} | ${fmt(cWith('p2'))} | ${pct(savedPct(cBase.p2, cWith('p2')))} |`,
  );
  const cMeanBase = mean([cBase.p1, cBase.p2]);
  const cMeanWith = mean([cWith('p1'), cWith('p2')]);
  lines.push(
    `| Scenario C mean | ${fmt(cMeanBase)} | ${fmt(cMeanWith)} | ${pct(savedPct(cMeanBase, cMeanWith))} |`,
  );
  const plainWithMean = mean(plainWith);
  lines.push(
    `| Nokia plain (mean of n=${plainWith.length}) | ${fmt(nPlainBase)} | ${fmt(plainWithMean)} | ${pct(savedPct(nPlainBase, plainWithMean))} |`,
  );
  lines.push(
    `| Nokia zodchi | ${fmt(nZodchiBase)} | ${fmt(zodchiWith)} | ${pct(savedPct(nZodchiBase, zodchiWith))} |`,
  );
  return lines;
}

function externalSection() {
  const ext = data.externalReferences.zodchi;
  const lines = [];
  lines.push('## External reference — Zodchi published numbers (not apples-to-apples)');
  lines.push('');
  lines.push(`> ${ext.label}`);
  lines.push('>');
  lines.push(`> Source: ${ext.source}`);
  lines.push('');
  lines.push(
    `Site average: **${ext.siteAverageSavingsPct}%** across ${ext.pairs} paired runs (${ext.models}). ${ext.convention}`,
  );
  lines.push('');
  lines.push('| Model | Effort | Codex baseline | Zodchi result | Change (published) |');
  lines.push('| --- | --- | ---: | ---: | ---: |');
  for (const row of ext.rows) {
    lines.push(
      `| ${row.model} | ${row.effort} | ${fmt(row.baseline)} | ${fmt(row.result)} | ${row.changePct}% |`,
    );
  }
  lines.push('');
  for (const note of ext.notes) lines.push(`- ${note}`);
  return lines;
}

function main() {
  const scenarioC = data.suites['scenario-c'];
  const nokia = data.suites.nokia;
  const measurements = [
    ...new Set([...scenarioC.runs, ...nokia.runs].map((run) => run.measurement)),
  ].sort(naturalCompare);
  const selected = options.measurement ?? measurements[measurements.length - 1];
  if (!measurements.includes(selected)) {
    throw new Error(`measurement ${selected} not found; available: ${measurements.join(', ')}`);
  }
  const lines = [];
  lines.push(`# One-shot runner benchmark — ${selected}`);
  lines.push('');
  lines.push(
    `Model: \`${data.provenance.model}\` · runner ${data.provenance.runnerVersion} · commit ${data.provenance.masterCommit} · measured ${data.measuredAt} (${data.timezone})`,
  );
  lines.push('');
  lines.push(
    `\`Saved\` = (baseline − arm) / baseline × 100; **positive means fewer tokens** than the baseline (the ${selected} writeup expresses the same reduction as a negative change).`,
  );
  lines.push('');
  lines.push(...scenarioCSection(scenarioC, selected));
  lines.push('');
  lines.push(...nokiaSection(nokia, selected));
  lines.push('');
  lines.push(...agenticContextSection(scenarioC, nokia));
  lines.push('');
  lines.push(...externalSection());
  process.stdout.write(`${lines.join('\n')}\n`);
}

main();
