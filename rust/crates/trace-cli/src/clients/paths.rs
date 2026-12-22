// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Platform + environment aware config-path resolution and client detection.
//!
//! Mirrors `getConfigPath()` in `src/init/mcp-client.ts` and the detection
//! walk in `packages/app/src/shared/mcp-detector.ts`. Every function takes an
//! explicit [`ClientEnv`] so tests never depend on the host's real HOME.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::jsonc;
use super::{ClientId, McpScope, LEGACY_MCP_KEY, MCP_KEY};
use crate::fsutil::{normalize_for_compare, path_string, read_if_exists};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Darwin,
    Win32,
    Linux,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Platform::Darwin
        } else if cfg!(target_os = "windows") {
            Platform::Win32
        } else if cfg!(target_os = "linux") {
            Platform::Linux
        } else {
            Platform::Other
        }
    }
}

/// Environment snapshot consumed by client-config code. Built from the process
/// by [`ClientEnv::from_process`] and constructed directly in tests.
#[derive(Debug, Clone)]
pub struct ClientEnv {
    pub home: PathBuf,
    pub cwd: PathBuf,
    pub platform: Platform,
    pub vars: BTreeMap<String, String>,
    /// Test seam for `isClaudeDesktopRunning()`. `None` probes the OS.
    pub claude_desktop_running: Option<bool>,
}

/// The OS account's home directory (distinct from a test/sandbox HOME env).
#[cfg(unix)]
fn system_home_dir() -> Option<std::path::PathBuf> {
    use std::ffi::{CStr, OsString};
    use std::os::unix::ffi::OsStringExt;
    // SAFETY: getpwuid returns a pointer into static storage on success; we
    // only read pw_dir while it is valid immediately after the call.
    unsafe {
        let passwd = libc::getpwuid(libc::getuid());
        if passwd.is_null() {
            return None;
        }
        let dir = (*passwd).pw_dir;
        if dir.is_null() {
            return None;
        }
        let bytes = CStr::from_ptr(dir).to_bytes().to_vec();
        Some(std::path::PathBuf::from(OsString::from_vec(bytes)))
    }
}

#[cfg(not(unix))]
fn system_home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(std::path::PathBuf::from)
}

/// Snapshot an environment of `OsString` pairs lossily so a non-UTF-8 entry
/// anywhere (or a non-UTF-8 HOME) cannot panic every clients/launcher command.
fn snapshot_env_vars<I>(vars: I) -> BTreeMap<String, String>
where
    I: IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
{
    vars.into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

impl ClientEnv {
    pub fn new(home: impl Into<PathBuf>, cwd: impl Into<PathBuf>, platform: Platform) -> Self {
        Self {
            home: home.into(),
            cwd: cwd.into(),
            platform,
            vars: BTreeMap::new(),
            claude_desktop_running: None,
        }
    }

    pub fn from_process() -> Self {
        let vars = snapshot_env_vars(std::env::vars_os());
        let home = vars
            .get("HOME")
            .filter(|v| !v.is_empty())
            .or_else(|| vars.get("USERPROFILE").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            home,
            cwd,
            platform: Platform::current(),
            vars,
            claude_desktop_running: None,
        }
    }

    pub fn with_var(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.vars.insert(key.into(), value.into());
        self
    }

    pub fn with_vars<I, K, V>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        for (k, v) in vars {
            self.vars.insert(k.into(), v.into());
        }
        self
    }

    pub fn var(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    fn appdata(&self) -> PathBuf {
        match self.var("APPDATA") {
            Some(v) => PathBuf::from(v),
            None => self.home.join("AppData").join("Roaming"),
        }
    }

    fn localappdata(&self) -> PathBuf {
        match self.var("LOCALAPPDATA") {
            Some(v) => PathBuf::from(v),
            None => self.home.join("AppData").join("Local"),
        }
    }

    pub fn hermes_home(&self) -> PathBuf {
        match self.var("HERMES_HOME") {
            Some(v) => PathBuf::from(v),
            None => self.home.join(".hermes"),
        }
    }

    fn xdg_config_home(&self) -> PathBuf {
        self.var("XDG_CONFIG_HOME")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.home.join(".config"))
    }

    /// Launcher home under `$TRACE_MCP_HOME` (trimmed) or `~/.trace`
    /// (matches `getLauncherDir()` in `src/init/launcher.ts`).
    pub fn launcher_dir(&self) -> PathBuf {
        self.var("TRACE_MCP_HOME")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.home.join(".trace"))
    }

    /// Canonical shim path every MCP client entry points at.
    pub fn launcher_path(&self) -> PathBuf {
        let bin = if self.platform == Platform::Win32 {
            "trace.cmd"
        } else {
            "trace"
        };
        self.launcher_dir().join("bin").join(bin)
    }

    pub fn launcher_config_path(&self) -> PathBuf {
        self.launcher_dir().join("launcher.env")
    }

    pub fn vscode_user_dir(&self) -> PathBuf {
        match self.platform {
            Platform::Darwin => self
                .home
                .join("Library")
                .join("Application Support")
                .join("Code")
                .join("User"),
            Platform::Win32 => self.appdata().join("Code").join("User"),
            _ => self.home.join(".config").join("Code").join("User"),
        }
    }

    pub fn default_orchestrator_cli_path(&self) -> PathBuf {
        let install_dir = self
            .var("AO_INSTALL_BIN_DIR")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.home.join(".local").join("bin"));
        let name = if self.platform == Platform::Win32 {
            "ao.exe"
        } else {
            "ao"
        };
        install_dir.join(name)
    }

    /// Locate the `ao` binary, mirroring `resolveOrchestratorCli()` in
    /// `packages/app/src/shared/orchestrator.ts`.
    pub fn resolve_orchestrator_cli(&self) -> Option<PathBuf> {
        let names: &[&str] = if self.platform == Platform::Win32 {
            &["ao.exe"]
        } else {
            &["ao"]
        };
        for key in ["TRACE_MCP_AO_BIN", "TRACE_MCP_AO_CLI"] {
            if let Some(override_path) = self.var(key).map(str::trim).filter(|v| !v.is_empty()) {
                let p = PathBuf::from(override_path);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(install_dir) = self
            .var("AO_INSTALL_BIN_DIR")
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            for name in names {
                candidates.push(PathBuf::from(install_dir).join(name));
            }
        }
        for name in names {
            candidates.push(self.home.join(".local").join("bin").join(name));
            candidates.push(self.home.join(".ao").join("host").join(name));
            candidates.push(self.home.join(".ao").join("host").join("bin").join(name));
            candidates.push(
                self.home
                    .join(".ao")
                    .join("host")
                    .join("current")
                    .join("resources")
                    .join("daemon")
                    .join(name),
            );
            candidates.push(
                self.home
                    .join(".ao")
                    .join("host")
                    .join("current")
                    .join(name),
            );
            candidates.push(self.home.join(".ao").join("bin").join(name));
        }
        for candidate in candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        // PATH fallback mirrors TS for a real user session, but only when the
        // resolved HOME is the OS account's home. Sandboxed/test runs pin a
        // temp HOME and must not pick up (and mutate connectors in) a live
        // Orchestrator install from the developer's PATH.
        let real_session = system_home_dir()
            .map(|home| normalize_for_compare(&home) == normalize_for_compare(&self.home))
            .unwrap_or(true);
        if real_session {
            let path_var = self.var("PATH").or_else(|| self.var("Path")).unwrap_or("");
            for dir in path_var.split(if self.platform == Platform::Win32 {
                ';'
            } else {
                ':'
            }) {
                if dir.is_empty() {
                    continue;
                }
                for name in names {
                    let candidate = Path::new(dir).join(name);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }

    fn probe_claude_desktop_running(&self) -> bool {
        if let Some(injected) = self.claude_desktop_running {
            return injected;
        }
        match self.platform {
            Platform::Darwin => Command::new("ps")
                .args(["-A", "-o", "command="])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| {
                    let text = String::from_utf8_lossy(&out.stdout);
                    text.lines().any(|line| {
                        let line = line.trim_end();
                        line.ends_with("/Applications/Claude.app/Contents/MacOS/Claude")
                            || line.contains("/Applications/Claude.app/Contents/MacOS/Claude ")
                    })
                })
                .unwrap_or(false),
            Platform::Linux => Command::new("pgrep")
                .args(["-x", "claude-desktop"])
                .status()
                .map(|s| s.success())
                .unwrap_or(false),
            Platform::Win32 => Command::new("tasklist")
                .args(["/FI", "IMAGENAME eq Claude.exe", "/FO", "CSV", "/NH"])
                .output()
                .ok()
                .filter(|out| out.status.success())
                .map(|out| {
                    String::from_utf8_lossy(&out.stdout)
                        .to_ascii_lowercase()
                        .contains("claude.exe")
                })
                .unwrap_or(false),
            Platform::Other => false,
        }
    }

    /// Public probe used by the Claude Desktop write guard.
    pub fn is_claude_desktop_running(&self) -> bool {
        self.probe_claude_desktop_running()
    }
}

/// Effective scope after the always-global override.
pub fn effective_scope(client: ClientId, scope: McpScope) -> McpScope {
    if client.is_always_global() {
        McpScope::Global
    } else {
        scope
    }
}

/// Config path resolution, mirroring `getConfigPath()`.
/// Returns `None` for manual-only clients and Orchestrator.
pub fn get_config_path(
    env: &ClientEnv,
    client: ClientId,
    project_root: &Path,
    scope: McpScope,
) -> Option<PathBuf> {
    let home = env.home();
    match client {
        ClientId::ClaudeCode => Some(if scope == McpScope::Global {
            home.join(".claude.json")
        } else {
            project_root.join(".mcp.json")
        }),
        ClientId::ClawCode => Some(if scope == McpScope::Global {
            home.join(".claw").join("settings.json")
        } else {
            project_root.join(".claw.json")
        }),
        ClientId::ClaudeDesktop => Some(match env.platform {
            Platform::Darwin => home
                .join("Library")
                .join("Application Support")
                .join("Claude")
                .join("claude_desktop_config.json"),
            _ => env
                .appdata()
                .join("Claude")
                .join("claude_desktop_config.json"),
        }),
        ClientId::Cursor => Some(if scope == McpScope::Global {
            home.join(".cursor").join("mcp.json")
        } else {
            project_root.join(".cursor").join("mcp.json")
        }),
        ClientId::Windsurf => Some(if scope == McpScope::Global {
            home.join(".windsurf").join("mcp.json")
        } else {
            project_root.join(".windsurf").join("mcp.json")
        }),
        ClientId::Continue => Some(if scope == McpScope::Global {
            home.join(".continue").join("mcpServers").join("mcp.json")
        } else {
            project_root
                .join(".continue")
                .join("mcpServers")
                .join("mcp.json")
        }),
        ClientId::Junie => Some(if scope == McpScope::Global {
            home.join(".junie").join("mcp").join("mcp.json")
        } else {
            project_root.join(".junie").join("mcp").join("mcp.json")
        }),
        ClientId::Codex => Some(if scope == McpScope::Global {
            home.join(".codex").join("config.toml")
        } else {
            project_root.join(".codex").join("config.toml")
        }),
        ClientId::JetbrainsAi | ClientId::Warp => None,
        ClientId::Amp => {
            let base = if scope == McpScope::Global {
                home.join(".config").join("amp")
            } else {
                project_root.join(".amp")
            };
            let jsonc_path = base.join("settings.jsonc");
            let json_path = base.join("settings.json");
            if jsonc_path.exists() {
                Some(jsonc_path)
            } else {
                Some(json_path)
            }
        }
        ClientId::FactoryDroid => Some(if scope == McpScope::Global {
            home.join(".factory").join("mcp.json")
        } else {
            project_root.join(".factory").join("mcp.json")
        }),
        ClientId::Hermes => Some(env.hermes_home().join("config.yaml")),
        ClientId::Cline => Some(
            env.vscode_user_dir()
                .join("globalStorage")
                .join("saoudrizwan.claude-dev")
                .join("settings")
                .join("cline_mcp_settings.json"),
        ),
        ClientId::Kilocode => Some(
            env.vscode_user_dir()
                .join("globalStorage")
                .join("kilocode.kilo-code")
                .join("settings")
                .join("mcp_settings.json"),
        ),
        ClientId::Antigravity => Some(home.join(".gemini").join("config").join("mcp_config.json")),
        ClientId::Zed => Some(match scope {
            McpScope::Project => project_root.join(".zed").join("settings.json"),
            McpScope::Global => match env.platform {
                Platform::Win32 => env.appdata().join("Zed").join("settings.json"),
                _ => env.xdg_config_home().join("zed").join("settings.json"),
            },
        }),
        ClientId::MinimaxCode => {
            let candidates = [
                home.join(".minimax").join("mcp.json"),
                home.join(".minimax").join("mcp").join("mcp.json"),
                home.join(".mavis").join("mcp").join("mcp.json"),
                home.join(".mavis").join("mcp.json"),
            ];
            Some(
                candidates
                    .iter()
                    .find(|p| p.exists())
                    .cloned()
                    .unwrap_or_else(|| candidates[0].clone()),
            )
        }
        ClientId::Kimi => Some(home.join(".kimi").join("mcp.json")),
        ClientId::Opencode => Some(match scope {
            McpScope::Global => {
                let dir = home.join(".config").join("opencode");
                let jsonc_path = dir.join("opencode.jsonc");
                if jsonc_path.exists() {
                    jsonc_path
                } else {
                    dir.join("opencode.json")
                }
            }
            McpScope::Project => {
                let jsonc_path = project_root.join("opencode.jsonc");
                if jsonc_path.exists() {
                    jsonc_path
                } else {
                    project_root.join("opencode.json")
                }
            }
        }),
        ClientId::Orchestrator => None,
    }
}

// ---------------------------------------------------------------------------
// Detection (packages/app/src/shared/mcp-detector.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedMcpClient {
    pub name: ClientId,
    pub config_path: String,
    pub has_trace_mcp: bool,
}

fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0 && !v.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

fn nullish_trace_or_legacy(servers: Option<&Value>) -> (Option<&Value>, Option<&Value>) {
    // Mirrors `servers?.["trace"] ?? servers?.["trace-mcp"]`: only `null`
    // (present-but-null) falls back; `false`/empty stay selected.
    let trace = servers
        .and_then(|s| s.get(MCP_KEY))
        .filter(|v| !v.is_null());
    let legacy = servers
        .and_then(|s| s.get(LEGACY_MCP_KEY))
        .filter(|v| !v.is_null());
    (trace, legacy)
}

fn mcp_servers_has_trace(content: &Value) -> bool {
    let (trace, legacy) = nullish_trace_or_legacy(content.get("mcpServers"));
    js_truthy(trace.or(legacy))
}

fn jsonc_servers_has_trace(content: &Value, top_key: &str) -> bool {
    let (trace, legacy) = nullish_trace_or_legacy(content.get(top_key));
    js_truthy(trace.or(legacy))
}

fn push_json_config(out: &mut Vec<DetectedMcpClient>, client: ClientId, path: &Path) {
    let Ok(Some(raw)) = read_if_exists(path) else {
        return;
    };
    let has = match serde_json::from_str::<Value>(&raw) {
        Ok(content) => mcp_servers_has_trace(&content),
        Err(_) => false,
    };
    out.push(DetectedMcpClient {
        name: client,
        config_path: path_string(path),
        has_trace_mcp: has,
    });
}

fn push_jsonc_config(
    out: &mut Vec<DetectedMcpClient>,
    client: ClientId,
    path: &Path,
    top_key: &str,
) {
    let Ok(Some(raw)) = read_if_exists(path) else {
        return;
    };
    let has = match jsonc::parse_value(&raw) {
        Ok(content) => jsonc_servers_has_trace(&content, top_key),
        Err(_) => false,
    };
    out.push(DetectedMcpClient {
        name: client,
        config_path: path_string(path),
        has_trace_mcp: has,
    });
}

/// True when a trimmed TOML line is a `[mcp_servers.<key>]` section header
/// (including `.env`-style sub-tables), matching `codexSectionHeaderPattern`.
pub fn codex_header_matches(trimmed: &str, key: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix('[') else {
        return false;
    };
    let Some(rest) = rest.strip_prefix("mcp_servers") else {
        return false;
    };
    let rest = rest.trim_start();
    let Some(rest) = rest.strip_prefix('.') else {
        return false;
    };
    let rest = rest.trim_start();
    let rest = rest
        .strip_prefix('"')
        .or_else(|| rest.strip_prefix('\''))
        .unwrap_or(rest);
    let Some(rest) = rest.strip_prefix(key) else {
        return false;
    };
    let rest = rest
        .strip_prefix('"')
        .or_else(|| rest.strip_prefix('\''))
        .unwrap_or(rest);
    // Optional sub-table (`.env`, ...) up to the closing bracket.
    let rest = rest.trim_start();
    let rest = if let Some(after_dot) = rest.strip_prefix('.') {
        match after_dot.find(']') {
            Some(idx) => &after_dot[idx..],
            None => return false,
        }
    } else {
        rest
    };
    rest.trim_start().starts_with(']')
}

pub fn codex_content_has_key(content: &str, key: &str) -> bool {
    content
        .lines()
        .any(|line| codex_header_matches(line.trim(), key))
}

/// Detector variant from `mcp-detector.ts` (matches any `[mcp_servers.trace`
/// header, including a legacy `trace-mcp` section).
fn push_codex_config(out: &mut Vec<DetectedMcpClient>, client: ClientId, path: &Path) {
    let Ok(Some(content)) = read_if_exists(path) else {
        return;
    };
    let has =
        codex_content_has_key(&content, MCP_KEY) || codex_content_has_key(&content, LEGACY_MCP_KEY);
    out.push(DetectedMcpClient {
        name: client,
        config_path: path_string(path),
        has_trace_mcp: has,
    });
}

/// Check a `hub/<extension>/settings/...json` only when its parent dir exists
/// (VS Code extensions create that directory on first install).
fn push_vscode_extension_config(
    out: &mut Vec<DetectedMcpClient>,
    client: ClientId,
    env: &ClientEnv,
    global_storage_dir: &str,
    settings_file: &str,
) {
    let dir = env
        .vscode_user_dir()
        .join("globalStorage")
        .join(global_storage_dir)
        .join("settings");
    if dir.exists() {
        push_json_config(out, client, &dir.join(settings_file));
    }
}

fn hermes_detect_has_trace(content: &str) -> bool {
    // /^mcp_servers\s*:\s*$[\s\S]*?^\s+trace(-mcp)?\s*:/m
    let mut in_servers = false;
    for line in content.lines() {
        if !in_servers {
            let trimmed_end = line.trim_end();
            if trimmed_end.trim_start() == "mcp_servers:" || line.starts_with("mcp_servers") {
                // `^mcp_servers\s*:\s*$` — no leading indentation.
                if let Some(rest) = line.strip_prefix("mcp_servers") {
                    let rest = rest.trim();
                    if rest == ":" {
                        in_servers = true;
                    }
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix(|c: char| c == ' ' || c == '\t') {
            let trimmed = rest.trim_start();
            if trimmed.starts_with("trace:") || trimmed.starts_with("trace-mcp:") {
                return true;
            }
            // `trace` followed only by whitespace then ':'
            for key in [MCP_KEY, LEGACY_MCP_KEY] {
                if let Some(after) = trimmed.strip_prefix(key) {
                    if after.trim_start().starts_with(':') {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn warp_app_paths(env: &ClientEnv) -> Vec<PathBuf> {
    match env.platform {
        Platform::Darwin => vec![
            PathBuf::from("/Applications/Warp.app"),
            env.home().join("Applications").join("Warp.app"),
        ],
        Platform::Win32 => vec![env.localappdata().join("Programs").join("Warp")],
        _ => vec![
            env.home()
                .join(".local")
                .join("share")
                .join("warp-terminal"),
            PathBuf::from("/usr/bin/warp-terminal"),
        ],
    }
}

/// Detect installed MCP clients and whether each config already carries a
/// trace entry. Mirrors `detectMcpClients(projectRoot?, customHome?)`.
pub fn detect_mcp_clients(env: &ClientEnv, project_root: Option<&Path>) -> Vec<DetectedMcpClient> {
    let home = env.home();
    let mut out: Vec<DetectedMcpClient> = Vec::new();

    // Claude Code: project `.mcp.json` first, then global either file.
    if let Some(root) = project_root {
        push_json_config(&mut out, ClientId::ClaudeCode, &root.join(".mcp.json"));
    }
    push_json_config(&mut out, ClientId::ClaudeCode, &home.join(".claude.json"));
    push_json_config(
        &mut out,
        ClientId::ClaudeCode,
        &home.join(".claude").join("settings.json"),
    );

    // Claw Code: project `.claw.json`, then global.
    if let Some(root) = project_root {
        push_json_config(&mut out, ClientId::ClawCode, &root.join(".claw.json"));
    }
    push_json_config(
        &mut out,
        ClientId::ClawCode,
        &home.join(".claw").join("settings.json"),
    );

    // Claude Desktop per platform.
    match env.platform {
        Platform::Darwin => push_json_config(
            &mut out,
            ClientId::ClaudeDesktop,
            &home
                .join("Library")
                .join("Application Support")
                .join("Claude")
                .join("claude_desktop_config.json"),
        ),
        Platform::Win32 => push_json_config(
            &mut out,
            ClientId::ClaudeDesktop,
            &env.appdata()
                .join("Claude")
                .join("claude_desktop_config.json"),
        ),
        _ => {}
    }

    let has_name = |out: &[DetectedMcpClient], name: ClientId| out.iter().any(|c| c.name == name);

    // Global-first clients with project fallback.
    push_json_config(
        &mut out,
        ClientId::Cursor,
        &home.join(".cursor").join("mcp.json"),
    );
    if let Some(root) = project_root {
        if !has_name(&out, ClientId::Cursor) {
            push_json_config(
                &mut out,
                ClientId::Cursor,
                &root.join(".cursor").join("mcp.json"),
            );
        }
    }
    push_json_config(
        &mut out,
        ClientId::Windsurf,
        &home.join(".windsurf").join("mcp.json"),
    );
    if let Some(root) = project_root {
        if !has_name(&out, ClientId::Windsurf) {
            push_json_config(
                &mut out,
                ClientId::Windsurf,
                &root.join(".windsurf").join("mcp.json"),
            );
        }
    }
    push_json_config(
        &mut out,
        ClientId::Continue,
        &home.join(".continue").join("mcpServers").join("mcp.json"),
    );
    if let Some(root) = project_root {
        if !has_name(&out, ClientId::Continue) {
            push_json_config(
                &mut out,
                ClientId::Continue,
                &root.join(".continue").join("mcpServers").join("mcp.json"),
            );
        }
    }
    push_json_config(
        &mut out,
        ClientId::Junie,
        &home.join(".junie").join("mcp").join("mcp.json"),
    );
    if let Some(root) = project_root {
        if !has_name(&out, ClientId::Junie) {
            push_json_config(
                &mut out,
                ClientId::Junie,
                &root.join(".junie").join("mcp").join("mcp.json"),
            );
        }
    }

    // JetBrains AI Assistant: probe installed IDE config dirs for mcpServer.xml.
    {
        let base = match env.platform {
            Platform::Darwin => home
                .join("Library")
                .join("Application Support")
                .join("JetBrains"),
            Platform::Win32 => env.appdata().join("JetBrains"),
            _ => home.join(".config").join("JetBrains"),
        };
        if base.exists() {
            if let Ok(read_dir) = std::fs::read_dir(&base) {
                for entry in read_dir.flatten() {
                    let mcp_xml = entry.path().join("options").join("mcpServer.xml");
                    if mcp_xml.exists() {
                        out.push(DetectedMcpClient {
                            name: ClientId::JetbrainsAi,
                            config_path: path_string(&mcp_xml),
                            has_trace_mcp: false,
                        });
                        break;
                    }
                }
            }
        }
    }

    // Codex: global then project.
    push_codex_config(
        &mut out,
        ClientId::Codex,
        &home.join(".codex").join("config.toml"),
    );
    if let Some(root) = project_root {
        if !has_name(&out, ClientId::Codex) {
            push_codex_config(
                &mut out,
                ClientId::Codex,
                &root.join(".codex").join("config.toml"),
            );
        }
    }

    // AMP: global first existing, then project.
    {
        let mut checked = false;
        for file in ["settings.jsonc", "settings.json"] {
            let p = home.join(".config").join("amp").join(file);
            if p.exists() {
                push_jsonc_config(&mut out, ClientId::Amp, &p, "amp.mcpServers");
                checked = true;
                break;
            }
        }
        if !checked && !has_name(&out, ClientId::Amp) {
            if let Some(root) = project_root {
                for file in ["settings.jsonc", "settings.json"] {
                    let p = root.join(".amp").join(file);
                    if p.exists() {
                        push_jsonc_config(&mut out, ClientId::Amp, &p, "amp.mcpServers");
                        break;
                    }
                }
            }
        }
    }

    // Factory Droid: global then project.
    push_json_config(
        &mut out,
        ClientId::FactoryDroid,
        &home.join(".factory").join("mcp.json"),
    );
    if let Some(root) = project_root {
        if !has_name(&out, ClientId::FactoryDroid) {
            push_json_config(
                &mut out,
                ClientId::FactoryDroid,
                &root.join(".factory").join("mcp.json"),
            );
        }
    }

    // Warp: app presence probe only (no writable config).
    if warp_app_paths(env).iter().any(|p| p.exists()) {
        out.push(DetectedMcpClient {
            name: ClientId::Warp,
            config_path: "<Warp Settings → Agents → MCP servers>".to_string(),
            has_trace_mcp: false,
        });
    }

    // Hermes: always-global YAML.
    {
        let yaml_path = env.hermes_home().join("config.yaml");
        if let Ok(Some(content)) = read_if_exists(&yaml_path) {
            out.push(DetectedMcpClient {
                name: ClientId::Hermes,
                config_path: path_string(&yaml_path),
                has_trace_mcp: hermes_detect_has_trace(&content),
            });
        }
    }

    // Cline / KiloCode: only when the extension storage dir exists.
    push_vscode_extension_config(
        &mut out,
        ClientId::Cline,
        env,
        "saoudrizwan.claude-dev",
        "cline_mcp_settings.json",
    );
    push_vscode_extension_config(
        &mut out,
        ClientId::Kilocode,
        env,
        "kilocode.kilo-code",
        "mcp_settings.json",
    );

    // Antigravity: never ~/.gemini/settings.json (deprecated Gemini CLI file).
    push_json_config(
        &mut out,
        ClientId::Antigravity,
        &home.join(".gemini").join("config").join("mcp_config.json"),
    );

    // Zed: context_servers in settings.json; user first, project fallback.
    {
        let zed_user = match env.platform {
            Platform::Win32 => env.appdata().join("Zed").join("settings.json"),
            _ => env.xdg_config_home().join("zed").join("settings.json"),
        };
        push_jsonc_config(&mut out, ClientId::Zed, &zed_user, "context_servers");
        if let Some(root) = project_root {
            if !has_name(&out, ClientId::Zed) {
                push_jsonc_config(
                    &mut out,
                    ClientId::Zed,
                    &root.join(".zed").join("settings.json"),
                    "context_servers",
                );
            }
        }
    }

    // MiniMax Code: first existing candidate.
    for p in [
        home.join(".minimax").join("mcp.json"),
        home.join(".minimax").join("mcp").join("mcp.json"),
        home.join(".mavis").join("mcp").join("mcp.json"),
        home.join(".mavis").join("mcp.json"),
    ] {
        if p.exists() {
            push_json_config(&mut out, ClientId::MinimaxCode, &p);
            break;
        }
    }

    // Kimi Code CLI.
    push_json_config(
        &mut out,
        ClientId::Kimi,
        &home.join(".kimi").join("mcp.json"),
    );

    // OpenCode: user first existing, project fallback.
    {
        let mut found = false;
        for file in ["opencode.jsonc", "opencode.json"] {
            let p = home.join(".config").join("opencode").join(file);
            if p.exists() {
                push_jsonc_config(&mut out, ClientId::Opencode, &p, "mcp");
                found = true;
                break;
            }
        }
        if !found && !has_name(&out, ClientId::Opencode) {
            if let Some(root) = project_root {
                for file in ["opencode.jsonc", "opencode.json"] {
                    let p = root.join(file);
                    if p.exists() {
                        push_jsonc_config(&mut out, ClientId::Opencode, &p, "mcp");
                        break;
                    }
                }
            }
        }
    }

    // Orchestrator: resolved `ao` CLI + connector list.
    if let Some(ao_cli) = env.resolve_orchestrator_cli() {
        let has = match list_orchestrator_connectors(env, &ao_cli) {
            Ok(listing) => listing
                .connectors
                .iter()
                .any(|c| c.key == MCP_KEY || c.key == LEGACY_MCP_KEY),
            Err(_) => false,
        };
        out.push(DetectedMcpClient {
            name: ClientId::Orchestrator,
            config_path: path_string(&ao_cli),
            has_trace_mcp: has,
        });
    }

    out
}

// ---------------------------------------------------------------------------
// Orchestrator (`ao connector`) helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrchestratorConnector {
    pub key: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub transport: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrchestratorListing {
    pub connectors: Vec<OrchestratorConnector>,
}

/// Run one `ao` command. Mirrors `runOrchestratorCli()` result shape.
pub fn run_ao_cli(_env: &ClientEnv, ao_cli: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(ao_cli)
        .args(args)
        .output()
        .map_err(|err| format!("Failed to run {}: {err}", ao_cli.display()))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if !stderr.is_empty() {
            Err(stderr)
        } else {
            Err(format!(
                "Orchestrator CLI failed (exit {})",
                output.status.code().unwrap_or(-1)
            ))
        }
    }
}

pub fn parse_orchestrator_connector_list(stdout: &str) -> Result<OrchestratorListing, String> {
    let value: Value = serde_json::from_str(stdout)
        .map_err(|err| format!("Could not parse Orchestrator connector list: {err}"))?;
    let raw = if let Some(arr) = value.as_array() {
        arr.clone()
    } else if let Some(arr) = value.get("connectors").and_then(Value::as_array) {
        arr.clone()
    } else {
        return Err("Unexpected connector list shape".to_string());
    };
    let mut connectors = Vec::new();
    for entry in raw {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(key) = obj.get("key").and_then(Value::as_str) else {
            continue;
        };
        let args = obj.get("args").and_then(Value::as_array).map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        });
        connectors.push(OrchestratorConnector {
            key: key.to_string(),
            name: obj.get("name").and_then(Value::as_str).map(str::to_string),
            transport: obj
                .get("transport")
                .and_then(Value::as_str)
                .map(str::to_string),
            command: obj
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_string),
            args,
            url: obj.get("url").and_then(Value::as_str).map(str::to_string),
            enabled: obj.get("enabled").and_then(Value::as_bool),
        });
    }
    Ok(OrchestratorListing { connectors })
}

pub fn list_orchestrator_connectors(
    env: &ClientEnv,
    ao_cli: &Path,
) -> Result<OrchestratorListing, String> {
    let stdout = run_ao_cli(env, ao_cli, &["connector", "list", "--json"])?;
    parse_orchestrator_connector_list(&stdout)
}

pub fn orchestrator_connector_matches(
    connector: &OrchestratorConnector,
    launcher_path: &str,
    args: &[String],
) -> bool {
    if let Some(transport) = connector.transport.as_deref() {
        if transport != "stdio" {
            return false;
        }
    }
    if connector.command.as_deref() != Some(launcher_path) {
        return false;
    }
    let current_args = connector.args.as_deref().unwrap_or(&[]);
    current_args == args
}

pub fn pinpoint_orchestrator_connector_drift(
    connector: &OrchestratorConnector,
    launcher_path: &str,
    args: &[String],
) -> String {
    if connector.command.as_deref() != Some(launcher_path) {
        return "command".to_string();
    }
    let current_args = connector.args.as_deref().unwrap_or(&[]);
    if current_args != args {
        return "args".to_string();
    }
    if let Some(transport) = connector.transport.as_deref() {
        if transport != "stdio" {
            return "fields".to_string();
        }
    }
    "fields".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &str, platform: Platform) -> ClientEnv {
        ClientEnv::new(home, "/work/project", platform)
    }

    #[test]
    fn all_21_clients_have_paths_except_manual_and_orchestrator() {
        let e = env("/Users/tester", Platform::Darwin);
        let root = Path::new("/work/project");
        for client in super::super::ALL_CLIENTS {
            let global = get_config_path(&e, client, root, McpScope::Global);
            let project = get_config_path(&e, client, root, McpScope::Project);
            match client {
                ClientId::JetbrainsAi | ClientId::Warp | ClientId::Orchestrator => {
                    assert!(global.is_none(), "{client} must have no writable path");
                    assert!(project.is_none());
                }
                _ => {
                    assert!(global.is_some(), "{client} global path missing");
                    assert!(project.is_some(), "{client} project path missing");
                }
            }
        }
    }

    #[test]
    fn always_global_clients_ignore_project_scope() {
        let e = env("/Users/tester", Platform::Darwin);
        let root = Path::new("/work/project");
        for client in super::super::ALL_CLIENTS {
            if client.is_always_global() {
                assert_eq!(
                    get_config_path(&e, client, root, McpScope::Global),
                    get_config_path(&e, client, root, McpScope::Project),
                    "{client} must stay global"
                );
            }
        }
    }

    #[test]
    fn platform_specific_paths_match_contract() {
        let root = Path::new("/work/project");
        let darwin = env("/Users/tester", Platform::Darwin);
        assert_eq!(
            get_config_path(&darwin, ClientId::ClaudeDesktop, root, McpScope::Global),
            Some(PathBuf::from(
                "/Users/tester/Library/Application Support/Claude/claude_desktop_config.json"
            ))
        );
        assert_eq!(
            get_config_path(&darwin, ClientId::Zed, root, McpScope::Global),
            Some(PathBuf::from("/Users/tester/.config/zed/settings.json"))
        );
        let win = env("C:/Users/tester", Platform::Win32)
            .with_var("APPDATA", "C:/Users/tester/AppData/Roaming");
        assert_eq!(
            get_config_path(&win, ClientId::Zed, root, McpScope::Global),
            Some(PathBuf::from(
                "C:/Users/tester/AppData/Roaming/Zed/settings.json"
            ))
        );
        assert_eq!(
            get_config_path(&win, ClientId::ClaudeDesktop, root, McpScope::Global),
            Some(PathBuf::from(
                "C:/Users/tester/AppData/Roaming/Claude/claude_desktop_config.json"
            ))
        );
        let linux = env("/home/tester", Platform::Linux).with_var("XDG_CONFIG_HOME", "/xdg");
        assert_eq!(
            get_config_path(&linux, ClientId::Zed, root, McpScope::Global),
            Some(PathBuf::from("/xdg/zed/settings.json"))
        );
    }

    #[test]
    fn amp_and_opencode_prefer_existing_jsonc() {
        let tmp = trace_testkit::TempDir::new("clients-paths");
        let home = tmp.path();
        let root = home.join("project");
        let e = ClientEnv::new(home, &root, Platform::Linux);
        // AMP defaults to .json when neither exists.
        assert_eq!(
            get_config_path(&e, ClientId::Amp, &root, McpScope::Global),
            Some(home.join(".config/amp/settings.json"))
        );
        std::fs::create_dir_all(home.join(".config/amp")).unwrap();
        std::fs::write(home.join(".config/amp/settings.jsonc"), "{}").unwrap();
        assert_eq!(
            get_config_path(&e, ClientId::Amp, &root, McpScope::Global),
            Some(home.join(".config/amp/settings.jsonc"))
        );
        // OpenCode global: existing jsonc wins; project prefers jsonc.
        std::fs::create_dir_all(home.join(".config/opencode")).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(home.join(".config/opencode/opencode.jsonc"), "{}").unwrap();
        assert_eq!(
            get_config_path(&e, ClientId::Opencode, &root, McpScope::Global),
            Some(home.join(".config/opencode/opencode.jsonc"))
        );
        std::fs::write(root.join("opencode.jsonc"), "{}").unwrap();
        assert_eq!(
            get_config_path(&e, ClientId::Opencode, &root, McpScope::Project),
            Some(root.join("opencode.jsonc"))
        );
    }

    #[test]
    fn minimax_prefers_existing_candidate() {
        let tmp = trace_testkit::TempDir::new("clients-minimax");
        let home = tmp.path();
        let e = ClientEnv::new(home, home, Platform::Linux);
        let expected = home.join(".mavis").join("mcp").join("mcp.json");
        std::fs::create_dir_all(expected.parent().unwrap()).unwrap();
        std::fs::write(&expected, "{}").unwrap();
        assert_eq!(
            get_config_path(&e, ClientId::MinimaxCode, home, McpScope::Global),
            Some(expected)
        );
    }

    #[test]
    fn codex_header_matching_handles_quotes_and_env_subtable() {
        assert!(codex_header_matches("[mcp_servers.trace]", "trace"));
        assert!(codex_header_matches("[mcp_servers.\"trace\"]", "trace"));
        assert!(codex_header_matches(
            "[mcp_servers.'trace-mcp']",
            "trace-mcp"
        ));
        assert!(codex_header_matches("[mcp_servers.trace.env]", "trace"));
        assert!(!codex_header_matches("[mcp_servers.trace-mcp]", "trace"));
        assert!(!codex_header_matches("[mcp_servers.trace_x]", "trace"));
        assert!(!codex_header_matches("# [mcp_servers.trace]", "trace"));
    }

    #[test]
    fn hermes_detect_scans_top_level_mcp_servers_block() {
        let text = "theme: dark\nmcp_servers:\n  trace:\n    command: x\n";
        assert!(hermes_detect_has_trace(text));
        let legacy = "mcp_servers:\n  trace-mcp:\n    command: x\n";
        assert!(hermes_detect_has_trace(legacy));
        let unrelated = "other:\n  trace: 1\n";
        assert!(!hermes_detect_has_trace(unrelated));
        assert!(!hermes_detect_has_trace(
            "mcp_servers:\n  other:\n    command: x\n"
        ));
    }

    #[test]
    fn detection_reports_global_and_project_clients() {
        let tmp = trace_testkit::TempDir::new("clients-detect");
        let home = tmp.path();
        let root = home.join("project");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            home.join(".claude.json"),
            r#"{"mcpServers":{"trace":{"command":"x","args":["serve"]}}}"#,
        )
        .unwrap();
        std::fs::write(root.join(".mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
        std::fs::write(
            home.join(".codex").join("config.toml"),
            "[mcp_servers.trace]\ncommand = \"x\"\n",
        )
        .unwrap_or_else(|_| {
            std::fs::create_dir_all(home.join(".codex")).unwrap();
            std::fs::write(
                home.join(".codex").join("config.toml"),
                "[mcp_servers.trace]\ncommand = \"x\"\n",
            )
            .unwrap()
        });
        let e = ClientEnv::new(home, &root, Platform::Linux);
        let detected = detect_mcp_clients(&e, Some(&root));
        assert!(detected.iter().any(|c| c.name == ClientId::ClaudeCode
            && c.config_path == path_string(&root.join(".mcp.json"))
            && !c.has_trace_mcp));
        assert!(detected.iter().any(|c| c.name == ClientId::ClaudeCode
            && c.config_path == path_string(&home.join(".claude.json"))
            && c.has_trace_mcp));
        assert!(detected
            .iter()
            .any(|c| c.name == ClientId::Codex && c.has_trace_mcp));
    }
    #[cfg(unix)]
    #[test]
    fn env_snapshot_is_lossy_for_non_unicode_entries() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let vars = vec![
            (OsString::from("HOME"), OsString::from("/tmp/h")),
            (
                OsString::from_vec(vec![0xff, b'B', b'A', b'D']),
                OsString::from_vec(vec![0xff, 0xfe]),
            ),
        ];
        let snapshot = snapshot_env_vars(vars);
        assert_eq!(snapshot.get("HOME").map(String::as_str), Some("/tmp/h"));
        assert!(snapshot.keys().any(|k| k.contains('\u{fffd}')));
    }

    #[test]
    fn detection_treats_null_trace_as_absent_and_falls_back_to_legacy() {
        let tmp = trace_testkit::TempDir::new("clients-detect-null");
        let home = tmp.path();
        let root = home.join("project");
        std::fs::create_dir_all(&root).unwrap();
        // trace is present-but-null; legacy trace-mcp is truthy -> hasTraceMcp true.
        std::fs::write(
            home.join(".claude.json"),
            r#"{"mcpServers":{"trace":null,"trace-mcp":{"command":"/old/trace","args":["serve"]}}}"#,
        )
        .unwrap();
        // trace false is non-nullish: stays selected and grades falsy even with
        // a truthy legacy key beside it.
        std::fs::write(
            home.join(".cursor").join("mcp.json"),
            r#"{"mcpServers":{"trace":false,"trace-mcp":{"command":"x","args":["serve"]}}}"#,
        )
        .unwrap_or_else(|_| {
            std::fs::create_dir_all(home.join(".cursor")).unwrap();
            std::fs::write(
                home.join(".cursor").join("mcp.json"),
                r#"{"mcpServers":{"trace":false,"trace-mcp":{"command":"x","args":["serve"]}}}"#,
            )
            .unwrap()
        });
        // AMP JSONC uses the same nullish fallback.
        std::fs::create_dir_all(home.join(".config/amp")).unwrap();
        std::fs::write(
            home.join(".config/amp/settings.jsonc"),
            r#"{"amp.mcpServers":{"trace":null,"trace-mcp":{"command":"old","args":["serve"]}}}"#,
        )
        .unwrap();
        let env = ClientEnv::new(home, &root, Platform::Linux);
        let detected = detect_mcp_clients(&env, Some(&root));
        assert!(detected.iter().any(|c| c.name == ClientId::ClaudeCode
            && c.config_path.ends_with(".claude.json")
            && c.has_trace_mcp));
        assert!(detected
            .iter()
            .any(|c| c.name == ClientId::Cursor && !c.has_trace_mcp));
        assert!(detected
            .iter()
            .any(|c| c.name == ClientId::Amp && c.has_trace_mcp));
    }
}
