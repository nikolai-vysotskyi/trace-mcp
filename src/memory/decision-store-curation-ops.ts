/**
 * Decision-store curation operations — maintenance surface over the
 * `decisions` table, built on the pure helpers in `decision-curation.ts`:
 *
 *   - `findNearDuplicateDecisions`  — read-only near-duplicate groups.
 *   - `mergeNearDuplicateDecisions` — deterministic merge (content + tags)
 *     of each group into its canonical row + invalidate duplicates. Dry-run
 *     by default; manual/approved duplicates are protected unless
 *     `include_manual` is set.
 *   - `findContradictions`          — deterministic contradiction pairs.
 *   - `resolveContradictions`       — optionally invalidate the lower-quality
 *     contradictory row (dry-run by default; manual/approved rows protected).
 *   - `findStaleDecisions`          — rows with hard/soft staleness reasons.
 *
 * No schema changes: all operations read existing columns and write through
 * the existing `updateDecision` / `invalidateDecision` mutation surface, so
 * legacy DBs remain fully compatible. Invalidation is reversible history
 * (valid_until), never hard deletion.
 */

import type Database from 'better-sqlite3';
import {
  assessDecisionStaleness,
  findContradictionPairs,
  findNearDuplicateGroups,
  mergeDecisionContents,
  mergeDecisionTags,
  parseDecisionTags,
  type ContradictionPair,
  type NearDuplicateGroup,
  type StalenessReason,
} from './decision-curation.js';
import { validateDecisionCodeLink } from './decision-link-validation.js';
import type { DecisionRow, DecisionType } from './decision-types.js';

export interface CurationHost {
  getDecision(id: number): DecisionRow | undefined;
  updateDecision(id: number, fields: { content?: string; tags?: string[] | string | null }): void;
  invalidateDecision(id: number): boolean;
}

export interface CurationScopeOptions {
  project_root?: string;
  service_name?: string;
  type?: DecisionType;
  /** Max rows loaded for analysis. Default 2000, capped at 5000. */
  limit?: number;
}

export interface MergeNearDuplicatesOptions extends CurationScopeOptions {
  min_similarity?: number;
  same_type_only?: boolean;
  /** Default true — preview unless the caller opts into writes. */
  dry_run?: boolean;
  /** When false (default) manual/approved duplicate rows are never merged away. */
  include_manual?: boolean;
}

export interface MergeNearDuplicatesAction {
  keep_id: number;
  duplicate_ids: number[];
  similarity: number;
  reason: string;
  content_changed: boolean;
  tags_changed: boolean;
  applied: boolean;
}

export interface MergeNearDuplicatesResult {
  dry_run: boolean;
  scanned: number;
  groups: number;
  merged_groups: number;
  invalidated: number;
  actions: MergeNearDuplicatesAction[];
}

export interface ResolveContradictionsOptions extends CurationScopeOptions {
  min_confidence?: number;
  now?: Date;
  /** Default true — preview unless the caller opts into writes. */
  dry_run?: boolean;
  /** When false (default) manual/approved rows are never invalidated. */
  include_manual?: boolean;
}

export interface ResolveContradictionsResult {
  dry_run: boolean;
  contradictions: number;
  pairs: ContradictionPair[];
  resolvable_ids: number[];
  skipped_protected: number[];
  resolved: number;
  invalidated_ids: number[];
}

export interface StaleDecisionFinding {
  id: number;
  title: string;
  type: DecisionType;
  source: string;
  confidence: number;
  reasons: StalenessReason[];
  stale: boolean;
  aged: boolean;
  age_days: number | null;
  penalty: number;
  superseded_by?: number;
  link_status?: string;
}

export interface FindStaleOptions extends CurationScopeOptions {
  now?: Date;
  stale_after_days?: number;
  low_confidence_threshold?: number;
  include_aged?: boolean;
}

export class CurationOperations {
  constructor(
    private readonly db: Database.Database,
    private readonly host: CurationHost,
  ) {}

  private listRows(opts: CurationScopeOptions): DecisionRow[] {
    const conditions: string[] = [
      'valid_until IS NULL',
      "(review_status IS NULL OR review_status != 'rejected')",
    ];
    const params: unknown[] = [];
    if (opts.project_root) {
      conditions.push('project_root = ?');
      params.push(opts.project_root);
    }
    if (opts.service_name) {
      conditions.push('service_name = ?');
      params.push(opts.service_name);
    }
    if (opts.type) {
      conditions.push('type = ?');
      params.push(opts.type);
    }
    const limit = Math.max(1, Math.min(opts.limit ?? 2000, 5000));
    params.push(limit);
    const sql = `SELECT * FROM decisions WHERE ${conditions.join(' AND ')} ORDER BY id ASC LIMIT ?`;
    return this.db.prepare(sql).all(...params) as DecisionRow[];
  }

  /** Read-only near-duplicate groups (canonical + duplicates) in scope. */
  findNearDuplicateDecisions(opts: MergeNearDuplicatesOptions = {}): NearDuplicateGroup[] {
    const rows = this.listRows(opts);
    return findNearDuplicateGroups(rows, {
      minSimilarity: opts.min_similarity,
      requireSameType: opts.same_type_only !== false,
      requireSameProject: true,
      activeOnly: true,
    });
  }

  /**
   * Merge each near-duplicate group into its canonical row:
   *   - content: unique-sentence merge (no duplicated paragraphs)
   *   - tags: union (case-insensitive dedupe, capped 20)
   *   - duplicates: invalidated (`valid_until = now`), history preserved
   *
   * The whole write phase runs in one SQLite transaction. A missing or
   * concurrently-invalidated row skips that group rather than aborting the run.
   */
  mergeNearDuplicateDecisions(opts: MergeNearDuplicatesOptions = {}): MergeNearDuplicatesResult {
    const dryRun = opts.dry_run !== false;
    const rows = this.listRows(opts);
    const groups = findNearDuplicateGroups(rows, {
      minSimilarity: opts.min_similarity,
      requireSameType: opts.same_type_only !== false,
      requireSameProject: true,
      activeOnly: true,
    });

    const actions: MergeNearDuplicatesAction[] = [];
    let appliedInvalidated = 0;
    for (const group of groups) {
      const canonical = group.keep;
      // Manual/approved rows are never merged away unless the caller opts in.
      const duplicates = [...group.duplicates]
        .filter(
          (d) => opts.include_manual || (d.source !== 'manual' && d.review_status !== 'approved'),
        )
        .sort((a, b) => a.id - b.id);
      if (duplicates.length === 0) continue;

      let content = canonical.content ?? '';
      let tags = parseDecisionTags(canonical.tags);
      for (const dup of duplicates) {
        content = mergeDecisionContents(content, dup.content ?? '');
        tags = mergeDecisionTags(tags, parseDecisionTags(dup.tags));
      }
      const contentChanged = content !== (canonical.content ?? '');
      const tagsChanged =
        JSON.stringify(tags) !== JSON.stringify(parseDecisionTags(canonical.tags));

      let applied = false;
      if (!dryRun) {
        const tx = this.db.transaction(() => {
          const current = this.host.getDecision(canonical.id);
          if (!current || current.valid_until !== null) return;
          if (contentChanged || tagsChanged) {
            this.host.updateDecision(canonical.id, {
              content,
              tags,
            });
          }
          for (const dup of duplicates) {
            const currentDup = this.host.getDecision(dup.id);
            if (currentDup && currentDup.valid_until === null) {
              if (this.host.invalidateDecision(dup.id)) appliedInvalidated++;
            }
          }
          applied = true;
        });
        tx();
      }

      actions.push({
        keep_id: canonical.id,
        duplicate_ids: duplicates.map((d) => d.id),
        similarity: group.similarity,
        reason: group.reason,
        content_changed: contentChanged,
        tags_changed: tagsChanged,
        applied,
      });
    }

    // Dry-run reports how many duplicate rows would be invalidated; an applied
    // run reports actual invalidation successes.
    const intendedInvalidated = actions.reduce((sum, a) => sum + a.duplicate_ids.length, 0);

    return {
      dry_run: dryRun,
      scanned: rows.length,
      groups: actions.length,
      merged_groups: dryRun ? actions.length : actions.filter((a) => a.applied).length,
      invalidated: dryRun ? intendedInvalidated : appliedInvalidated,
      actions,
    };
  }

  /** Read-only contradiction pairs in scope. */
  findContradictions(
    opts: CurationScopeOptions & { min_confidence?: number; now?: Date } = {},
  ): ContradictionPair[] {
    const rows = this.listRows(opts);
    return findContradictionPairs(rows, {
      minConfidence: opts.min_confidence,
      now: opts.now,
    });
  }

  /**
   * Optionally invalidate the loser of each contradiction pair. Safe by
   * default: `dry_run` defaults to true and manual/approved rows are never
   * auto-invalidated unless `include_manual` is set.
   */
  resolveContradictions(opts: ResolveContradictionsOptions = {}): ResolveContradictionsResult {
    const dryRun = opts.dry_run !== false;
    const rows = this.listRows(opts);
    const byId = new Map(rows.map((r) => [r.id, r]));
    const pairs = findContradictionPairs(rows, {
      minConfidence: opts.min_confidence,
      now: opts.now,
    });
    const resolvable = new Set<number>();
    const skipped = new Set<number>();
    const protectedStatus = (row: DecisionRow): boolean =>
      row.source === 'manual' || row.review_status === 'approved';

    for (const pair of pairs) {
      const loser = byId.get(pair.loser_id);
      if (!loser) continue;
      if (!opts.include_manual && protectedStatus(loser)) {
        skipped.add(loser.id);
        continue;
      }
      resolvable.add(loser.id);
    }

    const invalidatedIds: number[] = [];
    if (!dryRun && resolvable.size > 0) {
      const tx = this.db.transaction(() => {
        for (const id of resolvable) {
          const row = this.host.getDecision(id);
          if (!row || row.valid_until !== null) continue;
          if (this.host.invalidateDecision(id)) invalidatedIds.push(id);
        }
      });
      tx();
    }

    return {
      dry_run: dryRun,
      contradictions: pairs.length,
      pairs,
      resolvable_ids: [...resolvable].sort((a, b) => a - b),
      skipped_protected: [...skipped].sort((a, b) => a - b),
      resolved: invalidatedIds.length,
      invalidated_ids: invalidatedIds,
    };
  }

  /**
   * Read-only staleness census for ACTIVE rows in scope: low confidence,
   * low-quality mined/auto, broken/stale code links, or superseded by a
   * higher-quality contradictory decision. Age-only rows are reported when
   * `include_aged` is set (never dropped by this method). Already-expired
   * rows are inactive by definition and excluded from this scan; the pure
   * `assessDecisionStaleness` still reports `expired` for callers that pass
   * their own rows.
   */
  findStaleDecisions(opts: FindStaleOptions = {}): StaleDecisionFinding[] {
    const now = opts.now ?? new Date();
    const rows = this.listRows(opts);
    const pairs = findContradictionPairs(rows, { now });
    const supersededBy = new Map<number, number>();
    for (const pair of pairs) {
      if (!supersededBy.has(pair.loser_id)) supersededBy.set(pair.loser_id, pair.winner_id);
    }

    const findings: StaleDecisionFinding[] = [];
    for (const row of rows) {
      const projectRoot = opts.project_root ?? row.project_root;
      let link: ReturnType<typeof validateDecisionCodeLink> | undefined;
      try {
        link = validateDecisionCodeLink(row, {
          projectRoot,
          checkFilesystem: true,
        });
      } catch {
        link = undefined;
      }
      const supersededByWinner = supersededBy.get(row.id);
      const assessment = assessDecisionStaleness(row, {
        now,
        staleAfterDays: opts.stale_after_days,
        lowConfidenceThreshold: opts.low_confidence_threshold,
        supersededBy: supersededByWinner,
        projectRoot,
        checkLinks: true,
        checkFilesystem: true,
        link,
      });
      if (!assessment.stale && !(opts.include_aged && assessment.aged)) continue;
      findings.push({
        id: row.id,
        title: row.title,
        type: row.type,
        source: row.source,
        confidence: row.confidence,
        reasons: assessment.reasons,
        stale: assessment.stale,
        aged: assessment.aged,
        age_days: assessment.age_days,
        penalty: Number(assessment.penalty.toFixed(3)),
        ...(assessment.superseded_by !== undefined
          ? { superseded_by: assessment.superseded_by }
          : {}),
        ...(assessment.link_status ? { link_status: assessment.link_status } : {}),
      });
    }
    findings.sort((a, b) => a.id - b.id);
    return findings;
  }
}
