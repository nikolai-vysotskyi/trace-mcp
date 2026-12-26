---
noindex: true
---

# Token economy — TypeScript server response shaping

This note records the measurements, defaults, and compatibility constraints for
the Wave 5 token-economy changes on the TypeScript fallback MCP surface.

## What changed

| Area | File(s) | Behaviour |
| --- | --- | --- |
| Calibrated accounting | `src/utils/token-counter.ts` | New `estimateTokensAccurate`, `estimateTokensUpperBound`, `estimateTokensCalibrated`, `estimateJsonTokens`. The legacy `estimateTokens` formula is unchanged. |
| Deterministic serialization | `src/tools/_common/canonical-json.ts`, `output-format.ts` | Opt-in `{ deterministic: true }` sorts object keys recursively (JSON and TOON). Two-argument `encodeResponse` stays byte-identical. |
| Response budgets | `src/tools/_common/response-budget.ts`, `src/server/budget-defaults.ts` | Opt-in per-response token budget via env; tail-trims result arrays, reports omitted counts and continuation hints. Unset env = no-op. |
| Continuation hints | `response-budget.ts` | Responses that already carry explicit truncation markers gain an additive `continuation` object. No warning text is added by default. |
| Brief projections | `src/tools/_common/detail-level.ts` | New identifier-preserving `toBrief*` helpers; existing `compact*` minimal shapes unchanged. |
| Schema discovery | `src/server/tool-surface.ts` | `load_tools` names and buckets are sorted; `$schema` is stripped from inline schemas. Hints and deferred-tool discovery order unchanged. |
| Compact knobs | `src/server/compact-params.ts` | Budget/limit/detail knobs stay declared under `compact_schemas`, so Zod does not strip them at runtime. |
| Default result caps | `src/tools/_common/result-caps.ts` | `get_outline` 2,500 chars (`detail_level:"full"` opt-out), `get_symbol` 4,000-char source (`full:true` opt-out), `search`/`search_text` default limit 5, comprehension `get_task_context` 15,000 chars, `verify_patch` failures trimmed to failing checks/diagnostic; capped responses carry `truncated`, `_truncated`, `_hint`. |

## Token estimator accuracy

Calibrated against `gpt-tokenizer` (`cl100k_base` and `o200k_base`) on a
280-sample corpus covering repository source, Markdown, JSON, SQL, diffs,
minified code, indentation, CJK (Han/kana/Hangul), Cyrillic, Arabic, accented
Latin, emoji, base64 and hashes. MAPE is mean absolute percentage error.

| Estimator | cl100k MAPE | o200k MAPE | Notes |
| --- | --- | --- | --- |
| `estimateTokens` (legacy) | 24.2% | 22.7% | Kept byte-identical for pinned consumers. |
| `estimateTokensAccurate` (new) | 7.6% | 11.0% | Mean estimate, used for accounting/reporting. |
| `estimateTokensUpperBound` (new) | 16.1% vs `max(cl, o)` | — | Conservative; under by >10% on 1.1% (cl) / 1.4% (o) of samples. |

Script-specific breakdown (`estimateTokensAccurate` vs legacy):

- CJK: 9.2% vs 70.6% (cl100k).
- Emoji: 8.0% vs 69.0% (cl100k).
- Indentation runs and box-drawing collapse to roughly one token per run/frame
  rather than chars/4.

The estimator is a single linear pass, dependency-free at runtime
(`gpt-tokenizer` remains a devDependency used only in tests), and yields
deterministic output.

## Fixture measurements

Search result fixture: 20 symbols with `symbol_id`, `name`, `kind`, `fqn`,
`signature`, `summary`, `file`, `line`, `score`; plus `total` and `search_mode`.
Counts are `cl100k_base` / `o200k_base` tokens.

| Shape | Tokens (cl / o) | Change vs full |
| --- | --- | --- |
| Full JSON | 2073 / 2094 | — |
| Brief JSON (`toBriefSearchItems`, keeps `symbol_id`) | 873 / 894 | −57.9% (cl) |
| Minimal JSON (`compactSearchItems`, legacy, drops id) | 593 / 594 | −71.4% (cl) |

Brief shape keeps follow-up calls (`get_symbol(symbol_id)`) direct without an
extra search hop.

Budget enforcement fixture: 80 list items (`symbol_id`, `name`, `kind`, `file`,
`line`), `TRACE_MCP_RESPONSE_TOKEN_BUDGET=900`:

| Metric | Before | After |
| --- | --- | --- |
| Tokens (cl / o) | 3581 / 3582 | 583 / 585 |
| Conservative estimate | 4628 | 637 |
| Items kept | 80 | 11 |

The final payload (with `truncated`, `continuation` and `_warnings`) stays under
the 900-token budget. Prefix items and identity fields are unchanged; `total`
remains 80 and `continuation.omitted` reports 69.

## Response budget configuration

- `TRACE_MCP_RESPONSE_TOKEN_BUDGET` — global budget in tokens; `auto` uses
  `DEFAULT_RESPONSE_TOKEN_BUDGETS` per tool with a 4,000-token fallback;
  `off`/`0`/unset disables enforcement.
- `TRACE_MCP_RESPONSE_TOKEN_BUDGET_<TOOL>` — per-tool override, e.g.
  `TRACE_MCP_RESPONSE_TOKEN_BUDGET_GET_TASK_CONTEXT=1500`. Invalid or empty
  values fall back to the global setting.
- Unset by default: response bytes and `_warnings` arrays are unchanged unless a
  budget is configured.

When over budget, the largest object-item arrays are trimmed from the tail
(largest contributors first; nested `sections.*`, `{ data: [...] }` wrappers and
tree `children`/`calls`/`called_by` included), then oversized `source`/
`content`/`snippet` strings are shortened as a last resort. `_`-prefixed
metadata, primitive/string arrays, and required identity fields are never
trimmed. `truncated` (unless already an object), `continuation`, and one
`_warnings` entry describe the outcome.

Continuation hints only mention parameters declared by that tool and surviving
`compact_schemas`. `search` explicitly advises against `offset` paging and
recommends raising `limit` with `symbol_id` deduplication instead.

## Compact schema coverage

Measured across 89 always-on tools with ≥3 parameters: 73,290 → 40,301 schema
characters, a 45.01% cut (floor 40%). Budget knobs retained where declared:
`limit`, `max_results`, `max_nodes`, `max_lines`, `detail_level`,
`token_budget`, `max_tokens`, `compact`/`bundle`, `depth`.

## Determinism

- `expandLoadRequest` and `planToolLoad` return sorted lists/buckets, so the
  same request produces the same output on the local server and the daemon proxy
  path.
- `encodeResponse(payload, format, { deterministic: true })` sorts object keys
  recursively while preserving array order; array order is data.
- `LOAD_TOOLS_HINT` and discovery `deferred_tools` order are unchanged.

## Compatibility and risks

- `estimateTokens` is byte-identical; existing budget/clamp consumers are
  unaffected. `_warnings` counts pinned by `tests/tools/budget-defaults.test.ts`
  for `traverse_graph` remain unchanged unless a response budget env is set.
- Budget enforcement and continuation hints are additive. Existing
  `continuation`/`truncated` fields are preserved; a pre-existing `continuation`
  is merged into, not overwritten.
- Deterministic key ordering changes byte layout only when explicitly opted in.
  Clients relying on raw JSON key order for non-array output should be unaffected
  since objects are unordered by JSON semantics.
- Conservative estimates run ~29% above actual tokens before trimming on the
  fixture and ~9% after, so budgets deliberately prefer slightly earlier
  truncation over exceeding the cap. Small payloads with nothing trimmable get a
  warning rather than a synthetic truncation.
- Brief variants are opt-in helpers; no handler default was switched to them in
  this change, keeping default responses and their tests stable.
