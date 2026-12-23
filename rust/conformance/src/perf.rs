// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Performance gate: cold/incremental indexing, query latency and RSS measured
//! for the Rust binary and the TypeScript baseline on the same generated corpus
//! (copies of the shared fixture repo), evaluated against thresholds derived
//! from the migration research gate (`docs/rust-rewrite.md` §9).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::mcp::McpServer;
use crate::paths::{
    copy_dir_recursive, default_perf_thresholds, default_shared_repo, process_rss_bytes,
    run_command, TempDir,
};
use crate::replay::{read_json, write_pretty_json};

pub const REPORT_SCHEMA: &str = "trace-mcp.perf-report.v1";
pub const THRESHOLDS_SCHEMA: &str = "trace-mcp.perf-gate.v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorpusSpec {
    pub copies: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuerySpec {
    pub tool: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thresholds {
    /// Minimum Rust/TS cold-index speedup (research gate: ≥1.5×, target 2×).
    pub cold_index_speedup_min: f64,
    /// Minimum Rust/TS incremental-index speedup (research gate: ≥1.5×).
    pub incremental_index_speedup_min: f64,
    /// Minimum Rust/TS query p50 speedup (research: 1.1–1.8× realistic).
    pub query_p50_speedup_min: f64,
    /// Maximum Rust/TS server RSS ratio (research gate: core RSS ≤50%).
    pub server_rss_ratio_max: f64,
    /// Maximum Rust/TS server peak RSS ratio (measured with `ru_maxrss`).
    #[serde(default = "default_server_peak_rss_ratio_max")]
    pub server_peak_rss_ratio_max: f64,
    /// Absolute sanity budget on the generated fixture (CI safe, generous).
    pub cold_index_max_ms: f64,
    pub incremental_index_max_ms: f64,
    pub query_p95_max_ms: f64,
    pub server_rss_max_mb: f64,
    /// Absolute budget for the Rust server's lifetime peak RSS.
    #[serde(default = "default_server_peak_rss_max_mb")]
    pub server_peak_rss_max_mb: f64,
}

fn default_server_peak_rss_ratio_max() -> f64 {
    0.5
}

fn default_server_peak_rss_max_mb() -> f64 {
    128.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerfThresholds {
    pub schema: String,
    pub fixture: String,
    pub corpus: CorpusSpec,
    pub runs: usize,
    pub queries_per_run: usize,
    pub query: QuerySpec,
    pub thresholds: Thresholds,
}

#[derive(Debug, Clone)]
pub struct PerfOptions {
    pub rust_bin: PathBuf,
    pub ts_cli: Option<PathBuf>,
    pub fixture: PathBuf,
    pub thresholds_path: PathBuf,
    pub report: Option<PathBuf>,
    pub runs: Option<usize>,
    pub corpus_copies: Option<usize>,
    pub require_ts: bool,
    pub timeout: Duration,
    pub keep_temp: bool,
}

impl PerfOptions {
    pub fn defaults(rust_bin: PathBuf) -> Self {
        Self {
            rust_bin,
            ts_cli: None,
            fixture: default_shared_repo(),
            thresholds_path: default_perf_thresholds(),
            report: None,
            runs: None,
            corpus_copies: None,
            require_ts: false,
            timeout: Duration::from_secs(120),
            keep_temp: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct RuntimeMetrics {
    #[serde(default)]
    pub cold_index_runs_ms: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cold_index_median_ms: Option<f64>,
    /// Peak RSS across cold index runs (`getrusage` `ru_maxrss`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub cold_index_rss_bytes: Option<u64>,
    #[serde(default)]
    pub incremental_index_runs_ms: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub incremental_index_median_ms: Option<f64>,
    /// Peak RSS across incremental index runs (`getrusage` `ru_maxrss`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub incremental_index_rss_bytes: Option<u64>,
    #[serde(default)]
    pub query_samples_ms: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub query_p50_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub query_p95_ms: Option<f64>,
    /// Post-query server RSS (`ps -o rss=`, sampled right after the last query).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub server_rss_bytes: Option<u64>,
    /// True lifetime peak RSS of the server process (`getrusage` `ru_maxrss`).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub server_peak_rss_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PerfCheck {
    pub name: String,
    /// `pass`, `fail`, or `skipped`.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub actual: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub threshold: Option<f64>,
    pub unit: String,
    pub detail: String,
}

impl PerfCheck {
    pub fn passed(&self) -> bool {
        self.status == "pass"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PerfGate {
    pub passed: bool,
    pub ts_available: bool,
    #[serde(default)]
    pub failures: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerfReport {
    pub schema: String,
    pub fixture: String,
    pub corpus_copies: usize,
    pub corpus_files: usize,
    pub runs: usize,
    pub query_calls: usize,
    pub thresholds: PerfThresholds,
    pub rust: RuntimeMetrics,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ts: Option<RuntimeMetrics>,
    pub checks: Vec<PerfCheck>,
    pub gate: PerfGate,
}

pub fn default_thresholds() -> PerfThresholds {
    PerfThresholds {
        schema: THRESHOLDS_SCHEMA.into(),
        fixture: "fixtures/wp-l/shared-repo".into(),
        corpus: CorpusSpec { copies: 20 },
        runs: 3,
        queries_per_run: 12,
        query: QuerySpec {
            tool: "search".into(),
            arguments: json!({ "query": "AuthService", "limit": 10 }),
        },
        thresholds: Thresholds {
            cold_index_speedup_min: 1.5,
            incremental_index_speedup_min: 1.5,
            query_p50_speedup_min: 1.0,
            server_rss_ratio_max: 0.5,
            server_peak_rss_ratio_max: 0.5,
            cold_index_max_ms: 15_000.0,
            incremental_index_max_ms: 5_000.0,
            query_p95_max_ms: 250.0,
            server_rss_max_mb: 128.0,
            server_peak_rss_max_mb: 128.0,
        },
    }
}

pub fn execute_perf(options: &PerfOptions) -> Result<PerfReport, String> {
    let mut thresholds: PerfThresholds = read_json(&options.thresholds_path)?;
    if thresholds.schema != THRESHOLDS_SCHEMA {
        return Err(format!(
            "unexpected perf thresholds schema {:?} in {}",
            thresholds.schema,
            options.thresholds_path.display()
        ));
    }
    if let Some(runs) = options.runs {
        thresholds.runs = runs.max(1);
    }
    if let Some(copies) = options.corpus_copies {
        thresholds.corpus.copies = copies.max(1);
    }
    if thresholds.runs == 0 {
        return Err("thresholds.runs must be > 0".into());
    }
    if thresholds.queries_per_run == 0 {
        return Err("thresholds.queries_per_run must be > 0".into());
    }
    if options.ts_cli.is_none() && options.require_ts {
        return Err(
            "TypeScript CLI unavailable: set TRACE_TS_CLI or pass --ts-cli (required by --require-ts)"
                .into(),
        );
    }

    let mut temp = TempDir::new("perf")?;
    if options.keep_temp {
        temp.keep();
    }
    let rust_corpus = temp.path().join("rust-corpus");
    let ts_corpus = temp.path().join("ts-corpus");
    let copies = thresholds.corpus.copies;
    build_corpus(&options.fixture, &rust_corpus, copies)?;
    build_corpus(&options.fixture, &ts_corpus, copies)?;
    let corpus_files = count_files(&rust_corpus)?;

    let rust = measure_rust(options, &rust_corpus, &thresholds, temp.path())?;
    let ts = if let Some(ts_cli) = &options.ts_cli {
        Some(measure_ts(
            options,
            ts_cli,
            &ts_corpus,
            &thresholds,
            temp.path(),
        )?)
    } else {
        None
    };

    let (checks, failures) = evaluate_checks(&thresholds, &rust, ts.as_ref());
    let report = PerfReport {
        schema: REPORT_SCHEMA.into(),
        fixture: thresholds.fixture.clone(),
        corpus_copies: copies,
        corpus_files,
        runs: thresholds.runs,
        query_calls: thresholds.queries_per_run,
        thresholds: thresholds.clone(),
        rust,
        ts,
        checks,
        gate: PerfGate {
            passed: failures.is_empty(),
            ts_available: report_has_ts(&options.ts_cli),
            failures,
        },
    };
    if let Some(report_path) = &options.report {
        write_pretty_json(report_path, &report)?;
    }
    Ok(report)
}

fn report_has_ts(ts_cli: &Option<PathBuf>) -> bool {
    ts_cli.is_some()
}

fn build_corpus(fixture: &Path, corpus: &Path, copies: usize) -> Result<(), String> {
    fs::create_dir_all(corpus)
        .map_err(|e| format!("failed to create corpus {}: {e}", corpus.display()))?;
    fs::write(
        corpus.join("package.json"),
        "{\n  \"name\": \"trace-mcp-perf-corpus\",\n  \"private\": true\n}\n",
    )
    .map_err(|e| format!("failed to write corpus package.json: {e}"))?;
    let entries = fs::read_dir(fixture)
        .map_err(|e| format!("failed to read fixture {}: {e}", fixture.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read fixture entry: {e}"))?;
        let name = entry.file_name();
        if name == "package.json" {
            continue; // single root marker for the generated workspace
        }
        let source = entry.path();
        for index in 0..copies {
            let target = corpus.join(format!("copy_{index:03}")).join(&name);
            let file_type = entry
                .file_type()
                .map_err(|e| format!("failed to stat {}: {e}", source.display()))?;
            if file_type.is_dir() {
                copy_dir_recursive(&source, &target)?;
            } else if file_type.is_file() {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
                }
                fs::copy(&source, &target).map_err(|e| {
                    format!(
                        "failed to copy {} -> {}: {e}",
                        source.display(),
                        target.display()
                    )
                })?;
            }
        }
    }
    Ok(())
}

fn count_files(root: &Path) -> Result<usize, String> {
    let mut count = 0usize;
    let entries =
        fs::read_dir(root).map_err(|e| format!("failed to read {}: {e}", root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read entry: {e}"))?;
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to stat {}: {e}", entry.path().display()))?;
        if file_type.is_dir() {
            count += count_files(&entry.path())?;
        } else if file_type.is_file() {
            count += 1;
        }
    }
    Ok(count)
}

fn measure_rust(
    options: &PerfOptions,
    corpus: &Path,
    thresholds: &PerfThresholds,
    temp: &Path,
) -> Result<RuntimeMetrics, String> {
    let mut metrics = RuntimeMetrics::default();
    let corpus_str = corpus.to_string_lossy().to_string();
    let mut cold_peak_rss: Vec<u64> = Vec::new();
    let mut incremental_peak_rss: Vec<u64> = Vec::new();
    let changed_file = changed_file_path(corpus)?;
    // Keep the Rust perf run hermetic: empty data dir + dead daemon port so
    // `serve --stdio` measures the local backend instead of a live proxy.
    let home = temp.join("rust-home");
    std::fs::create_dir_all(&home)
        .map_err(|e| format!("failed to create {}: {e}", home.display()))?;

    for run in 0..thresholds.runs {
        let db = temp.join(format!("rust-run-{run}.db"));
        for suffix in ["", "-wal", "-shm"] {
            let _ = fs::remove_file(format!("{}{suffix}", db.display()));
        }
        let db_str = db.to_string_lossy().to_string();

        let mut cold = Command::new(&options.rust_bin);
        cold.args(["index", &corpus_str, "--db", &db_str, "--json"])
            .env("TRACE_MCP_DATA_DIR", &home)
            .env("TRACE_MCP_NO_DAEMON", "1")
            .env("TRACE_MCP_DAEMON_PORT", "3796")
            .env("NO_COLOR", "1");
        let output = run_command(&mut cold, options.timeout)?;
        if !output.status.success() {
            return Err(format!(
                "rust cold index failed: {}{}",
                output.stdout, output.stderr
            ));
        }
        validate_index_json(&output.stdout, "rust cold index")?;
        if let Some(rss) = output.peak_rss_bytes {
            cold_peak_rss.push(rss);
        }
        metrics.cold_index_runs_ms.push(ms(output.duration));

        append_incremental_marker(&changed_file, &format!("rust run {run}"))?;
        let mut inc = Command::new(&options.rust_bin);
        inc.args(["index", &corpus_str, "--db", &db_str, "--json"])
            .env("TRACE_MCP_DATA_DIR", &home)
            .env("TRACE_MCP_NO_DAEMON", "1")
            .env("TRACE_MCP_DAEMON_PORT", "3796")
            .env("NO_COLOR", "1");
        let output = run_command(&mut inc, options.timeout)?;
        if !output.status.success() {
            return Err(format!(
                "rust incremental index failed: {}{}",
                output.stdout, output.stderr
            ));
        }
        let report = validate_index_json(&output.stdout, "rust incremental index")?;
        let indexed = report["files_indexed"].as_u64().unwrap_or(0);
        if indexed == 0 {
            return Err(
                "rust incremental index did not pick up the changed file (files_indexed=0)".into(),
            );
        }
        if let Some(rss) = output.peak_rss_bytes {
            incremental_peak_rss.push(rss);
        }
        metrics.incremental_index_runs_ms.push(ms(output.duration));
    }

    let version_out = run_command(
        Command::new(&options.rust_bin).arg("--version"),
        Duration::from_secs(30),
    )?;
    if version_out.status.success() {
        metrics.version = Some(version_out.stdout.trim().to_string());
    }

    let last_db = temp.join(format!("rust-run-{}.db", thresholds.runs - 1));
    let db_str = last_db.to_string_lossy().to_string();
    let mut cmd = Command::new(&options.rust_bin);
    cmd.args(["serve", "--stdio", "--root", &corpus_str, "--db", &db_str])
        .current_dir(corpus)
        .env("TRACE_MCP_DATA_DIR", &home)
        .env("TRACE_MCP_NO_DAEMON", "1")
        .env("TRACE_MCP_DAEMON_PORT", "3796")
        .env("NO_COLOR", "1");
    let query_metrics = measure_queries(cmd, thresholds, "rust[perf]", options.timeout)?;
    metrics.query_samples_ms = query_metrics.samples_ms;
    metrics.server_rss_bytes = query_metrics.server_rss_bytes;
    metrics.server_peak_rss_bytes = query_metrics.server_peak_rss_bytes;
    if metrics.version.is_none() {
        metrics.version = query_metrics.version;
    }
    metrics.cold_index_median_ms = median(&metrics.cold_index_runs_ms);
    metrics.incremental_index_median_ms = median(&metrics.incremental_index_runs_ms);
    metrics.query_p50_ms = median(&metrics.query_samples_ms);
    metrics.query_p95_ms = percentile(&metrics.query_samples_ms, 0.95);
    metrics.cold_index_rss_bytes = cold_peak_rss.into_iter().max();
    metrics.incremental_index_rss_bytes = incremental_peak_rss.into_iter().max();
    Ok(metrics)
}

fn measure_ts(
    options: &PerfOptions,
    ts_cli: &Path,
    corpus: &Path,
    thresholds: &PerfThresholds,
    temp: &Path,
) -> Result<RuntimeMetrics, String> {
    let mut metrics = RuntimeMetrics::default();
    let changed_file = changed_file_path(corpus)?;
    let mut cold_peak_rss: Vec<u64> = Vec::new();
    let mut incremental_peak_rss: Vec<u64> = Vec::new();
    let mut last_home = None;

    let version_out = run_command(
        Command::new("node").arg(ts_cli).arg("--version"),
        Duration::from_secs(30),
    )?;
    if version_out.status.success() {
        metrics.version = Some(version_out.stdout.trim().to_string());
    }

    for run in 0..thresholds.runs {
        let home = temp.join(format!("ts-home-{run}"));
        fs::create_dir_all(&home)
            .map_err(|e| format!("failed to create {}: {e}", home.display()))?;

        let mut cold = Command::new("node");
        cold.arg(ts_cli)
            .args(["add", "--force", "."])
            .current_dir(corpus)
            .env("TRACE_MCP_DATA_DIR", &home)
            .env("TRACE_MCP_NO_DAEMON", "1")
            .env("NO_COLOR", "1");
        let output = run_command(&mut cold, options.timeout)?;
        if !output.status.success() {
            return Err(format!(
                "ts cold index failed: {}{}",
                tail(&output.stdout, 500),
                tail(&output.stderr, 500)
            ));
        }
        if let Some(rss) = output.peak_rss_bytes {
            cold_peak_rss.push(rss);
        }
        metrics.cold_index_runs_ms.push(ms(output.duration));

        append_incremental_marker(&changed_file, &format!("ts run {run}"))?;
        let mut inc = Command::new("node");
        inc.arg(ts_cli)
            .args(["index", "."])
            .current_dir(corpus)
            .env("TRACE_MCP_DATA_DIR", &home)
            .env("TRACE_MCP_NO_DAEMON", "1")
            .env("NO_COLOR", "1");
        let output = run_command(&mut inc, options.timeout)?;
        if !output.status.success() {
            return Err(format!(
                "ts incremental index failed: {}{}",
                tail(&output.stdout, 500),
                tail(&output.stderr, 500)
            ));
        }
        if let Some(rss) = output.peak_rss_bytes {
            incremental_peak_rss.push(rss);
        }
        metrics.incremental_index_runs_ms.push(ms(output.duration));
        last_home = Some(home);
    }

    let home = last_home.ok_or("ts perf runs produced no data directory")?;
    let mut cmd = Command::new("node");
    cmd.arg(ts_cli)
        .args(["serve", "--preset", "standard"])
        .current_dir(corpus)
        .env("TRACE_MCP_DATA_DIR", &home)
        .env("TRACE_MCP_NO_DAEMON", "1")
        .env("TRACE_MCP_DAEMON_PORT", "3796")
        .env("TRACE_MCP_ALLOW_EPHEMERAL_DAEMON", "1")
        .env("NO_COLOR", "1");
    let query_metrics = measure_queries(cmd, thresholds, "ts[perf]", options.timeout)?;
    metrics.query_samples_ms = query_metrics.samples_ms;
    metrics.server_rss_bytes = query_metrics.server_rss_bytes;
    metrics.server_peak_rss_bytes = query_metrics.server_peak_rss_bytes;
    if metrics.version.is_none() {
        metrics.version = query_metrics.version;
    }
    metrics.cold_index_median_ms = median(&metrics.cold_index_runs_ms);
    metrics.incremental_index_median_ms = median(&metrics.incremental_index_runs_ms);
    metrics.query_p50_ms = median(&metrics.query_samples_ms);
    metrics.query_p95_ms = percentile(&metrics.query_samples_ms, 0.95);
    metrics.cold_index_rss_bytes = cold_peak_rss.into_iter().max();
    metrics.incremental_index_rss_bytes = incremental_peak_rss.into_iter().max();
    Ok(metrics)
}

struct QueryMetrics {
    samples_ms: Vec<f64>,
    server_rss_bytes: Option<u64>,
    server_peak_rss_bytes: Option<u64>,
    version: Option<String>,
}

fn measure_queries(
    cmd: Command,
    thresholds: &PerfThresholds,
    label: &str,
    timeout: Duration,
) -> Result<QueryMetrics, String> {
    let mut server = McpServer::spawn(cmd, label)?;
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "trace-conformance-perf", "version": "1.0" }
        }
    });
    let init_response = server.request(&init, timeout)?;
    let version = init_response
        .pointer("/result/serverInfo/version")
        .and_then(Value::as_str)
        .map(String::from);
    server.notify("notifications/initialized", Some(json!({})))?;
    let tools = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} });
    server.request(&tools, timeout)?;

    // Warm up the query path before sampling.
    for _ in 0..2 {
        let request = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": thresholds.query.tool, "arguments": thresholds.query.arguments.clone() }
        });
        let response = server.request(&request, timeout)?;
        ensure_tool_success(&response, label)?;
    }

    let mut samples = Vec::new();
    for index in 0..thresholds.queries_per_run {
        let request = json!({
            "jsonrpc": "2.0",
            "id": 100 + index as u64,
            "method": "tools/call",
            "params": { "name": thresholds.query.tool, "arguments": thresholds.query.arguments.clone() }
        });
        let started = Instant::now();
        let response = server.request(&request, timeout)?;
        samples.push(ms(started.elapsed()));
        ensure_tool_success(&response, label)?;
    }
    let rss = process_rss_bytes(server.pid());
    let shutdown = server.shutdown(Duration::from_secs(5));
    if shutdown.timed_out {
        return Err(format!("{label}: server did not exit after stdin close"));
    }
    if let Some(status) = shutdown.status {
        if !status.success() {
            return Err(format!(
                "{label}: server exited with {status}: {}",
                tail(&shutdown.stderr, 400)
            ));
        }
    }
    Ok(QueryMetrics {
        samples_ms: samples,
        server_rss_bytes: rss,
        server_peak_rss_bytes: shutdown.peak_rss_bytes,
        version,
    })
}

fn ensure_tool_success(response: &Value, label: &str) -> Result<(), String> {
    if response.get("result").is_none() {
        return Err(format!("{label}: query returned no result: {response}"));
    }
    if response
        .pointer("/result/isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(format!("{label}: query returned isError=true: {response}"));
    }
    Ok(())
}

fn validate_index_json(stdout: &str, label: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("{label}: invalid JSON report: {e}"))?;
    if value.get("files_indexed").and_then(Value::as_u64).is_none() {
        return Err(format!("{label}: index report missing files_indexed"));
    }
    Ok(value)
}

fn changed_file_path(corpus: &Path) -> Result<PathBuf, String> {
    let path = corpus.join("copy_000/src/auth.ts");
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!(
            "expected fixture file missing in generated corpus: {}",
            path.display()
        ))
    }
}

fn append_incremental_marker(path: &Path, label: &str) -> Result<(), String> {
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|e| format!("failed to open {} for append: {e}", path.display()))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    writeln!(file, "\n// perf-gate incremental marker: {label} {nanos}")
        .map_err(|e| format!("failed to append incremental marker: {e}"))
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        Some((sorted[mid - 1] + sorted[mid]) / 2.0)
    } else {
        Some(sorted[mid])
    }
}

pub fn percentile(values: &[f64], p: f64) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let rank = ((p.clamp(0.0, 1.0)) * sorted.len() as f64).ceil() as usize;
    let index = rank.saturating_sub(1).min(sorted.len() - 1);
    Some(sorted[index])
}

/// Evaluate all threshold checks and return `(checks, failure messages)`.
pub fn evaluate_checks(
    thresholds: &PerfThresholds,
    rust: &RuntimeMetrics,
    ts: Option<&RuntimeMetrics>,
) -> (Vec<PerfCheck>, Vec<String>) {
    let t = &thresholds.thresholds;
    let mut checks = Vec::new();
    let mut failures = Vec::new();

    let mut absolute = |name: &str, actual: Option<f64>, max: f64, unit: &str| match actual {
        Some(actual) => {
            let passed = actual <= max;
            if !passed {
                failures.push(format!(
                    "{name}: actual {actual:.2}{unit} > threshold {max:.2}{unit}"
                ));
            }
            checks.push(PerfCheck {
                name: name.to_string(),
                status: if passed { "pass" } else { "fail" }.into(),
                actual: Some(round3(actual)),
                threshold: Some(max),
                unit: unit.to_string(),
                detail: format!("{actual:.2}{unit} <= {max:.2}{unit}"),
            });
        }
        None => {
            failures.push(format!(
                "{name}: metric unavailable (threshold {max:.2}{unit})"
            ));
            checks.push(PerfCheck {
                name: name.to_string(),
                status: "fail".into(),
                actual: None,
                threshold: Some(max),
                unit: unit.to_string(),
                detail: "metric unavailable".into(),
            });
        }
    };
    absolute(
        "cold_index_max_ms",
        rust.cold_index_median_ms,
        t.cold_index_max_ms,
        "ms",
    );
    absolute(
        "incremental_index_max_ms",
        rust.incremental_index_median_ms,
        t.incremental_index_max_ms,
        "ms",
    );
    absolute(
        "query_p95_max_ms",
        rust.query_p95_ms,
        t.query_p95_max_ms,
        "ms",
    );
    absolute(
        "server_rss_max_mb",
        rust.server_rss_bytes
            .map(|bytes| bytes as f64 / (1024.0 * 1024.0)),
        t.server_rss_max_mb,
        "MB",
    );
    absolute(
        "server_peak_rss_max_mb",
        rust.server_peak_rss_bytes
            .map(|bytes| bytes as f64 / (1024.0 * 1024.0)),
        t.server_peak_rss_max_mb,
        "MB",
    );

    // Ratio gates require a measured TS baseline.
    let mut ratio_check = |name: &str,
                           rust_value: Option<f64>,
                           ts_value: Option<f64>,
                           min_speedup: Option<f64>,
                           max_ratio: Option<f64>,
                           unit: &str| {
        if ts.is_none() {
            checks.push(PerfCheck {
                name: name.to_string(),
                status: "skipped".into(),
                actual: None,
                threshold: min_speedup.or(max_ratio),
                unit: unit.to_string(),
                detail:
                    "TS CLI baseline unavailable (set TRACE_TS_CLI or pass --ts-cli to enforce)"
                        .into(),
            });
            return;
        }
        let (Some(rust_v), Some(ts_v)) = (rust_value, ts_value) else {
            failures.push(format!(
                "{name}: metric unavailable (TS {} / Rust {} measurement missing)",
                if ts_value.is_some() {
                    "present"
                } else {
                    "missing"
                },
                if rust_value.is_some() {
                    "present"
                } else {
                    "missing"
                },
            ));
            checks.push(PerfCheck {
                name: name.to_string(),
                status: "fail".into(),
                actual: None,
                threshold: min_speedup.or(max_ratio),
                unit: unit.to_string(),
                detail: "metric unavailable".into(),
            });
            return;
        };
        if let Some(min) = min_speedup {
            let speedup = if rust_v > 0.0 { ts_v / rust_v } else { 0.0 };
            let passed = speedup >= min;
            if !passed {
                failures.push(format!(
                    "{name}: actual {speedup:.2}x < threshold {min:.2}x"
                ));
            }
            checks.push(PerfCheck {
                name: name.to_string(),
                status: if passed { "pass" } else { "fail" }.into(),
                actual: Some(round3(speedup)),
                threshold: Some(min),
                unit: "x".into(),
                detail: format!(
                    "TS {ts_v:.2}{unit} / Rust {rust_v:.2}{unit} = {speedup:.2}x (min {min:.2}x)"
                ),
            });
        } else if let Some(max) = max_ratio {
            let ratio = if ts_v > 0.0 {
                rust_v / ts_v
            } else {
                f64::INFINITY
            };
            let passed = ratio <= max;
            if !passed {
                failures.push(format!("{name}: actual {ratio:.3} > threshold {max:.3}"));
            }
            checks.push(PerfCheck {
                name: name.to_string(),
                status: if passed { "pass" } else { "fail" }.into(),
                actual: Some(round3(ratio)),
                threshold: Some(max),
                unit: "ratio".into(),
                detail: format!(
                    "Rust {rust_v:.2}{unit} / TS {ts_v:.2}{unit} = {ratio:.3} (max {max:.3})"
                ),
            });
        }
    };
    ratio_check(
        "cold_index_speedup",
        rust.cold_index_median_ms,
        ts.and_then(|m| m.cold_index_median_ms),
        Some(t.cold_index_speedup_min),
        None,
        "ms",
    );
    ratio_check(
        "incremental_index_speedup",
        rust.incremental_index_median_ms,
        ts.and_then(|m| m.incremental_index_median_ms),
        Some(t.incremental_index_speedup_min),
        None,
        "ms",
    );
    ratio_check(
        "query_p50_speedup",
        rust.query_p50_ms,
        ts.and_then(|m| m.query_p50_ms),
        Some(t.query_p50_speedup_min),
        None,
        "ms",
    );
    ratio_check(
        "server_rss_ratio",
        rust.server_rss_bytes.map(|b| b as f64),
        ts.and_then(|m| m.server_rss_bytes).map(|b| b as f64),
        None,
        Some(t.server_rss_ratio_max),
        "B",
    );
    ratio_check(
        "server_peak_rss_ratio",
        rust.server_peak_rss_bytes.map(|b| b as f64),
        ts.and_then(|m| m.server_peak_rss_bytes).map(|b| b as f64),
        None,
        Some(t.server_peak_rss_ratio_max),
        "B",
    );

    (checks, failures)
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn tail(text: &str, chars: usize) -> String {
    let count = text.chars().count();
    if count <= chars {
        return text.to_string();
    }
    text.chars().skip(count - chars).collect()
}

pub fn format_perf_summary(report: &PerfReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Perf gate: {} (fixture {}, {} copies / {} files, runs={}, queries={})\n",
        if report.gate.passed { "PASS" } else { "FAIL" },
        report.fixture,
        report.corpus_copies,
        report.corpus_files,
        report.runs,
        report.query_calls
    ));
    let fmt_ms = |v: Option<f64>| {
        v.map(|x| format!("{x:.2} ms"))
            .unwrap_or_else(|| "n/a".into())
    };
    let fmt_mb = |v: Option<u64>| {
        v.map(|b| format!("{:.2} MB", b as f64 / (1024.0 * 1024.0)))
            .unwrap_or_else(|| "n/a".into())
    };
    out.push_str(&format!(
        "  Rust: cold {} (peak {}), incremental {} (peak {}), query p50 {} p95 {}, server RSS {} (post-query) / {} (peak), version {:?}\n",
        fmt_ms(report.rust.cold_index_median_ms),
        fmt_mb(report.rust.cold_index_rss_bytes),
        fmt_ms(report.rust.incremental_index_median_ms),
        fmt_mb(report.rust.incremental_index_rss_bytes),
        fmt_ms(report.rust.query_p50_ms),
        fmt_ms(report.rust.query_p95_ms),
        fmt_mb(report.rust.server_rss_bytes),
        fmt_mb(report.rust.server_peak_rss_bytes),
        report.rust.version
    ));
    if let Some(ts) = &report.ts {
        out.push_str(&format!(
            "  TS:   cold {} (peak {}), incremental {} (peak {}), query p50 {} p95 {}, server RSS {} (post-query) / {} (peak), version {:?}\n",
            fmt_ms(ts.cold_index_median_ms),
            fmt_mb(ts.cold_index_rss_bytes),
            fmt_ms(ts.incremental_index_median_ms),
            fmt_mb(ts.incremental_index_rss_bytes),
            fmt_ms(ts.query_p50_ms),
            fmt_ms(ts.query_p95_ms),
            fmt_mb(ts.server_rss_bytes),
            fmt_mb(ts.server_peak_rss_bytes),
            ts.version
        ));
    } else {
        out.push_str(
            "  TS:   baseline not measured (set TRACE_TS_CLI or --ts-cli for ratio gates)\n",
        );
    }
    for check in &report.checks {
        out.push_str(&format!(
            "  [{}] {}: {}\n",
            check.status, check.name, check.detail
        ));
    }
    for failure in &report.gate.failures {
        out.push_str(&format!("  FAILURE: {failure}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_metrics(cold: f64, inc: f64, p50: f64, rss_mb: f64) -> RuntimeMetrics {
        let bytes = (rss_mb * 1024.0 * 1024.0) as u64;
        RuntimeMetrics {
            cold_index_runs_ms: vec![cold],
            cold_index_median_ms: Some(cold),
            cold_index_rss_bytes: Some(bytes),
            incremental_index_runs_ms: vec![inc],
            incremental_index_median_ms: Some(inc),
            incremental_index_rss_bytes: Some(bytes),
            query_samples_ms: vec![p50],
            query_p50_ms: Some(p50),
            query_p95_ms: Some(p50),
            server_rss_bytes: Some(bytes),
            server_peak_rss_bytes: Some(bytes),
            ..Default::default()
        }
    }

    #[test]
    fn median_and_percentile_are_deterministic() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), Some(2.5));
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0, 5.0], 0.95), Some(5.0));
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0, 5.0], 0.5), Some(3.0));
    }

    #[test]
    fn ratio_and_absolute_gates_pass_on_fast_rust() {
        let thresholds = default_thresholds();
        let rust = sample_metrics(200.0, 20.0, 0.5, 10.0);
        let ts = sample_metrics(800.0, 500.0, 4.0, 180.0);
        let (checks, failures) = evaluate_checks(&thresholds, &rust, Some(&ts));
        assert!(failures.is_empty(), "{failures:?}");
        assert!(checks.iter().all(|c| c.status == "pass"));
        let cold = checks
            .iter()
            .find(|c| c.name == "cold_index_speedup")
            .unwrap();
        assert_eq!(cold.actual, Some(4.0));
    }

    #[test]
    fn missing_metrics_fail_gate_instead_of_silently_passing() {
        let thresholds = default_thresholds();
        let empty = RuntimeMetrics::default();
        let (checks, failures) = evaluate_checks(&thresholds, &empty, None);
        for name in [
            "cold_index_max_ms",
            "incremental_index_max_ms",
            "query_p95_max_ms",
            "server_rss_max_mb",
            "server_peak_rss_max_mb",
        ] {
            assert!(
                failures.iter().any(|failure| failure.contains(name)),
                "missing failure for {name}: {failures:?}"
            );
            assert!(checks
                .iter()
                .any(|check| check.name == name && check.status == "fail"));
        }

        // With a TS baseline present, missing Rust metrics must fail ratio
        // checks rather than being reported as skipped.
        let ts = sample_metrics(800.0, 500.0, 4.0, 180.0);
        let (checks, failures) = evaluate_checks(&thresholds, &empty, Some(&ts));
        assert_eq!(
            checks
                .iter()
                .filter(|check| check.status == "skipped")
                .count(),
            0
        );
        for name in [
            "cold_index_speedup",
            "incremental_index_speedup",
            "query_p50_speedup",
            "server_rss_ratio",
            "server_peak_rss_ratio",
        ] {
            assert!(
                failures
                    .iter()
                    .any(|failure| failure.contains(name) && failure.contains("metric unavailable")),
                "missing ratio failure for {name}: {failures:?}"
            );
            assert!(checks
                .iter()
                .any(|check| check.name == name && check.status == "fail"));
        }
    }

    #[test]
    fn ratio_gates_fail_on_slow_rust_and_skipped_without_ts() {
        let thresholds = default_thresholds();
        let slow_rust = sample_metrics(2000.0, 20.0, 0.5, 10.0);
        let ts = sample_metrics(800.0, 500.0, 4.0, 180.0);
        let (_checks, failures) = evaluate_checks(&thresholds, &slow_rust, Some(&ts));
        assert!(failures.iter().any(|f| f.contains("cold_index_speedup")));
        // Without TS, ratio checks are skipped but absolute budgets still apply.
        let (checks, failures) = evaluate_checks(&thresholds, &slow_rust, None);
        assert!(failures
            .iter()
            .all(|f| !f.contains("speedup") && !f.contains("ratio")));
        let skipped = checks.iter().filter(|c| c.status == "skipped").count();
        assert_eq!(skipped, 5);
    }

    #[test]
    fn peak_rss_gate_fails_when_peak_exceeds_budget_or_ratio() {
        let thresholds = default_thresholds();
        let mut rust = sample_metrics(200.0, 20.0, 0.5, 10.0);
        rust.server_peak_rss_bytes = Some(200 * 1024 * 1024);
        let ts = sample_metrics(800.0, 500.0, 4.0, 180.0);
        let (checks, failures) = evaluate_checks(&thresholds, &rust, Some(&ts));
        assert!(failures
            .iter()
            .any(|f| f.contains("server_peak_rss_max_mb")));
        assert!(failures.iter().any(|f| f.contains("server_peak_rss_ratio")));
        assert!(checks
            .iter()
            .any(|c| c.name == "server_peak_rss_max_mb" && c.status == "fail"));
        assert!(checks
            .iter()
            .any(|c| c.name == "server_peak_rss_ratio" && c.status == "fail"));
    }
}
