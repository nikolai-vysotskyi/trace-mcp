# Benchmarks index

Every benchmark in this repository, what it measures, how to run it, whether it
needs a paid model/API key, and the last recorded result. Most are
deterministic and LLM-free; the few live model studies are marked and are not
run in CI.

**CI note:** deterministic unit/invariant tests under `tests/` and the
benchmark tests `benchmarks/pack/pack.test.ts`,
`benchmarks/oneshot/oneshot-runner.test.ts` and
`benchmarks/oneshot/offline.test.ts` run under `vitest` in CI. Full benchmark
runs (indexing fixtures, building the server/Rust engine, or calling a model)
are manual. Anything marked **Needs API key** is not run in CI.

## One-shot runner and context efficiency

| Benchmark | Measures | How to run | Needs LLM/API key? | In CI? | Last result & headline | Result file |
| --- | --- | --- | --- | --- | --- | --- |
| [`oneshot/`](oneshot/methodology.md) | Tokens (input+output+reasoning), attempts, verify, quality and wall time of `trace-mcp oneshot` vs same-variant WITHOUT baselines on Nokia 3310 (from scratch + Zodchi-style prompt) and an existing Laravel app (understand the code / edit + verify, 16k / 8k packs) | Render committed data: `node benchmarks/oneshot/summarize.mjs` (no LLM). Collecting new runs uses the external harness + `OPENCODE_API_KEY` per [`methodology.md`](oneshot/methodology.md) | Summary: **no**. New measurements: **yes**, paid OpenCode Go / DeepSeek API key | No (data + summary only) | **2026-12-25, rc.10**: Nokia 3310 from scratch n=3 mean **63,790.67** tokens (median 51,311; **96.77%** fewer vs fresh baseline WITHOUT 1,972,823; **97.73%** vs archived 2,804,344; +65.23% above rc.8's 38,606.67 — outlier run and retry); existing Laravel app 16k-pack mean **14,464.67** (**89.07%** fewer; understand 13,441.67 / edit + verify 15,487.67; 8k-pack mean 13,072.33; all four combinations 3/3 eval pass); Nokia 3310 — Zodchi-style prompt **not reported — 0/2 succeeded** (upstream 300 s model timeouts) | [`results-rc10.json`](oneshot/results-rc10.json), [`methodology.md`](oneshot/methodology.md), [`schema.md`](oneshot/schema.md) |
| [`oneshot/offline`](oneshot/run-offline.ts) | Deterministic `trace-mcp oneshot` behaviour and exact o200k prompt tokens over 7 golden scenarios (in-process mock OpenAI-compatible server, temp git fixtures): create/edit/repair/retry/answer, model calls, verify attempts, outcome and changed files | `pnpm exec tsx benchmarks/oneshot/run-offline.ts --check` (no build; local mock only, temp HOME/data, never `~/.trace`); invariant test `pnpm exec vitest run benchmarks/oneshot/offline.test.ts`; re-baseline with `--update` | **No** (mock only; no model/network) | Invariant test yes; `--check` manual | **2026-12-25**: 7/7 ok, 11 model calls, 8 verify attempts, **3,946** prompt o200k tokens; fixed fake provider usage 5,170 prompt / 1,305 completion (270 reasoning) / 6,475 total | [`results-offline.json`](oneshot/results-offline.json), [`offline-thresholds.json`](oneshot/offline-thresholds.json), [`run-offline.ts`](oneshot/run-offline.ts) |
| [`pack/`](pack/README.md) | Exact o200k token decomposition of `get_task_context(mode:"pack")` (plus context/markdown arms), file/evidence recall, budget usage, determinism/packId stability, response-budget auto trimming and per-tool break-even vs measured raw reads across 15 frozen tasks on 2 fixtures | `pnpm run build && pnpm exec tsx benchmarks/pack/run.ts --check`; invariant test: `pnpm exec vitest run benchmarks/pack/pack.test.ts`; re-baseline with `--update` | **No** (no model; exact `gpt-tokenizer`, real stdio server) | Invariant test yes; `--check` manual (needs build) | **2026-12-25**: 15 tasks / 2 fixtures; evidence recall **32/45 (71.1%)**, truncated 1/7, 0 missing required files; budget-bound max unused 0.44%, exact over-budget ≤162 tokens (8.1%); canonical pack **3,136** vs all-source raw **2,818** exact tokens (11.3% larger on the 46-file fixture); auto budget trims 31–65% on 4 heavy tools | [`results.json`](pack/results.json), [`thresholds.json`](pack/thresholds.json), [`README.md`](pack/README.md) |
| [`token-economy/`](token-economy/README.md) | Fixed tool surface, per-tool response tokens, TOON vs JSON, compact schemas, determinism/cache-prefix stability, response budgets/truncation (TS + Rust MCP servers on a 46-file fixture) | `pnpm run build && (cd rust && cargo build -p trace-cli)` then `pnpm exec tsx benchmarks/token-economy/run.ts run --out /tmp/token-economy.json`; `check`, `compare`, `table`; tests `pnpm exec vitest run tests/token-economy-harness.test.ts tests/token-economy-baseline.test.ts` | **No** (exact `gpt-tokenizer`; real stdio servers) | Harness/baseline unit tests in CI; full run manual | **2026-12-23** (`d9ff20a7`): TS minimal surface **9,067** tokens (29 tools), full **39,604** (163 tools), router **1,958**; basket totals TS **30,881** / Rust **26,363** | [`baseline.json`](token-economy/baseline.json), [`thresholds.json`](token-economy/thresholds.json), [`docs/quality/token-economy-benchmark.md`](../docs/quality/token-economy-benchmark.md) |
| [`response-tokens/`](response-tokens/frame.json) | Measured token cost of each tool's actual response, weighted by a real call-volume snapshot (25 tools, ~97% of calls) | `pnpm run build && npx tsx scripts/bench-response-tokens.ts [repoPath]`, then `npx tsx scripts/gen-response-tokens-data.ts`; frame generator `node scripts/gen-response-token-frame.mjs` | **No** (built server + label index; baseline side is an estimate) | Frame test in CI; full measurement manual | **2026-09-21** (`3.31.0`/`76996eb9`; volume read 2026-09-05): 9,040,411 measured vs 27,734,800 baseline → **67.4% fewer** net (68.3% credited; 66.5% including overhead); baseline is estimated | [`call-volume.json`](response-tokens/call-volume.json), [`frame.json`](response-tokens/frame.json), [`tail-snapshot.json`](response-tokens/tail-snapshot.json), [`docs/perf/response-tokens.md`](../docs/perf/response-tokens.md) |
| [`pr-context/`](pr-context/results.json) | PR-review context input tokens/cost over 60 PRs in 6 repos, plus LLM-judged review quality | `npx tsx scripts/bench-pr-context.ts` (clones PR refs; `--limit` smoke); quality: `npx tsx scripts/bench-pr-quality.ts` | Token/cost run: **no LLM** but network/git to clone PRs; quality run: **yes** (Claude CLI / API key) | Script/threshold tests in CI; full runs manual | **2026-12-22** (`3.48.1`/`e5ae1038`): median **13,595 → 1,732** input tokens per PR (**−86.9%**), 0 overflow, 60 PRs. **Quality (2026-09-07)**: understood 65.0% baseline vs 66.7% trace; median output 4,000.5 vs 3,775.5 | [`results.json`](pr-context/results.json), [`quality.json`](pr-context/quality.json), [`symbol-detail.json`](pr-context/symbol-detail.json), [`dataset.json`](pr-context/dataset.json) |
| [`replay/`](replay/queries.jsonc) | Golden retrieval quality (nDCG@10, MRR, Recall@10) for 44 lexical queries across 23 languages | `pnpm replay:check` (update baseline with `pnpm replay:update-baseline`; isolated temp home, no daemon/network) | **No** | Yes (`.github/workflows/replay.yml`) | **2026-12-25**: nDCG@10 **0.9703**, MRR **0.9602**, Recall@10 **1.0000** (3 deliberately ambiguous pins rank > 1) | [`baseline.json`](replay/baseline.json), [`queries.jsonc`](replay/queries.jsonc) |
| [`quality/`](quality/README.md) | Deterministic groundedness/evidence recall, citation validity, P@k/MRR, output tokens and latency for TS + Rust engines on 20 tasks (self-repo snapshot) | `npx tsx benchmarks/quality/run.ts --snapshot HEAD --out benchmarks/quality/baseline.json`; tests `npx vitest run benchmarks/quality/quality-benchmark.test.ts` | **No** (no LLM judge; mechanical ground truth) | Unit/smoke test in CI; full baseline manual (needs build) | **2026-12-23** (`5602c1d6`): TS 20/20 evidence recall **96.3%**, grounded 100%, citation 100%, p50 8.3 ms; Rust 20/20 evidence recall **79.4%**, p50 1.7 ms | [`baseline.json`](quality/baseline.json), [`dataset.json`](quality/dataset.json), [`docs/quality/quality-benchmark.md`](../docs/quality/quality-benchmark.md) |

### Retrieval replay gate

`pnpm replay:check` runs `scripts/replay-eval.ts`. Every invocation creates a
fresh temporary `TRACE_MCP_HOME`, indexes the repo with `.trace-mcp.json` plus
`tests/fixtures/**/*` and `rust/fixtures/languages/**/*` (no daemon), and runs
`search` with `semantic: "off"` (no embedding provider or network).

`queries.jsonc` holds 44 unique pinned lexical queries — TypeScript sources and
fixture apps plus 22 fixture languages (Python, PHP, Ruby, Go, Rust, Java,
Kotlin, C, C++, C#, Swift, Scala, Dart, Elixir, Haskell, Perl, SQL, HTML, EJS,
Astro, Svelte, Vue). Each is scored by substring against returned symbol_ids.
Most anchor a unique symbol; `COUNTER`, `validate` and `Scoped` deliberately pin
a target that currently ranks below a higher-scoring same-word symbol, so the
baseline is not flat 1.0.

`baseline.json` records aggregate nDCG@10, MRR, Recall@10, query count, package
version, commit and generation time. The gate fails when any aggregate metric
drops more than **2% relative** to that baseline. Refresh it only on a deliberate
retrieval change with `pnpm replay:update-baseline`.

`.github/workflows/replay.yml` runs the gate on PRs, master pushes,
`merge_group` and manual dispatch. It is separate from `eval.yml` (the CLI
`eval run --dataset default --check-baseline` baseline) and does not change
`ci.yml`'s `ci-gate` aggregation.

## Decision gates and corpus studies (no API needed unless marked)

| Benchmark | Measures | How to run | Needs LLM/API key? | In CI? | Last result & headline | Result file |
| --- | --- | --- | --- | --- | --- | --- |
| [`skeleton-gate/`](skeleton-gate/README.md) | Whether structural-unit selection can meet the recall gate on Read/Bash output compression | `python3 benchmarks/skeleton-gate/extract.py` (private transcript corpus, not committed) then `pnpm exec tsx benchmarks/skeleton-gate/eval.ts`; `footprint.ts` for cost | **No** | No | **2026-09-04** (TRA-861): structural units **62.3%** recall at **53.2%** cut vs gate 85% at ≥50% → fails; oracle ceiling 16.7% cut | [`README.md`](skeleton-gate/README.md) |
| [`codemod-mechanical-share.md`](codemod-mechanical-share.md) | Share of real Edit payloads that are exact tree transforms (expressible) and repeated enough to pay off | `node scripts/codemod-corpus-audit.mjs` (needs local `~/.claude/projects`) | **No** | Classifier pinned by a CI test; full audit manual | **2026-09-05**: expressible **14.5%**, payoff **0.8%** vs 30% gate (2,766 transcripts, 8,843 edits) | [`codemod-mechanical-share.md`](codemod-mechanical-share.md) |
| [`mirror-prompt-cache.md`](mirror-prompt-cache.md) | Whether Read/Bash output mirrors invalidate the prompt cache; cache-write impact | `node scripts/mirror-cache-continuity.mjs ~/.claude/projects` (transcript corpus); live A/B needs Claude Code | Corpus: **no**; live A/B: **yes** | No | **2026-09-05**: mirrors cut cache writes by **95%**, no prefix invalidation across 2,746 sessions / 113,501 requests | [`mirror-prompt-cache.md`](mirror-prompt-cache.md) |
| [`wallet-share.md`](wallet-share.md) | Upper bound on subscriber wallet savings from tool-output compression (whole-prompt denominator) | `node scripts/bench-wallet-share.mjs ~/.claude/projects` | **No** | No | **2026-09-07**: roughly **10–12%** ceiling (2,907 sessions, 120,969 API requests; tool output ~15% of billed input, fixed surface ~66.7%) | [`wallet-share.md`](wallet-share.md) |
| [`name-token-savings.md`](name-token-savings.md) | Tokens saved by renaming the MCP server key `trace-mcp` → `trace` across the advertised tool surface | `pnpm run build && npx tsx scripts/bench-name-tokens.ts` | **No** (optional extra tokenizers) | No | **2026-09-01**: **2 tokens/tool** (GPT) / **3** (Claude, Gemini) = **0.74–1.23%** of advertised surface | [`name-token-savings.md`](name-token-savings.md) |
| [`e1-read-bash-mirror.md`](e1-read-bash-mirror.md) | Read/Bash mirror hook prototype: compression reached the model and correctness spot checks | Live rows require Claude Code + headless model; prototype in `hooks/trace-mcp-mirror.sh` | **Yes** for live rows | No | **2026-09-03**: Read 30 KB **−91%** (30,140→2,459); Bash 3.9 KB **−69%**; one 30 KB Bash output 92% smaller but host persisted it so it never reached the model | [`e1-read-bash-mirror.md`](e1-read-bash-mirror.md) |

## Live model studies (paid API key, not run in CI)

| Benchmark | Measures | How to run | Needs LLM/API key? | In CI? | Last result & headline | Result file |
| --- | --- | --- | --- | --- | --- | --- |
| [`state-recall/`](state-recall/README.md) | Recall of planted facts across a 20-turn transcript: full vs truncated vs state arm | `pnpm bench:state-recall --concurrency 3` (after `tsx scripts/bench-state-recall.ts --generate` to rebuild corpus) | **Yes** (Claude CLI headless, `claude-sonnet-4-5`) | No | **2026-09-07**: full **100.0%**, truncated **43.1%**, state **76.4%**; H1/H2/H4 pass, **H3 fails** (−23.6 pp vs full) | [`results.json`](state-recall/results.json), [`corpus.json`](state-recall/corpus.json), [`preregistration.md`](state-recall/preregistration.md) |
| [`crawl-detector-three-arm.md`](crawl-detector-three-arm.md) | Cost and solve rate of guard v2 navigation detector across bare / guard v1 / detector arms | Harness attached to TRA-773 (not in repo); Claude Code 2.1.239 | **Yes** (paid model, `claude-sonnet-4-5`) | No | **2026-09-04**: 11 tasks × 3 arms × 3 repeats (99 runs, $12.76); detector **0.888×** geo cost on light navigation (18/18 solved) and **0.883×** on crawls (12/15 vs 13/15 bare); **0** guard denies on light questions | [`crawl-detector-three-arm.md`](crawl-detector-three-arm.md) |
