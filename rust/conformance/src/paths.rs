// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared filesystem/process helpers for the conformance harness: workspace
//! paths, fixture extraction, isolated temp directories, binary resolution and
//! bounded-time child processes.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// `rust/` Cargo workspace root.
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("conformance crate lives directly under rust/")
        .to_path_buf()
}

/// Repository root (parent of `rust/`).
pub fn repo_root() -> PathBuf {
    workspace_root()
        .parent()
        .expect("rust/ lives at the repository root")
        .to_path_buf()
}

/// `rust/fixtures/`.
pub fn fixtures_dir() -> PathBuf {
    workspace_root().join("fixtures")
}

/// `rust/fixtures/wp-l/`.
pub fn wp_l_dir() -> PathBuf {
    fixtures_dir().join("wp-l")
}

/// `rust/fixtures/contracts/`.
pub fn contracts_dir() -> PathBuf {
    fixtures_dir().join("contracts")
}

pub fn default_golden_wire() -> PathBuf {
    wp_l_dir().join("golden-mcp-wire.jsonl")
}

pub fn default_golden_schemas() -> PathBuf {
    wp_l_dir().join("golden-mcp-schemas.json")
}

pub fn default_fixture_tarball() -> PathBuf {
    wp_l_dir().join("golden-mcp-fixture-project.tar.gz")
}

pub fn default_server_contract() -> PathBuf {
    wp_l_dir().join("server-contract.json")
}

pub fn default_shared_repo() -> PathBuf {
    wp_l_dir().join("shared-repo")
}

pub fn default_recorded_ts() -> PathBuf {
    wp_l_dir().join("shared-repo-ts-recorded.json")
}

pub fn default_replay_baseline() -> PathBuf {
    contracts_dir().join("conformance_replay_baseline.json")
}

pub fn default_differential_baseline() -> PathBuf {
    contracts_dir().join("conformance_differential_baseline.json")
}

pub fn default_perf_thresholds() -> PathBuf {
    contracts_dir().join("conformance_perf_gate.json")
}

/// Captured TypeScript `serve-http` REST/SSE golden requests
/// (`manifest.json` + family files, written by
/// `scripts/capture-daemon-rest-contracts.ts`).
pub fn default_daemon_rest_goldens() -> PathBuf {
    contracts_dir().join("daemon_rest")
}

pub fn exe_name(stem: &str) -> String {
    format!("{stem}{}", std::env::consts::EXE_SUFFIX)
}

/// Target directory Cargo used for this build (`$CARGO_TARGET_DIR` or
/// `<rust>/target`).
pub fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root().join("target"))
}

fn existing_binary(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    // Absolute path so child processes spawned with a different cwd work.
    Some(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// Resolve an explicit `--rust-bin` or `$TRACE_BIN`; `Ok(None)` when neither is set.
fn resolve_explicit_or_env_rust_bin(explicit: Option<&Path>) -> Result<Option<PathBuf>, String> {
    if let Some(path) = explicit {
        if let Some(path) = existing_binary(path) {
            return Ok(Some(path));
        }
        return Err(format!(
            "Rust binary not found at {} (pass --rust-bin or build trace-cli)",
            path.display()
        ));
    }
    if let Some(path) = std::env::var_os("TRACE_BIN").map(PathBuf::from) {
        if let Some(path) = existing_binary(&path) {
            return Ok(Some(path));
        }
        return Err(format!(
            "TRACE_BIN points to missing file: {}",
            path.display()
        ));
    }
    Ok(None)
}

fn build_trace_cli(release: bool) -> Result<PathBuf, String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let label = if release {
        "cargo build --release -p trace-cli"
    } else {
        "cargo build -p trace-cli"
    };
    let mut command = Command::new(cargo);
    command.args(["build", "-p", "trace-cli", "--quiet"]);
    if release {
        command.arg("--release");
    }
    let status = command
        .current_dir(workspace_root())
        .status()
        .map_err(|e| format!("failed to run {label}: {e}"))?;
    if !status.success() {
        return Err(format!(
            "`{label}` failed with {status}; build the binary first or pass --rust-bin"
        ));
    }
    let profile = if release { "release" } else { "debug" };
    let candidate = target_dir().join(profile).join(exe_name("trace"));
    if candidate.is_file() {
        Ok(candidate)
    } else {
        Err(format!(
            "built trace-cli but {} is missing",
            candidate.display()
        ))
    }
}

/// Find the Rust `trace` binary, building `trace-cli` when it is not built yet.
///
/// Keeps the workspace-build binary first (`target/debug/trace`, then
/// `target/release/trace`) so conformance runs track `cargo build`/`cargo
/// test`. Performance gates use [`resolve_release_rust_bin`] instead.
pub fn resolve_rust_bin(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = resolve_explicit_or_env_rust_bin(explicit)? {
        return Ok(path);
    }
    let name = exe_name("trace");
    for profile in ["debug", "release"] {
        let candidate = target_dir().join(profile).join(&name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    build_trace_cli(false)
}

/// Find the Rust `trace` binary for performance gates, preferring the
/// optimized release build.
///
/// Resolution order: explicit `--rust-bin`, `$TRACE_BIN`,
/// `target/release/trace`, then `cargo build --release -p trace-cli`. Debug
/// builds are never selected automatically here: perf numbers from an
/// unoptimized binary are misleading. Pass `--rust-bin` to override.
pub fn resolve_release_rust_bin(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = resolve_explicit_or_env_rust_bin(explicit)? {
        return Ok(path);
    }
    let candidate = target_dir().join("release").join(exe_name("trace"));
    if candidate.is_file() {
        return Ok(candidate);
    }
    build_trace_cli(true)
}

/// Locate the TypeScript CLI (3.48.1 reference implementation), if installed.
///
/// Order: explicit `--ts-cli` (must exist when provided), `$TRACE_TS_CLI`,
/// repository build (`dist/cli.js`), then the macOS app bundle in
/// `~/Applications` and `/Applications`.
pub fn resolve_ts_cli(explicit: Option<&Path>) -> Result<Option<PathBuf>, String> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(Some(path.to_path_buf()));
        }
        return Err(format!(
            "TypeScript CLI not found at {} (pass --ts-cli or TRACE_TS_CLI)",
            path.display()
        ));
    }
    if let Some(path) = std::env::var_os("TRACE_TS_CLI").map(PathBuf::from) {
        if path.is_file() {
            return Ok(Some(path));
        }
        return Err(format!(
            "TRACE_TS_CLI points to missing file: {}",
            path.display()
        ));
    }
    let mut candidates = vec![repo_root().join("dist").join("cli.js")];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        candidates
            .push(home.join("Applications/trace-mcp.app/Contents/Resources/server/dist/cli.js"));
    }
    candidates.push(PathBuf::from(
        "/Applications/trace-mcp.app/Contents/Resources/server/dist/cli.js",
    ));
    Ok(candidates.into_iter().find(|p| p.is_file()))
}

/// Isolated temp directory removed on drop unless `keep()` was called.
#[derive(Debug)]
pub struct TempDir {
    root: PathBuf,
    keep: bool,
}

impl TempDir {
    pub fn new(tag: &str) -> Result<Self, String> {
        let sanitized: String = tag
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "trace-conformance-{}-{}-{n}-{nanos}",
            std::process::id(),
            sanitized
        ));
        fs::create_dir_all(&root)
            .map_err(|e| format!("failed to create temp dir {}: {e}", root.display()))?;
        Ok(Self { root, keep: false })
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    pub fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

/// Recursively copy `src` into `dst` (creating `dst`).
pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("failed to create {}: {e}", dst.display()))?;
    let entries =
        fs::read_dir(src).map_err(|e| format!("failed to read {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read entry in {}: {e}", src.display()))?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to stat {}: {e}", from.display()))?;
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if file_type.is_file() {
            fs::copy(&from, &to).map_err(|e| {
                format!("failed to copy {} -> {}: {e}", from.display(), to.display())
            })?;
        }
    }
    Ok(())
}

/// Extract `golden-mcp-fixture-project.tar.gz` (preserving `.git`) into a temp
/// directory and return the extracted `project/` path.
pub fn extract_fixture_project(tarball: &Path, dest: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dest).map_err(|e| format!("failed to create {}: {e}", dest.display()))?;
    let output = Command::new("tar")
        .arg("-xzf")
        .arg(tarball)
        .arg("-C")
        .arg(dest)
        .output()
        .map_err(|e| format!("failed to run tar: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "tar -xzf {} failed: {}",
            tarball.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let project = dest.join("project");
    if !project.is_dir() {
        return Err(format!(
            "fixture archive {} did not contain project/",
            tarball.display()
        ));
    }
    Ok(project)
}

/// Result of a bounded child process run.
#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub status: std::process::ExitStatus,
    pub stdout: String,
    pub stderr: String,
    pub duration: Duration,
    /// True peak resident set size of the child process (see
    /// [`wait_child_with_rusage`]); `None` when unavailable.
    pub peak_rss_bytes: Option<u64>,
}

/// Exit result of waiting on a child with an optional peak-RSS reading.
#[derive(Debug, Clone, Copy)]
pub struct ChildWait {
    pub status: Option<std::process::ExitStatus>,
    pub timed_out: bool,
    /// Peak resident set size of this child in bytes (`ru_maxrss` normalized
    /// to bytes). `None` when unavailable (non-Unix platforms).
    pub peak_rss_bytes: Option<u64>,
}

/// Poll `child` until it exits or `timeout` elapses, killing and reaping it on
/// timeout. On Unix the child is reaped with `wait4(2)` so `rusage.ru_maxrss`
/// yields the true peak RSS of that child (not the parent's or a wrapper's).
#[cfg(unix)]
pub fn wait_child_with_rusage(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Result<ChildWait, String> {
    use std::os::unix::process::ExitStatusExt;

    let pid = child.id() as libc::pid_t;
    let started = Instant::now();
    let mut status: libc::c_int = 0;
    let mut rusage: libc::rusage = unsafe { std::mem::zeroed() };
    loop {
        let rc = unsafe { libc::wait4(pid, &mut status, libc::WNOHANG, &mut rusage) };
        if rc == pid {
            return Ok(ChildWait {
                status: Some(std::process::ExitStatus::from_raw(status)),
                timed_out: false,
                peak_rss_bytes: rusage_max_rss_bytes(&rusage),
            });
        }
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("wait4 failed while waiting for child: {err}"));
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let mut kill_status: libc::c_int = 0;
            let mut kill_rusage: libc::rusage = unsafe { std::mem::zeroed() };
            let status = loop {
                let rc = unsafe { libc::wait4(pid, &mut kill_status, 0, &mut kill_rusage) };
                if rc == pid {
                    break Some(std::process::ExitStatus::from_raw(kill_status));
                }
                if rc < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break None;
                }
            };
            return Ok(ChildWait {
                status,
                timed_out: true,
                peak_rss_bytes: rusage_max_rss_bytes(&kill_rusage),
            });
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Non-Unix fallback: `std::process` has no child rusage, so peak RSS is
/// unavailable (the command still runs with the same bounded timeout).
#[cfg(not(unix))]
pub fn wait_child_with_rusage(
    child: &mut std::process::Child,
    timeout: Duration,
) -> Result<ChildWait, String> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(ChildWait {
                    status: Some(status),
                    timed_out: false,
                    peak_rss_bytes: None,
                })
            }
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let status = child.wait().ok();
                    return Ok(ChildWait {
                        status,
                        timed_out: true,
                        peak_rss_bytes: None,
                    });
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(err) => return Err(format!("failed while waiting for command: {err}")),
        }
    }
}

/// Normalize `getrusage(2)` `ru_maxrss` to bytes: macOS reports bytes, Linux
/// and the other Unix platforms report kilobytes.
#[cfg(unix)]
fn rusage_max_rss_bytes(rusage: &libc::rusage) -> Option<u64> {
    let raw = rusage.ru_maxrss;
    if raw <= 0 {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        Some(raw as u64)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some((raw as u64).saturating_mul(1024))
    }
}

/// Run `cmd` with piped stdout/stderr and a wall-clock timeout; kill on expiry.
pub fn run_command(cmd: &mut Command, timeout: Duration) -> Result<CommandOutput, String> {
    let started = Instant::now();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn command: {e}"))?;
    let mut stdout_pipe = child.stdout.take().expect("piped stdout");
    let mut stderr_pipe = child.stderr.take().expect("piped stderr");
    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.read_to_end(&mut buf);
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.read_to_end(&mut buf);
        buf
    });

    let wait = wait_child_with_rusage(&mut child, timeout)?;
    if wait.timed_out {
        return Err(format!(
            "command timed out after {} ms",
            timeout.as_millis()
        ));
    }
    let status = wait
        .status
        .ok_or_else(|| "child exited without an exit status".to_string())?;
    let stdout = stdout_thread
        .join()
        .map_err(|_| "stdout reader thread panicked".to_string())?;
    let stderr = stderr_thread
        .join()
        .map_err(|_| "stderr reader thread panicked".to_string())?;
    Ok(CommandOutput {
        status,
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        duration: started.elapsed(),
        peak_rss_bytes: wait.peak_rss_bytes,
    })
}

/// Wrap a command with `/usr/bin/time` so peak RSS can be read from stderr.
pub fn time_wrapped(cmd: &mut Command) -> Command {
    let mut wrapper = Command::new("/usr/bin/time");
    #[cfg(target_os = "macos")]
    wrapper.arg("-l");
    #[cfg(not(target_os = "macos"))]
    wrapper.arg("-v");
    let program = cmd.get_program().to_os_string();
    let args: Vec<std::ffi::OsString> = cmd.get_args().map(|a| a.to_os_string()).collect();
    wrapper.arg(program);
    wrapper.args(args);
    if let Some(cwd) = cmd.get_current_dir() {
        wrapper.current_dir(cwd);
    }
    for (key, value) in cmd.get_envs() {
        if let Some(value) = value {
            wrapper.env(key, value);
        }
    }
    wrapper
}

/// Parse `maximum resident set size` from `/usr/bin/time -l|-v` stderr.
pub fn parse_max_rss_bytes(stderr: &str) -> Option<u64> {
    for line in stderr.lines() {
        let lower = line.to_ascii_lowercase();
        if !lower.contains("maximum resident set size") {
            continue;
        }
        let numeric = line
            .split_whitespace()
            .find_map(|token| token.trim_end_matches(':').parse::<u64>().ok())?;
        if lower.contains("kbytes") {
            return Some(numeric.saturating_mul(1024));
        }
        return Some(numeric);
    }
    None
}

/// Current resident set size of `pid` from `ps -o rss=` (bytes).
pub fn process_rss_bytes(pid: u32) -> Option<u64> {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let kb: u64 = text.trim().parse().ok()?;
    Some(kb.saturating_mul(1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_missing_binary_is_rejected() {
        let missing = std::env::temp_dir().join("trace-conformance-missing-trace-bin");
        let err = resolve_rust_bin(Some(&missing)).unwrap_err();
        assert!(err.contains("Rust binary not found"), "{err}");
        let err = resolve_release_rust_bin(Some(&missing)).unwrap_err();
        assert!(err.contains("Rust binary not found"), "{err}");
    }

    #[test]
    fn explicit_existing_binary_is_honored() {
        let tmp = TempDir::new("resolve-bin").unwrap();
        let path = tmp.path().join(exe_name("trace"));
        fs::write(&path, b"stub").unwrap();
        let canonical = fs::canonicalize(&path).unwrap();
        assert_eq!(resolve_rust_bin(Some(&path)).unwrap(), canonical);
        assert_eq!(resolve_release_rust_bin(Some(&path)).unwrap(), canonical);
    }

    #[cfg(unix)]
    #[test]
    fn run_command_reports_child_peak_rss() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "exit 0"]);
        let output = run_command(&mut cmd, Duration::from_secs(10)).unwrap();
        assert!(output.status.success());
        let peak = output.peak_rss_bytes.expect("rusage peak RSS on unix");
        assert!(peak > 0, "peak RSS should be positive, got {peak}");
    }
}
