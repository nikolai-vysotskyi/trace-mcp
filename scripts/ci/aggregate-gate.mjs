#!/usr/bin/env node
/**
 * Aggregate gate for ci.yml — runs in the always-present `ci-gate` job.
 *
 * GitHub exposes every job in `needs` through `toJSON(needs)`; this script
 * accepts `success` and `skipped` (path-filtered or event-gated jobs are
 * legitimately skipped — e.g. cross-platform-test on an unlabeled PR, or
 * impact-report on merge_group) and fails on anything else. Listing every
 * job — including `changes` — means a failure can never hide behind a
 * downstream job that was skipped because its dependency failed.
 *
 * Runs with `node scripts/ci/aggregate-gate.mjs`; no dependencies.
 */
import { appendFileSync } from 'node:fs';

const allowed = new Set(['success', 'skipped']);
const raw = process.env.NEEDS_JSON;

if (!raw) {
  console.error('NEEDS_JSON is not set; cannot aggregate job results.');
  process.exit(1);
}

let needs;
try {
  needs = JSON.parse(raw);
} catch (error) {
  console.error(`NEEDS_JSON is not valid JSON: ${error.message}`);
  process.exit(1);
}

const results = Object.entries(needs).map(([name, job]) => ({
  name,
  result: typeof job?.result === 'string' ? job.result : 'unknown',
}));

if (results.length === 0) {
  console.error('No jobs found in NEEDS_JSON; refusing to report a vacuous pass.');
  process.exit(1);
}

const failed = results.filter(({ result }) => !allowed.has(result));
const summary = [
  '### CI gate',
  '',
  ...results.map(({ name, result }) => `- ${name}: ${result}`),
  '',
  failed.length === 0
    ? 'All jobs succeeded or were skipped.'
    : `Failing jobs: ${failed.map(({ name, result }) => `${name}=${result}`).join(', ')}`,
].join('\n');

console.log(summary);
if (process.env.GITHUB_STEP_SUMMARY) {
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary}\n`);
}

if (failed.length > 0) {
  console.error(
    `CI gate failed: ${failed.map(({ name, result }) => `${name}=${result}`).join(', ')}`,
  );
  process.exit(1);
}
