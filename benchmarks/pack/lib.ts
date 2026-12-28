/**
 * Pure helpers for the offline deterministic pack benchmark.
 *
 * Everything here is LLM-free: token counts use `gpt-tokenizer` o200k_base
 * (the same tokenizer as the token-economy/response-token benchmarks), pack
 * decomposition is computed from the returned JSON object by exact marginal
 * measurement (components sum to the measured total), and task scoring only
 * compares the pack against frozen labels in `tasks.ts`.
 *
 * All measured text is normalized first: the temp fixture root becomes
 * `<ROOT>` and the 16-hex packId becomes `0000000000000000`. That keeps golden
 * hashes and token counts identical across machines and temp directories.
 */
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { extname, join } from 'node:path';
import { countTokens, TOKENIZER_ID } from '../token-economy/lib/tokenize.js';
import type { FixtureId, PackTaskSpec, TaskLanguage } from './tasks.js';

export { TOKENIZER_ID };
export const PACK_SCHEMA = 'pack-bench/v1';
export const THRESHOLDS_SCHEMA = 'pack-bench-thresholds/v1';
export const PACK_ID_PLACEHOLDER = '0000000000000000';
export const ROOT_PLACEHOLDER = '<ROOT>';

export interface PackFileEntry {
  path: string;
  status: string;
  content: string;
  truncated?: boolean;
  sha256?: string;
  /** Newer shapes (worker 172) may expose rank, line counts and outlines. */
  rank?: number;
  lines?: number;
  outline?: unknown;
  [key: string]: unknown;
}

export interface PackObject {
  packId: string;
  task: string;
  mode: string;
  root: string;
  base: string | null;
  files: PackFileEntry[];
  checks?: unknown[];
  maxAttempts?: number;
  patchContract?: Record<string, string>;
  tokenBudget: number;
  estimatedTokens: number;
  allowedPaths?: string[];
  attempts?: number;
  [key: string]: unknown;
}

export interface PackDecomposition {
  totalTokens: number;
  rawContentTokens: number;
  jsonEscapingTokens: number;
  perFileMetadataTokens: number;
  envelopeTokens: number;
  allowedPathsTokens: number;
  boundaryTokens: number;
  sub: {
    checksTokens: number;
    patchContractTokens: number;
    taskEchoTokens: number;
    sha256Tokens: number;
  };
  sharesPct: {
    rawContent: number;
    jsonEscaping: number;
    perFileMetadata: number;
    envelope: number;
    allowedPaths: number;
  };
}

export interface PackFileSummary {
  path: string;
  status: string;
  truncated: boolean;
  contentChars: number;
  rank: number | null;
  lines: number | null;
  hasOutline: boolean;
}

export interface BudgetMetrics {
  budget: number;
  reportedEstimatedTokens: number;
  exactTokens: number;
  unusedReportedTokens: number;
  unusedExactTokens: number;
  unusedPctExact: number;
  usedPctExact: number;
  withinBudgetReported: boolean;
  withinBudgetExact: boolean;
  overBudgetExactTokens: number;
  overBudgetExactPct: number;
}

export interface EvidenceScore {
  total: number;
  found: number;
  recall: number | null;
  truncatedTotal: number;
  truncatedFound: number;
  truncatedRecall: number | null;
  missing: Array<{ file: string; needle: string; reason: 'file-not-emitted' | 'truncated' }>;
}

export interface TaskMetrics {
  fileCount: number;
  fullFileCount: number;
  truncatedFileCount: number;
  truncatedSharePct: number;
  requiredFilesPresent: boolean;
  missingRequired: string[];
  expectedFilesEmitted: number;
  fileRecall: number | null;
  filePrecision: number | null;
  mrr: number | null;
  evidence: EvidenceScore;
  rankOrder: {
    supported: boolean;
    emittedMatchesRank: boolean | null;
    emittedAlphabetical: boolean;
    mrrSource: 'rank-field' | 'emitted-order';
  };
  deterministic: {
    repeatedHashMatches: boolean;
    packIdStable: boolean;
  };
  goldenHash: string;
  schemaVariant: string;
}

export interface ArmMeasurement {
  kind: 'context' | 'context-markdown' | 'pack-markdown';
  tokens: number;
  chars: number;
  bytes: number;
  ok: boolean;
  format: string;
  supported: boolean;
  note?: string;
}

export interface PackTaskResult {
  id: string;
  fixture: FixtureId;
  task: string;
  category: string;
  language: TaskLanguage;
  hint: string;
  tokenBudget: number;
  budgetBound: boolean;
  expectedPackMode: string;
  actualMode: string;
  packEstimatedTokens: number;
  responseChars: number;
  responseBytes: number;
  files: PackFileSummary[];
  decomposition: PackDecomposition;
  budget: BudgetMetrics;
  metrics: TaskMetrics;
  schemaVariant: string;
  arms: {
    context: ArmMeasurement;
    contextMarkdown: ArmMeasurement;
    packMarkdown: ArmMeasurement;
  };
}

export interface ToolArmResult {
  id: string;
  tool: string;
  label: string;
  args: Record<string, unknown>;
  status: 'ok' | 'error' | 'unsupported';
  tokens: number;
  chars: number;
  bytes: number;
  contentTokens: number | null;
  overheadSharePct: number | null;
  rawBaseline: { files: string[]; tokens: number } | null;
  breakEven: { ratio: number; savedPct: number } | null;
  trimmed: boolean;
  note?: string;
}

export interface RawReadComparison {
  task: string;
  budget: number;
  packTokens: number;
  rawTaskFiles: { files: string[]; tokens: number };
  rawAllSource: { files: number; tokens: number };
  savedVsTaskPct: number | null;
  savedVsAllSourcePct: number | null;
}

export interface PackBenchResult {
  schema: typeof PACK_SCHEMA;
  measuredAt: string;
  tokenizer: string;
  normalization: string;
  fixtures: Array<{
    id: FixtureId;
    relDir: string;
    files: number;
    sourceFiles: number;
    sourceTokens: number;
  }>;
  rustParity: {
    available: boolean;
    match: boolean | null;
    tsHash: string | null;
    rustHash: string | null;
    note: string;
  };
  tasks: PackTaskResult[];
  tools: ToolArmResult[];
  rawReads: RawReadComparison;
  summary: {
    taskCount: number;
    fixtureCount: number;
    budgetBoundTasks: number;
    maxBudgetBoundUnusedPct: number;
    maxExactOverBudgetTokens: number;
    maxExactOverBudgetPct: number;
    truncatedTaskCount: number;
    truncatedFileCount: number;
    evidenceTotal: number;
    evidenceFound: number;
    evidenceRecall: number | null;
    truncatedEvidenceTotal: number;
    truncatedEvidenceFound: number;
    truncatedEvidenceRecall: number | null;
    rankOrderSupported: boolean;
    schemaVariants: string[];
    packMarkdownSupported: boolean;
  };
}

export interface PackThresholds {
  schema: typeof THRESHOLDS_SCHEMA;
  budgetBoundMaxUnusedPct: number;
  maxExactOverBudgetTokens: number;
  missingRequiredFilesMax: number;
  evidenceRecallMin: number | null;
  truncatedEvidenceRecallMin: number | null;
  requireDeterministic: boolean;
  requirePackIdStable: boolean;
  requireRankOrderWhenSupported: boolean;
  requireRustParity: boolean;
  requireAutoBudgetReducesTokens: boolean;
  maxExactOverBudgetPct: number;
  toolBreakEvenMinRatio: number | null;
  toolOverheadShareMaxPct: number | null;
  /** Accepted regressions, matched as exact messages so any change still fails. */
  knownFailures?: string[];
}

// ── filesystem helpers ─────────────────────────────────────────────────────

export function walkRelative(dir: string, prefix = ''): string[] {
  const entries = readdirSync(dir, { withFileTypes: true });
  const files: string[] = [];
  for (const entry of entries) {
    if (entry.name.startsWith('.')) continue;
    const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
    if (entry.isDirectory()) files.push(...walkRelative(join(dir, entry.name), rel));
    else files.push(rel);
  }
  return files.sort();
}

export function collectSourceFiles(root: string, extensions: string[]): string[] {
  const set = new Set(extensions);
  return walkRelative(root).filter((rel) => set.has(extname(rel)));
}

export function measureRawFiles(
  root: string,
  relPaths: string[],
): { files: string[]; tokens: number; chars: number } {
  let tokens = 0;
  let chars = 0;
  for (const rel of relPaths) {
    const text = readFileSync(join(root, ...rel.split('/')), 'utf8');
    tokens += countTokens(text);
    chars += text.length;
  }
  return { files: [...relPaths], tokens, chars };
}

// ── normalization / hashing ────────────────────────────────────────────────

export function normalizeResponseText(text: string, root: string): string {
  const posixRoot = root.replaceAll('\\', '/');
  return (
    text
      .split(root)
      .join(ROOT_PLACEHOLDER)
      .split(posixRoot)
      .join(ROOT_PLACEHOLDER)
      .replace(/"packId"\s*:\s*"[0-9a-f]{16}"/g, `"packId":"${PACK_ID_PLACEHOLDER}"`)
      .replace(/"packId\\":\\"[0-9a-f]{16}\\"/g, `"packId\\":\\"${PACK_ID_PLACEHOLDER}\\"`)
      // verify_patch returns an absolute verify-log path under its isolated
      // data dir; normalize it so token counts do not depend on the temp dir.
      .replace(/("logRef"\s*:\s*)"[^"]*"/g, '$1"<LOG_REF>"')
      // `get_task_context` mode:"context" returns full-precision BM25/vector
      // float scores that vary in the last digits between runs. Round them to
      // 2 decimals so context-arm token counts are reproducible; documented in
      // the README. Pack JSON has integer/no scores and is unaffected.
      .replace(
        /("score"\s*:\s*)(-?\d+\.\d+)/g,
        (_match, prefix: string, value: string) => `${prefix}${Number(value).toFixed(2)}`,
      )
  );
}

export function normalizePackDeep(pack: PackObject, root: string): PackObject {
  const clone = JSON.parse(JSON.stringify(pack)) as PackObject;
  clone.root = ROOT_PLACEHOLDER;
  clone.packId = PACK_ID_PLACEHOLDER;
  // The server dedupe layer annotates a repeated identical query with
  // `_duplicate_warning`; that is session noise, not pack content.
  delete clone._duplicate_warning;
  // Guard against any other absolute root mention leaking in.
  const json = JSON.stringify(clone)
    .split(root)
    .join(ROOT_PLACEHOLDER)
    .split(root.replaceAll('\\', '/'))
    .join(ROOT_PLACEHOLDER);
  return JSON.parse(json) as PackObject;
}

export function packGoldenHash(normalized: PackObject): string {
  return createHash('sha256').update(JSON.stringify(normalized), 'utf8').digest('hex');
}

/** Detect optional fields from newer pack shapes without depending on them. */
export function detectSchemaVariant(pack: PackObject): string {
  const features: string[] = [];
  if (pack.files.some((file) => typeof file.rank === 'number')) features.push('file-rank');
  if (pack.files.some((file) => typeof file.lines === 'number')) features.push('file-lines');
  if (pack.files.some((file) => file.outline !== undefined)) features.push('file-outline');
  if (Array.isArray(pack.rankedOrder)) features.push('ranked-order');
  if (typeof pack.format === 'string') features.push(`format:${pack.format}`);
  return features.length > 0 ? `json+${features.join('+')}` : 'json-classic';
}

// ── exact o200k decomposition ──────────────────────────────────────────────

function tokJson(value: unknown): number {
  return countTokens(JSON.stringify(value));
}

function withoutKey<T extends Record<string, unknown>>(
  obj: T,
  key: string,
): Record<string, unknown> {
  const clone: Record<string, unknown> = { ...obj };
  delete clone[key];
  return clone;
}

function sharePct(part: number, total: number): number {
  return total === 0 ? 0 : round2((part / total) * 100);
}

/**
 * Split the pack's measured JSON tokens into raw content, JSON escaping, per-file
 * metadata, envelope and the duplicated `allowedPaths` array.
 *
 * Method (exact, not an estimate): start from the total token count of the
 * normalized pack JSON and take marginal differences when each part is removed
 * or emptied. `rawContent` is the sum of unescaped file contents; the rest of
 * the content marginal is escaping/quotes; file metadata is `filesTotal -
 * contentMarginal`. The components therefore sum to `totalTokens` exactly.
 */
export function decomposePack(pack: PackObject): PackDecomposition {
  const total = tokJson(pack);
  const withoutFiles = tokJson(withoutKey(pack, 'files'));
  const filesTotal = total - withoutFiles;
  const allowedPathsTokens = Math.max(0, total - tokJson(withoutKey(pack, 'allowedPaths')));

  const emptied: PackObject = {
    ...pack,
    files: pack.files.map((file) => ({ ...file, content: '' })),
  };
  const contentMarginal = Math.max(0, total - tokJson(emptied));
  const rawContentTokens = pack.files.reduce(
    (sum, file) => sum + countTokens(file.content ?? ''),
    0,
  );
  const jsonEscapingTokens = Math.max(0, contentMarginal - rawContentTokens);
  const perFileMetadataTokens = Math.max(0, filesTotal - contentMarginal);
  const envelopeTokens = Math.max(0, total - filesTotal - allowedPathsTokens);
  const accounted =
    rawContentTokens +
    jsonEscapingTokens +
    perFileMetadataTokens +
    envelopeTokens +
    allowedPathsTokens;
  const boundaryTokens = total - accounted;

  const marginal = (key: string): number =>
    key in pack ? Math.max(0, total - tokJson(withoutKey(pack, key))) : 0;
  const sha256Tokens = pack.files.reduce((sum, file) => {
    if (typeof file.sha256 !== 'string') return sum;
    return sum + countTokens(JSON.stringify(file.sha256));
  }, 0);

  return {
    totalTokens: total,
    rawContentTokens,
    jsonEscapingTokens,
    perFileMetadataTokens,
    envelopeTokens,
    allowedPathsTokens,
    boundaryTokens,
    sub: {
      checksTokens: marginal('checks'),
      patchContractTokens: marginal('patchContract'),
      taskEchoTokens: marginal('task'),
      sha256Tokens,
    },
    sharesPct: {
      rawContent: sharePct(rawContentTokens, total),
      jsonEscaping: sharePct(jsonEscapingTokens, total),
      perFileMetadata: sharePct(perFileMetadataTokens, total),
      envelope: sharePct(envelopeTokens, total),
      allowedPaths: sharePct(allowedPathsTokens, total),
    },
  };
}

export function computeBudgetMetrics(
  pack: PackObject,
  budget: number,
  exactTokens: number,
): BudgetMetrics {
  const reported = pack.estimatedTokens;
  return {
    budget,
    reportedEstimatedTokens: reported,
    exactTokens,
    unusedReportedTokens: budget - reported,
    unusedExactTokens: budget - exactTokens,
    unusedPctExact: sharePct(budget - exactTokens, budget),
    usedPctExact: sharePct(exactTokens, budget),
    withinBudgetReported: reported <= budget,
    withinBudgetExact: exactTokens <= budget,
    overBudgetExactTokens: Math.max(0, exactTokens - budget),
    overBudgetExactPct: sharePct(Math.max(0, exactTokens - budget), budget),
  };
}

// ── task scoring ───────────────────────────────────────────────────────────

export function summarizePackFiles(pack: PackObject): PackFileSummary[] {
  return pack.files.map((file) => ({
    path: file.path.replaceAll('\\', '/'),
    status: file.status,
    truncated: file.truncated === true,
    contentChars: (file.content ?? '').length,
    rank: typeof file.rank === 'number' ? file.rank : null,
    lines: typeof file.lines === 'number' ? file.lines : null,
    hasOutline: file.outline !== undefined,
  }));
}

export function scoreEvidence(pack: PackObject, task: PackTaskSpec): EvidenceScore {
  const byPath = new Map(pack.files.map((file) => [file.path.replaceAll('\\', '/'), file]));
  let total = 0;
  let found = 0;
  let truncatedTotal = 0;
  let truncatedFound = 0;
  const missing: EvidenceScore['missing'] = [];
  for (const spec of task.evidence) {
    total += 1;
    const file = byPath.get(spec.file);
    if (!file) {
      missing.push({ file: spec.file, needle: spec.needle, reason: 'file-not-emitted' });
      continue;
    }
    const hit = (file.content ?? '').includes(spec.needle);
    if (file.truncated === true) {
      truncatedTotal += 1;
      if (hit) truncatedFound += 1;
    }
    if (hit) {
      found += 1;
    } else {
      missing.push({
        file: spec.file,
        needle: spec.needle,
        reason: file.truncated === true ? 'truncated' : 'file-not-emitted',
      });
    }
  }
  return {
    total,
    found,
    recall: total === 0 ? null : round4(found / total),
    truncatedTotal,
    truncatedFound,
    truncatedRecall: truncatedTotal === 0 ? null : round4(truncatedFound / truncatedTotal),
    missing,
  };
}

export function scoreTask(
  pack: PackObject,
  task: PackTaskSpec,
  normalizedPack: PackObject,
  repeatedHash: string,
  firstPackId: string,
): TaskMetrics {
  const emitted = pack.files.map((file) => file.path.replaceAll('\\', '/'));
  const emittedSet = new Set(emitted);
  const missingRequired = task.requiredFiles.filter((path) => !emittedSet.has(path));
  const expectedSet = new Set(task.expectedFiles);
  const matchedExpected = emitted.filter((path) => expectedSet.has(path));
  const ranksSupported = pack.files.every((file) => typeof file.rank === 'number');
  const firstExpectedIndex = emitted.findIndex((path) => expectedSet.has(path));

  // Rank order: use explicit rank fields when the new shape provides them;
  // otherwise the best available proxy is emission order.
  let mrr: number | null = null;
  let emittedMatchesRank: boolean | null = null;
  if (firstExpectedIndex >= 0) mrr = round4(1 / (firstExpectedIndex + 1));
  if (ranksSupported) {
    const ranked = [...pack.files].sort((a, b) => (a.rank as number) - (b.rank as number));
    emittedMatchesRank = ranked.every((file, index) => file.path === pack.files[index]?.path);
    const firstByRank = ranked.findIndex((file) =>
      expectedSet.has(file.path.replaceAll('\\', '/')),
    );
    if (firstByRank >= 0) mrr = round4(1 / (firstByRank + 1));
  }
  const sortedAlphabetical = [...emitted].sort((a, b) => a.localeCompare(b, 'en'));
  const emittedAlphabetical = emitted.every((path, index) => path === sortedAlphabetical[index]);

  const goldenHash = packGoldenHash(normalizedPack);
  return {
    fileCount: pack.files.length,
    fullFileCount: pack.files.filter((file) => file.truncated !== true).length,
    truncatedFileCount: pack.files.filter((file) => file.truncated === true).length,
    truncatedSharePct: sharePct(
      pack.files.filter((file) => file.truncated === true).length,
      pack.files.length,
    ),
    requiredFilesPresent: missingRequired.length === 0,
    missingRequired,
    expectedFilesEmitted: matchedExpected.length,
    fileRecall:
      task.expectedFiles.length === 0
        ? null
        : round4(matchedExpected.length / task.expectedFiles.length),
    filePrecision: emitted.length === 0 ? null : round4(matchedExpected.length / emitted.length),
    mrr,
    evidence: scoreEvidence(pack, task),
    rankOrder: {
      supported: ranksSupported,
      emittedMatchesRank,
      emittedAlphabetical,
      mrrSource: ranksSupported ? 'rank-field' : 'emitted-order',
    },
    deterministic: {
      repeatedHashMatches: goldenHash === repeatedHash,
      packIdStable: pack.packId === firstPackId,
    },
    goldenHash,
    schemaVariant: detectSchemaVariant(normalizedPack),
  };
}

// ── tool coverage / break-even helpers ─────────────────────────────────────

const FILE_KEYS = ['file', 'file_path', 'filePath', 'path'];

/**
 * Pull fixture-relative paths referenced by a tool response so the break-even
 * baseline is measured against the exact files a raw-reading agent would need
 * to open — not a hand-written constant.
 */
export function collectReferencedFiles(value: unknown, knownFiles: Set<string>): string[] {
  const found = new Set<string>();
  const visit = (node: unknown): void => {
    if (typeof node === 'string') {
      if (knownFiles.has(node)) found.add(node);
      const sep = node.indexOf('::');
      if (sep > 0) {
        const prefix = node.slice(0, sep);
        if (knownFiles.has(prefix)) found.add(prefix);
      }
      return;
    }
    if (Array.isArray(node)) {
      for (const item of node) visit(item);
      return;
    }
    if (node && typeof node === 'object') {
      for (const [key, child] of Object.entries(node as Record<string, unknown>)) {
        if (FILE_KEYS.includes(key) && typeof child === 'string' && knownFiles.has(child)) {
          found.add(child);
        }
        visit(child);
      }
    }
  };
  visit(value);
  return [...found].sort();
}

export function computeBreakEven(
  toolTokens: number,
  rawTokens: number,
): { ratio: number; savedPct: number } | null {
  if (toolTokens <= 0 || rawTokens <= 0) return null;
  return {
    ratio: round2(rawTokens / toolTokens),
    savedPct: round2(((rawTokens - toolTokens) / rawTokens) * 100),
  };
}

export function computeOverheadSharePct(
  totalTokens: number,
  contentTokens: number | null,
): number | null {
  if (contentTokens === null || totalTokens <= 0) return null;
  return round2(((totalTokens - contentTokens) / totalTokens) * 100);
}

export function round2(value: number): number {
  return Math.round(value * 100) / 100;
}

export function round4(value: number): number {
  return Math.round(value * 10000) / 10000;
}

// ── invariants and thresholds ──────────────────────────────────────────────

export function validateInvariants(result: PackBenchResult): string[] {
  const errors: string[] = [];
  if (result.schema !== PACK_SCHEMA) errors.push(`unexpected schema ${String(result.schema)}`);
  if (result.tokenizer !== TOKENIZER_ID) errors.push(`unexpected tokenizer ${result.tokenizer}`);
  if (!Array.isArray(result.tasks) || result.tasks.length === 0) {
    errors.push('no task results');
    return errors;
  }
  const ids = new Set<string>();
  for (const task of result.tasks) {
    if (ids.has(task.id)) errors.push(`duplicate task id ${task.id}`);
    ids.add(task.id);
    const d = task.decomposition;
    const sum =
      d.rawContentTokens +
      d.jsonEscapingTokens +
      d.perFileMetadataTokens +
      d.envelopeTokens +
      d.allowedPathsTokens +
      d.boundaryTokens;
    if (sum !== d.totalTokens)
      errors.push(`${task.id}: decomposition sum ${sum} != total ${d.totalTokens}`);
    if (d.totalTokens !== task.budget.exactTokens)
      errors.push(`${task.id}: decomposition total != budget exactTokens`);
    if (!task.budget.withinBudgetReported)
      errors.push(
        `${task.id}: reportedEstimatedTokens ${task.budget.reportedEstimatedTokens} > budget ${task.budget.budget}`,
      );
    if (task.actualMode !== task.expectedPackMode)
      errors.push(
        `${task.id}: expected pack mode ${task.expectedPackMode}, got ${task.actualMode}`,
      );
    if (task.files.length === 0) errors.push(`${task.id}: pack has no files`);
    if (task.files.length > 20) errors.push(`${task.id}: pack exceeds 20-file cap`);
    for (const file of task.files) {
      if (file.path.includes('\\')) errors.push(`${task.id}: backslash in path ${file.path}`);
    }
    if (task.metrics.truncatedFileCount > task.metrics.fileCount)
      errors.push(`${task.id}: truncated count exceeds file count`);
    if (task.metrics.evidence.found > task.metrics.evidence.total)
      errors.push(`${task.id}: evidence found exceeds total`);
    if (task.arms.packMarkdown.supported) {
      if (task.arms.packMarkdown.tokens <= 0)
        errors.push(`${task.id}: supported pack-markdown arm has no tokens`);
    }
  }
  const tools = result.tools;
  const toolIds = new Set<string>();
  for (const arm of tools) {
    if (toolIds.has(arm.id)) errors.push(`duplicate tool arm id ${arm.id}`);
    toolIds.add(arm.id);
    if (arm.status === 'ok' && arm.tokens <= 0) errors.push(`${arm.id}: ok arm has no tokens`);
    if (arm.breakEven && arm.rawBaseline) {
      const expected = computeBreakEven(arm.tokens, arm.rawBaseline.tokens);
      if (
        !expected ||
        expected.ratio !== arm.breakEven.ratio ||
        expected.savedPct !== arm.breakEven.savedPct
      )
        errors.push(`${arm.id}: breakEven inconsistent`);
    }
  }
  if (result.summary.taskCount !== result.tasks.length) errors.push('summary taskCount mismatch');
  if (result.summary.schemaVariants.length === 0) errors.push('no schema variant recorded');
  return errors;
}

export function validateThresholds(result: PackBenchResult, thresholds: PackThresholds): string[] {
  const errors: string[] = [];
  if (thresholds.schema !== THRESHOLDS_SCHEMA)
    errors.push(`unexpected thresholds schema ${String(thresholds.schema)}`);
  for (const task of result.tasks) {
    const m = task.metrics;
    if (task.budgetBound) {
      if (task.budget.unusedPctExact > thresholds.budgetBoundMaxUnusedPct) {
        errors.push(
          `${task.id}: unused budget ${task.budget.unusedPctExact}% > ${thresholds.budgetBoundMaxUnusedPct}%`,
        );
      }
    }
    if (task.budget.overBudgetExactTokens > thresholds.maxExactOverBudgetTokens) {
      errors.push(
        `${task.id}: over budget by ${task.budget.overBudgetExactTokens} tokens > ${thresholds.maxExactOverBudgetTokens}`,
      );
    }
    if (task.budget.overBudgetExactPct > thresholds.maxExactOverBudgetPct) {
      errors.push(
        `${task.id}: exact o200k over budget by ${task.budget.overBudgetExactPct}% > ${thresholds.maxExactOverBudgetPct}%`,
      );
    }
    if (m.missingRequired.length > thresholds.missingRequiredFilesMax) {
      errors.push(`${task.id}: missing required files ${m.missingRequired.join(', ')}`);
    }
    if (thresholds.requireDeterministic && !m.deterministic.repeatedHashMatches)
      errors.push(`${task.id}: repeated pack hash differs`);
    if (thresholds.requirePackIdStable && !m.deterministic.packIdStable)
      errors.push(`${task.id}: packId is not stable across repeated calls`);
    if (
      thresholds.requireRankOrderWhenSupported &&
      m.rankOrder.supported &&
      m.rankOrder.emittedMatchesRank === false
    ) {
      errors.push(`${task.id}: files emitted out of rank order`);
    }
  }
  if (
    thresholds.evidenceRecallMin !== null &&
    result.summary.evidenceRecall !== null &&
    result.summary.evidenceRecall < thresholds.evidenceRecallMin
  ) {
    errors.push(
      `evidenceRecall ${result.summary.evidenceRecall} < ${thresholds.evidenceRecallMin}`,
    );
  }
  if (
    thresholds.truncatedEvidenceRecallMin !== null &&
    result.summary.truncatedEvidenceRecall !== null &&
    result.summary.truncatedEvidenceRecall < thresholds.truncatedEvidenceRecallMin
  ) {
    errors.push(
      `truncatedEvidenceRecall ${result.summary.truncatedEvidenceRecall} < ${thresholds.truncatedEvidenceRecallMin}`,
    );
  }
  if (
    thresholds.requireRustParity &&
    result.rustParity.available &&
    result.rustParity.match !== true
  ) {
    errors.push(`rust parity mismatch: ${result.rustParity.note}`);
  }
  if (thresholds.requireAutoBudgetReducesTokens) {
    const autoArms = result.tools.filter((arm) => arm.id.startsWith('budget-auto:'));
    if (autoArms.length === 0) errors.push('no budget-auto arms to verify');
    for (const auto of autoArms) {
      if (auto.status !== 'ok') {
        errors.push(`${auto.id}: budget-auto arm status ${auto.status}`);
        continue;
      }
      if (!auto.trimmed) errors.push(`${auto.id}: response-budget auto did not trim`);
      const off = result.tools.find(
        (arm) =>
          arm.tool === auto.tool &&
          !arm.id.startsWith('budget-auto:') &&
          arm.status === 'ok' &&
          (arm.id === auto.tool || arm.id === `${auto.tool}:default`),
      );
      if (!off) {
        errors.push(`${auto.id}: no matching off arm for ${auto.tool}`);
        continue;
      }
      if (auto.tokens >= off.tokens) {
        errors.push(`${auto.id}: auto tokens ${auto.tokens} not less than off ${off.tokens}`);
      }
    }
  }
  for (const arm of result.tools) {
    if (arm.status !== 'ok') continue;
    if (
      thresholds.toolBreakEvenMinRatio !== null &&
      arm.breakEven &&
      arm.breakEven.ratio < thresholds.toolBreakEvenMinRatio
    ) {
      errors.push(
        `${arm.id}: break-even ratio ${arm.breakEven.ratio} < ${thresholds.toolBreakEvenMinRatio}`,
      );
    }
    if (
      thresholds.toolOverheadShareMaxPct !== null &&
      arm.overheadSharePct !== null &&
      arm.overheadSharePct > thresholds.toolOverheadShareMaxPct
    ) {
      errors.push(
        `${arm.id}: overhead share ${arm.overheadSharePct}% > ${thresholds.toolOverheadShareMaxPct}%`,
      );
    }
  }
  return errors.filter((e) => !thresholds.knownFailures?.includes(e));
}

// ── summary + markdown ─────────────────────────────────────────────────────

export function summarize(result: PackBenchResult): PackBenchResult['summary'] {
  const budgetBound = result.tasks.filter((task) => task.budgetBound);
  const truncatedTasks = result.tasks.filter((task) => task.metrics.truncatedFileCount > 0);
  const evidence = result.tasks.reduce(
    (acc, task) => {
      acc.total += task.metrics.evidence.total;
      acc.found += task.metrics.evidence.found;
      acc.truncatedTotal += task.metrics.evidence.truncatedTotal;
      acc.truncatedFound += task.metrics.evidence.truncatedFound;
      return acc;
    },
    { total: 0, found: 0, truncatedTotal: 0, truncatedFound: 0 },
  );
  return {
    taskCount: result.tasks.length,
    fixtureCount: result.fixtures.length,
    budgetBoundTasks: budgetBound.length,
    maxBudgetBoundUnusedPct: budgetBound.length
      ? Math.max(...budgetBound.map((task) => task.budget.unusedPctExact))
      : 0,
    maxExactOverBudgetTokens: Math.max(
      0,
      ...result.tasks.map((task) => task.budget.overBudgetExactTokens),
    ),
    maxExactOverBudgetPct: Math.max(
      0,
      ...result.tasks.map((task) => task.budget.overBudgetExactPct),
    ),
    truncatedTaskCount: truncatedTasks.length,
    truncatedFileCount: result.tasks.reduce(
      (sum, task) => sum + task.metrics.truncatedFileCount,
      0,
    ),
    evidenceTotal: evidence.total,
    evidenceFound: evidence.found,
    evidenceRecall: evidence.total === 0 ? null : round4(evidence.found / evidence.total),
    truncatedEvidenceTotal: evidence.truncatedTotal,
    truncatedEvidenceFound: evidence.truncatedFound,
    truncatedEvidenceRecall:
      evidence.truncatedTotal === 0
        ? null
        : round4(evidence.truncatedFound / evidence.truncatedTotal),
    rankOrderSupported: result.tasks.some((task) => task.metrics.rankOrder.supported),
    schemaVariants: [...new Set(result.tasks.map((task) => task.schemaVariant))].sort(),
    packMarkdownSupported: result.tasks.some((task) => task.arms.packMarkdown.supported),
  };
}

export function renderMarkdown(result: PackBenchResult): string {
  const lines: string[] = [];
  lines.push(`# Pack benchmark — ${result.measuredAt}`);
  lines.push('');
  lines.push(`Tokenizer: \`${result.tokenizer}\` · schema \`${result.schema}\``);
  lines.push('');
  lines.push('## Task arms (exact o200k tokens)');
  lines.push('');
  lines.push(
    '| Task | Fixture | Mode | Budget | Pack | Raw content | Escaping | Metadata | Envelope | allowedPaths | Unused | Truncated | Files | Evidence | Truncated ev. |',
  );
  lines.push(
    '| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |',
  );
  for (const task of result.tasks) {
    const d = task.decomposition;
    const ev = task.metrics.evidence;
    lines.push(
      `| \`${task.id}\` | ${task.fixture} | ${task.actualMode} | ${task.tokenBudget} | ${d.totalTokens} | ${d.rawContentTokens} (${d.sharesPct.rawContent}%) | ${d.jsonEscapingTokens} (${d.sharesPct.jsonEscaping}%) | ${d.perFileMetadataTokens} (${d.sharesPct.perFileMetadata}%) | ${d.envelopeTokens} (${d.sharesPct.envelope}%) | ${d.allowedPathsTokens} (${d.sharesPct.allowedPaths}%) | ${task.budget.unusedPctExact}% | ${task.metrics.truncatedFileCount}/${task.metrics.fileCount} | ${task.metrics.fileCount} | ${ev.found}/${ev.total}${ev.recall === null ? '' : ` (${Math.round(ev.recall * 100)}%)`} | ${ev.truncatedFound}/${ev.truncatedTotal} |`,
    );
  }
  lines.push('');
  lines.push('## Context / markdown arms');
  lines.push('');
  lines.push('| Task | Pack JSON | Context JSON | Context markdown | Pack markdown |');
  lines.push('| --- | ---: | ---: | ---: | ---: |');
  for (const task of result.tasks) {
    const md = task.arms.packMarkdown;
    lines.push(
      `| \`${task.id}\` | ${task.decomposition.totalTokens} | ${task.arms.context.tokens} | ${task.arms.contextMarkdown.tokens} | ${md.supported ? md.tokens : `unsupported (${md.note ?? 'old shape'})`} |`,
    );
  }
  lines.push('');
  lines.push('## Tool coverage (per-tool tokens, overhead, break-even vs measured raw reads)');
  lines.push('');
  lines.push(
    '| Arm | Tool | Tokens | Chars | Content | Overhead | Raw files | Raw tokens | Break-even | Saved | Trimmed |',
  );
  lines.push('| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |');
  for (const arm of result.tools) {
    lines.push(
      `| \`${arm.id}\` | ${arm.tool} | ${arm.tokens} | ${arm.chars} | ${arm.contentTokens ?? '—'} | ${arm.overheadSharePct === null ? '—' : `${arm.overheadSharePct}%`} | ${arm.rawBaseline?.files.length ?? '—'} | ${arm.rawBaseline?.tokens ?? '—'} | ${arm.breakEven ? `${arm.breakEven.ratio}×` : '—'} | ${arm.breakEven ? `${arm.breakEven.savedPct}%` : '—'} | ${arm.trimmed ? 'yes' : 'no'}${arm.note ? ` — ${arm.note}` : ''} |`,
    );
  }
  lines.push('');
  const s = result.summary;
  lines.push('## Summary');
  lines.push('');
  lines.push(
    `- Tasks: ${s.taskCount} across ${s.fixtureCount} fixtures; schema variants: ${s.schemaVariants.join(', ')}`,
  );
  lines.push(
    `- Budget-bound tasks: ${s.budgetBoundTasks}, max unused budget ${s.maxBudgetBoundUnusedPct}%, max exact over-budget ${s.maxExactOverBudgetTokens} tokens (${s.maxExactOverBudgetPct}%)`,
  );
  lines.push(`- Truncated: ${s.truncatedFileCount} files in ${s.truncatedTaskCount} tasks`);
  lines.push(
    `- Evidence recall: ${s.evidenceFound}/${s.evidenceTotal}${s.evidenceRecall === null ? '' : ` (${Math.round(s.evidenceRecall * 100)}%)`}; truncated files: ${s.truncatedEvidenceFound}/${s.truncatedEvidenceTotal}${s.truncatedEvidenceRecall === null ? '' : ` (${Math.round(s.truncatedEvidenceRecall * 100)}%)`}`,
  );
  lines.push(
    `- Rank order exposed by pack: ${s.rankOrderSupported ? 'yes' : 'no'}; pack markdown/text arm: ${s.packMarkdownSupported ? 'supported' : 'not supported (pre model-facing text view)'}`,
  );
  lines.push(
    `- Rust parity: ${result.rustParity.available ? (result.rustParity.match ? 'matches TS' : 'MISMATCH') : 'not measured'} — ${result.rustParity.note}`,
  );
  return lines.join('\n');
}
