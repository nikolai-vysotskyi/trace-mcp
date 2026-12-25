/**
 * Invariants for the deterministic pack-vs-raw-reads benchmark.
 *
 * These checks never spawn a server: they pin the committed result against
 * the repo's token estimators and the committed fixture, so a drift in the
 * raw-read definition, the token accounting, or the pack coverage fails in
 * CI. The live re-measurement (real get_task_context call) is `run.ts --check`,
 * which needs `pnpm run build`.
 */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { REPO_ROOT } from '../token-economy/lib/fixture.js';
import {
  collectSourceFiles,
  computeRatio,
  FIXTURE_REL,
  measureFileSet,
  PACK_REQUIRED_FILES,
  RAW_TASK_FILES,
  type PackEfficiencyResult,
  validateInvariants,
} from './lib.js';

const results = JSON.parse(
  readFileSync(new URL('./results.json', import.meta.url), 'utf8'),
) as PackEfficiencyResult;
const fixtureRoot = join(REPO_ROOT, FIXTURE_REL);

describe('pack-efficiency committed result', () => {
  it('satisfies every methodology invariant', () => {
    expect(validateInvariants(results)).toEqual([]);
    expect(results.schema).toBe('pack-efficiency-bench/v1');
    expect(results.mode).toBe('pack');
    expect(results.tokenBudget).toBe(16000);
    expect(results.pack.mode).toBe('understand');
    expect(results.pack.fileCount).toBeLessThanOrEqual(20);
    expect(results.pack.reportedEstimatedTokens).toBeLessThanOrEqual(16000);
    expect(results.pack.estimateTokens).toBeLessThanOrEqual(16000);
    expect(results.pack.fullFileCount + results.pack.truncatedFileCount).toBe(
      results.pack.fileCount,
    );
  });

  it('measures raw task reads exactly as the committed definition says', () => {
    const recomputed = measureFileSet(fixtureRoot, RAW_TASK_FILES);
    expect(recomputed).toEqual(results.rawTaskReads);
    expect(results.rawTaskReads.fileCount).toBe(5);
  });

  it('measures all fixture source files identically to the committed result', () => {
    const sourceFiles = collectSourceFiles(fixtureRoot);
    expect(sourceFiles).toEqual(results.rawSourceReads.files);
    expect(sourceFiles.length).toBe(results.fixtureSourceFiles);
    expect(measureFileSet(fixtureRoot, sourceFiles)).toEqual(results.rawSourceReads);
  });

  it('derives savings percentages from the token channels, not hand-written constants', () => {
    expect(results.ratios.estimateTokens.packVsRawSource).toEqual(
      computeRatio(results.rawSourceReads.estimateTokens, results.pack.estimateTokens),
    );
    expect(results.ratios.estimateTokens.packVsRawTask).toEqual(
      computeRatio(results.rawTaskReads.estimateTokens, results.pack.estimateTokens),
    );
    expect(results.ratios.estimateTokensAccurate.packVsRawSource).toEqual(
      computeRatio(
        results.rawSourceReads.estimateTokensAccurate,
        results.pack.estimateTokensAccurate,
      ),
    );
    expect(results.ratios.estimateTokensAccurate.packVsRawTask).toEqual(
      computeRatio(
        results.rawTaskReads.estimateTokensAccurate,
        results.pack.estimateTokensAccurate,
      ),
    );
  });

  it('keeps the task-critical files in the pack', () => {
    const paths = new Set(results.pack.files.map((file) => file.path));
    for (const required of PACK_REQUIRED_FILES) expect(paths.has(required)).toBe(true);
    const listed = results.pack.files.map((file) => file.path);
    expect(listed).toEqual([...listed].sort());
  });
});
