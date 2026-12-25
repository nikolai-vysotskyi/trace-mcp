// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Golden-wire replay harness.
//!
//! Feeds every recorded TS MCP JSON-RPC request from
//! `golden-mcp-wire.jsonl` to the Rust `trace serve --stdio` binary against the
//! extracted golden fixture project, compares normalized responses/schemas to
//! the recorded golden responses, and produces a report that explicitly lists
//! unimplemented tools/presets and payload divergences. A compact baseline
//! snapshot (`conformance_replay_baseline.json`) makes drift/gaps reviewable in
//! tests and CI.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::mcp::McpServer;
use crate::normalize::{compare_values, diff_values, stable_sha256, JsonDiff, NormalizeContext};
use crate::paths::{
    default_fixture_tarball, default_golden_schemas, default_golden_wire, default_replay_baseline,
    default_server_contract, extract_fixture_project, run_command, TempDir,
};
use crate::response::{
    analyze_response, check_envelope, comparable_server_info, is_unknown_tool_error,
    outcome_hash_value, payload_error_code, strip_baseline_volatile,
};
use crate::wire::{group_sessions, load_wire, WireRecord};

pub const REPORT_SCHEMA: &str = "trace-mcp.conformance-report.v1";
pub const BASELINE_SCHEMA: &str = "trace-mcp.conformance-baseline.v1";
const MAX_STORED_DIFFS: usize = 60;

#[derive(Debug, Clone)]
pub struct ReplayOptions {
    pub rust_bin: PathBuf,
    pub golden_wire: PathBuf,
    pub fixture_tarball: PathBuf,
    pub schemas: Option<PathBuf>,
    pub server_contract: Option<PathBuf>,
    pub baseline: Option<PathBuf>,
    pub report: Option<PathBuf>,
    pub update_baseline: bool,
    pub fail_on_gaps: bool,
    pub timeout: Duration,
    pub keep_temp: bool,
}

impl ReplayOptions {
    pub fn defaults(rust_bin: PathBuf) -> Self {
        Self {
            rust_bin,
            golden_wire: default_golden_wire(),
            fixture_tarball: default_fixture_tarball(),
            schemas: Some(default_golden_schemas()),
            server_contract: Some(default_server_contract()),
            baseline: Some(default_replay_baseline()),
            report: None,
            update_baseline: false,
            fail_on_gaps: false,
            timeout: Duration::from_secs(10),
            keep_temp: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct FixtureSummary {
    pub files_scanned: u64,
    pub files_indexed: u64,
    pub symbols_indexed: u64,
    pub edges_inserted: u64,
    pub files_unsupported: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GoldenSummary {
    pub records: usize,
    pub sessions: Vec<String>,
    pub contract_checks: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ExchangeReport {
    pub seq: u64,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tool: Option<String>,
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

impl ExchangeReport {
    fn base(record: &WireRecord) -> Self {
        Self {
            seq: record.seq,
            kind: record.kind.clone(),
            method: record.request.as_ref().and_then(|r| r.method.clone()),
            tool: record
                .request
                .as_ref()
                .and_then(|r| r.params.as_ref())
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .map(|s| s.to_string()),
            golden_outcome: "none".into(),
            rust_outcome: "none".into(),
            status: "fail".into(),
            categories: Vec::new(),
            notes: Vec::new(),
            schema_diff_count: 0,
            value_diff_count: 0,
            diff_paths: Vec::new(),
            diffs: Vec::new(),
            rust_sha256: None,
            message: None,
        }
    }

    fn finalize(mut self) -> Self {
        self.categories.sort();
        self.categories.dedup();
        self.notes.sort();
        self.notes.dedup();
        self.diff_paths.sort();
        self.diff_paths.dedup();
        self
    }

    fn fail(mut self, message: impl Into<String>) -> Self {
        self.status = "fail".into();
        self.message = Some(message.into());
        self.finalize()
    }

    fn merge_summary(&mut self, summary: &crate::normalize::DiffSummary) {
        self.schema_diff_count += summary.schema_diff_count;
        self.value_diff_count += summary.value_diff_count;
        for category in &summary.categories {
            push_unique(&mut self.categories, category);
        }
        for path in &summary.diff_paths {
            push_unique(&mut self.diff_paths, path);
        }
        for diff in &summary.diffs {
            if self.diffs.len() < MAX_STORED_DIFFS {
                self.diffs.push(diff.clone());
            }
        }
    }

    fn add_diff(
        &mut self,
        kind: &str,
        path: &str,
        expected: Option<String>,
        actual: Option<String>,
    ) {
        let diff = JsonDiff {
            kind: kind.into(),
            path: path.into(),
            expected,
            actual,
        };
        if self.diffs.len() < MAX_STORED_DIFFS {
            self.diffs.push(diff);
        }
        push_unique(&mut self.diff_paths, &format!("{kind}:{path}"));
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|item| item == value) {
        list.push(value.to_string());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SessionReport {
    pub name: String,
    pub transport: String,
    pub preset: String,
    pub preset_supported: bool,
    pub golden_record_count: usize,
    #[serde(default)]
    pub rust_tools: Vec<String>,
    pub exchanges: Vec<ExchangeReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ReplaySummary {
    pub total_exchanges: usize,
    pub passes: usize,
    pub gaps: usize,
    pub failures: usize,
    pub unsupported_tools: Vec<String>,
    pub gap_counts: BTreeMap<String, usize>,
    pub failure_messages: Vec<String>,
    pub rust_tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GateResult {
    pub passed: bool,
    #[serde(default)]
    pub failures: Vec<String>,
    #[serde(default)]
    pub baseline_checked: bool,
    #[serde(default)]
    pub baseline_drift: Vec<String>,
    #[serde(default)]
    pub fail_on_gaps: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayReport {
    pub schema: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rust_version: Option<String>,
    pub fixture: FixtureSummary,
    pub golden: GoldenSummary,
    pub sessions: Vec<SessionReport>,
    pub summary: ReplaySummary,
    pub gate: GateResult,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BaselineExchange {
    pub seq: u64,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tool: Option<String>,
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

impl From<&ExchangeReport> for BaselineExchange {
    fn from(exchange: &ExchangeReport) -> Self {
        Self {
            seq: exchange.seq,
            kind: exchange.kind.clone(),
            method: exchange.method.clone(),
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
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BaselineSession {
    pub name: String,
    pub transport: String,
    pub preset: String,
    pub preset_supported: bool,
    pub golden_record_count: usize,
    pub exchanges: Vec<BaselineExchange>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct BaselineSummary {
    pub total_exchanges: usize,
    pub passes: usize,
    pub gaps: usize,
    pub failures: usize,
    pub gap_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplayBaseline {
    pub schema: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rust_version: Option<String>,
    pub rust_tools: Vec<String>,
    pub golden_records: usize,
    pub golden_sessions: Vec<String>,
    pub unsupported_tools: Vec<String>,
    pub summary: BaselineSummary,
    pub sessions: Vec<BaselineSession>,
}

impl ReplayBaseline {
    pub fn from_report(report: &ReplayReport) -> Self {
        Self {
            schema: BASELINE_SCHEMA.into(),
            rust_version: report.rust_version.clone(),
            rust_tools: report.summary.rust_tools.clone(),
            golden_records: report.golden.records,
            golden_sessions: report.golden.sessions.clone(),
            unsupported_tools: report.summary.unsupported_tools.clone(),
            summary: BaselineSummary {
                total_exchanges: report.summary.total_exchanges,
                passes: report.summary.passes,
                gaps: report.summary.gaps,
                failures: report.summary.failures,
                gap_counts: report.summary.gap_counts.clone(),
            },
            sessions: report
                .sessions
                .iter()
                .map(|session| BaselineSession {
                    name: session.name.clone(),
                    transport: session.transport.clone(),
                    preset: session.preset.clone(),
                    preset_supported: session.preset_supported,
                    golden_record_count: session.golden_record_count,
                    exchanges: session
                        .exchanges
                        .iter()
                        .map(BaselineExchange::from)
                        .collect(),
                })
                .collect(),
        }
    }
}

#[derive(Debug)]
pub struct ReplayOutcome {
    pub report: ReplayReport,
    pub baseline: ReplayBaseline,
}

/// Run replay, apply baseline write/compare and emit the report file.
pub fn execute_replay(options: &ReplayOptions) -> Result<ReplayOutcome, String> {
    let mut outcome = run_replay(options)?;
    if let Some(baseline_path) = &options.baseline {
        if options.update_baseline {
            write_pretty_json(baseline_path, &outcome.baseline)?;
            outcome.report.gate.baseline_checked = true;
        } else if baseline_path.is_file() {
            outcome.report.gate.baseline_checked = true;
            let expected: ReplayBaseline = read_json(baseline_path)?;
            let drift = baseline_drift(&expected, &outcome.baseline);
            if !drift.is_empty() {
                outcome.report.gate.passed = false;
                outcome.report.gate.failures.push(format!(
                    "baseline drift: {} field(s) differ from {} (review the report; refresh with --update-baseline only for intentional changes)",
                    drift.len(),
                    baseline_path.display()
                ));
                outcome.report.gate.baseline_drift = drift;
            }
        } else {
            outcome.report.gate.passed = false;
            outcome.report.gate.failures.push(format!(
                "baseline {} is missing; generate it with --update-baseline",
                baseline_path.display()
            ));
        }
    }
    if options.fail_on_gaps && outcome.report.summary.gaps > 0 {
        outcome.report.gate.passed = false;
        outcome.report.gate.fail_on_gaps = true;
        outcome.report.gate.failures.push(format!(
            "--fail-on-gaps: {} conformance gap(s) reported",
            outcome.report.summary.gaps
        ));
    }
    if let Some(report_path) = &options.report {
        write_pretty_json(report_path, &outcome.report)?;
    }
    Ok(outcome)
}

pub fn run_replay(options: &ReplayOptions) -> Result<ReplayOutcome, String> {
    let records = load_wire(&options.golden_wire)?;
    let sessions = group_sessions(&records);
    let mut temp = TempDir::new("replay")?;
    if options.keep_temp {
        temp.keep();
    }
    let project = extract_fixture_project(&options.fixture_tarball, temp.path())?;
    let db = temp.path().join("replay-index.db");
    let project_str = project.to_string_lossy().to_string();
    let db_str = db.to_string_lossy().to_string();
    // Keep the Rust replay hermetic: empty data dir (default config, no user
    // overrides) and a dead daemon port so `serve --stdio` stays local.
    let home = temp.path().join("replay-home");
    std::fs::create_dir_all(&home)
        .map_err(|e| format!("failed to create {}: {e}", home.display()))?;
    let ctx = NormalizeContext::new().project_root(&project).db_path(&db);

    let mut failures: Vec<String> = Vec::new();
    let mut contract_checks: Vec<String> = Vec::new();

    // Index the fixture once; all sessions read the same SQLite DB.
    let mut index_cmd = Command::new(&options.rust_bin);
    index_cmd
        .args(["index", &project_str, "--db", &db_str, "--json"])
        .env("TRACE_MCP_DATA_DIR", &home)
        .env("TRACE_MCP_NO_DAEMON", "1")
        .env("TRACE_MCP_DAEMON_PORT", "3796")
        .env("NO_COLOR", "1");
    let index_out = run_command(&mut index_cmd, Duration::from_secs(120))?;
    if !index_out.status.success() {
        return Err(format!(
            "rust indexing of golden fixture failed: {}{}",
            index_out.stdout, index_out.stderr
        ));
    }
    let index_json: Value = serde_json::from_str(index_out.stdout.trim())
        .map_err(|e| format!("invalid index report JSON: {e}"))?;
    let fixture = FixtureSummary {
        files_scanned: index_json["files_scanned"].as_u64().unwrap_or(0),
        files_indexed: index_json["files_indexed"].as_u64().unwrap_or(0),
        symbols_indexed: index_json["symbols_indexed"].as_u64().unwrap_or(0),
        edges_inserted: index_json["edges_inserted"].as_u64().unwrap_or(0),
        files_unsupported: index_json["files_unsupported"].as_u64().unwrap_or(0),
    };

    // Golden fixture consistency checks against the captured schemas/server
    // contract artifacts (trace-mcp-27 / trace-mcp-17).
    validate_golden_against_schemas(
        &sessions,
        options.schemas.as_deref(),
        &mut contract_checks,
        &mut failures,
    )?;
    validate_golden_against_server_contract(
        &sessions,
        options.server_contract.as_deref(),
        &mut contract_checks,
        &mut failures,
    )?;
    contract_checks.sort();
    contract_checks.dedup();

    let mut rust_version: Option<String> = None;
    let mut rust_tools_global: Vec<String> = Vec::new();
    let mut session_reports: Vec<SessionReport> = Vec::new();

    for session in &sessions {
        let preset_supported = matches!(session.preset.as_str(), "standard" | "minimal" | "router");
        let mut session_report = SessionReport {
            name: session.name.clone(),
            transport: session.transport.clone(),
            preset: session.preset.clone(),
            preset_supported,
            golden_record_count: session.records.len(),
            rust_tools: Vec::new(),
            exchanges: Vec::new(),
            failure: None,
        };

        let mut cmd = Command::new(&options.rust_bin);
        cmd.args([
            "serve",
            "--stdio",
            "--preset",
            &session.preset,
            "--root",
            &project_str,
            "--db",
            &db_str,
        ])
        .current_dir(&project)
        .env("TRACE_MCP_DATA_DIR", &home)
        .env("TRACE_MCP_NO_DAEMON", "1")
        .env("TRACE_MCP_DAEMON_PORT", "3796")
        .env("NO_COLOR", "1");
        let mut server = match McpServer::spawn(cmd, &format!("rust[{}]", session.name)) {
            Ok(server) => server,
            Err(error) => {
                session_report.failure = Some(error.clone());
                failures.push(error);
                session_reports.push(session_report);
                continue;
            }
        };

        let mut golden_tools: Vec<String> = Vec::new();
        let mut rust_tools: Vec<String> = Vec::new();
        let mut expected_notifications: Vec<String> = session
            .records
            .iter()
            .filter(|record| record.kind == "server_notification")
            .map(|record| {
                record
                    .parsed
                    .as_ref()
                    .and_then(|parsed| parsed.get("method"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();

        for record in &session.records {
            let exchange = match record.kind.as_str() {
                "client_notification" => {
                    replay_client_notification(record, &mut server, options.timeout)
                }
                "server_notification" => {
                    // Golden captures may record the unsolicited notification
                    // before or after the triggering request; validate the
                    // expected server notifications once the session ends.
                    let mut ex = ExchangeReport::base(record);
                    ex.golden_outcome = "server_notification".into();
                    ex.rust_outcome = "deferred_check".into();
                    ex.status = "gap".into();
                    push_unique(&mut ex.categories, "golden_server_notification");
                    ex.finalize()
                }
                "request_response" => replay_request_response(
                    record,
                    &mut server,
                    options.timeout,
                    preset_supported,
                    &mut golden_tools,
                    &mut rust_tools,
                    &ctx,
                    &mut rust_version,
                ),
                other => {
                    let ex = ExchangeReport::base(record);
                    ex.fail(format!("unsupported golden record kind: {other}"))
                }
            };
            if exchange.status == "fail" {
                let label = format!(
                    "session {} seq {}: {}",
                    session.name,
                    record.seq,
                    exchange
                        .message
                        .clone()
                        .unwrap_or_else(|| "conformance failure".into())
                );
                if !failures.contains(&label) {
                    failures.push(label);
                }
            }
            session_report.exchanges.push(exchange);
        }

        let shutdown = server.shutdown(Duration::from_secs(5));
        if shutdown.timed_out {
            let error = format!(
                "session {}: server did not exit after stdin close",
                session.name
            );
            session_report.failure = Some(error.clone());
            failures.push(error);
        }
        if let Some(status) = shutdown.status {
            if !status.success() {
                let error = format!(
                    "session {}: server exited with {status}; stderr: {}",
                    session.name,
                    ellipsize(shutdown.stderr.trim(), 400)
                );
                session_report.failure = Some(error.clone());
                failures.push(error);
            }
        }
        for notification in &shutdown.notifications {
            let method = notification
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(position) = expected_notifications
                .iter()
                .position(|expected| expected == method)
            {
                expected_notifications.remove(position);
                continue;
            }
            let error = format!(
                "session {}: unexpected server notification: {}",
                session.name,
                ellipsize(&notification.to_string(), 200)
            );
            failures.push(error);
        }
        for missing in &expected_notifications {
            let error = format!(
                "session {}: missing expected server notification: {missing}",
                session.name
            );
            failures.push(error);
        }
        session_report.rust_tools = rust_tools.clone();
        if rust_tools_global.is_empty() {
            rust_tools_global = rust_tools.clone();
        }
        session_reports.push(session_report);
    }

    // Aggregate counts and gap categories.
    let mut passes = 0usize;
    let mut gaps = 0usize;
    let mut failure_count = 0usize;
    let mut gap_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut unsupported_tools: Vec<String> = Vec::new();
    let mut total_exchanges = 0usize;
    for session in &session_reports {
        for exchange in &session.exchanges {
            total_exchanges += 1;
            match exchange.status.as_str() {
                "pass" => passes += 1,
                "gap" => {
                    gaps += 1;
                    for category in &exchange.categories {
                        *gap_counts.entry(category.clone()).or_insert(0) += 1;
                    }
                    if exchange.categories.iter().any(|c| c == "unsupported_tool") {
                        if let Some(tool) = &exchange.tool {
                            if !unsupported_tools.contains(tool) {
                                unsupported_tools.push(tool.clone());
                            }
                        }
                    }
                }
                "fail" => failure_count += 1,
                _ => {}
            }
        }
    }
    // Tools present in the golden standard tool list but absent from Rust are
    // the real "current unsupported tools" surface (independent of calls).
    if let Some(standard) = sessions.iter().find(|s| s.preset == "standard") {
        if let Some(record) = standard
            .records
            .iter()
            .find(|r| r.request.as_ref().and_then(|q| q.method.as_deref()) == Some("tools/list"))
        {
            if let Ok(Some(golden)) = record.golden_response() {
                if let Some(golden_names) = tool_names(&golden) {
                    for name in golden_names {
                        if !rust_tools_global.contains(&name) && !unsupported_tools.contains(&name)
                        {
                            unsupported_tools.push(name);
                        }
                    }
                }
            }
        }
    }
    unsupported_tools.sort();
    unsupported_tools.dedup();
    let gate_failures = failures.clone();
    let gate_passed = gate_failures.is_empty();
    let report = ReplayReport {
        schema: REPORT_SCHEMA.into(),
        rust_version: rust_version.clone(),
        fixture,
        golden: GoldenSummary {
            records: records.len(),
            sessions: sessions.iter().map(|s| s.name.clone()).collect(),
            contract_checks,
        },
        sessions: session_reports,
        summary: ReplaySummary {
            total_exchanges,
            passes,
            gaps,
            failures: failure_count,
            unsupported_tools,
            gap_counts,
            failure_messages: failures,
            rust_tools: rust_tools_global,
        },
        gate: GateResult {
            passed: gate_passed,
            failures: gate_failures,
            baseline_checked: false,
            baseline_drift: Vec::new(),
            fail_on_gaps: false,
        },
    };
    let baseline = ReplayBaseline::from_report(&report);
    Ok(ReplayOutcome { report, baseline })
}

fn replay_client_notification(
    record: &WireRecord,
    server: &mut McpServer,
    timeout: Duration,
) -> ExchangeReport {
    let mut ex = ExchangeReport::base(record);
    ex.golden_outcome = "notification".into();
    let Some(request) = (match record.request_value() {
        Ok(value) => value,
        Err(error) => return ex.fail(error),
    }) else {
        return ex.fail("client notification has no request body");
    };
    if let Err(error) = server.send_message(&request) {
        return ex.fail(error);
    }
    let window = timeout.min(Duration::from_millis(50));
    match server.assert_silent(window) {
        Ok(()) => {
            ex.rust_outcome = "no_response".into();
            ex.status = "pass".into();
            ex.finalize()
        }
        Err(error) => {
            ex.rust_outcome = "unexpected_response".into();
            ex.fail(error)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn replay_request_response(
    record: &WireRecord,
    server: &mut McpServer,
    timeout: Duration,
    preset_supported: bool,
    golden_tools: &mut Vec<String>,
    rust_tools: &mut Vec<String>,
    ctx: &NormalizeContext,
    rust_version: &mut Option<String>,
) -> ExchangeReport {
    let mut ex = ExchangeReport::base(record);
    let request = match record.request_value() {
        Ok(Some(value)) => value,
        Ok(None) => return ex.fail("request_response record has no request body"),
        Err(error) => return ex.fail(error),
    };
    let golden = match record.golden_response() {
        Ok(Some(value)) => value,
        Ok(None) => return ex.fail("request_response record has no golden response"),
        Err(error) => return ex.fail(error),
    };
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    ex.method = Some(method.clone());
    let expected_id = request.get("id").cloned();
    if let Err(error) = server.send_message(&request) {
        return ex.fail(error);
    }
    let Some(expected_id) = expected_id else {
        // A request-shaped record with no id is a notification.
        let window = timeout.min(Duration::from_millis(50));
        return match server.assert_silent(window) {
            Ok(()) => {
                ex.golden_outcome = "notification".into();
                ex.rust_outcome = "no_response".into();
                ex.status = "pass".into();
                ex.finalize()
            }
            Err(error) => ex.fail(error),
        };
    };
    let actual = match server.await_response(&expected_id, timeout) {
        Ok(value) => value,
        Err(error) => {
            ex.golden_outcome = outcome_of_golden(&golden);
            ex.rust_outcome = "no_response".into();
            return ex.fail(error);
        }
    };
    if let Err(error) = check_envelope(&actual, Some(&expected_id)) {
        ex.golden_outcome = outcome_of_golden(&golden);
        ex.rust_outcome = "invalid_envelope".into();
        return ex.fail(error);
    }

    // Update per-session tool lists from initialize/tools/list traffic.
    if method == "tools/list" {
        if let Some(names) = tool_names(&golden) {
            *golden_tools = names;
        }
        if let Some(names) = tool_names(&actual) {
            *rust_tools = names;
        }
    }
    if method == "initialize" && rust_version.is_none() {
        *rust_version = actual
            .pointer("/result/serverInfo/version")
            .and_then(Value::as_str)
            .map(|s| s.to_string());
    }

    match method.as_str() {
        "initialize" => {
            let mut ex = compare_initialize(ex, &golden, &actual, ctx);
            if !preset_supported && ex.status != "fail" {
                push_unique(&mut ex.categories, "preset_not_implemented");
            }
            ex.finalize()
        }
        "tools/list" => {
            let mut ex = compare_tools_list(ex, &golden, &actual, ctx, golden_tools, rust_tools);
            if !preset_supported && ex.status != "fail" {
                push_unique(&mut ex.categories, "preset_not_implemented");
            }
            ex.finalize()
        }
        "tools/call" => compare_tool_call(
            ex,
            &golden,
            &actual,
            ctx,
            preset_supported,
            golden_tools,
            rust_tools,
        )
        .finalize(),
        _ => compare_protocol_exchange(ex, &golden, &actual, ctx, preset_supported).finalize(),
    }
}

fn outcome_of_golden(golden: &Value) -> String {
    if golden.get("result").is_some() {
        if golden
            .pointer("/result/isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            "tool_error".into()
        } else {
            "success".into()
        }
    } else if golden.get("error").is_some() {
        "protocol_error".into()
    } else {
        "invalid".into()
    }
}

fn tool_names(response: &Value) -> Option<Vec<String>> {
    let tools = response.pointer("/result/tools")?.as_array()?;
    Some(
        tools
            .iter()
            .filter_map(|tool| tool.get("name").and_then(Value::as_str).map(String::from))
            .collect(),
    )
}

fn compare_initialize(
    mut ex: ExchangeReport,
    golden: &Value,
    actual: &Value,
    ctx: &NormalizeContext,
) -> ExchangeReport {
    ex.golden_outcome = "success".into();
    ex.rust_outcome = "success".into();
    let (Some(golden_result), Some(actual_result)) = (golden.get("result"), actual.get("result"))
    else {
        ex.rust_outcome = "invalid_result".into();
        return ex.fail("initialize response missing `result`");
    };
    let expected_protocol = golden_result
        .pointer("/protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let actual_protocol = actual_result
        .pointer("/protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut hard_failure = None;
    if expected_protocol != actual_protocol {
        hard_failure = Some(format!(
            "initialize protocolVersion mismatch: expected {expected_protocol}, got {actual_protocol}"
        ));
    }

    // serverInfo identity is strict contract; `version` is masked because the
    // recorded TS fixture is pinned to its capture release (3.48.1) while the
    // Rust binary reports the current workspace version. The Rust version is
    // captured in `report.rust_version` and asserted against CARGO_PKG_VERSION.
    let server_info_summary = compare_values(
        &comparable_server_info(golden_result),
        &comparable_server_info(actual_result),
        ctx,
        40,
    );
    if !server_info_summary.is_empty() && hard_failure.is_none() {
        hard_failure = Some(format!(
            "initialize serverInfo mismatch at {}",
            server_info_summary.diff_paths.join(", ")
        ));
    }
    ex.merge_summary(&server_info_summary);

    let capabilities = compare_values(
        &json!({ "capabilities": golden_result.get("capabilities").cloned().unwrap_or(Value::Null) }),
        &json!({ "capabilities": actual_result.get("capabilities").cloned().unwrap_or(Value::Null) }),
        ctx,
        40,
    );
    if !capabilities.is_empty() {
        ex.merge_summary(&capabilities);
        push_unique(&mut ex.categories, "initialize_capabilities_diff");
    }

    let instructions = compare_values(
        &json!({ "instructions": golden_result.get("instructions").cloned().unwrap_or(Value::Null) }),
        &json!({ "instructions": actual_result.get("instructions").cloned().unwrap_or(Value::Null) }),
        ctx,
        10,
    );
    if !instructions.is_empty() {
        ex.merge_summary(&instructions);
        push_unique(&mut ex.categories, "initialize_instructions_diff");
    }

    ex.rust_sha256 = Some(stable_sha256(&ctx.normalize(actual_result)));
    if let Some(message) = hard_failure {
        return ex.fail(message);
    }
    ex.status = if ex.categories.is_empty() {
        "pass".into()
    } else {
        "gap".into()
    };
    ex
}

fn describe_tool_diff(
    golden_tool: &Value,
    actual_tool: &Value,
    ctx: &NormalizeContext,
    max_diffs: usize,
) -> crate::normalize::DiffSummary {
    compare_values(
        &json!({ "tool": golden_tool }),
        &json!({ "tool": actual_tool }),
        ctx,
        max_diffs,
    )
}

fn compare_tools_list(
    mut ex: ExchangeReport,
    golden: &Value,
    actual: &Value,
    ctx: &NormalizeContext,
    golden_tools: &[String],
    rust_tools: &[String],
) -> ExchangeReport {
    ex.golden_outcome = "success".into();
    ex.rust_outcome = "success".into();
    let Some(golden_array) = golden.pointer("/result/tools").and_then(Value::as_array) else {
        return ex.fail("golden tools/list is missing result.tools");
    };
    let Some(actual_array) = actual.pointer("/result/tools").and_then(Value::as_array) else {
        return ex.fail("rust tools/list is missing result.tools");
    };
    let mut golden_map: BTreeMap<String, &Value> = BTreeMap::new();
    for tool in golden_array {
        if let Some(name) = tool.get("name").and_then(Value::as_str) {
            golden_map.insert(name.to_string(), tool);
        }
    }
    let mut actual_map: BTreeMap<String, &Value> = BTreeMap::new();
    for tool in actual_array {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            return ex.fail("rust tools/list entry is missing `name`");
        };
        if tool.get("description").and_then(Value::as_str).is_none() {
            return ex.fail(format!("rust tool {name} is missing `description`"));
        }
        if tool.get("inputSchema").and_then(Value::as_object).is_none() {
            return ex.fail(format!("rust tool {name} is missing `inputSchema` object"));
        }
        actual_map.insert(name.to_string(), tool);
    }

    let mut missing: Vec<String> = golden_map
        .keys()
        .filter(|name| !actual_map.contains_key(*name))
        .cloned()
        .collect();
    missing.sort();
    if !missing.is_empty() {
        push_unique(&mut ex.categories, "unsupported_tools");
        push_unique(
            &mut ex.notes,
            &format!("unsupported_tools_count={}", missing.len()),
        );
    }

    let expected_shared_order: Vec<&String> = golden_tools
        .iter()
        .filter(|name| actual_map.contains_key(*name))
        .collect();
    let actual_order: Vec<&String> = rust_tools
        .iter()
        .filter(|name| golden_map.contains_key(*name))
        .collect();
    if expected_shared_order != actual_order {
        push_unique(&mut ex.categories, "tool_order_diff");
    }

    for (name, actual_tool) in &actual_map {
        let Some(golden_tool) = golden_map.get(name) else {
            push_unique(&mut ex.categories, "tool_not_in_golden_fixture");
            ex.schema_diff_count += 1;
            ex.add_diff(
                "added",
                &format!("/tools/{name}"),
                None,
                Some("rust-only tool".into()),
            );
            continue;
        };
        let summary = describe_tool_diff(golden_tool, actual_tool, ctx, MAX_STORED_DIFFS);
        if !summary.is_empty() {
            push_unique(&mut ex.categories, "tool_schema_diff");
            if summary
                .diff_paths
                .iter()
                .any(|path| path.contains("/inputSchema"))
            {
                push_unique(&mut ex.categories, "tool_input_schema_diff");
            }
            if summary
                .diff_paths
                .iter()
                .any(|path| path.ends_with("/description"))
            {
                push_unique(&mut ex.categories, "tool_description_diff");
            }
            if golden_tool.get("annotations").is_some() && actual_tool.get("annotations").is_none()
            {
                push_unique(&mut ex.categories, "tool_annotations_missing");
            }
            if golden_tool.get("_meta").is_some() && actual_tool.get("_meta").is_none() {
                push_unique(&mut ex.categories, "tool_meta_missing");
            }
            // Prefix diff paths with tool name for readable baselines.
            let prefixed: Vec<JsonDiff> = summary
                .diffs
                .iter()
                .map(|diff| JsonDiff {
                    kind: diff.kind.clone(),
                    path: format!("/tools/{name}{}", diff.path),
                    expected: diff.expected.clone(),
                    actual: diff.actual.clone(),
                })
                .collect();
            let mut prefixed_paths: Vec<String> = Vec::new();
            for path in &summary.diff_paths {
                let mut parts = path.splitn(2, ':');
                let kind = parts.next().unwrap_or("");
                let rest = parts.next().unwrap_or("");
                prefixed_paths.push(format!("{kind}:/tools/{name}{rest}"));
            }
            ex.schema_diff_count += summary.schema_diff_count;
            ex.value_diff_count += summary.value_diff_count;
            for category in &summary.categories {
                push_unique(&mut ex.categories, category);
            }
            for path in &prefixed_paths {
                push_unique(&mut ex.diff_paths, path);
            }
            for diff in prefixed {
                if ex.diffs.len() < MAX_STORED_DIFFS {
                    ex.diffs.push(diff);
                }
            }
        }
    }
    ex.rust_sha256 = Some(stable_sha256(
        &ctx.normalize(actual.get("result").unwrap_or(actual)),
    ));
    ex.status = if ex.categories.is_empty() {
        "pass".into()
    } else {
        "gap".into()
    };
    ex
}

fn compare_tool_call(
    mut ex: ExchangeReport,
    golden: &Value,
    actual: &Value,
    ctx: &NormalizeContext,
    preset_supported: bool,
    golden_tools: &[String],
    rust_tools: &[String],
) -> ExchangeReport {
    let tool = ex.tool.clone().unwrap_or_default();
    let golden_outcome = analyze_response(golden);
    let actual_outcome = analyze_response(actual);
    ex.golden_outcome = match &golden_outcome {
        Ok(info) => info.outcome.to_string(),
        Err(_) => "invalid".into(),
    };
    ex.rust_outcome = match &actual_outcome {
        Ok(info) => info.outcome.to_string(),
        Err(_) => "invalid".into(),
    };

    // Preset sessions: Rust has no preset/deferral surface yet; validate the
    // envelope, report the preset gap, and do not assert per-call parity.
    if !preset_supported {
        if actual.get("result").is_none() && actual.get("error").is_none() {
            return ex.fail("response has neither result nor error");
        }
        if golden_tools.iter().any(|name| name == &tool) && !rust_tools.contains(&tool) {
            push_unique(&mut ex.categories, "unsupported_tool");
        }
        push_unique(&mut ex.categories, "preset_not_implemented");
        ex.rust_sha256 = Some(stable_sha256(&ctx.normalize(actual)));
        ex.status = "gap".into();
        return ex;
    }

    let golden_info = match golden_outcome {
        Ok(info) => info,
        Err(error) => return ex.fail(format!("golden response: {error}")),
    };
    let actual_info = match actual_outcome {
        Ok(info) => info,
        Err(error) => return ex.fail(format!("rust response: {error}")),
    };

    // Unknown tool on the Rust side.
    if actual_info.outcome == "protocol_error" && is_unknown_tool_error(actual) {
        if golden_tools.iter().any(|name| name == &tool) {
            if rust_tools.contains(&tool) {
                return ex.fail(format!(
                    "tool {tool} is advertised by Rust but tools/call returned Unknown tool"
                ));
            }
            push_unique(&mut ex.categories, "unsupported_tool");
            ex.rust_sha256 = Some(stable_sha256(&outcome_hash_value(
                "protocol_error",
                &ctx.normalize(&actual_info.payload),
            )));
            ex.status = "gap".into();
            return ex;
        }
        // Tool unknown to both: TS served it over HTTP so its error arrived as
        // a tool result; Rust stdio returns JSON-RPC -32602.
        if golden_info.outcome == "protocol_error" {
            if golden_info.error_code == actual_info.error_code {
                ex.status = "pass".into();
            } else {
                return ex.fail(format!(
                    "unknown-tool JSON-RPC code mismatch: golden {:?}, rust {:?}",
                    golden_info.error_code, actual_info.error_code
                ));
            }
            ex.rust_sha256 = Some(stable_sha256(&ctx.normalize(actual)));
            return ex;
        }
        push_unique(&mut ex.categories, "http_error_envelope_diff");
        push_unique(&mut ex.notes, "golden transport (HTTP) delivers unknown-tool error as isError result; Rust stdio returns -32602");
        ex.rust_sha256 = Some(stable_sha256(&outcome_hash_value(
            "protocol_error",
            &ctx.normalize(&actual_info.payload),
        )));
        ex.status = "gap".into();
        return ex;
    }

    // An advertised tool that explicitly reports `unsupported` (stub for a
    // deferred family) is a gap, not a hard failure.
    if golden_info.outcome == "success"
        && actual_info.outcome == "tool_error"
        && payload_error_code(&actual_info.payload).as_deref() == Some("unsupported")
    {
        push_unique(&mut ex.categories, "unsupported_tool");
        ex.rust_sha256 = Some(stable_sha256(&outcome_hash_value(
            actual_info.outcome,
            &ctx.normalize(&actual_info.payload),
        )));
        ex.status = "gap".into();
        return ex;
    }

    if golden_info.outcome != actual_info.outcome {
        ex.rust_sha256 = Some(stable_sha256(&outcome_hash_value(
            actual_info.outcome,
            &ctx.normalize(&actual_info.payload),
        )));
        return ex.fail(format!(
            "outcome mismatch for {tool}: golden {}, rust {}",
            golden_info.outcome, actual_info.outcome
        ));
    }

    match actual_info.outcome {
        "success" => {
            let summary = compare_values(
                &golden_info.payload,
                &actual_info.payload,
                ctx,
                MAX_STORED_DIFFS,
            );
            if !summary.is_empty() {
                ex.merge_summary(&summary);
                if tool == "search" {
                    push_unique(&mut ex.categories, "search_parity_gap");
                } else if tool == "get_outline" {
                    push_unique(&mut ex.categories, "outline_parity_gap");
                } else if tool == "get_symbol" {
                    push_unique(&mut ex.categories, "symbol_parity_gap");
                }
                ex.status = "gap".into();
            } else {
                ex.status = "pass".into();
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
                ex.status = "pass".into();
            } else {
                ex.merge_summary(&summary);
                push_unique(&mut ex.categories, "error_payload_diff");
                let golden_code = payload_error_code(&golden_info.payload);
                let actual_code = payload_error_code(&actual_info.payload);
                if golden_code.is_none() || actual_code.is_none() {
                    push_unique(&mut ex.categories, "error_envelope_diff");
                }
                if let (Some(expected), Some(actual)) = (&golden_code, &actual_code) {
                    if expected != actual && expected.eq_ignore_ascii_case(actual) {
                        push_unique(&mut ex.categories, "error_code_case_diff");
                    }
                }
                ex.status = "gap".into();
            }
        }
        "protocol_error" => {
            if golden_info.error_code != actual_info.error_code {
                return ex.fail(format!(
                    "JSON-RPC error code mismatch: golden {:?}, rust {:?}",
                    golden_info.error_code, actual_info.error_code
                ));
            }
            let summary = compare_values(&golden_info.payload, &actual_info.payload, ctx, 20);
            if !summary.is_empty() {
                push_unique(&mut ex.notes, "protocol_error_payload_detail_diff");
            }
            ex.status = "pass".into();
        }
        _ => return ex.fail("unexpected outcome variant"),
    }

    ex.rust_sha256 = Some(stable_sha256(&outcome_hash_value(
        actual_info.outcome,
        &ctx.normalize(&actual_info.payload),
    )));
    ex
}

fn compare_protocol_exchange(
    mut ex: ExchangeReport,
    golden: &Value,
    actual: &Value,
    ctx: &NormalizeContext,
    preset_supported: bool,
) -> ExchangeReport {
    let golden_outcome = analyze_response(golden);
    let actual_outcome = analyze_response(actual);
    ex.golden_outcome = match &golden_outcome {
        Ok(info) => info.outcome.to_string(),
        Err(_) => outcome_of_golden(golden),
    };
    ex.rust_outcome = match &actual_outcome {
        Ok(info) => info.outcome.to_string(),
        Err(_) => "invalid".into(),
    };
    let (Ok(golden_info), Ok(actual_info)) = (golden_outcome, actual_outcome) else {
        return ex.fail("could not analyze protocol response");
    };
    if golden_info.outcome != actual_info.outcome {
        return ex.fail(format!(
            "outcome mismatch: golden {}, rust {}",
            golden_info.outcome, actual_info.outcome
        ));
    }
    if golden_info.outcome == "protocol_error" && golden_info.error_code != actual_info.error_code {
        return ex.fail(format!(
            "JSON-RPC error code mismatch: golden {:?}, rust {:?}",
            golden_info.error_code, actual_info.error_code
        ));
    }
    let summary = compare_values(&golden_info.payload, &actual_info.payload, ctx, 20);
    if !summary.is_empty() {
        push_unique(&mut ex.notes, "protocol_error_message_detail");
    }
    if !preset_supported {
        push_unique(&mut ex.categories, "preset_not_implemented");
        ex.status = "gap".into();
    } else {
        ex.status = "pass".into();
    }
    ex.rust_sha256 = Some(stable_sha256(&outcome_hash_value(
        actual_info.outcome,
        &ctx.normalize(&actual_info.payload),
    )));
    ex
}

fn validate_golden_against_schemas(
    sessions: &[crate::wire::WireSession],
    schemas_path: Option<&std::path::Path>,
    checks: &mut Vec<String>,
    failures: &mut Vec<String>,
) -> Result<(), String> {
    let Some(path) = schemas_path else {
        return Ok(());
    };
    let schemas: Value = read_json(path)?;
    for session in sessions {
        let Some(record) = session
            .records
            .iter()
            .find(|r| r.request.as_ref().and_then(|q| q.method.as_deref()) == Some("tools/list"))
        else {
            continue;
        };
        let golden = record
            .golden_response()?
            .ok_or_else(|| format!("session {} tools/list has no golden response", session.name))?;
        let names = tool_names(&golden).unwrap_or_default();
        let Some(preset_entry) = schemas
            .get("presets")
            .and_then(|presets| presets.get(&session.preset))
        else {
            failures.push(format!(
                "golden fixture mismatch: preset {:?} is missing from golden-mcp-schemas.presets",
                session.preset
            ));
            continue;
        };
        let mut ok = true;
        match preset_entry.get("tool_count").and_then(Value::as_u64) {
            Some(count) => {
                if names.len() as u64 != count {
                    ok = false;
                    failures.push(format!(
                        "golden fixture mismatch: session {} tools/list has {} tools, golden-mcp-schemas says {}",
                        session.name,
                        names.len(),
                        count
                    ));
                }
            }
            None => {
                ok = false;
                failures.push(format!(
                    "golden fixture mismatch: golden-mcp-schemas.presets.{} is missing tool_count",
                    session.preset
                ));
            }
        }
        match preset_entry.get("tool_names").and_then(Value::as_array) {
            Some(items) => {
                let expected: Option<Vec<String>> = items
                    .iter()
                    .map(|item| item.as_str().map(String::from))
                    .collect();
                match expected {
                    Some(mut expected) => {
                        expected.sort();
                        let mut actual_sorted = names.clone();
                        actual_sorted.sort();
                        if expected != actual_sorted {
                            ok = false;
                            failures.push(format!(
                                "golden fixture mismatch: session {} tools/list tool names differ from golden-mcp-schemas",
                                session.name
                            ));
                        }
                    }
                    None => {
                        ok = false;
                        failures.push(format!(
                            "golden fixture mismatch: golden-mcp-schemas.presets.{} tool_names contains a non-string entry",
                            session.preset
                        ));
                    }
                }
            }
            None => {
                ok = false;
                failures.push(format!(
                    "golden fixture mismatch: golden-mcp-schemas.presets.{} is missing tool_names",
                    session.preset
                ));
            }
        }
        if ok {
            checks.push(format!(
                "golden fixture: {} tools/list matches golden-mcp-schemas.presets.{}",
                session.name, session.preset
            ));
        }
    }
    Ok(())
}

fn validate_golden_against_server_contract(
    sessions: &[crate::wire::WireSession],
    contract_path: Option<&std::path::Path>,
    checks: &mut Vec<String>,
    failures: &mut Vec<String>,
) -> Result<(), String> {
    let Some(path) = contract_path else {
        return Ok(());
    };
    let contract: Value = read_json(path)?;
    let identity = contract
        .get("server_identity")
        .ok_or("server-contract.json is missing server_identity")?;
    let mut ok = true;
    let mut checked = 0usize;
    for session in sessions {
        let Some(record) = session
            .records
            .iter()
            .find(|r| r.request.as_ref().and_then(|q| q.method.as_deref()) == Some("initialize"))
        else {
            continue;
        };
        checked += 1;
        let golden = record
            .golden_response()?
            .ok_or_else(|| format!("session {} initialize has no golden response", session.name))?;
        let info = golden
            .pointer("/result/serverInfo")
            .ok_or_else(|| format!("session {} initialize missing serverInfo", session.name))?;
        for field in ["name", "title", "description", "websiteUrl"] {
            let expected = identity.get(field).and_then(Value::as_str);
            let actual = info.get(field).and_then(Value::as_str);
            if expected != actual {
                ok = false;
                failures.push(format!(
                    "golden fixture mismatch: session {} initialize serverInfo.{field} {actual:?} != server-contract.server_identity.{field} {expected:?}",
                    session.name
                ));
            }
        }
    }
    if checked == 0 {
        ok = false;
        failures.push(
            "golden fixture mismatch: no initialize records found for server-contract validation"
                .into(),
        );
    }
    if ok {
        checks.push(
            "golden fixture: initialize serverInfo matches server-contract.server_identity".into(),
        );
    }
    let supported = contract
        .pointer("/protocol/protocol_version/supported_by_sdk_1_32_2")
        .and_then(Value::as_array)
        .map(|versions| versions.iter().any(|v| v == "2024-11-05"))
        .unwrap_or(false);
    if supported {
        checks.push(
            "server-contract: supported protocol versions include the captured 2024-11-05".into(),
        );
    } else {
        failures.push(
            "server-contract.json protocol.protocol_version.supported_by_sdk_1_32_2 does not list 2024-11-05".into(),
        );
    }
    Ok(())
}

fn baseline_drift(expected: &ReplayBaseline, actual: &ReplayBaseline) -> Vec<String> {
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

pub fn read_json<T: for<'de> Deserialize<'de>>(path: &std::path::Path) -> Result<T, String> {
    let raw =
        fs::read_to_string(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("invalid JSON in {}: {e}", path.display()))
}

pub fn write_pretty_json<T: Serialize>(path: &std::path::Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
    }
    let rendered =
        serde_json::to_string_pretty(value).map_err(|e| format!("failed to serialize: {e}"))?;
    fs::write(path, format!("{rendered}\n"))
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

fn ellipsize(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let truncated: String = text.chars().take(max_chars).collect();
        format!("{truncated}…")
    }
}

/// Human-readable summary of a replay report.
pub fn format_replay_summary(report: &ReplayReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Golden-wire replay: {} ({} exchanges: {} pass, {} gap, {} fail)\n",
        if report.gate.passed { "PASS" } else { "FAIL" },
        report.summary.total_exchanges,
        report.summary.passes,
        report.summary.gaps,
        report.summary.failures
    ));
    out.push_str(&format!(
        "  rust version: {:?}; rust tools ({}): {}\n",
        report.rust_version,
        report.summary.rust_tools.len(),
        report.summary.rust_tools.join(", ")
    ));
    out.push_str(&format!(
        "  golden: {} records / {} sessions; fixture indexed {} files, {} symbols, {} edges ({} unsupported)\n",
        report.golden.records,
        report.golden.sessions.len(),
        report.fixture.files_indexed,
        report.fixture.symbols_indexed,
        report.fixture.edges_inserted,
        report.fixture.files_unsupported
    ));
    out.push_str(&format!(
        "  unsupported tool(s) in golden standard surface ({}): {}\n",
        report.summary.unsupported_tools.len(),
        report.summary.unsupported_tools.join(", ")
    ));
    if !report.summary.gap_counts.is_empty() {
        let gaps: Vec<String> = report
            .summary
            .gap_counts
            .iter()
            .map(|(category, count)| format!("{category}={count}"))
            .collect();
        out.push_str(&format!("  gap categories: {}\n", gaps.join(", ")));
    }
    for failure in &report.gate.failures {
        out.push_str(&format!("  FAILURE: {failure}\n"));
    }
    for session in &report.sessions {
        if let Some(failure) = &session.failure {
            out.push_str(&format!("  session {} failure: {failure}\n", session.name));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::TempDir;

    fn tools_list_session(preset: &str, tool_names: &[&str]) -> crate::wire::WireSession {
        let tools: Vec<Value> = tool_names
            .iter()
            .map(|name| json!({ "name": name }))
            .collect();
        let golden = json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": tools}}).to_string();
        let record = WireRecord {
            schema: Some(crate::wire::WIRE_SCHEMA.into()),
            session: "s".into(),
            transport: "stdio".into(),
            preset: preset.into(),
            seq: 1,
            kind: "request_response".into(),
            timing_ms: None,
            request: Some(crate::wire::WireRequest {
                method: Some("tools/list".into()),
                id: Some(json!(1)),
                params: Some(json!({})),
                raw: None,
            }),
            response: Some(crate::wire::WireResponse {
                id: Some(json!(1)),
                raw: Some(golden),
                transport: None,
            }),
            response_http: None,
            parsed: None,
            after_seq: None,
        };
        crate::wire::WireSession {
            name: "s".into(),
            transport: "stdio".into(),
            preset: preset.into(),
            records: vec![record],
        }
    }

    #[test]
    fn schema_validation_rejects_missing_preset_and_accepts_match() {
        let temp = TempDir::new("schema-test").unwrap();
        let sessions = vec![tools_list_session("standard", &["search", "get_symbol"])];

        let missing = temp.path().join("missing.json");
        std::fs::write(&missing, r#"{"presets":{}}"#).unwrap();
        let mut checks = Vec::new();
        let mut failures = Vec::new();
        validate_golden_against_schemas(&sessions, Some(&missing), &mut checks, &mut failures)
            .unwrap();
        assert!(checks.is_empty(), "{checks:?}");
        assert!(
            failures
                .iter()
                .any(|failure| failure.contains("missing from golden-mcp-schemas.presets")),
            "{failures:?}"
        );

        let partial = temp.path().join("partial.json");
        std::fs::write(&partial, r#"{"presets":{"standard":{"tool_count":2}}}"#).unwrap();
        let mut checks = Vec::new();
        let mut failures = Vec::new();
        validate_golden_against_schemas(&sessions, Some(&partial), &mut checks, &mut failures)
            .unwrap();
        assert!(checks.is_empty());
        assert!(
            failures
                .iter()
                .any(|failure| failure.contains("missing tool_names")),
            "{failures:?}"
        );

        let good = temp.path().join("good.json");
        std::fs::write(
            &good,
            r#"{"presets":{"standard":{"tool_count":2,"tool_names":["get_symbol","search"]}}}"#,
        )
        .unwrap();
        let mut checks = Vec::new();
        let mut failures = Vec::new();
        validate_golden_against_schemas(&sessions, Some(&good), &mut checks, &mut failures)
            .unwrap();
        assert!(failures.is_empty(), "{failures:?}");
        assert_eq!(checks.len(), 1);
    }
}
