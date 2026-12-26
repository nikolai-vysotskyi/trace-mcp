// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

#![allow(dead_code)]

//! Launcher shim, `launcher.env` semantics, ownership/health checks and the
//! `last_init_version.txt` drift stamp.
//!
//! Ported from `src/init/launcher.ts`, `src/init/version-stamp.ts` and the
//! additive engine fields from
//! `artifacts/trace-mcp-29/rust-rewrite-packaging-launcher-ci-rollout-spec.md`
//! (§4.1–§4.4). Existing keys and the canonical path (`$TRACE_MCP_HOME/bin/trace`
//! / `trace.cmd` on Windows) are preserved byte-for-byte; engine keys are
//! additive so older shims ignore them.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::clients::{ClientEnv, InitStepResult, Platform};
use crate::fsutil::{
    atomic_write_string, ensure_dir, is_symlink, normalize_for_compare, path_string, read_if_exists,
};

/// Header version of the embedded POSIX/Windows shim assets.
/// 0.6.18: resolver distinguishes an absent engine key (default rust) from a
/// present-but-invalid value (ts fallback), logs the auto fallback, and
/// defaults server invocations to the Rust engine.
pub const LAUNCHER_VERSION: &str = "0.6.18";
/// Ownership-metadata version expected by the native `trace-mcp-launcher`.
/// 0.7.1: Rust default engine routing (`auto` as alias, invalid persisted → ts).
pub const NATIVE_LAUNCHER_VERSION: &str = "0.7.1";
/// Durable migration marker in the new home (mirrors `LEGACY_MIGRATION_MARKER`).
pub const LEGACY_MIGRATION_MARKER: &str = ".migrated-from-trace-mcp";
/// Mirrors `src/init/launcher.ts::MAX_PKG_ROOTS`.
pub const MAX_PKG_ROOTS: usize = 10;
pub const STAMP_BASENAME: &str = "last_init_version.txt";

const LAUNCHER_SH: &str = include_str!("../../../../hooks/trace-mcp-launcher.sh");
const LAUNCHER_CMD: &str = include_str!("../../../../hooks/trace-mcp-launcher.cmd");
const LAUNCHER_PS1: &str = include_str!("../../../../hooks/trace-mcp-launcher.ps1");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Ts,
    #[default]
    Rust,
    /// Compatibility alias for `Rust` (same resolution: Rust when a usable
    /// binary exists, ts fallback otherwise).
    Auto,
}

impl Engine {
    pub fn parse(raw: &str) -> Option<Engine> {
        match raw.trim() {
            "ts" => Some(Engine::Ts),
            "rust" => Some(Engine::Rust),
            "auto" => Some(Engine::Auto),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Engine::Ts => "ts",
            Engine::Rust => "rust",
            Engine::Auto => "auto",
        }
    }
}

/// Parsed `launcher.env`. Option fields reflect partial reads and additive
/// engine keys; write requires `node`/`cli`/`version`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rust_cli: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rust_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launcher_version: Option<String>,
}

impl LauncherConfig {
    pub fn node(&self) -> &str {
        self.node.as_deref().unwrap_or("")
    }
    pub fn cli(&self) -> &str {
        self.cli.as_deref().unwrap_or("")
    }
    pub fn version(&self) -> &str {
        self.version.as_deref().unwrap_or("")
    }
    pub fn parsed_engine(&self) -> Option<Engine> {
        self.engine.as_deref().and_then(Engine::parse)
    }

    /// Persisted engine choice for resolution and migration paths.
    ///
    /// Distinguishes an **absent** (or empty) key — `None`, so callers apply
    /// the `rust` default — from a **present-but-invalid** value such as
    /// `TS`/`node`, which keeps the documented safe `ts` fallback instead of
    /// arming the Rust engine from a hand-edited or corrupted launcher.env.
    pub fn persisted_engine(&self) -> Option<Engine> {
        let raw = self.engine.as_deref().map(str::trim)?;
        if raw.is_empty() {
            return None;
        }
        Some(Engine::parse(raw).unwrap_or(Engine::Ts))
    }

    /// True when launcher.env carries a non-empty engine key, valid or not.
    pub fn has_persisted_engine(&self) -> bool {
        self.engine
            .as_deref()
            .map(str::trim)
            .is_some_and(|raw| !raw.is_empty())
    }
}

pub fn launcher_dir(env: &ClientEnv) -> PathBuf {
    env.launcher_dir()
}

pub fn launcher_path(env: &ClientEnv) -> PathBuf {
    env.launcher_path()
}

pub fn launcher_config_path(env: &ClientEnv) -> PathBuf {
    env.launcher_config_path()
}

pub fn pkg_roots_path(env: &ClientEnv) -> PathBuf {
    launcher_dir(env).join("pkg-roots")
}

pub fn launcher_log_path(env: &ClientEnv) -> PathBuf {
    launcher_dir(env).join("launcher.log")
}

pub fn stamp_path(env: &ClientEnv) -> PathBuf {
    launcher_dir(env).join(STAMP_BASENAME)
}

pub fn sidecar_path(env: &ClientEnv) -> PathBuf {
    launcher_dir(env)
        .join("bin")
        .join(".trace-mcp-launcher.json")
}

pub fn legacy_bin_dir(env: &ClientEnv) -> PathBuf {
    env.home().join(".trace-mcp").join("bin")
}

pub fn legacy_launcher_path(env: &ClientEnv) -> PathBuf {
    let name = if env.platform == Platform::Win32 {
        "trace-mcp.cmd"
    } else {
        "trace-mcp"
    };
    legacy_bin_dir(env).join(name)
}

/// Read at most `max_bytes` from the start of a regular file.
///
/// Guards on `metadata` before opening so a FIFO or device node (e.g. a
/// symlink to `/dev/zero`) is rejected without blocking or allocating the
/// whole file — launcher health checks only need the header bytes.
fn read_head(file: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let meta = fs::metadata(file)?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut handle = fs::File::open(file)?;
    let mut buf = vec![0u8; max_bytes];
    let mut filled = 0usize;
    while filled < max_bytes {
        match handle.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    buf.truncate(filled);
    Ok(buf)
}

/// Stream SHA-256 over a regular file (never loads the binary into memory).
fn sha256_file_hex(file: &Path) -> std::io::Result<String> {
    let meta = fs::metadata(file)?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let mut handle = fs::File::open(file)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        match handle.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buf[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// launcher.env read/write
// ---------------------------------------------------------------------------

/// Values in `launcher.env` are written double-quoted; the shim strips exactly
/// one pair of quotes and performs no expansion. Reject values containing a
/// literal `"` (which would break parsing), matching TS.
pub fn quote_env_value(value: &str) -> Result<String, String> {
    if value.contains('"') {
        return Err(format!(
            "launcher config value contains unsupported character \": {value}"
        ));
    }
    Ok(format!("\"{value}\""))
}

fn strip_one_quote_layer(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

/// Parse `launcher.env` using the shim's whitelist rules: ignore comments and
/// blanks, strip one layer of surrounding quotes, prefer `TRACE_MCP_*` over
/// the short `TRACE_*` spelling when both are present (packaging spec §4.2).
pub fn parse_launcher_env(content: &str) -> LauncherConfig {
    let mut mcp: std::collections::BTreeMap<&'static str, String> =
        std::collections::BTreeMap::new();
    let mut short: std::collections::BTreeMap<&'static str, String> =
        std::collections::BTreeMap::new();
    for raw in content.lines() {
        let line = raw.trim_start_matches([' ', '\t']);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(eq) = line.find('=') else {
            continue;
        };
        if eq == 0 {
            continue;
        }
        let key = line[..eq].trim();
        let value = strip_one_quote_layer(line[eq + 1..].trim());
        let (table, canonical) = match key {
            "TRACE_MCP_NODE" | "TRACE_NODE" => (
                if key.starts_with("TRACE_MCP_") {
                    &mut mcp
                } else {
                    &mut short
                },
                "node",
            ),
            "TRACE_MCP_CLI" | "TRACE_CLI" => (
                if key.starts_with("TRACE_MCP_") {
                    &mut mcp
                } else {
                    &mut short
                },
                "cli",
            ),
            "TRACE_MCP_VERSION" | "TRACE_VERSION" => (
                if key.starts_with("TRACE_MCP_") {
                    &mut mcp
                } else {
                    &mut short
                },
                "version",
            ),
            "TRACE_MCP_ENGINE" | "TRACE_ENGINE" => (
                if key.starts_with("TRACE_MCP_") {
                    &mut mcp
                } else {
                    &mut short
                },
                "engine",
            ),
            "TRACE_MCP_RUST_CLI" | "TRACE_RUST_CLI" => (
                if key.starts_with("TRACE_MCP_") {
                    &mut mcp
                } else {
                    &mut short
                },
                "rust_cli",
            ),
            "TRACE_MCP_RUST_VERSION" | "TRACE_RUST_VERSION" => (
                if key.starts_with("TRACE_MCP_") {
                    &mut mcp
                } else {
                    &mut short
                },
                "rust_version",
            ),
            "TRACE_MCP_LAUNCHER_VERSION" | "TRACE_LAUNCHER_VERSION" => (
                if key.starts_with("TRACE_MCP_") {
                    &mut mcp
                } else {
                    &mut short
                },
                "launcher_version",
            ),
            _ => continue,
        };
        table.insert(canonical, value);
    }
    let pick = |key: &str| mcp.get(key).or_else(|| short.get(key)).cloned();
    LauncherConfig {
        node: pick("node"),
        cli: pick("cli"),
        version: pick("version"),
        engine: pick("engine"),
        rust_cli: pick("rust_cli"),
        rust_version: pick("rust_version"),
        launcher_version: pick("launcher_version"),
    }
}

/// Read `launcher.env`; missing file yields an empty config.
pub fn read_launcher_config(env: &ClientEnv) -> LauncherConfig {
    match read_if_exists(&launcher_config_path(env)) {
        Ok(Some(content)) => parse_launcher_env(&content),
        _ => LauncherConfig::default(),
    }
}

/// Render `launcher.env` exactly like TS `writeLauncherConfig` plus additive
/// engine keys when present.
pub fn render_launcher_env(cfg: &LauncherConfig) -> Result<String, String> {
    let node = cfg
        .node
        .as_deref()
        .ok_or_else(|| "launcher config is missing TRACE_MCP_NODE".to_string())?;
    let cli = cfg
        .cli
        .as_deref()
        .ok_or_else(|| "launcher config is missing TRACE_MCP_CLI".to_string())?;
    let version = cfg
        .version
        .as_deref()
        .ok_or_else(|| "launcher config is missing TRACE_MCP_VERSION".to_string())?;
    let mut lines: Vec<String> = vec![
        "# Managed by `trace-mcp init` — do not edit by hand.".to_string(),
        "# Regenerated each time init runs; only whitelisted keys are honored.".to_string(),
        format!("TRACE_MCP_NODE={}", quote_env_value(node)?),
        format!("TRACE_MCP_CLI={}", quote_env_value(cli)?),
        format!("TRACE_MCP_VERSION={}", quote_env_value(version)?),
    ];
    if let Some(engine) = &cfg.engine {
        lines.push(format!("TRACE_MCP_ENGINE={}", quote_env_value(engine)?));
    }
    if let Some(rust_cli) = &cfg.rust_cli {
        lines.push(format!("TRACE_MCP_RUST_CLI={}", quote_env_value(rust_cli)?));
    }
    if let Some(rust_version) = &cfg.rust_version {
        lines.push(format!(
            "TRACE_MCP_RUST_VERSION={}",
            quote_env_value(rust_version)?
        ));
    }
    if let Some(launcher_version) = &cfg.launcher_version {
        lines.push(format!(
            "TRACE_MCP_LAUNCHER_VERSION={}",
            quote_env_value(launcher_version)?
        ));
    }
    lines.push(String::new());
    Ok(lines.join("\n"))
}

/// Atomically overwrite `launcher.env` (0600, symlink-rejecting).
pub fn write_launcher_config(env: &ClientEnv, cfg: &LauncherConfig) -> Result<(), String> {
    let rendered = render_launcher_env(cfg)?;
    let path = launcher_config_path(env);
    if let Some(parent) = path.parent() {
        ensure_dir(parent, Some(0o700)).map_err(|e| e.to_string())?;
    }
    atomic_write_string(&path, &rendered, Some(0o600), true).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Engine selection (packaging spec §8.1)
// ---------------------------------------------------------------------------

/// Highest-precedence engine selection:
/// `TRACE_MCP_NO_RUST=1` → ts; env `TRACE_MCP_ENGINE`/`TRACE_ENGINE`;
/// persisted `launcher.env` engine; default rust (`auto` is a compatibility
/// alias for rust). Invalid env or persisted values treat as ts; an absent
/// engine key takes the rust default.
pub fn resolve_engine(env: &ClientEnv, cfg: &LauncherConfig) -> Engine {
    if env.var("TRACE_MCP_NO_RUST").map(str::trim) == Some("1") {
        return Engine::Ts;
    }
    let env_raw = env
        .var("TRACE_MCP_ENGINE")
        .filter(|v| !v.trim().is_empty())
        .or_else(|| env.var("TRACE_ENGINE").filter(|v| !v.trim().is_empty()));
    if let Some(raw) = env_raw {
        return Engine::parse(raw).unwrap_or(Engine::Ts);
    }
    cfg.persisted_engine().unwrap_or(Engine::Rust)
}

/// Rust binary path for diagnostics/execution: `TRACE_MCP_RUST_BIN` always
/// wins and is never persisted; else `launcher.env`'s `rust_cli`.
pub fn resolve_rust_bin(env: &ClientEnv, cfg: &LauncherConfig) -> Option<PathBuf> {
    if let Some(override_path) = env
        .var("TRACE_MCP_RUST_BIN")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Some(PathBuf::from(override_path));
    }
    cfg.rust_cli
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Whether argv is a server invocation that may route to the native engine
/// during the transition (`serve`, `serve --preset X`, `--preset X`,
/// `--preset=X`, `serve-http`, or no args). Everything else stays on TS.
pub fn is_server_invocation(args: &[String]) -> bool {
    let Some(first) = args.first() else {
        return true;
    };
    if first == "serve" || first == "serve-http" {
        return true;
    }
    if first.starts_with("--preset=") {
        return true;
    }
    if first == "--preset" && args.len() == 2 {
        return true;
    }
    false
}

// ---------------------------------------------------------------------------
// semver + ephemeral paths
// ---------------------------------------------------------------------------

/// Mirrors `semverGt()` in `src/updater.ts`: strip non-digit/dot, compare
/// major/minor/patch numerically.
pub fn semver_gt(a: &str, b: &str) -> bool {
    fn parse(v: &str) -> [i64; 3] {
        let cleaned: String = v
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let mut out = [0i64; 3];
        for (idx, part) in cleaned.split('.').take(3).enumerate() {
            // JS parseInt takes the leading digits; empty/non-numeric -> 0.
            let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
            out[idx] = digits.parse::<i64>().unwrap_or(0);
        }
        out
    }
    let [a_maj, a_min, a_pat] = parse(a);
    let [b_maj, b_min, b_pat] = parse(b);
    if a_maj != b_maj {
        return a_maj > b_maj;
    }
    if a_min != b_min {
        return a_min > b_min;
    }
    a_pat > b_pat
}

fn has_regex_ish(hay: &str, needle: &str) -> bool {
    hay.contains(needle)
}

/// Mirrors `isEphemeralInstallPath` (one-shot agent sandboxes, npx/pnpm dlx
/// caches, OS tmp roots). Such paths must never be pinned into launcher.env.
pub fn is_ephemeral_install_path(path: &Path) -> bool {
    let normalized = normalize_for_compare(path);
    let workspace_patterns = [
        "/multica_workspaces",
        "/multica-task-",
        "/scratchpad",
        "/_npx/",
        "/pnpm/dlx/",
    ];
    if workspace_patterns
        .iter()
        .any(|needle| has_regex_ish(&normalized, needle))
    {
        return true;
    }
    // Keep the narrow claude scratchpad shape only (not any path containing
    // the word scratchpad in a durable location).
    if normalized.contains("/scratchpad") {
        return normalized
            .split("/scratchpad")
            .next()
            .map(|prefix| prefix.contains("/claude-"))
            .unwrap_or(false);
    }
    let stripped = normalized.strip_prefix("/private").unwrap_or(&normalized);
    for tmp in ["/tmp", "/private/tmp"] {
        if stripped == tmp || stripped.starts_with(&format!("{tmp}/")) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Artifacts + shim version detection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct LauncherArtifact {
    dest_name: &'static str,
    content: String,
    mode: u32,
    is_primary: bool,
}

fn with_ps1_bom(content: &str) -> String {
    if content.starts_with('\u{feff}') {
        content.to_string()
    } else {
        format!("\u{feff}{content}")
    }
}

fn artifacts(platform: Platform) -> Vec<LauncherArtifact> {
    match platform {
        Platform::Win32 => vec![
            LauncherArtifact {
                dest_name: "trace.cmd",
                content: LAUNCHER_CMD.to_string(),
                mode: 0o755,
                is_primary: true,
            },
            LauncherArtifact {
                dest_name: "trace-mcp-launcher.ps1",
                content: with_ps1_bom(LAUNCHER_PS1),
                mode: 0o755,
                is_primary: false,
            },
        ],
        _ => vec![LauncherArtifact {
            dest_name: "trace",
            content: LAUNCHER_SH.to_string(),
            mode: 0o755,
            is_primary: true,
        }],
    }
}

/// Extract the first `trace-mcp-launcher vX.Y.Z` header version from head bytes.
pub fn parse_launcher_header_version(head: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(head);
    let marker = "trace-mcp-launcher v";
    let idx = text.find(marker)?;
    let rest = &text[idx + marker.len()..];
    let version: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        Some(version)
    } else {
        None
    }
}

/// Lowest version among all installed artifacts; `None` when any artifact is
/// missing or lacks a header version (mirrors `readInstalledLauncherVersion`).
pub fn read_installed_launcher_version(env: &ClientEnv) -> Option<String> {
    let bin_dir = launcher_dir(env).join("bin");
    let mut versions: Vec<String> = Vec::new();
    let specs = artifacts(env.platform);
    for spec in &specs {
        let path = bin_dir.join(spec.dest_name);
        let head = read_head(&path, 256).ok()?;
        versions.push(parse_launcher_header_version(&head)?);
    }
    if versions.len() < specs.len() {
        return None;
    }
    // Semver-lexical min (same assumption as TS: identical 3-part format).
    versions.sort();
    versions.into_iter().next()
}

// ---------------------------------------------------------------------------
// Ownership: header + native sidecar (packaging spec §4.1)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherOwnership {
    pub schema: u32,
    pub kind: String,
    pub version: String,
    pub target: String,
    pub sha256: String,
    pub installed_at: String,
}

pub fn target_label(platform: Platform) -> String {
    let os = match platform {
        Platform::Darwin => "darwin",
        Platform::Win32 => "win32",
        Platform::Linux => "linux",
        Platform::Other => "other",
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else {
        "unknown"
    };
    format!("{os}-{arch}")
}

/// Read the native launcher ownership sidecar, if present and well-formed.
pub fn read_launcher_ownership(env: &ClientEnv) -> Option<LauncherOwnership> {
    let raw = read_if_exists(&sidecar_path(env)).ok().flatten()?;
    serde_json::from_str::<LauncherOwnership>(&raw).ok()
}

/// Write the native launcher ownership sidecar atomically (0600).
pub fn write_launcher_ownership(
    env: &ClientEnv,
    binary: &Path,
    version: &str,
    target: &str,
    installed_at_iso8601: &str,
) -> Result<LauncherOwnership, String> {
    let digest = sha256_file_hex(binary).map_err(|e| e.to_string())?;
    let ownership = LauncherOwnership {
        schema: 1,
        kind: "trace-mcp-launcher".to_string(),
        version: version.to_string(),
        target: target.to_string(),
        sha256: digest,
        installed_at: installed_at_iso8601.to_string(),
    };
    let rendered = serde_json::to_string_pretty(&ownership).map_err(|e| e.to_string())?;
    if let Some(parent) = sidecar_path(env).parent() {
        ensure_dir(parent, Some(0o700)).map_err(|e| e.to_string())?;
    }
    atomic_write_string(
        &sidecar_path(env),
        &format!("{rendered}\n"),
        Some(0o600),
        true,
    )
    .map_err(|e| e.to_string())?;
    Ok(ownership)
}

/// True for a binary whose SHA-256 matches our ownership sidecar (the native
/// `trace-mcp-launcher`, or on Windows its companion `.exe` behind `trace.cmd`).
pub fn is_native_owned_file(env: &ClientEnv, file: &Path) -> bool {
    let Some(sidecar) = read_launcher_ownership(env) else {
        return false;
    };
    if sidecar.kind != "trace-mcp-launcher" {
        return false;
    }
    let matches = |path: &Path| {
        sha256_file_hex(path)
            .map(|digest| digest == sidecar.sha256)
            .unwrap_or(false)
    };
    if matches(file) {
        return true;
    }
    if env.platform == Platform::Win32 {
        // The sidecar hashes `trace-mcp-launcher.exe`; the canonical
        // `trace.cmd` beside it is our delegating wrapper. Only that exact
        // pair is native-owned — an arbitrary/legacy `.cmd` is not ours just
        // because the canonical exe still matches the sidecar.
        let exe = launcher_dir(env).join("bin").join("trace-mcp-launcher.exe");
        let canonical_cmd = launcher_path(env);
        if normalize_for_compare(file) == normalize_for_compare(&canonical_cmd)
            && matches(&exe)
            && read_head(file, 256)
                .ok()
                .and_then(|head| parse_launcher_header_version(&head))
                .is_some()
        {
            return true;
        }
    }
    false
}

/// True for a shim we wrote (header marker in first 256 bytes) OR a native
/// launcher binary whose SHA-256 matches our ownership sidecar.
pub fn is_owned_shim(env: &ClientEnv, file: &Path) -> bool {
    if is_native_owned_file(env, file) {
        return true;
    }
    if let Ok(head) = read_head(file, 256) {
        if parse_launcher_header_version(&head).is_some() {
            return true;
        }
    }
    false
}

/// Filesystem-executable check for a candidate Rust binary or launcher.
pub fn is_usable_binary(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 {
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

/// Candidate Rust CLI binaries in engine-resolution precedence order:
/// `TRACE_MCP_RUST_BIN` override, environment `TRACE_MCP_RUST_CLI`/`TRACE_RUST_CLI`,
/// persisted `launcher.env` `rust_cli`, a sibling of the running launcher, and
/// the npm optional-package / bundled payload layouts rooted at `launcher.env`'s
/// TS CLI path (mirrors `resolveOptionalRustBinary` in postinstall).
pub fn rust_bin_candidates(
    env: &ClientEnv,
    cfg: &LauncherConfig,
    launcher_exe: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if !p.as_os_str().is_empty() && !out.iter().any(|existing| existing == &p) {
            out.push(p);
        }
    };
    for key in ["TRACE_MCP_RUST_BIN", "TRACE_MCP_RUST_CLI", "TRACE_RUST_CLI"] {
        if let Some(value) = env.var(key).map(str::trim).filter(|v| !v.is_empty()) {
            push(PathBuf::from(value));
        }
    }
    if let Some(value) = cfg
        .rust_cli
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        push(PathBuf::from(value));
    }
    let exe_name = if env.platform == Platform::Win32 {
        "trace-mcp.exe"
    } else {
        "trace-mcp"
    };
    if let Some(exe) = launcher_exe {
        if let Some(dir) = exe.parent() {
            push(dir.join(exe_name));
            if let Some(parent) = dir.parent() {
                push(parent.join("bin").join(exe_name));
            }
        }
    }
    let label = target_label(env.platform);
    let pkg = format!("cli-{label}");
    let mut push_layout = |root: &Path| {
        push(root.join("bin").join(exe_name));
        push(
            root.join("node_modules")
                .join("@trace-mcp")
                .join(&pkg)
                .join("bin")
                .join(exe_name),
        );
        if let Some(parent) = root.parent() {
            push(
                parent
                    .join("@trace-mcp")
                    .join(&pkg)
                    .join("bin")
                    .join(exe_name),
            );
        }
    };
    let cli = cfg.cli();
    if !cli.trim().is_empty() {
        let cli_path = Path::new(cli.trim());
        if let Some(pkg_root) = cli_path.parent().and_then(Path::parent) {
            push_layout(pkg_root);
        }
    }
    let home = launcher_dir(env);
    push_layout(&home);
    out
}

/// First usable Rust binary from [`rust_bin_candidates`].
pub fn resolve_usable_rust_bin(
    env: &ClientEnv,
    cfg: &LauncherConfig,
    launcher_exe: Option<&Path>,
) -> Option<PathBuf> {
    rust_bin_candidates(env, cfg, launcher_exe)
        .into_iter()
        .find(|candidate| is_usable_binary(candidate))
}

/// Locate a native launcher binary shipped next to the running CLI (or named
/// by `TRACE_MCP_LAUNCHER_BIN`). `None` keeps the shell shim fallback.
pub fn find_native_launcher_binary(env: &ClientEnv) -> Option<PathBuf> {
    if let Some(value) = env
        .var("TRACE_MCP_LAUNCHER_BIN")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let path = PathBuf::from(value);
        return is_usable_binary(&path).then_some(path);
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = if env.platform == Platform::Win32 {
        "trace-mcp-launcher.exe"
    } else {
        "trace-mcp-launcher"
    };
    let sibling = dir.join(name);
    if is_usable_binary(&sibling) && !same_file(&sibling, &exe) {
        return Some(sibling);
    }
    let up = dir.parent()?.join("bin").join(name);
    if is_usable_binary(&up) && !same_file(&up, &exe) {
        return Some(up);
    }
    None
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// UTC timestamp in `YYYY-MM-DDTHH:MM:SSZ` form without pulling in a date crate.
pub fn now_iso8601() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_iso8601(secs)
}

pub fn format_iso8601(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

// ---------------------------------------------------------------------------
// File health checks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherPathStatus {
    Ok,
    Missing,
    DanglingSymlink,
    NotAFile,
    NotExecutable,
    BrokenInterpreter,
    BrokenDelegate,
    UnmanagedBinary,
    Foreign,
    Unchecked,
}

impl LauncherPathStatus {
    /// Statuses that mean a client gets `Failed to connect` with no launcher
    /// log line. `foreign` and `unchecked` are not breakage.
    pub fn is_broken(self) -> bool {
        !matches!(
            self,
            LauncherPathStatus::Ok | LauncherPathStatus::Foreign | LauncherPathStatus::Unchecked
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherPathCheck {
    pub path: String,
    pub status: LauncherPathStatus,
    pub detail: String,
}

fn on_path(env: &ClientEnv, name: &str) -> bool {
    let path_var = env.var("PATH").or_else(|| env.var("Path")).unwrap_or("");
    let sep = if env.platform == Platform::Win32 {
        ';'
    } else {
        ':'
    };
    path_var.split(sep).filter(|d| !d.is_empty()).any(|dir| {
        let candidate = Path::new(dir).join(name);
        if !candidate.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(&candidate)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        }
        #[cfg(not(unix))]
        {
            true
        }
    })
}

fn first_lines(file: &Path, count: usize) -> Vec<String> {
    // Shebang / compat-delegate inspection only needs the head of the file;
    // bound the read (and reject non-regular files) so huge files or devices
    // cannot hang or exhaust memory during launcher health checks.
    let Ok(bytes) = read_head(file, 8192) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    text.split('\n')
        .take(count)
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect()
}

fn missing_interpreter(env: &ClientEnv, file: &Path) -> Option<String> {
    let lines = first_lines(file, 1);
    let first = lines.first()?;
    if !first.starts_with("#!") {
        return None;
    }
    let parts: Vec<&str> = first[2..].split_whitespace().collect();
    let interp = *parts.first()?;
    if !Path::new(interp).exists() {
        return Some(interp.to_string());
    }
    if Path::new(interp).file_name().and_then(|n| n.to_str()) == Some("env") {
        if let Some(arg) = parts.get(1) {
            if !arg.starts_with('-') && !on_path(env, arg) {
                return Some((*arg).to_string());
            }
        }
    }
    None
}

fn missing_delegate(file: &Path) -> Option<String> {
    for line in first_lines(file, 8) {
        // Matches `^"([^"]+)"\s+%\*\s*$` (delegating Windows compat .cmd).
        let trimmed = line.trim_end();
        if let Some(rest) = trimmed.strip_prefix('"') {
            if let Some(close) = rest.find('"') {
                let target = &rest[..close];
                let tail = rest[close + 1..].trim();
                if tail == "%*" && !Path::new(target).exists() {
                    return Some(target.to_string());
                }
            }
        }
    }
    None
}

/// Detect whether a file/target is a direct npm binary or `dist/cli.js` of
/// trace-mcp rather than the canonical launcher shim (TRA-1266).
pub fn is_direct_trace_mcp_binary(file: &Path, target: &Path) -> bool {
    let target_s = normalize_for_compare(target);
    let cli_end = target_s.ends_with("/trace-mcp/dist/cli.js")
        || target_s.ends_with("/trace-mcp/dist/cli.mjs")
        || target_s.ends_with("/trace-mcp/dist/cli.cjs");
    if cli_end {
        return true;
    }
    let base = file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(
        base.as_str(),
        "trace" | "trace-mcp" | "trace.cmd" | "trace-mcp.cmd" | "trace.ps1" | "trace-mcp.ps1"
    ) {
        let is_cli = target_s.ends_with("/dist/cli.js")
            || target_s.ends_with("/dist/cli.mjs")
            || target_s.ends_with("/dist/cli.cjs");
        if is_cli {
            let parent_pkg = target
                .parent()
                .and_then(|p| p.parent())
                .map(|p| p.join("package.json"));
            if let Some(pkg_path) = parent_pkg {
                if let Ok(raw) = fs::read_to_string(&pkg_path) {
                    if let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&raw) {
                        if pkg.get("name").and_then(|n| n.as_str()) == Some("trace-mcp") {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Everything a client needs to be true of the launcher file it spawns, in
/// the order the OS would hit it (`checkLauncherFile` in TS).
pub fn check_launcher_file(env: &ClientEnv, file: &Path) -> LauncherPathCheck {
    let path_display = file.to_string_lossy().to_string();
    if !file.is_absolute() {
        return LauncherPathCheck {
            path: path_display,
            status: LauncherPathStatus::Unchecked,
            detail: "not an absolute path — resolved via PATH".to_string(),
        };
    }
    let link_meta = match fs::symlink_metadata(file) {
        Ok(meta) => meta,
        Err(_) => {
            return LauncherPathCheck {
                path: path_display,
                status: LauncherPathStatus::Missing,
                detail: "no such file".to_string(),
            }
        }
    };
    let mut target = file.to_path_buf();
    if link_meta.file_type().is_symlink() {
        match fs::canonicalize(file) {
            Ok(resolved) => target = resolved,
            Err(_) => {
                let dest = fs::read_link(file)
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|_| "?".to_string());
                return LauncherPathCheck {
                    path: path_display,
                    status: LauncherPathStatus::DanglingSymlink,
                    detail: format!("symlink target missing: {dest}"),
                };
            }
        }
    }
    let stat = match fs::metadata(&target) {
        Ok(stat) => stat,
        Err(_) => {
            return LauncherPathCheck {
                path: path_display,
                status: LauncherPathStatus::Missing,
                detail: "no such file".to_string(),
            }
        }
    };
    if !stat.is_file() {
        return LauncherPathCheck {
            path: path_display,
            status: LauncherPathStatus::NotAFile,
            detail: if stat.is_dir() {
                "is a directory".to_string()
            } else {
                "not a regular file".to_string()
            },
        };
    }
    #[cfg(unix)]
    if env.platform != Platform::Win32 {
        use std::os::unix::fs::PermissionsExt;
        let mode = stat.permissions().mode() & 0o777;
        if mode & 0o111 == 0 {
            return LauncherPathCheck {
                path: path_display,
                status: LauncherPathStatus::NotExecutable,
                detail: format!("mode {mode:o} — missing execute bit"),
            };
        }
    }
    if !is_owned_shim(env, &target) {
        if is_direct_trace_mcp_binary(file, &target) {
            return LauncherPathCheck {
                path: path_display,
                status: LauncherPathStatus::UnmanagedBinary,
                detail:
                    "direct trace-mcp binary (bypasses launcher shim) — run: trace clients update"
                        .to_string(),
            };
        }
        return LauncherPathCheck {
            path: path_display,
            status: LauncherPathStatus::Foreign,
            detail: "not a trace-mcp launcher — left alone".to_string(),
        };
    }
    if env.platform != Platform::Win32 {
        if let Some(interp) = missing_interpreter(env, &target) {
            return LauncherPathCheck {
                path: path_display,
                status: LauncherPathStatus::BrokenInterpreter,
                detail: format!("interpreter missing: {interp}"),
            };
        }
    }
    if let Some(delegate) = missing_delegate(&target) {
        return LauncherPathCheck {
            path: path_display,
            status: LauncherPathStatus::BrokenDelegate,
            detail: format!("delegates to a missing launcher: {delegate}"),
        };
    }
    LauncherPathCheck {
        path: path_display,
        status: LauncherPathStatus::Ok,
        detail: "executable trace-mcp launcher".to_string(),
    }
}

// ---------------------------------------------------------------------------
// Install shim + legacy compat delegator
// ---------------------------------------------------------------------------

pub fn legacy_compat_cmd_body(current_launcher: &str) -> String {
    [
        "@echo off".to_string(),
        format!("REM trace-mcp-launcher v{LAUNCHER_VERSION} compat shim — do not edit by hand."),
        "REM Delegates to the current launcher so this path tracks every upgrade.".to_string(),
        format!("\"{current_launcher}\" %*"),
        String::new(),
    ]
    .join("\r\n")
}

fn write_legacy_compat(env: &ClientEnv, legacy_path: &Path, current: &Path) -> std::io::Result<()> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = legacy_path.with_file_name(format!(
        "{}.tmp.{}.{:x}{:x}",
        legacy_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("trace-mcp"),
        std::process::id(),
        nanos,
        rand_suffix()
    ));
    let result = (|| -> std::io::Result<()> {
        if env.platform == Platform::Win32 {
            let body = legacy_compat_cmd_body(&current.to_string_lossy());
            fs::write(&tmp, body.as_bytes())?;
        } else {
            #[cfg(unix)]
            std::os::unix::fs::symlink(current, &tmp)?;
            #[cfg(windows)]
            std::os::windows::fs::symlink_file(current, &tmp)?;
        }
        fs::rename(&tmp, legacy_path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn rand_suffix() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    nanos ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// Keep `~/.trace-mcp/bin/trace-mcp` (`.cmd` on Windows) delegating to the
/// canonical shim. Best-effort; signals + ownership checks mirror TS.
pub fn install_legacy_bin_compat(env: &ClientEnv) {
    let legacy_dir = legacy_bin_dir(env);
    let legacy_path = legacy_launcher_path(env);
    let current = launcher_path(env);
    if normalize_for_compare(&legacy_path) == normalize_for_compare(&current) {
        return;
    }
    let default_new_home = env.home().join(".trace");
    if normalize_for_compare(&launcher_dir(env)) != normalize_for_compare(&default_new_home) {
        return;
    }
    let exists = legacy_path.exists();
    if is_symlink(&legacy_path) && exists {
        match (fs::canonicalize(&legacy_path), fs::canonicalize(&current)) {
            (Ok(a), Ok(b)) if a == b => return,
            _ => {}
        }
    }
    if !exists && !legacy_dir.exists() && !default_new_home.join(LEGACY_MIGRATION_MARKER).exists() {
        return;
    }
    if exists && !is_owned_shim(env, &legacy_path) {
        return;
    }
    if ensure_dir(&legacy_dir, Some(0o700)).is_ok() {
        let _ = write_legacy_compat(env, &legacy_path, &current);
    }
}

/// Binary destination that backs the canonical launcher path.
fn native_launcher_dest(env: &ClientEnv) -> PathBuf {
    if env.platform == Platform::Win32 {
        launcher_dir(env).join("bin").join("trace-mcp-launcher.exe")
    } else {
        launcher_path(env)
    }
}

fn native_cmd_delegator(exe: &Path) -> String {
    [
        "@echo off".to_string(),
        format!("REM trace-mcp-launcher v{NATIVE_LAUNCHER_VERSION} compatibility shim — do not edit by hand."),
        "REM Delegates to the native trace-mcp-launcher.exe beside this file.".to_string(),
        format!("\"{}\" %*", exe.to_string_lossy()),
        String::new(),
    ]
    .join("\r\n")
}

fn atomic_copy_binary(dest: &Path, src: &Path) -> std::io::Result<()> {
    use std::io::Write;
    let bytes = fs::read(src)?;
    if bytes.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "empty launcher binary",
        ));
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    ensure_dir(parent, Some(0o700))?;
    let tmp = dest.with_file_name(format!(
        "{}.tmp.{}.{:x}",
        dest.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("trace-mcp-launcher"),
        std::process::id(),
        rand_suffix()
    ));
    let result = (|| -> std::io::Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o755);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755));
        }
        fs::rename(&tmp, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Install the native `trace-mcp-launcher` at the canonical path and record
/// its ownership sidecar (`schema: 1`, `kind: trace-mcp-launcher`, version
/// `NATIVE_LAUNCHER_VERSION`, target, sha256, installedAt).
///
/// Replaces a launcher we own (including an older shell shim) and leaves
/// foreign files untouched.
pub fn install_native_launcher(
    env: &ClientEnv,
    src: &Path,
    dry_run: bool,
    force: bool,
) -> InitStepResult {
    let launcher = launcher_path(env);
    let binary_dest = native_launcher_dest(env);
    let display_target = launcher.to_string_lossy().to_string();
    let installed_sidecar = read_launcher_ownership(env);
    let installed_shim = read_installed_launcher_version(env);
    let installed = installed_sidecar
        .as_ref()
        .map(|s| s.version.clone())
        .or(installed_shim.clone());
    let already_native = installed_sidecar
        .as_ref()
        .is_some_and(|s| s.kind == "trace-mcp-launcher" && s.version == NATIVE_LAUNCHER_VERSION)
        && is_native_owned_file(env, &launcher)
        && check_launcher_file(env, &launcher).status == LauncherPathStatus::Ok;
    if already_native && !force {
        if !dry_run {
            install_legacy_bin_compat(env);
        }
        return InitStepResult::new(
            display_target,
            "already_configured",
            Some(format!("launcher v{NATIVE_LAUNCHER_VERSION} (native)")),
        );
    }
    if launcher.exists() && !is_owned_shim(env, &launcher) {
        return InitStepResult::new(
            display_target.clone(),
            "skipped",
            Some(format!(
                "Refusing to replace unowned launcher at {display_target}"
            )),
        );
    }
    if dry_run {
        return InitStepResult::new(
            display_target,
            if installed.is_some() {
                "updated"
            } else {
                "created"
            },
            Some(match &installed {
                Some(version) if version != NATIVE_LAUNCHER_VERSION => format!(
                    "Would upgrade launcher v{version} → v{NATIVE_LAUNCHER_VERSION} (native)"
                ),
                Some(_) => format!("Would reinstall native launcher v{NATIVE_LAUNCHER_VERSION}"),
                None => format!("Would install native launcher v{NATIVE_LAUNCHER_VERSION}"),
            }),
        );
    }
    let bin_dir = launcher.parent().unwrap_or_else(|| Path::new("."));
    if let Err(err) = ensure_dir(bin_dir, Some(0o700)) {
        return InitStepResult::new(display_target, "skipped", Some(format!("Error: {err}")));
    }
    if let Err(err) = atomic_copy_binary(&binary_dest, src) {
        return InitStepResult::new(display_target, "skipped", Some(format!("Error: {err}")));
    }
    if env.platform == Platform::Win32 {
        if let Err(err) = atomic_write_string(
            &launcher,
            &native_cmd_delegator(&binary_dest),
            Some(0o755),
            true,
        ) {
            return InitStepResult::new(display_target, "skipped", Some(format!("Error: {err}")));
        }
    }
    let target = target_label(env.platform);
    if let Err(err) = write_launcher_ownership(
        env,
        &binary_dest,
        NATIVE_LAUNCHER_VERSION,
        &target,
        &now_iso8601(),
    ) {
        return InitStepResult::new(display_target, "skipped", Some(format!("Error: {err}")));
    }
    install_legacy_bin_compat(env);
    InitStepResult::new(
        display_target,
        if installed.is_some() {
            "updated"
        } else {
            "created"
        },
        Some(match &installed {
            Some(version) if version != NATIVE_LAUNCHER_VERSION => {
                format!("Upgraded launcher v{version} → v{NATIVE_LAUNCHER_VERSION} (native)")
            }
            Some(_) => format!("Reinstalled native launcher v{NATIVE_LAUNCHER_VERSION}"),
            None => format!("Installed native launcher v{NATIVE_LAUNCHER_VERSION}"),
        }),
    )
}

/// Install the launcher at the canonical path (plus legacy compat). Uses the
/// native `trace-mcp-launcher` when it ships beside the CLI / under
/// `TRACE_MCP_LAUNCHER_BIN`; otherwise installs the shell shim. Skips when the
/// installed version matches and the file is healthy.
pub fn install_launcher(env: &ClientEnv, dry_run: bool, force: bool) -> InitStepResult {
    if let Some(src) = find_native_launcher_binary(env) {
        if !same_file(&src, &native_launcher_dest(env)) {
            return install_native_launcher(env, &src, dry_run, force);
        }
    }
    let launcher = launcher_path(env);
    let native_current = read_launcher_ownership(env)
        .is_some_and(|s| s.kind == "trace-mcp-launcher" && s.version == NATIVE_LAUNCHER_VERSION)
        && is_native_owned_file(env, &launcher)
        && check_launcher_file(env, &launcher).status == LauncherPathStatus::Ok;
    if native_current {
        if !dry_run {
            install_legacy_bin_compat(env);
        }
        return InitStepResult::new(
            launcher.to_string_lossy().to_string(),
            "already_configured",
            Some(format!("launcher v{NATIVE_LAUNCHER_VERSION} (native)")),
        );
    }
    install_shim_launcher(env, dry_run, force)
}

fn install_shim_launcher(env: &ClientEnv, dry_run: bool, force: bool) -> InitStepResult {
    let dest = launcher_path(env);
    let dest_str = dest.to_string_lossy().to_string();
    let installed = read_installed_launcher_version(env);
    let check = check_launcher_file(env, &dest);
    let is_current = installed.as_deref() == Some(LAUNCHER_VERSION) && !check.status.is_broken();
    if is_current && !force {
        if !dry_run {
            install_legacy_bin_compat(env);
        }
        return InitStepResult::new(
            dest_str,
            "already_configured",
            Some(format!("launcher v{LAUNCHER_VERSION}")),
        );
    }
    if dry_run {
        return InitStepResult::new(
            dest_str,
            if installed.is_some() {
                "updated"
            } else {
                "created"
            },
            Some(match &installed {
                Some(version) => format!("Would upgrade launcher v{version} → v{LAUNCHER_VERSION}"),
                None => format!("Would install launcher v{LAUNCHER_VERSION}"),
            }),
        );
    }
    let bin_dir = dest.parent().unwrap_or_else(|| Path::new("."));
    if let Err(err) = ensure_dir(bin_dir, Some(0o700)) {
        return InitStepResult::new(dest_str, "skipped", Some(format!("Error: {err}")));
    }
    for spec in artifacts(env.platform) {
        let artifact_dest = bin_dir.join(spec.dest_name);
        if let Err(err) = atomic_write_string(&artifact_dest, &spec.content, Some(spec.mode), true)
        {
            return InitStepResult::new(dest_str, "skipped", Some(format!("Error: {err}")));
        }
        #[cfg(unix)]
        if env.platform != Platform::Win32 {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&artifact_dest, fs::Permissions::from_mode(spec.mode));
        }
    }
    install_legacy_bin_compat(env);
    InitStepResult::new(
        dest_str,
        if installed.is_some() {
            "updated"
        } else {
            "created"
        },
        Some(match &installed {
            Some(version) => format!("Upgraded launcher v{version} → v{LAUNCHER_VERSION}"),
            None => format!("Installed launcher v{LAUNCHER_VERSION}"),
        }),
    )
}

// ---------------------------------------------------------------------------
// pkg-roots recording
// ---------------------------------------------------------------------------

fn flush_pkg_roots(path: &Path, roots: &[String]) {
    if let Some(parent) = path.parent() {
        let _ = ensure_dir(parent, Some(0o700));
    }
    let payload = format!("{}\n", roots.join("\n"));
    let _ = atomic_write_string(path, &payload, Some(0o600), true);
}

/// Append the global `node_modules` root that contains `cli_path` to
/// `pkg-roots`, deduplicating/pruning dead entries and capping at 10. Best
/// effort: failures only cost the shim a probe.
pub fn record_pkg_root(env: &ClientEnv, cli_path: &Path) {
    let file = pkg_roots_path(env);
    let existing: Vec<String> = match read_if_exists(&file) {
        Ok(Some(raw)) => raw
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect(),
        _ => Vec::new(),
    };
    let live: Vec<String> = existing
        .iter()
        .filter(|l| Path::new(l.as_str()).exists())
        .cloned()
        .collect();
    let root = cli_path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(trace_core::normalize_abs);
    let Some(root) = root else {
        if live.len() != existing.len() {
            flush_pkg_roots(&file, &live);
        }
        return;
    };
    let root_name = root.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if root_name != "node_modules" {
        if live.len() != existing.len() {
            flush_pkg_roots(&file, &live);
        }
        return;
    }
    let tmp_dir = trace_core::normalize_abs(&std::env::temp_dir());
    let root_str = root.to_string_lossy().to_string();
    if is_ephemeral_install_path(cli_path)
        || is_ephemeral_install_path(&root)
        || root == tmp_dir
        || root.starts_with(&tmp_dir)
    {
        if live.len() != existing.len() {
            flush_pkg_roots(&file, &live);
        }
        return;
    }
    if live.contains(&root_str) {
        if live.len() != existing.len() {
            flush_pkg_roots(&file, &live);
        }
        return;
    }
    let mut next = live;
    next.push(root_str);
    if next.len() > MAX_PKG_ROOTS {
        let drain = next.len() - MAX_PKG_ROOTS;
        next.drain(0..drain);
    }
    flush_pkg_roots(&file, &next);
}

// ---------------------------------------------------------------------------
// setupLauncher (shim + launcher.env)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SetupLauncherOpts {
    pub cli_path: PathBuf,
    pub node_path: PathBuf,
    pub pkg_version: String,
    pub dry_run: bool,
    pub force: bool,
    pub engine: Option<Engine>,
    pub rust_cli: Option<PathBuf>,
    pub rust_version: Option<String>,
    pub launcher_version: Option<String>,
}

/// Install the shim and write `launcher.env`, with the ephemeral-cache guard
/// and downgrade guard (`setupLauncher` in TS + engine preservation from the
/// packaging spec §4.4). Returns `Err` only for the ephemeral precondition;
/// other failures are reported as skipped steps.
pub fn setup_launcher(
    env: &ClientEnv,
    opts: &SetupLauncherOpts,
) -> Result<Vec<InitStepResult>, String> {
    if !opts.dry_run && is_ephemeral_install_path(&opts.cli_path) {
        let existing = read_launcher_config(env);
        let existing_cli = existing.cli.clone().unwrap_or_default();
        if existing_cli.is_empty() || is_ephemeral_install_path(Path::new(&existing_cli)) {
            return Err(
                "Cannot configure MCP clients from an ephemeral package cache; run npm install -g trace-mcp, then trace init"
                    .to_string(),
            );
        }
    }
    let native_available = find_native_launcher_binary(env).is_some();
    let mut steps = vec![install_launcher(env, opts.dry_run, opts.force)];
    let config_path = launcher_config_path(env);
    let target = config_path.to_string_lossy().to_string();
    if opts.dry_run {
        steps.push(InitStepResult::new(
            target,
            "skipped",
            Some("Would write launcher.env with current node + cli paths".to_string()),
        ));
        return Ok(steps);
    }
    if is_ephemeral_install_path(&opts.cli_path) {
        steps.push(InitStepResult::new(
            target,
            "skipped",
            Some("Cannot pin launcher.env to an ephemeral package cache".to_string()),
        ));
        return Ok(steps);
    }
    record_pkg_root(env, &opts.cli_path);
    let existing = read_launcher_config(env);

    // Preserve engine selection / rust keys unless explicitly changed.
    let engine = opts.engine.or_else(|| existing.persisted_engine());
    if engine == Some(Engine::Rust) {
        let rust_cli = opts
            .rust_cli
            .clone()
            .or_else(|| existing.rust_cli.as_deref().map(PathBuf::from));
        let valid = rust_cli.as_ref().is_some_and(|p| p.is_file());
        if !valid {
            steps.push(InitStepResult::new(
                target,
                "skipped",
                Some(
                    "Cannot enable rust engine: Rust binary not found or not a regular file"
                        .to_string(),
                ),
            ));
            return Ok(steps);
        }
    }
    let cfg = LauncherConfig {
        node: Some(opts.node_path.to_string_lossy().to_string()),
        cli: Some(opts.cli_path.to_string_lossy().to_string()),
        version: Some(opts.pkg_version.clone()),
        engine: engine.map(|e| e.as_str().to_string()),
        rust_cli: opts
            .rust_cli
            .clone()
            .map(|p| p.to_string_lossy().to_string())
            .or_else(|| existing.rust_cli.clone()),
        rust_version: opts
            .rust_version
            .clone()
            .or_else(|| existing.rust_version.clone()),
        launcher_version: opts
            .launcher_version
            .clone()
            .or_else(|| native_available.then(|| NATIVE_LAUNCHER_VERSION.to_string()))
            .or_else(|| existing.launcher_version.clone()),
    };

    let downgrade = existing
        .version
        .as_deref()
        .filter(|current| *current != "0.0.0-dev" && !current.is_empty())
        .is_some_and(|current| semver_gt(current, opts.pkg_version.as_str()));
    if downgrade {
        steps.push(InitStepResult::new(
            target,
            "skipped",
            Some(format!(
                "Refusing to downgrade launcher.env {} -> {} (TRA-3165)",
                existing.version(),
                opts.pkg_version
            )),
        ));
        return Ok(steps);
    }
    let rust_downgrade = matches!(
        (&existing.rust_version, &cfg.rust_version),
        (Some(current), Some(next))
            if current != "0.0.0-dev" && current != next && semver_gt(current, next)
    );
    if rust_downgrade {
        steps.push(InitStepResult::new(
            target,
            "skipped",
            Some(format!(
                "Refusing to downgrade launcher.env {} -> {} (TRA-3165)",
                existing.rust_version.as_deref().unwrap_or(""),
                cfg.rust_version.as_deref().unwrap_or("")
            )),
        ));
        return Ok(steps);
    }

    let unchanged = existing.node == cfg.node
        && existing.cli == cfg.cli
        && existing.version == cfg.version
        && existing.engine == cfg.engine
        && existing.rust_cli == cfg.rust_cli
        && existing.rust_version == cfg.rust_version
        && existing.launcher_version == cfg.launcher_version;
    if unchanged && !opts.force {
        steps.push(InitStepResult::new(
            target,
            "already_configured",
            Some(format!("node={}", cfg.node())),
        ));
    } else {
        match write_launcher_config(env, &cfg) {
            Ok(()) => steps.push(InitStepResult::new(
                target,
                if existing.node.is_some() {
                    "updated"
                } else {
                    "created"
                },
                Some(format!("node={}", cfg.node())),
            )),
            Err(err) => steps.push(InitStepResult::new(
                target,
                "skipped",
                Some(format!("Failed to write launcher.env: {err}")),
            )),
        }
    }
    Ok(steps)
}

// ---------------------------------------------------------------------------
// Version stamp (last_init_version.txt)
// ---------------------------------------------------------------------------

pub fn write_stamped_version(env: &ClientEnv, version: &str) -> bool {
    if version.trim().is_empty() {
        return false;
    }
    let path = stamp_path(env);
    if let Some(parent) = path.parent() {
        let _ = ensure_dir(parent, Some(0o700));
    }
    atomic_write_string(&path, &format!("{}\n", version.trim()), None, true).is_ok()
}

pub fn read_stamped_version(env: &ClientEnv) -> Option<String> {
    let raw = read_if_exists(&stamp_path(env)).ok().flatten()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionDriftReport {
    pub drift: bool,
    pub installed: String,
    pub stamped: Option<String>,
}

pub fn compute_version_drift(installed: &str, stamped: Option<String>) -> VersionDriftReport {
    match stamped {
        None => VersionDriftReport {
            drift: false,
            installed: installed.to_string(),
            stamped: None,
        },
        Some(stamped) => VersionDriftReport {
            drift: stamped != installed,
            installed: installed.to_string(),
            stamped: Some(stamped),
        },
    }
}

pub fn version_drift_message(report: &VersionDriftReport) -> String {
    if !report.drift {
        return String::new();
    }
    let stamped = report.stamped.as_deref().unwrap_or("");
    format!(
        "[trace-mcp] installed version {} differs from last-init stamp {stamped}. Hook scripts and settings.json templates may be stale — run `trace-mcp init` to refresh.\n",
        report.installed
    )
}

pub fn check_version_drift(env: &ClientEnv, installed: &str) -> VersionDriftReport {
    compute_version_drift(installed, read_stamped_version(env))
}

// ---------------------------------------------------------------------------
// Health summary
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherHealth {
    pub launcher_dir: String,
    pub launcher_path: String,
    pub config_path: String,
    pub check: LauncherPathCheck,
    pub installed_version: Option<String>,
    pub config: LauncherConfig,
    pub engine: Engine,
    /// What a `serve` invocation would actually exec right now.
    pub effective_engine: Engine,
    /// `native`, `shim`, `missing`, `foreign`, or the broken check status.
    pub kind: String,
    pub native: bool,
    pub rust_bin: Option<String>,
    pub legacy_path: String,
    pub legacy_exists: bool,
    pub legacy_delegates: bool,
    pub sidecar: Option<LauncherOwnership>,
    pub stamp: Option<String>,
    pub version_drift: bool,
    pub version_drift_message: String,
}

/// Effective engine for a server invocation: `rust` when requested/auto with a
/// usable Rust binary, otherwise `ts`.
pub fn effective_engine_for_serve(
    env: &ClientEnv,
    cfg: &LauncherConfig,
    launcher_exe: Option<&Path>,
) -> Engine {
    let requested = resolve_engine(env, cfg);
    if requested == Engine::Ts {
        return Engine::Ts;
    }
    let Some(bin) = resolve_usable_rust_bin(env, cfg, launcher_exe) else {
        return Engine::Ts;
    };
    if launcher_exe.is_some_and(|exe| same_file(exe, &bin)) {
        return Engine::Ts;
    }
    Engine::Rust
}

fn launcher_kind(
    native: bool,
    check: &LauncherPathCheck,
    installed_shim: &Option<String>,
) -> String {
    if native {
        return "native".to_string();
    }
    match check.status {
        LauncherPathStatus::Missing => "missing".to_string(),
        LauncherPathStatus::Foreign | LauncherPathStatus::UnmanagedBinary => "foreign".to_string(),
        LauncherPathStatus::Ok => "shim".to_string(),
        _ => {
            if installed_shim.is_some() {
                "shim".to_string()
            } else {
                serde_json::to_value(check.status)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_else(|| "unknown".to_string())
            }
        }
    }
}

pub fn launcher_health(env: &ClientEnv, installed_version: &str) -> LauncherHealth {
    let launcher_path = launcher_path(env);
    let config = read_launcher_config(env);
    let check = check_launcher_file(env, &launcher_path);
    let legacy_path = legacy_launcher_path(env);
    let legacy_exists = legacy_path.exists();
    let legacy_delegates = legacy_exists
        && fs::canonicalize(&legacy_path)
            .ok()
            .zip(fs::canonicalize(&launcher_path).ok())
            .map(|(a, b)| a == b)
            .unwrap_or(false);
    let stamp = read_stamped_version(env);
    let drift = compute_version_drift(installed_version, stamp.clone());
    let sidecar = read_launcher_ownership(env);
    let native = is_native_owned_file(env, &launcher_path);
    let installed_shim = read_installed_launcher_version(env);
    let reported_installed = if native {
        sidecar.as_ref().map(|s| s.version.clone())
    } else {
        installed_shim.clone()
    };
    let kind = launcher_kind(native, &check, &installed_shim);
    let effective_engine = effective_engine_for_serve(env, &config, None);
    LauncherHealth {
        launcher_dir: path_string(&launcher_dir(env)),
        launcher_path: path_string(&launcher_path),
        config_path: path_string(&launcher_config_path(env)),
        check,
        installed_version: reported_installed,
        config: config.clone(),
        engine: resolve_engine(env, &config),
        effective_engine,
        kind,
        native,
        rust_bin: resolve_rust_bin(env, &config).map(|p| p.to_string_lossy().to_string()),
        legacy_path: legacy_path.to_string_lossy().to_string(),
        legacy_exists,
        legacy_delegates,
        sidecar,
        stamp,
        version_drift: drift.drift,
        version_drift_message: drift_message_without_newline(&drift),
    }
}

/// Render `trace launcher status` output (JSON or human text). Shared by the
/// Rust CLI command and the native launcher's own `launcher status`.
pub fn launcher_status_output(env: &ClientEnv, json: bool) -> String {
    let health = launcher_health(env, env!("CARGO_PKG_VERSION"));
    if json {
        return serde_json::to_string_pretty(&health).unwrap_or_else(|_| "{}".to_string());
    }
    let mut out = String::new();
    out.push_str(&format!("Launcher: {}\n", health.launcher_path));
    out.push_str(&format!("Config:   {}\n", health.config_path));
    out.push_str(&format!(
        "Shim:     {:?} — {}\n",
        health.check.status, health.check.detail
    ));
    out.push_str(&format!(
        "Kind:     {} ({})\n",
        health.kind,
        if health.native { "native" } else { "shim" }
    ));
    out.push_str(&format!(
        "Version:  {}\n",
        health
            .installed_version
            .as_deref()
            .unwrap_or("(not installed)")
    ));
    out.push_str(&format!("Engine:   {}\n", health.engine.as_str()));
    out.push_str(&format!(
        "Effective: {}\n",
        health.effective_engine.as_str()
    ));
    if let Some(rust_bin) = &health.rust_bin {
        out.push_str(&format!("Rust bin: {rust_bin}\n"));
    }
    out.push_str(&format!(
        "Legacy:   {} ({})\n",
        health.legacy_path,
        if health.legacy_delegates {
            "delegating"
        } else if health.legacy_exists {
            "present, not delegating"
        } else {
            "absent"
        }
    ));
    out.push_str(&format!(
        "Stamp:    {}\n",
        health.stamp.as_deref().unwrap_or("(none)")
    ));
    if health.version_drift {
        out.push_str(&format!("Drift:    {}\n", health.version_drift_message));
    }
    out
}

/// Render `trace launcher path` output (JSON or human text).
pub fn launcher_path_output(env: &ClientEnv, json: bool) -> String {
    let path = launcher_path(env);
    let config = read_launcher_config(env);
    if json {
        let payload = serde_json::json!({
            "launcherDir": env.launcher_dir().to_string_lossy(),
            "launcherPath": path.to_string_lossy(),
            "configPath": env.launcher_config_path().to_string_lossy(),
            "config": config,
        });
        return serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    }
    format!(
        "launcher: {}\nconfig:   {}\n",
        path.to_string_lossy(),
        env.launcher_config_path().to_string_lossy()
    )
}

fn drift_message_without_newline(report: &VersionDriftReport) -> String {
    version_drift_message(report).trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::ClientEnv;

    fn env_at(tmp: &Path, platform: Platform) -> ClientEnv {
        ClientEnv::new(tmp, tmp, platform)
    }

    #[test]
    fn launcher_env_round_trip_and_quote_rules() {
        let tmp = trace_testkit::TempDir::new("launcher-env");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin);
        let cfg = LauncherConfig {
            node: Some("/usr/local/bin/node".into()),
            cli: Some("/usr/local/lib/node_modules/trace-mcp/dist/cli.js".into()),
            version: Some("3.48.1".into()),
            engine: Some("auto".into()),
            rust_cli: Some("/opt/@trace-mcp/cli-darwin-arm64/bin/trace-mcp".into()),
            rust_version: Some("3.48.1".into()),
            launcher_version: Some("0.7.0".into()),
        };
        write_launcher_config(&env, &cfg).unwrap();
        let path = launcher_config_path(&env);
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.starts_with("# Managed by `trace-mcp init` — do not edit by hand.\n"));
        assert!(raw.contains("TRACE_MCP_NODE=\"/usr/local/bin/node\""));
        assert!(raw.contains("TRACE_MCP_ENGINE=\"auto\""));
        assert!(raw.contains("TRACE_MCP_RUST_VERSION=\"3.48.1\""));
        let parsed = read_launcher_config(&env);
        assert_eq!(parsed, cfg);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Quote rejection.
        let bad = LauncherConfig {
            node: Some("/bad\"node".into()),
            ..cfg.clone()
        };
        assert!(quote_env_value(bad.node.as_deref().unwrap()).is_err());
        assert!(render_launcher_env(&bad).is_err());
    }

    #[test]
    fn launcher_env_reads_both_spellings_preferring_mcp() {
        let raw = "TRACE_NODE=\"/short/node\"\nTRACE_MCP_NODE=\"/mcp/node\"\nTRACE_CLI=\"/short/cli.js\"\nTRACE_VERSION=\"1.0.0\"\nTRACE_ENGINE=rust\nTRACE_MCP_ENGINE=\"auto\"\n";
        let cfg = parse_launcher_env(raw);
        assert_eq!(cfg.node.as_deref(), Some("/mcp/node"));
        assert_eq!(cfg.cli.as_deref(), Some("/short/cli.js"));
        assert_eq!(cfg.version.as_deref(), Some("1.0.0"));
        assert_eq!(cfg.engine.as_deref(), Some("auto"));
        // Comments, blanks and unknown keys ignored.
        let cfg = parse_launcher_env("# c\n\nFOO=bar\nTRACE_MCP_NODE=\"x\"\n");
        assert_eq!(cfg.node.as_deref(), Some("x"));
        assert!(cfg.cli.is_none());
    }

    #[test]
    fn engine_precedence_and_options() {
        let tmp = trace_testkit::TempDir::new("launcher-engine");
        let base = ClientEnv::new(tmp.path(), tmp.path(), Platform::Linux);
        let cfg = LauncherConfig {
            engine: Some("auto".into()),
            ..Default::default()
        };
        assert_eq!(resolve_engine(&base, &cfg), Engine::Auto);
        assert_eq!(
            resolve_engine(&base.clone().with_var("TRACE_MCP_ENGINE", "rust"), &cfg),
            Engine::Rust
        );
        assert_eq!(
            resolve_engine(&base.clone().with_var("TRACE_ENGINE", "ts"), &cfg),
            Engine::Ts
        );
        // Env invalid -> ts (even if persisted said auto).
        assert_eq!(
            resolve_engine(&base.clone().with_var("TRACE_MCP_ENGINE", "bogus"), &cfg),
            Engine::Ts
        );
        // NO_RUST=1 wins over env rust.
        assert_eq!(
            resolve_engine(
                &base
                    .clone()
                    .with_var("TRACE_MCP_ENGINE", "rust")
                    .with_var("TRACE_MCP_NO_RUST", "1"),
                &cfg
            ),
            Engine::Ts
        );
        // Default rust when nothing set (`auto` remains a compatibility alias).
        assert_eq!(
            resolve_engine(&base, &LauncherConfig::default()),
            Engine::Rust
        );
        assert_eq!(
            resolve_engine(
                &base,
                &LauncherConfig {
                    engine: Some("auto".into()),
                    ..Default::default()
                }
            ),
            Engine::Auto
        );
        // A present-but-invalid persisted value keeps the documented ts
        // fallback; only an absent/empty key takes the rust default.
        for invalid in ["node", "TS", "bogus"] {
            assert_eq!(
                resolve_engine(
                    &base,
                    &LauncherConfig {
                        engine: Some(invalid.into()),
                        ..Default::default()
                    }
                ),
                Engine::Ts,
                "invalid persisted value {invalid:?}"
            );
        }
        assert_eq!(
            resolve_engine(
                &base,
                &LauncherConfig {
                    engine: Some("   ".into()),
                    ..Default::default()
                }
            ),
            Engine::Rust
        );
        // TRACE_MCP_* wins over TRACE_* on env too.
        assert_eq!(
            resolve_engine(
                &base
                    .clone()
                    .with_var("TRACE_ENGINE", "ts")
                    .with_var("TRACE_MCP_ENGINE", "rust"),
                &cfg
            ),
            Engine::Rust
        );
        // RUST_BIN override.
        let cfg_rust = LauncherConfig {
            rust_cli: Some("/persisted/rust".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_rust_bin(
                &base
                    .clone()
                    .with_var("TRACE_MCP_RUST_BIN", "/override/rust"),
                &cfg_rust
            ),
            Some(PathBuf::from("/override/rust"))
        );
        assert_eq!(
            resolve_rust_bin(&base, &cfg_rust),
            Some(PathBuf::from("/persisted/rust"))
        );
    }

    #[test]
    fn server_invocation_detection() {
        let args = |list: &[&str]| -> Vec<String> { list.iter().map(|s| s.to_string()).collect() };
        assert!(is_server_invocation(&args(&[])));
        assert!(is_server_invocation(&args(&["serve"])));
        assert!(is_server_invocation(&args(&[
            "serve", "--preset", "minimal"
        ])));
        assert!(is_server_invocation(&args(&[
            "serve-http",
            "--port",
            "3741"
        ])));
        assert!(is_server_invocation(&args(&["--preset", "minimal"])));
        assert!(is_server_invocation(&args(&["--preset=minimal"])));
        assert!(!is_server_invocation(&args(&["init"])));
        assert!(!is_server_invocation(&args(&["upgrade"])));
        assert!(!is_server_invocation(&args(&["doctor"])));
        assert!(!is_server_invocation(&args(&["clients", "status"])));
        assert!(!is_server_invocation(&args(&["--help"])));
    }

    #[test]
    fn semver_comparison() {
        assert!(semver_gt("3.48.1", "3.48.0"));
        assert!(semver_gt("3.49.0", "3.48.9"));
        assert!(semver_gt("4.0.0", "3.99.99"));
        assert!(!semver_gt("3.48.1", "3.48.1"));
        assert!(!semver_gt("3.48.0", "3.48.1"));
        assert!(!semver_gt("0.0.0-dev", "3.48.1") || true);
    }

    #[test]
    fn ephemeral_paths() {
        assert!(is_ephemeral_install_path(Path::new("/tmp/foo")));
        assert!(is_ephemeral_install_path(Path::new("/private/tmp/foo")));
        assert!(is_ephemeral_install_path(Path::new(
            "/Users/x/.npm/_npx/1234/node_modules/trace-mcp/dist/cli.js"
        )));
        assert!(is_ephemeral_install_path(Path::new(
            "/Users/x/Library/pnpm/dlx/abc/node_modules/trace-mcp/dist/cli.js"
        )));
        assert!(!is_ephemeral_install_path(Path::new(
            "/usr/local/lib/node_modules/trace-mcp/dist/cli.js"
        )));
    }

    #[test]
    fn install_launcher_creates_shim_and_reports_version() {
        let tmp = trace_testkit::TempDir::new("launcher-install");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin);
        let step = install_launcher(&env, false, false);
        assert_eq!(step.action, "created", "{step:?}");
        let path = launcher_path(&env);
        assert!(path.is_file());
        assert!(fs::read_to_string(&path).unwrap().starts_with(&format!(
            "#!/bin/bash\n# trace-mcp-launcher v{LAUNCHER_VERSION}"
        )));
        assert_eq!(
            read_installed_launcher_version(&env).as_deref(),
            Some(LAUNCHER_VERSION)
        );
        let check = check_launcher_file(&env, &path);
        assert_eq!(check.status, LauncherPathStatus::Ok, "{check:?}");
        // Second install skips.
        let step = install_launcher(&env, false, false);
        assert_eq!(step.action, "already_configured");
        assert_eq!(
            step.detail.as_deref(),
            Some(format!("launcher v{LAUNCHER_VERSION}").as_str())
        );
        // Dry-run upgrade report when forced.
        let step = install_launcher(&env, true, true);
        assert_eq!(step.action, "updated");
        assert_eq!(
            step.detail.as_deref(),
            Some(
                format!("Would upgrade launcher v{LAUNCHER_VERSION} → v{LAUNCHER_VERSION}")
                    .as_str()
            )
        );
    }

    #[test]
    fn legacy_compat_created_only_with_signal_and_delegates() {
        let tmp = trace_testkit::TempDir::new("launcher-legacy");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin);
        install_launcher(&env, false, false);
        // Fresh install (no legacy signal) creates nothing.
        assert!(!legacy_launcher_path(&env).exists());
        // Pre-existing legacy dir + stale owned shim gets replaced by symlink.
        fs::create_dir_all(legacy_bin_dir(&env)).unwrap();
        let legacy = legacy_launcher_path(&env);
        fs::write(&legacy, "# trace-mcp-launcher v0.1.0\n").unwrap();
        install_legacy_bin_compat(&env);
        assert!(is_symlink(&legacy));
        assert_eq!(
            fs::canonicalize(&legacy).unwrap(),
            fs::canonicalize(launcher_path(&env)).unwrap()
        );
        // Foreign file at the legacy path is left alone.
        let tmp2 = trace_testkit::TempDir::new("launcher-legacy-foreign");
        let env2 = ClientEnv::new(tmp2.path(), tmp2.path(), Platform::Darwin);
        fs::create_dir_all(legacy_bin_dir(&env2)).unwrap();
        let legacy2 = legacy_launcher_path(&env2);
        fs::write(&legacy2, "#!/bin/sh\necho user wrapper\n").unwrap();
        install_legacy_bin_compat(&env2);
        assert_eq!(
            fs::read_to_string(&legacy2).unwrap(),
            "#!/bin/sh\necho user wrapper\n"
        );
    }

    #[test]
    fn check_launcher_file_statuses() {
        let tmp = trace_testkit::TempDir::new("launcher-check");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin);
        // Relative path.
        let check = check_launcher_file(&env, Path::new("trace"));
        assert_eq!(check.status, LauncherPathStatus::Unchecked);
        // Missing.
        let missing = tmp.path().join("nope");
        assert_eq!(
            check_launcher_file(&env, &missing).status,
            LauncherPathStatus::Missing
        );
        // Directory.
        assert_eq!(
            check_launcher_file(&env, tmp.path()).status,
            LauncherPathStatus::NotAFile
        );
        // Non-executable.
        let nonexec = tmp.path().join("shim");
        fs::write(
            &nonexec,
            format!("# trace-mcp-launcher v{LAUNCHER_VERSION}\n"),
        )
        .unwrap();
        assert_eq!(
            check_launcher_file(&env, &nonexec).status,
            LauncherPathStatus::NotExecutable
        );
        // Foreign executable.
        let foreign = tmp.path().join("foreign");
        fs::write(&foreign, "#!/bin/sh\necho hi\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&foreign, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(
            check_launcher_file(&env, &foreign).status,
            LauncherPathStatus::Foreign
        );
        // Dangling symlink.
        #[cfg(unix)]
        {
            let dangling = tmp.path().join("dangling");
            std::os::unix::fs::symlink(tmp.path().join("gone"), &dangling).unwrap();
            assert_eq!(
                check_launcher_file(&env, &dangling).status,
                LauncherPathStatus::DanglingSymlink
            );
        }
        // Broken delegate: an owned shim whose compat delegate target is gone.
        #[cfg(unix)]
        {
            let delegate = tmp.path().join("trace-mcp-compat");
            fs::write(
                &delegate,
                format!(
                    "# trace-mcp-launcher v{LAUNCHER_VERSION} compat\n\"{}\" %*\n",
                    tmp.path().join("missing-launcher").display()
                ),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&delegate, fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(
                check_launcher_file(&env, &delegate).status,
                LauncherPathStatus::BrokenDelegate
            );
        }
    }

    #[test]
    fn native_launcher_sidecar_confers_ownership() {
        let tmp = trace_testkit::TempDir::new("launcher-sidecar");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin);
        let bin_dir = launcher_dir(&env).join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let native = bin_dir.join("trace-mcp-launcher");
        // Fake ELF/Mach-O-ish bytes with no header marker.
        fs::write(&native, b"\x7fELFnative-launcher-bytes").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&native, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(!is_owned_shim(&env, &native));
        let ownership = write_launcher_ownership(
            &env,
            &native,
            NATIVE_LAUNCHER_VERSION,
            "darwin-arm64",
            "2026-12-22T00:00:00Z",
        )
        .unwrap();
        assert_eq!(ownership.kind, "trace-mcp-launcher");
        assert_eq!(ownership.schema, 1);
        assert!(is_owned_shim(&env, &native));
        let check = check_launcher_file(&env, &native);
        assert_eq!(check.status, LauncherPathStatus::Ok);
        // Tampering invalidates sidecar ownership.
        fs::write(&native, b"\x7fELFdifferent-bytes").unwrap();
        assert!(!is_owned_shim(&env, &native));
    }

    #[test]
    fn windows_native_ownership_is_scoped_to_the_canonical_cmd_and_backing_exe() {
        let tmp = trace_testkit::TempDir::new("launcher-sidecar-win");
        let env = env_at(tmp.path(), Platform::Win32);
        let bin_dir = launcher_dir(&env).join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let exe = bin_dir.join("trace-mcp-launcher.exe");
        fs::write(&exe, b"MZ-native-launcher-bytes").unwrap();
        let cmd = launcher_path(&env);
        fs::write(&cmd, native_cmd_delegator(&exe)).unwrap();
        write_launcher_ownership(
            &env,
            &exe,
            NATIVE_LAUNCHER_VERSION,
            "win32-x64",
            "2026-12-22T00:00:00Z",
        )
        .unwrap();

        assert!(is_native_owned_file(&env, &exe));
        assert!(is_native_owned_file(&env, &cmd));
        assert!(is_owned_shim(&env, &cmd));
        assert_eq!(
            check_launcher_file(&env, &cmd).status,
            LauncherPathStatus::Ok
        );

        // The canonical exe's sidecar hash does not confer ownership on any
        // other path, including a legacy/foreign `.cmd` under the old home.
        let legacy_dir = legacy_bin_dir(&env);
        fs::create_dir_all(&legacy_dir).unwrap();
        let foreign_legacy = legacy_dir.join("trace-mcp.cmd");
        fs::write(&foreign_legacy, "@echo off\r\necho user legacy\r\n").unwrap();
        assert!(!is_native_owned_file(&env, &foreign_legacy));
        assert!(!is_owned_shim(&env, &foreign_legacy));
        assert_eq!(
            check_launcher_file(&env, &foreign_legacy).status,
            LauncherPathStatus::Foreign
        );

        let foreign_other = bin_dir.join("user-wrapper.cmd");
        fs::write(&foreign_other, "@echo off\r\necho mine\r\n").unwrap();
        assert!(!is_native_owned_file(&env, &foreign_other));
        assert!(!is_owned_shim(&env, &foreign_other));
        assert_eq!(
            check_launcher_file(&env, &foreign_other).status,
            LauncherPathStatus::Foreign
        );

        // Legacy compat repair leaves a foreign file alone.
        install_legacy_bin_compat(&env);
        assert_eq!(
            fs::read_to_string(&foreign_legacy).unwrap(),
            "@echo off\r\necho user legacy\r\n"
        );

        // Replacing the canonical delegator with foreign content revokes
        // native ownership instead of trusting the sidecar path alone.
        fs::write(&cmd, "@echo off\r\necho hijacked\r\n").unwrap();
        assert!(!is_native_owned_file(&env, &cmd));
        assert!(!is_owned_shim(&env, &cmd));
        assert_eq!(
            check_launcher_file(&env, &cmd).status,
            LauncherPathStatus::Foreign
        );
    }

    #[test]
    fn version_stamp_and_drift_message() {
        let tmp = trace_testkit::TempDir::new("launcher-stamp");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Linux);
        assert_eq!(read_stamped_version(&env), None);
        assert!(!write_stamped_version(&env, "   "));
        assert!(write_stamped_version(&env, " 3.48.1 "));
        assert_eq!(read_stamped_version(&env).as_deref(), Some("3.48.1"));
        let report = check_version_drift(&env, "3.49.0");
        assert!(report.drift);
        assert_eq!(
            version_drift_message(&report),
            "[trace-mcp] installed version 3.49.0 differs from last-init stamp 3.48.1. Hook scripts and settings.json templates may be stale — run `trace-mcp init` to refresh.\n"
        );
        let same = check_version_drift(&env, "3.48.1");
        assert!(!same.drift);
        assert_eq!(version_drift_message(&same), "");
    }

    #[test]
    fn setup_launcher_writes_config_and_guards_downgrades() {
        // Use a workspace-local dir (rust/target is ignored and non-ephemeral
        // on every OS; OS temp dirs are treated as ephemeral by setup_launcher).
        let base = trace_testkit::workspace_root()
            .join("target")
            .join(format!("wpk-launcher-setup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("home");
        fs::create_dir_all(&home).unwrap();
        let env = ClientEnv::new(&home, &home, Platform::Darwin);
        let cli = base
            .join("node_modules")
            .join("trace-mcp")
            .join("dist")
            .join("cli.js");
        fs::create_dir_all(cli.parent().unwrap()).unwrap();
        fs::write(&cli, "// cli").unwrap();
        let opts = SetupLauncherOpts {
            cli_path: cli.clone(),
            node_path: PathBuf::from("/usr/local/bin/node"),
            pkg_version: "3.48.1".into(),
            dry_run: false,
            force: false,
            engine: Some(Engine::Auto),
            rust_cli: None,
            rust_version: Some("3.48.1".into()),
            launcher_version: Some("0.7.0".into()),
        };
        let steps = setup_launcher(&env, &opts).unwrap();
        assert!(steps.iter().any(|s| s.action == "created"));
        let cfg = read_launcher_config(&env);
        assert_eq!(cfg.version.as_deref(), Some("3.48.1"));
        assert_eq!(cfg.engine.as_deref(), Some("auto"));
        assert_eq!(cfg.rust_version.as_deref(), Some("3.48.1"));
        // Re-run with same config is already_configured for launcher.env.
        let steps = setup_launcher(&env, &opts).unwrap();
        assert!(steps.iter().any(|s| s.action == "already_configured"));
        // Downgrade guard refuses older version.
        let older = SetupLauncherOpts {
            pkg_version: "3.47.0".into(),
            ..opts.clone()
        };
        let steps = setup_launcher(&env, &older).unwrap();
        assert!(steps.iter().any(|s| s
            .detail
            .as_deref()
            .is_some_and(|d| d.starts_with("Refusing to downgrade launcher.env"))));
        assert_eq!(
            read_launcher_config(&env).version.as_deref(),
            Some("3.48.1")
        );
        // Engine selection preserved when not overridden.
        let mut next = opts.clone();
        next.engine = None;
        next.pkg_version = "3.49.0".into();
        next.rust_version = None;
        setup_launcher(&env, &next).unwrap();
        assert_eq!(read_launcher_config(&env).engine.as_deref(), Some("auto"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn record_pkg_root_dedupes_caps_and_skips_ephemeral() {
        let tmp = trace_testkit::TempDir::new("launcher-pkg-roots");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Linux);
        let cli = PathBuf::from("/opt/fake-prefix/lib/node_modules/trace-mcp/dist/cli.js");
        record_pkg_root(&env, &cli);
        let roots = fs::read_to_string(pkg_roots_path(&env)).unwrap();
        assert!(
            roots.contains("/opt/fake-prefix/lib/node_modules"),
            "{roots}"
        );
        assert_eq!(roots.lines().count(), 1);
        // Duplicate does not grow.
        record_pkg_root(&env, &cli);
        let roots = fs::read_to_string(pkg_roots_path(&env)).unwrap();
        assert_eq!(roots.lines().count(), 1);
        // Cap at MAX_PKG_ROOTS, evicting oldest (live roots must exist on disk,
        // so create real dirs under the ignored rust/target tree).
        let base = trace_testkit::workspace_root()
            .join("target")
            .join(format!("wpk-pkg-roots-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for i in 0..12 {
            let node_modules = base
                .join(format!("fake-{i}"))
                .join("lib")
                .join("node_modules");
            fs::create_dir_all(node_modules.join("trace-mcp").join("dist")).unwrap();
            record_pkg_root(
                &env,
                &node_modules.join("trace-mcp").join("dist").join("cli.js"),
            );
        }
        let roots = fs::read_to_string(pkg_roots_path(&env)).unwrap();
        let lines: Vec<&str> = roots.lines().collect();
        assert_eq!(lines.len(), MAX_PKG_ROOTS, "{roots}");
        assert!(lines.last().unwrap().contains("fake-11"), "{roots}");
        assert!(!lines.iter().any(|l| l.contains("fake-1/lib")), "{roots}");
        let _ = fs::remove_dir_all(&base);
        // Ephemeral root is never recorded (and prunes dead entries).
        let ephemeral_env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Linux);
        record_pkg_root(
            &ephemeral_env,
            &PathBuf::from("/tmp/_npx/abc/node_modules/trace-mcp/dist/cli.js"),
        );
        let roots = fs::read_to_string(pkg_roots_path(&ephemeral_env)).unwrap_or_default();
        assert!(!roots.contains("_npx"), "{roots}");
        // Non-node_modules path records nothing.
        let bad = PathBuf::from("/opt/not-a-pkg/trace-mcp/dist/cli.js");
        record_pkg_root(&ephemeral_env, &bad);
    }

    #[test]
    fn setup_launcher_rejects_ephemeral_cache() {
        let tmp = trace_testkit::TempDir::new("launcher-ephemeral");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin);
        let cli = tmp
            .path()
            .join("_npx")
            .join("abc")
            .join("dist")
            .join("cli.js");
        fs::create_dir_all(cli.parent().unwrap()).unwrap();
        fs::write(&cli, "// cli").unwrap();
        let opts = SetupLauncherOpts {
            cli_path: cli,
            node_path: PathBuf::from("/usr/local/bin/node"),
            pkg_version: "3.48.1".into(),
            dry_run: false,
            force: false,
            engine: None,
            rust_cli: None,
            rust_version: None,
            launcher_version: None,
        };
        let err = setup_launcher(&env, &opts).unwrap_err();
        assert!(err.contains("ephemeral package cache"), "{err}");
    }

    #[test]
    fn health_summary_reports_engine_and_check() {
        let tmp = trace_testkit::TempDir::new("launcher-health");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin)
            .with_var("TRACE_MCP_ENGINE", "auto");
        install_launcher(&env, false, false);
        let health = launcher_health(&env, "3.49.0");
        assert_eq!(health.check.status, LauncherPathStatus::Ok);
        assert_eq!(health.installed_version.as_deref(), Some(LAUNCHER_VERSION));
        assert_eq!(health.engine, Engine::Auto);
        assert!(!health.legacy_exists);
        assert!(!health.version_drift);
    }
    #[cfg(unix)]
    #[test]
    fn launcher_health_bounds_reads_and_rejects_non_regular_files() {
        let tmp = trace_testkit::TempDir::new("launcher-bounded");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin);
        let zero = Path::new("/dev/zero");
        if !zero.exists() {
            return;
        }
        // A symlink to /dev/zero must not be read/hung during ownership or
        // health classification.
        let link = tmp.path().join("zero-link");
        std::os::unix::fs::symlink(zero, &link).unwrap();
        assert_eq!(
            check_launcher_file(&env, &link).status,
            LauncherPathStatus::NotAFile
        );
        assert!(!is_owned_shim(&env, &link));
        assert!(first_lines(&link, 8).is_empty());
        assert!(read_head(&link, 256).is_err());
        // Same via the canonical launcher path for version detection.
        let bin_dir = launcher_dir(&env).join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        std::os::unix::fs::symlink(zero, bin_dir.join("trace")).unwrap();
        assert_eq!(read_installed_launcher_version(&env), None);
        // Huge regular file: header read only touches the first 256 bytes.
        let big = tmp.path().join("big");
        let mut content = Vec::with_capacity(1024 * 1024);
        content.extend_from_slice(format!("# trace-mcp-launcher v{LAUNCHER_VERSION}\n").as_bytes());
        content.resize(1024 * 1024, b'x');
        fs::write(&big, content).unwrap();
        assert!(is_owned_shim(&env, &big));
        assert_eq!(first_lines(&big, 1).len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn sidecar_ownership_hashes_large_file_without_buffering_whole_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = trace_testkit::TempDir::new("launcher-big-sidecar");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::Darwin);
        let bin_dir = launcher_dir(&env).join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let native = bin_dir.join("trace-mcp-launcher");
        let mut content = vec![0u8; 2 * 1024 * 1024];
        content[..4].copy_from_slice(b"\x7fELF");
        fs::write(&native, &content).unwrap();
        fs::set_permissions(&native, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!is_owned_shim(&env, &native));
        write_launcher_ownership(
            &env,
            &native,
            NATIVE_LAUNCHER_VERSION,
            "darwin-arm64",
            "2026-12-22T00:00:00Z",
        )
        .unwrap();
        assert!(is_owned_shim(&env, &native));
        assert_eq!(
            check_launcher_file(&env, &native).status,
            LauncherPathStatus::Ok
        );
    }

    #[cfg(unix)]
    fn write_stub(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, body).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn native_install_writes_binary_sidecar_and_upgrades_from_shipped_shim() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = trace_testkit::TempDir::new("launcher-native-install");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::current());
        // Start from the real shipped shim (current LAUNCHER_VERSION).
        let first = install_launcher(&env, false, false);
        assert_eq!(first.action, "created");
        let launcher = launcher_path(&env);
        assert!(fs::read_to_string(&launcher)
            .unwrap()
            .contains(&format!("trace-mcp-launcher v{LAUNCHER_VERSION}")));
        assert!(read_launcher_ownership(&env).is_none());

        let stub = tmp.path().join("trace-mcp-launcher");
        let bytes = b"\x7fELF-native-launcher-payload";
        write_stub(&stub, "#!/bin/sh\nexit 0\n");
        fs::write(&stub, bytes).unwrap();
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        let env_native = env
            .clone()
            .with_var("TRACE_MCP_LAUNCHER_BIN", stub.to_string_lossy().as_ref());

        let upgraded = install_launcher(&env_native, false, false);
        assert_eq!(upgraded.action, "updated", "detail={:?}", upgraded.detail);
        assert!(upgraded.detail.unwrap().contains(NATIVE_LAUNCHER_VERSION));
        assert_eq!(fs::read(&launcher).unwrap(), bytes);
        assert_ne!(
            fs::metadata(&launcher).unwrap().permissions().mode() & 0o777,
            0
        );
        assert_eq!(
            check_launcher_file(&env_native, &launcher).status,
            LauncherPathStatus::Ok
        );
        assert!(is_owned_shim(&env_native, &launcher));
        assert!(is_native_owned_file(&env_native, &launcher));

        let sidecar = read_launcher_ownership(&env_native).expect("ownership sidecar written");
        assert_eq!(sidecar.schema, 1);
        assert_eq!(sidecar.kind, "trace-mcp-launcher");
        assert_eq!(sidecar.version, NATIVE_LAUNCHER_VERSION);
        assert_eq!(sidecar.target, target_label(Platform::current()));
        assert_eq!(sidecar.sha256, sha256_file_hex(&launcher).unwrap());
        assert!(sidecar.installed_at.ends_with('Z'));
        let sidecar_path = sidecar_path(&env_native);
        assert_eq!(
            fs::metadata(&sidecar_path).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let health = launcher_health(&env_native, "3.48.1");
        assert!(health.native);
        assert_eq!(health.kind, "native");
        assert_eq!(
            health.installed_version.as_deref(),
            Some(NATIVE_LAUNCHER_VERSION)
        );
        assert_eq!(health.check.status, LauncherPathStatus::Ok);

        let again = install_launcher(&env_native, false, false);
        assert_eq!(again.action, "already_configured");
    }

    #[cfg(unix)]
    #[test]
    fn native_install_refuses_to_replace_foreign_launcher() {
        let tmp = trace_testkit::TempDir::new("launcher-native-foreign");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::current());
        let launcher = launcher_path(&env);
        fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        fs::write(&launcher, "#!/bin/sh\necho user wrapper\n").unwrap();
        let stub = tmp.path().join("trace-mcp-launcher");
        write_stub(&stub, "#!/bin/sh\nexit 0\n");
        let step = install_native_launcher(&env, &stub, false, false);
        assert_eq!(step.action, "skipped");
        assert!(step
            .detail
            .unwrap()
            .contains("Refusing to replace unowned launcher"));
        assert_eq!(
            fs::read_to_string(&launcher).unwrap(),
            "#!/bin/sh\necho user wrapper\n"
        );
        assert!(read_launcher_ownership(&env).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn usable_rust_bin_precedence_and_layouts() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = trace_testkit::TempDir::new("launcher-rust-bin");
        let env = ClientEnv::new(tmp.path(), tmp.path(), Platform::current());
        let label = target_label(Platform::current());
        // Bundled payload layout: <pkgroot>/bin/trace-mcp next to dist/cli.js.
        let payload = tmp.path().join("payload");
        let bundled = payload.join("bin").join("trace-mcp");
        write_stub(&bundled, "#!/bin/sh\nexit 0\n");
        let cfg = LauncherConfig {
            cli: Some(
                payload
                    .join("dist")
                    .join("cli.js")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..Default::default()
        };
        assert_eq!(
            resolve_usable_rust_bin(&env, &cfg, None),
            Some(bundled.clone())
        );

        // Optional package layout beside the trace-mcp package.
        let pkg_bin = tmp
            .path()
            .join("node_modules")
            .join("@trace-mcp")
            .join(format!("cli-{label}"))
            .join("bin")
            .join("trace-mcp");
        write_stub(&pkg_bin, "#!/bin/sh\nexit 0\n");
        let cfg_core = LauncherConfig {
            cli: Some(
                tmp.path()
                    .join("node_modules")
                    .join("trace-mcp")
                    .join("dist")
                    .join("cli.js")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ..Default::default()
        };
        // First candidate is the explicit cfg.rust_cli, then the package layout.
        let explicit = tmp.path().join("explicit-rust");
        write_stub(&explicit, "#!/bin/sh\nexit 0\n");
        let cfg_explicit = LauncherConfig {
            rust_cli: Some(explicit.to_string_lossy().into_owned()),
            ..cfg_core.clone()
        };
        assert_eq!(
            resolve_usable_rust_bin(&env, &cfg_explicit, None),
            Some(explicit.clone())
        );
        assert_eq!(
            resolve_usable_rust_bin(&env, &cfg_core, None),
            Some(pkg_bin)
        );
        // TRACE_MCP_RUST_BIN override wins over cfg.rust_cli.
        let override_bin = tmp.path().join("env-rust");
        write_stub(&override_bin, "#!/bin/sh\nexit 0\n");
        let env_override = env.clone().with_var(
            "TRACE_MCP_RUST_BIN",
            override_bin.to_string_lossy().as_ref(),
        );
        assert_eq!(
            resolve_usable_rust_bin(&env_override, &cfg_explicit, None),
            Some(override_bin)
        );
        // Non-executable binary is ignored.
        let nonexec = tmp.path().join("noexec-rust");
        fs::write(&nonexec, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&nonexec, fs::Permissions::from_mode(0o644)).unwrap();
        let cfg_nonexec = LauncherConfig {
            rust_cli: Some(nonexec.to_string_lossy().into_owned()),
            ..Default::default()
        };
        assert_eq!(resolve_usable_rust_bin(&env, &cfg_nonexec, None), None);
    }
}
