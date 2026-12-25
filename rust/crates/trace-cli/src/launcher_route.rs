// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Native `trace-mcp-launcher` routing.
//!
//! The launcher keeps the stable `$TRACE_MCP_HOME/bin/trace(.cmd)` path every
//! MCP client registers. For server invocations (`serve`, `serve-http`,
//! `--preset` forms, no args) it execs the Rust engine when the configured
//! engine resolves to a usable binary; everything else (and `ts` / fallback
//! cases) execs the same `node dist/cli.js` (or the thin `dist/proxy.js` fast
//! path) the shell shim did. All child environments are inherited unchanged,
//! with `TRACE_MCP_HOME`/`TRACE_MCP_DATA_DIR` pointed at the resolved state
//! home. `launcher status` / `launcher path` are handled in-process because
//! the TypeScript CLI has no `launcher` command.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::clients::{ClientEnv, Platform};
use crate::launcher::{
    is_server_invocation, launcher_log_path, launcher_path_output, launcher_status_output,
    read_launcher_config, resolve_engine, resolve_usable_rust_bin, same_file, Engine,
    LauncherConfig,
};

const DEFAULT_DAEMON_PORT: u16 = 3741;
const DEFAULT_LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
const DEFAULT_NODE_MIN_MAJOR: u32 = 22;

/// Outcome of engine resolution + Rust-binary discovery for one invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePlan {
    /// Engine after env/NO_RUST/launcher.env precedence (`resolve_engine`).
    pub requested: Engine,
    /// What will actually be executed.
    pub effective: Engine,
    /// Rust binary chosen when `effective == Rust`.
    pub rust_bin: Option<PathBuf>,
    /// True when `rust` was requested but no usable binary was found.
    pub fallback: bool,
    /// Human-readable explanation for log lines (fallback/non-server).
    pub reason: Option<String>,
}

/// Resolve the state home the launcher should use. Explicit overrides win,
/// then an install-layout derivation from the running binary's path, then
/// `~/.trace` (falling back to legacy `~/.trace-mcp` when only it exists).
pub fn resolve_launcher_home(env: &ClientEnv, exe: Option<&Path>) -> PathBuf {
    for key in ["TRACE_MCP_HOME", "TRACE_MCP_DATA_DIR", "TRACE_HOME"] {
        if let Some(value) = env.var(key).map(str::trim).filter(|v| !v.is_empty()) {
            return PathBuf::from(value);
        }
    }
    if let Some(exe) = exe {
        if let Some(bin_dir) = exe.parent() {
            if bin_dir.file_name().and_then(|n| n.to_str()) == Some("bin") {
                if let Some(candidate) = bin_dir.parent() {
                    if candidate.join("launcher.env").exists()
                        || candidate.join(".config.json").exists()
                        || candidate.join("pkg-roots").exists()
                    {
                        return candidate.to_path_buf();
                    }
                }
            }
        }
    }
    let current = env.home().join(".trace");
    if current.is_dir() {
        return current;
    }
    let legacy = env.home().join(".trace-mcp");
    if legacy.is_dir() {
        return legacy;
    }
    current
}

fn env_with_home(env: &ClientEnv, home: &Path) -> ClientEnv {
    env.clone()
        .with_var("TRACE_MCP_HOME", home.to_string_lossy().into_owned())
}

fn engine_source(env: &ClientEnv, cfg: &LauncherConfig) -> &'static str {
    if env.var("TRACE_MCP_NO_RUST").map(str::trim) == Some("1") {
        return "TRACE_MCP_NO_RUST";
    }
    let env_engine = env
        .var("TRACE_MCP_ENGINE")
        .filter(|v| !v.trim().is_empty())
        .or_else(|| env.var("TRACE_ENGINE").filter(|v| !v.trim().is_empty()));
    if env_engine.is_some() {
        return "env";
    }
    if cfg.parsed_engine().is_some() {
        return "launcher.env";
    }
    "default"
}

/// Decide what this invocation executes without touching the filesystem
/// beyond stat/read checks.
pub fn decide_route(
    env: &ClientEnv,
    cfg: &LauncherConfig,
    args: &[String],
    launcher_exe: Option<&Path>,
) -> RoutePlan {
    let requested = resolve_engine(env, cfg);
    let usable = resolve_usable_rust_bin(env, cfg, launcher_exe);
    let usable = usable.filter(|bin| !launcher_exe.is_some_and(|exe| same_file(exe, bin)));
    if !is_server_invocation(args) {
        return RoutePlan {
            requested,
            effective: Engine::Ts,
            rust_bin: None,
            fallback: false,
            reason: (requested != Engine::Ts)
                .then(|| "non-server invocation — delegating to ts".to_string()),
        };
    }
    match requested {
        Engine::Ts => RoutePlan {
            requested,
            effective: Engine::Ts,
            rust_bin: None,
            fallback: false,
            reason: None,
        },
        Engine::Rust | Engine::Auto => match usable {
            Some(bin) => RoutePlan {
                requested,
                effective: Engine::Rust,
                rust_bin: Some(bin),
                fallback: false,
                reason: None,
            },
            None => RoutePlan {
                requested,
                effective: Engine::Ts,
                rust_bin: None,
                fallback: true,
                reason: Some(format!(
                    "{}: no usable Rust binary — falling back to ts",
                    if requested == Engine::Auto {
                        "auto"
                    } else {
                        "rust requested"
                    }
                )),
            },
        },
    }
}

// ---------------------------------------------------------------------------
// Logging
// ---------------------------------------------------------------------------

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn log_max_bytes(env: &ClientEnv) -> u64 {
    env.var("TRACE_MCP_LOG_MAX_BYTES")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_LOG_MAX_BYTES)
}

/// Append one timestamped line to `$TRACE_MCP_HOME/launcher.log`, rotating a
/// single time once the file exceeds the cap (best-effort; never panics).
pub fn append_launcher_log(env: &ClientEnv, home: &Path, message: &str) {
    let log = launcher_log_path(&env_with_home(env, home));
    if let Ok(meta) = fs::metadata(&log) {
        if meta.len() > log_max_bytes(env) {
            let rotated = log.with_file_name("launcher.log.1");
            let _ = fs::rename(&log, rotated);
        }
    }
    if let Some(parent) = log.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&log) else {
        return;
    };
    let stamp = crate::launcher::format_iso8601(now_seconds());
    let _ = writeln!(file, "[{stamp}] {message}");
}

fn log_route(
    env: &ClientEnv,
    home: &Path,
    plan: &RoutePlan,
    args: &[String],
    exe: Option<&Path>,
    source: &str,
) {
    let bin = plan
        .rust_bin
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "-".to_string());
    let reason = plan.reason.as_deref().unwrap_or("-");
    let argv0 = exe
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "-".to_string());
    let first = args.first().map(String::as_str).unwrap_or("<none>");
    append_launcher_log(
        env,
        home,
        &format!(
            "route: engine={} effective={} source={} rust_bin={} reason={} argc={} argv0={} arg0={}",
            plan.requested.as_str(),
            plan.effective.as_str(),
            source,
            bin,
            reason,
            args.len(),
            argv0,
            first
        ),
    );
}

// ---------------------------------------------------------------------------
// Node / TS CLI resolution (mirrors the shim's probe fallbacks)
// ---------------------------------------------------------------------------

fn executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

fn usable_script(path: &Path) -> bool {
    fs::metadata(path)
        .map(|meta| meta.is_file() && meta.len() > 0)
        .unwrap_or(false)
}

fn node_min_major(env: &ClientEnv) -> u32 {
    env.var("TRACE_MCP_NODE_MIN_MAJOR")
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(DEFAULT_NODE_MIN_MAJOR)
}

fn node_major(node: &Path) -> Option<u32> {
    let output = Command::new(node)
        .arg("-v")
        .env("ELECTRON_RUN_AS_NODE", "1")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let trimmed = raw.trim().trim_start_matches('v');
    let major = trimmed.split('.').next()?.parse::<u32>().ok()?;
    Some(major)
}

fn node_name(platform: Platform) -> &'static str {
    if platform == Platform::Win32 {
        "node.exe"
    } else {
        "node"
    }
}

/// Locate a Node.js binary on PATH / common install locations, accepting only
/// versions at or above `TRACE_MCP_NODE_MIN_MAJOR` (default 22).
pub fn discover_node(env: &ClientEnv) -> Option<PathBuf> {
    if let Some(value) = env
        .var("TRACE_MCP_NODE_OVERRIDE")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let path = PathBuf::from(value);
        if executable_file(&path) {
            return Some(path);
        }
    }
    let min = node_min_major(env);
    let mut candidates: Vec<PathBuf> = Vec::new();
    let sep = if env.platform == Platform::Win32 {
        ';'
    } else {
        ':'
    };
    let cwd = env.cwd.to_string_lossy().into_owned();
    if let Some(path_var) = env.var("PATH") {
        for dir in path_var.split(sep) {
            if dir.is_empty() {
                continue;
            }
            if !Path::new(dir).is_absolute() {
                continue;
            }
            if dir.contains("node_modules") || dir == cwd || dir.starts_with(&format!("{cwd}/")) {
                continue;
            }
            candidates.push(Path::new(dir).join(node_name(env.platform)));
        }
    }
    if env.platform != Platform::Win32 {
        for fixed in [
            "/opt/homebrew/bin/node",
            "/usr/local/bin/node",
            "/usr/bin/node",
        ] {
            candidates.push(PathBuf::from(fixed));
        }
        candidates.push(env.home().join(".local/bin/node"));
        candidates.push(env.home().join(".volta/bin/node"));
    }
    for candidate in candidates {
        if !executable_file(&candidate) {
            continue;
        }
        if node_major(&candidate).is_some_and(|major| major >= min) {
            return Some(candidate);
        }
    }
    None
}

/// Candidate TS CLI path from a Node binary's install prefix.
fn cli_under_node_prefix(node: &Path) -> Option<PathBuf> {
    let bin_dir = node.parent()?;
    let prefix = bin_dir.parent()?;
    let cli = prefix
        .join("lib")
        .join("node_modules")
        .join("trace-mcp")
        .join("dist")
        .join("cli.js");
    usable_script(&cli).then_some(cli)
}

/// Locate `trace-mcp/dist/cli.js` from pkg-roots, the Node prefix, or standard
/// global prefixes. Used when `launcher.env` is stale/missing.
pub fn discover_ts_cli(env: &ClientEnv, home: &Path, node: Option<&Path>) -> Option<PathBuf> {
    if let Some(value) = env
        .var("TRACE_MCP_CLI_OVERRIDE")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let path = PathBuf::from(value);
        if usable_script(&path) {
            return Some(path);
        }
    }
    if let Ok(raw) = fs::read_to_string(home.join("pkg-roots")) {
        for line in raw.lines() {
            let root = line.trim();
            if root.is_empty() || root.starts_with('#') {
                continue;
            }
            let cli = Path::new(root)
                .join("trace-mcp")
                .join("dist")
                .join("cli.js");
            if usable_script(&cli) {
                return Some(cli);
            }
        }
    }
    if let Some(node) = node {
        if let Some(cli) = cli_under_node_prefix(node) {
            return Some(cli);
        }
    }
    let mut roots: Vec<PathBuf> = vec![
        PathBuf::from("/opt/homebrew/lib/node_modules"),
        PathBuf::from("/usr/local/lib/node_modules"),
    ];
    if let Some(prefix) = env
        .var("NPM_CONFIG_PREFIX")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        roots.push(Path::new(prefix).join("lib").join("node_modules"));
    }
    roots.push(env.home().join(".local").join("lib").join("node_modules"));
    for root in roots {
        let cli = root.join("trace-mcp").join("dist").join("cli.js");
        if usable_script(&cli) {
            return Some(cli);
        }
    }
    None
}

fn resolve_node(env: &ClientEnv, cfg: &LauncherConfig) -> Option<PathBuf> {
    if let Some(value) = env
        .var("TRACE_MCP_NODE_OVERRIDE")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let path = PathBuf::from(value);
        if executable_file(&path) {
            return Some(path);
        }
    }
    if !cfg.node().trim().is_empty() {
        let path = PathBuf::from(cfg.node().trim());
        if executable_file(&path) {
            return Some(path);
        }
    }
    discover_node(env)
}

fn resolve_cli(
    env: &ClientEnv,
    cfg: &LauncherConfig,
    home: &Path,
    node: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(value) = env
        .var("TRACE_MCP_CLI_OVERRIDE")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let path = PathBuf::from(value);
        if usable_script(&path) {
            return Some(path);
        }
    }
    if !cfg.cli().trim().is_empty() {
        let path = PathBuf::from(cfg.cli().trim());
        if usable_script(&path) {
            return Some(path);
        }
    }
    discover_ts_cli(env, home, node)
}

/// True for the argv shapes the shim's daemon-aware fast path accepts: no
/// args, `serve`, `serve --preset X`, `--preset X`, `--preset=X`, or
/// `serve --preset=X`. `serve-http` and unknown flags stay on `cli.js`.
pub fn is_plain_serve(args: &[String]) -> bool {
    match args {
        [] => true,
        [a] => {
            a == "serve"
                || a.strip_prefix("--preset=")
                    .map(|value| !value.is_empty())
                    .unwrap_or(false)
        }
        [a, b] => {
            if a == "serve" {
                b.strip_prefix("--preset=")
                    .map(|value| !value.is_empty())
                    .unwrap_or(false)
            } else {
                a == "--preset" && !b.is_empty() && !b.starts_with('-')
            }
        }
        [a, b, c] => a == "serve" && b == "--preset" && !c.is_empty() && !c.starts_with('-'),
        _ => false,
    }
}

fn daemon_port(env: &ClientEnv) -> u16 {
    env.var("TRACE_MCP_DAEMON_PORT")
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|port| *port != 0)
        .unwrap_or(DEFAULT_DAEMON_PORT)
}

fn daemon_port_open(env: &ClientEnv) -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], daemon_port(env)).into();
    TcpStream::connect_timeout(&addr, Duration::from_millis(150)).is_ok()
}

/// `TRACE_MCP_NO_DAEMON=1` means local-only stdio: never route to the thin
/// proxy entry, even when a daemon is listening on the port.
fn proxy_routing_allowed(env: &ClientEnv) -> bool {
    env.var("TRACE_MCP_NO_DAEMON").map(str::trim) != Some("1")
}

fn is_app_runtime(node: &Path) -> bool {
    let text = node.to_string_lossy();
    text.contains(".app/Contents/")
        || node.file_name().and_then(|n| n.to_str()) == Some("node-runtime")
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

fn fatal(env: &ClientEnv, home: &Path, message: &str) -> i32 {
    append_launcher_log(env, home, &format!("ERROR: {message}"));
    eprintln!("trace-mcp launcher: {message}");
    eprintln!("Recovery: npm i -g trace-mcp && trace-mcp init");
    eprintln!("          (or set TRACE_MCP_NODE_OVERRIDE / TRACE_MCP_CLI_OVERRIDE)");
    127
}

fn apply_home_env(cmd: &mut Command, home: &Path) {
    let home_str = home.to_string_lossy().into_owned();
    cmd.env("TRACE_MCP_HOME", &home_str);
    cmd.env("TRACE_MCP_DATA_DIR", &home_str);
}

fn exec_or_status(cmd: Command, env: &ClientEnv, home: &Path, kind: &str) -> i32 {
    let (spawned, code) = spawn_or_status(cmd, env, home, kind);
    if !spawned {
        return 127;
    }
    code
}

/// Returns `(spawned, exit_code)`. On Unix a successful `exec` never returns,
/// so `spawned == false` means the exec itself failed. On Windows `spawned`
/// tells a launch failure apart from the child's own exit status, so a Rust
/// engine exiting non-zero is not mistaken for a missing binary.
fn spawn_or_status(mut cmd: Command, env: &ClientEnv, home: &Path, kind: &str) -> (bool, i32) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        append_launcher_log(env, home, &format!("ERROR: exec {kind} failed: {err}"));
        eprintln!("trace-mcp launcher: failed to start {kind}: {err}");
        eprintln!("Recovery: npm i -g trace-mcp && trace-mcp init");
        (false, 127)
    }
    #[cfg(not(unix))]
    {
        match cmd.status() {
            Ok(status) => (true, status.code().unwrap_or(1)),
            Err(err) => {
                append_launcher_log(env, home, &format!("ERROR: exec {kind} failed: {err}"));
                eprintln!("trace-mcp launcher: failed to start {kind}: {err}");
                eprintln!("Recovery: npm i -g trace-mcp && trace-mcp init");
                (false, 127)
            }
        }
    }
}

/// Exec the Rust engine. Returns `None` only when the process could not be
/// started; on Unix a successful `exec` never returns.
fn exec_rust(
    env: &ClientEnv,
    home: &Path,
    bin: &Path,
    raw_args: &[OsString],
    args: &[String],
) -> Option<i32> {
    append_launcher_log(
        env,
        home,
        &format!(
            "exec(rust) bin={} argc={} arg0={}",
            bin.to_string_lossy(),
            args.len(),
            args.first().map(String::as_str).unwrap_or("<none>")
        ),
    );
    let mut cmd = Command::new(bin);
    cmd.args(raw_args);
    apply_home_env(&mut cmd, home);
    let (spawned, code) = spawn_or_status(cmd, env, home, "rust");
    spawned.then_some(code)
}

fn run_ts(env: &ClientEnv, home: &Path, raw_args: &[OsString], args: &[String]) -> i32 {
    let cfg = read_launcher_config(env);
    let Some(node) = resolve_node(env, &cfg) else {
        return fatal(
            env,
            home,
            "node binary not found — install Node.js or set TRACE_MCP_NODE_OVERRIDE",
        );
    };
    let Some(cli) = resolve_cli(env, &cfg, home, Some(&node)) else {
        return fatal(
            env,
            home,
            "trace-mcp package not found in any known npm prefix — run: npm i -g trace-mcp && trace-mcp init",
        );
    };
    let mut target = cli.clone();
    if is_plain_serve(args) && proxy_routing_allowed(env) && daemon_port_open(env) {
        if let Some(parent) = cli.parent() {
            let proxy = parent.join("proxy.js");
            if usable_script(&proxy) {
                target = proxy;
            }
        }
    }
    append_launcher_log(
        env,
        home,
        &format!(
            "exec(ts) node={} target={} argc={} arg0={}",
            node.to_string_lossy(),
            target.to_string_lossy(),
            args.len(),
            args.first().map(String::as_str).unwrap_or("<none>")
        ),
    );
    let mut cmd = Command::new(&node);
    cmd.arg(&target);
    cmd.args(raw_args);
    apply_home_env(&mut cmd, home);
    if is_app_runtime(&node) {
        cmd.env("ELECTRON_RUN_AS_NODE", "1");
    }
    exec_or_status(cmd, env, home, "ts")
}

// ---------------------------------------------------------------------------
// Internal `launcher` subcommands
// ---------------------------------------------------------------------------

enum NativeCommand {
    Status { json: bool },
    Path { json: bool },
    Usage,
}

fn parse_native_command(args: &[String]) -> Option<NativeCommand> {
    if args.first().map(String::as_str) != Some("launcher") {
        return None;
    }
    let json = args.iter().skip(2).any(|arg| arg == "--json");
    match args.get(1).map(String::as_str) {
        Some("status") => Some(NativeCommand::Status { json }),
        Some("path") => Some(NativeCommand::Path { json }),
        _ => Some(NativeCommand::Usage),
    }
}

fn run_native_command(env: &ClientEnv, command: NativeCommand) -> i32 {
    match command {
        NativeCommand::Status { json } => {
            println!("{}", launcher_status_output(env, json));
            0
        }
        NativeCommand::Path { json } => {
            println!("{}", launcher_path_output(env, json));
            0
        }
        NativeCommand::Usage => {
            eprintln!("usage: trace launcher <status|path> [--json]");
            2
        }
    }
}

/// Entry point for the `trace-mcp-launcher` binary: returns the process exit
/// code (or never returns on Unix when a child is exec'd successfully).
pub fn run_from_process() -> i32 {
    let raw_args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let args: Vec<String> = raw_args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let exe = std::env::current_exe()
        .ok()
        .or_else(|| std::env::args_os().next().map(PathBuf::from));
    let env = ClientEnv::from_process();
    let home = resolve_launcher_home(&env, exe.as_deref());
    let env = env_with_home(&env, &home);
    if let Some(command) = parse_native_command(&args) {
        return run_native_command(&env, command);
    }
    let cfg = read_launcher_config(&env);
    let plan = decide_route(&env, &cfg, &args, exe.as_deref());
    log_route(
        &env,
        &home,
        &plan,
        &args,
        exe.as_deref(),
        engine_source(&env, &cfg),
    );
    if plan.effective == Engine::Rust {
        if let Some(bin) = plan.rust_bin.as_deref() {
            match exec_rust(&env, &home, bin, &raw_args, &args) {
                Some(code) => return code,
                None => {
                    append_launcher_log(&env, &home, "WARN: rust exec failed — falling back to ts");
                    return run_ts(&env, &home, &raw_args, &args);
                }
            }
        }
    }
    run_ts(&env, &home, &raw_args, &args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::TempDir;

    fn env_with(tmp: &TempDir, vars: &[(&str, &str)]) -> ClientEnv {
        let mut env = ClientEnv::new(tmp.path(), tmp.path(), Platform::current());
        for (k, v) in vars {
            env = env.with_var(*k, *v);
        }
        env
    }

    #[cfg(unix)]
    fn write_exec(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn cfg(engine: Option<&str>, rust_cli: Option<&str>) -> LauncherConfig {
        LauncherConfig {
            node: Some("/node".into()),
            cli: Some("/pkg/dist/cli.js".into()),
            version: Some("3.48.1".into()),
            engine: engine.map(str::to_string),
            rust_cli: rust_cli.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn launcher_home_resolution_precedence() {
        let tmp = TempDir::new("route-home");
        let env = env_with(
            &tmp,
            &[("TRACE_MCP_HOME", "/x/mcp"), ("TRACE_HOME", "/x/t")],
        );
        assert_eq!(resolve_launcher_home(&env, None), PathBuf::from("/x/mcp"));
        let env = env_with(&tmp, &[("TRACE_HOME", "/x/t")]);
        assert_eq!(resolve_launcher_home(&env, None), PathBuf::from("/x/t"));
        let env = env_with(&tmp, &[]);
        let home = tmp.path().join(".trace");
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("launcher.env"), "").unwrap();
        let exe = home.join("bin").join("trace");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "x").unwrap();
        assert_eq!(resolve_launcher_home(&env, Some(&exe)), home);
    }

    #[cfg(unix)]
    #[test]
    fn route_precedence_and_fallbacks() {
        let tmp = TempDir::new("route-decide");
        let rust_bin = tmp.path().join("rust-bin");
        write_exec(&rust_bin, "#!/bin/sh\nexit 0\n");
        let rust_str = rust_bin.to_string_lossy().into_owned();
        let args = vec!["serve".to_string()];

        // auto + usable Rust → rust
        let env = env_with(&tmp, &[]);
        let plan = decide_route(&env, &cfg(Some("auto"), Some(&rust_str)), &args, None);
        assert_eq!(plan.requested, Engine::Auto);
        assert_eq!(plan.effective, Engine::Rust);
        assert_eq!(plan.rust_bin.as_deref(), Some(rust_bin.as_path()));
        assert!(!plan.fallback);

        // auto + missing Rust → ts fallback (alias behaves like rust)
        let plan = decide_route(&env, &cfg(Some("auto"), None), &args, None);
        assert_eq!(plan.requested, Engine::Auto);
        assert_eq!(plan.effective, Engine::Ts);
        assert!(plan.fallback);
        assert!(plan
            .reason
            .as_deref()
            .unwrap()
            .contains("no usable Rust binary"));

        // rust + missing Rust → ts fallback
        let env_rust = env_with(&tmp, &[("TRACE_MCP_ENGINE", "rust")]);
        let plan = decide_route(&env_rust, &cfg(Some("ts"), None), &args, None);
        assert_eq!(plan.requested, Engine::Rust);
        assert_eq!(plan.effective, Engine::Ts);
        assert!(plan.fallback);
        assert!(plan
            .reason
            .as_deref()
            .unwrap()
            .contains("falling back to ts"));

        // rust + usable Rust → rust
        let plan = decide_route(&env_rust, &cfg(None, Some(&rust_str)), &args, None);
        assert_eq!(plan.effective, Engine::Rust);

        // NO_RUST=1 overrides env rust
        let env_no_rust = env_with(
            &tmp,
            &[("TRACE_MCP_ENGINE", "rust"), ("TRACE_MCP_NO_RUST", "1")],
        );
        let plan = decide_route(&env_no_rust, &cfg(None, Some(&rust_str)), &args, None);
        assert_eq!(plan.requested, Engine::Ts);
        assert_eq!(plan.effective, Engine::Ts);

        // invalid env → ts
        let env_invalid = env_with(&tmp, &[("TRACE_MCP_ENGINE", "bogus")]);
        let plan = decide_route(&env_invalid, &cfg(None, Some(&rust_str)), &args, None);
        assert_eq!(plan.requested, Engine::Ts);
        assert_eq!(plan.effective, Engine::Ts);

        // persisted ts → ts even with Rust available
        let plan = decide_route(&env, &cfg(Some("ts"), Some(&rust_str)), &args, None);
        assert_eq!(plan.effective, Engine::Ts);

        // persisted rust + usable Rust → rust
        let plan = decide_route(&env, &cfg(Some("rust"), Some(&rust_str)), &args, None);
        assert_eq!(plan.effective, Engine::Rust);

        // default (no engine key) → rust when usable, ts fallback otherwise
        let plan = decide_route(&env, &cfg(None, Some(&rust_str)), &args, None);
        assert_eq!(plan.requested, Engine::Rust);
        assert_eq!(plan.effective, Engine::Rust);
        let plan = decide_route(&env, &cfg(None, None), &args, None);
        assert_eq!(plan.requested, Engine::Rust);
        assert_eq!(plan.effective, Engine::Ts);
        assert!(plan.fallback);

        // TRACE_MCP_RUST_BIN wins over persisted rust_cli
        let override_bin = tmp.path().join("override-bin");
        write_exec(&override_bin, "#!/bin/sh\nexit 0\n");
        let env_bin = env_with(
            &tmp,
            &[("TRACE_MCP_RUST_BIN", override_bin.to_str().unwrap())],
        );
        let plan = decide_route(
            &env_bin,
            &cfg(Some("auto"), Some("/missing/rust")),
            &args,
            None,
        );
        assert_eq!(plan.rust_bin.as_deref(), Some(override_bin.as_path()));

        // non-server invocation delegates to ts even when rust is configured
        let init_args = vec!["init".to_string()];
        let plan = decide_route(&env, &cfg(Some("rust"), Some(&rust_str)), &init_args, None);
        assert_eq!(plan.effective, Engine::Ts);
        assert!(plan.reason.unwrap().contains("non-server"));
    }

    #[cfg(unix)]
    #[test]
    fn route_never_execs_the_launcher_as_its_own_rust_binary() {
        let tmp = TempDir::new("route-self");
        let launcher = tmp.path().join("trace");
        write_exec(&launcher, "#!/bin/sh\nexit 0\n");
        let env = env_with(&tmp, &[]);
        let args = vec!["serve".to_string()];
        let plan = decide_route(
            &env,
            &cfg(Some("rust"), Some(launcher.to_str().unwrap())),
            &args,
            Some(&launcher),
        );
        assert_eq!(plan.effective, Engine::Ts);
    }

    #[test]
    fn plain_serve_shapes() {
        let s = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert!(is_plain_serve(&s(&[])));
        assert!(is_plain_serve(&s(&["serve"])));
        assert!(is_plain_serve(&s(&["serve", "--preset", "lean"])));
        assert!(is_plain_serve(&s(&["serve", "--preset=lean"])));
        assert!(is_plain_serve(&s(&["--preset", "lean"])));
        assert!(is_plain_serve(&s(&["--preset=lean"])));
        assert!(!is_plain_serve(&s(&["serve-http"])));
        assert!(!is_plain_serve(&s(&["init"])));
        assert!(!is_plain_serve(&s(&["serve", "--preset", "-bad"])));
        assert!(!is_plain_serve(&s(&["serve", "--other"])));
    }

    #[test]
    fn parse_native_command_selects_status_and_path() {
        let s = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert!(matches!(
            parse_native_command(&s(&["launcher", "status", "--json"])),
            Some(NativeCommand::Status { json: true })
        ));
        assert!(matches!(
            parse_native_command(&s(&["launcher", "path"])),
            Some(NativeCommand::Path { json: false })
        ));
        assert!(matches!(
            parse_native_command(&s(&["launcher"])),
            Some(NativeCommand::Usage)
        ));
        assert!(parse_native_command(&s(&["serve"])).is_none());
    }

    #[test]
    fn launcher_log_appends_and_never_panics_on_unwritable_home() {
        let tmp = TempDir::new("route-log");
        let env = env_with(&tmp, &[]);
        append_launcher_log(&env, tmp.path(), "hello");
        let text = fs::read_to_string(tmp.path().join("launcher.log")).unwrap();
        assert!(text.contains("hello"));
        // A path that cannot be a directory is silently ignored.
        let blocker = tmp.path().join("file");
        fs::write(&blocker, "x").unwrap();
        append_launcher_log(&env, &blocker, "ignored");
    }

    #[test]
    fn iso8601_formats_known_epochs() {
        assert_eq!(crate::launcher::format_iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            crate::launcher::format_iso8601(1_700_000_000),
            "2023-11-14T22:13:20Z"
        );
    }

    #[test]
    fn config_engine_keys_parse_for_routing() {
        let tmp = TempDir::new("route-cfg");
        let env = env_with(&tmp, &[("TRACE_MCP_HOME", tmp.path().to_str().unwrap())]);
        fs::create_dir_all(tmp.path()).unwrap();
        fs::write(
            tmp.path().join("launcher.env"),
            "TRACE_MCP_NODE=\"/n\"\nTRACE_MCP_CLI=\"/c/dist/cli.js\"\nTRACE_MCP_VERSION=\"1.0.0\"\nTRACE_MCP_ENGINE=\"rust\"\nTRACE_MCP_RUST_CLI=\"/no/rust\"\n",
        )
        .unwrap();
        let cfg = read_launcher_config(&env);
        assert_eq!(cfg.parsed_engine(), Some(Engine::Rust));
        assert_eq!(cfg.rust_cli.as_deref(), Some("/no/rust"));
    }
}
