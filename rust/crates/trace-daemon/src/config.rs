// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Daemon-side config reads shared by `/mcp` sessions and startup sweeps.
//!
//! Mirrors the subset of `src/global.ts` + `src/config.ts` the daemon needs:
//! - `auto_register.mode` (+ `TRACE_MCP_AUTO_REGISTER_MODE`) gating implicit
//!   registration;
//! - `project_idle_unload_minutes` → session idle TTL via `resolveSessionIdleMs`;
//! - per-session `tools.*` options resolved from global config →
//!   global `projects[root]` → local cosmiconfig file → env (`loadConfig()`
//!   + `resolveSessionPreset()` precedence).
//!
//! `auto_register.exclude` glob matching and the general ephemeral-root path
//! heuristic are documented gaps; read-mostly subprojects still route their DB
//! to `index/ephemeral` (see `docs/rust-daemon.md`).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use trace_core::normalize_abs;
use trace_mcp::{AgentBehavior, ServerOptions, Verbosity};

/// cosmiconfig search places for the `trace-mcp` module (same order as TS).
const SEARCH_PLACES: &[&str] = &[
    ".trace/.config.json",
    ".trace.json",
    ".trace-mcp/.config.json",
    ".trace-mcp.json",
    ".trace-mcp",
    ".config/trace.json",
    ".config/trace-mcp.json",
    "package.json",
];

/// `SESSION_IDLE_MIN_MS` / `SESSION_IDLE_MAX_MS` in `project-bookkeeping.ts`.
pub const SESSION_IDLE_MIN_MS: u64 = 5 * 60 * 1000;
pub const SESSION_IDLE_MAX_MS: u64 = 60 * 60 * 1000;
/// Default `project_idle_unload_minutes` in the config schema.
pub const DEFAULT_PROJECT_IDLE_UNLOAD_MINUTES: f64 = 30.0;

/// `auto_register.mode` values from `src/global.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoRegisterMode {
    Always,
    Never,
    Ask,
}

impl AutoRegisterMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::Never => "never",
            Self::Ask => "ask",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "always" => Some(Self::Always),
            "never" => Some(Self::Never),
            "ask" => Some(Self::Ask),
            _ => None,
        }
    }

    /// `never` / `ask` refuse new implicit registrations.
    pub fn disables_implicit(self) -> bool {
        matches!(self, Self::Never | Self::Ask)
    }
}

/// Path of the global config (`GLOBAL_CONFIG_PATH` in `src/global.ts`).
pub fn global_config_path(data_dir: &Path) -> PathBuf {
    normalize_abs(data_dir).join(".config.json")
}

/// Strip `//` + `/* */` comments and trailing commas (JSONC), preserving
/// string contents byte-for-byte (`stripJsonComments` in `src/global.ts`).
pub fn strip_json_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            out.push(b);
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                out.push(c);
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    out.push(bytes[i]);
                    i += 1;
                } else if c == b'"' {
                    break;
                }
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        out.push(b);
        i += 1;
    }
    let without_comments = String::from_utf8_lossy(&out).into_owned();
    strip_trailing_commas(&without_comments)
}

fn strip_trailing_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            out.push(b);
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                out.push(c);
                i += 1;
                if c == b'\\' && i < bytes.len() {
                    out.push(bytes[i]);
                    i += 1;
                } else if c == b'"' {
                    break;
                }
            }
            continue;
        }
        if b == b',' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'}' || bytes[j] == b']') {
                i += 1;
                continue;
            }
        }
        out.push(b);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_jsonc_object(text: &str) -> Option<Map<String, Value>> {
    let value: Value = serde_json::from_str(&strip_json_comments(text)).ok()?;
    match value {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Read the global config raw object (`loadGlobalConfigRaw`). Missing,
/// unreadable or malformed files read as `{}`.
pub fn read_global_config_raw(data_dir: &Path) -> Map<String, Value> {
    let path = global_config_path(data_dir);
    fs::read_to_string(&path)
        .ok()
        .and_then(|text| parse_jsonc_object(&text))
        .unwrap_or_default()
}

/// Read one cosmiconfig candidate file. `package.json` yields its `trace-mcp`
/// property object; other files must contain a JSON(C) object.
fn read_config_file(path: &Path, place: &str) -> Option<Map<String, Value>> {
    let text = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&strip_json_comments(&text)).ok()?;
    if place == "package.json" {
        return value.get("trace-mcp").and_then(Value::as_object).cloned();
    }
    match value {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Search `project_root` and its ancestors (up to the user's home directory,
/// like cosmiconfig's default `stopDir`) for a local config file.
pub fn discover_local_config(project_root: &Path) -> Map<String, Value> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|value| !value.is_empty())
        .map(|value| normalize_abs(Path::new(&value)));
    let mut dir = normalize_abs(project_root);
    loop {
        for place in SEARCH_PLACES {
            let candidate = dir.join(place);
            if candidate.is_file() {
                if let Some(config) = read_config_file(&candidate, place) {
                    return config;
                }
            }
        }
        if home.as_deref() == Some(dir.as_path()) {
            break;
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    Map::new()
}

/// Merged raw config for one project (`loadConfig`): global defaults minus
/// `projects`, overlaid with global `projects[absRoot]`, then local config.
pub fn merged_project_config(data_dir: &Path, project_root: &Path) -> Map<String, Value> {
    let mut global = read_global_config_raw(data_dir);
    let abs_root = normalize_abs(project_root).to_string_lossy().into_owned();
    let project_section = global
        .remove("projects")
        .and_then(|projects| match projects {
            Value::Object(map) => map.get(&abs_root).and_then(Value::as_object).cloned(),
            _ => None,
        })
        .unwrap_or_default();
    let local = discover_local_config(project_root);
    let mut merged = global;
    for (key, value) in project_section {
        merged.insert(key, value);
    }
    for (key, value) in local {
        if !value.is_null() {
            merged.insert(key, value);
        }
    }
    merged
}

fn string_list(tools: Option<&Map<String, Value>>, key: &str) -> Vec<String> {
    tools
        .and_then(|tools| tools.get(key))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn tools_string(merged: &Map<String, Value>, key: &str) -> Option<String> {
    merged
        .get("tools")
        .and_then(Value::as_object)
        .and_then(|tools| tools.get(key))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Resolve the per-session [`ServerOptions`] mirroring `loadConfig` +
/// `resolveSessionPreset`:
/// `?preset=` client hint > daemon `--preset` > `TRACE_MCP_PRESET` >
/// `tools.preset` > `minimal`. `?surface=full` serves the full tool surface
/// via `serve_full_surface` while the `initialize` instructions stay shaped
/// by the resolved (client/daemon/config) preset, like TS `serveFullSurface`.
pub fn resolve_session_server_options(
    data_dir: &Path,
    project_root: &Path,
    full_surface: bool,
    client_preset: Option<&str>,
    daemon_preset: Option<&str>,
) -> ServerOptions {
    let merged = merged_project_config(data_dir, project_root);
    let tools = merged.get("tools").and_then(Value::as_object);
    let env_preset = std::env::var("TRACE_MCP_PRESET")
        .ok()
        .filter(|value| !value.is_empty());
    let env_profile = std::env::var("TRACE_MCP_CLIENT_PROFILE")
        .ok()
        .filter(|value| !value.is_empty());
    let config_preset = env_preset
        .or_else(|| tools_string(&merged, "preset"))
        .unwrap_or_else(|| "minimal".to_string());
    let preset = if let Some(client) = client_preset.filter(|value| !value.is_empty()) {
        client.to_string()
    } else if let Some(daemon) = daemon_preset.filter(|value| !value.is_empty()) {
        daemon.to_string()
    } else {
        config_preset
    };
    let instructions_verbosity = tools_string(&merged, "instructions_verbosity")
        .and_then(|value| Verbosity::parse(&value))
        .unwrap_or(Verbosity::Full);
    let agent_behavior = tools_string(&merged, "agent_behavior")
        .and_then(|value| AgentBehavior::parse(&value))
        .unwrap_or(AgentBehavior::Off);
    let client_profile = env_profile.or_else(|| tools_string(&merged, "client_profile"));
    ServerOptions {
        preset: Some(preset),
        serve_full_surface: full_surface,
        instructions_verbosity,
        agent_behavior,
        client_profile,
        include: string_list(tools, "include"),
        exclude: string_list(tools, "exclude"),
        detected_frameworks: "none".to_string(),
    }
}

/// Effective `auto_register.mode`: global config, overridden by
/// `TRACE_MCP_AUTO_REGISTER_MODE` (`always|never|ask`).
pub fn auto_register_mode(data_dir: &Path) -> AutoRegisterMode {
    let global = read_global_config_raw(data_dir);
    let mut mode = global
        .get("auto_register")
        .and_then(Value::as_object)
        .and_then(|section| section.get("mode"))
        .and_then(Value::as_str)
        .and_then(AutoRegisterMode::parse)
        .unwrap_or(AutoRegisterMode::Always);
    if let Ok(env_mode) = std::env::var("TRACE_MCP_AUTO_REGISTER_MODE") {
        if let Some(parsed) = AutoRegisterMode::parse(&env_mode.trim().to_ascii_lowercase()) {
            mode = parsed;
        }
    }
    mode
}

/// Resolve the stale-session reap threshold (`resolveSessionIdleMs` in
/// `src/daemon/project-bookkeeping.ts`): half of `project_idle_unload_minutes`
/// (default 30 → 15 min), clamped to `[5 min, 1 h]`.
pub fn resolve_session_idle_ms(project_idle_unload_minutes: Option<f64>) -> u64 {
    let minutes = match project_idle_unload_minutes {
        Some(value) if value.is_finite() && value > 0.0 => {
            if value > 10_000.0 {
                value / 60_000.0
            } else {
                value
            }
        }
        _ => DEFAULT_PROJECT_IDLE_UNLOAD_MINUTES,
    };
    let half = (minutes * 60_000.0 / 2.0).round();
    let half = if half.is_finite() && half > 0.0 {
        half as u64
    } else {
        15 * 60 * 1000
    };
    half.clamp(SESSION_IDLE_MIN_MS, SESSION_IDLE_MAX_MS)
}

/// Default `session_idle_ttl` for a data directory (reads global config).
pub fn resolve_session_idle_ttl(data_dir: &Path) -> std::time::Duration {
    let global = read_global_config_raw(data_dir);
    let raw = global
        .get("project_idle_unload_minutes")
        .and_then(Value::as_f64);
    std::time::Duration::from_millis(resolve_session_idle_ms(raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_json_comments_handles_strings_and_trailing_commas() {
        let raw = r#"{
            // line comment
            "url": "http://example.com//not-a-comment",
            /* block comment */
            "list": [1, 2, ],
        }"#;
        let stripped = strip_json_comments(raw);
        assert!(stripped.contains("http://example.com//not-a-comment"));
        let parsed: Value = serde_json::from_str(&stripped).expect("valid JSONC");
        assert_eq!(parsed["list"], serde_json::json!([1, 2]));
    }

    #[test]
    fn session_idle_ms_matches_ts_formula() {
        assert_eq!(resolve_session_idle_ms(None), 15 * 60 * 1000);
        assert_eq!(resolve_session_idle_ms(Some(0.0)), 15 * 60 * 1000);
        assert_eq!(resolve_session_idle_ms(Some(10.0)), 5 * 60 * 1000);
        assert_eq!(resolve_session_idle_ms(Some(30.0)), 15 * 60 * 1000);
        assert_eq!(resolve_session_idle_ms(Some(120.0)), 60 * 60 * 1000);
        assert_eq!(
            resolve_session_idle_ms(Some(30.0 * 60_000.0)),
            15 * 60 * 1000
        );
    }

    #[test]
    fn session_idle_ttl_reads_global_config() {
        let tmp = trace_testkit::TempDir::new("daemon-idle-ttl");
        assert_eq!(
            resolve_session_idle_ttl(tmp.path()),
            std::time::Duration::from_millis(15 * 60 * 1000)
        );
        fs::write(
            global_config_path(tmp.path()),
            r#"{"project_idle_unload_minutes": 20}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_session_idle_ttl(tmp.path()),
            std::time::Duration::from_millis(10 * 60 * 1000)
        );
        fs::write(
            global_config_path(tmp.path()),
            r#"{"project_idle_unload_minutes": 10000}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_session_idle_ttl(tmp.path()),
            std::time::Duration::from_millis(60 * 60 * 1000)
        );
    }

    #[test]
    fn auto_register_mode_reads_config_and_ignores_bad_values() {
        let tmp = trace_testkit::TempDir::new("daemon-config");
        fs::write(
            global_config_path(tmp.path()),
            r#"{ "auto_register": { "mode": "ask" } }"#,
        )
        .unwrap();
        assert_eq!(auto_register_mode(tmp.path()), AutoRegisterMode::Ask);
        fs::write(global_config_path(tmp.path()), "{ not json").unwrap();
        assert_eq!(auto_register_mode(tmp.path()), AutoRegisterMode::Always);
    }

    #[test]
    fn session_options_precedence() {
        let tmp = trace_testkit::TempDir::new("daemon-session-options");
        let project = tmp.path().join("proj");
        fs::create_dir_all(&project).unwrap();
        let data_dir = tmp.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(
            data_dir.join(".config.json"),
            r#"{
                "tools": {"preset": "standard", "instructions_verbosity": "minimal", "exclude": ["global_tool"]},
                "projects": {"__ROOT__": {"tools": {"preset": "review", "include": ["only_this"]}}}
            }"#
            .replace("__ROOT__", &project.to_string_lossy()),
        )
        .unwrap();
        let options = resolve_session_server_options(&data_dir, &project, false, None, None);
        assert_eq!(options.preset.as_deref(), Some("review"));
        assert_eq!(options.include, vec!["only_this".to_string()]);
        // Shallow top-level merge: project tools section replaces global tools.
        assert!(options.exclude.is_empty());
        assert_eq!(options.instructions_verbosity, Verbosity::Full);

        let client = resolve_session_server_options(&data_dir, &project, false, Some("dev"), None);
        assert_eq!(client.preset.as_deref(), Some("dev"));
        assert!(!client.serve_full_surface);
        // `?surface=full` keeps the client preset for instructions and only
        // flips the serving surface flag (TS `serveFullSurface`).
        let full = resolve_session_server_options(&data_dir, &project, true, Some("dev"), None);
        assert_eq!(full.preset.as_deref(), Some("dev"));
        assert!(full.serve_full_surface);
        let full_no_client = resolve_session_server_options(&data_dir, &project, true, None, None);
        assert_eq!(full_no_client.preset.as_deref(), Some("review"));
        assert!(full_no_client.serve_full_surface);

        // Local config overrides global project section.
        fs::write(
            project.join(".trace-mcp.json"),
            r#"{"tools": {"preset": "security", "instructions_verbosity": "none", "agent_behavior": "strict", "client_profile": "codex"}}"#,
        )
        .unwrap();
        let local = resolve_session_server_options(&data_dir, &project, false, None, None);
        assert_eq!(local.preset.as_deref(), Some("security"));
        assert_eq!(local.instructions_verbosity, Verbosity::None);
        assert_eq!(local.agent_behavior, AgentBehavior::Strict);
        assert_eq!(local.client_profile.as_deref(), Some("codex"));
    }
}
