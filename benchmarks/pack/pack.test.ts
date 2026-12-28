/**
 * Pure invariants for the offline pack benchmark (no server, no LLM).
 *
 * The live re-measurement is `pnpm exec tsx benchmarks/pack/run.ts --check`
 * (needs `pnpm run build`); this test pins the committed results, the exact
 * decomposition math, and the old/new-shape tolerance parsed from committed
 * JSON so a methodology regression fails in CI without spawning a server.
 */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  collectReferencedFiles,
  computeBreakEven,
  computeOverheadSharePct,
  decomposePack,
  detectSchemaVariant,
  normalizePackDeep,
  normalizeResponseText,
  packGoldenHash,
  PACK_ID_PLACEHOLDER,
  ROOT_PLACEHOLDER,
  scoreTask,
  validateInvariants,
  validateThresholds,
  type PackBenchResult,
  type PackObject,
  type PackThresholds,
} from './lib.js';
import { PACK_TASKS, FIXTURES } from './tasks.js';

const HERE = import.meta.dirname;
const results = JSON.parse(readFileSync(join(HERE, 'results.json'), 'utf8')) as PackBenchResult;
const thresholds = JSON.parse(
  readFileSync(join(HERE, 'thresholds.json'), 'utf8'),
) as PackThresholds;

function syntheticPack(overrides: Partial<PackObject> = {}): PackObject {
  return {
    packId: '0123456789abcdef',
    task: 'fix the bug in src/app.ts',
    mode: 'edit',
    root: '/tmp/trace-pack-bench-xyz/repo',
    base: null,
    files: [
      {
        path: 'src/app.ts',
        status: 'existing',
        sha256: 'a'.repeat(64),
        content: 'const answer = 41;\nexport function run(): number {\n  return answer;\n}\n',
      },
      {
        path: 'src/util.ts',
        status: 'existing',
        sha256: 'b'.repeat(64),
        content: 'export const quoted = "a\\"b";\n',
        truncated: true,
      },
    ],
    checks: [{ name: 'tsc', command: 'npx tsc --noEmit', timeoutMs: 1000 }],
    maxAttempts: 3,
    patchContract: { files: 'map path -> full new content', edits: 'array of edits' },
    tokenBudget: 16000,
    estimatedTokens: 1234,
    allowedPaths: ['src/app.ts', 'src/util.ts'],
    attempts: 0,
    ...overrides,
  };
}

describe('pack benchmark committed results', () => {
  it('satisfies every invariant and threshold', () => {
    // Same invariant/threshold helpers the live `--check` runner uses.
    expect(validateInvariants(results)).toEqual([]);
    expect(validateThresholds(results, thresholds)).toEqual([]);
    expect(results.schema).toBe('pack-bench/v1');
    expect(results.tokenizer).toBe('gpt-tokenizer/o200k_base');
    expect(results.tasks).toHaveLength(PACK_TASKS.length);
    expect(results.fixtures.map((f) => f.id).sort()).toEqual(FIXTURES.map((f) => f.id).sort());
    for (const task of results.tasks) {
      expect(task.decomposition.boundaryTokens).toBe(0);
      const shares =
        task.decomposition.sharesPct.rawContent +
        task.decomposition.sharesPct.jsonEscaping +
        task.decomposition.sharesPct.perFileMetadata +
        task.decomposition.sharesPct.envelope +
        task.decomposition.sharesPct.allowedPaths;
      expect(Math.abs(shares - 100)).toBeLessThanOrEqual(0.1);
      expect(task.metrics.goldenHash).toMatch(/^[0-9a-f]{64}$/);
      expect(task.metrics.deterministic).toEqual({
        repeatedHashMatches: true,
        packIdStable: true,
      });
      const { missingRequired } = task.metrics;
      if (missingRequired.length > 0) {
        expect(thresholds.knownFailures).toContain(
          `${task.id}: missing required files ${missingRequired.join(', ')}`,
        );
      }
      expect(task.budget.overBudgetExactTokens).toBeLessThanOrEqual(
        thresholds.maxExactOverBudgetTokens,
      );
      expect(task.budget.overBudgetExactPct).toBeLessThanOrEqual(thresholds.maxExactOverBudgetPct);
    }
    expect(new Set(results.tasks.map((t) => t.metrics.goldenHash)).size).toBe(results.tasks.length);
    expect(results.summary.evidenceRecall).toBeGreaterThanOrEqual(
      thresholds.evidenceRecallMin ?? 0,
    );
    expect(results.summary.truncatedEvidenceRecall).toBeGreaterThanOrEqual(
      thresholds.truncatedEvidenceRecallMin ?? 0,
    );
    expect(results.summary.truncatedFileCount).toBeGreaterThan(0);
    expect(results.summary.truncatedEvidenceTotal).toBeGreaterThan(0);
  });

  it('covers both fixtures, both languages, all four categories and create mode', () => {
    expect(new Set(results.tasks.map((t) => t.fixture))).toEqual(
      new Set(['sample-repo', 'ticket-gate']),
    );
    expect(new Set(results.tasks.map((t) => t.language))).toEqual(new Set(['en', 'ru']));
    expect(new Set(results.tasks.map((t) => t.category))).toEqual(
      new Set(['understand', 'edit', 'bugfix', 'create']),
    );
    expect(results.tasks.some((t) => t.actualMode === 'create')).toBe(true);
    expect(results.tasks.some((t) => t.hint === 'natural')).toBe(true);
    expect(results.tasks.some((t) => t.hint === 'hinted')).toBe(true);
  });

  it('keeps the pack markdown arm explicitly unsupported on the classic JSON shape', () => {
    // Before the model-facing text view lands, output_format is ignored for
    // pack; the bench records that instead of crashing or silently comparing
    // JSON to JSON as if it were markdown.
    if (!results.summary.packMarkdownSupported) {
      for (const task of results.tasks) {
        expect(task.arms.packMarkdown.supported).toBe(false);
        expect(task.arms.packMarkdown.note).toContain('old shape');
      }
    }
  });

  it('measures context and context-markdown arms for every task', () => {
    for (const task of results.tasks) {
      expect(task.arms.context.ok).toBe(true);
      expect(task.arms.context.tokens).toBeGreaterThan(0);
      expect(task.arms.contextMarkdown.ok).toBe(true);
      expect(task.arms.contextMarkdown.tokens).toBeGreaterThan(0);
      expect(task.arms.contextMarkdown.tokens).not.toBe(task.arms.context.tokens);
    }
  });

  it('includes the per-tool coverage arms with measured raw-read break-even', () => {
    const ids = new Set(results.tools.map((arm) => arm.id));
    for (const required of [
      'get_task_context:pack',
      'get_task_context:create',
      'get_task_context:context',
      'get_task_context:context-markdown',
      'get_task_context:pack-markdown',
      'verify_patch:pass',
      'verify_patch:fail',
      'find_usages:default',
      'find_usages:minimal',
      'find_usages:full',
      'get_symbol:small',
      'get_symbol:large',
      'get_outline:auth',
      'get_change_impact:default',
      'get_change_impact:compact',
      'search:default',
      'search:minimal',
      'search:toon',
      'get_untested_symbols',
      'get_dead_code',
      'budget-auto:get_untested_symbols',
      'budget-auto:get_dead_code',
      'budget-auto:get_change_impact',
      'budget-auto:find_usages',
    ]) {
      expect(ids.has(required), `missing tool arm ${required}`).toBe(true);
    }
    for (const arm of results.tools) {
      if (arm.status !== 'ok') continue;
      expect(arm.tokens).toBeGreaterThan(0);
      expect(arm.chars).toBeGreaterThan(0);
      if (arm.rawBaseline) {
        expect(arm.rawBaseline.files.length).toBeGreaterThan(0);
        expect(arm.rawBaseline.tokens).toBeGreaterThan(0);
        expect(arm.breakEven).toEqual(computeBreakEven(arm.tokens, arm.rawBaseline.tokens));
      }
    }
    // Response-budget auto must trim and reduce tokens vs the same tool off.
    for (const auto of results.tools.filter((arm) => arm.id.startsWith('budget-auto:'))) {
      expect(auto.trimmed, `${auto.id} not trimmed`).toBe(true);
      const off = results.tools.find(
        (arm) =>
          arm.tool === auto.tool &&
          !arm.id.startsWith('budget-auto:') &&
          arm.status === 'ok' &&
          (arm.id === auto.tool || arm.id === `${auto.tool}:default`),
      );
      expect(off, `no off arm for ${auto.id}`).toBeDefined();
      expect(auto.tokens).toBeLessThan(off!.tokens);
    }
  });

  it('derives the raw-read comparison from the measured pack arm', () => {
    const packArm = results.tools.find((arm) => arm.id === 'get_task_context:pack');
    expect(packArm).toBeDefined();
    expect(results.rawReads.packTokens).toBe(packArm!.tokens);
    expect(results.rawReads.rawAllSource.files).toBe(
      results.fixtures.find((f) => f.id === 'sample-repo')!.sourceFiles,
    );
    expect(results.rawReads.rawTaskFiles.files).toHaveLength(5);
    expect(results.rawReads.savedVsAllSourcePct).toBe(
      Math.round(
        ((results.rawReads.rawAllSource.tokens - results.rawReads.packTokens) /
          results.rawReads.rawAllSource.tokens) *
          100 *
          100,
      ) / 100,
    );
  });

  it('enforces response-budget auto reduction when thresholds require it', () => {
    expect(thresholds.requireAutoBudgetReducesTokens).toBe(true);
    const grew = JSON.parse(JSON.stringify(results)) as PackBenchResult;
    grew.tools.find((arm) => arm.id === 'budget-auto:find_usages')!.tokens = 999_999;
    expect(validateThresholds(grew, thresholds).join('\n')).toContain('budget-auto:find_usages');

    const untrimmed = JSON.parse(JSON.stringify(results)) as PackBenchResult;
    untrimmed.tools.find((arm) => arm.id === 'budget-auto:find_usages')!.trimmed = false;
    expect(validateThresholds(untrimmed, thresholds).join('\n')).toContain('did not trim');
  });
});

describe('pack decomposition math', () => {
  it('splits total tokens into raw content, escaping, metadata, envelope and allowedPaths', () => {
    const pack = syntheticPack();
    const normalized = normalizePackDeep(pack, pack.root);
    const d = decomposePack(normalized);
    expect(d.boundaryTokens).toBe(0);
    expect(
      d.rawContentTokens +
        d.jsonEscapingTokens +
        d.perFileMetadataTokens +
        d.envelopeTokens +
        d.allowedPathsTokens,
    ).toBe(d.totalTokens);
    expect(d.rawContentTokens).toBeGreaterThan(0);
    // The quoted/escaped content in src/util.ts must cost more than its raw text.
    expect(d.jsonEscapingTokens).toBeGreaterThan(0);
    expect(d.allowedPathsTokens).toBeGreaterThan(0);
    expect(d.sub.checksTokens).toBeGreaterThan(0);
    expect(d.sub.patchContractTokens).toBeGreaterThan(0);
    expect(d.sub.taskEchoTokens).toBeGreaterThan(0);
    expect(d.sub.sha256Tokens).toBeGreaterThan(0);
    const shares =
      d.sharesPct.rawContent +
      d.sharesPct.jsonEscaping +
      d.sharesPct.perFileMetadata +
      d.sharesPct.envelope +
      d.sharesPct.allowedPaths;
    expect(Math.abs(shares - 100)).toBeLessThanOrEqual(0.1);
  });

  it('normalizes root, packId, duplicate warnings and full-precision scores', () => {
    const pack = syntheticPack();
    const normalized = normalizePackDeep(
      { ...pack, _duplicate_warning: 'Duplicate query' } as PackObject,
      pack.root,
    );
    expect(normalized.root).toBe(ROOT_PLACEHOLDER);
    expect(normalized.packId).toBe(PACK_ID_PLACEHOLDER);
    expect('_duplicate_warning' in normalized).toBe(false);

    const text =
      '{"root":"/tmp/trace-pack-bench-xyz/repo","packId":"0123456789abcdef","score":0.6680921320630412,"other":0.6680921199681338}';
    const normalizedText = normalizeResponseText(text, pack.root);
    expect(normalizedText).toContain('"root":"<ROOT>"');
    expect(normalizedText).toContain(`"packId":"${PACK_ID_PLACEHOLDER}"`);
    expect(normalizedText).toContain('"score":0.67');
    // Only `score` floats are volatile; other numbers stay verbatim.
    expect(normalizedText).toContain('"other":0.6680921199681338');
  });

  it('keeps the golden hash stable across normalizations of the same pack', () => {
    const pack = syntheticPack();
    const a = normalizePackDeep({ ...pack, _duplicate_warning: 'x' } as PackObject, pack.root);
    const b = normalizePackDeep(pack, pack.root);
    expect(packGoldenHash(a)).toBe(packGoldenHash(b));
    expect(packGoldenHash(a)).toMatch(/^[0-9a-f]{64}$/);
  });
});

describe('pack scoring and old/new shape tolerance', () => {
  const spec = PACK_TASKS[0]!;

  it('scores evidence inside full and truncated files separately', () => {
    // Build a pack that satisfies two of the first task's evidence needles in a
    // full src/token.ts and truncates a file before its evidence needle.
    const tokenContent = [
      'export function signToken(userId: string): string {',
      "  return 'tok_' + userId;",
      '}',
      'export function verifyToken(token: string): boolean {',
      "  return token.startsWith('tok_');",
      '}',
    ].join('\n');
    const pack = syntheticPack({
      files: [
        {
          path: 'src/token.ts',
          status: 'existing',
          sha256: 'a'.repeat(64),
          content: tokenContent,
          truncated: true,
        },
        {
          path: 'src/auth.ts',
          status: 'existing',
          sha256: 'b'.repeat(64),
          content: 'import { signToken, verifyToken } from "./token";\n',
        },
        {
          path: 'tests/auth.test.ts',
          status: 'existing',
          sha256: 'c'.repeat(64),
          content: 'it("round-trips a signed token", () => {});\n',
        },
      ],
    });
    const normalized = normalizePackDeep(pack, pack.root);
    const metrics = scoreTask(pack, spec, normalized, packGoldenHash(normalized), pack.packId);
    // 4 of 5 needles are present; the truncated file still contains two of its
    // own needles and is the only truncated file.
    expect(metrics.evidence.found).toBe(4);
    expect(metrics.evidence.total).toBe(5);
    expect(metrics.evidence.truncatedFound).toBe(2);
    expect(metrics.truncatedFileCount).toBe(1);
    expect(metrics.requiredFilesPresent).toBe(true);
  });

  it('uses rank fields when the new shape provides them and tolerates their absence', () => {
    const oldPack = syntheticPack();
    const oldMetrics = scoreTask(
      oldPack,
      spec,
      normalizePackDeep(oldPack, oldPack.root),
      packGoldenHash(normalizePackDeep(oldPack, oldPack.root)),
      oldPack.packId,
    );
    expect(oldMetrics.rankOrder.supported).toBe(false);
    expect(oldMetrics.rankOrder.emittedMatchesRank).toBeNull();
    expect(detectSchemaVariant(normalizePackDeep(oldPack, oldPack.root))).toBe('json-classic');

    // New shape: files emitted in rank order (not alphabetical) with optional
    // lines/outline fields. The bench must score rank order instead of failing.
    const newPack = syntheticPack({
      files: [
        {
          path: 'src/token.ts',
          status: 'existing',
          sha256: 'a'.repeat(64),
          content: 'export function signToken() {}\nexport function verifyToken() {}\n',
          rank: 1,
          lines: 12,
          outline: [{ name: 'signToken', line_start: 1, line_end: 1 }],
        },
        {
          path: 'src/auth.ts',
          status: 'existing',
          sha256: 'b'.repeat(64),
          content: 'class AuthService {}\n',
          rank: 2,
          lines: 8,
        },
      ],
      rankedOrder: ['src/token.ts', 'src/auth.ts'],
    });
    const newNormalized = normalizePackDeep(newPack, newPack.root);
    const variant = detectSchemaVariant(newNormalized);
    expect(variant).toContain('file-rank');
    expect(variant).toContain('file-lines');
    expect(variant).toContain('file-outline');
    expect(variant).toContain('ranked-order');
    const newMetrics = scoreTask(
      newPack,
      spec,
      newNormalized,
      packGoldenHash(newNormalized),
      newPack.packId,
    );
    expect(newMetrics.rankOrder.supported).toBe(true);
    expect(newMetrics.rankOrder.emittedMatchesRank).toBe(true);
    expect(newMetrics.rankOrder.mrrSource).toBe('rank-field');
  });
});

describe('tool coverage helpers', () => {
  it('collects fixture-relative files from file keys and symbol ids', () => {
    const known = new Set(['src/token.ts', 'src/auth.ts', 'tests/auth.test.ts']);
    const files = collectReferencedFiles(
      {
        items: [
          { symbol_id: 'src/token.ts::signToken#function', file: 'src/token.ts' },
          { file_path: 'src/auth.ts' },
          { path: 'tests/auth.test.ts' },
          { file: 'README.md' },
        ],
      },
      known,
    );
    expect(files).toEqual(['src/auth.ts', 'src/token.ts', 'tests/auth.test.ts']);
  });

  it('computes break-even and overhead share with documented formulas', () => {
    expect(computeBreakEven(100, 250)).toEqual({ ratio: 2.5, savedPct: 60 });
    expect(computeBreakEven(0, 250)).toBeNull();
    expect(computeBreakEven(100, 0)).toBeNull();
    expect(computeOverheadSharePct(200, 150)).toBe(25);
    expect(computeOverheadSharePct(200, null)).toBeNull();
  });
});
