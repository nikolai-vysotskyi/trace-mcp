# Pack benchmark — offline, deterministic, no LLM

Measures `get_task_context(mode:"pack")` (and `mode:"context"` / markdown arms)
on committed fixtures with exact `gpt-tokenizer` `o200k_base` counts, decomposes
every pack token by category, scores file/evidence recall against frozen task
labels, and measures a per-tool coverage matrix with break-even against raw
reads measured on the same fixture. No model, no network, no paid calls.

Requires the built TypeScript server (`pnpm run build`). Each arm is an isolated
copy of the fixture with its own HOME/data dir and the daemon port blocked
(`scripts/bench-local-only.mjs`); `~/.trace` and a live daemon are never used.

## Run

```sh
pnpm run build

# re-measure and print the markdown tables (writes nothing)
pnpm exec tsx benchmarks/pack/run.ts

# re-measure, print tables, write results.json (re-baseline an intentional change)
pnpm exec tsx benchmarks/pack/run.ts --update

# verify: fresh measurement must match commits exactly + invariants/thresholds pass
pnpm exec tsx benchmarks/pack/run.ts --check

# pure Vitest invariants (no server, runs in CI)
pnpm exec vitest run benchmarks/pack/pack.test.ts
```

`--check` exits non-zero on any drift from `results.json`, any invariant
violation, or any `thresholds.json` failure. `--update` is the explicit way to
re-baseline after an intended pack format/ranking change. A warm run takes
~4 s.

## Fixtures and task set

- `benchmarks/token-economy/fixtures/sample-repo` — 46 files (43 source: TS/TSX/JS/PHP).
- `rust/fixtures/ticket-gate` — 8 files (7 PHP: Laravel-like controller/models/tests/route).

15 frozen tasks in [`tasks.ts`](tasks.ts): 4 understand + 5 edit/bugfix on
sample-repo (English + Russian, hinted file paths + natural language), 2 tight
budget tasks, 1 create-mode task, and 4 on ticket-gate (including a tight budget
and a Russian task). Each task carries labeled `expectedFiles`, `requiredFiles`
(direct/hinted targets the pack must emit) and exact `evidence` substrings a
reader needs (e.g. `export function verifyToken`, `public function isTicketAccess`).
Labels are written from reading the fixture sources, never derived from the
pack.

## Latest result

One run of `run.ts --update`. Pack hashes, and the unused budget of
`understand-en-tight-budget-auth` (12.05% or 12.55%), vary between runs of the
same build, so `--check` can report drift with no code change.

### Task arms — exact o200k tokens

| Task | Fixture | Mode | Budget | Pack | Raw content | Escaping | Metadata | Envelope | allowedPaths | Unused | Truncated | Files | Evidence | Truncated ev. |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `understand-en-hinted-token` | sample-repo | understand | 16000 | 1630 | 1028 (63.07%) | 182 (11.17%) | 281 (17.24%) | 110 (6.75%) | 29 (1.78%) | 89.81% | 0/5 | 5 | 5/5 (100%) | 0/0 |
| `understand-en-natural-auth` | sample-repo | understand | 16000 | 2374 | 1374 (57.88%) | 259 (10.91%) | 567 (23.88%) | 106 (4.47%) | 68 (2.86%) | 85.16% | 0/10 | 10 | 4/4 (100%) | 0/0 |
| `understand-ru-hinted-decode` | sample-repo | understand | 16000 | 1630 | 1028 (63.07%) | 182 (11.17%) | 281 (17.24%) | 110 (6.75%) | 29 (1.78%) | 89.81% | 0/5 | 5 | 3/3 (100%) | 0/0 |
| `understand-ru-natural-auth` | sample-repo | understand | 16000 | 1201 | 743 (61.87%) | 160 (13.32%) | 171 (14.24%) | 109 (9.08%) | 18 (1.5%) | 92.49% | 0/3 | 3 | 2/3 (67%) | 0/0 |
| `edit-en-hinted-token` | sample-repo | edit | 16000 | 1178 | 618 (52.46%) | 121 (10.27%) | 288 (24.45%) | 112 (9.51%) | 39 (3.31%) | 92.64% | 0/5 | 5 | 2/3 (67%) | 0/0 |
| `edit-en-natural-expiry` | sample-repo | edit | 16000 | 4039 | 2164 (53.58%) | 390 (9.66%) | 1215 (30.08%) | 105 (2.6%) | 165 (4.09%) | 74.76% | 15/20 | 20 | 2/3 (67%) | 0/0 |
| `edit-ru-hinted-email` | sample-repo | edit | 16000 | 1454 | 862 (59.28%) | 173 (11.9%) | 277 (19.05%) | 111 (7.63%) | 31 (2.13%) | 90.91% | 0/5 | 5 | 2/3 (67%) | 0/0 |
| `edit-ru-natural-expiry` | sample-repo | edit | 16000 | 4847 | 2881 (59.44%) | 474 (9.78%) | 1218 (25.13%) | 110 (2.27%) | 164 (3.38%) | 69.71% | 16/20 | 20 | 3/3 (100%) | 0/0 |
| `edit-en-tight-budget-token` | sample-repo | edit | 2000 | 1507 | 924 (61.31%) | 162 (10.75%) | 284 (18.85%) | 104 (6.9%) | 33 (2.19%) | 24.65% | 0/5 | 5 | 3/3 (100%) | 0/0 |
| `understand-en-tight-budget-auth` | sample-repo | understand | 2000 | 1749 | 832 (47.57%) | 158 (9.03%) | 585 (33.45%) | 106 (6.06%) | 68 (3.89%) | 12.55% | 6/10 | 10 | 1/3 (33%) | 1/3 |
| `create-en-session` | sample-repo | create | 3000 | 135 | 0 (0%) | 0 (0%) | 18 (13.33%) | 107 (79.26%) | 10 (7.41%) | 95.5% | 0/1 | 1 | 0/0 | 0/0 |
| `ticket-understand-en` | ticket-gate | understand | 16000 | 1454 | 842 (57.91%) | 165 (11.35%) | 299 (20.56%) | 107 (7.36%) | 41 (2.82%) | 90.91% | 0/5 | 5 | 4/4 (100%) | 0/0 |
| `ticket-edit-en-admin-reason` | ticket-gate | edit | 16000 | 1147 | 648 (56.5%) | 129 (11.25%) | 235 (20.49%) | 104 (9.07%) | 31 (2.7%) | 92.83% | 0/4 | 4 | 2/3 (67%) | 0/0 |
| `ticket-edit-ru-subscription` | ticket-gate | edit | 16000 | 1011 | 591 (58.46%) | 115 (11.37%) | 170 (16.82%) | 110 (10.88%) | 25 (2.47%) | 93.68% | 0/3 | 3 | 2/3 (67%) | 0/0 |
| `ticket-edit-tight-budget` | ticket-gate | edit | 900 | 741 | 301 (40.62%) | 70 (9.45%) | 238 (32.12%) | 101 (13.63%) | 31 (4.18%) | 17.67% | 1/4 | 4 | 2/2 (100%) | 1/1 |

### Context / markdown arms (same task, exact o200k on normalized text)

| Task | Pack JSON | Context JSON | Context markdown | Pack markdown |
| --- | ---: | ---: | ---: | ---: |
| `understand-en-hinted-token` | 1630 | 3052 | 2110 | 1118 |
| `understand-en-natural-auth` | 2374 | 2634 | 1831 | 1534 |
| `understand-ru-hinted-decode` | 1630 | 3198 | 2180 | 1118 |
| `understand-ru-natural-auth` | 1201 | 861 | 693 | 807 |
| `edit-en-hinted-token` | 1178 | 5198 | 3643 | 721 |
| `edit-en-natural-expiry` | 4039 | 5639 | 3941 | 2521 |
| `edit-ru-hinted-email` | 1454 | 5156 | 3660 | 955 |
| `edit-ru-natural-expiry` | 4847 | 5192 | 3675 | 3244 |
| `edit-en-tight-budget-token` | 1507 | 5190 | 3635 | 1013 |
| `understand-en-tight-budget-auth` | 1749 | 2615 | 1851 | 1004 |
| `create-en-session` | 135 | 2659 | 1926 | 57 |
| `ticket-understand-en` | 1454 | 1717 | 1329 | 941 |
| `ticket-edit-en-admin-reason` | 1147 | 2172 | 1605 | 728 |
| `ticket-edit-ru-subscription` | 1011 | 602 | 495 | 664 |
| `ticket-edit-tight-budget` | 741 | 2132 | 1604 | 382 |

### Per-tool coverage — tokens, overhead share, break-even vs measured raw reads

| Arm | Tool | Tokens | Chars | Content | Overhead | Raw files | Raw tokens | Break-even | Saved | Trimmed |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `get_task_context:pack` | get_task_context | 2024 | 6938 | 1140 | 43.68% | 43 | 2818 | 1.39× | 28.18% | no |
| `get_task_context:create` | get_task_context | 160 | 591 | 0 | 100% | — | — | — | — | no — create pack (new files, no raw-read baseline) |
| `get_task_context:context` | get_task_context | 1435 | 5319 | — | — | 43 | 2818 | 1.96× | 49.08% | no |
| `get_task_context:context-markdown` | get_task_context | 1070 | 3858 | — | — | 43 | 2818 | 2.63× | 62.03% | no |
| `get_task_context:pack-markdown` | get_task_context | 1284 | 5364 | — | — | 43 | 2818 | 2.19× | 54.44% | no |
| `verify_patch:pass` | verify_patch | 72 | 230 | — | — | 1 | 54 | 0.75× | -33.33% | no |
| `verify_patch:fail` | verify_patch | 48 | 163 | — | — | 1 | 54 | 1.13× | 11.11% | no |
| `find_usages:default` | find_usages | 2783 | 11099 | — | — | 35 | 1868 | 0.67× | -48.98% | no |
| `find_usages:minimal` | find_usages | 809 | 2790 | — | — | 35 | 1868 | 2.31× | 56.69% | no |
| `find_usages:full` | find_usages | 2783 | 11099 | — | — | 35 | 1868 | 0.67× | -48.98% | no |
| `get_symbol:small` | get_symbol | 116 | 452 | 20 | 82.76% | 1 | 53 | 0.46× | -118.87% | no |
| `get_symbol:large` | get_symbol | 311 | 1176 | 194 | 37.62% | 1 | 341 | 1.1× | 8.8% | no |
| `get_outline:auth` | get_outline | 622 | 2435 | — | — | 1 | 341 | 0.55× | -82.4% | no |
| `get_change_impact:default` | get_change_impact | 3213 | 11984 | — | — | 27 | 1644 | 0.51× | -95.44% | no |
| `get_change_impact:compact` | get_change_impact | 3262 | 12059 | — | — | 27 | 1644 | 0.5× | -98.42% | no |
| `search:default` | search | 230 | 838 | — | — | 1 | 193 | 0.84× | -19.17% | no |
| `search:minimal` | search | 118 | 404 | — | — | 1 | 193 | 1.64× | 38.86% | no |
| `search:toon` | search | 184 | 586 | — | — | 1 | 193 | 1.05× | 4.66% | no |
| `get_untested_symbols` | get_untested_symbols | 3448 | 13523 | — | — | 40 | 2152 | 0.62× | -60.22% | no |
| `get_dead_code` | get_dead_code | 2731 | 10985 | — | — | 24 | 1031 | 0.38× | -164.89% | no |
| `budget-auto:get_untested_symbols` | get_untested_symbols | 1222 | 4778 | — | — | 9 | 817 | 0.67× | -49.57% | yes |
| `budget-auto:get_dead_code` | get_dead_code | 1686 | 6940 | — | — | 10 | 639 | 0.38× | -163.85% | yes |
| `budget-auto:get_change_impact` | get_change_impact | 2218 | 8240 | — | — | 20 | 1448 | 0.65× | -53.18% | yes |
| `budget-auto:find_usages` | find_usages | 1570 | 6163 | — | — | 17 | 1260 | 0.8× | -24.6% | yes |

### Pack vs raw reads (canonical task, exact o200k)

Task `change token signing behavior`, budget 16000: pack **2024** tokens vs
reading the 5 task-relevant files raw **923** tokens and all 43 source files
raw **2818** tokens. So on this tiny fixture the pack is **28.2% smaller** than
reading all source, and 2.2x the 5 task files.

## Methodology

### Exact o200k decomposition

All text is normalized first: temp root → `<ROOT>`, 16-hex `packId` →
`0000000000000000`, `_duplicate_warning` removed (session dedupe noise),
`logRef` → `<LOG_REF>`, and `"score": <float>` rounded to 2 decimals for
context arms (full-precision similarity floats vary in the last digits). Pack
JSON has no `score`. Token counts are `gpt-tokenizer/encoding/o200k_base`
encodes of the normalized text.

The decomposition is exact (components sum to the measured total, `boundaryTokens
= 0`):

- `rawContentTokens` = Σ `tok(file.content)` (unescaped source text).
- `jsonEscapingTokens` = content marginal `tok(pack) − tok(pack with every
  file.content = "")` minus `rawContentTokens` (quotes, `\n` escapes, boundaries).
- `perFileMetadataTokens` = `tok(pack) − tok(pack without files)` minus the
  content marginal (path/status/sha256/truncated keys).
- `allowedPathsTokens` = `tok(pack) − tok(pack without allowedPaths)`.
- `envelopeTokens` = remainder: top-level keys (`packId`, `task`, `mode`,
  `root`, `base`, `checks`, `patchContract`, `tokenBudget`, `estimatedTokens`,
  `maxAttempts`, `attempts`) and JSON punctuation.
- Sub-details (`checks`, `patchContract`, `task`, `sha256` values) are measured
  as marginals but are not added to the sum.

### Budget utilisation and thresholds

`thresholds.json` holds the committed gates; `run.ts --check` enforces them
against both fresh and committed results and `pack.test.ts` enforces them on
the committed JSON in CI:

- reported `estimatedTokens ≤ budget` for every task (hard invariant);
- exact o200k over-budget ≤ 200 tokens and ≤ 9% (`maxExactOverBudgetTokens`,
  `maxExactOverBudgetPct`);
- for budget-bound tasks (3 tasks: two sample-repo at 2000, ticket-gate at 900),
  unused budget ≤ 5%; all three currently exceed it (up to 24.65%);
- every task's `requiredFiles` (hinted/direct targets) present — one is
  currently missing (`ticket-edit-en-admin-reason`);
- the failures above are listed verbatim in `knownFailures` in
  `thresholds.json`; any other failure, or a changed figure, still fails;
- overall labeled evidence recall ≥ 0.71 and truncated-file evidence recall ≥
  0.14 — these are baseline floors; the current values are 37/45 = 0.8222 and
  2/4 = 0.5;
- repeated identical call gives the same normalized golden hash and the same
  `packId` (determinism + packId stability);
- when the pack shape exposes per-file `rank`, emission must follow rank
  (`requireRankOrderWhenSupported`; currently skipped because the classic JSON
  shape emits alphabetically);
- response-budget `auto` must trim and reduce tokens for the four heavy tools
  versus the same tools with the budget off (currently 64.6% / 38.3% / 31.0% /
  43.6% fewer tokens);
- `requireRustParity` is `false` until the Rust binary is built; the optional
  parity arm hashes the normalized pack from the Rust server and compares it to
  TS (`rustParity.match`).

`packId` is omitted from committed results (it derives from the temp root);
stability is recorded as a boolean.

### Old/new shape tolerance (workers 172 / 173)

The bench detects optional fields (`files[].rank`, `files[].lines`,
`files[].outline`, `rankedOrder`, `format`) and records a `schemaVariant`
(`json-classic` today). Scoring uses `rank` when present (MRR by rank,
`emittedMatchesRank`), falls back to emission order otherwise. `output_format:
"markdown"` on pack is measured only when the response is no longer a JSON
pack; before that the arm is explicit `unsupported`. `pack.test.ts` constructs
a synthetic new-shape pack to prove those paths work. After worker 172 merges,
run `run.ts --update` and the new variant/hash/rank checks become the baseline;
after worker 173 changes oneshot prompts, re-run `benchmarks/oneshot/run-offline.ts
--update` (prompt hash changes, behavioral metrics must not).

## Findings and honest gaps

- **Tight budgets are under-filled:** the three budget-bound tasks leave
  12.55–24.65% of the budget unused, and none goes over it in exact o200k.
- **Metadata share:** per-file metadata is 13–33% of the pack; the envelope is
  2–14% on existing-repo packs and 79% on the 1-file create pack.
- **Truncated files lose evidence:** 2 of 4 labeled evidence lines in truncated
  files are present in the emitted content.
- **Russian natural-language selection is narrower:** `understand-ru-natural-auth`
  and `ticket-edit-ru-subscription` each emit 3 files (2/3 evidence).
- **Pack vs context is not one-directional:** context markdown is cheaper than
  pack JSON on `understand-en-natural-auth` (1831 vs 2374) and
  `ticket-edit-ru-subscription` (495 vs 1011), while pack is cheaper on
  `edit-en-hinted-token` (1178 vs 3643) and far cheaper on the create pack
  (135 vs 1926). They answer different jobs; the table shows both.
- **`get_change_impact:compact` is not cheaper on small lists:** 3262 vs 3213
  tokens for `src/token.ts` (compact paging envelope outweighs the page). The
  audit's expectation that compact/observation saves tokens does not hold at
  this size.
- **`get_symbol` on small symbols loses to raw reads:** 116 tokens vs 53 raw
  (overhead 82.8%); on the larger `AuthService` symbol it wins (311 vs 341,
  break-even 1.1×, overhead 37.6%). `find_usages:minimal` saves 71% vs default
  (809 vs 2783) but the default still exceeds raw reading the referenced files
  (1868) on this fixture.
- **Response-budget `auto` works on the heavy tools** (used via
  `TRACE_MCP_RESPONSE_TOKEN_BUDGET=auto` on a separate isolated server): it
  trims all four arms and cuts 31–65% of tokens, at the cost of dropping list
  items (`get_untested_symbols` 3448 → 1222).
- **Rust parity is not measured here:** `rust/target/debug/trace` is not built
  in this checkout; the optional arm compares normalized pack hashes when it
  exists. Rust pack-mode support exists (`rust/crates/trace-mcp/tests/task_pack.rs`),
  so the arm is runnable with `cd rust && cargo build -p trace-cli`.
- **No latency or token-budget sweep yet:** this is a single-budget-per-task,
  deterministic token/recall suite; latency (P2-4) and a budget sweep remain
  follow-ups. The skeleton-gate corpus is not committed, so its negative result
  is documented rather than re-run.
