// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Exact tool descriptions, input schemas and MCP annotations copied from
//! the TypeScript tool registry (`tools.json` snapshot, v3.48.1). Generated
//! verbatim so `tools/list` matches the TS contract.

#![allow(clippy::all)]

use serde_json::Value;

fn parse(raw: &str) -> Value {
    serde_json::from_str(raw).expect("schemas.rs contains valid JSON")
}

const GET_INDEX_HEALTH_DESCRIPTION: &str = r###"Get index status, statistics, health, and pipeline progress (indexing, summarization, embedding). Includes the session projectRoot; when the index is empty, next_steps names the empty root and points at list_projects + call_project_tool for other registered projects. Read-only, no side effects. Use to verify the index is ready before running queries. Returns JSON: { status, stats, projectRoot, next_steps?, config, warnings, pipelineProgress, embedding }."###;

const GET_INDEX_HEALTH_SCHEMA: &str = r###"{"type":"object","properties":{}}"###;

const GET_INDEX_HEALTH_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_index_health_description() -> &'static str {
    GET_INDEX_HEALTH_DESCRIPTION
}

pub fn get_index_health_schema() -> Value {
    parse(GET_INDEX_HEALTH_SCHEMA)
}

pub fn get_index_health_annotations() -> Value {
    parse(GET_INDEX_HEALTH_ANNOTATIONS)
}

const REINDEX_DESCRIPTION: &str = r###"Trigger (re)indexing of the project or a subdirectory. Mutates the local index (SQLite). Use after major file changes; for single-file updates prefer register_edit instead. The optional `postprocess` flag controls how much work runs after raw symbol extraction: "full" (default) does everything; "minimal" skips LSP enrichment + env-var scan + git history snapshots (~30-50% faster on warm CI runs); "none" also skips edge resolution and gives you raw symbols only. Idempotent — safe to re-run. Returns JSON: { status, totalFiles, indexed, skipped, errors, durationMs, postprocess }."###;

const REINDEX_SCHEMA: &str = r###"{"type":"object","properties":{"path":{"description":"Subdirectory to index (default: project root)","type":"string","maxLength":512},"force":{"description":"Skip hash check and reindex all files","type":"boolean"},"postprocess":{"description":"Postprocess level. full = everything (default). minimal = skips LSP/env/snapshots. none = also skips edge resolution.","type":"string","enum":["full","minimal","none"]}}}"###;

const REINDEX_ANNOTATIONS: &str = r###"{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn reindex_description() -> &'static str {
    REINDEX_DESCRIPTION
}

pub fn reindex_schema() -> Value {
    parse(REINDEX_SCHEMA)
}

pub fn reindex_annotations() -> Value {
    parse(REINDEX_ANNOTATIONS)
}

const EMBED_REPO_DESCRIPTION: &str = r###"Precompute and cache symbol embeddings for semantic / hybrid search. Also computed lazily on first semantic query — call this once after a fresh index to avoid that latency spike. Requires an AI provider (ollama/openai) enabled in config. force=true recomputes all embeddings. Mutates the vector store; idempotent. Returns JSON: { status, indexed_this_run, total_embedded, coverage_pct, duration_ms }. Failed batches return status "error" with a diagnostic and failed_batches count, never a silent 0-coverage "completed"."###;

const EMBED_REPO_SCHEMA: &str = r###"{"type":"object","properties":{"batch_size":{"description":"Symbols per embedding API batch (default 50)","type":"integer","minimum":1,"maximum":500},"force":{"description":"Drop existing embeddings and re-embed everything (default false — incremental)","type":"boolean"}}}"###;

const EMBED_REPO_ANNOTATIONS: &str = r###"{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn embed_repo_description() -> &'static str {
    EMBED_REPO_DESCRIPTION
}

pub fn embed_repo_schema() -> Value {
    parse(EMBED_REPO_SCHEMA)
}

pub fn embed_repo_annotations() -> Value {
    parse(EMBED_REPO_ANNOTATIONS)
}

const VERIFY_INDEX_DESCRIPTION: &str = r###"Read-only structural check of the local SQLite index: SQLite integrity_check, foreign-key violations, required-table presence, FTS5 integrity-check, embedding dimension consistency, orphan embedding detection, and missing-on-disk file check. Returns a check-by-check report with status (ok/warn/error) and a suggested repair mode for any non-ok finding. Never writes. Use as a preflight before reindex/embed_repo or when search is misbehaving. Returns JSON: { ok, status, checks: [{ name, status, detail, count?, suggested_repair? }] }."###;

const VERIFY_INDEX_SCHEMA: &str = r###"{"type":"object","properties":{}}"###;

const VERIFY_INDEX_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn verify_index_description() -> &'static str {
    VERIFY_INDEX_DESCRIPTION
}

pub fn verify_index_schema() -> Value {
    parse(VERIFY_INDEX_SCHEMA)
}

pub fn verify_index_annotations() -> Value {
    parse(VERIFY_INDEX_ANNOTATIONS)
}

const REPAIR_INDEX_DESCRIPTION: &str = r###"Apply a targeted repair to the local SQLite index. Modes: drop-orphans (delete embedding rows whose symbol_id no longer exists), drop-vec (drop the entire vector store — search falls back to BM25; embed_repo rebuilds), rebuild-fts (drop and reload symbols_fts from the symbols table). Each mode runs in a transaction so a partial failure leaves the DB unchanged. DESTRUCTIVE — verify_index first to find out which mode is needed. Returns JSON: { mode, ok, detail, affected }."###;

const REPAIR_INDEX_SCHEMA: &str = r###"{"type":"object","properties":{"mode":{"type":"string","enum":["drop-orphans","drop-vec","rebuild-fts"],"description":"Repair mode — see tool description for what each mode does."}},"required":["mode"]}"###;

const REPAIR_INDEX_ANNOTATIONS: &str = r###"{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":true,"openWorldHint":false}"###;

pub fn repair_index_description() -> &'static str {
    REPAIR_INDEX_DESCRIPTION
}

pub fn repair_index_schema() -> Value {
    parse(REPAIR_INDEX_SCHEMA)
}

pub fn repair_index_annotations() -> Value {
    parse(REPAIR_INDEX_ANNOTATIONS)
}

const REGISTER_EDIT_DESCRIPTION: &str = r###"Notify trace-mcp that a file was edited. Reindexes the single file and invalidates search caches. Call after Edit/Write to keep index fresh — much lighter than full reindex. Also flags duplicate symbols — if `_duplication_warnings` appears, you may be recreating existing logic; review them. Each one is reported once per file, not on every edit; `check_duplication` re-asks. Mutates the index; idempotent. Returns JSON: { status, file, totalFiles, indexed, _duplication_warnings? }."###;

const REGISTER_EDIT_SCHEMA: &str = r###"{"type":"object","properties":{"file_path":{"type":"string","minLength":1,"maxLength":512,"description":"Relative path to the edited file"}},"required":["file_path"]}"###;

const REGISTER_EDIT_ANNOTATIONS: &str = r###"{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn register_edit_description() -> &'static str {
    REGISTER_EDIT_DESCRIPTION
}

pub fn register_edit_schema() -> Value {
    parse(REGISTER_EDIT_SCHEMA)
}

pub fn register_edit_annotations() -> Value {
    parse(REGISTER_EDIT_ANNOTATIONS)
}

const GET_MINIMAL_CONTEXT_DESCRIPTION: &str = r###"Single-call orientation context (~150 tokens). Returns project shape, top 3 risk hotspots, top 3 PageRank-central files, top 3 communities, and 3-5 task-routed next-tool suggestions. Use at session start instead of chaining get_project_map + get_pagerank + get_risk_hotspots + get_communities. The optional `task` argument biases the suggestions toward review / refactor / debug / add_feature / understand. Read-only. Returns JSON: { project, health, communities, next_steps }."###;

const GET_MINIMAL_CONTEXT_SCHEMA: &str = r###"{"type":"object","properties":{"task":{"description":"What you are about to do — drives next_steps ranking. Omit for the \"understand\" suggestion set.","type":"string","maxLength":500},"intent":{"description":"Explicit intent override. Wins over keyword inference from `task`.","type":"string","enum":["understand","review","refactor","debug","add_feature"]}}}"###;

const GET_MINIMAL_CONTEXT_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_minimal_context_description() -> &'static str {
    GET_MINIMAL_CONTEXT_DESCRIPTION
}

pub fn get_minimal_context_schema() -> Value {
    parse(GET_MINIMAL_CONTEXT_SCHEMA)
}

pub fn get_minimal_context_annotations() -> Value {
    parse(GET_MINIMAL_CONTEXT_ANNOTATIONS)
}

const GET_PROJECT_MAP_DESCRIPTION: &str = r###"Get project overview: detected frameworks, languages, file counts, structure. Read-only, no side effects. Call with summary_only=true at session start to orient yourself before diving into code. Use instead of manual ls/find. Returns JSON: { frameworks, languages, fileCount, symbolCount, structure }."###;

const GET_PROJECT_MAP_SCHEMA: &str = r###"{"type":"object","properties":{"summary_only":{"description":"Return only framework list + counts (default false)","type":"boolean"}}}"###;

const GET_PROJECT_MAP_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_project_map_description() -> &'static str {
    GET_PROJECT_MAP_DESCRIPTION
}

pub fn get_project_map_schema() -> Value {
    parse(GET_PROJECT_MAP_SCHEMA)
}

pub fn get_project_map_annotations() -> Value {
    parse(GET_PROJECT_MAP_ANNOTATIONS)
}

const GET_ENV_VARS_DESCRIPTION: &str = r###"List environment variable keys from .env files with inferred value types/formats. Never exposes actual values — only keys, types, and formats (url/email/ip/path/uuid/json/base64/csv/dsn/etc). Safe for secrets. Pass `redacted: true` with `file` for a line-by-line redacted view of one file (keys + type hints, no values, preserves order/comments). Returns JSON grouped by file: { [file]: [{ key, type, format, comment }] }."###;

const GET_ENV_VARS_SCHEMA: &str = r###"{"type":"object","properties":{"pattern":{"description":"Filter keys by pattern (e.g. \"DB_\" or \"REDIS\")","type":"string","maxLength":256},"file":{"description":"Filter by specific .env file path","type":"string","maxLength":512},"redacted":{"description":"Return a line-by-line redacted text view of the file (keys + type hints, no values). Requires `file`.","type":"boolean"}}}"###;

const GET_ENV_VARS_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_env_vars_description() -> &'static str {
    GET_ENV_VARS_DESCRIPTION
}

pub fn get_env_vars_schema() -> Value {
    parse(GET_ENV_VARS_SCHEMA)
}

pub fn get_env_vars_annotations() -> Value {
    parse(GET_ENV_VARS_ANNOTATIONS)
}

const LIST_PROJECTS_DESCRIPTION: &str = r###"List projects registered with trace-mcp (~/.trace/registry.json) — the roots call_project_tool accepts. Use to query a project other than the one this session is attached to. Subprojects nested inside those roots are not valid targets, so they are opt-in via include_subprojects. Read-only. Returns JSON: { projects: [{ root, name, type, lastIndexed }], subprojects?: [{ name, repo_root, project_root }], total }."###;

const LIST_PROJECTS_SCHEMA: &str = r###"{"type":"object","properties":{"include_subprojects":{"description":"Also list subprojects nested in registered roots (default false).","type":"boolean"}}}"###;

const LIST_PROJECTS_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn list_projects_description() -> &'static str {
    LIST_PROJECTS_DESCRIPTION
}

pub fn list_projects_schema() -> Value {
    parse(LIST_PROJECTS_SCHEMA)
}

pub fn list_projects_annotations() -> Value {
    parse(LIST_PROJECTS_ANNOTATIONS)
}

const CALL_PROJECT_TOOL_DESCRIPTION: &str = r###"Relay a trace-mcp tool call to a DIFFERENT registered project than this session's own (cross-project dispatch). Use list_projects first to find valid `project` roots. The named `tool` runs with its normal schema/contract against the target project's already-indexed data — no new indexing or file watching is started for it. Read-only relay (mutating tools still run their own normal effects on the TARGET project). Returns JSON: the target tool's own response verbatim, or `{ error: { code, message, data } }` when `project` isn't registered or `tool` isn't a known tool name."###;

const CALL_PROJECT_TOOL_SCHEMA: &str = r###"{"type":"object","properties":{"project":{"type":"string","minLength":1,"maxLength":1024,"description":"Absolute root path of a registered project (see list_projects)"},"tool":{"type":"string","minLength":1,"maxLength":128,"description":"Name of a trace-mcp tool to run against that project (e.g. \"search\", \"get_symbol\")"},"args":{"description":"Arguments to pass to the target tool (default: {})","type":"object","propertyNames":{"type":"string"},"additionalProperties":{}}},"required":["project","tool"]}"###;

const CALL_PROJECT_TOOL_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn call_project_tool_description() -> &'static str {
    CALL_PROJECT_TOOL_DESCRIPTION
}

pub fn call_project_tool_schema() -> Value {
    parse(CALL_PROJECT_TOOL_SCHEMA)
}

pub fn call_project_tool_annotations() -> Value {
    parse(CALL_PROJECT_TOOL_ANNOTATIONS)
}

const GET_GIT_CHURN_DESCRIPTION: &str = r###"Per-file git churn: commits, unique authors, frequency, volatility assessment. Requires git. Use to identify frequently-changed files. For combined churn+complexity hotspots use get_risk_hotspots instead. Read-only. Returns JSON: { results: [{ file, commits, authors, frequency, volatility }], total }. Set `output_format: "toon"` for lossless, cheaper tabular encoding."###;

const GET_GIT_CHURN_SCHEMA: &str = r###"{"type":"object","properties":{"since_days":{"description":"Analyze commits from last N days (default: all history)","type":"integer","minimum":1,"maximum":9007199254740991},"limit":{"description":"Max results (default: 50)","type":"integer","minimum":1,"maximum":500},"file_pattern":{"description":"Filter files containing this substring","type":"string","maxLength":256},"output_format":{"description":"Output format: \"json\" (default), \"markdown\" (tool-specific), or \"toon\" (30-60% fewer tokens on tabular data).","type":"string","enum":["json","markdown","toon"]}}}"###;

const GET_GIT_CHURN_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_git_churn_description() -> &'static str {
    GET_GIT_CHURN_DESCRIPTION
}

pub fn get_git_churn_schema() -> Value {
    parse(GET_GIT_CHURN_SCHEMA)
}

pub fn get_git_churn_annotations() -> Value {
    parse(GET_GIT_CHURN_ANNOTATIONS)
}

const GET_RISK_HOTSPOTS_DESCRIPTION: &str = r###"Code hotspots: files with both high complexity AND high git churn (Adam Tornhill methodology). Score = complexity × log(1 + commits). Heuristic triage, not validated (calibration notes in _methodology). Requires git. For per-file bug-risk triage use predict_bugs instead. Read-only. Returns JSON: { hotspots: [{ file, score, max_cyclomatic, commits, assessment, confidence_level }], total }. Supports `output_format: "toon"`."###;

const GET_RISK_HOTSPOTS_SCHEMA: &str = r###"{"type":"object","properties":{"since_days":{"description":"Git churn window in days (default: 90)","type":"integer","minimum":1,"maximum":9007199254740991},"limit":{"description":"Max results (default: 20)","type":"integer","minimum":1,"maximum":100},"min_cyclomatic":{"description":"Min cyclomatic complexity to consider (default: 3)","type":"integer","minimum":1,"maximum":9007199254740991},"output_format":{"description":"Output format: \"json\" (default), \"markdown\" (tool-specific), or \"toon\" (30-60% fewer tokens on tabular data).","type":"string","enum":["json","markdown","toon"]}}}"###;

const GET_RISK_HOTSPOTS_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_risk_hotspots_description() -> &'static str {
    GET_RISK_HOTSPOTS_DESCRIPTION
}

pub fn get_risk_hotspots_schema() -> Value {
    parse(GET_RISK_HOTSPOTS_SCHEMA)
}

pub fn get_risk_hotspots_annotations() -> Value {
    parse(GET_RISK_HOTSPOTS_ANNOTATIONS)
}

const GET_DEAD_CODE_DESCRIPTION: &str = r###"Dead code detection. Modes: "multi-signal" (default) combines import graph, call graph, and barrel-export analysis with confidence scores; "reachability" runs forward BFS from auto-detected entry points — stricter when entry points are enumerable; "exports_only" is the fast export-keyword-only scan. Pass entry_points for custom roots. To remove detected code use remove_dead_code. Read-only. Returns JSON: { dead_symbols: [{ symbol_id, name, file, confidence, signals }], total }."###;

const GET_DEAD_CODE_SCHEMA: &str = r###"{"type":"object","properties":{"file_pattern":{"description":"Filter by file glob pattern (e.g. \"src/tools/%\")","type":"string","maxLength":512},"threshold":{"description":"[multi-signal mode] Min confidence to report (default: 0.5 = at least 2 of 3 signals)","type":"number","minimum":0,"maximum":1},"limit":{"description":"Max results (default: 25, or 100 for exports_only)","type":"integer","minimum":1,"maximum":500},"mode":{"description":"Detection algorithm (default: multi-signal)","type":"string","enum":["multi-signal","reachability","exports_only"]},"entry_points":{"description":"[reachability mode] Extra entry-point file paths (repo-relative)","maxItems":200,"type":"array","items":{"type":"string","maxLength":512}}}}"###;

const GET_DEAD_CODE_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_dead_code_description() -> &'static str {
    GET_DEAD_CODE_DESCRIPTION
}

pub fn get_dead_code_schema() -> Value {
    parse(GET_DEAD_CODE_SCHEMA)
}

pub fn get_dead_code_annotations() -> Value {
    parse(GET_DEAD_CODE_ANNOTATIONS)
}

const SCAN_SECURITY_DESCRIPTION: &str = r###"Scan project files for OWASP Top-10 vulnerabilities (SQLi, XSS, command injection, path traversal, hardcoded secrets, insecure crypto, open redirects, SSRF — reported with CWE IDs). Skips test files. Low-confidence findings are held back by default and counted in suppressed_low_confidence — pass include_low_confidence to see them. For data-flow analysis use taint_analysis. Read-only. Returns JSON: { findings: [{ rule, severity, cwe, file, line, message }], total, summary, suppressed_low_confidence }."###;

const SCAN_SECURITY_SCHEMA: &str = r###"{"type":"object","properties":{"scope":{"description":"Directory to scan (default: whole project)","type":"string","maxLength":512},"rules":{"minItems":1,"type":"array","items":{"type":"string","enum":["sql_injection","xss","command_injection","path_traversal","hardcoded_secrets","insecure_crypto","open_redirect","ssrf","all"]},"description":"Rules to apply (use [\"all\"] for full scan)"},"severity_threshold":{"description":"Minimum severity to report (default: low)","type":"string","enum":["critical","high","medium","low"]},"include_low_confidence":{"description":"Also report weakly-grounded \"low\" confidence findings (default: false — the main scanner-noise source).","type":"boolean"},"output_format":{"description":"\"json\" (default, native finding shape) or \"sarif\" (2.1.0 log) for GitHub/GitLab/Azure code-scanning ingestion.","type":"string","enum":["json","sarif"]}},"required":["rules"]}"###;

const SCAN_SECURITY_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn scan_security_description() -> &'static str {
    SCAN_SECURITY_DESCRIPTION
}

pub fn scan_security_schema() -> Value {
    parse(SCAN_SECURITY_SCHEMA)
}

pub fn scan_security_annotations() -> Value {
    parse(SCAN_SECURITY_ANNOTATIONS)
}

const DETECT_ANTIPATTERNS_DESCRIPTION: &str = r###"Detect performance & design antipatterns: N+1 queries, missing eager loading, unbounded queries, event listener leaks, circular ORM association cycles, missing FK indexes, memory leaks, god classes (>=25 methods or >=500 LOC), long methods (>=60 LOC), long parameter lists (>=6), deep nesting (>=5). ORM-scoped signals need an active ORM plugin; size/complexity detectors run on every symbol. For import cycles use get_circular_imports; for TODOs/debug artifacts use scan_code_smells; for security use scan_security. Read-only. Returns JSON: { findings: [{ category, severity, file, line, message, suggestion }], total }."###;

const DETECT_ANTIPATTERNS_SCHEMA: &str = r###"{"type":"object","properties":{"category":{"description":"Antipattern categories to check (default: all)","type":"array","items":{"type":"string","enum":["n_plus_one_risk","missing_eager_load","unbounded_query","event_listener_leak","circular_dependency","missing_index","memory_leak","god_class","long_method","long_parameter_list","deep_nesting"]}},"file_pattern":{"description":"Filter to files matching this pattern","type":"string","maxLength":512},"severity_threshold":{"description":"Minimum severity to report (default: low)","type":"string","enum":["critical","high","medium","low"]},"limit":{"description":"Max findings to return (default: 100)","type":"integer","minimum":1,"maximum":500},"output_format":{"description":"\"json\" (default, native finding shape) or \"sarif\" (2.1.0 log) for code-scanning ingestion.","type":"string","enum":["json","sarif"]}}}"###;

const DETECT_ANTIPATTERNS_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn detect_antipatterns_description() -> &'static str {
    DETECT_ANTIPATTERNS_DESCRIPTION
}

pub fn detect_antipatterns_schema() -> Value {
    parse(DETECT_ANTIPATTERNS_SCHEMA)
}

pub fn detect_antipatterns_annotations() -> Value {
    parse(DETECT_ANTIPATTERNS_ANNOTATIONS)
}

const SCAN_CODE_SMELLS_DESCRIPTION: &str = r###"Find deferred work and shortcuts: TODO/FIXME/HACK/XXX comments, empty functions & stubs, hardcoded values (IPs, URLs, credentials, magic numbers), and per-language debug artifacts (console.log, debugger, var_dump, pdb.set_trace, etc). Combines comment scanning, symbol body analysis, and false-positive filtering — surfaces more than grep alone. Use for code quality audits / pre-release checks. For performance antipatterns use detect_antipatterns; for security use scan_security. Read-only. Returns JSON: { findings: [{ category, priority, file, line, message }], total, summary }."###;

const SCAN_CODE_SMELLS_SCHEMA: &str = r###"{"type":"object","properties":{"category":{"description":"Categories to scan (default: all)","type":"array","items":{"type":"string","enum":["todo_comment","empty_function","hardcoded_value","debug_artifact"]}},"scope":{"description":"Directory to scan (default: whole project)","type":"string","maxLength":512},"priority_threshold":{"description":"Minimum priority to report (default: low)","type":"string","enum":["high","medium","low"]},"include_tests":{"description":"Include test files in scan (default: false)","type":"boolean"},"tags":{"description":"Filter TODO comments by tag (e.g. [\"FIXME\",\"HACK\"]). Only applies to todo_comment category","type":"array","items":{"type":"string","maxLength":64}},"limit":{"description":"Max findings to return (default: 200)","type":"integer","minimum":1,"maximum":1000}}}"###;

const SCAN_CODE_SMELLS_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn scan_code_smells_description() -> &'static str {
    SCAN_CODE_SMELLS_DESCRIPTION
}

pub fn scan_code_smells_schema() -> Value {
    parse(SCAN_CODE_SMELLS_SCHEMA)
}

pub fn scan_code_smells_annotations() -> Value {
    parse(SCAN_CODE_SMELLS_ANNOTATIONS)
}

const DETECT_AST_CLONES_DESCRIPTION: &str = r###"Find Type-2 AST clones: functions/methods with identical structure after normalizing identifiers and literals (tree-sitter parse + AST subtree hash). Unlike check_duplication (name/signature similarity), this finds structurally identical bodies — prime DRY-refactor candidates. Supports TypeScript, JavaScript, Python, Ruby, Go, Java, Rust, PHP, C, C++, C#, Swift, Kotlin, Scala, Elixir. Read-only. Returns JSON: { groups: [{ hash, size, loc, symbols: [{ symbol_id, name, file, line_start, line_end }] }], total_groups, total_duplicated_symbols, files_scanned, symbols_scanned }."###;

const DETECT_AST_CLONES_SCHEMA: &str = r###"{"type":"object","properties":{"min_loc":{"description":"Minimum function body line span to consider (default: 10)","type":"integer","minimum":3,"maximum":500},"min_nodes":{"description":"Minimum AST node count to consider (filters trivial clones like one-line getters) (default: 30)","type":"integer","minimum":5,"maximum":2000},"file_pattern":{"description":"Filter to files whose path contains this substring","type":"string","maxLength":512},"limit":{"description":"Max clone groups to return (default: 100)","type":"integer","minimum":1,"maximum":500}}}"###;

const DETECT_AST_CLONES_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn detect_ast_clones_description() -> &'static str {
    DETECT_AST_CLONES_DESCRIPTION
}

pub fn detect_ast_clones_schema() -> Value {
    parse(DETECT_AST_CLONES_SCHEMA)
}

pub fn detect_ast_clones_annotations() -> Value {
    parse(DETECT_AST_CLONES_ANNOTATIONS)
}

const TAINT_ANALYSIS_DESCRIPTION: &str = r###"Track flow of untrusted data from sources (HTTP params, env vars, file reads) to dangerous sinks (SQL queries, exec, innerHTML, redirects). Framework-aware (Express, Laravel, Django, FastAPI, etc). Reports unsanitized flows with CWE IDs and fixes; prunes flows that provably terminate at a non-string value. Heuristic, regex-based — not a sound dataflow engine, treat as triage. For pattern-based OWASP scanning use scan_security instead. Read-only. Returns JSON: { flows: [{ source, sink, path, sanitized, cwe, suggestion }], total }."###;

const TAINT_ANALYSIS_SCHEMA: &str = r###"{"type":"object","properties":{"scope":{"description":"Directory to scan (default: whole project)","type":"string","maxLength":512},"sources":{"description":"Filter by source kinds (default: all)","type":"array","items":{"type":"string","enum":["http_param","http_body","http_header","cookie","env","file_read","db_result","user_input"]}},"sinks":{"description":"Filter by sink kinds (default: all)","type":"array","items":{"type":"string","enum":["sql_query","exec","eval","innerHTML","redirect","file_write","response_body","template_raw"]}},"include_sanitized":{"description":"Include flows with sanitizers (default: false)","type":"boolean"},"limit":{"description":"Max flows to return (default: 100)","type":"integer","minimum":1,"maximum":200}}}"###;

const TAINT_ANALYSIS_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn taint_analysis_description() -> &'static str {
    TAINT_ANALYSIS_DESCRIPTION
}

pub fn taint_analysis_schema() -> Value {
    parse(TAINT_ANALYSIS_SCHEMA)
}

pub fn taint_analysis_annotations() -> Value {
    parse(TAINT_ANALYSIS_ANNOTATIONS)
}

const GENERATE_SBOM_DESCRIPTION: &str = r###"Generate a Software Bill of Materials (SBOM) from package manifests and lockfiles. Supports npm, Composer, pip, Go, Cargo, Bundler, Maven. Outputs CycloneDX, SPDX, or plain JSON. Includes license compliance warnings for copyleft licenses. Use for supply chain audits or compliance reports. Returns JSON/CycloneDX/SPDX: { components: [{ name, version, license, type }], warnings }."###;

const GENERATE_SBOM_SCHEMA: &str = r###"{"type":"object","properties":{"format":{"description":"Output format (default: json)","type":"string","enum":["cyclonedx","spdx","json"]},"include_dev":{"description":"Include devDependencies (default: false)","type":"boolean"},"include_transitive":{"description":"Include transitive dependencies (default: true)","type":"boolean"}}}"###;

const GENERATE_SBOM_ANNOTATIONS: &str = r###"{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn generate_sbom_description() -> &'static str {
    GENERATE_SBOM_DESCRIPTION
}

pub fn generate_sbom_schema() -> Value {
    parse(GENERATE_SBOM_SCHEMA)
}

pub fn generate_sbom_annotations() -> Value {
    parse(GENERATE_SBOM_ANNOTATIONS)
}

const GET_ARTIFACTS_DESCRIPTION: &str = r###"Surface non-code knowledge from the index: DB schemas (migrations, ORM models), API specs (routes, OpenAPI endpoints), infrastructure (docker-compose services, K8s resources), CI pipelines (jobs, stages), and config (env vars). All data from the existing index — no extra I/O. Use to discover infrastructure and config artifacts without reading files. Read-only. Returns JSON: { artifacts: [{ category, kind, name, file }], total }."###;

const GET_ARTIFACTS_SCHEMA: &str = r###"{"type":"object","properties":{"category":{"description":"Filter by artifact category (default: all)","type":"string","enum":["database","api","infra","ci","config","all"]},"query":{"description":"Text filter on name/kind/file","type":"string","maxLength":256},"limit":{"description":"Max results (default: 200)","type":"integer","minimum":1,"maximum":1000}}}"###;

const GET_ARTIFACTS_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_artifacts_description() -> &'static str {
    GET_ARTIFACTS_DESCRIPTION
}

pub fn get_artifacts_schema() -> Value {
    parse(GET_ARTIFACTS_SCHEMA)
}

pub fn get_artifacts_annotations() -> Value {
    parse(GET_ARTIFACTS_ANNOTATIONS)
}

const PLAN_BATCH_CHANGE_DESCRIPTION: &str = r###"Analyze the impact of updating a package/dependency. Shows all affected files, import references, and generates a PR template with checklist. Use before upgrading a dependency to understand blast radius. Read-only (analysis only, does not modify files). Returns JSON: { package, affectedFiles, importReferences, prTemplate, checklist }."###;

const PLAN_BATCH_CHANGE_SCHEMA: &str = r###"{"type":"object","properties":{"package":{"type":"string","minLength":1,"maxLength":256,"description":"Package name (e.g. \"express\", \"laravel/framework\", \"react\")"},"from_version":{"description":"Current version","type":"string","maxLength":64},"to_version":{"description":"Target version","type":"string","maxLength":64},"breaking_changes":{"description":"Known breaking changes to include in the report","maxItems":20,"type":"array","items":{"type":"string","maxLength":500}}},"required":["package"]}"###;

const PLAN_BATCH_CHANGE_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn plan_batch_change_description() -> &'static str {
    PLAN_BATCH_CHANGE_DESCRIPTION
}

pub fn plan_batch_change_schema() -> Value {
    parse(PLAN_BATCH_CHANGE_SCHEMA)
}

pub fn plan_batch_change_annotations() -> Value {
    parse(PLAN_BATCH_CHANGE_ANNOTATIONS)
}

const GET_COMPLEXITY_REPORT_DESCRIPTION: &str = r###"Get complexity metrics (cyclomatic, max nesting, param count) for symbols in a file or across the project. Use to identify complex code before refactoring. For historical trends use get_complexity_trend instead. Read-only. Returns JSON: { symbols: [{ symbol_id, name, kind, file, line, cyclomatic, max_nesting, param_count }], total }. Set `output_format: "toon"` for lossless, cheaper tabular encoding."###;

const GET_COMPLEXITY_REPORT_SCHEMA: &str = r###"{"type":"object","properties":{"file_path":{"description":"File path to report on (omit for project-wide top complex symbols)","type":"string","maxLength":512},"min_cyclomatic":{"description":"Min cyclomatic complexity to include (default: 1 for file, 5 for project)","type":"integer","minimum":1,"maximum":9007199254740991},"limit":{"description":"Max results (default: 30)","type":"integer","minimum":1,"maximum":200},"sort_by":{"description":"Sort by metric (default: cyclomatic)","type":"string","enum":["cyclomatic","nesting","params"]},"output_format":{"description":"Output format: \"json\" (default), \"markdown\" (tool-specific), or \"toon\" (30-60% fewer tokens on tabular data).","type":"string","enum":["json","markdown","toon"]}}}"###;

const GET_COMPLEXITY_REPORT_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn get_complexity_report_description() -> &'static str {
    GET_COMPLEXITY_REPORT_DESCRIPTION
}

pub fn get_complexity_report_schema() -> Value {
    parse(GET_COMPLEXITY_REPORT_SCHEMA)
}

pub fn get_complexity_report_annotations() -> Value {
    parse(GET_COMPLEXITY_REPORT_ANNOTATIONS)
}

const CHECK_RENAME_DESCRIPTION: &str = r###"Pre-rename collision detection: checks the symbol's own file and all importing files for existing symbols with the target name. Use before apply_rename to verify safety. Read-only (does not modify files). Returns JSON: { safe, conflicts: [{ symbol_id, name, file }] }."###;

const CHECK_RENAME_SCHEMA: &str = r###"{"type":"object","properties":{"symbol_id":{"type":"string","maxLength":512,"description":"Symbol ID to rename"},"target_name":{"type":"string","minLength":1,"maxLength":256,"description":"Proposed new name"}},"required":["symbol_id","target_name"]}"###;

const CHECK_RENAME_ANNOTATIONS: &str = r###"{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}"###;

pub fn check_rename_description() -> &'static str {
    CHECK_RENAME_DESCRIPTION
}

pub fn check_rename_schema() -> Value {
    parse(CHECK_RENAME_SCHEMA)
}

pub fn check_rename_annotations() -> Value {
    parse(CHECK_RENAME_ANNOTATIONS)
}
