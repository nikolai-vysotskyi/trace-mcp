/**
 * Shared definitions and pure helpers for the deterministic pack-vs-raw-reads
 * benchmark.
 *
 * The fixture and both token estimators are repo-owned: the fixture is the
 * committed token-economy sample repo, and the estimators live in
 * `src/utils/token-counter.ts` (`estimateTokens`, the chars/4 × 1.15 heuristic
 * the task-pack producer itself uses, and `estimateTokensAccurate`, the
 * calibrated estimator). Nothing here calls a model.
 */
import { readdirSync, readFileSync } from 'node:fs';
import { extname, join } from 'node:path';
import { estimateTokens, estimateTokensAccurate } from '../../src/utils/token-counter.js';

export const FIXTURE_REL = 'benchmarks/token-economy/fixtures/sample-repo';
export const TASK = 'change token signing behavior';
export const PACK_TOKEN_BUDGET = 16000;

/** Direct definition, callers, immediate helper and test for the task. */
export const RAW_TASK_FILES = [
  'src/api/routes.ts',
  'src/auth.ts',
  'src/token.ts',
  'src/utils/format.ts',
  'tests/auth.test.ts',
];

/** Files the pack must keep for this task (checked as a coverage invariant). */
export const PACK_REQUIRED_FILES = [
  'src/api/routes.ts',
  'src/auth.ts',
  'src/token.ts',
  'tests/auth.test.ts',
];

/** Source extensions read by a plain file-reading agent. */
export const SOURCE_EXTENSIONS = new Set(['.ts', '.tsx', '.js', '.php']);

export interface ReadMeasurement {
  files: string[];
  fileCount: number;
  chars: number;
  bytes: number;
  estimateTokens: number;
  estimateTokensAccurate: number;
}

export interface PackFileSummary {
  path: string;
  status: string;
  truncated: boolean;
  contentChars: number;
}

export interface PackMeasurement {
  fileCount: number;
  fullFileCount: number;
  truncatedFileCount: number;
  files: PackFileSummary[];
  responseChars: number;
  responseBytes: number;
  estimateTokens: number;
  estimateTokensAccurate: number;
  reportedEstimatedTokens: number;
  tokenBudget: number;
  mode: string;
  checkCount: number;
}

export interface Ratio {
  /** (baseline - alternative) / baseline × 100; positive means fewer tokens. */
  savedPct: number;
  /** baseline / alternative. */
  ratio: number;
}

export interface PackEfficiencyResult {
  schema: 'pack-efficiency-bench/v1';
  measuredAt: string;
  fixture: string;
  fixtureSourceFiles: number;
  task: string;
  tool: 'get_task_context';
  mode: 'pack';
  tokenBudget: number;
  estimator: {
    source: string;
    primary: 'estimateTokens';
    secondary: 'estimateTokensAccurate';
  };
  normalization: string;
  pack: PackMeasurement;
  rawTaskReads: ReadMeasurement;
  rawSourceReads: ReadMeasurement;
  ratios: {
    estimateTokens: {
      packVsRawSource: Ratio;
      packVsRawTask: Ratio;
    };
    estimateTokensAccurate: {
      packVsRawSource: Ratio;
      packVsRawTask: Ratio;
    };
  };
  checks: {
    packWithinBudget: boolean;
    packContainsRequiredFiles: boolean;
    packIsUnderstandMode: boolean;
    packSmallerThanRawSource: boolean;
  };
}

function walkRelative(dir: string, prefix = ''): string[] {
  const entries = readdirSync(dir, { withFileTypes: true });
  const files: string[] = [];
  for (const entry of entries) {
    if (entry.name.startsWith('.')) continue;
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      files.push(...walkRelative(join(dir, entry.name), rel));
    } else {
      files.push(rel);
    }
  }
  return files.sort();
}

export function collectSourceFiles(root: string): string[] {
  return walkRelative(root).filter((rel) => SOURCE_EXTENSIONS.has(extname(rel)));
}

export function measureFileSet(root: string, relPaths: string[]): ReadMeasurement {
  let chars = 0;
  let bytes = 0;
  let tokens = 0;
  let accurate = 0;
  for (const rel of relPaths) {
    const text = readFileSync(join(root, ...rel.split('/')), 'utf8');
    chars += text.length;
    bytes += Buffer.byteLength(text, 'utf8');
    tokens += estimateTokens(text);
    accurate += estimateTokensAccurate(text);
  }
  return {
    files: [...relPaths],
    fileCount: relPaths.length,
    chars,
    bytes,
    estimateTokens: tokens,
    estimateTokensAccurate: accurate,
  };
}

/**
 * Replace machine-dependent values with fixed-length placeholders so token
 * counts are identical on every checkout and in every temp directory.
 */
export function normalizePackText(text: string, root: string): string {
  return text
    .split(root)
    .join('<ROOT>')
    .replace(/"packId":"[0-9a-f]{16}"/g, '"packId":"0000000000000000"');
}

export function computeRatio(baseline: number, alternative: number): Ratio {
  return {
    savedPct: round2(((baseline - alternative) / baseline) * 100),
    ratio: round2(baseline / alternative),
  };
}

export function round2(value: number): number {
  return Math.round(value * 100) / 100;
}

export function renderMarkdown(result: PackEfficiencyResult): string {
  const row = (label: string, tokens: number, accurate: number, chars: number, files: number) =>
    `| ${label} | ${files} | ${chars.toLocaleString('en-US')} | ${tokens.toLocaleString('en-US')} | ${accurate.toLocaleString('en-US')} |`;
  const lines = [
    `Task: \`${result.task}\` (get_task_context mode:\`${result.mode}\`, budget ${result.tokenBudget})`,
    '',
    '| arm | files | chars | estimateTokens | estimateTokensAccurate |',
    '| --- | ---: | ---: | ---: | ---: |',
    row(
      'get_task_context pack (response JSON)',
      result.pack.estimateTokens,
      result.pack.estimateTokensAccurate,
      result.pack.responseChars,
      result.pack.fileCount,
    ),
    row(
      'raw reads: task files (full)',
      result.rawTaskReads.estimateTokens,
      result.rawTaskReads.estimateTokensAccurate,
      result.rawTaskReads.chars,
      result.rawTaskReads.fileCount,
    ),
    row(
      'raw reads: all fixture source (full)',
      result.rawSourceReads.estimateTokens,
      result.rawSourceReads.estimateTokensAccurate,
      result.rawSourceReads.chars,
      result.rawSourceReads.fileCount,
    ),
    '',
    `Pack vs all source reads: **${result.ratios.estimateTokens.packVsRawSource.savedPct}% fewer** (${result.ratios.estimateTokens.packVsRawSource.ratio}×) with estimateTokens, ` +
      `**${result.ratios.estimateTokensAccurate.packVsRawSource.savedPct}%** with estimateTokensAccurate.`,
    `Pack vs task files: **${result.ratios.estimateTokens.packVsRawTask.savedPct}%** (estimateTokens) / ` +
      `**${result.ratios.estimateTokensAccurate.packVsRawTask.savedPct}%** (accurate); negative means the pack costs more.`,
  ];
  return lines.join('\n');
}

export function validateInvariants(result: PackEfficiencyResult): string[] {
  const errors: string[] = [];
  if (result.schema !== 'pack-efficiency-bench/v1') errors.push('unexpected schema');
  if (result.tokenBudget !== PACK_TOKEN_BUDGET) errors.push('unexpected token budget');
  if (result.pack.mode !== 'understand') errors.push(`unexpected pack mode ${result.pack.mode}`);
  if (result.pack.fileCount === 0) errors.push('pack has no files');
  if (result.pack.fileCount > 20) errors.push('pack exceeds 20-file cap');
  if (result.pack.reportedEstimatedTokens > result.tokenBudget)
    errors.push('pack reported tokens exceed budget');
  if (result.pack.estimateTokens > result.tokenBudget)
    errors.push('normalized pack tokens exceed budget');
  if (!result.checks.packWithinBudget) errors.push('packWithinBudget check false');
  const packPaths = new Set(result.pack.files.map((file) => file.path));
  for (const required of PACK_REQUIRED_FILES) {
    if (!packPaths.has(required)) errors.push(`pack missing required file ${required}`);
  }
  if (!result.checks.packContainsRequiredFiles)
    errors.push('packContainsRequiredFiles check false');
  if (!result.checks.packIsUnderstandMode) errors.push('packIsUnderstandMode check false');
  if (!result.checks.packSmallerThanRawSource) errors.push('packSmallerThanRawSource check false');
  if (result.rawTaskReads.fileCount !== RAW_TASK_FILES.length)
    errors.push('raw task read set changed');
  if (result.rawSourceReads.fileCount !== result.fixtureSourceFiles)
    errors.push('raw source read count does not match fixture file count');
  if (result.pack.files.some((file) => file.path.includes('\\')))
    errors.push('pack file paths must use forward slashes');
  for (const [name, baseline, alternative] of [
    ['estimateTokens/source', result.rawSourceReads.estimateTokens, result.pack.estimateTokens],
    ['estimateTokens/task', result.rawTaskReads.estimateTokens, result.pack.estimateTokens],
    [
      'estimateTokensAccurate/source',
      result.rawSourceReads.estimateTokensAccurate,
      result.pack.estimateTokensAccurate,
    ],
    [
      'estimateTokensAccurate/task',
      result.rawTaskReads.estimateTokensAccurate,
      result.pack.estimateTokensAccurate,
    ],
  ] as const) {
    const computed = computeRatio(baseline, alternative).savedPct;
    const key = name.split('/')[0] as 'estimateTokens' | 'estimateTokensAccurate';
    const target = name.endsWith('/source')
      ? result.ratios[key].packVsRawSource
      : result.ratios[key].packVsRawTask;
    if (target.savedPct !== computed) errors.push(`${name} savedPct is inconsistent`);
  }
  return errors;
}
