---
noindex: true
---

# Rust quality audit — wave 5

Date: 2026-12-23
Scope: workspace hygiene in `trace-core` / `trace-testkit`, a new
content-quality regression suite for `trace-mcp`, and a read-only audit of the
remaining crates. This document records what changed, what was measured, and
the concrete follow-ups for files owned by other workers.

Owned files touched in this wave:

- `rust/crates/trace-core/src/{error,config,language,types}.rs`
- `rust/crates/trace-testkit/src/lib.rs`
- `rust/crates/trace-mcp/tests/rust_content_quality.rs` (new)
- `docs/quality/rust-quality-audit.md` (this file)

Files in other workers' scope were **only read**, never edited.

---

## 1. Core and testkit hygiene

### `trace-core`

| File | Change | Why it matters |
| --- | --- | --- |
| `error.rs` | Added `not_found`, `invalid_input`, `unsupported`, `parse`, `db_context`, `with_context`, `is_client_error`, `is_not_found`. | Error messages can carry operation/entity context (`get_symbol 'foo': …`) while keeping the stable wire `code`. Dispatchers can separate caller-fixable errors (`not_found`/`invalid_input`/`unsupported`) from infrastructure errors (`io_error`/`db_error`/`parse_error`). Existing `Display` prefixes and codes are unchanged; doc-test covers `with_context`. |
| `config.rs` | `project_hash` no longer builds a `format!` string per byte; `project_name` builds with a single pre-sized allocation instead of collecting from a lower-bound hint. | Removes O(n) temporary allocations on a function called for every config/workspace lookup. Behaviour is pinned against the TS rules in `project_hash_and_name_match_ts_rules` plus a new tilde-expansion test. |
| `language.rs` | Added `FromStr` (case-insensitive) with an error listing every accepted language name. `from_path` avoids a lowercase allocation for already-lowercase extensions and checks `.blade.php` without allocating; `from_name` avoids allocating when the input is already lowercase. | Core language parsing is now usable directly (`"php".parse::<Language>()`) and the error is actionable. Detection stays allocation-free on the common lowercase path. Round-trip tests cover every `Language` variant, extension and display name. |
| `types.rs` | Derived `PartialEq` for `ExtractedSymbol`, `FileRow`, `SymbolRow`, `OutlineSymbol`, `FileOutline`. Added outline row-order/unset-field test, edge-spec defaults/language lookup test, serde round-trip test. | Enables direct value comparison in tests and downstream crates without hand-written comparisons; pins serialization and defaults. |

### `trace-testkit`

- Failure messages now include the path/cause for workspace discovery, temp
  directory creation, fixture copying and file writes (previously bare
  `expect`/`unwrap`/`panic` with no context).
- Added `TempDir::root()` accessor and tests for unique temp directories,
  parent creation in `write_file`, contract path locations, and cleanup.
- `panic!` remains the intended failure mode for test setup helpers; the change
  is purely the diagnostic quality of those panics.

### Verification (owned crates)

```
cargo test -p trace-core -p trace-testkit
  18 core unit tests passed, 4 testkit tests passed, 1 doc-test passed
cargo clippy -p trace-core -p trace-testkit --all-targets -- -D warnings
  clean
cargo fmt --all -- --check
  clean
```

---

## 2. Content-quality regression suite

New file: `rust/crates/trace-mcp/tests/rust_content_quality.rs` — 14 tests,
**all passing in ~3.5 s** (debug build, shared target dir):

```
cargo test -p trace-mcp --test rust_content_quality
  test result: ok. 14 passed; 0 failed; ... finished in 3.46s
```

Coverage by property:

| Property | Test(s) | What is asserted |
| --- | --- | --- |
| Determinism | `tool_outputs_are_deterministic_across_calls_and_fresh_indexes`, `search_text_hits_match_file_contents_and_flat_grouping` | 26 tool/argument combinations are byte-identical on repeat and across two freshly built indexes of the same fixture; no absolute temp path / DB path leaks into compact payloads; truncated `search_text` output is stable. `get_task_context` is excluded from byte equality because of the wall-clock score finding below; its selection/order/citations are checked structurally in `task_context_and_bundle_cite_content_with_budget_coverage`. |
| Evidence citations | `evidence_fields_resolve_to_indexed_files_and_lines`, `change_impact_and_related_symbols_are_evidence_grounded`, `empty_results_carry_evidence_instead_of_bare_zeroes`, `task_context_and_bundle_cite_content_with_budget_coverage` | Every outline/symbol/usage/test/call-graph/related/impact citation resolves to a real fixture file and line, and matches the outline row (name, kind, line). `get_symbol.source` equals the exact trimmed source slice. `find_usages` totals equal `resolution_tiers` sums and reference counts; `byDepth`/`byEdgeType`/`byModule`/`exported`/`untested` all reconcile with `totalAffected`. Empty answers carry `evidence.scope/indexed_files/indexed_symbols/verdict/suggestion/symbol` and the project totals from `get_project_map`. Context bundles keep JSON metadata-only, report matching coverage counts, stay under the token budget, and add source bodies only in markdown. |
| Ordering / pagination | `search_orders_by_score_and_paginates_without_gaps`, `outlines_preserve_source_order_and_nesting_metadata`, `index_reports_complexity_dead_code_and_smells_in_stable_order`, `task_context_and_bundle_cite_content_with_budget_coverage` | Search scores are non-increasing; page slices equal the corresponding prefix of the full ranking; offsets past the end return empty with the same total; tiered mode preserves order; fuzzy narrows and labels `search_mode`; `mode=get` round-trips or returns a bare miss. Outlines are ascending by line and nested children stay inside their parent range and source order. Complexity ranking is descending with deterministic tie order; dead-code symbols/exports match outline rows; dead exports are sorted by `(file, line)`; smells/limits are deterministic. |
| Compactness | `detail_levels_and_toon_keep_outputs_compact`, `search_orders_by_score_and_paginates_without_gaps` | `minimal` is smaller than default for outline, search, task context and usages; minimal items have exact reduced key sets (`name/kind/line`, `name/kind/file/line/_freshness`, `file/line/name`, `content/file/name/tokens`). Search TOON is smaller than JSON and TOON-minimal is smaller than TOON-default. Project-map summary is < 256 B, minimal context < 1 KiB, summary/minimal payloads omit `stats`. |
| Error quality | `error_payloads_are_actionable_and_stable`, `ambiguous_symbol_errors_suggest_sorted_candidates`, `protocol_and_disabled_tool_errors_are_clear` | Tool errors are compact single-object JSON `{error:{code,message}}`, code in the six stable values, message non-empty/single-line/<512 B, deterministic on repeat, naming the argument/offending value/range/options and never leaking absolute temp paths. `get_symbol` ambiguity lists sorted `(suggestions: …)`. Protocol errors: unknown method `-32601` naming the method, missing `name` `-32602`, unknown tool `-32602` with `data.available` equal to the catalog. Disabled tools return a stable error naming the tool. Batch isolates per-entry errors and matches direct tool output byte-for-byte. |
| Catalog consistency | `tool_catalog_is_self_consistent_and_hints_reference_real_tools` | `tools/list` is deterministic; names are unique snake_case; every description ≥ 20 chars; every schema is an object schema; every `required` field exists in `properties`; every property declares a type/`anyOf`/`oneOf`/`enum`/`$ref`; every `_hints`/`next_steps` tool exists in the catalog and carries object args; the minimal preset is a strict stable subset of full. |

The suite uses only existing fixtures (`wp-c`, `f4-repo`, `wp-d/search-repo`,
`f1`, `sample-repo`) plus small temp files created through `trace-testkit`.

### Measurements

- Regression suite runtime: **3.46 s** for 14 tests (debug build).
- Existing `trace-mcp` criterion benchmark, `--quick` sample mode
  (release build, Apple Silicon, shared machine):
  - `server/handle_line_initialize`: ~1.04 µs
  - `server/tools_list`: ~228 µs
  - `server/get_outline`: ~25.7–27.9 µs across two quick runs
  - `server/get_symbol`: ~32.6 µs
  These confirm the tool hot paths remain in the low-microsecond range after
  the core changes. `trace-mcp/benches/server.rs` does not cover
  `project_hash`/`project_name`/`Language` parsing, so those allocation
  reductions are verified by reasoning and unit tests only (see §3 follow-up).
- Behavioural measurements from the new tests: `wp-c` yields 6 files / 25
  symbols; `wp-d/search-repo` yields 4 ranked hits for `user`; search pagination
  and limit checks show no gaps; `find_usages` on `formatEmail` yields 2
  references with tiers summing to 2; the bundle for `applyDiscount` stays at
  139 tokens (metadata JSON) and under the 4000-token budget.

---

## 3. Read-only audit of other crates

Severity: **P0** = wrong/unsafe behaviour visible to users; **P1** = clear
quality, determinism or panic risk; **P2** = polish/perf/cleanup. Each finding
was reproduced with the fixtures above where noted. Tests in
`rust_content_quality.rs` pin the current behaviour for the P1 items so a fix
will make the pin fail visibly.

### P0 — evidence and correctness

1. **TypeScript/JavaScript heritage is never captured, so
   `get_implementations` / `get_type_hierarchy` return empty on real
   `implements`/`extends` clauses.**
   - Evidence: `wp-c/src/auth.ts` line 10 declares
     `export class AuthService implements TokenSource`, yet
     `get_implementations {"name":"TokenSource"}` returns `total: 0` with
     verdict `indexed_no_edges`, and `get_type_hierarchy {"name":"AuthService"}`
     returns no ancestors/descendants. Pinned in
     `empty_results_carry_evidence_instead_of_bare_zeroes`.
   - Cause: `trace-parse/src/typescript.rs:406-412` creates the class symbol
     without writing `extends`/`implements` metadata; `trace-mcp` then reads
     metadata at `tools/navigation/hierarchy.rs:271-272` and the materialized
     table at `tools/navigation/hierarchy.rs:349,410` (`find_implementors` in
     `tools/navigation/store.rs:1058`).
   - Recommendation: extract `class_heritage`/`extends_clause`/`implements_clause`
     in the TypeScript plugin and emit the same `extends`/`implements` metadata
     arrays that Java/Kotlin/Dart already emit; add a wp-c contract assertion
     that AuthService implements TokenSource. This is the single largest
     content-quality gap found.

2. **Nested outline symbol IDs collide and multi-level children get the wrong
   `parentId`.**
   - Evidence: `get_outline {"path":"src/big.ts","nested":true}` on `wp-c`
     returns both `flushAll` (depth 1) and its anonymous function expression
     (depth 2) with the same ID
     `src/big.ts::processBatch#function::nested@7` and both with
     `parentId: src/big.ts::processBatch#function`. The existing contract
     fixture `rust/fixtures/contracts/wp_c_get_outline_big_nested.json` already
     contains the duplicate ID. Pinned in
     `outlines_preserve_source_order_and_nesting_metadata`.
   - Cause: `trace-core/src/ids.rs:15-17` derives the ID from
     `(parent_symbol_id, line)`, and `trace-mcp/src/tools/navigation/outline.rs:353`
     uses the top-level `parent_symbol_id` and `n.line_start` for every depth.
   - Recommendation: give nested candidates a unique discriminator
     (`{parent}::nested@{line}:{column}` or an ordinal) and set `parentId` to
     the nearest enclosing nested candidate (line-range containment). Update
     the contract snapshot and the pinned test in the same change.

3. **`get_task_context` scores are not byte-deterministic because recency uses
   wall-clock time.**
   - Evidence: two identical calls on `wp-c` returned
     `score: 0.8071817288799417` then `0.8071816971063888` for `login` (and a
     similar drift for `check`). Selection, order, content and tokens were
     identical. Structural determinism is pinned; byte equality is explicitly
     excluded with a comment, so a fix should remove that exclusion.
   - Cause: `trace-mcp/src/tools/navigation/task_context.rs:614-617` reads
     `SystemTime::now()`, used by `compute_recency` at lines 665 and 775
     (`task_context.rs:302-309`).
   - Recommendation: derive "now" from index metadata (e.g. the DB's
     `indexed_at` / a stamp written at index time) or bucket recency to whole
     days; alternatively round/omit scores in the payload. Add the score to
     `tool_outputs_are_deterministic...` once fixed.

### P1 — protocol, error shape and panic risk

4. **Unknown-tool `available` list ignores the active preset and advertises
   disabled tools.** `trace-mcp/src/server.rs:604-605` fills `data.available`
   from `self.registry.names()` regardless of session preset. On a `minimal`
   server the error lists all 193 tools including `get_dead_code`, while
   `tools/list` lists 27 enabled tools. Pinned in
   `protocol_and_disabled_tool_errors_are_clear`. Recommendation: build the
   list from the callable/enabled set for the current session (same filter as
   `tools/list`), and assert the two sets match.

5. **Batch errors lose their machine-readable code.**
   `trace-mcp/src/server.rs:797-799` converts tool errors to
   `err.to_string()` strings, and unknown/excluded tools at lines 772-793 do the
   same. A batch caller cannot distinguish `not_found`, `invalid_input`, or
   `unsupported` without parsing prose. Recommendation: emit
   `{"tool": …, "error": {"code": …, "message": …}}` (or add a `code` field
   alongside the string) and update the batch contract test. Pinned current
   shape in `protocol_and_disabled_tool_errors_are_clear`.

6. **`get_symbol` with neither `symbol_id` nor `fqn` reports a bogus entity.**
   `trace-mcp/src/tools/navigation/symbol.rs:66-69` returns
   `not_found: 'unknown' is not in the index` instead of an `invalid_input`
   naming `symbol_id`/`fqn`. Recommendation: use
   `TraceError::invalid_input("get_symbol needs symbol_id or fqn…")`; add a
   row to the error table in `error_payloads_are_actionable_and_stable`.

7. **Unknown tool arguments are silently ignored.**
   `require_object` (`trace-mcp/src/tools/navigation/common.rs:82-89`) validates
   only known keys; handlers such as `get_change_impact`
   (`tools/navigation/impact.rs:107-119`) and `get_related_symbols`
   (`tools/navigation/related.rs:51-59`) ignore `detail_level`, `limit`, or
   typos (`get_project_map {"bogus":1}` succeeds). Schema
   `additionalProperties: false` or a shared allow-list check would catch
   typos, and documented-but-ignored parameters (`detail_level` on
   `get_change_impact`) should either be implemented or rejected with the
   accepted keys. Recommendation: add a shared `reject_unknown_args` helper and
   use it for the navigation/core tools; add a negative test.

8. **User-editable config files can panic the CLI.**
   `trace-cli/src/commands/jsonc.rs:487,536,644-645,676-677` unwrap parsed
   JSONC props (`props.last().unwrap()`, `as_object_props().unwrap()`,
   `find(..).unwrap()`); `clients/jsonc.rs:85,172` expect an object path;
   `clients/writer.rs:145`, `clients/yaml.rs:341` expect mappings;
   `clients/status.rs:321`, `commands/doctor.rs:246`, `commands/add.rs:279`,
   `commands/prune.rs:186` unwrap values guarded only by a previous
   `is_some`/`exists` check. A hand-edited or corrupted `~/.trace-mcp` config
   should return a formatted error, not panic. Recommendation: replace each
   with `ok_or_else(|| "...".to_string())?` / `let Some(..) = … else`, and add
   malformed JSONC/YAML fixtures to the CLI tests.

9. **`trace-store` suffix lookup unwraps after a length check and rebuilds SQL
   per call.** `trace-store/src/store.rs:500-510`: `format!` SQL on every call,
   then `rows.into_iter().next().unwrap()` after `rows.len() == 1`. Use a
   `const` SQL string (like `trace-mcp/src/tools/navigation/store.rs:33-37`) and
   `rows.first().cloned()` / `rows.into_iter().next()` to remove the unwrap.
   Similarly `trace-store/src/verify.rs:540` uses `unreachable!()` after an
   exhaustive `is_none` check; restructure with `let Some(...) = ... else`.

10. **Parser capture `expect`/`unwrap` on source-derived data.**
    `trace-parse/src/lua.rs:224-227`, `markdown.rs:41,71,134,196`,
    `regex_base.rs:137,184`, `astro.rs:132,354`, `haskell.rs:141,167`,
    `swift.rs:673`, `blade.rs:171,268,271`, `django.rs`/`flutter`/`laravel`
    integration captures unwrap `caps.get(n)`. Most are guarded by the regex
    that just matched, so risk is low, but `blade.rs:175`/`svelte.rs:175`
    (`text.find(name).expect("binding name is in its part")`) depend on source
    content. Recommendation: prefer `caps.get(n)` with early `continue`/`None`
    for source-derived captures, and keep `expect` only for regex constants
    compiled once (`static_regex`/`OnceLock`). Add a fuzz/property test that
    feeds malformed snippets to each parser and asserts no panic.

11. **`trace-index` compiles regexes in per-call/per-segment hot paths.**
    `trace-index/src/integrations_web/orm.rs:51-52,87,105,127-158` (92
    `Regex::new(..).unwrap()` calls, many inside per-file/per-field loops),
    `nextjs.rs:114-120,135,146-152,179-181` (recompiles route-segment regexes
    for every segment), `nuxt.rs:21-22,71-73,639-663`, `server.rs`,
    `state.rs:71-82`, `views.rs:49-71`, `validation.rs:94-99`; similarly
    `trace-mcp/src/tools/family_core/quality_tools.rs:195,797-801,850-852`
    (compiled per symbol/file scan), `project_info.rs:237-287`,
    `sbom.rs:252-368`, `dead_code.rs:497-508`, `core_tools.rs:1501-1572`,
    `family_analysis.rs:595-703`, and `trace-parse` integrations use
    `static_regex` for constants (good) but still `expect` at each use.
    Recommendation: hoist each literal pattern to a `OnceLock<Regex>` or the
    existing `static_regex` cache (bounded at 256 entries for dynamic patterns
    — keep that bound). This is the highest-leverage allocation/CPU cleanup
    after the correctness items; benchmark `scan_code_smells` and route parsing
    before/after.

12. **`strip_jsonc` allocates a full `Vec<char>` for trailing-comma cleanup.**
    `trace-index/src/resolvers/ts_js.rs:145` collects the whole JSONC output
    into `Vec<char>` to rewrite trailing commas. A byte/reverse scan over the
    output string removes that allocation. Low risk; also replace the
    `chars().next().unwrap()` calls at lines 92, 104, 136 with
    `chars().next().expect(...)` or index-safe helpers if the loop is ever
    refactored.

13. **Few content-level tests for CLI config round-trips, daemon socket/HTTP
    error paths, and parser robustness.** `trace-parse` has good per-language
    unit tests, and `trace-mcp` has broad contract tests, but no CLI tests for
    malformed JSONC/YAML/TOML (see item 8), no daemon tests for concurrent
    lock/pipe failure paths (`trace-daemon/src/locks.rs:203`,
    `daemon.rs:565`), and no fuzz/property suite for parsers. Add
    malformed-input cases alongside the panic fixes above.

### P2 — polish / notes

- **Markdown outline `lineEnd` uses the EOF sentinel line.** `README.md` (46
  content lines) yields a section symbol ending at line 47 via
  `trace-parse/src/markdown.rs:189` (`line_starts.len()`). It is harmless but
  inconsistent with code parsers; clamp to the last non-empty line or document
  the EOF convention. `evidence_fields_resolve_to_indexed_files_and_lines`
  tolerates the trailing-newline EOF line with a comment.
- **`trace-testkit` helpers panic by design**; their messages now include the
  fixture/path context. If tests ever need fallible setup, add `try_*`
  variants rather than changing the existing panics.
- **`trace-mcp/src/server.rs:117,474,586,1241` and `protocol.rs:113,155,230`**
  expect serde serialization of in-memory values; these are practically
  infallible but a single helper returning `WireToolError` would keep the wire
  path panic-free. Low priority.
- **`trace-daemon/src/daemon.rs:565`** (`UnixStream::pair().expect(...)`) could
  return a startup error instead of panicking if the process is out of file
  descriptors; `locks.rs:203` expects a holder parsed from a live branch.
- **`trace-index/src/pipeline.rs:1343`** (`unreachable!("unknown entity table")`)
  and **`trace-parse/src/python.rs:165`** (`unreachable!("metadata was just
  set to an object")`) are internal invariants; converting to `TraceError`
  would make them testable without `catch_unwind`.

---

## 4. Remaining gaps / suggested next wave

1. Fix the four evidence/protocol gaps with existing pins (items 1–3, 4–6):
   TS heritage metadata, nested symbol IDs/parentId, deterministic
   `get_task_context` clock, preset-filtered `available`, structured batch
   errors, `get_symbol` missing-target `invalid_input`.
2. Replace CLI config `unwrap`/`expect`s (item 8) and add malformed-config
   tests; these are the only user-facing panic paths found in production code.
3. Hoist per-call/per-segment regex compilation (item 11), then benchmark
   `scan_code_smells`, `get_project_map` project-info parsing, and web
   route parsing.
4. Add a small criterion group for `trace-core` hot helpers
   (`project_hash`, `project_name`, `Language::from_path`/`from_name`) so the
   allocation reductions in §1 are measured continuously; today only the
   `trace-mcp` server bench exists.
5. Once `get_task_context` uses a deterministic clock, re-enable it in the
   byte-equality determinism list (remove the exclusion comment in
   `tool_outputs_are_deterministic_across_calls_and_fresh_indexes`).
