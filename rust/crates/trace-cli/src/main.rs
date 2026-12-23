// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace` CLI (Rust rewrite).
//!
//! WP-H CLI parity surface: `index`, `index-file`, `serve`, `serve-http`,
//! `status`, `add`, `remove`, `list`, `prune`, `doctor`, `init`, `clients`,
//! `consent`, `savings`, `daemon`, `classify-env`, plus the `outline` /
//! `search` / `symbol` debug helpers. Config discovery, env/DB-path rules and
//! state-home layout mirror the TypeScript CLI (see `docs/rust-rewrite.md`).

mod clients;
mod commands;
mod fsutil;
mod launcher;

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};
use trace_core::Result;

use commands::paths::Paths;

const UNPORTED_COMMANDS: &[&str] = &[
    "setup-hooks",
    "upgrade",
    "split",
    "detect-llm",
    "ci-report",
    "check",
    "scan-security",
    "bundles",
    "subproject",
    "memory",
    "analytics",
    "benchmark",
    "eval",
    "visualize",
    "install-app",
    "ask",
    "blast",
    "export-security-context",
];

#[derive(Parser, Debug)]
#[command(
    name = "trace",
    version,
    about = "trace-mcp — framework-aware code intelligence MCP server (Rust rewrite)",
    long_about = "trace-mcp Rust rewrite: indexes a project into SQLite (schema v37, FTS5) and serves the code graph to MCP clients over stdio. Also provides project registry, status, doctor, prune, client-config and daemon-client commands."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start MCP server (stdio transport; also the default command)
    Serve(ServeArgs),
    /// Start MCP server (HTTP/SSE daemon transport, indexes all registered projects)
    ServeHttp(ServeHttpArgs),
    /// Index a project directory
    Index(IndexArgs),
    /// Incrementally reindex a single file
    IndexFile(IndexFileArgs),
    /// Show indexing progress for the current project
    Status(StatusArgs),
    /// List all registered projects
    List(ListArgs),
    /// Register a project for indexing
    Add(AddArgs),
    /// Unregister a project and delete its index
    Remove(RemoveArgs),
    /// Audit index DBs (dry-run by default; use --apply to delete)
    Prune(PruneArgs),
    /// Check trace-mcp health: registry/DB integrity and competing tools
    Doctor(DoctorArgs),
    /// One-time global setup
    Init(InitArgs),
    /// Inspect MCP client configurations
    Clients(ClientsArgs),
    /// Manage consent for outbound LLM provider traffic
    Consent(ConsentArgs),
    /// Show input tokens trace-mcp gave back to this install
    Savings(JsonOpt),
    /// Read-only project guide: index health, languages, frameworks, recent edits/decisions, next steps
    Guide(GuideArgs),
    /// Manage the trace-mcp background daemon (client commands)
    Daemon(DaemonArgs),
    /// Classify a .env-shaped file (template / managed / user-secret)
    ClassifyEnv(ClassifyEnvArgs),
    /// Print a file outline from an index (debug helper for get_outline)
    Outline(OutlineArgs),
    /// Search symbols in an index (debug helper for search)
    Search(SearchArgs),
    /// Print one symbol's source from an index (debug helper for get_symbol)
    Symbol(SymbolArgs),
    /// Inspect the launcher shim / launcher.env / version stamp (debug helper)
    Launcher(LauncherArgs),
    /// (repair alias) Run doctor --fix
    #[command(hide = true)]
    Repair(UnportedArgs),
    /// Install Claude Code PreToolUse guard + lifecycle hooks
    SetupHooks(UnportedArgs),
    /// Upgrade trace-mcp: migrations, reindex, hooks, CLAUDE.md
    Upgrade(UnportedArgs),
    /// Split an oversized monorepo container into workspace projects
    Split(UnportedArgs),
    /// Probe localhost for local LLM providers
    DetectLlm(UnportedArgs),
    /// Generate a change impact report for a PR/branch
    CiReport(UnportedArgs),
    /// Run quality gate checks against the indexed project
    Check(UnportedArgs),
    /// Run the OWASP Top-10 security scan against the indexed project
    ScanSecurity(UnportedArgs),
    /// Manage installed bundles
    Bundles(UnportedArgs),
    /// Manage cross-repo subprojects
    #[command(alias = "sub")]
    Subproject(UnportedArgs),
    /// Decision memory commands
    #[command(alias = "mem")]
    Memory(UnportedArgs),
    /// Session-log analytics commands
    Analytics(UnportedArgs),
    /// Token-waste benchmark
    Benchmark(UnportedArgs),
    /// Benchmark dataset evaluation commands
    Eval(UnportedArgs),
    /// Open subproject topology graph
    #[command(alias = "viz")]
    Visualize(UnportedArgs),
    /// Download/install the trace-mcp menu bar app
    InstallApp(UnportedArgs),
    /// Ask questions about your codebase using AI
    Ask(UnportedArgs),
    /// Analyze blast radius and change impact
    #[command(alias = "impact")]
    Blast(UnportedArgs),
    /// Export security context for MCP server analysis
    ExportSecurityContext(UnportedArgs),
    /// Unknown commands are reported explicitly.
    #[command(external_subcommand)]
    External(Vec<String>),
}

#[derive(Args, Debug)]
struct UnportedArgs {
    /// Raw trailing arguments preserved for explicit unsupported diagnostics.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

#[derive(Args, Debug)]
struct JsonOpt {
    /// Output as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct GuideArgs {
    /// Project root (default: $TRACE_PROJECT_ROOT, detected project root, or current directory)
    #[arg(long)]
    root: Option<PathBuf>,
    /// SQLite database path
    #[arg(long)]
    db: Option<PathBuf>,
    /// Output the guide as JSON
    #[arg(long)]
    json: bool,
    /// Output minified JSON (implies --json)
    #[arg(long, alias = "compact-json")]
    compact: bool,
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
    /// Tool preset (accepted for CLI parity)
    #[arg(long)]
    preset: Option<String>,
}

#[derive(Args, Debug)]
struct ServeHttpArgs {
    /// Port to listen on (default: $TRACE_MCP_DAEMON_PORT or 3741)
    #[arg(short = 'p', long)]
    port: Option<String>,
    /// Host to bind to
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    /// Permit a non-loopback --host (the daemon is unauthenticated)
    #[arg(long)]
    allow_remote: bool,
    /// Tool preset for clients that connect directly over HTTP
    #[arg(long)]
    preset: Option<String>,
}

#[derive(Args, Debug)]
struct IndexArgs {
    /// Directory to index (default: $TRACE_PROJECT_ROOT or current directory)
    path: Option<PathBuf>,
    /// SQLite database path (default: $TRACE_MCP_DB_PATH or ~/.trace/index/<name>-<hash>.db)
    #[arg(long)]
    db: Option<PathBuf>,
    /// Re-parse files even when their content hash is unchanged
    #[arg(short = 'f', long)]
    force: bool,
    /// Print the index report as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct IndexFileArgs {
    /// Absolute or relative path to the file to reindex
    file: PathBuf,
    /// Wait for a running daemon to finish the reindex instead of returning once queued
    #[arg(long)]
    wait: bool,
}

#[derive(Args, Debug)]
struct StatusArgs {
    /// Output as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct ListArgs {
    /// Output as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct AddArgs {
    /// Project directory (default: current directory)
    dir: Option<PathBuf>,
    /// Re-register even if already registered
    #[arg(long)]
    force: bool,
    /// Skip indexing after registration
    #[arg(long = "no-index")]
    no_index: bool,
    /// Output results as JSON
    #[arg(long)]
    json: bool,
    /// Register even if this root overlaps an already-registered project
    #[arg(long)]
    allow_overlap: bool,
}

#[derive(Args, Debug)]
struct RemoveArgs {
    /// Project directory (default: current directory)
    dir: Option<PathBuf>,
    /// Remove without confirmation
    #[arg(long)]
    force: bool,
    /// Keep the database file (only unregister)
    #[arg(long)]
    keep_db: bool,
    /// Output results as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct PruneArgs {
    /// Actually delete orphan + expired DBs
    #[arg(long)]
    apply: bool,
    /// Also delete stray small (<5 files) DBs older than 30 days
    #[arg(long)]
    aggressive: bool,
    /// Session DB TTL in days (default 7)
    #[arg(long = "session-ttl-days", default_value = "7")]
    session_ttl_days: String,
    /// Emit JSON instead of a human report
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct DoctorArgs {
    /// Automatically fix all fixable conflicts
    #[arg(long)]
    fix: bool,
    /// Fix conflicts interactively (accepted; treated as --fix in non-interactive CLI)
    #[arg(long = "fix-interactive")]
    fix_interactive: bool,
    /// Show what --fix would do without making changes
    #[arg(long)]
    dry_run: bool,
    /// Output results as JSON
    #[arg(long)]
    json: bool,
    /// Diagnose the stable-launcher shim instead of scanning conflicts
    #[arg(long)]
    launcher: bool,
}

#[derive(Args, Debug)]
struct InitArgs {
    /// Skip prompts, use recommended defaults
    #[arg(long)]
    yes: bool,
    /// Do not install guard hooks
    #[arg(long)]
    skip_hooks: bool,
    /// Do not configure MCP client
    #[arg(long)]
    skip_mcp_client: bool,
    /// Do not add CLAUDE.md block
    #[arg(long)]
    skip_claude_md: bool,
    /// Do not install or update the menu bar app
    #[arg(long)]
    skip_app: bool,
    /// Force MCP client
    #[arg(long)]
    mcp_client: Option<String>,
    /// MCP config target: project | global
    #[arg(long, default_value = "global")]
    scope: String,
    /// Overwrite existing configuration
    #[arg(long)]
    force: bool,
    /// Show what would be done without writing files
    #[arg(long)]
    dry_run: bool,
    /// Output results as JSON (implies --yes)
    #[arg(long)]
    json: bool,
    /// Also register and index the current project
    #[arg(long)]
    index: bool,
    /// Install the Read/Bash output mirror hook (opt-in)
    #[arg(long)]
    mirror: bool,
}

#[derive(Args, Debug)]
struct ClientsArgs {
    #[command(subcommand)]
    command: ClientsCommands,
}

#[derive(Subcommand, Debug)]
enum ClientsCommands {
    /// Report per-client config status
    Status(ClientsStatusArgs),
    /// Rewrite the trace-mcp entry in one or more client configs
    Update(ClientsMutateArgs),
    /// Remove the trace-mcp entry from one or more client configs
    Disconnect(ClientsMutateArgs),
    /// Report project-level prompt/hook state (read-only)
    Prompts(ClientsPromptsArgs),
}

#[derive(Args, Debug)]
struct ClientsStatusArgs {
    /// Output machine-readable JSON
    #[arg(long)]
    json: bool,
    /// Config scope: global | project
    #[arg(long, default_value = "global")]
    scope: String,
    /// Project root for project scope (default: auto-detect from cwd)
    #[arg(long)]
    project: Option<String>,
    /// Restrict to client names (comma-separated; may be repeated)
    #[arg(long, value_delimiter = ',')]
    client: Vec<String>,
}

#[derive(Args, Debug)]
struct ClientsMutateArgs {
    /// Clients to repair/disconnect (omit to repair every drifted client)
    #[arg(value_name = "CLIENTS")]
    clients: Vec<String>,
    /// Output machine-readable JSON
    #[arg(long)]
    json: bool,
    /// Config scope: global | project
    #[arg(long, default_value = "global")]
    scope: String,
    /// Project root for project scope (default: auto-detect from cwd)
    #[arg(long)]
    project: Option<String>,
    /// Report what would be written/removed without changing files
    #[arg(long)]
    dry_run: bool,
}

#[derive(Args, Debug)]
struct ClientsPromptsArgs {
    /// Output machine-readable JSON
    #[arg(long)]
    json: bool,
    /// Project root to inspect (default: auto-detect from cwd)
    #[arg(long)]
    project: Option<String>,
}

#[derive(Args, Debug)]
struct ConsentArgs {
    #[command(subcommand)]
    command: ConsentCommands,
}

#[derive(Subcommand, Debug)]
enum ConsentCommands {
    /// Record consent for a remote LLM provider
    Grant { provider: String },
    /// Remove a previously-granted consent record
    Revoke { provider: String },
    /// List all providers that currently have persisted consent
    List {
        /// machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args, Debug)]
struct DaemonArgs {
    #[command(subcommand)]
    command: DaemonCommands,
}

#[derive(Subcommand, Debug)]
enum DaemonCommands {
    /// Start the daemon
    Start {
        /// Port to listen on
        #[arg(short = 'p', long)]
        port: Option<String>,
    },
    /// Stop the daemon
    Stop,
    /// Restart the daemon
    Restart {
        /// Port to listen on
        #[arg(short = 'p', long)]
        port: Option<String>,
        /// Force restart even if daemon was recently restarted
        #[arg(short = 'f', long)]
        force: bool,
    },
    /// Show daemon status
    Status {
        /// Port to check
        #[arg(short = 'p', long)]
        port: Option<String>,
    },
    /// Tail the daemon log file
    Logs {
        /// Number of lines to show
        #[arg(short = 'n', long, default_value = "50")]
        lines: String,
        /// Follow log output
        #[arg(short = 'f', long)]
        follow: bool,
        /// Daemon port to check
        #[arg(short = 'p', long)]
        port: Option<String>,
        /// Read the current profile log even if another daemon is running
        #[arg(long)]
        local: bool,
    },
    /// Show hook dispatch + daemon reindex telemetry
    Stats {
        /// Time window (e.g. 1h, 24h, 7d)
        #[arg(long, default_value = "24h")]
        since: String,
        /// Emit machine-readable JSON instead of text
        #[arg(long)]
        json: bool,
        /// Daemon port for /api/stats
        #[arg(short = 'p', long)]
        port: Option<String>,
    },
}

#[derive(Args, Debug)]
struct ClassifyEnvArgs {
    /// Absolute or relative path to the file to classify
    file: String,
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
struct LauncherArgs {
    #[command(subcommand)]
    command: LauncherCommand,
}

#[derive(Subcommand, Debug)]
enum LauncherCommand {
    /// Report launcher shim health, launcher.env config, engine selection and version stamp drift
    Status(LauncherStatusArgs),
    /// Print the resolved launcher shim and config paths
    Path(LauncherStatusArgs),
}

#[derive(Args, Debug)]
struct LauncherStatusArgs {
    /// Output machine-readable JSON
    #[arg(long)]
    json: bool,
}

fn run_launcher_command(args: LauncherArgs) -> Result<i32> {
    let env = clients::ClientEnv::from_process();
    match args.command {
        LauncherCommand::Status(opts) => {
            let health = launcher::launcher_health(&env, env!("CARGO_PKG_VERSION"));
            if opts.json {
                let rendered = serde_json::to_string_pretty(&health)
                    .map_err(|e| trace_core::TraceError::Parse(e.to_string()))?;
                println!("{rendered}");
            } else {
                println!("Launcher: {}", health.launcher_path);
                println!("Config:   {}", health.config_path);
                println!(
                    "Shim:     {:?} — {}",
                    health.check.status, health.check.detail
                );
                println!(
                    "Version:  {}",
                    health
                        .installed_version
                        .as_deref()
                        .unwrap_or("(not installed)")
                );
                println!("Engine:   {}", health.engine.as_str());
                if let Some(rust_bin) = &health.rust_bin {
                    println!("Rust bin: {rust_bin}");
                }
                println!(
                    "Legacy:   {} ({})",
                    health.legacy_path,
                    if health.legacy_delegates {
                        "delegating"
                    } else if health.legacy_exists {
                        "present, not delegating"
                    } else {
                        "absent"
                    }
                );
                println!("Stamp:    {}", health.stamp.as_deref().unwrap_or("(none)"));
                if health.version_drift {
                    println!("Drift:    {}", health.version_drift_message);
                }
            }
            Ok(0)
        }
        LauncherCommand::Path(opts) => {
            let path = launcher::launcher_path(&env);
            let config = launcher::read_launcher_config(&env);
            if opts.json {
                let payload = serde_json::json!({
                    "launcherDir": env.launcher_dir().to_string_lossy(),
                    "launcherPath": path.to_string_lossy(),
                    "configPath": env.launcher_config_path().to_string_lossy(),
                    "config": config,
                });
                let rendered = serde_json::to_string_pretty(&payload)
                    .map_err(|e| trace_core::TraceError::Parse(e.to_string()))?;
                println!("{rendered}");
            } else {
                println!("launcher: {}", path.to_string_lossy());
                println!("config:   {}", env.launcher_config_path().to_string_lossy());
            }
            Ok(0)
        }
    }
}

fn port_str(opt: Option<String>, paths: &Paths) -> String {
    opt.unwrap_or_else(|| paths.default_daemon_port.to_string())
}

fn unported(name: &str) -> Result<i32> {
    eprintln!("error: Command \"{name}\" is not ported to the Rust CLI yet");
    Ok(1)
}

fn run(cli: Cli) -> Result<i32> {
    let paths = Paths::resolve();
    let Some(command) = cli.command else {
        return commands::run_serve_stdio(None, None, None);
    };
    match command {
        Commands::Serve(args) => {
            if args.http {
                return commands::daemon::run_serve_http(
                    paths.default_daemon_port,
                    "127.0.0.1",
                    false,
                    args.preset.clone(),
                );
            }
            commands::run_serve_stdio(args.root, args.db, args.preset)
        }
        Commands::ServeHttp(args) => {
            let port_raw = port_str(args.port, &paths);
            let port: u16 = port_raw.trim().parse().map_err(|_| {
                trace_core::TraceError::InvalidInput(format!("Invalid --port: {port_raw}"))
            })?;
            commands::daemon::run_serve_http(port, &args.host, args.allow_remote, args.preset)
        }
        Commands::Index(args) => {
            commands::index_cmd::run_index(&paths, args.path, args.db, args.force, args.json)
        }
        Commands::IndexFile(args) => {
            commands::index_cmd::run_index_file(&paths, args.file, args.wait)
        }
        Commands::Status(args) => commands::status::run(&paths, args.json),
        Commands::List(args) => commands::list::run(&paths, args.json),
        Commands::Add(args) => commands::add::run(
            &paths,
            args.dir,
            args.force,
            !args.no_index,
            args.json,
            args.allow_overlap,
        ),
        Commands::Remove(args) => {
            commands::remove::run(&paths, args.dir, args.force, args.keep_db, args.json)
        }
        Commands::Prune(args) => {
            let ttl = args
                .session_ttl_days
                .trim()
                .parse::<i64>()
                .unwrap_or(7)
                .max(0);
            commands::prune::run(&paths, args.apply, args.aggressive, ttl, args.json)
        }
        Commands::Doctor(args) => commands::doctor::run(
            &paths,
            args.fix,
            args.fix_interactive,
            args.dry_run,
            args.json,
            args.launcher,
        ),
        Commands::Init(args) => commands::init::run(
            &paths,
            args.skip_hooks,
            args.skip_mcp_client,
            args.skip_claude_md,
            args.skip_app,
            args.mcp_client,
            &args.scope,
            args.force,
            args.dry_run,
            args.json,
            args.index,
            args.mirror,
        ),
        Commands::Clients(args) => match args.command {
            ClientsCommands::Status(a) => commands::clients::run_status(
                &paths,
                &a.scope,
                a.project.as_deref(),
                &a.client,
                a.json,
            ),
            ClientsCommands::Update(a) => commands::clients::run_update_or_disconnect(
                &paths,
                false,
                &a.clients,
                &a.scope,
                a.project.as_deref(),
                a.dry_run,
                a.json,
            ),
            ClientsCommands::Disconnect(a) => commands::clients::run_update_or_disconnect(
                &paths,
                true,
                &a.clients,
                &a.scope,
                a.project.as_deref(),
                a.dry_run,
                a.json,
            ),
            ClientsCommands::Prompts(a) => {
                commands::clients::run_prompts(&paths, a.project.as_deref(), a.json)
            }
        },
        Commands::Launcher(args) => run_launcher_command(args),
        Commands::Consent(args) => match args.command {
            ConsentCommands::Grant { provider } => commands::consent::grant(&paths, &provider),
            ConsentCommands::Revoke { provider } => commands::consent::revoke(&paths, &provider),
            ConsentCommands::List { json } => commands::consent::list(&paths, json),
        }
        .map_err(trace_core::TraceError::InvalidInput),
        Commands::Savings(args) => Ok(commands::savings::run(&paths, args.json)),
        Commands::Guide(args) => commands::guide::run(
            &paths,
            args.root,
            args.db,
            args.json || args.compact,
            args.compact,
        ),
        Commands::Daemon(args) => match args.command {
            DaemonCommands::Start { port } => {
                commands::daemon::run_start(&paths, &port_str(port, &paths))
            }
            DaemonCommands::Stop => commands::daemon::run_stop(&paths),
            DaemonCommands::Restart { port, force: _ } => {
                commands::daemon::run_restart(&paths, &port_str(port, &paths))
            }
            DaemonCommands::Status { port } => {
                commands::daemon::run_status(&paths, &port_str(port, &paths))
            }
            DaemonCommands::Logs {
                lines,
                follow,
                port,
                local,
            } => commands::daemon::run_logs(&paths, &lines, follow, &port_str(port, &paths), local),
            DaemonCommands::Stats { since, json, port } => {
                commands::daemon::run_stats(&paths, &since, json, &port_str(port, &paths))
            }
        },
        Commands::ClassifyEnv(args) => commands::classify_env::run(args.file),
        Commands::Outline(args) => {
            commands::run_outline(args.project.root, args.project.db, args.path)
        }
        Commands::Search(args) => commands::run_search(
            args.project.root,
            args.project.db,
            args.query,
            args.limit,
            args.kind,
            args.language,
            args.file_pattern,
        ),
        Commands::Symbol(args) => commands::run_symbol(args.project.root, args.project.db, args.id),
        Commands::Repair(args) => {
            let json = args.args.iter().any(|a| a == "--json");
            commands::doctor::run(&paths, true, false, false, json, false)
        }
        Commands::SetupHooks(_) => unported("setup-hooks"),
        Commands::Upgrade(_) => unported("upgrade"),
        Commands::Split(_) => unported("split"),
        Commands::DetectLlm(_) => unported("detect-llm"),
        Commands::CiReport(_) => unported("ci-report"),
        Commands::Check(_) => unported("check"),
        Commands::ScanSecurity(_) => unported("scan-security"),
        Commands::Bundles(_) => unported("bundles"),
        Commands::Subproject(_) => unported("subproject"),
        Commands::Memory(_) => unported("memory"),
        Commands::Analytics(_) => unported("analytics"),
        Commands::Benchmark(_) => unported("benchmark"),
        Commands::Eval(_) => unported("eval"),
        Commands::Visualize(_) => unported("visualize"),
        Commands::InstallApp(_) => unported("install-app"),
        Commands::Ask(_) => unported("ask"),
        Commands::Blast(_) => unported("blast"),
        Commands::ExportSecurityContext(_) => unported("export-security-context"),
        Commands::External(args) => {
            let name = args.first().map(String::as_str).unwrap_or("");
            if name == "repair" {
                let json = args.iter().any(|a| a == "--json");
                return commands::doctor::run(&paths, true, false, false, json, false);
            }
            if UNPORTED_COMMANDS.contains(&name) {
                eprintln!("error: Command \"{name}\" is not ported to the Rust CLI yet");
                Ok(1)
            } else {
                eprintln!("error: unknown command '{name}'");
                Ok(1)
            }
        }
    }
}

fn main() {
    // Match the TypeScript CLI: `trace --version` / `-v` prints the bare version.
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.len() == 1 && matches!(raw_args[0].as_str(), "--version" | "-v" | "-V") {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => {
            if code != 0 {
                std::process::exit(code);
            }
        }
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    }
}
