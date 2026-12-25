---
layout: default
title: "Rust WP-G — MCP surface: resources, presets, instructions and TOON"
description: "Wired Rust MCP surface: resources, prompts, client profiles, presets/load_tools, TOON, annotations and known gaps versus TypeScript 3.48.1."
noindex: true
---

# WP-G — MCP surface: resources, prompts, instructions, client profiles, presets, TOON, annotations

Status: implemented on the Rust scaffold (`rust/crates/trace-mcp`). This note
records what is wired and every known gap versus the TypeScript 3.48.1 server.

## Modules

| Module | Contents |
|---|---|
| `rust/crates/trace-mcp/src/resources.rs` | 9 static `project://` resources + `trace://state/{task_id}` template; `resources/list`, `resources/templates/list`, `resources/read` payloads; index stats/health/PageRank/insights renderers |
| `rust/crates/trace-mcp/src/prompts.rs` | 6 prompts (`review`, `onboard`, `debug`, `architecture`, `pre-merge`, `state`), argument validation, `prompts/list` / `prompts/get` payloads, SKILL.state protocol text and task-id derivation |
| `rust/crates/trace-mcp/src/instructions.rs` | `build_instructions` (full / minimal / none; strict / minimal / off behavior), host-tool line table, client profiles/detection, `retarget_instructions`, `suppression_notice` |
| `rust/crates/trace-mcp/src/presets.rs` | all 11 TS presets, lookup floor, ungated meta-tools, always-load list, `load_tools` request expansion/planning, `LoadToolsTool` metadata |
| `rust/crates/trace-mcp/src/toon.rs` | TOON encoder matching `@toon-format/toon@4.4.0` defaults (2-space indent, comma delimiter) and ECMAScript number formatting |
| `rust/crates/trace-mcp/src/annotations.rs` | complete `tool-annotations.ts` table (read-only/mutating/destructive/runtime overrides) |
| `rust/crates/trace-mcp/src/server.rs` | session state: preset gating/deferral, `load_tools` + queued `notifications/tools/list_changed`, profile suppression/retargeting, resources/prompts dispatch, TOON response encoding |
| `rust/crates/trace-mcp/src/tools.rs` | `tools/list` entries carry `annotations` + `_meta.anthropic/alwaysLoad`; `load_tools` registered in `ToolRegistry::with_builtin()` |
| `rust/crates/trace-cli/src/main.rs` | `trace serve --preset <name>` (sets session preset) |

`serde_json` is built with `preserve_order` + `float_roundtrip` in `trace-mcp`:
payload key order matches TS insertion order (needed by the TOON encoder) and
JSON numbers parse to the same `f64` as JS `JSON.parse`.

## Golden fixtures (`rust/fixtures/contracts/g_*.json`)

- `g_instructions.json` — TS `instructions_examples` + preset-filtered
  `golden-mcp-schemas.json` instructions (standard 3486 / minimal 2845 / router
  1090 chars).
- `g_profiles.json`, `g_profile_retarget.json` — profile table/detection rules
  and per-profile retargeted instructions + suppression notices.
- `g_presets.json` — all preset membership lists/counts, lookup floor,
  always-load and ungated meta-tool sets from `trace-mcp-17/presets.json`.
- `g_annotations.json` — annotations for all 200 TS tool registrations + the
  always-load set from `trace-mcp-17/tools.json`.
- `g_load_tools.json` — TS golden hints, router discovery count, minimal
  `load_tools` response fields, disabled-tool text.
- `g_resources_list.json`, `g_resource_templates_list.json`,
  `g_prompts_list.json` — registration payloads.
- `g_resource_reads.json` — reads of all 10 resources on `sample-repo` with a
  fixed `now` and normalized project root/DB path.
- `g_prompts_get.json` — rendered prompts on `sample-repo` (deterministic
  inputs; git-dependent sections use the no-git fallback).
- `g_toon.json` — `@toon-format/toon@4.4.0` output for 17 synthetic cases plus
  the `get_outline` and `search` fixture payloads. Generated with the real
  package, not hand-written.

Contract snapshots `get_outline_auth.json`, `search_login.json`,
`get_symbol_login.json` were refreshed from the Rust slice (key order now
matches insertion order); `initialize.json` / `tools_list.json` were refreshed
for the new capabilities (`tools/resources/prompts.listChanged=true`),
instructions, annotations, `_meta` and the `load_tools` tool.

Tests live in `rust/crates/trace-mcp/tests/wp_g_contract.rs` (16 tests) plus
unit tests in the new modules.

## Integration notes (WP-B/C/E/F2/L)

- The default server preset is `minimal`; contract tests for tools outside
  `minimal` (WP-C navigation, WP-F2 family, WP-F4 framework/advanced) instantiate
  the server with `--preset full` / `ServerOptions::with_preset("full")`, while
  `tools/list` snapshots cover the default minimal surface.
- WP-F4's `f4_tools_list.json` snapshot carries the WP-G `annotations`/`_meta`
  fields, and `f4_export_graph.json` was refreshed because master's file-node
  persistence now includes all indexed files (not just files referenced by
  edges).
- `load_tools` is registered by the WP-F2 family metadata (its description /
  schema match `tools.json`) and intercepted by the WP-G session state. `batch`
  is likewise intercepted server-side (see above) instead of WP-F2's
  `unsupported` stub.
- The conformance harness (`rust/conformance`) now passes each golden
  session's `--preset` to the Rust binary, validates expected
  `notifications/tools/list_changed` messages at session end, quantizes
  non-integer numbers to 4 decimals, and zeroes `sections[].score` values
  (WP-C's `get_task_context` recency score depends on wall clock) so baseline
  hashes stay stable. The replay/differential baselines were refreshed for
  the merged surface; WP-F2's `f2_benchmark_markdown.json` was refreshed for
  TS `MODEL_PRICING` insertion order exposed by `preserve_order`.
- Worktree tool state scope and worktree index routing remain WP-C/WP-I gaps.

## Known gaps vs TypeScript

### Transport / result envelope

- **Structured content**: TS 3.48.1 registers no `outputSchema`/`structuredContent`;
  all tool results are text blocks, and Rust keeps text-only. No structured
  content is added.
- **Pagination**: TS SDK does not paginate `tools/list`, `resources/list`,
  `resources/templates/list`, `prompts/list` (no cursors / `nextCursor`). Rust
  matches; any `cursor` parameter is ignored.
- **`j()` null stripping / sanitization**: TS compacts JSON with `j()` which
  drops null/undefined fields and sanitizes prompt-injection framing, U+2028/29
  and C0 characters. Rust resources omit null optionals by construction and
  tool payloads are serialized by `serde_json` without the sanitizer (existing
  slice behavior; null fields such as `summary` remain in tool payloads). Not
  ported here.
- **`_format` compact wire format** (`compact-v1`, `__rows`, `__dict`) is not
  ported.
- **Unknown-tool calls** remain JSON-RPC `-32602` in the slice (existing
  contract); TS surfaces unknown tools as a tool error text in the client
  wrapper. Deferred-by-preset calls return the TS-style tool result text
  `MCP error -32602: Tool <name> disabled` with `isError: true`.
- **Error envelope**: resource read unknown URI returns
  `MCP error -32602: Resource <uri> not found`; prompt unknown returns
  `MCP error -32602: Prompt <name> not found`; prompt validation errors use
  `MCP error -32602: Invalid arguments for prompt <name>: ...`. TS SDK wording
  for full Zod validation messages may differ.

### Resources

- `project://map`: `frameworks` is always `[]` (framework/plugin registry is
  not ported); `detectedVersions` / `dependencySummary` only parse the root
  `package.json`: engines `node`/`npm` plus the fixed `NPM_TOOL_RUNTIMES`
  table, and summary counts for dependencies/devDependencies/peerDependencies
  (peer deps non-dev) for the npm ecosystem. Other manifests (composer.json,
  go.mod, Cargo.toml, pyproject.toml, Gemfile, subdirectory manifests) are not
  scanned. Diagnostics only count routes/components/migrations/orm_models.
- `project://health`: `projectRoot`, `dbPath`, stats, schema version and
  embedding counts match TS defaults; `embedded`/`queued`/`coveragePct` come
  from a `LEFT JOIN` over `symbol_embeddings` so an existing shared DB reports
  real vector coverage, and the disabled-semantic warning quotes that count.
  Not ported: watcher dropped-event stats, `security.max_files` truncation,
  unindexable-skip stats, embedding breaker rows, `.trace-mcp.json` config
  include/exclude patterns (defaults `["**/*"]` / `[]` used).
- `project://hotspots`: complexity-only fallback (`max_cyclomatic >= 3` from
  `symbols.cyclomatic`); git churn isn't computed, so `commits` is omitted and
  the slice's parsers currently leave `cyclomatic` null → empty `{hotspots:[]}`.
- `project://god-nodes`: PageRank over resolved import edges
  (`esm_imports`/`imports`/`py_imports`/`py_reexports`) matching `getPageRank`
  defaults; projected edges and pin weights are not ported. Markdown/external
  paths are filtered. Nodes absent from import edges are not ranked (same as
  TS).
- `project://communities`: reads `communities` / `community_members` if
  populated; the slice never populates them, so the fresh-index shape
  `{"communities":[],"totalFiles":0,"resolution":1,"seed":0}` is returned.
- `project://insights`: totals, resolution tiers and god files are computed;
  `bridges` is always `[]`, `hotspots` uses the complexity-only fallback, gap
  counts are zeros (self-audit/dead exports/untested/cycles/unstable modules
  not ported); Markdown renderer matches TS layout.
- `project://dead-code`: real multi-signal dead-code payload (`threshold: 0.5`,
  `limit: 50`, project root passed for intra-file usage, no framework filter),
  matching TS `getDeadCodeV2(store, { threshold: 0.5, limit: 50, projectRoot })`.
- `project://untested`: `{ exports: getDeadExports(store), untested:
  getUntestedExports(store) }` with real analyses (no `projectRoot` for dead
  exports, so the intra-file signal stays off as in TS).
- `project://surprises`: always the TS "detect_communities has not been run"
  shape.
- `trace://state/{task_id}`: always returns the TS "not initialized" Markdown
  (`# State: <id> (not initialized)...`); the state engine/store and
  `notifications/resources/updated` listener are not ported. Percent-decoding
  of task ids is implemented (the WP-F2 `trace_state_*` tools populate no
  shared state engine yet).

### Prompts

- Prompt names/descriptions/argument schemas match TS (listed in
  `g_prompts_list.json`).
- `review` / `pre-merge`: changed-file list comes from `git diff --name-only
  <base>...<branch>` with the TS safe-ref whitelist, hardened git env and the
  same 10 s timeout budget (the child is killed on expiry and the fallback
  section renders). Impact analysis (`get_change_impact`), dead-code and
  (pre-merge) blast-radius sections are omitted because those tools aren't
  ported (pre-merge never warns from unrelated project-wide hotspots). Hotspot
  sections in `review` only appear if complexity data exists.
- `onboard`: embeds the Rust `project://map` payload; entry points come from
  the slice lexical search, not `getFeatureContext`; dependency cycles always
  0; architecture-health lines are stats-only.
- `debug`: relevant-code list uses `search_symbols`; call-graph section omitted.
- `architecture`: coupling/cycles/tech-debt/prediction sections are fixed-zero
  placeholders; hotspots use the complexity-only helper.
- `state`: protocol text and `trace_state_init` batch call match
  `src/prompts/state-agent.ts`, including JSON-escaped goal/task id and SHA-256
  suffix derivation; executing the state tools itself depends on WP-F.
- Prompt result payload contains only `{messages}` (same as TS callback
  result; no `description` field added).

### Instructions / client profiles

- `build_instructions` reproduces the TS full/minimal/none and
  strict/minimal/off variants byte-for-byte for the golden scenarios.
- Env overrides honored: `TRACE_MCP_PRESET` (read by `ServerOptions::from_env`)
  and `TRACE_MCP_CLIENT_PROFILE` (read when resolving the profile). Project
  config `.trace-mcp.json` (`tools.instructions_verbosity`,
  `tools.agent_behavior`, `tools.client_profile`, include/exclude) is not
  loaded; defaults are `instructions_verbosity=full`, `agent_behavior=off`,
  `client_profile=auto`. Programmatic `ServerOptions` setters exist.
- `detected_frameworks` is always `"none"` (no framework detection plugin
  registry yet); the framework-specific routing section is absent in practice.
- Client profiles are applied inside `Server` (works for stdio and any future
  transport). TS only applies the profile gate at the stdio wire boundary and
  skips it for direct HTTP `/mcp` — a Rust transport boundary decision still to
  make when WP-I lands.
- Suppression notice lists the profile's suppress set even when a suppressed
  tool isn't registered in the slice (matches TS wire behavior); `load_tools`
  reinstatement (`tools`/`preset`, `full` = all) works and queues one
  `notifications/tools/list_changed` when a hidden tool becomes advertised.
  A suppressed tool remains callable by name.

### Presets / `load_tools`

- All 11 preset membership lists match TS exactly; `full` = all registered
  tools. With WP-C and WP-F2 merged the registry holds the 10 navigation tools
  plus the WP-F2 memory/knowledge/state/session family (including all 10
  ungated meta-tools). Served counts still trail TS because unported family
  tools are absent: standard serves 24 tools (TS 56), minimal ~21 (TS 29),
  router serves exactly the 10 ungated meta-tools (TS router 10).
- Unknown preset names fall back to `minimal` and warn to stderr (TS logs a
  warning); `load_tools({preset:"<unknown>"})` reports `preset:<unknown>` in
  `unknown`.
- `tools.include`/`tools.exclude` are supported via `ServerOptions`; exclude
  is a hard block (`blocked` bucket). Config/env loading for those lists is not
  ported.
- `load_tools` discovery returns deferred tool names in registry order and the
  TS hint; load returns `{loaded, already_loaded, unknown, blocked, tools,
  still_deferred, hint?}` with `tools[].input_schema` from the canonical Rust
  schema (no `$schema`/`additionalProperties` wrapper that TS's
  `z.toJSONSchema()` adds — same open question as server-contract §load_tools
  schema). Exactly one `notifications/tools/list_changed` fires per call that
  loads tools or reinstates profile-suppressed tools; no notification on
  discovery/no-op.
- `load_tools` itself is always advertised (ungated meta) and intercepted by
  the server; direct `Server::call_tool("load_tools", ...)` returns
  `unsupported` because there is no session in that helper.
- `batch` is intercepted at the server layer (up to 10 calls, returns
  `{batch_results:[{tool,result|error}], total}`). It dispatches registered
  tools including preset-deferred ones (TS TRA-675 semantics), rejects
  `tools.exclude` names with `Tool "<name>" is excluded by config`, reports
  unknown names per-call, and blocks recursive `batch`/`load_tools` dispatch.
  WP-F2 previously returned `unsupported` for `batch`; WP-G replaces that
  stub and WP-F2's unsupported-case test was updated accordingly.
- Preset `state` serves `search`, `get_symbol`, the WP-F2 `trace_state_*`
  tools and ungated meta-tools; `register_edit` and other state members are
  deferred/unported as applicable.

### TOON

- Encoder matches `@toon-format/toon@4.4.0` `encode()` defaults for inline
  arrays, tabular arrays, nested field groups, keyed tabular objects, list
  mode, empty containers, quoting/escaping and ECMAScript number layout;
  covered by `g_toon.json` (17 synthetic cases incl. float/exponent
  thresholds, BOM root, escaping) and fixture payloads.
- TOON is wired on the same 13 tools as the TS allowlist
  (`toon-drift.test.ts`): `get_outline`, `search`, `get_changed_symbols`,
  `get_feature_context`, `query_decisions`, `analyze_perf`,
  `get_untested_symbols`, `get_coupling`, `get_pagerank`,
  `get_refactor_candidates`, `get_git_churn`, `get_risk_hotspots` and
  `get_complexity_report`. The server gate encodes those payloads.
- `output_format: "auto"` is accepted by every TOON-capable tool: the server
  encodes JSON and TOON for the whole payload and emits TOON only when its
  UTF-8 byte length is at most 85% of the JSON text (integer comparison,
  matching TS `encodeResponseWithFormat`). For `search`, the TOON candidate
  omits `_hints` just as TS does, while the JSON fallback keeps them.
- `output_format: "markdown"` on `get_outline`/`search` behaves as JSON here
  (matches the slice descriptions); tool-specific Markdown renderers are not
  ported. `output_format: "toon"` on `get_symbol` (not in its schema) is
  ignored and returns JSON.
- Custom TOON options (indent size, tab/pipe delimiters, replacer) are not
  exposed; only defaults. Raw-string (`rawString`) is not applicable over JSON.
- Invalid `output_format` values aren't rejected as a Zod enum error in the
  slice; they fall through to JSON on these tools.
- TOON float precision follows JS `Number#toString`; enabling
  `float_roundtrip` makes JSON input parsing match JS as well.

### Annotations

- Every tool name in TS `tools.json` gets the same annotation object
  (`g_annotations.json` asserts all 200 names), and `ALWAYS_LOAD_TOOLS` receive
  `_meta.anthropic/alwaysLoad: true` in `tools/list`.
- Known inaccurate TS annotations (e.g. some state/quality/corpus mutators
  advertised read-only; see server-contract open questions) are mirrored for
  client compatibility rather than corrected.
- Worktree tool state scope (`INDEX_SCOPE`) and the `_meta.anthropic/alwaysLoad`
  behavior for unported tools are not wired beyond `always_load` membership.
