// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! State-home, environment, path and atomic-write helpers mirroring
//! `src/global.ts` and `src/utils/atomic-write.ts`.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// Filename of the per-install daemon bearer token under the state home.
pub const DAEMON_TOKEN_FILENAME: &str = "daemon-token";

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Default config template seeded into a fresh `<data_dir>/.config.json`.
/// Mirrors `DEFAULT_CONFIG_JSONC` in `src/global.ts` byte-for-byte for the
/// parsed JSON values (comments are kept too so users see the same guidance).
pub const DEFAULT_CONFIG_JSONC: &str = r##"{
  // ── AI / Embeddings ──────────────────────────────────────────────
  "ai": {
    "enabled": false,
    "provider": "onnx",                          // "onnx" (local, zero-config) | "ollama" | "openai"
    // "base_url": "http://localhost:11434",     // custom endpoint (ollama/openai)
    // "api_key": "",                            // required for openai; or set OPENAI_API_KEY env
    // "inference_model": "gemma4:e4b",          // ollama: "gemma4:e4b", openai: "gpt-4o-mini"
    // "fast_model": "gemma4:e4b",               // ollama: "gemma4:e4b", openai: "gpt-4o-mini"
    // "embedding_model": "",                    // onnx: "Xenova/all-MiniLM-L6-v2", ollama: "qwen3-embedding:0.6b", openai: "text-embedding-3-small"
    // "embedding_dimensions": 384,              // onnx: 384, openai: 1536
    "summarize_on_index": false,
    "summarize_batch_size": 20,
    "summarize_kinds": ["class", "function", "method", "interface", "trait", "enum", "type"],
    "concurrency": 1                            // match OLLAMA_NUM_PARALLEL for ollama
    // "reranker_model": ""                      // optional: e.g. "bge-reranker-v2-m3"
  },

  // ── Security ─────────────────────────────────────────────────────
  "security": {
    // "secret_patterns": [],                    // extra regex patterns to detect secrets
    // "max_file_size_bytes": 1048576,           // skip files larger than this (1 MB)
    // "max_files": 100000,                      // max files per project (0 disables)
    // "max_total_bytes": 8589934592             // max total bytes of indexable files per project, 8 GiB (0 disables)
  },

  // ── Predictive analysis ──────────────────────────────────────────
  "predictive": {
    "enabled": true,
    "weights": {
      "bug":         { "churn": 0.20, "fix_ratio": 0.20, "complexity": 0.20, "coupling": 0.15, "pagerank": 0.10, "authors": 0.15 },
      "tech_debt":   { "complexity": 0.30, "coupling": 0.25, "test_gap": 0.25, "churn": 0.20 },
      "change_risk": { "blast_radius": 0.25, "complexity": 0.20, "churn": 0.20, "test_gap": 0.20, "coupling": 0.15 }
    },
    "cache_ttl_minutes": 60,
    "git_since_days": 180,
    "module_depth": 2
  },

  // ── Intent / domain classification ───────────────────────────────
  "intent": {
    "enabled": false,
    // "domain_hints": {},                       // { "domain_name": ["path/pattern/**"] }
    // "custom_domains": [],                     // [{ "name": "...", "path_patterns": ["..."] }]
    "auto_classify_on_index": true,
    "classify_batch_size": 100
  },

  // ── Runtime tracing (OpenTelemetry) ──────────────────────────────
  "runtime": {
    "enabled": false,
    "otlp": {
      "port": 4318,
      "host": "127.0.0.1",
      "max_body_bytes": 4194304
    },
    "retention": {
      "max_span_age_days": 7,
      "max_aggregate_age_days": 90,
      "prune_interval": 100
    },
    "mapping": {
      "fqn_attributes": ["code.function", "code.namespace", "code.filepath"],
      "route_patterns": ["^(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\\s+(.+)$"]
    }
  },

  // ── Cross-repo topology ──────────────────────────────────────────
  "topology": {
    "enabled": true,
    // "repos": [],                              // extra repo paths for subprojects
    "auto_detect": true,
    "auto_discover": true
    // "contract_globs": []                      // globs for API contract files
  },

  // ── Quality gates ────────────────────────────────────────────────
  "quality_gates": {
    "enabled": true,
    "fail_on": "error",                          // "error" | "warning" | "none"
    "rules": {
      // "max_cyclomatic_complexity":       { "threshold": 20, "severity": "error" },
      // "max_coupling_instability":        { "threshold": 0.8, "severity": "warning" },
      // "max_circular_import_chains":      { "threshold": 0, "severity": "error" },
      // "max_dead_exports_percent":        { "threshold": 10, "severity": "warning" },
      // "max_tech_debt_grade":             { "threshold": "C", "severity": "warning" },
      // "max_security_critical_findings":  { "threshold": 0, "severity": "error" },
      // "max_antipattern_count":           { "threshold": 5, "severity": "warning" },
      // "max_code_smell_count":            { "threshold": 10, "severity": "warning" }
    }
  },

  // ── Patch verification (verify_patch) ────────────────────────────
  "verify": {
    "enabled": true,
    "max_attempts": 3,                           // 1..10 failed attempts before the pack is exhausted
    "run_detected": true,                        // include auto-detected syntax/script checks
    "timeout_ms": 60000,                         // per-check default; each check is capped at 180000
    // "checks": [                               // shell commands run in the isolated copy (trust boundary)
    //   { "name": "tests", "command": "npm test", "timeout_ms": 120000 }
    // ],
    // "protected_paths": ["tools/fixtures/"]    // paths a patch may never edit (check helpers/fixtures)
  },

  // ── Tool exposure ────────────────────────────────────────────────
  "tools": {
    "preset": "minimal",                         // "minimal" | "standard" | "full" | custom preset name — anything outside the preset is one load_tools call away
    // "include": [],                            // whitelist specific tools
    // "exclude": [],                            // blacklist specific tools
    // "descriptions": {},                       // override tool descriptions
    "description_verbosity": "full",             // "full" | "minimal" | "none"
    "instructions_verbosity": "full",            // "full" | "minimal" | "none"
    "agent_behavior": "off",                     // "strict" | "minimal" | "off" — behavior rules (anti-sycophancy, goal-driven, etc.). Max-tier init sets to "strict".
    "meta_fields": true                          // true | false | ["_hints", "_budget_warning", ...]
  },

  // ── Indexing ignore rules ────────────────────────────────────────
  "ignore": {
    "directories": [],                           // extra directory names to skip
    "patterns": []                               // extra gitignore-style patterns
  },

  // ── Auto-registration (throwaway checkouts) ──────────────────────
  "auto_register": {
    "mode": "always",                            // "always" | "never" | "ask" ("ask" currently behaves as "never"; no interactive prompt exists in the daemon path yet)
    "exclude": []                                // extra user globs for throwaway checkouts, e.g. ["~/.gate/worktrees/**"]; temp/system roots are already refused by the built-in root guard
  },

  // ── Framework-specific ───────────────────────────────────────────
  "frameworks": {
    "laravel": {
      "artisan": { "enabled": true, "timeout": 10000 },
      "graceful_degradation": true
    }
  },

  // ── Logging ───────────────────────────────────────────────────────
  "logging": {
    "file": false,                                 // enable file logging
    "path": "~/.trace/run.log",                    // log file location
    "level": "info",                               // "trace" | "debug" | "info" | "warn" | "error" | "fatal"
    "max_size_mb": 10                              // rotate when log exceeds this size
  },

  // ── File watcher ─────────────────────────────────────────────────
  "watch": {
    "enabled": true,
    "debounceMs": 2000
  },

  // ── Per-project overrides ────────────────────────────────────────
  // Keys are absolute paths; values override any top-level setting for that project.
  // Example:
  // "projects": {
  //   "/path/to/project": {
  //     "ai": { "enabled": true, "concurrency": 4 },
  //     "include": ["src/**/*.ts"],
  //     "exclude": ["dist/**"]
  //   }
  // }
  "projects": {}
}
"##;

/// Raw home directory (`HOME`, then `USERPROFILE`).
pub fn raw_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(unix)]
pub fn passwd_home_dir() -> Option<PathBuf> {
    use std::ffi::CStr;
    unsafe {
        let uid = libc::getuid();
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buf = vec![0 as libc::c_char; 8192];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let code = libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result);
        if code == 0 && !result.is_null() && !pwd.pw_dir.is_null() {
            let dir = CStr::from_ptr(pwd.pw_dir).to_string_lossy().into_owned();
            if !dir.is_empty() {
                return Some(PathBuf::from(dir));
            }
        }
    }
    None
}

#[cfg(not(unix))]
pub fn passwd_home_dir() -> Option<PathBuf> {
    None
}

fn looks_like_agy_home(home: &Path) -> bool {
    let s = home.to_string_lossy();
    for (idx, _) in s.match_indices(".agy") {
        let before_ok = idx > 0 && matches!(s.as_bytes()[idx - 1], b'/' | b'\\');
        let after = idx + 4;
        let after_ok = after == s.len() || matches!(s.as_bytes()[after], b'/' | b'\\');
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

/// Canonical user home matching TS `resolveUserHome()`: when HOME points into
/// an agent sandbox (`~/.agy/...`) prefer the real passwd home directory.
pub fn resolve_user_home() -> PathBuf {
    let home = raw_home_dir();
    if looks_like_agy_home(&home) {
        if let Some(real) = passwd_home_dir() {
            if real.exists() && real != home {
                return real;
            }
        }
    }
    home
}

/// Canonicalise an existing path so symlinks and aliases like `/var` vs
/// `/private/var` compare equal. Non-existent paths fall back to lexical
/// normalization, which still absorbs trailing slashes and `..` segments.
pub fn canonical_compare_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| trace_core::normalize_abs(path))
}

/// User home directory used as the stop boundary for project-local config
/// discovery. Mirrors cosmiconfig's default `stopDir = os.homedir()`: files
/// directly in the user's home (`~/.trace/.config.json`, `~/.trace.json`,
/// `~/.trace-mcp.json`, ...) are global config, never a project-local config.
///
/// The user home is explicit on [`Paths`] (never inferred from the state-home
/// basename), so a custom `TRACE_MCP_HOME=/Volumes/ext/.trace` still stops at
/// the real user home.
pub fn local_config_home(paths: &Paths) -> PathBuf {
    canonical_compare_path(&paths.user_home)
}

/// Global config documents for `home` + the active state-home config. These
/// must never be selected as a project-local override.
pub fn global_config_documents(home: &Path, active_global_config: &Path) -> Vec<PathBuf> {
    let home = canonical_compare_path(home);
    vec![
        canonical_compare_path(active_global_config),
        canonical_compare_path(&home.join(".trace").join(".config.json")),
        canonical_compare_path(&home.join(".trace-mcp").join(".config.json")),
    ]
}

/// Global config documents for a [`Paths`] state home.
pub fn paths_global_config_documents(paths: &Paths) -> Vec<PathBuf> {
    global_config_documents(&local_config_home(paths), &paths.global_config_path)
}

/// True when `candidate` resolves to any of the global config documents.
pub fn is_global_config_candidate(candidate: &Path, globals: &[PathBuf]) -> bool {
    let candidate = canonical_compare_path(candidate);
    globals
        .iter()
        .any(|global| canonical_compare_path(global) == candidate)
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn expand_tilde(value: &str, home: &Path) -> PathBuf {
    if value == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        return home.join(rest);
    }
    PathBuf::from(value)
}

/// Resolve the state home exactly like TS `TRACE_MCP_HOME`:
/// `TRACE_MCP_DATA_DIR` → `TRACE_MCP_HOME` → `TRACE_HOME` → `~/.trace`
/// (leading `~` expanded; legacy `~/.trace-mcp` migrated once).
pub fn resolve_state_home() -> PathBuf {
    for key in ["TRACE_MCP_DATA_DIR", "TRACE_MCP_HOME", "TRACE_HOME"] {
        let Ok(raw) = std::env::var(key) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        let home = raw_home_dir();
        let expanded = expand_tilde(&raw, &home);
        return trace_core::normalize_abs(&expanded);
    }

    let user_home = resolve_user_home();
    let target = user_home.join(".trace");
    let legacy = user_home.join(".trace-mcp");

    if std::env::var_os("VITEST").is_none()
        && !target.exists()
        && !is_symlink(&target)
        && !is_symlink(&legacy)
        && legacy.is_dir()
    {
        match fs::rename(&legacy, &target) {
            Ok(()) => {
                let _ = fs::write(target.join(".migrated-from-trace-mcp"), b"");
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                eprintln!(
                    "[trace] Could not migrate \"{}\" to \"{}\": {}\n[trace] Starting with an empty \"{}\". Your existing projects, decision memory and indexes are still in \"{}\" — move that directory to \"{}\" manually to keep them.",
                    legacy.display(),
                    target.display(),
                    err,
                    target.display(),
                    legacy.display(),
                    target.display()
                );
            }
        }
    }
    trace_core::normalize_abs(&target)
}

/// All trace state paths for one process, resolved from env.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Paths {
    pub home: PathBuf,
    /// Explicit user home used for local-config discovery stop boundaries.
    /// Defaults to [`resolve_user_home`]; isolated tests can pass a temp home.
    pub user_home: PathBuf,
    pub index_dir: PathBuf,
    pub ephemeral_index_dir: PathBuf,
    pub registry_path: PathBuf,
    pub global_config_path: PathBuf,
    pub status_dir: PathBuf,
    pub locks_dir: PathBuf,
    pub sessions_dir: PathBuf,
    pub daemon_log_path: PathBuf,
    pub daemon_disabled_path: PathBuf,
    pub daemon_pid_path: PathBuf,
    pub restart_marker_path: PathBuf,
    pub consent_path: PathBuf,
    pub savings_path: PathBuf,
    pub topology_db_path: PathBuf,
    pub decisions_db_path: PathBuf,
    pub state_db_path: PathBuf,
    pub hook_stats_path: PathBuf,
    pub session_fallbacks_path: PathBuf,
    pub last_init_version_path: PathBuf,
    pub launcher_env_path: PathBuf,
    pub launcher_bin_path: PathBuf,
    pub daemon_token_path: PathBuf,
    pub default_daemon_port: u16,
}

impl Paths {
    /// Deterministic paths rooted at an explicit state home (unit tests /
    /// isolated helpers). The user-home stop boundary defaults to
    /// [`resolve_user_home`]; use [`Paths::with_home_and_user_home`] to pin it.
    /// Production resolves via [`Paths::resolve`].
    pub fn with_home(home: PathBuf) -> Self {
        Self::with_home_and_user_home(home, resolve_user_home())
    }

    /// Like [`Paths::with_home`] with an explicit user home for local-config
    /// discovery (for daemons pinned to a test home or isolated tests).
    pub fn with_home_and_user_home(home: PathBuf, user_home: PathBuf) -> Self {
        let home = trace_core::normalize_abs(&home);
        let user_home = trace_core::normalize_abs(&user_home);
        let index_dir = home.join("index");
        let ephemeral_index_dir = index_dir.join("ephemeral");
        Self {
            user_home,
            index_dir: index_dir.clone(),
            ephemeral_index_dir,
            registry_path: home.join("registry.json"),
            global_config_path: home.join(".config.json"),
            status_dir: home.join("status"),
            locks_dir: home.join("locks"),
            sessions_dir: home.join("sessions"),
            daemon_log_path: home.join("daemon.log"),
            daemon_disabled_path: home.join("daemon.disabled"),
            daemon_pid_path: home.join("daemon.pid"),
            restart_marker_path: home.join("daemon-restart.marker"),
            consent_path: home.join("consent.json"),
            savings_path: home.join("savings.json"),
            topology_db_path: home.join("topology.db"),
            decisions_db_path: home.join("decisions.db"),
            state_db_path: home.join("state.db"),
            hook_stats_path: home.join("hook-stats.jsonl"),
            session_fallbacks_path: home.join("session-fallbacks.jsonl"),
            last_init_version_path: home.join("last_init_version.txt"),
            launcher_env_path: home.join("launcher.env"),
            launcher_bin_path: home.join("bin").join("trace"),
            daemon_token_path: home.join(DAEMON_TOKEN_FILENAME),
            default_daemon_port: 3741,
            home,
        }
    }

    pub fn resolve() -> Self {
        let home = resolve_state_home();
        let user_home = trace_core::normalize_abs(&resolve_user_home());
        let index_dir = home.join("index");
        let ephemeral_index_dir = index_dir.join("ephemeral");
        let port = std::env::var("TRACE_MCP_DAEMON_PORT")
            .ok()
            .and_then(|v| {
                if v.trim().is_empty() {
                    None
                } else {
                    v.trim().parse::<i64>().ok()
                }
            })
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(3741);
        Self {
            user_home,
            index_dir: index_dir.clone(),
            ephemeral_index_dir,
            registry_path: home.join("registry.json"),
            global_config_path: home.join(".config.json"),
            status_dir: home.join("status"),
            locks_dir: home.join("locks"),
            sessions_dir: home.join("sessions"),
            daemon_log_path: home.join("daemon.log"),
            daemon_disabled_path: home.join("daemon.disabled"),
            daemon_pid_path: home.join("daemon.pid"),
            restart_marker_path: home.join("daemon-restart.marker"),
            consent_path: home.join("consent.json"),
            savings_path: home.join("savings.json"),
            topology_db_path: home.join("topology.db"),
            decisions_db_path: home.join("decisions.db"),
            state_db_path: home.join("state.db"),
            hook_stats_path: home.join("hook-stats.jsonl"),
            session_fallbacks_path: home.join("session-fallbacks.jsonl"),
            last_init_version_path: home.join("last_init_version.txt"),
            launcher_env_path: home.join("launcher.env"),
            launcher_bin_path: home.join("bin").join("trace"),
            daemon_token_path: home.join(DAEMON_TOKEN_FILENAME),
            default_daemon_port: port,
            home,
        }
    }

    /// Default per-project DB path under this state home.
    pub fn db_path_for(&self, project_root: &Path) -> PathBuf {
        let abs = trace_core::normalize_abs(project_root);
        let abs_str = abs.to_string_lossy();
        let name = trace_core::project_name(&abs_str);
        let hash = trace_core::project_hash(&abs_str);
        self.index_dir.join(format!("{name}-{hash}.db"))
    }

    pub fn ephemeral_db_path_for(&self, project_root: &Path) -> PathBuf {
        let abs = trace_core::normalize_abs(project_root);
        let abs_str = abs.to_string_lossy();
        let name = trace_core::project_name(&abs_str);
        let hash = trace_core::project_hash(&abs_str);
        self.ephemeral_index_dir.join(format!("{name}-{hash}.db"))
    }
}

/// Create the state home, index dirs (0700 on POSIX) and seed `.config.json`
/// create-only (0600). Mirrors TS `ensureGlobalDirs()`.
pub fn ensure_global_dirs(paths: &Paths) -> std::io::Result<()> {
    fs::create_dir_all(&paths.ephemeral_index_dir)?;
    set_mode(&paths.home, 0o700);
    set_mode(&paths.index_dir, 0o700);
    set_mode(&paths.ephemeral_index_dir, 0o700);

    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&paths.global_config_path)
    {
        Ok(mut f) => {
            f.write_all(DEFAULT_CONFIG_JSONC.as_bytes())?;
            set_mode(&paths.global_config_path, 0o600);
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    Ok(())
}

#[cfg(unix)]
pub fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
pub fn set_mode(_path: &Path, _mode: u32) {}

/// Generate 32 random bytes as 64 lowercase hex characters. Reads
/// `/dev/urandom`; falls back to a time/PID/counter xorshift only when the
/// device is unavailable.
fn random_token_hex() -> String {
    let mut bytes = [0u8; 32];
    let mut filled = false;
    if let Ok(mut file) = fs::File::open("/dev/urandom") {
        if file.read_exact(&mut bytes).is_ok() {
            filled = true;
        }
    }
    if !filled {
        let counter = TOKEN_COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut state = nanos
            ^ ((std::process::id() as u64) << 32)
            ^ counter.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for chunk in bytes.chunks_mut(8) {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let value = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
            chunk.copy_from_slice(&value.to_le_bytes()[..chunk.len()]);
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn read_token_file(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let trimmed = raw.trim();
    if trimmed.len() >= 32 {
        Some(trimmed.to_string())
    } else {
        None
    }
}

/// Read the per-install daemon token if present. Never creates or modifies
/// the file. Mirrors TS `readDaemonToken`.
pub fn read_daemon_token(paths: &Paths) -> Option<String> {
    read_token_file(&paths.daemon_token_path)
}

/// Return the daemon token, creating it on first use with mode 0600. Safe
/// across concurrent processes: `create_new` lets exactly one writer win.
/// Mirrors TS `ensureDaemonToken`.
pub fn ensure_daemon_token(paths: &Paths) -> std::io::Result<String> {
    fs::create_dir_all(&paths.home)?;
    set_mode(&paths.home, 0o700);
    for _ in 0..2 {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&paths.daemon_token_path) {
            Ok(mut file) => {
                let token = random_token_hex();
                file.write_all(token.as_bytes())?;
                file.write_all(b"\n")?;
                file.flush()?;
                set_mode(&paths.daemon_token_path, 0o600);
                return Ok(token);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Some(existing) = read_token_file(&paths.daemon_token_path) {
                    return Ok(existing);
                }
                // Empty/corrupt leftover from an interrupted first write: drop
                // it and retry once so the daemon can still start.
                let _ = fs::remove_file(&paths.daemon_token_path);
            }
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not create daemon token",
    ))
}

#[cfg(unix)]
fn existing_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn existing_mode(_path: &Path) -> Option<u32> {
    None
}

/// Atomically write bytes to `target` (tmp + fsync + rename), rejecting
/// symlink targets and preserving the existing mode unless `mode` is given.
pub fn atomic_write_bytes(
    target: &Path,
    bytes: &[u8],
    mode: Option<u32>,
    reject_symlinks: bool,
) -> std::io::Result<()> {
    if reject_symlinks && is_symlink(target) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "atomic-write: refusing to overwrite symlink at {}",
                target.display()
            ),
        ));
    }
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let file_mode = mode.or_else(|| existing_mode(target)).unwrap_or(0o644);
    let base = target
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = target.with_file_name(format!(".{base}.tmp.{}.{n}{:x}", std::process::id(), nanos));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(file_mode);
    }
    let write_result = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        let _ = f.sync_all();
        drop(f);
        set_mode(&tmp, file_mode);
        fs::rename(&tmp, target)
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_result
}

/// Atomic string write with trailing newline (TS `atomicWriteString`).
pub fn atomic_write_string(target: &Path, payload: &str, mode: Option<u32>) -> std::io::Result<()> {
    let mut body = payload.to_string();
    if !body.ends_with('\n') {
        body.push('\n');
    }
    atomic_write_bytes(target, body.as_bytes(), mode, true)
}

/// Atomic pretty JSON write with trailing newline.
pub fn atomic_write_json(target: &Path, value: &Value, mode: Option<u32>) -> std::io::Result<()> {
    let rendered = serde_json::to_string_pretty(value).map_err(std::io::Error::other)?;
    atomic_write_string(target, &rendered, mode)
}

pub fn read_to_string_if_exists(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// Current UTC timestamp in `YYYY-MM-DDTHH:MM:SS.sssZ` (JS `toISOString`).
pub fn now_iso8601() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    format_iso_ms(ms)
}

/// Format epoch milliseconds as JS `toISOString()`.
pub fn format_iso_ms(epoch_ms: i64) -> String {
    let ms = epoch_ms.rem_euclid(1000);
    let secs = epoch_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let hh = sec_of_day / 3600;
    let mm = (sec_of_day % 3600) / 60;
    let ss = sec_of_day % 60;
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{ms:03}Z")
}

/// Days since Unix epoch → (year, month 1-12, day 1-31).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SS(.sss)?Z`) to epoch ms.
pub fn parse_iso_ms(input: &str) -> Option<i64> {
    let s = input.trim();
    if s.len() < 19 {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let m: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let hh: i64 = s.get(11..13)?.parse().ok()?;
    let mm: i64 = s.get(14..16)?.parse().ok()?;
    let ss: i64 = s.get(17..19)?.parse().ok()?;
    let mut ms = 0i64;
    if s.as_bytes().get(19) == Some(&b'.') {
        let frac: String = s
            .chars()
            .skip(20)
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !frac.is_empty() {
            let mut padded = frac;
            while padded.len() < 3 {
                padded.push('0');
            }
            ms = padded.get(0..3)?.parse().ok()?;
        }
    }
    let days = days_from_civil(y, m, d);
    Some((days * 86_400 + hh * 3600 + mm * 60 + ss) * 1000 + ms)
}

pub fn file_mtime_ms(metadata: &fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Collapse `HOME` prefix to `~` for human output.
pub fn short_path(path: &Path) -> String {
    let home = raw_home_dir();
    let p = path.to_string_lossy();
    let h = home.to_string_lossy();
    if !h.is_empty() && p.starts_with(h.as_ref()) {
        let rest = &p[h.len()..];
        if rest.starts_with('/') || rest.is_empty() {
            return format!("~{rest}");
        }
    }
    p.into_owned()
}

/// Emit a JS-style JSON number: integral floats serialize without `.0`
/// (JS `JSON.stringify(4.0)` => `4`), matching TypeScript contract snapshots.
pub fn json_number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        Value::from(value as i64)
    } else {
        Value::from(value)
    }
}

/// Format a byte count like TS `fmtBytes`.
pub fn fmt_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    if bytes < 1024 * 1024 {
        return format!("{:.1} KB", bytes as f64 / 1024.0);
    }
    if bytes < 1024 * 1024 * 1024 {
        return format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0));
    }
    format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}
