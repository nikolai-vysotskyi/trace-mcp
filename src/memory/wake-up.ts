/**
 * Wake-Up Context — assembles a compact context payload (~300 tokens) that
 * gives an AI agent immediate orientation at session start.
 *
 * Layers:
 *   L0: Project identity (name, frameworks, key stats)
 *   L1: Active decisions (top-N most recent, code-linked)
 *   L2: Session context (hot files, dead ends from recent sessions)
 *
 * Inspired by MemPalace's layered memory stack, but code-aware:
 * decisions are linked to symbols/files, not just text.
 */

import * as path from 'node:path';
import { listAllSessions } from '../analytics/log-parser.js';
import type { Store } from '../db/store.js';
import type { DecisionRow, DecisionStore, DecisionType } from './decision-store.js';
import { curateDecisionRows } from './decision-curation.js';
import { verifyDecisions } from './decision-verification.js';
import { computeHeat } from './heat.js';

// ════════════════════════════════════════════════════════════════════════
// TYPES
// ════════════════════════════════════════════════════════════════════════

export interface WakeUpContext {
  /** L0: Project identity */
  project: {
    name: string;
    root: string;
  };
  /** L1: Active decisions (most recent, code-linked) */
  decisions: {
    total_active: number;
    recent: Array<{
      id: number;
      title: string;
      type: string;
      /** Linked symbol (if any) */
      symbol?: string;
      /** Linked file (if any) */
      file?: string;
      /** When this decision was made */
      when: string;
    }>;
  };
  /** L2: Session memory stats */
  memory: {
    total_decisions: number;
    sessions_mined: number;
    sessions_indexed: number;
    by_type: Record<string, number>;
  };
  /** Approximate token count */
  estimated_tokens: number;
}

// ════════════════════════════════════════════════════════════════════════
// ASSEMBLY
// ════════════════════════════════════════════════════════════════════════

/**
 * Project-scoped mined-session count. `getMinedSessionCount()` alone counts
 * every session ever mined across ALL projects on the machine — pairing that
 * global number with the project-scoped `stats.total` misleadingly implies
 * "N sessions mined, 0 decisions" even when decisions exist, just filed
 * under a different project_root (see TRA-60).
 */
function minedSessionCountFor(decisionStore: DecisionStore, projectRoot: string): number {
  return decisionStore.getMinedSessionCountForPaths(
    listAllSessions(projectRoot).map((s) => s.filePath),
  );
}

function compactDecision(d: DecisionRow): WakeUpContext['decisions']['recent'][0] {
  const entry: WakeUpContext['decisions']['recent'][0] = {
    id: d.id,
    title: d.title,
    type: d.type,
    when: d.valid_from,
  };
  if (d.symbol_id) entry.symbol = d.symbol_id;
  if (d.file_path) entry.file = d.file_path;
  return entry;
}

/**
 * Assemble wake-up context for a project.
 * Returns ~300 tokens of critical orientation data.
 */
export function assembleWakeUp(
  decisionStore: DecisionStore,
  projectRoot: string,
  opts: {
    maxDecisions?: number;
    /**
     * Optional code index. When provided, decisions whose linked symbol was
     * deleted/renamed or whose source changed since `created_at` are WITHHELD
     * from the orientation surface (Task 3). Omit to keep the legacy behaviour
     * (no verification, zero git work).
     */
    store?: Store | null;
  } = {},
): WakeUpContext {
  const maxDecisions = opts.maxDecisions ?? 10;

  // L1: Recent active decisions. Over-fetch so withheld stale rows and
  // near-duplicates don't shrink the surface below maxDecisions. Curation
  // filters noisy/duplicate/stale rows and ranks by confidence/freshness.
  const verifying = !!opts.store;
  const recentPoolLimit = verifying ? maxDecisions * 4 : maxDecisions * 3;
  const verifiedRecent = verifyDecisions(
    decisionStore.queryDecisions({
      project_root: projectRoot,
      limit: recentPoolLimit,
    }),
    opts.store ?? null,
    projectRoot,
    { withhold: true },
  );
  const recentDecisions = curateDecisionRows(verifiedRecent, {
    now: new Date(),
    projectRoot,
    maxItems: maxDecisions,
    dropDuplicates: true,
    dropStale: true,
    resolveContradictions: true,
    useHeat: true,
    rankByProvenance: true,
    checkLinks: true,
  }).rows;

  // L2: Memory stats. `getStats` runs four aggregate queries over the whole
  // `decisions` table (2 COUNTs + 2 GROUP BYs); compute it ONCE and reuse
  // `stats.active` for the active count — the previous double call doubled the
  // aggregate work on this session-start hot path for an identical result.
  const stats = decisionStore.getStats(projectRoot);
  const activeCount = stats.active;
  const minedCount = minedSessionCountFor(decisionStore, projectRoot);
  const indexedSessions = decisionStore.getIndexedSessionIds(projectRoot);

  const result: WakeUpContext = {
    project: {
      name: path.basename(projectRoot),
      root: projectRoot,
    },
    decisions: {
      total_active: activeCount,
      recent: recentDecisions.map(compactDecision),
    },
    memory: {
      total_decisions: stats.total,
      sessions_mined: minedCount,
      sessions_indexed: indexedSessions.length,
      by_type: stats.by_type,
    },
    estimated_tokens: 0,
  };

  // Rough token estimation (1 token ≈ 4 chars of JSON)
  const jsonSize = JSON.stringify(result).length;
  result.estimated_tokens = Math.ceil(jsonSize / 4);

  return result;
}

// ════════════════════════════════════════════════════════════════════════
// SPLIT SHAPE (P1.4 — prompt-cache friendliness)
// ════════════════════════════════════════════════════════════════════════
//
// Clients that inject wake-up output into the system_prompt break their
// provider prompt cache on every turn, because `decisions.recent` rotates
// turn-to-turn. To fix that, expose the same data in two clearly-labelled
// regions:
//
//   stable  — project identity, conventions, architecture decisions, stats
//             (changes rarely; safe to put into the cacheable system slot)
//   dynamic — recent activity and work-in-progress signals
//             (changes per-turn; route into the user message instead)
//
// The legacy flat `WakeUpContext` is still produced by `assembleWakeUp`
// for back-compat. `assembleWakeUpSplit` is additive.

/** Compact decision entry shared by stable + dynamic regions. */
export interface WakeUpDecisionEntry {
  id: number;
  title: string;
  type: string;
  /** Linked symbol (if any) */
  symbol?: string;
  /** Linked file (if any) */
  file?: string;
  /** ISO timestamp when this decision became valid */
  when: string;
}

export interface WakeUpSplit {
  /**
   * Stable region — provider-cacheable. Inject into the system prompt slot.
   * Contents change rarely across turns within a session.
   */
  stable: {
    project: {
      name: string;
      root: string;
    };
    /** Top conventions (type='convention'). Long-lived guidance. */
    conventions: WakeUpDecisionEntry[];
    /** Top architecture decisions (type='architecture_decision'). Semi-stable. */
    architecture: WakeUpDecisionEntry[];
    /** Aggregate counts; do not vary per-turn. */
    stats: {
      total_active: number;
      total_decisions: number;
      sessions_mined: number;
      sessions_indexed: number;
      by_type: Record<string, number>;
    };
    /**
     * Top decision clusters (P1.1) — thematic L2 overlay over the decision
     * store. Surfaced in the stable region because cluster titles are
     * slow-moving topical labels that change only when the user re-runs
     * `build_decision_clusters`. Key is omitted entirely when no clusters
     * exist so the wake-up payload stays minimal for fresh projects.
     */
    topics?: Array<{ id: number; title: string; decision_count: number }>;
    /**
     * L3 project memo — LLM-synthesised orientation digest (250-400 words).
     * When present this becomes the PRIMARY orientation surface and
     * REPLACES `architecture` + `conventions` (the memo is the synthesis
     * of those). Key is omitted entirely when no memo exists, or when the
     * memo's `estimated_tokens` exceeds the wake-up budget cap.
     */
    memo?: {
      memo_md: string;
      version: number;
      updated_at: string;
      estimated_tokens: number;
    };
  };
  /**
   * Dynamic region — changes per-turn. Route into the user message slot so
   * it never busts the cached system prompt.
   */
  dynamic: {
    /**
     * Most-recent active decisions MINUS anything already surfaced in
     * `stable.conventions` or `stable.architecture` (no duplicates).
     */
    recent_decisions: WakeUpDecisionEntry[];
    /**
     * Active discoveries / tradeoffs / bug root causes from the last week —
     * the "work in flight" signal.
     */
    in_progress: WakeUpDecisionEntry[];
  };
  /** Approximate total token count across both regions. */
  estimated_tokens: number;
  /** Hint for downstream prompt assemblers. */
  _cache_hint: {
    inject_stable_into: 'system_prompt';
    inject_dynamic_into: 'user_message';
    rationale: string;
  };
}

/** Internal: per-section item caps for the split shape. */
const SPLIT_LIMITS = {
  conventions: 5,
  architecture: 5,
  recent: 5,
  in_progress: 5,
} as const;

/** Internal: window for the in_progress dynamic region. */
const IN_PROGRESS_WINDOW_MS = 7 * 24 * 60 * 60 * 1000;

const IN_PROGRESS_TYPES: readonly DecisionType[] = ['discovery', 'tradeoff', 'bug_root_cause'];

/**
 * Assemble wake-up context split into stable + dynamic regions for
 * prompt-cache friendliness. See `WakeUpSplit` for the contract.
 *
 * No new database tables; this regroups what `assembleWakeUp` already
 * computes, just sliced into cache-friendly regions and de-duplicated
 * across sections.
 */
export function assembleWakeUpSplit(
  decisionStore: DecisionStore,
  projectRoot: string,
  opts: {
    maxRecent?: number;
    /**
     * Heat-aware ordering for the dynamic regions. When enabled,
     * `recent_decisions` and `in_progress` are sorted by computed heat (DESC)
     * before being capped. Stable regions are NOT reordered — they remain
     * type-grouped and recency-sorted to keep the cache stable.
     */
    heatEnabled?: boolean;
    heatHalfLifeDays?: number;
    heatFreshnessDays?: number;
    /**
     * L3 project memo integration.
     *   - `memoEnabled` (default true) — include the latest memo when present.
     *   - `memoMaxBudgetTokens` (default 400) — drop the memo when its
     *     `estimated_tokens` exceeds this cap, to avoid token-bombing the
     *     wake-up payload.
     * When the memo IS included, `stable.architecture` and `stable.conventions`
     * are emptied — the memo synthesises both, so keeping them is redundant.
     */
    memoEnabled?: boolean;
    memoMaxBudgetTokens?: number;
    /**
     * Subproject scope. When set, `stable.topics` and `stable.memo` lookups
     * are scoped to this service (multi-service projects only see their
     * service's topics). Decision queries already accept project-wide
     * results — topics + memo are the per-service overlays.
     */
    service_name?: string;
    /**
     * Optional code index for Task 3 staleness verification. When provided,
     * stale decisions (deleted/renamed symbol, or source changed since
     * created_at) are WITHHELD from the rotating `recent_decisions` region.
     * Omit to keep the legacy behaviour.
     */
    store?: Store | null;
  } = {},
): WakeUpSplit {
  const recentLimit = Math.min(opts.maxRecent ?? SPLIT_LIMITS.recent, 30);
  const heatEnabled = opts.heatEnabled === true;
  const heatNow = new Date();
  const heatParams = {
    now: heatNow,
    halfLifeDays: opts.heatHalfLifeDays,
    freshnessDays: opts.heatFreshnessDays,
  };
  // Explicit heat ordering for dynamic regions when heat is enabled. Uses the
  // caller's configured half-life / freshness via `computeHeat`, so a heavily
  // recalled row can outrank a fresh row and time decay is actually applied.
  const byHeatDesc = (a: DecisionRow, b: DecisionRow): number => {
    const ha = computeHeat(
      { hit_count: a.hit_count ?? 0, last_hit_at: a.last_hit_at, created_at: a.created_at },
      heatParams,
    );
    const hb = computeHeat(
      { hit_count: b.hit_count ?? 0, last_hit_at: b.last_hit_at, created_at: b.created_at },
      heatParams,
    );
    if (hb !== ha) return hb - ha;
    return a.valid_from < b.valid_from ? 1 : a.valid_from > b.valid_from ? -1 : 0;
  };

  // Stable: conventions + architecture (high-signal, slow-moving).
  const conventionRows = decisionStore.queryDecisions({
    project_root: projectRoot,
    type: 'convention',
    limit: SPLIT_LIMITS.conventions,
  });
  const architectureRows = decisionStore.queryDecisions({
    project_root: projectRoot,
    type: 'architecture_decision',
    limit: SPLIT_LIMITS.architecture,
  });
  // Dedupe/filter stable sections without heat reordering (stable is meant to
  // stay cache-friendly and valid_from-ordered).
  const stableConventionRows = curateDecisionRows(conventionRows, {
    now: heatNow,
    projectRoot,
    maxItems: SPLIT_LIMITS.conventions,
    dropDuplicates: true,
    dropStale: true,
    resolveContradictions: true,
    useHeat: false,
    checkLinks: true,
  }).rows;
  const stableArchitectureRows = curateDecisionRows(architectureRows, {
    now: heatNow,
    projectRoot,
    maxItems: SPLIT_LIMITS.architecture,
    dropDuplicates: true,
    dropStale: true,
    resolveContradictions: true,
    useHeat: false,
    checkLinks: true,
  }).rows;

  const conventions = stableConventionRows.map(compactDecision);
  const architecture = stableArchitectureRows.map(compactDecision);

  // Track IDs fetched for stable to avoid duplication in dynamic. Build from
  // the PRE-curation rows: rows withheld by stable curation (duplicates,
  // contradiction losers, stale) must not reappear in the dynamic regions.
  const stableIds = new Set<number>();
  for (const d of conventionRows) stableIds.add(d.id);
  for (const d of architectureRows) stableIds.add(d.id);

  // Dynamic: in-progress — discovery/tradeoff/bug_root_cause from last 7d.
  // The store filters `as_of` to active rows; we additionally clamp by
  // valid_from on the client side because there is no created-since filter.
  // Compute in_progress first so we can also exclude its IDs from recent.
  const sinceIso = new Date(Date.now() - IN_PROGRESS_WINDOW_MS).toISOString();
  const inProgressRows: DecisionRow[] = [];
  for (const t of IN_PROGRESS_TYPES) {
    const rows = decisionStore.queryDecisions({
      project_root: projectRoot,
      type: t,
      limit: SPLIT_LIMITS.in_progress * 2,
    });
    for (const r of rows) {
      if (r.valid_from < sinceIso) continue;
      if (stableIds.has(r.id)) continue;
      inProgressRows.push(r);
    }
  }
  // Curation (dedupe/stale/contradiction/noise) first, then dynamic ordering
  // and cap. When heat is enabled, dynamic regions surface by computed recall
  // heat (DESC, honouring half-life/freshness) so a hot recalled row is not
  // buried by provenance; otherwise composite confidence/freshness ordering
  // with recency tie-break (preserves prior ordering for manual rows).
  const inProgressCurated = curateDecisionRows(inProgressRows, {
    now: heatNow,
    projectRoot,
    maxItems: inProgressRows.length,
    dropDuplicates: true,
    dropStale: true,
    resolveContradictions: true,
    useHeat: heatEnabled,
    checkLinks: true,
  }).rows;
  const inProgressOrdered = heatEnabled
    ? [...inProgressCurated].sort(byHeatDesc)
    : inProgressCurated;
  const inProgressCapped = inProgressOrdered.slice(0, SPLIT_LIMITS.in_progress);
  const in_progress = inProgressCapped.map(compactDecision);

  // Recent now excludes both stable and in_progress IDs so each decision
  // surfaces in exactly one place. Include every fetched in-progress row
  // (not only the capped survivors): rows withheld by in-progress curation
  // (duplicates, stale, contradiction losers) must not leak into recent.
  const dynamicSeen = new Set<number>(stableIds);
  for (const r of inProgressCapped) dynamicSeen.add(r.id);
  for (const r of inProgressRows) dynamicSeen.add(r.id);

  // Fetch a generous pool so heat re-sort / dedupe / stale filtering has room
  // to reorder, then filter + cap.
  const poolMultiplier = heatEnabled ? 5 : 2;
  const recentPool = decisionStore.queryDecisions({
    project_root: projectRoot,
    limit: Math.max(recentLimit + dynamicSeen.size, recentLimit * poolMultiplier),
  });
  const recentCandidates = recentPool.filter((d) => !dynamicSeen.has(d.id));
  // Task 3 — withhold stale rows from the rotating recent surface when a code
  // index is supplied. No-op when opts.store is omitted.
  const verifiedRecentCandidates = opts.store
    ? verifyDecisions(recentCandidates, opts.store, projectRoot, { withhold: true })
    : recentCandidates;
  const recentCurated = curateDecisionRows(verifiedRecentCandidates, {
    now: heatNow,
    projectRoot,
    maxItems: verifiedRecentCandidates.length,
    dropDuplicates: true,
    dropStale: true,
    resolveContradictions: true,
    useHeat: heatEnabled,
    rankByProvenance: true,
    checkLinks: true,
  }).rows;
  const recentOrdered = heatEnabled ? [...recentCurated].sort(byHeatDesc) : recentCurated;
  const recent_decisions: WakeUpDecisionEntry[] = recentOrdered
    .slice(0, recentLimit)
    .map(compactDecision);

  // Stable: stats (aggregate counters, do not move per-turn).
  const stats = decisionStore.getStats(projectRoot);
  const minedCount = minedSessionCountFor(decisionStore, projectRoot);
  const indexedSessions = decisionStore.getIndexedSessionIds(projectRoot);

  // Stable: top topics (P1.1 cluster overlay). Slow-moving topical labels —
  // safe for the cacheable region. Best-effort: if the cluster store is
  // unavailable (older databases on disk), silently skip.
  let topics: Array<{ id: number; title: string; decision_count: number }> | undefined;
  try {
    const clusters = decisionStore.listClusters({
      project_root: projectRoot,
      ...(opts.service_name ? { service_name: opts.service_name } : {}),
      order_by: 'decision_count',
      limit: 5,
    });
    if (clusters.length > 0) {
      topics = clusters.map((c) => ({
        id: c.id,
        title: c.title,
        decision_count: c.decision_count,
      }));
    }
  } catch {
    /* cluster tables missing on legacy DB — silently skip */
  }

  // L3: project memo (synthesised orientation digest). When present + within
  // budget, REPLACES architecture/conventions in the stable region — the memo
  // is the synthesis of those, so keeping both would be redundant.
  const memoEnabled = opts.memoEnabled !== false;
  const memoMaxBudgetTokens = opts.memoMaxBudgetTokens ?? 400;
  let memo:
    | { memo_md: string; version: number; updated_at: string; estimated_tokens: number }
    | undefined;
  if (memoEnabled) {
    try {
      const row = decisionStore.getLatestProjectMemo({
        project_root: projectRoot,
        ...(opts.service_name ? { service_name: opts.service_name } : {}),
      });
      if (row && row.memo_md && row.estimated_tokens <= memoMaxBudgetTokens) {
        memo = {
          memo_md: row.memo_md,
          version: row.version,
          updated_at: row.updated_at,
          estimated_tokens: row.estimated_tokens,
        };
      }
    } catch {
      /* project_memos table missing on legacy DB — silently skip */
    }
  }

  // Token budget for the stable region: ~350 tokens is the soft ceiling.
  // When topics push us over, drop lowest-priority conventions one at a
  // time. We never drop architecture/stats/project — those are the always-
  // cacheable identity bits.
  const STABLE_TOKEN_CEILING = 350;
  // When a memo is present, drop architecture + conventions from the stable
  // region. Mirror the same arrays here so the closure below can read them.
  const stableConventions = memo ? [] : [...conventions];
  const stableArchitecture = memo ? [] : architecture;
  const buildStable = () => ({
    project: {
      name: path.basename(projectRoot),
      root: projectRoot,
    },
    conventions: stableConventions,
    architecture: stableArchitecture,
    stats: {
      total_active: stats.active,
      total_decisions: stats.total,
      sessions_mined: minedCount,
      sessions_indexed: indexedSessions.length,
      by_type: stats.by_type,
    },
    ...(topics ? { topics } : {}),
    ...(memo ? { memo } : {}),
  });
  const stableTokens = () => Math.ceil(JSON.stringify(buildStable()).length / 4);
  while (stableTokens() > STABLE_TOKEN_CEILING && stableConventions.length > 0) {
    stableConventions.pop();
  }

  const result: WakeUpSplit = {
    stable: buildStable(),
    dynamic: {
      recent_decisions,
      in_progress,
    },
    estimated_tokens: 0,
    _cache_hint: {
      inject_stable_into: 'system_prompt',
      inject_dynamic_into: 'user_message',
      rationale:
        'Stable content is provider-cacheable; dynamic content changes per-turn and must not bust the system-prompt cache.',
    },
  };

  // Rough token estimation (1 token ≈ 4 chars of JSON).
  const jsonSize = JSON.stringify(result).length;
  result.estimated_tokens = Math.ceil(jsonSize / 4);

  return result;
}
