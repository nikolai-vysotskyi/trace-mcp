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

## Latest result (2026-12-25)

These figures are historical. The `ticket-gate` rows were measured before that
fixture and its tasks were renamed, so they do not describe the current files
byte for byte. The pack engine has also changed since this date, and `--check`
and `--update` currently stop on four threshold failures.

### Task arms — exact o200k tokens

`Unused` = `(budget − exactTokens) / budget × 100`; negative means exact o200k
exceeded the budget (see estimator finding below). `Truncated` = truncated
files / total files. `Evidence` = found / labeled needles; `Truncated ev.` is
the subset of needles that live in truncated files.

| Task | Fixture | Mode | Budget | Pack | Raw content | Escaping | Metadata | Envelope | allowedPaths | Unused | Truncated | Files | Evidence | Truncated ev. |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `understand-en-hinted-token` | sample-repo | understand | 16000 | 3031 | 1344 (44.34%) | 237 (7.82%) | 1177 (38.83%) | 105 (3.46%) | 168 (5.54%) | 81.06% | 0/20 | 20 | 4/5 (80%) | 0/0 |
| `understand-en-natural-auth` | sample-repo | understand | 16000 | 3384 | 1654 (48.88%) | 309 (9.13%) | 1162 (34.34%) | 101 (2.98%) | 158 (4.67%) | 78.85% | 0/20 | 20 | 4/4 (100%) | 0/0 |
| `understand-ru-hinted-decode` | sample-repo | understand | 16000 | 2472 | 855 (34.59%) | 148 (5.99%) | 1187 (48.02%) | 105 (4.25%) | 177 (7.16%) | 84.55% | 0/20 | 20 | 2/3 (67%) | 0/0 |
| `understand-ru-natural-auth` | sample-repo | understand | 16000 | 1196 | 743 (62.12%) | 160 (13.38%) | 171 (14.3%) | 104 (8.7%) | 18 (1.51%) | 92.53% | 0/3 | 3 | 2/3 (67%) | 0/0 |
| `edit-en-hinted-token` | sample-repo | edit | 16000 | 3125 | 1422 (45.5%) | 245 (7.84%) | 1181 (37.79%) | 107 (3.42%) | 170 (5.44%) | 80.47% | 0/20 | 20 | 2/3 (67%) | 0/0 |
| `edit-en-natural-expiry` | sample-repo | edit | 16000 | 3448 | 1728 (50.12%) | 286 (8.29%) | 1170 (33.93%) | 100 (2.9%) | 164 (4.76%) | 78.45% | 0/20 | 20 | 2/3 (67%) | 0/0 |
| `edit-ru-hinted-email` | sample-repo | edit | 16000 | 3705 | 1936 (52.25%) | 342 (9.23%) | 1163 (31.39%) | 106 (2.86%) | 158 (4.26%) | 76.84% | 0/20 | 20 | 2/3 (67%) | 0/0 |
| `edit-ru-natural-expiry` | sample-repo | edit | 16000 | 3453 | 1728 (50.04%) | 286 (8.28%) | 1170 (33.88%) | 105 (3.04%) | 164 (4.75%) | 78.42% | 0/20 | 20 | 3/3 (100%) | 0/0 |
| `edit-en-tight-budget-token` | sample-repo | edit | 2000 | 2155 | 596 (27.66%) | 103 (4.78%) | 1189 (55.17%) | 99 (4.59%) | 168 (7.8%) | -7.75% | 4/20 | 20 | 0/3 (0%) | 0/3 |
| `understand-en-tight-budget-auth` | sample-repo | understand | 2000 | 2162 | 616 (28.49%) | 107 (4.95%) | 1180 (54.58%) | 101 (4.67%) | 158 (7.31%) | -8.1% | 6/20 | 20 | 1/3 (33%) | 1/3 |
| `create-en-session` | sample-repo | create | 3000 | 128 | 0 (0%) | 0 (0%) | 18 (14.06%) | 102 (79.69%) | 8 (6.25%) | 95.73% | 0/1 | 1 | 0/0 | 0/0 |
| `ticket-understand-en` | ticket-gate | understand | 16000 | 1457 | 844 (57.93%) | 165 (11.32%) | 305 (20.93%) | 102 (7%) | 41 (2.81%) | 90.89% | 0/5 | 5 | 4/4 (100%) | 0/0 |
| `ticket-edit-en-admin-reason` | ticket-gate | edit | 16000 | 1454 | 844 (58.05%) | 165 (11.35%) | 305 (20.98%) | 99 (6.81%) | 41 (2.82%) | 90.91% | 0/5 | 5 | 3/3 (100%) | 0/0 |
| `ticket-edit-ru-subscription` | ticket-gate | edit | 16000 | 1186 | 734 (61.89%) | 138 (11.64%) | 181 (15.26%) | 94 (8.85%) | 28 (2.36%) | 92.59% | 0/3 | 3 | 2/3 (67%) | 0/0 |
| `ticket-edit-tight-budget` | ticket-gate | edit | 900 | 896 | 362 (40.4%) | 86 (9.6%) | 311 (34.71%) | 96 (10.71%) | 41 (4.58%) | 0.44% | 2/5 | 5 | 1/2 (50%) | 0/1 |

### Context / markdown arms (same task, exact o200k on normalized text)

| Task | Pack JSON | Context JSON | Context markdown | Pack markdown |
| --- | ---: | ---: | ---: | ---: |
| `understand-en-hinted-token` | 3031 | 3052 | 2110 | unsupported (old shape) |
| `understand-en-natural-auth` | 3384 | 2634 | 1831 | unsupported (old shape) |
| `understand-ru-hinted-decode` | 2472 | 3198 | 2180 | unsupported (old shape) |
| `understand-ru-natural-auth` | 1196 | 861 | 693 | unsupported (old shape) |
| `edit-en-hinted-token` | 3125 | 5198 | 3643 | unsupported (old shape) |
| `edit-en-natural-expiry` | 3448 | 5639 | 3941 | unsupported (old shape) |
| `edit-ru-hinted-email` | 3705 | 5156 | 3660 | unsupported (old shape) |
| `edit-ru-natural-expiry` | 3453 | 5192 | 3675 | unsupported (old shape) |
| `edit-en-tight-budget-token` | 2155 | 5190 | 3635 | unsupported (old shape) |
| `understand-en-tight-budget-auth` | 2162 | 2615 | 1851 | unsupported (old shape) |
| `create-en-session` | 128 | 2659 | 1926 | unsupported (old shape) |
| `ticket-understand-en` | 1457 | 1731 | 1343 | unsupported (old shape) |
| `ticket-edit-en-admin-reason` | 1454 | 2186 | 1619 | unsupported (old shape) |
| `ticket-edit-ru-subscription` | 1186 | 614 | 507 | unsupported (old shape) |
| `ticket-edit-tight-budget` | 896 | 2146 | 1618 | unsupported (old shape) |

`Pack markdown` is **unsupported** on the classic JSON shape: `output_format`
is ignored for `mode:"pack"` today and a JSON pack is returned. The bench
detects that by shape instead of failing, so once the model-facing text view
lands the arm flips to `supported` and measures the text response.

### Per-tool coverage — tokens, overhead share, break-even vs measured raw reads

`Content` = tokens of embedded source fields (`files[].content`, `source`);
`Overhead` = `(tokens − content)/tokens`. `Raw files/tokens` = full raw fixture
files referenced by the response (or all fixture source files for the
`get_task_context` arms), measured with the same o200k tokenizer — not
hand-written constants. `Saved` = `(raw − tool)/raw × 100`; negative means the
tool response is larger than raw reading. `Trimmed` = response-budget auto
trimmed the payload (`_warnings`).

| Arm | Tool | Tokens | Chars | Content | Overhead | Raw files | Raw tokens | Break-even | Saved | Trimmed |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| `get_task_context:pack` | get_task_context | 3136 | 10266 | 1448 | 53.83% | 43 | 2818 | 0.9× | -11.28% | no |
| `get_task_context:create` | get_task_context | 153 | 560 | 0 | 100% | — | — | — | — | no |
| `get_task_context:context` | get_task_context | 1435 | 5319 | — | — | 43 | 2818 | 1.96× | 49.08% | no |
| `get_task_context:context-markdown` | get_task_context | 1070 | 3858 | — | — | 43 | 2818 | 2.63× | 62.03% | no |
| `get_task_context:pack-markdown` | get_task_context | 3136 | 10266 | 1448 | 53.83% | 43 | 2818 | 0.9× | -11.28% | unsupported |
| `verify_patch:pass` | verify_patch | 72 | 227 | — | — | 1 | 54 | 0.75× | -33.33% | no |
| `verify_patch:fail` | verify_patch | 48 | 154 | — | — | 1 | 54 | 1.13× | 11.11% | no |
| `find_usages:default` | find_usages | 2757 | 11001 | — | — | 35 | 1868 | 0.68× | -47.59% | no |
| `find_usages:minimal` | find_usages | 796 | 2749 | — | — | 35 | 1868 | 2.35× | 57.39% | no |
| `find_usages:full` | find_usages | 2757 | 11001 | — | — | 35 | 1868 | 0.68× | -47.59% | no |
| `get_symbol:small` | get_symbol | 86 | 344 | 20 | 76.74% | 1 | 53 | 0.62× | -62.26% | no |
| `get_symbol:large` | get_symbol | 281 | 1068 | 194 | 30.96% | 1 | 341 | 1.21× | 17.6% | no |
| `get_outline:auth` | get_outline | 592 | 2327 | — | — | 1 | 341 | 0.58× | -73.61% | no |
| `get_change_impact:default` | get_change_impact | 3213 | 11984 | — | — | 27 | 1644 | 0.51× | -95.44% | no |
| `get_change_impact:compact` | get_change_impact | 3262 | 12059 | — | — | 27 | 1644 | 0.5× | -98.42% | no |
| `search:default` | search | 204 | 740 | — | — | 1 | 193 | 0.95× | -5.7% | no |
| `search:minimal` | search | 110 | 373 | — | — | 1 | 193 | 1.75× | 43.01% | no |
| `search:toon` | search | 153 | 480 | — | — | 1 | 193 | 1.26× | 20.73% | no |
| `get_untested_symbols` | get_untested_symbols | 3448 | 13523 | — | — | 40 | 2152 | 0.62× | -60.22% | no |
| `get_dead_code` | get_dead_code | 2731 | 10985 | — | — | 24 | 1031 | 0.38× | -164.89% | no |
| `budget-auto:get_untested_symbols` | get_untested_symbols | 1222 | 4778 | — | — | 9 | 817 | 0.67× | -49.57% | yes |
| `budget-auto:get_dead_code` | get_dead_code | 1686 | 6940 | — | — | 10 | 639 | 0.38× | -163.85% | yes |
| `budget-auto:get_change_impact` | get_change_impact | 2218 | 8240 | — | — | 20 | 1448 | 0.65× | -53.18% | yes |
| `budget-auto:find_usages` | find_usages | 1924 | 7590 | — | — | 22 | 1400 | 0.73× | -37.43% | yes |

### Pack vs raw reads (canonical task, exact o200k)

Task `change token signing behavior`, budget 16000: pack **3136** tokens vs
reading the 5 task-relevant files raw **923** tokens and all 43 source files
raw **2818** tokens. So on this tiny fixture the exact o200k pack is **11.3%
larger** than reading all source, and 3.4× the 5 task files. (The previous
`pack-efficiency` figure of 11.4% fewer used the repo's heuristic
`estimateTokens`, which under-counted this JSON by ~6%; exact o200k reverses
the sign. Both facts are reported; the pack's selection/budget mechanism is
designed for large repos, not a 46-file fixture.)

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
  unused budget ≤ 5%; current max unused is 0.44% (the two sample-repo tight
  tasks over-fill by 155–162 tokens instead);
- every task's `requiredFiles` (hinted/direct targets) present — currently 0
  missing;
- overall labeled evidence recall ≥ 0.71 and truncated-file evidence recall ≥
  0.14 — these are baseline floors; the current values are 32/45 = 0.7111 and
  1/7 = 0.1429;
- repeated identical call gives the same normalized golden hash and the same
  `packId` (determinism + packId stability);
- when the pack shape exposes per-file `rank`, emission must follow rank
  (`requireRankOrderWhenSupported`; currently skipped because the classic JSON
  shape emits alphabetically);
- response-budget `auto` must trim and reduce tokens for the four heavy tools
  versus the same tools with the budget off (currently 64.6% / 38.3% / 31.0% /
  30.2% fewer tokens);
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

- **Estimator gap:** on tight 20-file packs the server's `estimatedTokens`
  (`chars/4 × 1.15`, used for budget enforcement) is ≤ budget while exact
  o200k is **7.8–8.1% over** (2155/2000, 2162/2000). The benchmark records
  exact o200k and allows a bounded 9% overshoot rather than hiding it; this is
  audit item P2-3 (tokenizer-budget accuracy). `maxExactOverBudget*` should be
  tightened to 0 once the pack budget uses an exact/calibrated estimator.
- **Metadata dominates small packs:** `sha256` is ~36 tokens per existing file
  (20 files ≈ 720 tokens). Per-file metadata is 14–55% of the pack (31–55% on
  every 20-file pack); envelope is 3–11% on existing-repo packs and 79.7% on
  the 1-file create pack. Envelope removal (model-facing view) matters most
  for small/create packs; `allowedPaths` duplicates 1.5–7.8%.
- **Truncated files carry almost no evidence:** of 7 labeled evidence lines
  that live in truncated files, only **1** is present in the emitted content
  (14.3%); two tight-budget tasks had 0/3 evidence. This is exactly the
  `skeleton-gate` warning: structural selection must be measured, not assumed.
  It is recorded as a baseline floor and should improve sharply with worker
  172's structural outline/snippet allocation.
- **Russian natural-language selection is narrower:** `understand-ru-natural-auth`
  emits only 3 files (expected recall 2/4) and `ticket-edit-ru-subscription` 3
  files (2/3 evidence). Russian task tokens are not English intent keywords.
- **Pack vs context is not one-directional:** context markdown is cheaper than
  pack JSON on `understand-en-natural-auth` (1831 vs 3384) and
  `ticket-edit-ru-subscription` (507 vs 1186), while pack is cheaper on
  `edit-en-hinted-token` (3125 vs 3643) and far cheaper on the create pack
  (128 vs 1926). They answer different jobs; the table shows both.
- **`get_change_impact:compact` is not cheaper on small lists:** 3262 vs 3213
  tokens for `src/token.ts` (compact paging envelope outweighs the page). The
  audit's expectation that compact/observation saves tokens does not hold at
  this size.
- **`get_symbol` on small symbols loses to raw reads:** 86 tokens vs 53 raw
  (overhead 76.7%); on the larger `AuthService` symbol it wins (281 vs 341,
  break-even 1.21×, overhead 31%). `find_usages:minimal` saves 57% vs default
  (796 vs 2757) but the default still exceeds raw reading the referenced files
  (1868) on this fixture.
- **Response-budget `auto` works on the heavy tools** (used via
  `TRACE_MCP_RESPONSE_TOKEN_BUDGET=auto` on a separate isolated server): it
  trims all four arms and cuts 30–65% of tokens, at the cost of dropping list
  items (`get_untested_symbols` 3448 → 1222).
- **Rust parity is not measured here:** `rust/target/debug/trace` is not built
  in this checkout; the optional arm compares normalized pack hashes when it
  exists. Rust pack-mode support exists (`rust/crates/trace-mcp/tests/task_pack.rs`),
  so the arm is runnable with `cd rust && cargo build -p trace-cli`.
- **No latency or token-budget sweep yet:** this is a single-budget-per-task,
  deterministic token/recall suite; latency (P2-4) and a budget sweep remain
  follow-ups. The skeleton-gate corpus is not committed, so its negative result
  is documented rather than re-run.
