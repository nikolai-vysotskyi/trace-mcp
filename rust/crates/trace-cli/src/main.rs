// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace` CLI (Rust rewrite).
//!
//! Subcommands in this scaffold:
//! - `trace index [path] [--db PATH] [--force] [--json]`
//! - `trace serve --stdio [--root PATH] [--db PATH]`
//! - `trace outline <path>` / `trace search <query>` / `trace symbol <id>` (debug helpers)
//! - `trace --version` / `trace -v`
//!
//! DB resolution order: `--db` → `$TRACE_MCP_DB_PATH` → default per-project DB
//! (`<data_dir>/index/<projectName>-<projectHash>.db`, mirroring TS `getDbPath`).
//! Project root resolution: `--root` → `$TRACE_PROJECT_ROOT` → current directory.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};

use trace_core::{default_db_path, normalize_abs, Result, TraceError};
use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;

#[derive(Parser, Debug)]
#[command(
    name = "trace",
    version,
    about = "trace-mcp — framework-aware code intelligence MCP server (Rust rewrite)",
    long_about = "trace-mcp Rust rewrite: indexes a project into SQLite (schema v37, FTS5) and serves the code graph to MCP clients over stdio."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Index a project into its per-project SQLite database
    Index(IndexArgs),
    /// Serve MCP over stdio (newline-delimited JSON-RPC 2.0)
    Serve(ServeArgs),
    /// Print a file outline from an index (debug helper for get_outline)
    Outline(OutlineArgs),
    /// Search symbols in an index (debug helper for search)
    Search(SearchArgs),
    /// Print one symbol's source from an index (debug helper for get_symbol)
    Symbol(SymbolArgs),
}

#[derive(Args, Debug)]
struct IndexArgs {
    /// Project root to index (default: $TRACE_PROJECT_ROOT or current directory)
    path: Option<PathBuf>,
    /// SQLite database path (default: $TRACE_MCP_DB_PATH or ~/.trace/index/<name>-<hash>.db)
    #[arg(long)]
    db: Option<PathBuf>,
    /// Re-parse files even when their content hash is unchanged
    #[arg(long)]
    force: bool,
    /// Print the index report as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct ServeArgs {
    /// Speak MCP over stdin/stdout (newline-delimited JSON-RPC)
    #[arg(long)]
    stdio: bool,
    /// HTTP daemon transport (not ported yet)
    #[arg(long)]
    http: bool,
    /// Project root (default: $TRACE_PROJECT_ROOT or current directory)
    #[arg(long)]
    root: Option<PathBuf>,
    /// SQLite database path
    #[arg(long)]
    db: Option<PathBuf>,
    /// Tool preset (e.g. router, minimal, standard, review, full)
    #[arg(long)]
    preset: Option<String>,
}

#[derive(Args, Debug)]
struct ProjectArgs {
    /// Project root (default: $TRACE_PROJECT_ROOT or current directory)
    #[arg(long)]
    root: Option<PathBuf>,
    /// SQLite database path
    #[arg(long)]
    db: Option<PathBuf>,
}

#[derive(Args, Debug)]
struct OutlineArgs {
    /// File path (project-relative or absolute)
    path: String,
    #[command(flatten)]
    project: ProjectArgs,
}

#[derive(Args, Debug)]
struct SearchArgs {
    /// Search query
    query: String,
    /// Maximum number of results
    #[arg(long, default_value_t = 20)]
    limit: i64,
    /// Filter by symbol kind
    #[arg(long)]
    kind: Option<String>,
    /// Filter by language
    #[arg(long)]
    language: Option<String>,
    /// Filter by file path glob (e.g. "src/*.ts")
    #[arg(long)]
    file_pattern: Option<String>,
    #[command(flatten)]
    project: ProjectArgs,
}

#[derive(Args, Debug)]
struct SymbolArgs {
    /// symbol_id, FQN, or `file::Name` shorthand
    id: String,
    #[command(flatten)]
    project: ProjectArgs,
}

fn resolve_root_db(root: Option<PathBuf>, db: Option<PathBuf>) -> (PathBuf, PathBuf) {
    let root = root
        .or_else(|| std::env::var_os("TRACE_PROJECT_ROOT").map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let root = normalize_abs(&root);
    let db = db
        .or_else(|| std::env::var_os("TRACE_MCP_DB_PATH").map(PathBuf::from))
        .unwrap_or_else(|| default_db_path(&root));
    let db = normalize_abs(&db);
    (root, db)
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Commands::Index(args) => {
            let (root, db) = resolve_root_db(args.path, args.db);
            let options = IndexOptions::new(&root, &db).force(args.force);
            let report = index_repository(&options)?;
            if args.json {
                let rendered = serde_json::to_string_pretty(&report)
                    .map_err(|e| TraceError::Parse(e.to_string()))?;
                println!("{rendered}");
            } else {
                println!(
                    "Indexed {} file(s) ({} skipped, {} unsupported, {} failed) → {} symbol(s), {} edge(s) in {} ms",
                    report.files_indexed,
                    report.files_skipped,
                    report.files_unsupported,
                    report.files_failed,
                    report.symbols_indexed,
                    report.edges_inserted,
                    report.duration_ms
                );
                println!("db: {}", report.db_path);
                for warning in &report.errors {
                    eprintln!("warning: {warning}");
                }
            }
            Ok(())
        }
        Commands::Serve(args) => {
            if args.http {
                return Err(TraceError::Unsupported(
                    "`trace serve --http` (long-running HTTP daemon) is not ported yet; use --stdio"
                        .into(),
                ));
            }
            // `--stdio` or no transport flag → stdio (matches `trace serve` default for clients).
            let (root, db) = resolve_root_db(args.root, args.db);
            let mut options = trace_mcp::ServerOptions::from_env();
            if let Some(preset) = args.preset {
                options = options.with_preset(preset);
            }
            let server = Server::with_options(&root, &db, options)?;
            eprintln!(
                "trace-mcp (rust) {} serving MCP over stdio (root: {}, db: {})",
                env!("CARGO_PKG_VERSION"),
                root.display(),
                db.display()
            );
            server.serve_stdio()
        }
        Commands::Outline(args) => {
            let server = open_server(&args.project)?;
            let value = server.call_tool("get_outline", json!({ "path": args.path }))?;
            print_pretty(&value)
        }
        Commands::Search(args) => {
            let server = open_server(&args.project)?;
            let mut payload = json!({ "query": args.query, "limit": args.limit });
            if let Some(kind) = args.kind {
                payload["kind"] = json!(kind);
            }
            if let Some(language) = args.language {
                payload["language"] = json!(language);
            }
            if let Some(file_pattern) = args.file_pattern {
                payload["file_pattern"] = json!(file_pattern);
            }
            let value = server.call_tool("search", payload)?;
            print_pretty(&value)
        }
        Commands::Symbol(args) => {
            let server = open_server(&args.project)?;
            let value = server.call_tool("get_symbol", json!({ "symbol_id": args.id }))?;
            print_pretty(&value)
        }
    }
}

fn open_server(project: &ProjectArgs) -> Result<Server> {
    let (root, db) = resolve_root_db(project.root.clone(), project.db.clone());
    Server::new(&root, &db)
}

fn print_pretty(value: &Value) -> Result<()> {
    let rendered = serde_json::to_string_pretty(value)
        .map_err(|e| TraceError::Parse(format!("serialize failed: {e}")))?;
    println!("{rendered}");
    Ok(())
}

fn main() {
    // Match the TypeScript CLI: `trace --version` / `-v` prints the bare version.
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.len() == 1 && (raw_args[0] == "--version" || raw_args[0] == "-v") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let cli = Cli::parse();
    if let Err(err) = run(cli) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}
