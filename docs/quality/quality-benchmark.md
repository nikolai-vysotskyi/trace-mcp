---
noindex: true
---

# Context quality and token economy benchmark

A deterministic benchmark for whether trace-mcp hands an agent the right code
and decisions, with real evidence, at what token cost and latency. Both the
TypeScript server and the Rust engine are measured through the same MCP stdio
protocol on a clean snapshot of this repository at commit `5602c1d6`
(`trace-mcp@5602c1d6`). The committed dataset and raw output live in
`benchmarks/quality/` (`dataset.json`, `baseline.json`); operational commands
and the metric contract are in
[`benchmarks/quality/README.md`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/quality/README.md).

There is no LLM judge. Each of the 20 tasks carries curated ground truth —
literal `symbol_id`s, repo-relative file paths, source substrings, or seeded
decision titles — and scoring is mechanical.

## Baseline (2026-12-23, `5602c1d6`)

Environment: `darwin-arm64`, Node `v22.22.2`, exact `gpt-tokenizer`
`o200k_base` token counts. TS index ready in 11.5 s (background full index);
Rust index built in 1.9 s; 4/4 seeded decisions approved on both engines; 20/20
tasks returned `ok` on both. `—` means the category has no task of that metric.

| Group | ok/tasks | Evidence recall | Source grounded | Citation valid | P@k | MRR | p50 ms | p95 ms | Mean out tok | Total out tok |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| ts · overall | 20/20 | 96.3% | 100.0% | 100.0% | 81.7% | 91.7% | 8.3 | 79.3 | 5,030 | 100,609 |
| ts · find_symbol | 3/3 | 100.0% | 100.0% | 100.0% | — | — | 6.8 | 13.2 | 16,081 | 48,243 |
| ts · search_relevance | 4/4 | 100.0% | — | 100.0% | 63.3% | 83.3% | 4.7 | 10.3 | 366 | 1,465 |
| ts · explain_impact | 3/3 | 100.0% | — | 100.0% | — | — | 79.3 | 83.3 | 4,358 | 13,073 |
| ts · context_for_change | 3/3 | 100.0% | 100.0% | 100.0% | — | — | 4.1 | 5.3 | 4,292 | 12,875 |
| ts · task_context | 3/3 | 75.0% | — | 100.0% | — | — | 9.7 | 13.6 | 7,890 | 23,671 |
| ts · decisions_memory | 4/4 | 100.0% | — | 100.0% | 100.0% | 100.0% | 27.7 | 28.2 | 321 | 1,282 |
| rust · overall | 20/20 | 79.4% | 100.0% | 100.0% | 100.0% | 91.7% | 1.7 | 18.3 | 4,516 | 90,314 |
| rust · find_symbol | 3/3 | 100.0% | 100.0% | 100.0% | — | — | 0.7 | 2.5 | 16,075 | 48,226 |
| rust · search_relevance | 4/4 | 100.0% | — | 100.0% | 100.0% | 83.3% | 0.5 | 1.1 | 417 | 1,667 |
| rust · explain_impact | 3/3 | 60.0% | — | 100.0% | — | — | 18.3 | 19.2 | 2,260 | 6,779 |
| rust · context_for_change | 3/3 | 94.4% | 100.0% | 100.0% | — | — | 0.3 | 0.7 | 4,260 | 12,779 |
| rust · task_context | 3/3 | 8.3% | — | 100.0% | — | — | 4.2 | 5.1 | 6,558 | 19,673 |
| rust · decisions_memory | 4/4 | 100.0% | — | 100.0% | 100.0% | 100.0% | 1.9 | 2.5 | 298 | 1,190 |

Input tokens are small for every task (333 total per engine across all 20
tasks) because the tool arguments are short; the economy story is entirely in
the output payloads.

## What is measured, and how ground truth was built

Twenty tasks across six categories, targeting real code in this repository:

| Category | Tasks | Ground truth |
| --- | --- | --- |
| `find_symbol` | `get_symbol` on `IndexingPipeline` (class, ~3,000-line body), `resolveSymbolFlexible`, `DecisionStore` | symbol id, defining file, literal source-body lines |
| `search_relevance` | `search` for `IndexingPipeline`, `DecisionStore`, `estimateTokens`, `getContextBundle` | relevant set = primary symbol + its member methods (`<id>::` prefix); two or three same-name `estimateTokens` definitions are relevant with the shared utility as primary |
| `explain_impact` | `get_change_impact` for `resolveSymbolFlexible`, `estimateTokens`, `DecisionStore` | curated direct callers/importers verified in source (e.g. four importers of `estimateTokens`, six importers of `DecisionStore`), plus the same-file wrapper for `resolveSymbolFlexible` |
| `context_for_change` | `get_context_bundle` (`output_format: "markdown"`) for `resolveSymbolFlexible` + callers, `getContextBundle`, `estimateTokens` | primary symbol, primary/caller files, body substrings as rendered in markdown bundles |
| `task_context` | `get_task_context` for bundle token budget, branch-agnostic decision queries, incremental indexing | curated implementation/test files in `src/` and `tests/` |
| `decisions_memory` | `query_decisions` by search text, linked `symbol_id`, tag, and another search text | four decisions seeded via `remember_decision` (WAL mode, markdown bundles, search ranking, incremental indexing); each query expects one title |

The four decisions are written through the product's own `remember_decision`
tool with `git_branch: null` (branch-agnostic), `service_name: "trace-mcp"`, a
code reference (`symbol_id` or `file_path`), tags, and >200 characters of
content, so both engines approve them (confidence 1.0 and 0.9). Queries pass
`git_branch: "all"`. Nothing is loaded into the databases by hand.

### Metric definitions

- **Evidence recall** — fraction of the task's expected literal evidence items
  found in the response text.
- **Source grounded** — fraction of expected literal source substrings found in
  the response (source-body checks on `get_symbol` / `get_context_bundle`).
- **Citation valid rate** — share of unique structured file locators in the
  response whose path exists in the snapshot; synthetic external placeholders
  are excluded, and a response with no locators yields `null` (not 100%).
- **Precision@k / recall@k** — for search and decision queries with `k=5`;
  search relevance is primary + member methods, decision relevance is the
  expected seeded titles. `min(k, returned)` is the precision denominator.
- **MRR / top-1** — reciprocal rank and top-1 hit of the primary symbol/title
  in the ranked list.
- **Input / output tokens** — exact `o200k_base` counts of the `tools/call`
  arguments JSON and the response text; this matches the tokenizer used by the
  repo's token benchmarks.
- **Latency** — wall-clock ms from writing the JSON-RPC request to reading its
  response over stdio, on a warm index, local process only.

## Reading the numbers

**Both engines return the right primary evidence.** Evidence recall is 100% for
find-symbol, search, decisions, and (TS) impact/bundle categories; citation
validity is 100% wherever a response contains structured locators, meaning
every cited file path existed in the snapshot. Seeded decisions were found by
search, symbol link, and tag on both engines (precision/recall 100%, MRR 100%).

**The gaps between the engines are concrete, not noise:**

1. **Rust misses dependents on small/utility symbols and skips test callers.**
   `get_change_impact` for `estimateTokens` returns `No dependents found` on
   Rust even though four `src/` files import it; TS lists all four. Rust's
   impact output for `resolveSymbolFlexible` omits
   `src/tools/navigation/__tests__/natural-inputs.test.ts` (a direct caller),
   and its context bundle for `resolveSymbolFlexible` with
   `include_callers: true` also omits that test caller. Rust impact evidence
   recall is 60.0% versus 100.0% for TS.
2. **Rust `get_task_context` indexes a wider tree.** TS honors
   `.trace-mcp.json` include globs (`src`, `lib`, `tests`); Rust indexes the
   whole repository, including `rust/`, and surfaces rust/ files for
   task-context queries about TS code. Task-context evidence recall is 8.3% for
   Rust versus 75.0% for TS. This reflects the engine's corpus selection, not
   ranking alone, and is the reason task-context results are not directly
   comparable across engines on this dataset.
3. **TS `search` returns fewer members.** For `IndexingPipeline` and
   `DecisionStore`, Rust returns five member symbols; TS returns the class plus
   non-member matches (3 and 5 results, P@k 33.3% and 20.0% vs 100%). Both put
   the primary symbol first, and both return all three `estimateTokens`
   definitions — but rank the shared utility third (MRR 33.3%).
4. **TS `get_change_impact` costs more latency and tokens for fuller answers.**
   p50 79.3 ms / 13,073 total tokens versus Rust 18.3 ms / 6,779 tokens; TS
   covers the curated dependents, Rust does not.
5. **`get_symbol` payload size dominates the token economy.** Fetching the
   full body of a ~3,000-line class costs ~35k output tokens in a single call.
   The three find-symbol tasks alone are 48.0% (TS) and 53.4% (Rust) of all
   output tokens. Any budget/detail knob aimed at large class bodies has the
   largest single lever in this dataset.
6. **Latency profile.** TS is slower on impact and decision-memory calls
   (TS impact p50 79.3 ms; decision queries p50 27.7 ms versus Rust 1.9 ms)
   while both are single-digit ms on search/bundle lookups after warmup.
   Rust indexing is ~6× faster (1.9 s vs 11.5 s) but the engines index
   different corpora (Rust includes `rust/`).

## Reproducing

```sh
pnpm install
pnpm run build
cargo build --manifest-path rust/Cargo.toml --release -p trace-cli
npx tsx benchmarks/quality/run.ts --snapshot HEAD --out benchmarks/quality/baseline.json
npx vitest run benchmarks/quality/quality-benchmark.test.ts
```

The runner exports `git archive HEAD` to a temp directory and drives both
servers there. It does not run against a linked worktree directly because the
TS server intentionally shares the main checkout's index from a linked
worktree, which would measure the wrong tree. Each engine gets a fresh data
dir; the TS data dir must start empty (a pre-built shared index makes `serve`
seed from it and stay read-only, refusing `remember_decision` writes). The
harness also points `TRACE_MCP_DAEMON_PORT` at a free port with
`TRACE_MCP_NO_DAEMON=1` so a locally running trace-mcp daemon cannot answer the
session from its own registry.

## What this does not prove, and known limits

- **Single run, single machine.** All numbers are one 2026-12-23 run on
  `darwin-arm64` / Node 22.22.2. TS index startup varied 11.5–16.3 s across
  runs. Treat latency as indicative; exact token counts are deterministic for
  the same response text.
- **No LLM evaluation.** Evidence recall, source grounding, and citation
  validity check whether expected facts are present and cited paths exist. They
  do not prove a model would write a better patch from the response.
- **Curated, not exhaustive, impact ground truth.** Impact tasks expect a
  curated subset of direct callers/importers verified in source; they do not
  enumerate the full transitive closure.
- **Engine corpus asymmetry for task context.** TS respects `.trace-mcp.json`
  include globs while Rust indexes the full repository, so task-context recall
  reflects corpus selection first and ranking second.
- **Structural citation validity.** 100% means cited paths exist in the
  snapshot; it does not check that the path is the best edit target.
- **Local stdio only.** Daemon proxy paths, HTTP transport, cold-start
  throttling, and multi-session contention are out of scope.
- **Bundle markdown render formatting.** `get_context_bundle` markdown renders
  function bodies without the `export` keyword; bundle `source_terms` therefore
  use body-level substrings, while `get_symbol` checks use raw source terms.
