// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace-conformance` CLI: golden-wire replay, TS-vs-Rust differential and
//! performance gate.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};

use trace_conformance::daemon_diff::{
    execute_daemon_rest, format_daemon_rest_summary, DaemonRestOptions,
};
use trace_conformance::differential::{
    execute_differential, format_differential_summary, DifferentialOptions, DifferentialOutcome,
};
use trace_conformance::paths::{
    default_daemon_rest_goldens, default_differential_baseline, default_fixture_tarball,
    default_golden_schemas, default_golden_wire, default_perf_thresholds, default_recorded_ts,
    default_replay_baseline, default_server_contract, default_shared_repo,
    resolve_release_rust_bin, resolve_rust_bin, resolve_ts_cli,
};
use trace_conformance::perf::{execute_perf, format_perf_summary, PerfOptions};
use trace_conformance::replay::{execute_replay, format_replay_summary, ReplayOptions};

#[derive(Parser, Debug)]
#[command(
    name = "trace-conformance",
    version,
    about = "Conformance harness for trace-mcp: golden wire replay, TS-vs-Rust differential, perf gates"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Replay recorded golden MCP wire traffic against the Rust `trace` binary
    Replay(ReplayArgs),
    /// Compare normalized TS vs Rust responses on the shared fixture repo
    Differential(DifferentialArgs),
    /// Run cold/incremental/query/RSS performance gates
    Perf(PerfArgs),
    /// Replay the captured TypeScript serve-http REST/SSE requests against the Rust daemon
    DaemonRest(DaemonRestArgs),
}

#[derive(Args, Debug)]
struct ReplayArgs {
    /// Rust `trace` binary (default: target/debug/trace, release fallback, built if missing)
    #[arg(long)]
    rust_bin: Option<PathBuf>,
    /// Golden wire JSONL fixture
    #[arg(long, default_value_os_t = default_golden_wire())]
    golden: PathBuf,
    /// Golden fixture project tarball (extracted to a temp dir)
    #[arg(long, default_value_os_t = default_fixture_tarball())]
    fixture_tarball: PathBuf,
    /// Golden schemas artifact (validated against the wire fixture)
    #[arg(long, default_value_os_t = default_golden_schemas())]
    schemas: PathBuf,
    /// Server contract artifact (identity validated against the wire fixture)
    #[arg(long, default_value_os_t = default_server_contract())]
    server_contract: PathBuf,
    /// Baseline snapshot to compare/write
    #[arg(long, default_value_os_t = default_replay_baseline())]
    baseline: PathBuf,
    /// Write the full JSON report here
    #[arg(long)]
    report: Option<PathBuf>,
    /// Rewrite the baseline snapshot from the current run
    #[arg(long)]
    update_baseline: bool,
    /// Exit non-zero when any gap (not just failures) is reported
    #[arg(long)]
    fail_on_gaps: bool,
    /// Per-response timeout in milliseconds
    #[arg(long, default_value_t = 10_000)]
    timeout_ms: u64,
    /// Keep the extracted fixture/DB temp directory for inspection
    #[arg(long)]
    keep_temp: bool,
}

#[derive(Args, Debug)]
struct DifferentialArgs {
    /// Rust `trace` binary (default: target/debug/trace, release fallback, built if missing)
    #[arg(long)]
    rust_bin: Option<PathBuf>,
    /// TypeScript CLI (default: $TRACE_TS_CLI, repo dist/cli.js, app bundle)
    #[arg(long)]
    ts_cli: Option<PathBuf>,
    /// Shared fixture repository
    #[arg(long, default_value_os_t = default_shared_repo())]
    fixture: PathBuf,
    /// Compare against a recorded TS response fixture instead of running TS live
    #[arg(long)]
    recorded: Option<PathBuf>,
    /// With live TS, write the recorded TS responses to this path
    #[arg(long)]
    record: Option<PathBuf>,
    /// Baseline snapshot to compare/write
    #[arg(long, default_value_os_t = default_differential_baseline())]
    baseline: PathBuf,
    /// Write the full JSON report here
    #[arg(long)]
    report: Option<PathBuf>,
    /// Rewrite the baseline snapshot from the current run
    #[arg(long)]
    update_baseline: bool,
    /// Exit non-zero on payload divergence as well as outcome failures
    #[arg(long)]
    fail_on_divergence: bool,
    /// Require a live TS CLI (never skip)
    #[arg(long)]
    require_ts: bool,
    /// Per-response timeout in milliseconds
    #[arg(long, default_value_t = 15_000)]
    timeout_ms: u64,
    /// Keep the temp repo/DB directories for inspection
    #[arg(long)]
    keep_temp: bool,
}

#[derive(Args, Debug)]
struct PerfArgs {
    /// Rust `trace` binary (default: target/release/trace, built with --release if missing)
    #[arg(long)]
    rust_bin: Option<PathBuf>,
    /// TypeScript CLI baseline (default: $TRACE_TS_CLI, repo dist/cli.js, app bundle)
    #[arg(long)]
    ts_cli: Option<PathBuf>,
    /// Shared fixture repository to replicate into the perf corpus
    #[arg(long, default_value_os_t = default_shared_repo())]
    fixture: PathBuf,
    /// Thresholds JSON
    #[arg(long, default_value_os_t = default_perf_thresholds())]
    thresholds: PathBuf,
    /// Write the full JSON report here
    #[arg(long)]
    report: Option<PathBuf>,
    /// Override thresholds.runs
    #[arg(long)]
    runs: Option<usize>,
    /// Override thresholds.corpus.copies
    #[arg(long)]
    corpus_copies: Option<usize>,
    /// Fail instead of skipping ratio checks when the TS CLI is unavailable
    #[arg(long)]
    require_ts: bool,
    /// Per-command timeout in milliseconds
    #[arg(long, default_value_t = 120_000)]
    timeout_ms: u64,
    /// Keep generated corpora/indices for inspection
    #[arg(long)]
    keep_temp: bool,
}

#[derive(Args, Debug)]
struct DaemonRestArgs {
    /// Rust `trace` binary (default: target/debug/trace, release fallback, built if missing)
    #[arg(long)]
    rust_bin: Option<PathBuf>,
    /// Captured daemon REST contract directory (manifest.json + family files)
    #[arg(long, default_value_os_t = default_daemon_rest_goldens())]
    goldens: PathBuf,
    /// Write the full JSON report here
    #[arg(long)]
    report: Option<PathBuf>,
    /// Exit non-zero when expected-missing or partial-gap requests remain
    #[arg(long)]
    fail_on_gaps: bool,
    /// Per-request timeout in milliseconds
    #[arg(long, default_value_t = 15_000)]
    timeout_ms: u64,
    /// Daemon startup/readiness timeout in milliseconds
    #[arg(long, default_value_t = 90_000)]
    startup_timeout_ms: u64,
    /// Keep the seeded temp workspace for inspection
    #[arg(long)]
    keep_temp: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Replay(args) => run_replay_command(args),
        Command::Differential(args) => run_differential_command(args),
        Command::Perf(args) => run_perf_command(args),
        Command::DaemonRest(args) => run_daemon_rest_command(args),
    }
}

fn run_replay_command(args: ReplayArgs) -> ExitCode {
    let rust_bin = match resolve_rust_bin(args.rust_bin.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let mut options = ReplayOptions::defaults(rust_bin);
    options.golden_wire = args.golden;
    options.fixture_tarball = args.fixture_tarball;
    options.schemas = Some(args.schemas);
    options.server_contract = Some(args.server_contract);
    options.baseline = Some(args.baseline);
    options.report = args.report.clone();
    options.update_baseline = args.update_baseline;
    options.fail_on_gaps = args.fail_on_gaps;
    options.timeout = Duration::from_millis(args.timeout_ms);
    options.keep_temp = args.keep_temp;
    match execute_replay(&options) {
        Ok(outcome) => {
            println!("{}", format_replay_summary(&outcome.report));
            if let Some(path) = &args.report {
                println!("report: {}", path.display());
            }
            if outcome.report.gate.passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn run_differential_command(args: DifferentialArgs) -> ExitCode {
    let rust_bin = match resolve_rust_bin(args.rust_bin.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let ts_cli = if args.recorded.is_some() {
        None
    } else {
        match resolve_ts_cli(args.ts_cli.as_deref()) {
            Ok(path) => path,
            Err(error) => {
                eprintln!("error: {error}");
                return ExitCode::from(2);
            }
        }
    };
    if args.record.is_some() {
        if args.recorded.is_some() {
            eprintln!(
                "error: --record captures a live TS run and cannot be combined with --recorded"
            );
            return ExitCode::from(2);
        }
        if ts_cli.is_none() {
            eprintln!(
                "error: --record requires a live TypeScript CLI (pass --ts-cli or set TRACE_TS_CLI)"
            );
            return ExitCode::from(2);
        }
    }
    let use_default_recorded = !args.require_ts
        && args.record.is_none()
        && args.recorded.is_none()
        && ts_cli.is_none()
        && default_recorded_ts().is_file();
    let recorded = args.recorded.clone().or_else(|| {
        if use_default_recorded {
            Some(default_recorded_ts())
        } else {
            None
        }
    });
    if use_default_recorded && !args.require_ts {
        eprintln!(
            "note: TS CLI not found; comparing against recorded TS fixture {}",
            default_recorded_ts().display()
        );
    }
    let mut options = DifferentialOptions::defaults(rust_bin);
    options.ts_cli = ts_cli;
    options.fixture = args.fixture;
    options.recorded = recorded;
    options.record = args.record.clone();
    options.baseline = Some(args.baseline);
    options.report = args.report.clone();
    options.update_baseline = args.update_baseline;
    options.fail_on_divergence = args.fail_on_divergence;
    options.require_ts = args.require_ts;
    options.timeout = Duration::from_millis(args.timeout_ms);
    options.keep_temp = args.keep_temp;
    match execute_differential(&options) {
        Ok(DifferentialOutcome::Skipped { reason }) => {
            println!("Differential skipped: {reason}");
            ExitCode::SUCCESS
        }
        Ok(DifferentialOutcome::Completed { report, .. }) => {
            println!("{}", format_differential_summary(&report));
            if let Some(path) = &args.report {
                println!("report: {}", path.display());
            }
            if report.gate.passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn run_perf_command(args: PerfArgs) -> ExitCode {
    let rust_bin = match resolve_release_rust_bin(args.rust_bin.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let ts_cli = match resolve_ts_cli(args.ts_cli.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let mut options = PerfOptions::defaults(rust_bin);
    options.ts_cli = ts_cli;
    options.fixture = args.fixture;
    options.thresholds_path = args.thresholds;
    options.report = args.report.clone();
    options.runs = args.runs;
    options.corpus_copies = args.corpus_copies;
    options.require_ts = args.require_ts;
    options.timeout = Duration::from_millis(args.timeout_ms);
    options.keep_temp = args.keep_temp;
    match execute_perf(&options) {
        Ok(report) => {
            println!("{}", format_perf_summary(&report));
            if let Some(path) = &args.report {
                println!("report: {}", path.display());
            }
            if report.gate.passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}

fn run_daemon_rest_command(args: DaemonRestArgs) -> ExitCode {
    let rust_bin = match resolve_rust_bin(args.rust_bin.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(2);
        }
    };
    let mut options = DaemonRestOptions::defaults(rust_bin);
    options.goldens_dir = args.goldens;
    options.report = args.report.clone();
    options.fail_on_gaps = args.fail_on_gaps;
    options.timeout = Duration::from_millis(args.timeout_ms);
    options.startup_timeout = Duration::from_millis(args.startup_timeout_ms);
    options.keep_temp = args.keep_temp;
    match execute_daemon_rest(&options) {
        Ok(report) => {
            println!("{}", format_daemon_rest_summary(&report));
            if let Some(path) = &args.report {
                println!("report: {}", path.display());
            }
            if report.gate.passed {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            }
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::from(2)
        }
    }
}
