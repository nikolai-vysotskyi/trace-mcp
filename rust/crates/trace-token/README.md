# trace-token

Token-aware context economy for trace-mcp: a zero-runtime-dependency Rust
library for deterministic token estimation, budgeted section packing,
near-duplicate snippet collapse, citation retention, cache-friendly ordering,
truncation with continuation metadata and usage receipts.

- **Runtime dependencies:** none (only `std`). Dev-only: `criterion` (already in
  the workspace) for benchmarks.
- **Network / downloads:** none.
- **Determinism:** every API is a pure function of its inputs; no floats, no
  randomized hashing, no clocks, no environment reads.
- **Safety:** `#![forbid(unsafe_code)]`, no panics on malformed input.

## Modules

| Module | Purpose |
|--------|---------|
| `tokens` | `estimate_tokens` fixed-point estimator, FNV-1a helper |
| `budget` | `TokenBudget`, `AllocationRequest`, `allocate_budget` (weighted largest-remainder) |
| `pack` | `pack_context`: canonical ordering, allocation, truncation, citation rendering, continuation metadata |
| `dedupe` | `collapse_snippets`: exact/near-duplicate collapse with bottom-k MinHash sketches and citation merge |
| `citation` | `Citation` (`path:line` / `path:start-end`), deterministic sort/dedupe/render |
| `truncate` | `fit_text`, `truncate_response`, `split_text`, `Continuation` |
| `receipt` | `UsageReceipt`: input/packed/cached/saved estimates and counters |

## Token estimation method and limits

Exact BPE tokenization needs a model vocabulary table and often a download, so
this crate uses a deterministic fixed-point rule set instead. The text is walked
once by Unicode scalar value and each scalar contributes units of `1/16` token
(`UNITS_PER_TOKEN = 16`); the total is rounded **up** to whole tokens.

| class | examples | units | nominal tokens |
|-------|----------|-------|----------------|
| ASCII word | `a-z A-Z 0-9 _` | 4 | 1/4 (≈4 chars/token) |
| ASCII whitespace | space, tab, `\r`, `\n` | 2 | 1/8 |
| ASCII punctuation/other | `{}()[];:.,"'-=+*/` | 6 | 3/8 |
| combining mark / joiner | U+0300..U+036F, ZWJ, variation selectors | 2 | 1/8 |
| non-CJK letter/symbol | Cyrillic, Greek, Arabic, etc. | 8 | 1/2 |
| CJK / Hangul / kana / full-width | 汉字, 한글, かな, 全角 | 16 | 1 |
| emoji | 😀, 🚀, flags, pictographs | 32 | 2 |

Properties (covered by unit and property tests):

- Empty text → `0`; any non-empty text → at least `1`.
- **Monotonic**: appending text never lowers the estimate (all weights > 0).
- **Subadditive**: `estimate(a + b) <= estimate(a) + estimate(b)` (ceil is
  subadditive), which is what lets packing bound a document by summing parts.
- **O(n) time, O(1) memory, 0 allocations**.

Limits (it is an estimate, not a tokenizer):

- Typical error vs BPE tokenizers on mixed English prose/code is roughly
  ±20–30%; drift is largest for minified JSON, base64/hex blobs, long digit
  runs, dense punctuation runs and deeply indented code.
- CJK is billed 1 token per character (some vocabularies merge common bigrams).
- Emoji ZWJ sequences and skin-tone modifiers bill each code point separately.
- Tokenizer-specific vocabulary behaviour (identifier splitting, camelCase) is
  not modelled.
- For strict provider ceilings keep headroom (e.g. pack to 90–95% of the limit).
  Estimates are meant for relative budgeting, allocation, truncation and
  receipts where deterministic offline behaviour matters most.

## Budget allocation

`allocate_budget(budget, requests)`:

1. Each request must have `weight >= 1`, `min_tokens <= max_tokens`, and a
   unique key; the sum of `min_tokens` must fit the budget.
2. Every request first receives its `min_tokens`.
3. The remainder is shared in proportion to `weight` using integer
   largest-remainder rounding (Hamilton method) with ties broken by request
   index, capped per request at `max_tokens`.
4. Leftover that nobody can take (every request capped) is reported as
   `unallocated`.

Arithmetic is `u128`/checked; overflow is reported as `BudgetError::Overflow`,
never a panic. Allocation is exact, deterministic and independent of input
shuffling once orders are canonicalized.

## Packing: order, rendering, truncation, continuation

`pack_context(PackRequest { budget, sections })` runs:

1. **Validate**: non-empty keys without control characters, unique keys,
   `weight >= 1`; citations are sorted and deduplicated.
2. **Canonical order** by `(kind rank, key)`: `system(0) → instructions(1) →
   files(2) → evidence(3) → other(4) → query(5)`. Keys break ties, so output is
   invariant to input order. `system`/`instructions`/`files` form the cacheable
   stable prefix; `evidence`/`other`/`query` are volatile.
3. **Reserve fixed overhead** per section (`[kind:key]\n` header, `cite: ...\n`
   footer, and a conservative 1-token separator for non-empty bodies) as that
   section's `min_tokens`. If minimums do not fit, sections are dropped lowest
   `priority` first (ties: later canonical section). Dropped sections are
   recorded with their citations and estimated tokens in
   `PackedContext::dropped` and `continuation.dropped_sections`.
4. **Allocate in two stages** so volatile content can never disturb the stable
   prefix:
   - The cacheable group (`system`/`instructions`/`files`) first receives a
     group share of the remaining budget proportional to the summed group
     weights, `W_stable / (W_stable + W_volatile)` (two-group largest
     remainder, ties favouring the stable group), split among its sections by
     `allocate_budget` within `[min_tokens, max_tokens]`.
   - Volatile sections then receive everything the stable group did not use,
     again via `allocate_budget` by weight within `[min_tokens, max_tokens]`.
   - Changing a volatile body (for example replacing a short query with a long
     one) therefore cannot alter the stable allocation: the cached prefix stays
     byte-identical and `PackedContext::prefix_fingerprint()` (FNV-1a 64) is
     unchanged, even under budget pressure. When a volatile section hits its
     cap, the unused budget is left unallocated rather than spent on the stable
     prefix.
5. **Fit** each body with `fit_text`. Citations are rendered after the body even
   when it was truncated, so evidence is retained.
6. **Receipt** the outcome in `UsageReceipt`; continuation metadata lists
   dropped sections, truncated sections and `omitted_tokens`.

Rendered section format:

```text
[system:base]
You are a precise code assistant.
[files:src/auth.rs]
pub fn login(user: &str) -> bool {
    validate(user)
}
cite: src/auth.rs:10, src/auth.rs:10-13
[query:q]
Where is login validated?
```

Guarantees (asserted in tests and property tests):

- `estimate_tokens(packed.text) == packed.tokens <= budget`.
- Every input section is either rendered or listed in `dropped` (empty sections
  are reported with `DropReason::Empty`, budget casualties with
  `DropReason::Budget`).
- Reordering input sections, or repeating the call, produces identical
  `text`, `sections`, `dropped`, `continuation` and `receipt`.
- Changing only volatile bodies (same section keys, kinds, weights and
  citations) keeps the cacheable prefix byte-identical, with identical
  `cached_prefix_tokens` and `prefix_fingerprint()`, at any budget (including
  budgets small enough to truncate files; covered by pressure regression tests
  with short vs long queries).

### Truncation and splitting

`fit_text(text, max_tokens)` returns the longest deterministic prefix with
`tokens <= max_tokens` and picks the cut in this order:

1. a line boundary (`\n`) if it keeps at least half the units of the raw fit,
2. a whitespace boundary under the same retention rule,
3. an exact Unicode scalar boundary.

It never splits a scalar. The fitting cut stops as soon as the budget is
exhausted, while `omitted_tokens` is exact and walks the omitted suffix once
(O(n) in the input overall). The returned `Continuation { next_byte,
omitted_bytes, omitted_tokens, boundary }` resumes with
`continuation.resume(original)`. `split_text(text, budget)` chunks text into
`tokens <= budget` slices whose concatenation equals the input. Splitting is
all-or-nothing: it returns `SplitError::BudgetTooSmall` (with `required_tokens`
for the scalar that could not fit, which need not be the input's first scalar)
and no partial chunks when any scalar in the text costs more than the budget.

## Near-duplicate collapse and citation retention

`collapse_snippets(snippets, &DedupeConfig)` normalizes each body to lowercase
alphanumeric runs separated by single spaces and builds a deterministic bottom-k
MinHash sketch of character 4-gram shingles (FNV-1a, sorted smallest hashes,
`sketch_size` in `1..=4096`, default 128). Similarity is the Jaccard ratio of
the sketches, compared in integer per-mille against `similarity_milli`
(`1..=1000`, default 850).

- First occurrence wins; candidates come from an inverted sketch index and are
  checked in representative order, so output is deterministic.
- Duplicates merge into the representative: citations are unioned, sorted,
  deduplicated and kept even when the body is dropped; merged ids are recorded
  in `merged_ids`; `occurrences` counts the group.
- Bodies with no normalized content (empty or punctuation-only) collapse only
  with each other.
- `CollapseStats` reports inputs, kept/collapsed counts, citations in/out and
  `estimated_tokens_saved`.

This is deterministic bounded-memory similarity, not semantic equivalence:

- A very short sentence with a swapped word can score below the 0.85 default
  and stay separate (covered by a test).
- **Punctuation is stripped by normalization, so code snippets that differ only
  in operators or punctuation can be merged.** For example
  `if (a < b) { x = a + b; }` and `if (a > b) { x = a - b; }` both normalize to
  `if a b x a b` and collapse. No citation is lost (both ranges are merged onto
  the representative), but only the first body is rendered. For code where
  operator-level differences matter, raise `similarity_milli`, pre-filter
  snippets, or disable collapse for that content.

## Usage receipts

`UsageReceipt` records `input_tokens` (sum of full section renders),
`packed_tokens`, `cached_prefix_tokens`, `saved_tokens()` (saturating
`input - packed`), `dedupe_saved_tokens` (informational; fill it with
`with_dedupe_stats(&collapse_result.stats)` so only removed duplicate bodies
are counted), section counters (`sections_in/out/dropped/truncated`), citation
counters (`citations_in/kept/omitted`), `prefix_fingerprint`, and integer
per-mille ratios `saved_ratio_permille()` / `cache_hit_ratio_permille()`.
`Display` / `render()` emits one stable line:

```text
input=9567 packed=3577 saved=5990 ratio_permille=626 cached=2808 uncached=769 dedupe_saved=0 sections=193/193 dropped=0 truncated=193 citations=190/190 citations_omitted=0 ratio_cached_permille=785 prefix=6c42032764f5d413
```

## Benchmarks and measurements

Harnesses (no downloads; deterministic fixtures):

- `benches/economy.rs` — criterion benchmarks (`cargo bench -p trace-token --bench economy`).
- `benches/alloc_profile.rs` — dependency-free wall-clock + global-allocator
  counter harness (`cargo bench -p trace-token --bench alloc_profile`).

Measured locally on macOS (Apple Silicon), Rust 1.100.1, `bench` profile;
figures are indicative — re-run on your machine:

| operation | fixture | time | allocs/op |
|-----------|---------|------|-----------|
| `estimate_tokens` | 195,780 B mixed code | ~0.21–0.22 ms | 0 |
| `estimate_tokens` | 280,000 B mixed unicode | ~0.19–0.20 ms | 0 |
| `fit_text` | 1.58 MB text, budget 1000 | ~2.2 ms | 0 |
| `split_text` | 1.58 MB text, budget 1000 | ~3–4 ms | 8 |
| `collapse_snippets` | 400 snippets (5 variants) | ~1.6–2.5 ms | 5,368 |
| `pack_context` | 193 sections, budget 4000 | ~0.27–0.33 ms | 3,525 |

Sanity outputs from the profile harness: collapsing 400 mixed snippets leaves
22 representatives and avoids ~8,898 estimated tokens; packing 193 sections
(9,567 input tokens, 190 citations) into a 4,000 budget renders 3,577 tokens
with 2,808 in the cacheable prefix (78.5%) and retains all 190 citations.

Throughput: estimation runs at roughly 0.9–1.5 GB/s with zero allocations; the
per-section allocation cost of `pack_context` is dominated by the owned strings
and citation vectors it must clone into the result.

## Tests

```bash
cd rust
cargo test -p trace-token
cargo clippy -p trace-token --all-targets -- -D warnings
cargo fmt --all -- --check
cargo bench -p trace-token --bench alloc_profile
```

Coverage (104 tests: 68 unit, 13 edge, 9 property, 9 snapshot, 5 doc):

- Unit tests in each module (weights, budget errors, allocation edge cases,
  truncation boundaries, dedupe config/merge, receipt ratios/stats, pack
  ordering, error paths and a query-pressure prefix-stability regression).
- `tests/token_economy_properties.rs` — fixed-seed SplitMix64 property tests
  (no external crates): monotonicity/subadditivity, prefix/resume round-trips,
  split round-trips, allocation invariants, pack budget/order invariance,
  collapse determinism and citation/id conservation, receipt ratio bounds.
- `tests/token_economy_snapshots.rs` — pinned estimator weights, truncation
  boundaries and offsets, split chunks, compact pack rendering, receipt string,
  and cache-stable prefix under query changes and budget pressure (including
  the short-vs-long query regression).
- `tests/token_economy_edges.rs` — empty inputs, invalid budgets (zero,
  insufficient, overflow, inverted ranges), tiny budgets, malformed keys,
  unicode keys and ZWJ/combining/flag emoji, citation-only sections, extreme
  weights and line numbers, ~3.1 MB inputs, 2,000-section packing under budget
  pressure, dedupe config boundaries.

## Integration notes (for trace-mcp)

This crate is additive and not yet wired into `trace-mcp`/`trace-ai`; it
deliberately has no dependencies on other workspace crates so callers can adopt
it incrementally.

Suggested wiring:

1. **MCP tool responses** (`trace-mcp`): when a tool (search/outline/context)
   produces text or sections, estimate with `estimate_tokens`; if the result
   exceeds the caller's budget (new optional `max_tokens` input), split or
   truncate with `truncate_response` / `split_text` and attach
   `Continuation` fields (`next_byte`, `omitted_tokens`, `boundary`) so an agent
   can request the next slice.
2. **Context assembly**: feed system prompt, instructions, file snippets and
   evidence as `Section`s into `pack_context`. Weights split budget within the
   stable group and between the stable and volatile groups
   (`W_stable / (W_stable + W_volatile)`), so raising weights on
   system/instructions/files shifts budget to the cacheable prefix; `priority`
   decides what is dropped first when minimums do not fit. Volatile sections
   (evidence/query) always receive whatever budget the stable group leaves.
3. **Dedupe**: run `collapse_snippets` on search hits/snippets before packing;
   convert surviving entries with `Section::from_snippet` so merged evidence
   citations are rendered.
4. **Receipts**: return `UsageReceipt` (or `render()`) alongside tool output
   and reuse `prefix_fingerprint()` to confirm prompt-cacheable prefixes stay
   stable between turns; keep volatile `Query` sections last (automatic) so the
   cached prefix is untouched when only the question changes.
5. **Determinism**: safe to snapshot in contract tests; all strings are stable
   for a given input.

Known limits / follow-ups:

- Estimation is heuristic (see above); if exact provider counts become
  required, add an optional pluggable counter behind a feature flag while
  keeping this estimator as the deterministic default.
- Packing leaves at most a few tokens unused because each content section
  reserves a conservative separator token, and it may leave more unused when a
  capped volatile section cannot absorb its share (budget is never spent on the
  stable prefix to preserve cache-prefix stability).
- Near-duplicate detection is shingle-based; semantic dedupe would be a separate
  layer.
- A `no_std`/allocation-optional variant was not attempted.
