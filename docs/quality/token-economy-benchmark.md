---
noindex: true
---

# Token-economy benchmark and regression harness

A committed, repeatable measurement of what trace-mcp costs an agent: fixed
surface (tool schemas + initialize instructions), response tokens per query,
compact/TOON wire formats, determinism and cache-prefix stability, and
response-budget/truncation compliance. Both engines are measured through the
real MCP stdio servers (`dist/cli.js serve` and `rust/target/debug/trace serve
--stdio`) on an isolated copy of a 46-file fixture repository.

The committed dataset lives in `benchmarks/token-economy/`:
`baseline.json` (artifact schema `token-economy-bench/v1`),
`thresholds.json` (`token-economy-thresholds-v1`), `fixtures/sample-repo/`
(46 files), `lib/` (harness) and `run.ts` (CLI). Tests are
`tests/token-economy-harness.test.ts` and
`tests/token-economy-baseline.test.ts`. The qualitative counterpart is
[`quality-benchmark.md`](./quality-benchmark.md), which measures grounded
evidence and latency on the live repository; this harness measures token cost
and wire-format/contract behavior and does not replace it.

## Why a committed fixture

Measuring the live self-repo would move with every commit and every developer
index. The fixture is a small TypeScript/PHP/JS project with auth/token code,
30 high-fan-in consumers, an import cycle, near-duplicate quality helpers,
untested functions and a `.trace-mcp.json` gate config. Every arm copies it to
a canonicalized temp directory (`realpathSync`: macOS `/var` vs
`/private/var` would otherwise create two index hashes), isolates `HOME`,
`TRACE_HOME` and `TRACE_MCP_DATA_DIR`, strips inherited `TRACE_MCP_*` knobs,
sets `TRACE_MCP_NO_DAEMON=1`, and blocks the daemon port with
`scripts/bench-local-only.mjs`, so a developer daemon cannot answer at a
different preset (TRA-951).

## Measurement contract

- **Tokenizer**: exact `gpt-tokenizer` `o200k_base` encodes of the response
  text (same tokenizer as `scripts/bench-response-tokens.ts`). Chars and UTF-8
  bytes are recorded alongside tokens; nothing is estimated from chars/4.
- **Protocol**: raw newline-delimited JSON-RPC over stdio. `tools/list` plus
  the `initialize` result's `instructions` define the fixed surface; the
  schema text is `JSON.stringify(tools)`. `clientInfo.name` drives host-profile
  detection. `tools/call` defines response cost.
- **TS warmup**: the TS local backend starts empty; each TS response arm calls
  `reindex` once after initialize. Pre-indexing via the CLI selects a read-only
  snapshot backend and changes tool behavior. Rust pre-indexes with
  `trace index <fixture> --db <tmp>` and serves from that DB.
- **Basket**: 28 cases across search, navigation, context, quality, memory,
  analysis and session, all at the `full` preset. `$SIGN` is resolved from the
  first `search:signToken` response so symbol-scoped tools target a real
  symbol. Memory seeds one `remember_decision` (`architecture_decision`,
  pending) and reads with `include_pending: true`.
- **Fresh sessions**: determinism compares two fresh processes with fresh temp
  arms, not two calls in one session — the session journal deduplicates repeat
  calls and would return compact stubs instead of real payloads.
- **Normalization for determinism only**: per-arm root path, ISO timestamps,
  epoch-ms timestamp keys (`updated_at`, `startedAt`, `completedAt`) and
  non-integer floats rounded to 4 decimals are normalized. Any real content
  change still fails. Raw token counts remain in the artifact.
- **TOON accounting**: raw tokens are the honest "what does a host pay"
  number. `comparableBaseTokens` is the fair baseline — JSON with the
  top-level keys TOON actually dropped (`_hints`, or the `{data: ...}` envelope)
  removed. `netClassification` compares TOON against that baseline, and
  `valuesPreserved` verifies decoded TOON carries the same values after
  accounting for materialized `null` columns and a dropped wrapper. TOON is
  only measured on tools whose advertised schema lists `toon` in
  `output_format`; a mismatch is recorded as `schema_no_toon`.
- **Compact / auto**: driven by `tools.default_format` in the isolated global
  config, one fresh server per arm (`json`, `compact`, `auto`). The
  `compact-v1` envelope `{"__wire":"compact-v1","body":...}` is detected on
  the response bytes.
- **Budget / truncation**: env budget arm sets
  `TRACE_MCP_RESPONSE_TOKEN_BUDGET=900`; truncation cases pass explicit
  `limit`, `token_budget` or `max_nodes` and require documented markers.

## Exact commands

Prerequisites: Node 22 / pnpm, built TS (`dist/`) and the Rust debug binary.

```sh
pnpm install --frozen-lockfile --ignore-scripts
pnpm run build
(cd rust && cargo build -p trace-cli)          # rust/target/debug/trace

# Full measurement (~25-30 s): artifact JSON + markdown tables
pnpm exec tsx benchmarks/token-economy/run.ts run \
  --out /tmp/token-economy.json --markdown /tmp/token-economy.md

# Fresh run checked against the committed baseline + thresholds (exit 1 on failure)
pnpm exec tsx benchmarks/token-economy/run.ts check

# Check an already-recorded artifact
pnpm exec tsx benchmarks/token-economy/run.ts check --artifact /tmp/token-economy.json

# Before/after comparison for an optimization PR
pnpm exec tsx benchmarks/token-economy/run.ts run --out /tmp/before.json
# ... apply the change, rebuild ...
pnpm exec tsx benchmarks/token-economy/run.ts run --out /tmp/after.json
pnpm exec tsx benchmarks/token-economy/run.ts compare \
  --before /tmp/before.json --after /tmp/after.json \
  --thresholds benchmarks/token-economy/thresholds.json
# --json for machine-readable output; exit code 1 when any metric grows past tolerance

# Re-render tables from the committed baseline
pnpm exec tsx benchmarks/token-economy/run.ts table

# Fast harness + baseline tests (no server spawns)
pnpm exec vitest run tests/token-economy-harness.test.ts tests/token-economy-baseline.test.ts
```

`run --engines ts` (or `rust`) measures one engine. `check` prints every
failing threshold by name and exits non-zero. `compare` flattens every surface
row, basket tool, format row, and total into named metrics, so a report names
the exact tool and percentage that moved; a metric missing on either side is
also flagged as a regression.

## Baseline

Measured on `darwin-arm64`, Node `v22.22.2`, tokenizer
`gpt-tokenizer/o200k_base`, measured tree `d9ff20a7` (product code
`c386c6dd`), fixture file count 46.
The tables below are rendered verbatim from `baseline.json` by `run.ts table`;
the artifact also carries per-row chars/bytes, error notes and determinism
rows.

### Token-economy measurements (token-economy-bench/v1)

Commit: `d9ff20a7` · node v22.22.2 · tokenizer `gpt-tokenizer/o200k_base` · fixture files: 46

#### Fixed surface (tools/list + initialize instructions)

| engine | preset | profile | compact_schemas | tools | schema tokens | instructions tokens | total tokens | total chars |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| ts | router | generic | no | 10 | 1710 | 248 | 1958 | 8599 |
| ts | minimal | generic | no | 29 | 8389 | 678 | 9067 | 38959 |
| ts | standard | generic | no | 56 | 15408 | 845 | 16253 | 69730 |
| ts | state | generic | no | 20 | 3886 | 369 | 4255 | 18451 |
| ts | full | generic | no | 163 | 38705 | 899 | 39604 | 171045 |
| ts | review | generic | no | 33 | 9251 | 716 | 9967 | 42628 |
| ts | dev | generic | no | 44 | 12895 | 820 | 13715 | 58671 |
| ts | security | generic | no | 36 | 10241 | 686 | 10927 | 46898 |
| ts | design | generic | no | 21 | 5491 | 615 | 6106 | 26195 |
| ts | perf | generic | no | 35 | 8828 | 668 | 9496 | 40475 |
| ts | architecture | generic | no | 42 | 10671 | 651 | 11322 | 48583 |
| ts | minimal | claude-code | no | 28 | 7914 | 738 | 8652 | 37225 |
| ts | minimal | codex | no | 28 | 7914 | 748 | 8662 | 37276 |
| ts | minimal | cursor | no | 28 | 7914 | 740 | 8654 | 37262 |
| ts | minimal | generic | yes | 29 | 6431 | 678 | 7109 | 30590 |
| ts | full | generic | yes | 163 | 30779 | 899 | 31678 | 137159 |
| rust | router | generic | no | 10 | 1710 | 248 | 1958 | 8599 |
| rust | minimal | generic | no | 27 | 7910 | 678 | 8588 | 36827 |
| rust | standard | generic | no | 59 | 15701 | 845 | 16546 | 70890 |
| rust | state | generic | no | 20 | 3903 | 369 | 4272 | 18451 |
| rust | full | generic | no | 193 | 43728 | 899 | 44627 | 193021 |
| rust | review | generic | no | 33 | 9268 | 716 | 9984 | 42628 |
| rust | dev | generic | no | 42 | 12416 | 820 | 13236 | 56539 |
| rust | security | generic | no | 36 | 10258 | 686 | 10944 | 46898 |
| rust | design | generic | no | 25 | 5821 | 615 | 6436 | 27634 |
| rust | perf | generic | no | 35 | 8845 | 668 | 9513 | 40475 |
| rust | architecture | generic | no | 42 | 10688 | 651 | 11339 | 48583 |
| rust | minimal | claude-code | no | 26 | 7435 | 738 | 8173 | 35093 |
| rust | minimal | codex | no | 26 | 7435 | 748 | 8183 | 35144 |
| rust | minimal | cursor | no | 26 | 7435 | 740 | 8175 | 35130 |

#### Response basket (full preset, o200k tokens)

| engine | category | case | tool | status | tokens | chars | bytes |
| --- | --- | --- | --- | --- | ---: | ---: | ---: |
| ts | search | search:signToken | search | ok | 204 | 741 | 741 |
| ts | search | search:AuthService | search | ok | 262 | 976 | 976 |
| ts | search | search:search_text | search_text | ok | 2059 | 7072 | 7074 |
| ts | navigation | nav:get_outline | get_outline | ok | 654 | 2525 | 2525 |
| ts | navigation | nav:get_symbol | get_symbol | ok | 240 | 905 | 905 |
| ts | navigation | nav:get_project_map | get_project_map | ok | 137 | 553 | 553 |
| ts | navigation | nav:find_usages | find_usages | ok | 2757 | 11001 | 11001 |
| ts | navigation | nav:get_call_graph | get_call_graph | ok | 2068 | 7787 | 7787 |
| ts | navigation | nav:get_change_impact | get_change_impact | ok | 3152 | 11691 | 11699 |
| ts | navigation | nav:get_tests_for | get_tests_for | ok | 56 | 218 | 218 |
| ts | context | context:get_feature_context | get_feature_context | ok | 1901 | 7166 | 7206 |
| ts | context | context:get_task_context | get_task_context | ok | 1770 | 6723 | 6763 |
| ts | context | context:get_context_bundle | get_context_bundle | ok | 196 | 647 | 647 |
| ts | context | context:traverse_graph | traverse_graph | ok | 162 | 649 | 649 |
| ts | quality | quality:check_quality_gates | check_quality_gates | ok | 120 | 425 | 427 |
| ts | quality | quality:detect_antipatterns | detect_antipatterns | ok | 916 | 4106 | 4112 |
| ts | quality | quality:get_dead_code | get_dead_code | ok | 2731 | 10985 | 10993 |
| ts | quality | quality:get_untested_symbols | get_untested_symbols | ok | 3448 | 13523 | 13523 |
| ts | quality | quality:self_audit | self_audit | ok | 1986 | 7409 | 7409 |
| ts | quality | quality:get_project_health | get_project_health | ok | 982 | 3181 | 3181 |
| ts | quality | quality:get_circular_imports | get_circular_imports | ok | 53 | 198 | 198 |
| ts | analysis | analysis:get_complexity_report | get_complexity_report | ok | 113 | 383 | 383 |
| ts | analysis | analysis:get_coupling | get_coupling | ok | 1338 | 4160 | 4160 |
| ts | analysis | analysis:get_pagerank | get_pagerank | ok | 1326 | 3930 | 3930 |
| ts | memory | memory:remember_decision | remember_decision | ok | 16 | 51 | 51 |
| ts | memory | memory:query_decisions | query_decisions | ok | 234 | 748 | 748 |
| ts | session | session:get_preset_info | get_preset_info | ok | 799 | 3395 | 3395 |
| ts | session | session:get_index_health | get_index_health | ok | 1183 | 3225 | 3227 |
| ts | total | ok=28/28 | | | 30863 | 114373 | |
| rust | search | search:signToken | search | ok | 219 | 762 | 762 |
| rust | search | search:AuthService | search | ok | 677 | 2520 | 2520 |
| rust | search | search:search_text | search_text | ok | 2002 | 6831 | 6833 |
| rust | navigation | nav:get_outline | get_outline | ok | 731 | 2756 | 2756 |
| rust | navigation | nav:get_symbol | get_symbol | ok | 245 | 916 | 916 |
| rust | navigation | nav:get_project_map | get_project_map | ok | 110 | 413 | 413 |
| rust | navigation | nav:find_usages | find_usages | ok | 2813 | 10940 | 10940 |
| rust | navigation | nav:get_call_graph | get_call_graph | ok | 1982 | 7438 | 7438 |
| rust | navigation | nav:get_change_impact | get_change_impact | ok | 2741 | 10221 | 10229 |
| rust | navigation | nav:get_tests_for | get_tests_for | ok | 116 | 482 | 482 |
| rust | context | context:get_feature_context | get_feature_context | missing | 0 | 0 | 0 |
| rust | context | context:get_task_context | get_task_context | ok | 828 | 3067 | 3067 |
| rust | context | context:get_context_bundle | get_context_bundle | ok | 194 | 643 | 643 |
| rust | context | context:traverse_graph | traverse_graph | ok | 128 | 464 | 464 |
| rust | quality | quality:check_quality_gates | check_quality_gates | ok | 127 | 458 | 460 |
| rust | quality | quality:detect_antipatterns | detect_antipatterns | ok | 887 | 3991 | 3997 |
| rust | quality | quality:get_dead_code | get_dead_code | ok | 2916 | 11559 | 11569 |
| rust | quality | quality:get_untested_symbols | get_untested_symbols | ok | 3556 | 13880 | 13880 |
| rust | quality | quality:self_audit | self_audit | ok | 1981 | 7316 | 7316 |
| rust | quality | quality:get_project_health | get_project_health | ok | 918 | 2829 | 2829 |
| rust | quality | quality:get_circular_imports | get_circular_imports | ok | 33 | 104 | 104 |
| rust | analysis | analysis:get_complexity_report | get_complexity_report | ok | 8 | 24 | 24 |
| rust | analysis | analysis:get_coupling | get_coupling | ok | 1375 | 4123 | 4123 |
| rust | analysis | analysis:get_pagerank | get_pagerank | ok | 1293 | 3831 | 3831 |
| rust | memory | memory:remember_decision | remember_decision | ok | 16 | 51 | 51 |
| rust | memory | memory:query_decisions | query_decisions | ok | 203 | 638 | 638 |
| rust | session | session:get_preset_info | get_preset_info | unsupported | 29 | 123 | 123 |
| rust | session | session:get_index_health | get_index_health | ok | 244 | 823 | 825 |
| rust | total | ok=26/28 | | | 26343 | 97080 | |

#### TOON vs JSON

| engine | tool | json tokens | toon tokens | raw delta % | raw class | comparable json | comparable delta % | comparable class | dropped keys | decode | values preserved | extra nulls |
| --- | --- | ---: | ---: | ---: | --- | ---: | ---: | --- | --- | --- | --- | --- |
| ts | search | 204 | 153 | -25 | reduced | 134 | 14.18 | worse | _hints | true | true | true |
| ts | get_outline | 654 | 519 | -20.64 | reduced | 654 | -20.64 | reduced | - | true | true | true |
| ts | get_feature_context | 1901 | 1684 | -11.42 | reduced | 1901 | -11.42 | reduced | - | true | true | true |
| ts | get_untested_symbols | 3448 | 2622 | -23.96 | reduced | 3448 | -23.96 | reduced | - | true | true | false |
| ts | get_coupling | 1338 | 829 | -38.04 | reduced | 1336 | -37.95 | reduced | data | true | true | false |
| ts | get_pagerank | 1326 | 842 | -36.5 | reduced | 1323 | -36.36 | reduced | data | true | true | false |
| ts | get_complexity_report | 113 | 89 | -21.24 | reduced | 113 | -21.24 | reduced | - | true | true | false |
| ts | query_decisions | 37 | 40 | 8.11 | worse | 37 | 8.11 | worse | - | true | true | false |
| ts | get_refactor_candidates | 53 | 51 | -3.77 | reduced | 50 | 2 | worse | data | true | true | false |
| ts | get_git_churn | 130 | 133 | 2.31 | worse | 130 | 2.31 | worse | - | true | true | false |
| ts | get_risk_hotspots | 234 | 151 | -35.47 | reduced | 234 | -35.47 | reduced | - | true | true | false |
| rust | search | 219 | 150 | -31.51 | reduced | 139 | 7.91 | worse | _hints | true | true | false |
| rust | get_outline | 731 | 541 | -25.99 | reduced | 731 | -25.99 | reduced | - | true | true | false |
| rust | get_feature_context | 0 | 0 | 0 | missing_tool | 0 | 0 | no_effect | - | - | - | - |
| rust | get_untested_symbols | 3556 | 3556 | 0 | no_effect | 3556 | 0 | no_effect | - | - | - | - |
| rust | get_coupling | 1375 | 1375 | 0 | no_effect | 1375 | 0 | no_effect | - | - | - | - |
| rust | get_pagerank | 1293 | 1293 | 0 | no_effect | 1293 | 0 | no_effect | - | - | - | - |
| rust | get_complexity_report | 8 | 8 | 0 | no_effect | 8 | 0 | no_effect | - | - | - | - |
| rust | query_decisions | 37 | 37 | 0 | no_effect | 37 | 0 | no_effect | - | - | - | - |
| rust | get_refactor_candidates | 50 | 50 | 0 | no_effect | 50 | 0 | no_effect | - | - | - | - |
| rust | get_git_churn | 130 | 130 | 0 | no_effect | 130 | 0 | no_effect | - | - | - | - |
| rust | get_risk_hotspots | 265 | 265 | 0 | no_effect | 265 | 0 | no_effect | - | - | - | - |

- ts: raw 9438 → 7113 (-24.63%); comparable 9360 → 7113 (-24.01%); reduced=9, netReduced=7, worse=2, netWorse=4, inflationAdjusted=2, noEffect=0, error=0, missing=0; decode ok=11/11, values preserved=11/11
- rust: raw 7664 → 7405 (-3.38%); comparable 7584 → 7405 (-2.36%); reduced=2, netReduced=1, worse=0, netWorse=1, inflationAdjusted=1, noEffect=8, error=0, missing=1; decode ok=2/2, values preserved=2/2

#### Compact wire format vs JSON (TS only)

| engine | tool | json tokens | compact tokens | compact delta % | compact wire | auto tokens | auto delta % | auto wire |
| --- | --- | ---: | ---: | ---: | --- | ---: | ---: | --- |
| ts | search | 204 | 214 | 4.9 | wrapped | 204 | 0 | json |
| ts | get_outline | 654 | 503 | -23.09 | wrapped | 503 | -23.09 | wrapped |
| ts | get_symbol | 270 | 279 | 3.33 | wrapped | 270 | 0 | json |
| ts | find_usages | 2787 | 2375 | -14.78 | wrapped | 2375 | -14.78 | wrapped |
| ts | get_feature_context | 1900 | 1907 | 0.37 | wrapped | 1900 | 0 | json |
| ts | get_task_context | 1768 | 1752 | -0.9 | wrapped | 1770 | 0.11 | json |
| ts | get_context_bundle | 196 | 205 | 4.59 | wrapped | 196 | 0 | json |
| ts | get_coupling | 1338 | 847 | -36.7 | wrapped | 847 | -36.7 | wrapped |
| ts | get_pagerank | 1326 | 862 | -34.99 | wrapped | 862 | -34.99 | wrapped |
| ts | get_untested_symbols | 3448 | 2648 | -23.2 | wrapped | 2648 | -23.2 | wrapped |
| ts | get_dead_code | 2731 | 2341 | -14.28 | wrapped | 2341 | -14.28 | wrapped |
| ts | detect_antipatterns | 916 | 926 | 1.09 | wrapped | 916 | 0 | json |
| ts | get_project_health | 982 | 718 | -26.88 | wrapped | 718 | -26.88 | wrapped |
| ts | self_audit | 1986 | 1550 | -21.95 | wrapped | 1550 | -21.95 | wrapped |
| ts | check_quality_gates | 120 | 130 | 8.33 | wrapped | 120 | 0 | json |
- ts: json 20626 → compact 17257 (-16.33%); auto 17220 (-16.51%)

#### Determinism and cache prefix

- basket rows compared across fresh sessions: 56; exact text equal: 49; normalized token counts identical: true; normalized equal: true
- raw-text volatile tools (normalization expected): get_feature_context, get_index_health, get_task_context, query_decisions
- raw token drift: volatile tools get_feature_context, get_index_health, get_task_context, query_decisions; max raw token delta 2
- ts: tools/list identical=true; instructions identical=true; tool order stable=true; presets out of full order: none
- rust: tools/list identical=true; instructions identical=true; tool order stable=true; presets out of full order: none

#### Response budgets (env=900) and truncation markers

- ts: env budget enforced=true; trimmable under budget=4/4; over-budget-with-warning: detect_antipatterns
- rust: env budget enforced=false; trimmable under budget=0/3; over-budget-with-warning: none

| engine | tool | status | tokens | under budget | over % | truncated | continuation | warnings | budget warnings |
| --- | --- | --- | ---: | --- | ---: | --- | --- | ---: | ---: |
| ts | get_untested_symbols | ok | 578 | true | 0 | true | true | 1 | 1 |
| ts | find_usages | ok | 704 | true | 0 | true | true | 1 | 1 |
| ts | get_feature_context | ok | 702 | true | 0 | true | true | 1 | 1 |
| ts | get_dead_code | ok | 769 | true | 0 | true | true | 4 | 1 |
| ts | detect_antipatterns | ok | 976 | false | 8.44 | false | false | 1 | 1 |
| rust | get_untested_symbols | ok | 3556 | false | 295.11 | false | false | 0 | 0 |
| rust | find_usages | ok | 2813 | false | 212.56 | false | false | 0 | 0 |
| rust | get_feature_context | missing | 0 | false | 0 | false | false | 0 | 0 |
| rust | get_dead_code | ok | 2916 | false | 224 | false | false | 4 | 0 |
| rust | detect_antipatterns | ok | 887 | true | 0 | false | false | 0 | 0 |

| engine | case | tool | tokens | passed | details |
| --- | --- | --- | ---: | --- | --- |
| ts | find_usages_limit | find_usages | 635 | true | truncated={"returned":5,"of":34} |
| ts | change_impact_cap | get_change_impact | 3181 | true | truncated=true dependents=25 |
| ts | traverse_budget | traverse_graph | 379 | true | truncated_by_budget=true truncated_by_nodes=false truncated_by_depth=false |
| ts | traverse_nodes | traverse_graph | 269 | true | truncated_by_budget=false truncated_by_nodes=true truncated_by_depth=false |
| ts | get_task_context_budget | get_task_context | 948 | true | tokens=948 truncated=true |
| ts | get_context_bundle_budget | get_context_bundle | 196 | true | tokens=196 truncated=false |
| rust | find_usages_limit | find_usages | 556 | true | truncated={"returned":5,"of":33} |
| rust | change_impact_cap | get_change_impact | 2741 | true | truncated=true dependents=25 |
| rust | traverse_budget | traverse_graph | 319 | true | truncated_by_budget=true truncated_by_nodes=false truncated_by_depth=false |
| rust | traverse_nodes | traverse_graph | 207 | true | truncated_by_budget=false truncated_by_nodes=true truncated_by_depth=false |
| rust | get_task_context_budget | get_task_context | 699 | true | tokens=699 truncated=false |
| rust | get_context_bundle_budget | get_context_bundle | 194 | true | tokens=194 truncated=false |

## Findings from the baseline

This harness is new; these are pre-existing behaviors found while establishing
the baseline, not regressions introduced by this change. Values for
`get_feature_context`, `get_task_context`, `query_decisions` and
`get_index_health` can drift by up to a few raw tokens between runs (timestamps
and 7th-decimal ranking noise); normalized comparisons are identical and the
threshold checks allow for that drift. All other table values are byte-stable.

### Fixed surface

- TS default-routed `minimal` preset: **29 tools, 9,067 tokens** (8,389 schema
  + 678 instructions). Rust `minimal`: **27 tools, 8,588 tokens** (7,910 +
  678). `router` is 10 tools / **1,958 tokens** on both engines.
- `full`: TS **163 tools / 39,604 tokens**; Rust **193 tools / 44,627
  tokens** — Rust's full surface is 5,023 tokens (+12.7%) larger than TS's.
- `compact_schemas` (TS only): minimal 8,389 → 6,431 schema tokens, total
  **9,067 → 7,109 (-21.6%)**; full 38,705 → 30,779, total **39,604 → 31,678
  (-20.0%)**. Tool count is unchanged.
- Host profiles (`clientInfo.name` = `claude-code` / `codex` / `cursor`):
  TS drops to **28 tools** and **8,652 / 8,662 / 8,654 tokens**; Rust drops
  to **26 tools** and **8,173 / 8,183 / 8,175 tokens**. Instructions grow
  versus generic (738 / 748 / 740 vs 678 TS) because they are retargeted per
  host, while the suppressed tool saves more than that.

### Response basket (full preset, 28 cases)

- TS **28/28 ok, 30,863 tokens**; Rust **26/28 ok, 26,343 tokens**. The two
  gaps are Rust `get_feature_context` (tool not advertised → `missing`) and
  Rust `get_preset_info` (advertised, returns a 29-token `unsupported` error).
- Largest TS payloads: `get_untested_symbols` 3,448 · `get_change_impact`
  3,152 · `find_usages` 2,757 · `get_dead_code` 2,731 · `get_call_graph`
  2,068 · `search_text` 2,059 · `self_audit` 1,986 · `get_feature_context`
  1,901 · `get_task_context` 1,770 · `get_coupling` 1,338 · `get_pagerank`
  1,326.
- Largest Rust payloads: `get_untested_symbols` 3,556 · `get_dead_code` 2,916
  · `find_usages` 2,813 · `get_change_impact` 2,741 · `search_text` 2,002 ·
  `get_call_graph` 1,982 · `self_audit` 1,981 · `get_coupling` 1,375 ·
  `get_pagerank` 1,293.
- `search` is cheap (`signToken`: 204 TS / 219 Rust; `AuthService`: 262 / 677)
  while `search_text` is ~2k tokens on both engines.

### TOON: raw savings vs comparable savings

Raw totals look like TS **9,438 → 7,113 (-24.63%)** and Rust **7,664 → 7,405
(-3.38%)**. Those numbers are real for "same call with `output_format=toon`",
but part of the TS saving comes from dropping payload keys (TS comparable
baseline: 9,360 → 7,113, **-24.01%**):

- **Inflated claim #1 — `search` drops `_hints` (both engines).** TS 204 → 153
  raw (-25.00%), but JSON without `_hints` is 134 tokens, so TOON is
  **+14.18% larger** than the payload it actually encodes. Rust 219 → 150 raw
  (-31.51%) vs 139 without `_hints` → **+7.91% larger**. `_hints` is absent
  from decoded TOON; all retained item/meta values are preserved. Do not quote
  `search` TOON savings without this qualification.
- **Inflated claim #2 — `get_refactor_candidates` drops the `data` wrapper.**
  TS 53 → 51 raw (-3.77%); comparable JSON (bare array) is 50 → TOON 51
  (**+2.00% worse**). Tiny payload, so envelope overhead loses.
- **Fair TS reductions** (comparable baseline): `get_coupling` **-37.95%**
  (1,336 → 829; raw -38.04%), `get_pagerank` **-36.36%** (1,323 → 842; raw
  -36.5%), `get_untested_symbols` **-23.96%** (3,448 → 2,622, lossless),
  `get_risk_hotspots` **-35.47%** (234 → 151), `get_complexity_report`
  **-21.24%** (113 → 89), `get_outline` **-20.64%** (654 → 519),
  `get_feature_context` **-11.42%** (1,901 → 1,684).
- **Structural reshaping**: `get_coupling`, `get_pagerank` and
  `get_refactor_candidates` encode a bare array and drop the `data` key.
  `get_outline` and `get_feature_context` materialize optional columns as
  explicit `null` (`fqn`, `summary`). `valuesPreserved` is true for all 11 TS
  and 2 Rust analyzed rows; `exactMatch` is false for those reshaped payloads.
- **Tiny payloads lose**: `query_decisions` 37 → 40 (+8.11%),
  `get_git_churn` 130 → 133 (+2.31%) on TS. TOON's header overhead does not
  amortize on a handful of rows.
- **Rust schema inflation**: both engines advertise `output_format: toon` on
  the same 13 tools. Rust actually encodes TOON for only two: `get_outline`
  (731 → 541, -25.99%, lossless) and `search` (raw -31.51%, fair +7.91%).
  Eight tools return byte-identical JSON (`no_effect`) despite advertising
  `toon`: `get_untested_symbols`, `get_coupling`, `get_pagerank`,
  `get_complexity_report`, `query_decisions`, `get_refactor_candidates`,
  `get_git_churn`, `get_risk_hotspots`. `get_feature_context` is not
  advertised at all on Rust (`missing_tool`).
- **Schema/case alignment**: no measured TOON case hit `schema_no_toon` and no
  TOON decode failed. `detect_antipatterns` / `check_quality_gates` advertise
  only `json|sarif`, and `get_context_bundle` / `get_task_context` only
  `json|markdown`, so they are excluded from the TOON case list. `analyze_perf`
  (session latencies, non-repeatable) and `get_changed_symbols` (needs a git
  base branch; the fixture copy has no git) are also excluded.

### Compact / auto wire format (TS only)

- Across 15 tools: JSON 20,626 → compact **17,257 (-16.33%)**; `auto`
  **17,220 (-16.51%)**, beating always-compact because it falls back to JSON
  when compact would grow a response.
- Compact grows 6 tools: `check_quality_gates` 120 → 130 (+8.33%),
  `search` 204 → 214 (+4.90%), `get_context_bundle` 196 → 205 (+4.59%),
  `get_symbol` 270 → 279 (+3.33%), `detect_antipatterns` 916 → 926 (+1.09%),
  `get_feature_context` 1,900 → 1,907 (+0.37%). `auto` wrapped none of them.
- Biggest wins: `get_coupling` -36.70%, `get_pagerank` -34.99%,
  `get_project_health` -26.88%, `get_untested_symbols` -23.20%,
  `get_outline` -23.09%, `self_audit` -21.95%, `find_usages` -14.78%,
  `get_dead_code` -14.28%.
- Rust has no `tools.default_format` / compact wire format (recorded as
  `supported: false`).

### Determinism and cache-prefix stability

- `tools/list` and `initialize` instructions are byte-identical across fresh
  sessions for both engines (`minimal` and `full`), in the committed order.
- Every preset's tool-name list is a subsequence of the `full` preset order on
  both engines (11/11 presets each), so growing a surface by adding tools does
  not reshuffle an existing prefix.
- Response basket: **49/56 byte-identical**; after normalization **56/56
  equal** and normalized token counts identical. The only raw-volatile tools
  are `get_feature_context`, `get_task_context` (float ranking noise),
  `query_decisions` (`created_at`/`updated_at`) and `get_index_health`
  (`startedAt`/`completedAt` epoch ms). Raw drift stayed ≤ 3 tokens (baseline
  artifact records 2; threshold allows 8).

### Budgets and truncation

- **TS env budget** (`TRACE_MCP_RESPONSE_TOKEN_BUDGET=900`): trimmable rows are
  enforced 4/4 — `get_untested_symbols` 578, `find_usages` 704,
  `get_feature_context` 702, `get_dead_code` 769 — all with `truncated`,
  `continuation` and a budget warning. **Outlier**: `detect_antipatterns`
  returns **976 tokens (+8.44%)**, no `truncated`, no `continuation`; its
  `_warnings` entry says the response is over 900 and even says "Result was
  truncated" although the measured payload was not trimmed and carries no
  marker. Only the presence/percentage of the budget warning is tolerated by
  thresholds (≤10%); the warning's claim is inaccurate.
- **Rust ignores the env budget**: 0/3 trimmable rows fit — `get_untested_symbols`
  3,556 (+295.11%), `find_usages` 2,813 (+212.56%), `get_dead_code` 2,916
  (+224%) — with no `truncated`, no `continuation` and no budget warning.
  Truncation parameters still work.
- **Truncation markers** pass 6/6 on both engines: `find_usages limit:5` →
  `{returned: 5, of: 34}` TS / `{5, 33}` Rust; `get_change_impact` caps
  dependents at 25 with `truncated: true`; `traverse_graph` sets
  `truncated_by_budget` at `token_budget: 200` and `truncated_by_nodes` at
  `max_nodes: 5`.
- **Explicit `token_budget` on context tools is inconsistent**: with
  `get_task_context token_budget: 400`, TS returns ~949 tokens with
  `truncated: true`, Rust returns 699 tokens with `truncated: false`; neither
  result is within 400. `get_context_bundle token_budget: 400` is small
  anyway (196 TS / 194 Rust, `truncated: false` both).

## Thresholds and how regressions are caught

`benchmarks/token-economy/thresholds.json` (`token-economy-thresholds/v1`):

- **Regression tolerance** (`compare` and `check`): surface totals **+2%**,
  basket tools/total **+5%**, format rows **+5%**. Any metric present on only
  one side counts as a regression.
- **Hard caps**: all 30 surface total-token rows pinned to baseline; basket
  totals get a +20-token raw-drift guard (TS 30,881 / Rust 26,363); 10 stable
  key basket tools pinned exactly (e.g. TS `nav:find_usages` 2,757, Rust
  `quality:get_untested_symbols` 3,556).
- **Structure/contract assertions**:
  - every basket case exists with its expected status (`ok`, or documented
    `rust:missing` / `rust:unsupported`);
  - determinism: surfaces and instructions identical, cache-prefix order stable
    for all presets, normalized responses/token counts equal, only allow-listed
    volatile tools may differ raw, raw drift ≤ 8;
  - TOON: `allowedDroppedKeys` is `["_hints", "data"]`; TS requires ≥9 raw
    reduced, ≥7 net reduced, ≤2 inflation-adjusted, 0 errors/no-effect/schema
    misses; Rust requires ≥2 raw reduced, ≥1 net reduced, ≤8 no-effect, ≤1
    missing, ≤1 inflation-adjusted; every analyzed row must decode and preserve
    values;
  - compact: TS supported, ≤6 tools may grow, total must not exceed JSON, and
    `auto` must not wrap any row that compact made larger (and when it wraps,
    its token count must match the compact arm);
  - budget: TS must enforce all trimmable rows at 900 and any over-budget row
    needs a budget warning within +10%; Rust must still report the env budget
    as unsupported with trimmable rows over budget; all 6 truncation cases must
    pass.

The module tests (`token-economy-harness.test.ts`) prove each failure mode is
actually detected: mutating a basket tool +10%, a surface +3%, dropping a new
TOON key, marking TOON lossy, making `auto` wrap a grown row, flipping Rust's
env-budget support, breaking normalized determinism, adding a volatile tool,
or changing an expected basket status all produce named failures.

### Catching inflated claims

- A raw reduction only counts as real if it also wins against
  `comparableBaseTokens`. Rows where the saving disappears after restoring
  dropped keys are counted in `inflationAdjustedCount`; any new such row breaks
  the `maxInflationAdjusted` assertion (currently TS 2: `search`,
  `get_refactor_candidates`; Rust 1: `search`).
- Dropping a key that is not in `allowedDroppedKeys` fails immediately; so
  does values changing on decode or TOON failing to decode.
- `netDeltaPct`/`comparableDeltaPct` are reported next to raw `deltaPct` in the
  artifact and tables, so a PR description cannot quote only the flattering
  number without the table contradicting it.
- Before/after PR checks: `compare --before ... --after ...` exits 1 on any
  regression and lists improvements separately; use `--json` for scripts.

### Deliberately updating the baseline

1. Run `run --out` on a clean build and inspect the diff against the committed
   baseline.
2. Replace `benchmarks/token-economy/baseline.json` with the new artifact.
3. Update hard caps in `thresholds.json` and any assertion or finding that
   legitimately changed.
4. Update `tests/token-economy-baseline.test.ts` and this document in the same
   commit.
5. Never widen an assertion to hide a regression without recording why in the
   PR; the baseline tests intentionally fail when a pinned finding changes.

## Out of scope and known limitations

- The fixture is deliberately small (46 files). It measures protocol/token
  behavior and repeatability, not large-repo ranking quality or latency; see
  [`quality-benchmark.md`](./quality-benchmark.md) for grounded evidence and
  p50/p95 latency on the live repository.
- Only the `full` preset is measured for the response basket; surface costs
  cover all presets, profiles and TS `compact_schemas`.
- Host-profile detection is driven by `clientInfo.name`; real client behavior
  beyond initialization (tools actually called, sampling) is not simulated.
- `TRACE_MCP_RESPONSE_TOKEN_BUDGET` is tested at 900 only; other budgets and
  per-tool defaults are not varied.
- The Rust binary measured is the debug build at `rust/target/debug/trace`
  (required by the harness); token counts do not depend on build profile.
- No CI workflow was changed in this change. Suggested wiring for a later
  workflow: build TS, `cargo build -p trace-cli`, then run
  `pnpm exec tsx benchmarks/token-economy/run.ts check` plus the two vitest
  files above (about 30 s total, needs no database or daemon); do not run two
  `check`s concurrently on one machine because both block the configured
  daemon port and create isolated temp homes (they are otherwise safe to run
  alongside a developer daemon).
- Product gaps surfaced here (not fixed by this PR): Rust missing
  `get_feature_context`, Rust `get_preset_info` returning `unsupported`, Rust
  TOON schema inflation on 8 tools, Rust ignoring the response-budget env,
  Rust `get_task_context` not flagging `truncated`, both engines' TOON `search`
  dropping `_hints`, TOON reshaping (bare arrays / null columns), TS
  `detect_antipatterns` exceeding budget with a contradiction in its warning
  text, and Rust having no compact wire format.
