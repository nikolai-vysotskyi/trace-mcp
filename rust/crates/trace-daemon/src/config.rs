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

use trace_config::paths::{
    canonical_compare_path, is_global_config_candidate, local_config_home,
    paths_global_config_documents, resolve_user_home, Paths as ConfigPaths,
};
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
/// Default eager-load cap / steady-state resident ceiling for the Rust daemon.
/// Four resident projects keeps the marginal index cache bounded (~4 × 100 MB)
/// while still warming the projects a user is most likely to open; override
/// with `daemon_eager_load_projects` or `TRACE_MCP_EAGER_LOAD_PROJECTS`
/// (0 = unlimited).
pub const DEFAULT_EAGER_LOAD_PROJECTS: usize = 4;
/// Schema ceiling for `daemon_eager_load_projects` (TS `max(1000)`).
pub const MAX_EAGER_LOAD_PROJECTS: usize = 1000;
/// Schema ceiling for `project_idle_unload_minutes` (TS `max(1440)`).
pub const MAX_PROJECT_IDLE_UNLOAD_MINUTES: f64 = 1440.0;
/// Environment overrides read by the Rust daemon for the two residency knobs.
pub const EAGER_LOAD_PROJECTS_ENV: &str = "TRACE_MCP_EAGER_LOAD_PROJECTS";
pub const PROJECT_IDLE_UNLOAD_MINUTES_ENV: &str = "TRACE_MCP_PROJECT_IDLE_UNLOAD_MINUTES";
/// Env override for `prune_missing_projects` (`1`/`true`/`on` vs `0`/`false`/`off`).
pub const PRUNE_MISSING_PROJECTS_ENV: &str = "TRACE_MCP_PRUNE_MISSING_PROJECTS";
/// Default for `prune_missing_projects` (TS schema default `true`).
pub const DEFAULT_PRUNE_MISSING_PROJECTS: bool = true;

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

/// Search `project_root` and its ancestors for a local config file. Stops
/// before the user's home directory (cosmiconfig's default `stopDir`) and
/// skips global config documents, so `~/.trace/.config.json` and
/// `~/.trace.json` are never mistaken for a project-local override.
pub fn discover_local_config(project_root: &Path) -> Map<String, Value> {
    let data_dir = trace_core::data_dir();
    let user_home = resolve_user_home();
    let state_paths = ConfigPaths::with_home_and_user_home(data_dir, user_home);
    let home = local_config_home(&state_paths);
    let globals = paths_global_config_documents(&state_paths);
    discover_local_config_in(project_root, &home, &globals)
}

fn discover_local_config_in(
    project_root: &Path,
    home: &Path,
    global_configs: &[PathBuf],
) -> Map<String, Value> {
    let mut dir = canonical_compare_path(project_root);
    loop {
        if dir == home {
            break;
        }
        for place in SEARCH_PLACES {
            let candidate = dir.join(place);
            if candidate.is_file() && !is_global_config_candidate(&candidate, global_configs) {
                if let Some(config) = read_config_file(&candidate, place) {
                    return config;
                }
            }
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
    merged_project_config_with_home(data_dir, &resolve_user_home(), project_root)
}

/// [`merged_project_config`] with an explicit user home for the local-config
/// stop boundary (the daemon passes its configured `home_dir`).
pub fn merged_project_config_with_home(
    data_dir: &Path,
    user_home: &Path,
    project_root: &Path,
) -> Map<String, Value> {
    let mut global = read_global_config_raw(data_dir);
    let abs_root = normalize_abs(project_root).to_string_lossy().into_owned();
    let project_section = global
        .remove("projects")
        .and_then(|projects| match projects {
            Value::Object(map) => map.get(&abs_root).and_then(Value::as_object).cloned(),
            _ => None,
        })
        .unwrap_or_default();
    let state_paths =
        ConfigPaths::with_home_and_user_home(data_dir.to_path_buf(), user_home.to_path_buf());
    let home = local_config_home(&state_paths);
    let globals = paths_global_config_documents(&state_paths);
    let local = discover_local_config_in(project_root, &home, &globals);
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
    resolve_session_server_options_with_home(
        data_dir,
        &resolve_user_home(),
        project_root,
        full_surface,
        client_preset,
        daemon_preset,
    )
}

/// [`resolve_session_server_options`] with an explicit user home (the daemon
/// passes its configured `home_dir`).
pub fn resolve_session_server_options_with_home(
    data_dir: &Path,
    user_home: &Path,
    project_root: &Path,
    full_surface: bool,
    client_preset: Option<&str>,
    daemon_preset: Option<&str>,
) -> ServerOptions {
    let merged = merged_project_config_with_home(data_dir, user_home, project_root);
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

/// Resolve `daemon_eager_load_projects` (0 = unlimited): global config, then
/// `TRACE_MCP_EAGER_LOAD_PROJECTS`, default [`DEFAULT_EAGER_LOAD_PROJECTS`].
/// Out-of-range or non-integer values are ignored.
pub fn resolve_eager_load_projects_with(
    data_dir: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> usize {
    let parse_usize = |raw: &str| -> Option<usize> {
        let value = raw.trim().parse::<usize>().ok()?;
        (value <= MAX_EAGER_LOAD_PROJECTS).then_some(value)
    };
    let env_value = env(EAGER_LOAD_PROJECTS_ENV).and_then(|raw| parse_usize(&raw));
    if let Some(value) = env_value {
        return value;
    }
    let global = read_global_config_raw(data_dir);
    let config_value = global
        .get("daemon_eager_load_projects")
        .and_then(Value::as_f64)
        .and_then(|value| {
            if value.is_finite()
                && value >= 0.0
                && value.fract() == 0.0
                && value <= MAX_EAGER_LOAD_PROJECTS as f64
            {
                Some(value as usize)
            } else {
                None
            }
        });
    config_value.unwrap_or(DEFAULT_EAGER_LOAD_PROJECTS)
}

pub fn resolve_eager_load_projects(data_dir: &Path) -> usize {
    resolve_eager_load_projects_with(data_dir, |key| std::env::var(key).ok())
}

fn parse_idle_unload_minutes_number(value: f64) -> Option<u64> {
    if value.is_finite() && (0.0..=MAX_PROJECT_IDLE_UNLOAD_MINUTES).contains(&value) {
        Some(value.round() as u64)
    } else {
        None
    }
}

/// Resolve `project_idle_unload_minutes` (0 = TTL rule disabled): global
/// config, then `TRACE_MCP_PROJECT_IDLE_UNLOAD_MINUTES`, default 30 minutes.
pub fn resolve_project_idle_unload_minutes_with(
    data_dir: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> u64 {
    let env_value = env(PROJECT_IDLE_UNLOAD_MINUTES_ENV)
        .and_then(|raw| raw.trim().parse::<f64>().ok())
        .and_then(parse_idle_unload_minutes_number);
    if let Some(value) = env_value {
        return value;
    }
    let global = read_global_config_raw(data_dir);
    let config_value = global
        .get("project_idle_unload_minutes")
        .and_then(Value::as_f64)
        .and_then(parse_idle_unload_minutes_number);
    config_value.unwrap_or(DEFAULT_PROJECT_IDLE_UNLOAD_MINUTES as u64)
}

pub fn resolve_project_idle_unload_minutes(data_dir: &Path) -> u64 {
    resolve_project_idle_unload_minutes_with(data_dir, |key| std::env::var(key).ok())
}

fn parse_bool_setting(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

/// Resolve `prune_missing_projects` (default true): env override first, then
/// the global config boolean. Invalid values keep the default.
pub fn resolve_prune_missing_projects_with(
    data_dir: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> bool {
    if let Some(value) = env(PRUNE_MISSING_PROJECTS_ENV).and_then(|raw| parse_bool_setting(&raw)) {
        return value;
    }
    let global = read_global_config_raw(data_dir);
    global
        .get("prune_missing_projects")
        .and_then(Value::as_bool)
        .unwrap_or(DEFAULT_PRUNE_MISSING_PROJECTS)
}

pub fn resolve_prune_missing_projects(data_dir: &Path) -> bool {
    resolve_prune_missing_projects_with(data_dir, |key| std::env::var(key).ok())
}

/// Default `session_idle_ttl` for a data directory, derived from the same
/// validated effective `project_idle_unload_minutes` the sweep uses (global
/// config, then env override, default 30).
pub fn resolve_session_idle_ttl_with(
    data_dir: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> std::time::Duration {
    let minutes = resolve_project_idle_unload_minutes_with(data_dir, env);
    std::time::Duration::from_millis(resolve_session_idle_ms(Some(minutes as f64)))
}

pub fn resolve_session_idle_ttl(data_dir: &Path) -> std::time::Duration {
    resolve_session_idle_ttl_with(data_dir, |key| std::env::var(key).ok())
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
        // 120 min → half = 60 min (clamped at the 1 h ceiling).
        fs::write(
            global_config_path(tmp.path()),
            r#"{"project_idle_unload_minutes": 120}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_session_idle_ttl(tmp.path()),
            std::time::Duration::from_millis(60 * 60 * 1000)
        );
        // Out-of-schema (>1440) is rejected like the sweep does, so the TTL
        // falls back to the 30-min default rather than a clamped raw value.
        fs::write(
            global_config_path(tmp.path()),
            r#"{"project_idle_unload_minutes": 10000}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_session_idle_ttl(tmp.path()),
            std::time::Duration::from_millis(15 * 60 * 1000)
        );
    }

    #[test]
    fn eager_load_projects_defaults_to_four_and_reads_config_and_env() {
        let tmp = trace_testkit::TempDir::new("daemon-eager-load");
        let empty = |_key: &str| None;
        assert_eq!(
            resolve_eager_load_projects_with(tmp.path(), empty),
            DEFAULT_EAGER_LOAD_PROJECTS
        );
        assert_eq!(DEFAULT_EAGER_LOAD_PROJECTS, 4);

        fs::write(
            global_config_path(tmp.path()),
            r#"{"daemon_eager_load_projects": 2}"#,
        )
        .unwrap();
        assert_eq!(resolve_eager_load_projects_with(tmp.path(), empty), 2);

        let env = |key: &str| (key == EAGER_LOAD_PROJECTS_ENV).then(|| "1".to_string());
        assert_eq!(resolve_eager_load_projects_with(tmp.path(), env), 1);

        // 0 means unlimited and is preserved; out-of-range values are ignored.
        fs::write(
            global_config_path(tmp.path()),
            r#"{"daemon_eager_load_projects": 0}"#,
        )
        .unwrap();
        assert_eq!(resolve_eager_load_projects_with(tmp.path(), empty), 0);
        fs::write(
            global_config_path(tmp.path()),
            r#"{"daemon_eager_load_projects": -3}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_eager_load_projects_with(tmp.path(), empty),
            DEFAULT_EAGER_LOAD_PROJECTS
        );
        fs::write(
            global_config_path(tmp.path()),
            r#"{"daemon_eager_load_projects": 5000}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_eager_load_projects_with(tmp.path(), empty),
            DEFAULT_EAGER_LOAD_PROJECTS
        );
        let bad_env = |key: &str| (key == EAGER_LOAD_PROJECTS_ENV).then(|| "nope".to_string());
        assert_eq!(
            resolve_eager_load_projects_with(tmp.path(), bad_env),
            DEFAULT_EAGER_LOAD_PROJECTS
        );
    }

    #[test]
    fn project_idle_unload_minutes_defaults_to_thirty_and_reads_config_and_env() {
        let tmp = trace_testkit::TempDir::new("daemon-idle-unload");
        let empty = |_key: &str| None;
        assert_eq!(
            resolve_project_idle_unload_minutes_with(tmp.path(), empty),
            30
        );

        fs::write(
            global_config_path(tmp.path()),
            r#"{"project_idle_unload_minutes": 15}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_project_idle_unload_minutes_with(tmp.path(), empty),
            15
        );

        let env = |key: &str| (key == PROJECT_IDLE_UNLOAD_MINUTES_ENV).then(|| "20".to_string());
        assert_eq!(
            resolve_project_idle_unload_minutes_with(tmp.path(), env),
            20
        );
        assert_eq!(
            resolve_session_idle_ttl_with(tmp.path(), env),
            std::time::Duration::from_secs(10 * 60)
        );

        // 0 disables the TTL rule; >1440 is out of schema range and ignored.
        let zero_env =
            |key: &str| (key == PROJECT_IDLE_UNLOAD_MINUTES_ENV).then(|| "0".to_string());
        assert_eq!(
            resolve_project_idle_unload_minutes_with(tmp.path(), zero_env),
            0
        );
        fs::write(
            global_config_path(tmp.path()),
            r#"{"project_idle_unload_minutes": 9999}"#,
        )
        .unwrap();
        assert_eq!(
            resolve_project_idle_unload_minutes_with(tmp.path(), empty),
            30
        );
    }

    #[test]
    fn prune_missing_projects_defaults_true_and_reads_config_and_env() {
        let tmp = trace_testkit::TempDir::new("daemon-prune-missing");
        let empty = |_key: &str| None;
        assert!(resolve_prune_missing_projects_with(tmp.path(), empty));

        fs::write(
            global_config_path(tmp.path()),
            r#"{"prune_missing_projects": false}"#,
        )
        .unwrap();
        assert!(!resolve_prune_missing_projects_with(tmp.path(), empty));

        let env_off = |key: &str| (key == PRUNE_MISSING_PROJECTS_ENV).then(|| "0".to_string());
        assert!(!resolve_prune_missing_projects_with(tmp.path(), env_off));
        fs::write(
            global_config_path(tmp.path()),
            r#"{"prune_missing_projects": true}"#,
        )
        .unwrap();
        assert!(!resolve_prune_missing_projects_with(tmp.path(), env_off));
        assert!(resolve_prune_missing_projects_with(tmp.path(), empty));
        let env_on = |key: &str| (key == PRUNE_MISSING_PROJECTS_ENV).then(|| "true".to_string());
        fs::write(
            global_config_path(tmp.path()),
            r#"{"prune_missing_projects": false}"#,
        )
        .unwrap();
        assert!(resolve_prune_missing_projects_with(tmp.path(), env_on));

        // Non-boolean config and unrecognized env fall back to the default.
        fs::write(
            global_config_path(tmp.path()),
            r#"{"prune_missing_projects": "nope"}"#,
        )
        .unwrap();
        let bad_env = |key: &str| (key == PRUNE_MISSING_PROJECTS_ENV).then(|| "maybe".to_string());
        assert!(resolve_prune_missing_projects_with(tmp.path(), bad_env));
    }

    #[test]
    fn session_idle_ttl_uses_validated_idle_unload_minutes() {
        let tmp = trace_testkit::TempDir::new("daemon-idle-ttl-validation");
        fs::write(
            global_config_path(tmp.path()),
            r#"{"project_idle_unload_minutes": 20}"#,
        )
        .unwrap();
        // Out-of-range env is ignored by BOTH resolvers: the sweep uses the
        // config value (20 min) and the session TTL derives from the same 20
        // (10 min), not from a clamped 2000-minute override (60 min).
        let huge = |key: &str| (key == PROJECT_IDLE_UNLOAD_MINUTES_ENV).then(|| "2000".to_string());
        assert_eq!(
            resolve_project_idle_unload_minutes_with(tmp.path(), huge),
            20
        );
        assert_eq!(
            resolve_session_idle_ttl_with(tmp.path(), huge),
            std::time::Duration::from_secs(10 * 60)
        );
        for bad in ["-5", "NaN", "inf", "not-a-number"] {
            let env = |key: &str| (key == PROJECT_IDLE_UNLOAD_MINUTES_ENV).then(|| bad.to_string());
            assert_eq!(
                resolve_project_idle_unload_minutes_with(tmp.path(), env),
                20
            );
            assert_eq!(
                resolve_session_idle_ttl_with(tmp.path(), env),
                std::time::Duration::from_secs(10 * 60),
                "bad env {bad} must not diverge from the sweep value"
            );
        }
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

    #[test]
    fn home_global_config_is_not_merged_as_local_override() {
        let tmp = trace_testkit::TempDir::new("daemon-home-global-local");
        let home = tmp.path().join("home");
        let data_dir = home.join(".trace");
        let project = home.join("workspace").join("project");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&project).unwrap();
        let abs = normalize_abs(&project).to_string_lossy().into_owned();
        fs::write(
            global_config_path(&data_dir),
            serde_json::json!({
                "security": {},
                "projects": { abs: { "security": { "max_files": 40_000 } } }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(home.join(".trace.json"), r#"{"security":{"max_files":7}}"#).unwrap();

        let merged = merged_project_config_with_home(&data_dir, &home, &project);
        assert_eq!(merged["security"]["max_files"], 40_000);
        let state_paths = ConfigPaths::with_home_and_user_home(data_dir.clone(), home.clone());
        let home_dir = local_config_home(&state_paths);
        let globals = paths_global_config_documents(&state_paths);
        assert!(discover_local_config_in(&project, &home_dir, &globals).is_empty());

        fs::write(
            project.join(".trace.json"),
            r#"{"security":{"max_files":500}}"#,
        )
        .unwrap();
        let local = merged_project_config_with_home(&data_dir, &home, &project);
        assert_eq!(local["security"]["max_files"], 500);
    }
}
