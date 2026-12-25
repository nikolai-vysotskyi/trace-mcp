---
title: "TOON Output Format — Measured Token Savings on Real Tool Calls"
description: "Real-world token measurements for trace-mcp's TOON (Token-Oriented Object Notation) output format across tabular MCP tool responses."
category: benchmarks
updated: 2026-12-25
---

# TOON Token Savings — Measured

<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@type": "TechArticle",
  "headline": {{ page.title | jsonify }},
  "description": {{ page.description | jsonify }},
  "url": "https://trace-mcp.com/toon-savings.html",
  "datePublished": "2026-05-15",
  "dateModified": {{ page.updated | jsonify }},
  "author": {
    "@type": "Person",
    "name": "Nikolai Vysotskyi",
    "url": "https://github.com/nikolai-vysotskyi"
  },
  "publisher": {
    "@type": "Person",
    "name": "Nikolai Vysotskyi",
    "url": "https://github.com/nikolai-vysotskyi"
  },
  "mainEntityOfPage": {
    "@type": "WebPage",
    "@id": "https://trace-mcp.com/toon-savings.html"
  }
}
</script>
This document captures real-world token measurements for the TOON output
format wired across trace-mcp tools, plus the independent `search_text`
`grouping: "by_file"` reshape. Encoding is one of several levers on response
size — presets, `compact_schemas` and the reshapes below are collected in [how
to cut Claude Code token usage](reduce-claude-code-token-usage.md), and the
end-to-end cost of a real task is measured on somebody else's repositories in
the [PR review context benchmark](pr-context-benchmark.md).

## TL;DR — which tools support TOON

After benchmarking, TOON is wired only on the five tools where it is a clear
net win on representative payloads:

| tool                  | measured savings | why                                                     |
|-----------------------|-----------------:|---------------------------------------------------------|
| `query_decisions`     | **+31.4%**       | Homogeneous row-shaped decisions; pure table mode.      |
| `get_outline`         | **+28.8%**       | Flat symbol records; pure table mode.                   |
| `get_changed_symbols` | **+21.5%**       | Flat change records; pure table mode.                   |
| `search`              | **+16.4%**       | Flat item records; mild table-mode amortization.        |
| `get_feature_context` |  **+7.9%**       | Mostly flat items; modest gain.                         |

For every other tool TOON is off by default and the parameter is not
accepted in the schema — the per-tool `toon` parameter is listed with each
tool in the [tools reference](tools-reference.md). To see what the encoding is
worth on your own traffic rather than on this corpus, `get_real_savings` and
`get_optimization_report` report it per session ([analytics](analytics.md)).

## Auto mode — `output_format: "auto"`

TOON wins on tabular payloads and loses on nested/list-mode ones, so asking
every caller to know which tool is which is brittle. `output_format: "auto"` is
a per-call mode in the shared encoder (`src/tools/_common/output-format.ts`)
that encodes the **whole payload** both ways and emits TOON only when the TOON
text is at most **85% of the compact JSON text's UTF-8 byte length** (i.e. saves
≥15% bytes); otherwise it returns JSON unchanged. `_meta`, `error` and envelope
fields are part of both candidates and are never stripped to win the size test.
The threshold uses an integer comparison (`toon * 100 <= json * 85`) so the
exact 85% boundary is deterministic. TOON encoding errors fall back to JSON
exactly like the existing `"toon"` path.

- The default stays `json`; `"toon"` still forces TOON; `"auto"` is opt-in.
- All 13 tools that accept `output_format: "toon"` accept `"auto"` through the
  same `OutputFormatSchema` (`search`, `get_outline`, `get_feature_context`,
  and the ten analysis/git/memory/session keepers). The three navigation tools
  that branch on the format route `"auto"` through the shared encoder too.
- No global config/env default was added in this change, so default behaviour
  is unchanged.
- For `search`, `get_outline` and `get_feature_context` the JSON output goes
  through the server's `jh` helper (`sanitizeValue`, `_hints`, budget notices,
  null stripping). `auto` compares TOON against that **actual JSON text** and,
  when JSON wins (or TOON encoding fails), returns it verbatim: an `auto` reply
  that does not pick TOON is byte-for-byte identical to `"json"`, and one that
  picks TOON is byte-for-byte the `"toon"` reply. The other ten tools' JSON
  path is `JSON.stringify`, so their fallback is unchanged.

### Measured on the committed fixture — bytes, not user tokens

Script: [`scripts/bench-toon-auto.ts`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/scripts/bench-toon-auto.ts).
It runs the real registered handlers in-process against an isolated copy of the
46-file [`benchmarks/token-economy/fixtures/sample-repo`](https://github.com/nikolai-vysotskyi/trace-mcp/tree/master/benchmarks/token-economy/fixtures/sample-repo)
(temp `TRACE_MCP_DATA_DIR`, no daemon, no live `~/.trace`), captures the JSON
payload, normalizes the temp root to `<ROOT>`, and re-encodes the **same
payload** as JSON, TOON (forced), and `auto`.

> **These are UTF-8 byte counts on fixture payloads, not user-token
> measurements.** Actual token savings depend on the consumer tokenizer. Six of
> the nine tools below (`find_usages`, `get_task_context` pack, `get_symbol`,
> `get_change_impact`, `get_dead_code`, `search_text`) do not currently declare
> `output_format` in their schema, so their rows are a forecast from re-encoding
> the returned JSON payload; `search`, `get_outline`, and `get_untested_symbols`
> declare `output_format`. On a live server `search`/`get_outline` JSON goes
> through `jh` (hints, budget notices, null stripping); the hints and notices
> dominate on this fixture, so the decisions above stand.

| tool | scenario | items | json_bytes | toon_bytes | ratio (toon/json) | toon mode | auto | auto_bytes | bytes_saved |
|---|---|---:|---:|---:|---:|:---:|:---:|---:|---:|
| `search` | search query=token limit=20 | 4 | 1267 | 960 | 0.758 | table | toon | 960 | 307 |
| `get_outline` | get_outline src/auth.ts | 13 | 2470 | 1605 | 0.650 | table | toon | 1605 | 865 |
| `find_usages` | find_usages symbol_id=signToken | 34 | 11162 | 6856 | 0.614 | list | toon | 6856 | 4306 |
| `get_task_context` | mode=pack task=change token signing behavior | 20 | 10266 | 9413 | 0.917 | table | json | 10266 | 0 |
| `get_symbol` | get_symbol signToken | 1 | 346 | 325 | 0.939 | list | json | 346 | 0 |
| `get_change_impact` | get_change_impact file_path=src/token.ts | 25 | 11260 | 11033 | 0.980 | table | json | 11260 | 0 |
| `get_dead_code` | default multi-signal | 25 | 11545 | 6649 | 0.576 | list | toon | 6649 | 4896 |
| `get_untested_symbols` | default all_symbols | 59 | 13523 | 9536 | 0.705 | table | toon | 9536 | 3987 |
| `search_text` | query=signToken grouping=by_file | 25 | 6716 | 8060 | 1.200 | list | json | 6716 | 0 |
| **TOTAL** | 9 scenarios | — | **68555** | **54437** | **0.794** | — | — | **54194** | **14361** |

Auto picked TOON on **5 of 9** scenarios and saved **14,361 bytes (20.9% of
JSON)** in aggregate. Forcing TOON on all nine would be 54,437 bytes (14,118
saved, 20.6%) — auto is smaller in total because it keeps `search_text` as JSON
instead of paying its 1.20× list-mode regression, and it also keeps JSON where
TOON's win is under the 15% cutoff (`get_task_context` pack 0.917, `get_symbol`
0.939, `get_change_impact` 0.980).

Shape findings (consistent with the earlier self-index measurements above):

- **Table-mode payloads win** (`search`, `get_outline`,
  `get_untested_symbols`). They clear the 85% cutoff comfortably.
- **`search_text` remains a list-mode loser** (`context[]`/nested `hits[]`), so
  auto returns JSON; it was not reshaped in this change.
- **Pack/impact/single-source payloads stay JSON** — their TOON encoding is
  only 2–8% smaller, under the 15% threshold, so paying decode/read overhead for
  TOON is not worth it.
- **`find_usages` and `get_dead_code` can still land in list mode and win by
  bytes on a small fixture** (repetitive rows), while the earlier 567-reference
  self-index run measured `find_usages` at −8.4% bytes. Auto handles both
  outcomes without a per-tool decision: TOON when the bytes prove it, JSON
  otherwise. No payload scalarisation/reshape was added to either tool.

Run it:

```bash
pnpm exec tsx scripts/bench-toon-auto.ts
```

## Why we removed TOON from 4 tools

| tool                | measured | reason                                                                                          |
|---------------------|---------:|-------------------------------------------------------------------------------------------------|
| `find_usages`       |  -17.5%  | Each reference carries a nested `symbol{}` block → list mode → header overhead per row.         |
| `search_text`       |  -25.5%  | Multi-line `context[]` arrays per match → list mode. Use `grouping: "by_file"` for +20.8% instead. |
| `get_artifacts`     |  -15.2%  | Artifact kinds are heterogeneous; field schemas diverge between rows → list mode.               |
| `get_context_bundle`|  -10.1%  | Nested `primary`/`imports` structure plus small typical size — fixed TOON preamble dominates.   |

`@toon-format/toon` remains a project dependency because the five keepers
above still rely on it.

## Internal mechanism — table mode vs list mode

TOON has two output shapes (driven entirely by the encoder, not by the
caller):

- **Table mode** (`[N]{col1, col2, col3}:`) — emitted only when every row in
  an array contains the **same scalar-only fields** (string, number, bool,
  null). One header amortizes over all rows; each row collapses to a single
  CSV-like line. This is where TOON wins.
- **List mode** (YAML-style nested keys) — emitted when any row has a
  nested object, an inner array, or differs in field set. Each row pays its
  own field labels; the header amortization disappears. TOON loses here vs
  JSON because JSON's `{"k":` is already terse.

The `scripts/toon-diagnostic-2.ts` script reproduces the breakeven curve.
Sample output (n = rows per array, Δ% = TOON savings over JSON):

```
N  | scalar-only (table)   | with array tags         | with nested obj
   | json   toon  Δ%   mode| json   toon  Δ%    mode | json   toon  Δ%    mode
---|----------------------|------------------------|------------------------
 10|  185    130  +29.7  T |  255   333  -30.6   L  |  354   443  -25.1   L
 20|  365    250  +31.5  T |  505   663  -31.3   L  |  704   883  -25.4   L
 50|  905    610  +32.6  T | 1255  1653  -31.7   L  | 1754  2203  -25.6   L
100| 1805   1210  +33.0  T | 2505  3303  -31.9   L  | 3504  4403  -25.7   L
```

Key observations:

- A **single inner `tags: [...]` array per row collapses the win into a
  ~30% regression** — the encoder falls out of table mode.
- A **single nested `symbol: {...}` object per row** is similarly fatal
  (~25% regression).
- Table-mode wins grow with column count: for 20 scalar columns × 20 rows
  the encoder reaches **+47.4%** vs JSON. This matches what `query_decisions`
  hits in production.

The four loser tools all land in list mode by construction:
`find_usages` has nested `symbol{}`, `search_text` has `context[]`,
`get_artifacts` row shapes vary per kind, `get_context_bundle` payloads
are deeply nested and small.

## Methodology

- Script: [`scripts/bench-toon.ts`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/scripts/bench-toon.ts) for the
  per-tool numbers; [`scripts/toon-diagnostic-2.ts`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/scripts/toon-diagnostic-2.ts)
  for the table-vs-list-mode curve.
- Invocation pattern: each registered MCP tool's closure is captured via a
  fake `server.tool(...)`. This bypasses the MCP transport but exercises the
  identical handler code that ships in production.
- Corpus for live-DB scenarios: a snapshot copy of the trace-mcp self-index
  (1,501 indexed files, 9,467 symbols).
- Corpus for fixture-only scenarios (`query_decisions`,
  `get_changed_symbols`): in-memory stores seeded with realistic shapes.
- Tokenizer: [`gpt-tokenizer`](https://www.npmjs.com/package/gpt-tokenizer)
  with the **cl100k_base** encoding. This is a GPT-4 / Claude family proxy.
  Anthropic's tokenizer is not publicly released; cl100k_base is the
  closest open approximation.
- Roundtrip assertion: every TOON output is decoded via
  `@toon-format/toon`'s `decode()` and structurally compared to the JSON
  payload, with a ~1e-6 relative tolerance for float precision.

Run it:

```bash
pnpm exec tsx scripts/bench-toon.ts
pnpm exec tsx scripts/toon-diagnostic-2.ts
```

## Overall — JSON vs TOON (original 9-tool sweep)

| scenario | json_tokens | toon_tokens | savings_pct | json_bytes | toon_bytes | bytes_savings_pct | notes |
|---|---:|---:|---:|---:|---:|---:|---|
| search query=register limit=30 | 3319 | 2776 | **16.4%** | 12052 | 9729 | 19.3% | KEEP — 25 items |
| get_outline store.ts | 5330 | 3793 | **28.8%** | 19520 | 13216 | 32.3% | KEEP — 92 symbols |
| find_usages fqn=Store | 46662 | 54840 | -17.5% | 190771 | 206704 | -8.4% | REMOVED — 567 references |
| get_feature_context token_budget=2000 | 2965 | 2730 | **7.9%** | 10810 | 9787 | 9.5% | KEEP — 11 items |
| get_context_bundle encodeResponse | 129 | 142 | -10.1% | 470 | 465 | 1.1% | REMOVED — small payload |
| query_decisions limit=20 | 3129 | 2146 | **31.4%** | 11062 | 6960 | 37.1% | KEEP — 20 decisions |
| get_artifacts limit=50 | 1391 | 1602 | -15.2% | 4636 | 5233 | -12.9% | REMOVED — 30 artifacts |
| get_changed_symbols since=HEAD~1 | 288 | 226 | **21.5%** | 892 | 557 | 37.6% | KEEP — 0 changes |
| search_text flat (toon) | 2160 | 2710 | -25.5% | 7850 | 8394 | -6.9% | REMOVED — 50 hits |

## search_text — flat vs by_file (TOON removed, grouping kept)

All percentages are computed against the **flat-json baseline** (2160 tokens
/ 7850 bytes for the same 50-hit corpus). `output_format: "toon"` is no
longer accepted on this tool; `grouping: "by_file"` stays and, as of
TRA-711, is the **default** — `grouping: "flat"` is the opt-out.

| scenario | json_tokens | savings_pct | json_bytes | bytes_savings_pct | notes |
|---|---:|---:|---:|---:|---|
| search_text flat | 2160 | 0% | 7850 | 0% | baseline |
| search_text by_file | 1710 | **+20.8%** | 5826 | +25.8% | 8 files, 50 hits |

`grouping: "by_file"` is a pure structural reshape — it deduplicates file
paths under nested `files[].hits[]` buckets. It is lossless and independent
of `output_format`.

## Caveats

1. **Tokenizer**: cl100k_base is a *proxy* for Anthropic's tokenizer. Real
   Claude-side savings can differ by ±2-3 percentage points.
2. **Float precision**: TOON rounds high-precision floats below ~8
   significant digits (e.g. PageRank scores). For human-readable outputs
   this is invisible; for callers that hash JSON output, it is a real
   semantic difference.
3. **Single-sample bench**: each scenario runs once. The retrieval tools are
   deterministic given a fixed DB, so this is fine for token counts.
4. **Corpus is one repo**: trace-mcp's self-index. Results will shift on
   other codebases — wider repos with longer file paths boost `by_file`
   more; repos with sparser fields and shorter strings boost TOON more.

## Recommendation

- TOON is enabled (and worth selecting via `output_format: "toon"`) on
  exactly five tools: `query_decisions`, `get_outline`, `get_changed_symbols`,
  `search`, `get_feature_context`.
- For everything else, JSON is the default and the only accepted output
  format. The encoder regression on heterogeneous / nested / small payloads
  outweighs any benefit.
- For `search_text`, `grouping: "by_file"` is the default (TRA-711) — a
  clean +20.8% lossless win whenever paths repeat across hits, unrelated to
  TOON. `grouping: "flat"` restores the old `matches[]` shape.
- Document the float-precision caveat for callers that hash or diff
  responses.

## Wave 2 candidates — measured

Forecasted savings if the same `output_format: "toon"` switch were wired into
each of the candidates below. **These tools are NOT wired** — this is a
measurement-only pass to decide which to wire in a follow-up.

Each row encodes the JSON payload returned by the production handler, then
re-encodes the same payload via `encodeResponse(..., "toon")`. Tokenised
with cl100k_base, roundtripped via `@toon-format/toon`'s `decode()` against
the parsed JSON with the loose-float comparator. Sorted by `savings_pct`
descending.

| scenario | items | json_tokens | toon_tokens | savings_pct | mode | notes |
|---|---:|---:|---:|---:|:---:|---|
| get_risk_hotspots limit=30 | 30 | 1338 | 758 | **+43.3%** | table | flat scalar rows |
| analyze_perf top=30 | 15 | 530 | 301 | **+43.2%** | table | seeded latency stats, 7 scalar columns |
| get_git_churn limit=50 | 50 | 2634 | 1604 | **+39.1%** | table | flat scalar rows |
| get_coupling limit=50 | 50 | 1733 | 1096 | **+36.8%** | table | flat scalar rows |
| get_pagerank limit=50 | 50 | 1634 | 1045 | **+36.0%** | table | only 2 columns but very repetitive |
| get_complexity_report limit=50 | 50 | 3057 | 2075 | **+32.1%** | table | flat scalar rows |
| get_refactor_candidates limit=40 | 40 | 1932 | 1387 | **+28.2%** | table | flat scalar rows |
| predict_bugs limit=40 | 40 | 8877 | 6965 | **+21.5%** | table | risky-control beat the prediction — see Surprises |
| get_untested_symbols scope=exports_only (project-wide) | 907 | 51903 | 40937 | **+21.1%** | table | flat scalar rows |
| list_pins (2 seeded) | 2 | 88 | 71 | +19.3% | table | tiny payload — fixed preamble dominates |
| get_untested_symbols max_results=80 | 80 | 14280 | 13098 | +8.3% | table | signature strings dilute the win |
| get_tests_for output-format.ts | 1 | 44 | 44 | 0% | table | single-row payload — no amortization |
| get_dead_code mode=exports_only (project-wide) | 100 | 5716 | 6707 | **-17.3%** | list | re-measured via the replacement call — row shapes are not uniform |
| get_dead_code limit=30 | 30 | 2425 | 2822 | **-16.4%** | list | nested `signals{}` object per row → list mode |
| get_implementations name=LanguagePlugin | 33 | 2292 | 2683 | **-17.1%** | list | `via: string \| string[]` → list mode |

Skipped on this corpus (no bundles installed locally):
- `list_bundles` — empty payload
- `search_bundles` — empty payload

## Wave 2 recommendation

**Wire `output_format: "toon"` into these 10 tools** — every one is in table
mode with the loose-float roundtrip clean, and savings cross the **+15%
cutoff** we established for the original five keepers:

| tool | measured savings | mode |
|---|---:|:---:|
| `get_risk_hotspots` | +43.3% | table |
| `analyze_perf` | +43.2% | table |
| `get_git_churn` | +39.1% | table |
| `get_coupling` | +36.8% | table |
| `get_pagerank` | +36.0% | table |
| `get_complexity_report` | +32.1% | table |
| `get_refactor_candidates` | +28.2% | table |
| `predict_bugs` | +21.5% | table |
| `get_untested_symbols` (`scope: exports_only`) | +21.1% | table |

**Do not wire** these — savings below the +15% cutoff or list-mode regression:

| tool | measured | reason |
|---|---:|---|
| `list_pins` | +19.3% above cutoff, but typical payload is ~2-10 rows × 88-300 tokens — TOON's fixed preamble dominates at this scale and a single pin payload is already small. Wire only if usage tests show consistent ≥10-pin payloads in practice. |
| `get_untested_symbols` | +8.3% | Per-row `signature` and `level` strings drown out the column-header amortization. |
| `get_tests_for` | 0% | Single-row payloads are typical; no amortization possible. |
| `get_dead_code` | -16.4% / -17.3% | Nested `signals{ import_graph, call_graph, barrel_exports }` per row forces list mode in the default mode. The `exports_only` payload was carried by the retired `get_dead_exports` alias and had measured +21.2%; re-measured through `get_dead_code { mode: "exports_only" }` in 2026-08 it lands at -17.3%, so it was deliberately *not* moved onto the allowlist (TRA-240). |
| `get_implementations` | -17.1% | `via: string \| string[]` makes row shapes heterogeneous → list mode. |

## Wave 2 surprises

1. **`predict_bugs` landed in table mode at +21.5%.** Prediction said the
   per-row `signals: string[]` array would force list mode (-25%-ish, like
   `find_usages`). What actually happens: in this corpus most predictions
   have an *empty* `signals` array, and the TOON encoder keeps table mode
   when every row's array field has the same length. The win is real but
   could degrade on a repo where `signals` is densely populated — re-measure
   before wiring on a high-churn repo.
2. **`list_pins` (2 seeded rows) only saves 19.3%.** The fixed TOON preamble
   is ~10-15 tokens; on a 2-row payload it eats most of the column-header
   amortization. The savings curve crosses +30% somewhere around 8-10 pins.
3. **`get_pagerank` saves +36.0% on just two columns (`file`, `score`).**
   The win is driven entirely by the repetitive `file` paths — TOON strips
   the per-row key labels, JSON repeats `"file":` for every row.
4. **`get_implementations` regressed even though no row's `via` was an
   array** in this run (33 implementors of LanguagePlugin, all with single
   `extends`). The encoder still went list mode — likely because of the
   union-typed field shape across encoder probing, or because some rows have
   `signature: null`. Investigate before wiring.
5. **`analyze_perf` is tied for first place at +43.2%** — that is the
   strongest predicted candidate by a wide margin, despite being seeded with
   synthetic latency stats. A real persistent-telemetry payload (24h/7d
   windows) would benefit even more.
