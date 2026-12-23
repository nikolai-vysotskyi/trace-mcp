---
noindex: true
---

# Decision-memory quality: dedupe, rank, and compact decisions for relevant context

Wave 5 adds a deterministic quality layer over the existing `decisions` table.
It collapses near-duplicates, detects contradictions and staleness, ranks by a
confidence/freshness/relevance composite, validates code links, and formats
decisions as compact prompt lines. There is no LLM call, no new table, no
schema migration, and no change to the legacy query ordering contract unless a
caller opts in (`queryDecisions({ curate: true })`). The one default-path
change is search *matching*: plain-text search uses relaxed OR + safe prefix
matching (it still returns results in the documented order).

Everything is implemented in `src/memory/**` and tested in `tests/memory/**`.

## What changed

| Piece | File | Notes |
|---|---|---|
| Pure curation heuristics | `src/memory/decision-curation.ts` (new) | similarity, contradiction claims, staleness, ranking, curation, prompt formatting, `buildDecisionPromptContext` |
| Code-link validation | `src/memory/decision-link-validation.ts` (new) | path containment, on-disk existence, symbol-id sanity, fail-open |
| Persistence ops | `src/memory/decision-store-curation-ops.ts` (new) | merge / resolve / stale census; additive methods on `DecisionStore` |
| Search relevance + curated query | `src/memory/decision-store-query-ops.ts` | plain-text search matches with relaxed OR + safe prefix; `curate: true` adds a bm25 pool + JS relevance/quality rerank; default ordering contract unchanged |
| Query opt-in flag | `src/memory/decision-types.ts` | `DecisionQuery.curate?: boolean` (default `false`) |
| Read-path curation | `src/memory/wake-up.ts`, `src/memory/enrichment.ts` | wake-up (flat + split), impact/task/resume surfaces dedupe, drop stale/noise, rank |
| Summary compaction | `src/memory/decision-index.ts` | `summarizeContent` now shares the word-boundary compactor |
| Store surface | `src/memory/decision-store.ts` | `findNearDuplicateDecisions`, `mergeNearDuplicateDecisions`, `findContradictions`, `resolveContradictions`, `findStaleDecisions` |

### Behaviour added

- **Near-duplicate detection + safe merge.** Title/content similarity over
  stemmed tokens after boilerplate stopword removal (`Use`/`Adopt`/`Prefer`…),
  union-find grouping, never grouping contradictory pairs (and re-validating
  each duplicate against the canonical row so a transitive chain cannot carry a
  contradiction into a group), and a numeric-token guard so `Node 20` and
  `Node 22` are never merged. Canonical selection: manual > approved > auto >
  mined, then confidence, content length, hits, recency. Merge unions unique
  sentences and tags, then invalidates (never deletes) duplicates. Dry-run by
  default (`dry_run: false` applies); manual/approved duplicates are protected
  unless `include_manual: true`.
- **Contradiction detection.** Deterministic parsing of title choice claims
  (`Use X over Y`, `Switch from X to Y`, `Drop X in favour of Y`, negation
  prefixes `Avoid`/`Never`/`Do not`…) plus anchor/context conflict rules.
  Negated claims are normalized to rejections, so `Avoid MySQL for JSONB` is
  consistent with `Use PostgreSQL over MySQL for JSONB` and only conflicts with
  a row that explicitly chooses MySQL. Confidence-scored pairs with `negation`,
  `opposing_choice`, `choice_conflict`, `anchor_conflict` reasons.
  `resolveContradictions` is a dry-run by default and never invalidates manual
  or approved rows unless `include_manual: true`.
- **Staleness assessment.** Hard-stale reasons (`expired`, `low_confidence`,
  `low_quality` mined/auto, `code_stale`, `invalid_link`, `superseded`) are
  dropped from curated context; age alone is soft (`aged`, reported on request
  but not dropped).
- **Code-link validation.** `unlinked`, `ok`, `invalid_symbol`, `invalid_path`,
  `path_escape`, `file_missing`, plus forwarded `symbol_missing` /
  `code_changed` annotations. Fail-open: FS/index errors never mark a decision
  stale, and a missing project root never produces `file_missing`.
- **Ranking.** Composite score:
  provenance × confidence × freshness (180-day half-life, floored at 0.45) ×
  optional recall heat × lexical relevance × link health × staleness penalty;
  deterministic tie-breakers (provenance, confidence, recency, id).
- **Query relevance.** Search terms are matched with a relaxed OR form and
  safe alphanumeric terms of 4+ chars are prefix-matched (`"argon2"*`).
  `queryDecisions({ search })` (default, no `curate`) keeps the documented
  ordering contract — provenance, then `valid_from DESC` / `created_at DESC`,
  or computed heat for `order_by: 'heat'`. `queryDecisions({ search, curate:
  true })` bm25-prefilters a bounded pool and reranks in JS by lexical
  coverage + confidence/freshness/provenance/link-health quality. The same
  relevance ranking drives the curated wake-up and enrichment surfaces.
- **Concise prompt formatting.** `formatDecisionLine` /
  `buildDecisionPromptContext` emit `#id [type] title — summary
  (link; conf)` lines with a token budget and word-boundary truncation;
  `enrichment.ts` and `wake-up.ts` continue to emit `CompactDecision`.

### Tunables (defaults)

| Knob | Default | Where |
|---|---|---|
| Near-duplicate similarity | `0.8` | `findNearDuplicateGroups` / `MergeNearDuplicatesOptions.min_similarity` |
| Contradiction min confidence | `0.6` | `findContradictionPairs` / `contradictionMinConfidence` |
| Soft age threshold | `365` days | `assessDecisionStaleness.staleAfterDays` |
| Low-confidence threshold | `0.45` | `assessDecisionStaleness.lowConfidenceThreshold` |
| Freshness half-life | `180` days | `computeDecisionQualityScore` |
| Analysis scan cap | `2000` rows, hard cap `5000` | `CurationScopeOptions.limit` |
| Curated query pool | `max((limit+offset)×4, 50)` capped `1000` | `queryDecisions({ curate: true })` |
| Curated search rerank pool | `max((limit+offset)×5, 100)` capped `1000` (bm25-ordered) | `queryDecisions({ search, curate: true })` |

## Measurements

All numbers are deterministic and reproducible from the committed fixtures.

### 1. Retrieval benchmark (16 labelled queries, FTS5-only path)

Run: `tests/memory/decision-retrieval-benchmark.test.ts` (the `ftsRank` ranker
calls `queryDecisions({ search, curate: true })`, the same curated relevance
path the curated surfaces use). The tracked benchmark fixture is shared with
`scripts/decision-retrieval-bench.mjs`, which reports the uncrated default.

| Metric | Before (escaped-AND) | After (Wave 5 curated relevance path) |
|---|---:|---:|
| recall@1 | 0.656 | **0.875** |
| recall@3 | 0.656 | **1.000** |
| recall@5 | 0.656 | **1.000** |
| MRR | 0.750 | **1.000** |

The before numbers were the `TRA-1619A` baseline where a multi-term query used
implicit AND and one absent word zeroed recall. Relaxed OR + prefix matching +
quality rerank close that gap on the tracked corpus. The default uncrated
`queryDecisions({ search })` keeps the documented provenance/recency ordering,
so its recall is lower than the curated numbers above. The benchmark test
floors were re-baselined in the same change (`recall@1 ≥ 0.85`, `recall@3/5 ≥
0.95`, `MRR ≥ 0.95`), deliberately below the measured values so they catch
regressions rather than overfit.

### 2. Quality fixture (21 rows, 9 relevance queries, fixed `QUALITY_NOW`)

Fixture: `tests/memory/fixtures/decision-quality-corpus.ts`
Tests: `tests/memory/decision-curation.test.ts`
(9 clean canonical rows, 3 near-duplicates, 6 contradiction losers across 9
labelled pairs, 3 stale/noisy rows.)

| Metric | Raw candidates | Curated | Change |
|---|---:|---:|---|
| Candidate precision (clean / total) | 9/21 (0.429) | 9/9 (1.000) | +0.571 |
| Duplicate rate | 3/21 (0.143) | 0/9 (0.000) | −0.143 |
| Contradiction detection precision | — | 1.000 | — |
| Contradiction detection recall (9/9 pairs) | 0 | 1.000 | +1.000 |
| Relevance MRR (9 labelled queries) | 0.314 | 1.000 | +0.686 |
| Relevance P@1 | 0.111 | 1.000 | +0.889 |
| Context tokens (raw JSON of 21 rows → curated context) | 3,722 | 397 | **−89.3%** |
| Tokens, survivors only (JSON → compact lines) | 1,633 | 369 | **−77.4%** |

Curated drop breakdown at `maxItems = 8`: duplicates 3, stale 3 (1
`low_confidence`, 1 `low_quality`, 1 `aged+expired`), contradicted 6, overflow 1.
Token counts use `gpt-tokenizer` from the committed test (exact, not a
chars/4 estimate). The relevance baseline is the legacy provenance-then-recency
ordering over the same survivor set.

### 3. Store + read-path integration

`tests/memory/decision-store-curation.test.ts` verifies merge dry-run vs apply,
idempotency, history preservation via `valid_until`, contradiction dry-run
default and manual/approved protection, `findStaleDecisions` reasons and
`include_aged`, the byte-level difference between default and `curate: true`
queries, and that wake-up (flat + split) withholds duplicates, noise and
contradiction losers.

## Compatibility and migration

- **No schema change.** No columns, tables, indexes or migrations are added.
  All operations read existing columns and write through the existing
  `updateDecision` / `invalidateDecision` surface; invalidation sets
  `valid_until` and keeps history.
- **Opt-in read-side curation.** `queryDecisions({ curate: true })` is new;
  omitting `curate` keeps the previous ordering semantics — including for
  search (`provenance, valid_from DESC` / `created_at DESC`, or heat). Only
  `curate: true` replaces the order with relevance/quality ranking, and only
  the curated search path uses the bm25 prefilter pool.
- **Search matching change (intentional, measured above).** Every plain-text
  `search` matches with the relaxed OR form and safe prefix matching instead
  of implicit AND, so one absent word no longer zeroes recall. This changes
  *which* rows match for the default path; it does not change their order.
- **Additive store API.** The five curation methods are new; existing method
  signatures are unchanged.
- **Fail-open link checks.** Missing roots, missing indexes, and FS errors
  never mark rows stale, so fixtures and remote stores keep working.

## Risks and mitigations

| Risk | Mitigation |
|---|---|
| Heuristic false positives on near-dupes / contradictions | Conservative claim parsing; requires explicit opposing tokens, negation polarity, or context overlap; numeric-token guard; contradiction pairs never merged; canonical selection prefers manual/approved; tests assert 0 conflicts across unrelated subjects. |
| Aggressive auto-invalidation | `mergeNearDuplicateDecisions` is an explicit maintenance call; `resolveContradictions` defaults to `dry_run: true` and protects manual/approved rows; duplicates are invalidated, not deleted. |
| Prefix broadening returns looser matches | Prefix only for 4+ alphanumeric terms; bounded bm25 pool; lexical-coverage rerank; benchmark floors guard recall/MRR. |
| O(n²) duplicate/contradiction scans on large stores | Analysis loads at most 2000 rows (cap 5000) scoped by project/type; query pools are bounded before curation. The scan is `id ASC`, so on stores above the cap the oldest rows are analysed and newer rows wait for a narrower scope — callers should pass `project_root`/`type`. |
| Curated search outranks on quality rather than recency | Only `curate: true` replaces the order; the default path keeps the documented provenance/recency/heat ordering. |
| Relaxed OR search returns extra rows | Matches only within the requested filters; default results keep their documented order, and `curate: true` ranks relevance first. |
| Freshness demoting old-but-correct decisions | Freshness floored at 0.45; age alone is soft (never dropped); provenance/confidence dominate. |
| Code-link checks on non-local / fixture stores | Validation is fail-open and only stats when the project root exists. |

## Non-goals

- No LLM-assisted consolidation in this wave (`decision-consolidator.ts` stays
  as the opt-in semantic path).
- No changes to retrieval/scoring/intent modules, hooks, clients, apps, or CI.
- No automatic background job; curation runs on read paths and via explicit
  maintenance methods.
