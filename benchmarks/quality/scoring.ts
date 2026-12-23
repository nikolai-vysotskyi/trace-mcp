/**
 * Deterministic scoring for the quality benchmark.
 *
 * Every metric here is mechanical: literal evidence matching, rank arithmetic
 * over returned ids/titles, locator existence in the indexed snapshot, and
 * exact gpt-tokenizer (o200k_base) token counts. No LLM judge is involved.
 */

import { encode } from 'gpt-tokenizer/encoding/o200k_base';

export type EngineName = 'ts' | 'rust';

export type TaskCategory =
  | 'find_symbol'
  | 'search_relevance'
  | 'explain_impact'
  | 'context_for_change'
  | 'task_context'
  | 'decisions_memory';

export const TASK_CATEGORIES: TaskCategory[] = [
  'find_symbol',
  'search_relevance',
  'explain_impact',
  'context_for_change',
  'task_context',
  'decisions_memory',
];

export interface EvidenceItem {
  type: 'symbol' | 'file' | 'term' | 'decision';
  symbol_id?: string;
  value?: string;
  title?: string;
  label?: string;
}

export interface TaskExpected {
  evidence?: EvidenceItem[];
  source_terms?: string[];
}

export interface TaskPrimary {
  symbol_id?: string;
  title?: string;
}

export interface QualityTask {
  id: string;
  category: TaskCategory;
  tool: string;
  args: Record<string, unknown>;
  expected: TaskExpected;
  k?: number;
  primary?: TaskPrimary;
  relevant_symbol_ids?: string[];
  relevant_prefixes?: string[];
  notes?: string;
}

export interface SeedDecision {
  key: string;
  title: string;
  content: string;
  type: string;
  service_name?: string;
  symbol_id?: string;
  file_path?: string;
  tags?: string[];
  git_branch?: string | null;
}

export interface QualityDataset {
  id: string;
  version?: number;
  description?: string;
  tokenizer?: string;
  decisions?: SeedDecision[];
  tasks: QualityTask[];
}

export type TaskStatus = 'ok' | 'error' | 'unsupported';

export interface TaskResult {
  task_id: string;
  category: TaskCategory;
  tool: string;
  engine: EngineName;
  status: TaskStatus;
  error?: string;
  latency_ms: number | null;
  input_tokens: number;
  output_tokens: number;
  evidence_total: number;
  evidence_matched: number;
  evidence_recall: number | null;
  missing_evidence: string[];
  source_terms_total: number;
  source_terms_matched: number;
  source_grounded: number | null;
  citation_locators: number;
  citation_valid: number;
  citation_valid_rate: number | null;
  ranked_returned: number;
  precision_at_k: number | null;
  recall_at_k: number | null;
  mrr: number | null;
  top1: number | null;
}

export interface GroupSummary {
  tasks: number;
  ok: number;
  errors: number;
  unsupported: number;
  mean_evidence_recall: number | null;
  mean_source_grounded: number | null;
  mean_citation_valid_rate: number | null;
  mean_precision_at_k: number | null;
  mean_recall_at_k: number | null;
  mean_mrr: number | null;
  top1_accuracy: number | null;
  latency_ms: { median: number | null; p95: number | null; mean: number | null };
  input_tokens: { mean: number | null; total: number };
  output_tokens: { mean: number | null; median: number | null; p95: number | null; total: number };
}

export interface EngineSummary {
  overall: GroupSummary;
  by_category: Record<string, GroupSummary>;
}

/** Exact token count using the same o200k_base tokenizer as the token benchmarks. */
export function countTokens(text: string): number {
  if (text.length === 0) return 0;
  return encode(text).length;
}

export function parseJsonObject(text: string): Record<string, unknown> | null {
  try {
    const parsed = JSON.parse(text) as unknown;
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // Tool returned non-JSON text (markdown, error string, etc.)
  }
  return null;
}

/** The literal substring that proves an evidence item is present in a response. */
export function evidenceNeedle(item: EvidenceItem): string {
  switch (item.type) {
    case 'symbol':
      return item.symbol_id ?? item.value ?? '';
    case 'file':
    case 'term':
      return item.value ?? '';
    case 'decision':
      return item.title ?? item.value ?? '';
  }
}

export function evidenceLabel(item: EvidenceItem): string {
  return item.label ?? evidenceNeedle(item);
}

export function isEvidencePresent(item: EvidenceItem, text: string): boolean {
  const needle = evidenceNeedle(item);
  return needle.length > 0 && text.includes(needle);
}

function asString(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 ? value : null;
}

function asArray(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** Ordered symbol ids returned by `search` (new shape `items`, fallback `matches`). */
export function extractSearchSymbolIds(parsed: Record<string, unknown> | null): string[] {
  if (!parsed) return [];
  const rows = asArray(parsed.items).length > 0 ? asArray(parsed.items) : asArray(parsed.matches);
  const ids: string[] = [];
  for (const row of rows) {
    const rec = asRecord(row);
    const id = rec ? asString(rec.symbol_id) : null;
    if (id) ids.push(id);
  }
  return ids;
}

/** Ordered decision titles returned by `query_decisions`. */
export function extractDecisionTitles(parsed: Record<string, unknown> | null): string[] {
  if (!parsed) return [];
  const titles: string[] = [];
  for (const row of asArray(parsed.decisions)) {
    const rec = asRecord(row);
    const title = rec ? asString(rec.title) : null;
    if (title) titles.push(title);
  }
  return titles;
}

function pushLocator(out: string[], value: unknown): void {
  const s = asString(value);
  if (s) out.push(s);
}

/**
 * File paths cited by a tool response. Only structured entity locators count
 * (a path mentioned inside prose/source text is not a citation claim).
 */
export function extractLocators(tool: string, parsed: Record<string, unknown> | null): string[] {
  if (!parsed) return [];
  const out: string[] = [];
  switch (tool) {
    case 'search':
      for (const row of asArray(parsed.items)) {
        const rec = asRecord(row);
        if (rec) {
          pushLocator(out, rec.file);
          pushLocator(out, rec.filePath);
        }
      }
      break;
    case 'get_symbol':
      pushLocator(out, parsed.file);
      break;
    case 'get_change_impact': {
      for (const row of asArray(parsed.dependents)) {
        const rec = asRecord(row);
        if (rec) pushLocator(out, rec.path ?? rec.file);
      }
      const affectedTests = asRecord(parsed.affectedTests);
      for (const file of asArray(affectedTests?.files)) pushLocator(out, file);
      for (const row of asArray(parsed.breakingChanges)) {
        const rec = asRecord(row);
        for (const file of asArray(rec?.consumerFiles)) pushLocator(out, file);
      }
      break;
    }
    case 'get_context_bundle':
      for (const group of ['primary', 'dependencies', 'callers']) {
        for (const row of asArray(parsed[group])) {
          const rec = asRecord(row);
          if (rec) pushLocator(out, rec.file ?? rec.filePath ?? rec.path);
        }
      }
      break;
    case 'get_task_context': {
      const sections = asRecord(parsed.sections);
      if (sections) {
        for (const items of Object.values(sections)) {
          for (const row of asArray(items)) {
            const rec = asRecord(row);
            if (rec) pushLocator(out, rec.filePath ?? rec.file ?? rec.path);
          }
        }
      }
      break;
    }
    case 'query_decisions':
      for (const row of asArray(parsed.decisions)) {
        const rec = asRecord(row);
        if (rec) pushLocator(out, rec.file_path);
      }
      break;
    default:
      break;
  }
  return out;
}

/**
 * Normalize a cited path for existence checks. Synthetic external placeholders
 * (`__external__/...`) are excluded by the caller — they are explicitly marked
 * non-repository nodes, not claimed repo locators.
 */
export function normalizeLocator(raw: string): string {
  return raw.replace(/\\/g, '/').replace(/^\.\//, '');
}

export function isSyntheticExternalLocator(normalized: string): boolean {
  return (
    normalized.startsWith('__external__/') ||
    normalized.includes('typescript.synthetic') ||
    normalized.includes('js.synthetic') ||
    normalized.includes('python.synthetic')
  );
}

export interface EvaluateTaskParams {
  task: QualityTask;
  engine: EngineName;
  text: string;
  isError: boolean;
  latencyMs: number | null;
  repoFiles: ReadonlySet<string>;
  /** Overrides `task.args` token count when provided (not used for normal tasks). */
  args?: Record<string, unknown>;
  /** Set for unsupported-tool entries; all quality metrics stay null. */
  unsupported?: boolean;
  error?: string;
}

function isRelevantSymbol(task: QualityTask, id: string): boolean {
  if (task.relevant_symbol_ids?.includes(id)) return true;
  return (task.relevant_prefixes ?? []).some((prefix) => id.startsWith(prefix));
}

export function evaluateTask(params: EvaluateTaskParams): TaskResult {
  const { task, engine, text, isError, latencyMs, repoFiles, unsupported, error } = params;
  const args = params.args ?? task.args;
  const inputTokens = countTokens(JSON.stringify(args));
  const base: TaskResult = {
    task_id: task.id,
    category: task.category,
    tool: task.tool,
    engine,
    status: unsupported ? 'unsupported' : isError ? 'error' : 'ok',
    latency_ms: latencyMs,
    input_tokens: inputTokens,
    output_tokens: unsupported ? 0 : countTokens(text),
    evidence_total: 0,
    evidence_matched: 0,
    evidence_recall: null,
    missing_evidence: [],
    source_terms_total: 0,
    source_terms_matched: 0,
    source_grounded: null,
    citation_locators: 0,
    citation_valid: 0,
    citation_valid_rate: null,
    ranked_returned: 0,
    precision_at_k: null,
    recall_at_k: null,
    mrr: null,
    top1: null,
  };
  if (error) base.error = error;
  if (unsupported) return base;

  const parsed = parseJsonObject(text);

  // Evidence recall (literal substring presence in the response text).
  const evidence = task.expected.evidence ?? [];
  const matched = evidence.filter((item) => isEvidencePresent(item, text));
  base.evidence_total = evidence.length;
  base.evidence_matched = matched.length;
  base.evidence_recall = evidence.length > 0 ? round(matched.length / evidence.length, 4) : null;
  base.missing_evidence = evidence
    .filter((item) => !matched.includes(item))
    .map((item) => evidenceLabel(item));

  // Source grounding (literal source substrings from the symbol body).
  const sourceTerms = task.expected.source_terms ?? [];
  base.source_terms_total = sourceTerms.length;
  base.source_terms_matched = sourceTerms.filter((term) => text.includes(term)).length;
  base.source_grounded =
    sourceTerms.length > 0 ? round(base.source_terms_matched / sourceTerms.length, 4) : null;

  // Citation locator validity (structured paths must exist in the snapshot).
  const rawLocators = extractLocators(task.tool, parsed).map(normalizeLocator);
  const locators = [...new Set(rawLocators)].filter(
    (locator) => locator.length > 0 && !isSyntheticExternalLocator(locator),
  );
  const valid = locators.filter((locator) => repoFiles.has(locator));
  base.citation_locators = locators.length;
  base.citation_valid = valid.length;
  base.citation_valid_rate = locators.length > 0 ? round(valid.length / locators.length, 4) : null;

  // Ranking metrics for search and decision-memory queries.
  const k = task.k ?? 5;
  if (task.category === 'search_relevance') {
    const ranked = extractSearchSymbolIds(parsed);
    base.ranked_returned = ranked.length;
    const topK = ranked.slice(0, k);
    const hits = topK.filter((id) => isRelevantSymbol(task, id)).length;
    base.precision_at_k = topK.length > 0 ? round(hits / Math.min(k, topK.length), 4) : 0;
    const relevantIds = task.relevant_symbol_ids ?? [];
    if (relevantIds.length > 0) {
      const found = relevantIds.filter((id) => topK.includes(id)).length;
      base.recall_at_k = round(found / relevantIds.length, 4);
    }
    const primaryId = task.primary?.symbol_id;
    if (primaryId) {
      const idx = topK.indexOf(primaryId);
      base.mrr = idx >= 0 ? round(1 / (idx + 1), 4) : 0;
      base.top1 = topK[0] === primaryId ? 1 : 0;
    }
  } else if (task.category === 'decisions_memory') {
    const ranked = extractDecisionTitles(parsed);
    base.ranked_returned = ranked.length;
    const topK = ranked.slice(0, k);
    const expectedTitles = evidence
      .filter((item) => item.type === 'decision')
      .map((item) => item.title ?? item.value ?? '')
      .filter((title) => title.length > 0);
    const hits = topK.filter((title) => expectedTitles.includes(title)).length;
    base.precision_at_k = topK.length > 0 ? round(hits / Math.min(k, topK.length), 4) : 0;
    base.recall_at_k = expectedTitles.length > 0 ? round(hits / expectedTitles.length, 4) : null;
    const primaryTitle = task.primary?.title;
    if (primaryTitle) {
      const idx = topK.indexOf(primaryTitle);
      base.mrr = idx >= 0 ? round(1 / (idx + 1), 4) : 0;
      base.top1 = topK[0] === primaryTitle ? 1 : 0;
    }
  }

  return base;
}

function round(value: number, digits: number): number {
  const factor = 10 ** digits;
  return Math.round(value * factor) / factor;
}

function mean(values: Array<number | null | undefined>): number | null {
  const nums = values.filter((v): v is number => typeof v === 'number' && Number.isFinite(v));
  if (nums.length === 0) return null;
  return round(nums.reduce((sum, v) => sum + v, 0) / nums.length, 4);
}

export function median(values: number[]): number | null {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const mid = Math.floor(sorted.length / 2);
  const value = sorted.length % 2 === 0 ? (sorted[mid - 1] + sorted[mid]) / 2 : sorted[mid];
  return round(value, 2);
}

/** Nearest-rank percentile (p in 0..100). */
export function percentile(values: number[], p: number): number | null {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const rank = Math.min(sorted.length, Math.max(1, Math.ceil((p / 100) * sorted.length)));
  return round(sorted[rank - 1], 2);
}

export function summarizeGroup(results: TaskResult[]): GroupSummary {
  const measured = results.filter((r) => r.status !== 'unsupported');
  const latencies = measured
    .map((r) => r.latency_ms)
    .filter((v): v is number => typeof v === 'number');
  const outputTokens = measured.map((r) => r.output_tokens);
  const inputTokens = measured.map((r) => r.input_tokens);
  return {
    tasks: results.length,
    ok: results.filter((r) => r.status === 'ok').length,
    errors: results.filter((r) => r.status === 'error').length,
    unsupported: results.filter((r) => r.status === 'unsupported').length,
    mean_evidence_recall: mean(measured.map((r) => r.evidence_recall)),
    mean_source_grounded: mean(measured.map((r) => r.source_grounded)),
    mean_citation_valid_rate: mean(measured.map((r) => r.citation_valid_rate)),
    mean_precision_at_k: mean(measured.map((r) => r.precision_at_k)),
    mean_recall_at_k: mean(measured.map((r) => r.recall_at_k)),
    mean_mrr: mean(measured.map((r) => r.mrr)),
    top1_accuracy: mean(measured.map((r) => r.top1)),
    latency_ms: {
      median: median(latencies),
      p95: percentile(latencies, 95),
      mean: mean(latencies),
    },
    input_tokens: {
      mean: mean(inputTokens),
      total: inputTokens.reduce((sum, v) => sum + v, 0),
    },
    output_tokens: {
      mean: mean(outputTokens),
      median: median(outputTokens),
      p95: percentile(outputTokens, 95),
      total: outputTokens.reduce((sum, v) => sum + v, 0),
    },
  };
}

export function summarizeEngine(results: TaskResult[]): EngineSummary {
  const byCategory: Record<string, GroupSummary> = {};
  for (const category of TASK_CATEGORIES) {
    const subset = results.filter((r) => r.category === category);
    if (subset.length > 0) byCategory[category] = summarizeGroup(subset);
  }
  return {
    overall: summarizeGroup(results),
    by_category: byCategory,
  };
}
