// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Differential TS-vs-Rust runner on a shared fixture repo.
//!
//! Runs the same MCP session (`initialize` → `tools/list` → fixed tool-call
//! matrix) against the TypeScript reference server and the Rust binary, strips
//! volatile fields/absolute paths, and reports payload/schema divergence. Live
//! TS runs can be recorded to a JSON fixture so the differential comparison
//! still runs deterministically offline (CI) against the recorded TS baseline.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::mcp::McpServer;
use crate::normalize::{compare_values, diff_values, stable_sha256, JsonDiff, NormalizeContext};
use crate::paths::{
    copy_dir_recursive, default_differential_baseline, default_shared_repo, run_command, TempDir,
};
use crate::replay::{read_json, write_pretty_json, FixtureSummary, GateResult};
use crate::response::{
    analyze_response, check_envelope, comparable_server_info, outcome_hash_value,
    payload_error_code, strip_baseline_volatile,
};

pub const REPORT_SCHEMA: &str = "trace-mcp.differential-report.v1";
pub const BASELINE_SCHEMA: &str = "trace-mcp.differential-baseline.v1";
pub const RECORDED_SCHEMA: &str = "trace-mcp.differential-ts-recorded.v1";
const MAX_STORED_DIFFS: usize = 60;

#[derive(Debug, Clone)]
pub struct DifferentialOptions {
    pub rust_bin: PathBuf,
    pub ts_cli: Option<PathBuf>,
    pub fixture: PathBuf,
    pub recorded: Option<PathBuf>,
    pub record: Option<PathBuf>,
    pub baseline: Option<PathBuf>,
    pub report: Option<PathBuf>,
    pub update_baseline: bool,
    pub fail_on_divergence: bool,
    pub require_ts: bool,
    pub timeout: Duration,
    pub keep_temp: bool,
}

impl DifferentialOptions {
    pub fn defaults(rust_bin: PathBuf) -> Self {
        Self {
            rust_bin,
            ts_cli: None,
            fixture: default_shared_repo(),
            recorded: None,
            record: None,
            baseline: Some(default_differential_baseline()),
            report: None,
            update_baseline: false,
            fail_on_divergence: false,
            require_ts: false,
            timeout: Duration::from_secs(15),
            keep_temp: false,
        }
    }
}

/// One tool call in the shared differential matrix.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CallSpec {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
}

pub fn call_matrix() -> Vec<CallSpec> {
    let entries: Vec<(&str, &str, Value)> = vec![
        (
            "outline_auth",
            "get_outline",
            json!({ "path": "src/auth.ts" }),
        ),
        (
            "outline_php_user",
            "get_outline",
            json!({ "path": "app/Models/User.php" }),
        ),
        (
            "symbol_login",
            "get_symbol",
            json!({ "symbol_id": "src/auth.ts::AuthService::login#method" }),
        ),
        (
            "symbol_login_fqn",
            "get_symbol",
            json!({ "fqn": "AuthService.login" }),
        ),
        ("search_login", "search", json!({ "query": "login" })),
        (
            "search_auth",
            "search",
            json!({ "query": "AuthService", "limit": 5 }),
        ),
        (
            "outline_missing",
            "get_outline",
            json!({ "path": "does/not/exist.ts" }),
        ),
        ("search_empty_query", "search", json!({ "query": "" })),
    ];
    entries
        .into_iter()
        .map(|(id, tool, arguments)| CallSpec {
            id: id.to_string(),
            tool: tool.to_string(),
            arguments,
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedCall {
    pub id: String,
    pub tool: String,
    pub arguments: Value,
    pub request_id: u64,
    pub response: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedSession {
    pub initialize_response: Value,
    pub tools_list_response: Value,
    pub calls: Vec<RecordedCall>,
}

/// Recorded TS responses for the shared matrix (fixture file format).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordedTs {
    pub schema: String,
    #[serde(default)]
    pub ts_version: Option<String>,
    pub fixture: String,
    pub session: RecordedSession,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InitializeCheck {
    pub status: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub schema_diff_count: usize,
    #[serde(default)]
    pub value_diff_count: usize,
    #[serde(default)]
    pub diff_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<JsonDiff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ToolsListCheck {
    pub status: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub shared_tools: Vec<String>,
    #[serde(default)]
    pub ts_only_tools: Vec<String>,
    #[serde(default)]
    pub rust_only_tools: Vec<String>,
    #[serde(default)]
    pub schema_diff_count: usize,
    #[serde(default)]
    pub value_diff_count: usize,
    #[serde(default)]
    pub diff_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<JsonDiff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DifferentialExchange {
    pub id: String,
    pub tool: String,
    pub golden_outcome: String,
    pub rust_outcome: String,
    /// `pass`, `gap`, or `fail`.
    pub status: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub schema_diff_count: usize,
    #[serde(default)]
    pub value_diff_count: usize,
    #[serde(default)]
    pub diff_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<JsonDiff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rust_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DifferentialSummary {
    pub total_calls: usize,
    pub passes: usize,
    pub gaps: usize,
    pub failures: usize,
    pub gap_counts: BTreeMap<String, usize>,
    pub failure_messages: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DifferentialReport {
    pub schema: String,
    /// `recorded` or `live`.
    pub mode: String,
    pub fixture: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ts_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rust_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rust_index: Option<FixtureSummary>,
    pub initialize: InitializeCheck,
    pub tools_list: ToolsListCheck,
    pub exchanges: Vec<DifferentialExchange>,
    pub summary: DifferentialSummary,
    pub gate: GateResult,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BaselineInitialize {
    pub status: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub schema_diff_count: usize,
    #[serde(default)]
    pub value_diff_count: usize,
    #[serde(default)]
    pub diff_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BaselineToolsList {
    pub status: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    pub shared_tools: Vec<String>,
    pub ts_only_tools: Vec<String>,
    pub rust_only_tools: Vec<String>,
    #[serde(default)]
    pub schema_diff_count: usize,
    #[serde(default)]
    pub value_diff_count: usize,
    #[serde(default)]
    pub diff_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BaselineDifferentialExchange {
    pub id: String,
    pub tool: String,
    pub golden_outcome: String,
    pub rust_outcome: String,
    pub status: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub schema_diff_count: usize,
    #[serde(default)]
    pub value_diff_count: usize,
    #[serde(default)]
    pub diff_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rust_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DifferentialBaselineSummary {
    pub total_calls: usize,
    pub passes: usize,
    pub gaps: usize,
    pub failures: usize,
    pub gap_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DifferentialBaseline {
    pub schema: String,
    pub fixture: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ts_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rust_version: Option<String>,
    pub shared_tools: Vec<String>,
    pub ts_only_tools: Vec<String>,
    pub rust_only_tools: Vec<String>,
    pub initialize: BaselineInitialize,
    pub tools_list: BaselineToolsList,
    pub exchanges: Vec<BaselineDifferentialExchange>,
    pub summary: DifferentialBaselineSummary,
}

impl DifferentialBaseline {
    pub fn from_report(report: &DifferentialReport) -> Self {
        Self {
            schema: BASELINE_SCHEMA.into(),
            fixture: report.fixture.clone(),
            ts_version: report.ts_version.clone(),
            rust_version: report.rust_version.clone(),
            shared_tools: report.tools_list.shared_tools.clone(),
            ts_only_tools: report.tools_list.ts_only_tools.clone(),
            rust_only_tools: report.tools_list.rust_only_tools.clone(),
            initialize: BaselineInitialize {
                status: report.initialize.status.clone(),
                categories: report.initialize.categories.clone(),
                notes: report.initialize.notes.clone(),
                schema_diff_count: report.initialize.schema_diff_count,
                value_diff_count: report.initialize.value_diff_count,
                diff_paths: report.initialize.diff_paths.clone(),
            },
            tools_list: BaselineToolsList {
                status: report.tools_list.status.clone(),
                categories: report.tools_list.categories.clone(),
                notes: report.tools_list.notes.clone(),
                shared_tools: report.tools_list.shared_tools.clone(),
                ts_only_tools: report.tools_list.ts_only_tools.clone(),
                rust_only_tools: report.tools_list.rust_only_tools.clone(),
                schema_diff_count: report.tools_list.schema_diff_count,
                value_diff_count: report.tools_list.value_diff_count,
                diff_paths: report.tools_list.diff_paths.clone(),
            },
            exchanges: report
                .exchanges
                .iter()
                .map(|exchange| BaselineDifferentialExchange {
                    id: exchange.id.clone(),
                    tool: exchange.tool.clone(),
                    golden_outcome: exchange.golden_outcome.clone(),
                    rust_outcome: exchange.rust_outcome.clone(),
                    status: exchange.status.clone(),
                    categories: exchange.categories.clone(),
                    notes: exchange.notes.clone(),
                    schema_diff_count: exchange.schema_diff_count,
                    value_diff_count: exchange.value_diff_count,
                    diff_paths: exchange.diff_paths.clone(),
                    rust_sha256: exchange.rust_sha256.clone(),
                })
                .collect(),
            summary: DifferentialBaselineSummary {
                total_calls: report.summary.total_calls,
                passes: report.summary.passes,
                gaps: report.summary.gaps,
                failures: report.summary.failures,
                gap_counts: report.summary.gap_counts.clone(),
            },
        }
    }
}

pub enum DifferentialOutcome {
    Skipped {
        reason: String,
    },
    Completed {
        report: Box<DifferentialReport>,
        baseline: Box<DifferentialBaseline>,
    },
}

/// Run the differential comparison (recorded TS fixture or live TS CLI).
pub fn execute_differential(options: &DifferentialOptions) -> Result<DifferentialOutcome, String> {
    if options.record.is_some() {
        if options.recorded.is_some() {
            return Err(
                "`record` captures a live TS run and cannot be combined with `recorded`".into(),
            );
        }
        if options.ts_cli.is_none() {
            return Err(
                "`record` requires a live TypeScript CLI (set ts_cli/TRACE_TS_CLI); refusing to fall back to recorded fixtures"
                    .into(),
            );
        }
    }
    let use_recorded = options.recorded.is_some();
    if !use_recorded && options.ts_cli.is_none() {
        let reason = "TypeScript CLI not found (pass --ts-cli or set TRACE_TS_CLI; or use --recorded <fixture>)".to_string();
        if options.require_ts {
            return Err(reason);
        }
        return Ok(DifferentialOutcome::Skipped { reason });
    }

    let mut temp = TempDir::new("differential")?;
    if options.keep_temp {
        temp.keep();
    }

    // Rust run on an isolated copy of the shared fixture.
    let rust_run = collect_rust_run(options, temp.path())?;

    let (expected, mode, record_meta) = if let Some(recorded_path) = &options.recorded {
        if !recorded_path.is_file() {
            return Err(format!(
                "recorded TS fixture not found: {}",
                recorded_path.display()
            ));
        }
        let recorded: RecordedTs = read_json(recorded_path)?;
        if recorded.schema != RECORDED_SCHEMA {
            return Err(format!(
                "unexpected recorded fixture schema {:?} (expected {RECORDED_SCHEMA})",
                recorded.schema
            ));
        }
        (
            recorded.session,
            "recorded".to_string(),
            recorded.ts_version,
        )
    } else {
        let ts_cli = options
            .ts_cli
            .as_ref()
            .ok_or("TypeScript CLI path missing for live mode")?;
        let ts = collect_ts_run(options, ts_cli, temp.path())?;
        let ts_version = ts
            .session
            .initialize_response
            .pointer("/result/serverInfo/version")
            .and_then(Value::as_str)
            .map(String::from);
        if let Some(record_path) = &options.record {
            let recorded = RecordedTs {
                schema: RECORDED_SCHEMA.into(),
                ts_version: ts_version.clone(),
                fixture: "wp-l/shared-repo".into(),
                session: ts.session.clone(),
            };
            write_pretty_json(record_path, &recorded)?;
        }
        (ts.session, "live".to_string(), ts_version)
    };

    let mut report = build_report(
        options,
        &mode,
        record_meta,
        rust_run.version.clone(),
        rust_run.index.clone(),
        &expected,
        &rust_run.session,
        &rust_run.ctx,
    );

    let baseline = DifferentialBaseline::from_report(&report);
    if let Some(baseline_path) = &options.baseline {
        if options.update_baseline {
            write_pretty_json(baseline_path, &baseline)?;
            report.gate.baseline_checked = true;
        } else if baseline_path.is_file() {
            report.gate.baseline_checked = true;
            let expected_baseline: DifferentialBaseline = read_json(baseline_path)?;
            let drift = baseline_drift(&expected_baseline, &baseline);
            if !drift.is_empty() {
                report.gate.passed = false;
                report.gate.failures.push(format!(
                    "baseline drift: {} field(s) differ from {} (review the report; refresh with --update-baseline only for intentional changes)",
                    drift.len(),
                    baseline_path.display()
                ));
                report.gate.baseline_drift = drift;
            }
        } else {
            report.gate.passed = false;
            report.gate.failures.push(format!(
                "baseline {} is missing; generate it with --update-baseline",
                baseline_path.display()
            ));
        }
    }
    if let Some(report_path) = &options.report {
        write_pretty_json(report_path, &report)?;
    }
    Ok(DifferentialOutcome::Completed {
        report: Box::new(report),
        baseline: Box::new(baseline),
    })
}

struct RustRun {
    session: RecordedSession,
    ctx: NormalizeContext,
    version: Option<String>,
    index: Option<FixtureSummary>,
}

fn collect_rust_run(
    options: &DifferentialOptions,
    temp: &std::path::Path,
) -> Result<RustRun, String> {
    let repo = temp.join("rust-repo");
    copy_dir_recursive(&options.fixture, &repo)?;
    let db = temp.join("rust-index.db");
    let repo_str = repo.to_string_lossy().to_string();
    let db_str = db.to_string_lossy().to_string();
    // Isolate the Rust run the same way the TS run is isolated: an empty data
    // dir (default config, no user overrides) and a dead daemon port so the
    // stdio session stays local and deterministic.
    let home = temp.join("rust-home");
    std::fs::create_dir_all(&home)
        .map_err(|e| format!("failed to create {}: {e}", home.display()))?;

    let mut index_cmd = Command::new(&options.rust_bin);
    index_cmd
        .args(["index", &repo_str, "--db", &db_str, "--json"])
        .env("TRACE_MCP_DATA_DIR", &home)
        .env("TRACE_MCP_NO_DAEMON", "1")
        .env("TRACE_MCP_DAEMON_PORT", "3796")
        .env("NO_COLOR", "1");
    let output = run_command(&mut index_cmd, Duration::from_secs(120))?;
    if !output.status.success() {
        return Err(format!(
            "rust index failed on shared fixture: {}{}",
            output.stdout, output.stderr
        ));
    }
    let index_json: Value = serde_json::from_str(output.stdout.trim())
        .map_err(|e| format!("invalid rust index report JSON: {e}"))?;
    let index = FixtureSummary {
        files_scanned: index_json["files_scanned"].as_u64().unwrap_or(0),
        files_indexed: index_json["files_indexed"].as_u64().unwrap_or(0),
        symbols_indexed: index_json["symbols_indexed"].as_u64().unwrap_or(0),
        edges_inserted: index_json["edges_inserted"].as_u64().unwrap_or(0),
        files_unsupported: index_json["files_unsupported"].as_u64().unwrap_or(0),
    };

    let mut cmd = Command::new(&options.rust_bin);
    cmd.args([
        "serve", "--stdio", "--preset", "standard", "--root", &repo_str, "--db", &db_str,
    ])
    .current_dir(&repo)
    .env("TRACE_MCP_DATA_DIR", &home)
    .env("TRACE_MCP_NO_DAEMON", "1")
    .env("TRACE_MCP_DAEMON_PORT", "3796")
    .env("NO_COLOR", "1");
    let mut server = McpServer::spawn(cmd, "rust[differential]")?;
    let session = drive_session(&mut server, options.timeout)?;
    let shutdown = server.shutdown(Duration::from_secs(5));
    if shutdown.timed_out {
        return Err("rust server did not exit after stdin close".into());
    }
    if let Some(status) = shutdown.status {
        if !status.success() {
            return Err(format!(
                "rust server exited with {status}: {}",
                shutdown.stderr.trim()
            ));
        }
    }
    let version = session
        .initialize_response
        .pointer("/result/serverInfo/version")
        .and_then(Value::as_str)
        .map(String::from);
    let ctx = NormalizeContext::new().project_root(&repo).db_path(&db);
    Ok(RustRun {
        session,
        ctx,
        version,
        index: Some(index),
    })
}

struct TsRun {
    session: RecordedSession,
}

fn collect_ts_run(
    options: &DifferentialOptions,
    ts_cli: &std::path::Path,
    temp: &std::path::Path,
) -> Result<TsRun, String> {
    let repo = temp.join("ts-repo");
    copy_dir_recursive(&options.fixture, &repo)?;
    let home = temp.join("ts-home");
    std::fs::create_dir_all(&home)
        .map_err(|e| format!("failed to create {}: {e}", home.display()))?;

    let mut add_cmd = Command::new("node");
    add_cmd
        .arg(ts_cli)
        .args(["add", "--force", "."])
        .current_dir(&repo)
        .env("TRACE_MCP_DATA_DIR", &home)
        .env("TRACE_MCP_NO_DAEMON", "1")
        .env("TRACE_MCP_DAEMON_PORT", "3794")
        .env("TRACE_MCP_ALLOW_EPHEMERAL_DAEMON", "1")
        .env("NO_COLOR", "1");
    let output = run_command(&mut add_cmd, Duration::from_secs(120))?;
    if !output.status.success() {
        return Err(format!(
            "ts `add --force .` failed on shared fixture: {}{}",
            tail(&output.stdout, 600),
            tail(&output.stderr, 600)
        ));
    }

    let mut serve_cmd = Command::new("node");
    serve_cmd
        .arg(ts_cli)
        .args(["serve", "--preset", "standard"])
        .current_dir(&repo)
        .env("TRACE_MCP_DATA_DIR", &home)
        .env("TRACE_MCP_NO_DAEMON", "1")
        .env("TRACE_MCP_DAEMON_PORT", "3795")
        .env("TRACE_MCP_ALLOW_EPHEMERAL_DAEMON", "1")
        .env("NO_COLOR", "1");
    let mut server = McpServer::spawn(serve_cmd, "ts[differential]")?;
    let raw_session = drive_session(&mut server, options.timeout)?;
    let shutdown = server.shutdown(Duration::from_secs(5));
    if shutdown.timed_out {
        return Err("ts server did not exit after stdin close".into());
    }
    if let Some(status) = shutdown.status {
        if !status.success() {
            return Err(format!(
                "ts server exited with {status}: {}",
                tail(&shutdown.stderr, 600)
            ));
        }
    }
    let ctx = NormalizeContext::new().project_root(&repo);
    let session = normalize_session_paths(&raw_session, &ctx);
    Ok(TsRun { session })
}

fn tail(text: &str, chars: usize) -> String {
    let count = text.chars().count();
    if count <= chars {
        return text.to_string();
    }
    text.chars().skip(count - chars).collect()
}

fn drive_session(server: &mut McpServer, timeout: Duration) -> Result<RecordedSession, String> {
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "trace-conformance-differential", "version": "1.0" }
        }
    });
    let initialize_response = server.request(&initialize, timeout)?;
    server.notify("notifications/initialized", Some(json!({})))?;
    let tools_request = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": {}
    });
    let tools_list_response = server.request(&tools_request, timeout)?;
    let mut calls = Vec::new();
    for (index, spec) in call_matrix().into_iter().enumerate() {
        let request_id = 100 + index as u64;
        let request = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "tools/call",
            "params": { "name": spec.tool, "arguments": spec.arguments }
        });
        let response = server.request(&request, timeout)?;
        calls.push(RecordedCall {
            id: spec.id,
            tool: spec.tool,
            arguments: spec.arguments,
            request_id,
            response,
        });
    }
    Ok(RecordedSession {
        initialize_response,
        tools_list_response,
        calls,
    })
}

fn normalize_session_paths(session: &RecordedSession, ctx: &NormalizeContext) -> RecordedSession {
    RecordedSession {
        initialize_response: ctx.normalize(&session.initialize_response),
        tools_list_response: ctx.normalize(&session.tools_list_response),
        calls: session
            .calls
            .iter()
            .map(|call| RecordedCall {
                id: call.id.clone(),
                tool: call.tool.clone(),
                arguments: call.arguments.clone(),
                request_id: call.request_id,
                response: ctx.normalize(&call.response),
            })
            .collect(),
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|item| item == value) {
        list.push(value.to_string());
    }
}

fn merge_into(
    categories: &mut Vec<String>,
    notes: &mut Vec<String>,
    diff_paths: &mut Vec<String>,
    diffs: &mut Vec<JsonDiff>,
    schema_diff_count: &mut usize,
    value_diff_count: &mut usize,
    summary: &crate::normalize::DiffSummary,
) {
    *schema_diff_count += summary.schema_diff_count;
    *value_diff_count += summary.value_diff_count;
    for category in &summary.categories {
        push_unique(categories, category);
    }
    for path in &summary.diff_paths {
        push_unique(diff_paths, path);
    }
    for diff in &summary.diffs {
        if diffs.len() < MAX_STORED_DIFFS {
            diffs.push(diff.clone());
        }
    }
    notes.sort();
    notes.dedup();
    categories.sort();
    categories.dedup();
    diff_paths.sort();
    diff_paths.dedup();
}

#[allow(clippy::too_many_arguments)]
fn build_report(
    options: &DifferentialOptions,
    mode: &str,
    ts_version: Option<String>,
    rust_version: Option<String>,
    rust_index: Option<FixtureSummary>,
    expected: &RecordedSession,
    actual: &RecordedSession,
    ctx: &NormalizeContext,
) -> DifferentialReport {
    let mut failures: Vec<String> = Vec::new();

    // --- initialize -------------------------------------------------------
    let mut initialize = InitializeCheck::default();
    let expected_id = json!(1);
    let init_envelope_ok = check_envelope(&expected.initialize_response, Some(&expected_id))
        .is_ok()
        && check_envelope(&actual.initialize_response, Some(&expected_id)).is_ok();
    if !init_envelope_ok {
        initialize.status = "fail".into();
        initialize.message = Some("invalid initialize JSON-RPC envelope".into());
        failures.push("initialize: invalid JSON-RPC envelope".into());
    } else {
        let expected_result = expected
            .initialize_response
            .get("result")
            .cloned()
            .unwrap_or(Value::Null);
        let actual_result = actual
            .initialize_response
            .get("result")
            .cloned()
            .unwrap_or(Value::Null);
        let expected_protocol = expected_result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("");
        let actual_protocol = actual_result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut hard_failure = None;
        if expected_protocol != actual_protocol {
            hard_failure = Some(format!(
                "protocolVersion mismatch: TS {expected_protocol}, Rust {actual_protocol}"
            ));
        }
        // Mask serverInfo.version for cross-version comparison: the recorded TS
        // fixture is pinned to 3.48.1 while Rust reports the release version
        // (captured in `report.rust_version` and asserted against CARGO_PKG).
        let server_info = compare_values(
            &comparable_server_info(&expected_result),
            &comparable_server_info(&actual_result),
            ctx,
            40,
        );
        if !server_info.is_empty() && hard_failure.is_none() {
            hard_failure = Some(format!(
                "serverInfo mismatch at {}",
                server_info.diff_paths.join(", ")
            ));
        }
        merge_into(
            &mut initialize.categories,
            &mut initialize.notes,
            &mut initialize.diff_paths,
            &mut initialize.diffs,
            &mut initialize.schema_diff_count,
            &mut initialize.value_diff_count,
            &server_info,
        );
        let capabilities = compare_values(
            &json!({ "capabilities": expected_result.get("capabilities").cloned().unwrap_or(Value::Null) }),
            &json!({ "capabilities": actual_result.get("capabilities").cloned().unwrap_or(Value::Null) }),
            ctx,
            40,
        );
        if !capabilities.is_empty() {
            merge_into(
                &mut initialize.categories,
                &mut initialize.notes,
                &mut initialize.diff_paths,
                &mut initialize.diffs,
                &mut initialize.schema_diff_count,
                &mut initialize.value_diff_count,
                &capabilities,
            );
            push_unique(&mut initialize.categories, "initialize_capabilities_diff");
        }
        let instructions = compare_values(
            &json!({ "instructions": expected_result.get("instructions").cloned().unwrap_or(Value::Null) }),
            &json!({ "instructions": actual_result.get("instructions").cloned().unwrap_or(Value::Null) }),
            ctx,
            10,
        );
        if !instructions.is_empty() {
            merge_into(
                &mut initialize.categories,
                &mut initialize.notes,
                &mut initialize.diff_paths,
                &mut initialize.diffs,
                &mut initialize.schema_diff_count,
                &mut initialize.value_diff_count,
                &instructions,
            );
            push_unique(&mut initialize.categories, "initialize_instructions_diff");
        }
        initialize.categories.sort();
        initialize.categories.dedup();
        initialize.notes.sort();
        initialize.notes.dedup();
        initialize.diff_paths.sort();
        initialize.diff_paths.dedup();
        if let Some(message) = hard_failure {
            initialize.status = "fail".into();
            failures.push(format!("initialize: {message}"));
            initialize.message = Some(message);
        } else if initialize.categories.is_empty() {
            initialize.status = "pass".into();
        } else {
            initialize.status = "gap".into();
        }
    }

    // --- tools/list -------------------------------------------------------
    let mut tools_list = ToolsListCheck::default();
    let expected_tools = tool_entries(&expected.tools_list_response);
    let actual_tools = tool_entries(&actual.tools_list_response);
    match (expected_tools, actual_tools) {
        (Some(expected_tools), Some(actual_tools)) => {
            let expected_map: BTreeMap<String, &Value> = expected_tools
                .iter()
                .filter_map(|tool| {
                    tool.get("name")
                        .and_then(Value::as_str)
                        .map(|name| (name.to_string(), tool))
                })
                .collect();
            let mut actual_map: BTreeMap<String, &Value> = BTreeMap::new();
            let mut bad_tool = None;
            for tool in actual_tools {
                let Some(name) = tool.get("name").and_then(Value::as_str) else {
                    bad_tool = Some("rust tool entry is missing `name`".to_string());
                    break;
                };
                if tool.get("description").and_then(Value::as_str).is_none() {
                    bad_tool = Some(format!("rust tool {name} is missing `description`"));
                    break;
                }
                if tool.get("inputSchema").and_then(Value::as_object).is_none() {
                    bad_tool = Some(format!("rust tool {name} is missing `inputSchema` object"));
                    break;
                }
                actual_map.insert(name.to_string(), tool);
            }
            if let Some(message) = bad_tool {
                tools_list.status = "fail".into();
                tools_list.message = Some(message.clone());
                failures.push(format!("tools/list: {message}"));
            } else {
                tools_list.shared_tools = actual_map
                    .keys()
                    .filter(|name| expected_map.contains_key(*name))
                    .cloned()
                    .collect();
                tools_list.ts_only_tools = expected_map
                    .keys()
                    .filter(|name| !actual_map.contains_key(*name))
                    .cloned()
                    .collect();
                tools_list.rust_only_tools = actual_map
                    .keys()
                    .filter(|name| !expected_map.contains_key(*name))
                    .cloned()
                    .collect();
                if !tools_list.ts_only_tools.is_empty() {
                    push_unique(&mut tools_list.categories, "ts_only_tools_present");
                    push_unique(
                        &mut tools_list.notes,
                        &format!("ts_only_tools_count={}", tools_list.ts_only_tools.len()),
                    );
                }
                for (name, actual_tool) in &actual_map {
                    let Some(expected_tool) = expected_map.get(name) else {
                        push_unique(&mut tools_list.categories, "tool_not_in_ts_fixture");
                        tools_list.schema_diff_count += 1;
                        tools_list.diff_paths.push(format!("added:/tools/{name}"));
                        if tools_list.diffs.len() < MAX_STORED_DIFFS {
                            tools_list.diffs.push(JsonDiff {
                                kind: "added".into(),
                                path: format!("/tools/{name}"),
                                expected: None,
                                actual: Some("rust-only tool".into()),
                            });
                        }
                        continue;
                    };
                    let summary = compare_values(
                        &json!({ "tool": expected_tool }),
                        &json!({ "tool": actual_tool }),
                        ctx,
                        MAX_STORED_DIFFS,
                    );
                    if !summary.is_empty() {
                        push_unique(&mut tools_list.categories, "tool_schema_diff");
                        if summary
                            .diff_paths
                            .iter()
                            .any(|path| path.contains("/inputSchema"))
                        {
                            push_unique(&mut tools_list.categories, "tool_input_schema_diff");
                        }
                        if summary
                            .diff_paths
                            .iter()
                            .any(|path| path.ends_with("/description"))
                        {
                            push_unique(&mut tools_list.categories, "tool_description_diff");
                        }
                        if expected_tool.get("annotations").is_some()
                            && actual_tool.get("annotations").is_none()
                        {
                            push_unique(&mut tools_list.categories, "tool_annotations_missing");
                        }
                        if expected_tool.get("_meta").is_some()
                            && actual_tool.get("_meta").is_none()
                        {
                            push_unique(&mut tools_list.categories, "tool_meta_missing");
                        }
                        for diff in &summary.diffs {
                            if tools_list.diffs.len() < MAX_STORED_DIFFS {
                                tools_list.diffs.push(JsonDiff {
                                    kind: diff.kind.clone(),
                                    path: format!("/tools/{name}{}", diff.path),
                                    expected: diff.expected.clone(),
                                    actual: diff.actual.clone(),
                                });
                            }
                        }
                        tools_list.schema_diff_count += summary.schema_diff_count;
                        tools_list.value_diff_count += summary.value_diff_count;
                        for category in &summary.categories {
                            push_unique(&mut tools_list.categories, category);
                        }
                        for path in &summary.diff_paths {
                            let mut parts = path.splitn(2, ':');
                            let kind = parts.next().unwrap_or("");
                            let rest = parts.next().unwrap_or("");
                            push_unique(
                                &mut tools_list.diff_paths,
                                &format!("{kind}:/tools/{name}{rest}"),
                            );
                        }
                    }
                }
                tools_list.categories.sort();
                tools_list.categories.dedup();
                tools_list.notes.sort();
                tools_list.notes.dedup();
                tools_list.diff_paths.sort();
                tools_list.diff_paths.dedup();
                tools_list.status = if tools_list.categories.is_empty() {
                    "pass".into()
                } else {
                    "gap".into()
                };
            }
        }
        _ => {
            tools_list.status = "fail".into();
            let message = "tools/list response is missing result.tools".to_string();
            failures.push(format!("tools/list: {message}"));
            tools_list.message = Some(message);
        }
    }

    // --- tool calls -------------------------------------------------------
    let mut exchanges: Vec<DifferentialExchange> = Vec::new();
    for expected_call in &expected.calls {
        let Some(actual_call) = actual.calls.iter().find(|c| c.id == expected_call.id) else {
            let mut exchange = DifferentialExchange {
                id: expected_call.id.clone(),
                tool: expected_call.tool.clone(),
                golden_outcome: "recorded".into(),
                rust_outcome: "missing".into(),
                status: "fail".into(),
                message: Some("rust call missing from matrix output".into()),
                ..Default::default()
            };
            exchange.categories.push("missing_rust_call".into());
            failures.push(format!(
                "call {} ({}): missing rust response",
                expected_call.id, expected_call.tool
            ));
            exchanges.push(exchange);
            continue;
        };
        let exchange = compare_call(expected_call, actual_call, ctx);
        if exchange.status == "fail" {
            failures.push(format!(
                "call {} ({}): {}",
                exchange.id,
                exchange.tool,
                exchange
                    .message
                    .clone()
                    .unwrap_or_else(|| "outcome/version mismatch".into())
            ));
        }
        exchanges.push(exchange);
    }

    // --- summary ----------------------------------------------------------
    let mut passes = 0usize;
    let mut gaps = 0usize;
    let mut failure_count = 0usize;
    let mut gap_counts: BTreeMap<String, usize> = BTreeMap::new();
    for exchange in &exchanges {
        match exchange.status.as_str() {
            "pass" => passes += 1,
            "gap" => {
                gaps += 1;
                for category in &exchange.categories {
                    *gap_counts.entry(category.clone()).or_insert(0) += 1;
                }
            }
            "fail" => failure_count += 1,
            _ => {}
        }
    }
    for category in initialize
        .categories
        .iter()
        .chain(tools_list.categories.iter())
    {
        *gap_counts.entry(category.clone()).or_insert(0) += 1;
    }

    let mut gate = GateResult {
        passed: failures.is_empty(),
        failures: failures.clone(),
        baseline_checked: false,
        baseline_drift: Vec::new(),
        fail_on_gaps: false,
    };
    if options.fail_on_divergence {
        let diverged = gaps > 0
            || initialize.status == "gap"
            || tools_list.status == "gap"
            || initialize.status == "fail"
            || tools_list.status == "fail"
            || failure_count > 0;
        if diverged {
            gate.passed = false;
            gate.fail_on_gaps = true;
            gate.failures.push(
                "--fail-on-divergence: differential run reported divergences or failures".into(),
            );
        }
    }

    DifferentialReport {
        schema: REPORT_SCHEMA.into(),
        mode: mode.to_string(),
        fixture: "wp-l/shared-repo".into(),
        ts_version,
        rust_version,
        rust_index,
        initialize,
        tools_list,
        exchanges,
        summary: DifferentialSummary {
            total_calls: expected.calls.len(),
            passes,
            gaps,
            failures: failure_count,
            gap_counts,
            failure_messages: failures,
        },
        gate,
    }
}

fn tool_entries(response: &Value) -> Option<&Vec<Value>> {
    response.get("result")?.get("tools")?.as_array()
}

fn compare_call(
    expected: &RecordedCall,
    actual: &RecordedCall,
    ctx: &NormalizeContext,
) -> DifferentialExchange {
    let mut exchange = DifferentialExchange {
        id: expected.id.clone(),
        tool: expected.tool.clone(),
        ..Default::default()
    };
    let expected_id = json!(expected.request_id);
    if let Err(error) = check_envelope(&expected.response, Some(&expected_id)) {
        exchange.status = "fail".into();
        exchange.golden_outcome = "invalid".into();
        exchange.message = Some(format!("golden response: {error}"));
        return exchange;
    }
    if let Err(error) = check_envelope(&actual.response, Some(&expected_id)) {
        exchange.status = "fail".into();
        exchange.rust_outcome = "invalid".into();
        exchange.message = Some(format!("rust response: {error}"));
        exchange.golden_outcome = outcome_label(&expected.response);
        return exchange;
    }
    let golden_info = match analyze_response(&expected.response) {
        Ok(info) => info,
        Err(error) => {
            exchange.status = "fail".into();
            exchange.message = Some(error);
            return exchange;
        }
    };
    let actual_info = match analyze_response(&actual.response) {
        Ok(info) => info,
        Err(error) => {
            exchange.status = "fail".into();
            exchange.message = Some(error);
            return exchange;
        }
    };
    exchange.golden_outcome = golden_info.outcome.to_string();
    exchange.rust_outcome = actual_info.outcome.to_string();
    exchange.rust_sha256 = Some(stable_sha256(&outcome_hash_value(
        actual_info.outcome,
        &ctx.normalize(&actual_info.payload),
    )));

    if golden_info.outcome != actual_info.outcome {
        exchange.status = "fail".into();
        exchange.message = Some(format!(
            "outcome mismatch: TS {}, Rust {}",
            golden_info.outcome, actual_info.outcome
        ));
        return exchange;
    }

    match actual_info.outcome {
        "success" => {
            let summary = compare_values(
                &golden_info.payload,
                &actual_info.payload,
                ctx,
                MAX_STORED_DIFFS,
            );
            if summary.is_empty() {
                exchange.status = "pass".into();
            } else {
                merge_into(
                    &mut exchange.categories,
                    &mut exchange.notes,
                    &mut exchange.diff_paths,
                    &mut exchange.diffs,
                    &mut exchange.schema_diff_count,
                    &mut exchange.value_diff_count,
                    &summary,
                );
                let category = match exchange.tool.as_str() {
                    "search" => "search_parity_gap",
                    "get_outline" => "outline_parity_gap",
                    "get_symbol" => "symbol_parity_gap",
                    _ => "payload_parity_gap",
                };
                push_unique(&mut exchange.categories, category);
                exchange.categories.sort();
                exchange.categories.dedup();
                exchange.status = "gap".into();
            }
        }
        "tool_error" => {
            let summary = compare_values(
                &golden_info.payload,
                &actual_info.payload,
                ctx,
                MAX_STORED_DIFFS,
            );
            if summary.is_empty() {
                exchange.status = "pass".into();
            } else {
                merge_into(
                    &mut exchange.categories,
                    &mut exchange.notes,
                    &mut exchange.diff_paths,
                    &mut exchange.diffs,
                    &mut exchange.schema_diff_count,
                    &mut exchange.value_diff_count,
                    &summary,
                );
                push_unique(&mut exchange.categories, "error_payload_diff");
                let golden_code = payload_error_code(&golden_info.payload);
                let actual_code = payload_error_code(&actual_info.payload);
                if golden_code.is_none() || actual_code.is_none() {
                    push_unique(&mut exchange.categories, "error_envelope_diff");
                }
                if let (Some(expected), Some(actual)) = (&golden_code, &actual_code) {
                    if expected != actual && expected.eq_ignore_ascii_case(actual) {
                        push_unique(&mut exchange.categories, "error_code_case_diff");
                    }
                }
                exchange.categories.sort();
                exchange.categories.dedup();
                exchange.status = "gap".into();
            }
        }
        "protocol_error" => {
            if golden_info.error_code != actual_info.error_code {
                exchange.status = "fail".into();
                exchange.message = Some(format!(
                    "JSON-RPC error code mismatch: TS {:?}, Rust {:?}",
                    golden_info.error_code, actual_info.error_code
                ));
            } else {
                exchange.status = "pass".into();
            }
        }
        _ => {
            exchange.status = "fail".into();
            exchange.message = Some("unexpected outcome variant".into());
        }
    }
    exchange
}

fn outcome_label(response: &Value) -> String {
    if response
        .pointer("/result/isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        "tool_error".into()
    } else if response.get("result").is_some() {
        "success".into()
    } else if response.get("error").is_some() {
        "protocol_error".into()
    } else {
        "invalid".into()
    }
}

fn baseline_drift(expected: &DifferentialBaseline, actual: &DifferentialBaseline) -> Vec<String> {
    let mut expected_value = match serde_json::to_value(expected) {
        Ok(value) => value,
        Err(_) => return vec!["failed to serialize expected baseline".into()],
    };
    let mut actual_value = match serde_json::to_value(actual) {
        Ok(value) => value,
        Err(_) => return vec!["failed to serialize current baseline".into()],
    };
    strip_baseline_volatile(&mut expected_value);
    strip_baseline_volatile(&mut actual_value);
    let (diffs, total) = diff_values(&expected_value, &actual_value, 200);
    let mut out = Vec::new();
    for diff in diffs {
        out.push(format!(
            "{} (expected {}, actual {})",
            diff.signature(),
            diff.expected.unwrap_or_else(|| "<none>".into()),
            diff.actual.unwrap_or_else(|| "<none>".into())
        ));
    }
    if total > out.len() {
        out.push(format!("… and {} more drifted field(s)", total - out.len()));
    }
    out
}

pub fn format_differential_summary(report: &DifferentialReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Differential TS-vs-Rust ({}, fixture {}): {} ({} calls: {} pass, {} gap, {} fail)\n",
        report.mode,
        report.fixture,
        if report.gate.passed { "PASS" } else { "FAIL" },
        report.summary.total_calls,
        report.summary.passes,
        report.summary.gaps,
        report.summary.failures
    ));
    out.push_str(&format!(
        "  versions: TS {:?}, Rust {:?}\n",
        report.ts_version, report.rust_version
    ));
    out.push_str(&format!(
        "  initialize: {}; tools/list: {} (shared {}, ts-only {})\n",
        report.initialize.status,
        report.tools_list.status,
        report.tools_list.shared_tools.len(),
        report.tools_list.ts_only_tools.len()
    ));
    for exchange in &report.exchanges {
        out.push_str(&format!(
            "  {:<18} {:<12} TS={:<8} Rust={:<8} {} {}\n",
            exchange.id,
            exchange.tool,
            exchange.golden_outcome,
            exchange.rust_outcome,
            exchange.status,
            exchange.categories.join(",")
        ));
    }
    if !report.summary.gap_counts.is_empty() {
        let counts: Vec<String> = report
            .summary
            .gap_counts
            .iter()
            .map(|(category, count)| format!("{category}={count}"))
            .collect();
        out.push_str(&format!("  gap categories: {}\n", counts.join(", ")));
    }
    for failure in &report.gate.failures {
        out.push_str(&format!("  FAILURE: {failure}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn record_requires_live_ts_and_rejects_recorded() {
        let mut options = DifferentialOptions::defaults(PathBuf::from("unused-trace"));
        options.record = Some(PathBuf::from("recorded-output.json"));
        let error = match execute_differential(&options) {
            Ok(_) => panic!("recording without a live TS CLI must fail"),
            Err(error) => error,
        };
        assert!(
            error.contains("requires a live TypeScript CLI"),
            "unexpected error: {error}"
        );

        options.ts_cli = Some(PathBuf::from("unused-ts-cli.js"));
        options.recorded = Some(PathBuf::from("existing-recorded.json"));
        let error = match execute_differential(&options) {
            Ok(_) => panic!("--record combined with --recorded must fail"),
            Err(error) => error,
        };
        assert!(
            error.contains("cannot be combined"),
            "unexpected error: {error}"
        );
    }
}
