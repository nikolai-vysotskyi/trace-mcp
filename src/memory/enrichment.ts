/**
 * Decision Enrichment — injects relevant decisions into code intelligence results.
 *
 * This is the "code-aware memory" differentiator: when you ask "what breaks if I
 * change X?", you also see WHY X was written that way. No other tool does this.
 *
 * Used at the tool registration layer to enrich responses from get_change_impact,
 * plan_turn, get_session_resume, etc.
 */

import type { Store } from '../db/store.js';
import type { DecisionRow, DecisionStore } from './decision-store.js';
import { curateDecisionRows } from './decision-curation.js';
import { type VerificationStatus, verifyDecision } from './decision-verification.js';

// ════════════════════════════════════════════════════════════════════════
// TYPES
// ════════════════════════════════════════════════════════════════════════

export interface CompactDecision {
  id: number;
  title: string;
  type: string;
  when: string;
  symbol?: string;
  file?: string;
  /** Task 3 — staleness verdict, present only when the decision is stale. */
  verification?: VerificationStatus;
  /** True when the linked code was deleted/renamed or changed since capture. */
  stale?: boolean;
}

// ════════════════════════════════════════════════════════════════════════
// COMPACT
// ════════════════════════════════════════════════════════════════════════

function compact(
  d: DecisionRow,
  verifyCtx?: { store: Store | null; projectRoot: string },
): CompactDecision {
  const entry: CompactDecision = { id: d.id, title: d.title, type: d.type, when: d.valid_from };
  if (d.symbol_id) entry.symbol = d.symbol_id;
  if (d.file_path) entry.file = d.file_path;
  // Task 3 — flag stale rows (deleted/renamed symbol, or source changed since
  // created_at) so impact/task surfaces show WHY a decision may no longer hold.
  if (verifyCtx?.store && d.symbol_id) {
    const v = verifyDecision(d, verifyCtx.store, verifyCtx.projectRoot);
    if (v.stale) {
      entry.verification = v.verification;
      entry.stale = true;
    }
  }
  return entry;
}

// ════════════════════════════════════════════════════════════════════════
// ENRICHERS
// ════════════════════════════════════════════════════════════════════════

/**
 * Optional branch filter applied after fetch. Same three-mode semantics as
 * `DecisionQuery.git_branch`:
 *   - omitted / `undefined` → no filter (preserves pre-feature behavior)
 *   - `'all'`               → no filter
 *   - `null`                → only branch-agnostic rows
 *   - `<name>`              → that branch + branch-agnostic rows
 *
 * The per-symbol / per-file lookups in this module bypass `queryDecisions`,
 * so we filter post-fetch rather than push the predicate down. The total row
 * count touched here is bounded by `limit` upstream, so a JS-side filter is
 * cheaper than maintaining parallel SQL.
 */
type BranchFilter = string | null | 'all' | undefined;

function matchesBranch(row: { git_branch: string | null }, filter: BranchFilter): boolean {
  if (filter === undefined || filter === 'all') return true;
  if (filter === null) return row.git_branch === null;
  return row.git_branch === null || row.git_branch === filter;
}

/**
 * Find decisions relevant to a change impact analysis.
 * Looks up by: target symbol, target file, affected files.
 */
function curateCompact(
  rows: DecisionRow[],
  projectRoot: string,
  limit: number,
  verifyCtx?: { store: Store | null; projectRoot: string },
): CompactDecision[] {
  const curated = curateDecisionRows(rows, {
    now: new Date(),
    projectRoot,
    maxItems: Math.max(1, limit),
    dropDuplicates: true,
    dropStale: true,
    resolveContradictions: true,
    useHeat: true,
    checkLinks: true,
  });
  return curated.rows.map((d) => compact(d, verifyCtx));
}

export function decisionsForImpact(
  decisionStore: DecisionStore,
  projectRoot: string,
  target: { symbolId?: string; filePath?: string },
  affectedFiles?: string[],
  limit = 10,
  gitBranch?: BranchFilter,
  store?: Store | null,
): CompactDecision[] {
  const seen = new Set<number>();
  const rows: DecisionRow[] = [];
  const verifyCtx = store ? { store, projectRoot } : undefined;
  const gatherLimit = Math.max(limit * 3, limit);

  // Returns false only when the gather limit is reached. Duplicate rows are
  // skipped by the caller (not treated as "full") so an already-seen row never
  // cuts short the remaining candidates for that anchor.
  const add = (d: DecisionRow): boolean => {
    seen.add(d.id);
    rows.push(d);
    return rows.length < gatherLimit;
  };

  // 1. Decisions linked to the target symbol
  if (target.symbolId) {
    for (const d of decisionStore.getDecisionsForSymbol(target.symbolId)) {
      if (!matchesBranch(d, gitBranch)) continue;
      if (seen.has(d.id)) continue;
      if (!add(d)) break;
    }
  }

  // 2. Decisions linked to the target file
  if (target.filePath) {
    for (const d of decisionStore.getDecisionsForFile(target.filePath)) {
      if (!matchesBranch(d, gitBranch)) continue;
      if (seen.has(d.id)) continue;
      if (!add(d)) break;
    }
  }

  // 3. Decisions linked to affected files (top-5 most impactful)
  if (affectedFiles) {
    for (const file of affectedFiles.slice(0, 5)) {
      for (const d of decisionStore.getDecisionsForFile(file)) {
        if (!matchesBranch(d, gitBranch)) continue;
        if (seen.has(d.id)) continue;
        if (!add(d)) break;
      }
      if (rows.length >= gatherLimit) break;
    }
  }

  return curateCompact(rows, projectRoot, limit, verifyCtx);
}

/**
 * Find decisions relevant to a task (for plan_turn).
 * Uses FTS5 search on the task description + decisions linked to target files.
 */
export function decisionsForTask(
  decisionStore: DecisionStore,
  projectRoot: string,
  taskDescription: string,
  targetFiles?: string[],
  limit = 5,
  store?: Store | null,
): CompactDecision[] {
  const seen = new Set<number>();
  const rows: DecisionRow[] = [];
  const verifyCtx = store ? { store, projectRoot } : undefined;
  const gatherLimit = Math.max(limit * 3, limit);

  // 1. FTS search on task description (top keywords). One escaped query per
  // keyword, merged with dedup — the union preserves the old OR-query recall
  // now that `queryDecisions({ search })` treats its input as plain text
  // (TRA-1619A) instead of raw FTS5 syntax.
  const keywords = extractKeywordList(taskDescription);
  for (const keyword of keywords) {
    if (rows.length >= gatherLimit) break;
    let ftsResults: DecisionRow[];
    try {
      ftsResults = decisionStore.queryDecisions({
        project_root: projectRoot,
        search: keyword,
        limit: gatherLimit,
      });
    } catch {
      // FTS match syntax errors are non-fatal
      continue;
    }
    for (const d of ftsResults) {
      if (seen.has(d.id)) continue;
      seen.add(d.id);
      rows.push(d);
      if (rows.length >= gatherLimit) break;
    }
  }

  // 2. Decisions linked to target files
  if (targetFiles) {
    for (const file of targetFiles.slice(0, 3)) {
      for (const d of decisionStore.getDecisionsForFile(file)) {
        if (seen.has(d.id)) continue;
        seen.add(d.id);
        rows.push(d);
        if (rows.length >= gatherLimit) break;
      }
      if (rows.length >= gatherLimit) break;
    }
  }

  // Relevance-weighted quality ranking: task description is the query so
  // decisions matching more task terms rise above loose target-file matches.
  const curated = curateDecisionRows(rows, {
    now: new Date(),
    projectRoot,
    queryText: taskDescription,
    maxItems: Math.max(1, limit),
    dropDuplicates: true,
    dropStale: true,
    resolveContradictions: true,
    useHeat: true,
    checkLinks: true,
  });
  return curated.rows.map((d) => compact(d, verifyCtx));
}

/**
 * Get top active decisions for a project (for session resume).
 */
export function decisionsForResume(
  decisionStore: DecisionStore,
  projectRoot: string,
  limit = 5,
): CompactDecision[] {
  const decisions = decisionStore.queryDecisions({
    project_root: projectRoot,
    limit: Math.max(limit * 2, limit),
  });
  return curateCompact(decisions, projectRoot, limit);
}

/**
 * Extract significant keywords from a natural language description.
 * Returns up to 5 plain-text terms for broad (OR-union) matching — callers
 * issue one escaped `queryDecisions({ search })` per term and merge.
 */
function extractKeywordList(text: string): string[] {
  const stopWords = new Set([
    'a',
    'an',
    'the',
    'is',
    'are',
    'was',
    'were',
    'be',
    'been',
    'being',
    'have',
    'has',
    'had',
    'do',
    'does',
    'did',
    'will',
    'would',
    'could',
    'should',
    'may',
    'might',
    'can',
    'shall',
    'to',
    'of',
    'in',
    'for',
    'on',
    'with',
    'at',
    'by',
    'from',
    'as',
    'into',
    'through',
    'during',
    'before',
    'after',
    'above',
    'below',
    'between',
    'and',
    'but',
    'or',
    'not',
    'no',
    'so',
    'if',
    'when',
    'than',
    'that',
    'this',
    'these',
    'those',
    'it',
    'its',
    'i',
    'we',
    'you',
    'he',
    'she',
    'they',
    'them',
    'what',
    'which',
    'who',
    'how',
    'why',
    'where',
    'all',
    'each',
    'every',
    'add',
    'fix',
    'update',
    'change',
    'modify',
    'implement',
    'create',
    'make',
    'get',
    'set',
    'use',
    'new',
    'file',
    'code',
  ]);

  const words = text
    .toLowerCase()
    .replace(/[^\w\s-]/g, ' ')
    .split(/\s+/)
    .filter((w) => w.length > 2 && !stopWords.has(w));

  if (words.length === 0) return [];

  // Take top-5 most significant words.
  return words.slice(0, 5);
}
