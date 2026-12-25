// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Project config discovery, merge, validation and env overrides mirroring
//! `src/config.ts`, `src/config-jsonc.ts` and `src/global.ts` helpers.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use super::jsonc::{
    self, insert_nested_prop_if_missing, insert_root_prop_if_missing, set_project_section,
};
use super::lock::acquire_named_lock;
use super::paths::{
    atomic_write_string, canonical_compare_path, ensure_global_dirs, is_global_config_candidate,
    local_config_home, paths_global_config_documents, read_to_string_if_exists, Paths,
};

pub const DEFAULT_MAX_FILE_SIZE_BYTES: u64 = 1_048_576;
/// Advisory default file-count threshold for one root. A root above this but
/// under `HARD_MAX_FILES` indexes with a warning instead of being quarantined.
/// Overridable with `security.max_files` (0 disables that check).
pub const DEFAULT_MAX_FILES: usize = 100_000;
/// Advisory default total-byte threshold for one root (8 GiB). Mirrors
/// `DEFAULT_MAX_TOTAL_BYTES` in `src/shared/limits.ts`.
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Hard ceiling applied when `security.max_files` is not configured.
pub const HARD_MAX_FILES: usize = 1_000_000;
/// Hard ceiling applied when `security.max_total_bytes` is not configured.
pub const HARD_MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024 * 1024;
pub const DEFAULT_IDLE_TIMEOUT_MINUTES: i64 = 30;

/// Next rung for the per-project "Raise limit and index" action (×10 files,
/// floored at `DEFAULT_MAX_FILES`; `0` disables the check once past the cap).
pub fn raised_file_limit(current: usize) -> usize {
    if current == 0 {
        return DEFAULT_MAX_FILES;
    }
    if current > 100_000_000 {
        return 0;
    }
    current.saturating_mul(10).max(DEFAULT_MAX_FILES)
}

/// Byte counterpart of [`raised_file_limit`] (×8, floored at 8 GiB).
pub fn raised_byte_limit(current: u64) -> u64 {
    if current == 0 {
        return DEFAULT_MAX_TOTAL_BYTES;
    }
    if current > 1024 * 1024 * 1024 * 1024 {
        return 0;
    }
    current.saturating_mul(8).max(DEFAULT_MAX_TOTAL_BYTES)
}

/// Cosmiconfig search places for the `trace-mcp` module (in order).
pub const SEARCH_PLACES: &[&str] = &[
    ".trace/.config.json",
    ".trace.json",
    ".trace-mcp/.config.json",
    ".trace-mcp.json",
    ".trace-mcp",
    ".config/trace.json",
    ".config/trace-mcp.json",
    "package.json",
];

const ESSENTIAL_EXCLUDES: &[&str] = &[
    "**/vendor/**",
    "**/node_modules/**",
    "**/.git/**",
    "**/.output/**",
    "**/Cache_Data/**",
    "**/Code Cache/**",
    "**/GPUCache/**",
    "**/GPUPersistentCache/**",
    "**/DawnGraphiteCache/**",
    "**/DawnWebGPUCache/**",
    "**/GraphiteDawnCache/**",
    "**/ShaderCache/**",
    "**/GrShaderCache/**",
    "**/Service Worker/CacheStorage/**",
    "**/Service Worker/ScriptCache/**",
    "**/cache2/**",
    "**/startupCache/**",
    "**/jumpListCache/**",
    "**/WebKitCache/**",
];

const DEEP_EXCLUDE_DIRS: &[&str] = &[
    "vendor",
    "node_modules",
    ".git",
    "dist",
    "build",
    "out",
    "storage",
    "bootstrap/cache",
    ".nuxt",
    ".output",
    ".next",
    ".zig-cache",
    "Cache_Data",
    "Code Cache",
    "GPUCache",
    "GPUPersistentCache",
    "DawnGraphiteCache",
    "DawnWebGPUCache",
    "GraphiteDawnCache",
    "ShaderCache",
    "GrShaderCache",
    "cache2",
    "startupCache",
    "jumpListCache",
    "WebKitCache",
];

/// Resolved project configuration (merged + validated + normalized).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Config {
    pub root: Option<String>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// Declared multi-root children (absolute or root-relative paths).
    pub children: Vec<String>,
    pub follow_symlinks: bool,
    pub ignore_directories: Vec<String>,
    pub ignore_patterns: Vec<String>,
    pub ignore_gitignore: bool,
    pub auto_register_mode: String,
    pub auto_register_exclude: Vec<String>,
    /// Effective hard file cap (0 disables the check). Defaults to
    /// `HARD_MAX_FILES`; an explicit `security.max_files` overrides it.
    pub security_max_files: usize,
    /// Effective hard total-byte cap (0 disables the check). Defaults to
    /// `HARD_MAX_TOTAL_BYTES`.
    pub security_max_total_bytes: u64,
    /// True when `security.max_files` came from config (soft default off).
    pub security_max_files_configured: bool,
    /// True when `security.max_total_bytes` came from config.
    pub security_max_total_bytes_configured: bool,
    pub security_max_file_size_bytes: u64,
    pub idle_timeout_minutes: i64,
    pub tools_preset: Option<String>,
    pub client_profile: Option<String>,
    pub watch_enabled: bool,
    pub watch_debounce_ms: i64,
    pub raw: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            root: None,
            include: Vec::new(),
            exclude: ESSENTIAL_EXCLUDES.iter().map(|s| s.to_string()).collect(),
            children: Vec::new(),
            follow_symlinks: false,
            ignore_directories: Vec::new(),
            ignore_patterns: Vec::new(),
            ignore_gitignore: true,
            auto_register_mode: "always".to_string(),
            auto_register_exclude: Vec::new(),
            security_max_files: HARD_MAX_FILES,
            security_max_total_bytes: HARD_MAX_TOTAL_BYTES,
            security_max_files_configured: false,
            security_max_total_bytes_configured: false,
            security_max_file_size_bytes: DEFAULT_MAX_FILE_SIZE_BYTES,
            idle_timeout_minutes: DEFAULT_IDLE_TIMEOUT_MINUTES,
            tools_preset: None,
            client_profile: None,
            watch_enabled: true,
            watch_debounce_ms: 2000,
            raw: Map::new(),
        }
    }
}

impl Config {
    /// Advisory file-count warning threshold (0 = no warning because
    /// `security.max_files` was set explicitly).
    pub fn advisory_max_files(&self) -> usize {
        if self.security_max_files_configured {
            0
        } else {
            DEFAULT_MAX_FILES
        }
    }

    /// Advisory total-byte warning threshold (0 = explicit override).
    pub fn advisory_max_total_bytes(&self) -> u64 {
        if self.security_max_total_bytes_configured {
            0
        } else {
            DEFAULT_MAX_TOTAL_BYTES
        }
    }

    /// Directory names derived from `ignore.directories` + simple exclude
    /// patterns, appended to the walker's built-in ignored dirs.
    pub fn ignored_directory_names(&self) -> Vec<String> {
        let mut out = BTreeSet::new();
        for d in &self.ignore_directories {
            let t = d.trim().trim_matches('/');
            if !t.is_empty() && !t.contains('*') && !t.contains('?') && !t.contains('/') {
                out.insert(t.to_string());
            }
        }
        for pattern in &self.exclude {
            let p = pattern.trim();
            let stripped = p
                .strip_prefix("**/")
                .or_else(|| p.strip_prefix("*/"))
                .unwrap_or(p);
            let stripped = stripped.strip_suffix("/**").unwrap_or(stripped);
            let stripped = stripped.strip_suffix("/*").unwrap_or(stripped);
            let last_segment = stripped.rsplit('/').next().unwrap_or(stripped);
            if !last_segment.is_empty()
                && !last_segment.contains('*')
                && !last_segment.contains('?')
                && last_segment != "."
            {
                out.insert(last_segment.to_string());
            }
        }
        out.into_iter().collect()
    }
}

/// Read the raw global config (`.config.json`) as an object. Any IO/parse
/// error behaves like the TS `loadGlobalConfigRaw` catch → `{}`.
pub fn load_global_config_raw(paths: &Paths) -> Map<String, Value> {
    let Some(text) = read_to_string_if_exists(&paths.global_config_path) else {
        return Map::new();
    };
    match jsonc::parse_value(&text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn load_place_value(path: &Path) -> Result<Option<Map<String, Value>>, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(_) => return Ok(None),
    };
    let value = jsonc::parse_value(&text)?;
    match value {
        Value::Object(map) => Ok(Some(map)),
        _ => Err("config root must be an object".to_string()),
    }
}

/// Walk up from `search_from` looking for a local config document, in the
/// exact cosmiconfig `searchPlaces` order. `package.json` requires a
/// `"trace-mcp"` property to count.
///
/// The walk stops before the user's home directory (cosmiconfig's default
/// `stopDir = os.homedir()`) and skips global config documents explicitly, so
/// `~/.trace/.config.json` / `~/.trace.json` are never mistaken for a
/// project-local override when a project lives under `$HOME`.
pub fn discover_local_config(search_from: &Path) -> Result<Map<String, Value>, String> {
    let default_paths = Paths::with_home(trace_core::data_dir());
    let home = local_config_home(&default_paths);
    let globals = paths_global_config_documents(&default_paths);
    discover_local_config_in(search_from, &home, &globals)
}

fn discover_local_config_in(
    search_from: &Path,
    home: &Path,
    global_configs: &[PathBuf],
) -> Result<Map<String, Value>, String> {
    let mut dir = canonical_compare_path(search_from);
    loop {
        if dir == home {
            return Ok(Map::new());
        }
        for place in SEARCH_PLACES {
            let candidate = dir.join(place);
            if !candidate.is_file() {
                continue;
            }
            if is_global_config_candidate(&candidate, global_configs) {
                continue;
            }
            if *place == "package.json" {
                let text = fs::read_to_string(&candidate).map_err(|e| e.to_string())?;
                let value = jsonc::parse_value(&text)?;
                let Some(obj) = value.as_object() else {
                    continue;
                };
                match obj.get("trace-mcp") {
                    Some(Value::Object(map)) => return Ok(map.clone()),
                    Some(_) => return Err("package.json trace-mcp must be an object".to_string()),
                    None => continue,
                }
            }
            if let Some(map) = load_place_value(&candidate)? {
                return Ok(map);
            }
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => return Ok(Map::new()),
        }
    }
}

fn err_type(path: &str, expected: &str, actual: &Value) -> String {
    format!(
        "{path}: Expected {expected}, received {}",
        match actual {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Array(_) => "array",
            Value::Object(_) => "object",
        }
    )
}

fn validate_string_array(map: &Map<String, Value>, key: &str, errors: &mut Vec<String>) {
    if let Some(v) = map.get(key) {
        match v {
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    if !item.is_string() {
                        errors.push(err_type(&format!("{key}.{i}"), "string", item));
                    }
                }
            }
            other => errors.push(err_type(key, "array", other)),
        }
    }
}

fn validate_bool(map: &Map<String, Value>, key: &str, errors: &mut Vec<String>) {
    if let Some(v) = map.get(key) {
        if !v.is_boolean() {
            errors.push(err_type(key, "boolean", v));
        }
    }
}

fn validate_string(map: &Map<String, Value>, key: &str, errors: &mut Vec<String>) {
    if let Some(v) = map.get(key) {
        if !v.is_string() {
            errors.push(err_type(key, "string", v));
        }
    }
}

fn validate_one_of(
    map: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    errors: &mut Vec<String>,
) {
    if let Some(v) = map.get(key) {
        match v.as_str() {
            Some(s) if allowed.contains(&s) => {}
            Some(s) => errors.push(format!(
                "{key}: Invalid enum value. Expected {}, received '{}'",
                allowed.join(" | "),
                s
            )),
            None => errors.push(err_type(key, "string", v)),
        }
    }
}

fn validate_object(
    map: &Map<String, Value>,
    key: &str,
    errors: &mut Vec<String>,
) -> Option<Map<String, Value>> {
    match map.get(key) {
        None => None,
        Some(Value::Object(obj)) => Some(obj.clone()),
        Some(other) => {
            errors.push(err_type(key, "object", other));
            None
        }
    }
}

fn validate_raw_config(map: &Map<String, Value>) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    validate_string(map, "root", &mut errors);
    for key in ["include", "exclude", "plugins", "children"] {
        validate_string_array(map, key, &mut errors);
    }
    validate_bool(map, "follow_symlinks", &mut errors);

    if let Some(db) = validate_object(map, "db", &mut errors) {
        validate_string(&db, "path", &mut errors);
    }

    if let Some(ignore) = validate_object(map, "ignore", &mut errors) {
        validate_string_array(&ignore, "directories", &mut errors);
        validate_string_array(&ignore, "patterns", &mut errors);
        validate_bool(&ignore, "gitignore", &mut errors);
    }

    if let Some(auto) = validate_object(map, "auto_register", &mut errors) {
        validate_one_of(&auto, "mode", &["always", "never", "ask"], &mut errors);
        validate_string_array(&auto, "exclude", &mut errors);
    }

    if let Some(security) = validate_object(map, "security", &mut errors) {
        validate_string_array(&security, "secret_patterns", &mut errors);
        if let Some(v) = security.get("max_file_size_bytes") {
            if !v.is_number() {
                errors.push(err_type("security.max_file_size_bytes", "number", v));
            }
        }
        for key in ["max_files", "max_total_bytes"] {
            if let Some(v) = security.get(key) {
                if !v.is_number() {
                    errors.push(err_type(&format!("security.{key}"), "number", v));
                } else if v.as_f64().is_some_and(|n| n < 0.0) {
                    errors.push(format!(
                        "security.{key}: Number must be greater than or equal to 0"
                    ));
                }
            }
        }
    }

    if let Some(tools) = validate_object(map, "tools", &mut errors) {
        validate_string(&tools, "preset", &mut errors);
        validate_string_array(&tools, "include", &mut errors);
        validate_string_array(&tools, "exclude", &mut errors);
        validate_one_of(
            &tools,
            "description_verbosity",
            &["full", "minimal", "none"],
            &mut errors,
        );
        validate_one_of(
            &tools,
            "instructions_verbosity",
            &["full", "minimal", "none"],
            &mut errors,
        );
        validate_one_of(
            &tools,
            "client_profile",
            &[
                "auto",
                "off",
                "claude-code",
                "codex",
                "cursor",
                "vscode",
                "generic",
            ],
            &mut errors,
        );
        validate_one_of(
            &tools,
            "agent_behavior",
            &["strict", "minimal", "off"],
            &mut errors,
        );
        validate_one_of(
            &tools,
            "default_format",
            &["json", "compact", "auto"],
            &mut errors,
        );
        validate_one_of(
            &tools,
            "default_detail_level",
            &["minimal", "default", "full"],
            &mut errors,
        );
        validate_bool(&tools, "compact_schemas", &mut errors);
    }

    if let Some(watch) = validate_object(map, "watch", &mut errors) {
        validate_bool(&watch, "enabled", &mut errors);
        if let Some(v) = watch.get("debounceMs") {
            if !v.is_number() {
                errors.push(err_type("watch.debounceMs", "number", v));
            } else if let Some(n) = v.as_i64() {
                if !(500..=30_000).contains(&n) {
                    errors.push(format!(
                        "watch.debounceMs: Number must be between 500 and 30000, received {n}"
                    ));
                }
            }
        }
    }

    if let Some(v) = map.get("idle_timeout_minutes") {
        if !v.is_number() {
            errors.push(err_type("idle_timeout_minutes", "number", v));
        }
    }
    if let Some(logging) = validate_object(map, "logging", &mut errors) {
        validate_bool(&logging, "file", &mut errors);
        validate_string(&logging, "path", &mut errors);
        validate_one_of(
            &logging,
            "level",
            &["trace", "debug", "info", "warn", "error", "fatal"],
            &mut errors,
        );
    }

    for section in [
        "ai",
        "predictive",
        "intent",
        "runtime",
        "lsp",
        "scip",
        "topology",
        "indexer",
        "pipeline",
        "vault",
        "decisions",
        "memory",
        "quality_gates",
        "telemetry",
        "git",
        "worktree_index",
        "hermes",
        "frameworks",
    ] {
        if let Some(v) = map.get(section) {
            if !v.is_object() {
                errors.push(err_type(section, "object", v));
            }
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn get_string_array(map: &Map<String, Value>, key: &str) -> Vec<String> {
    map.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Normalize `exclude` patterns: rewrite `dir` / `dir/**` for deep exclude
/// directories to `**/dir/**` and append any missing essential excludes.
pub fn normalize_excludes(exclude: &mut Vec<String>) {
    for pattern in exclude.iter_mut() {
        let p = pattern.as_str();
        for dir in DEEP_EXCLUDE_DIRS {
            if p == *dir || p == format!("{dir}/**") {
                *pattern = format!("**/{dir}/**");
                break;
            }
        }
    }
    for essential in ESSENTIAL_EXCLUDES {
        if !exclude.iter().any(|e| e == essential) {
            exclude.push((*essential).to_string());
        }
    }
}

/// Merge precedence: global defaults → global `projects[abs]` → local
/// cosmiconfig file → env (`TRACE_MCP_PRESET`, `TRACE_MCP_CLIENT_PROFILE`),
/// then validate and normalize.
pub fn load_config(paths: &Paths, search_from: Option<&Path>) -> Result<Config, String> {
    let global_raw = load_global_config_raw(paths);

    let mut merged = global_raw.clone();
    let mut projects_section = Map::new();
    if let Some(from) = search_from {
        let abs = trace_core::normalize_abs(from)
            .to_string_lossy()
            .into_owned();
        if let Some(Value::Object(projects)) = merged.remove("projects") {
            if let Some(Value::Object(section)) = projects.get(&abs) {
                projects_section = section.clone();
            }
        }
    } else {
        merged.remove("projects");
    }

    let local_raw = search_from
        .map(|from| {
            let home = local_config_home(paths);
            let globals = paths_global_config_documents(paths);
            discover_local_config_in(from, &home, &globals).unwrap_or_default()
        })
        .unwrap_or_default();

    for (k, v) in projects_section {
        merged.insert(k, v);
    }
    for (k, v) in local_raw {
        merged.insert(k, v);
    }

    if let Ok(preset) = std::env::var("TRACE_MCP_PRESET") {
        if !preset.is_empty() {
            let tools = merged
                .entry("tools".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(tools_map) = tools {
                tools_map.insert("preset".to_string(), Value::String(preset));
            }
        }
    }
    if let Ok(profile) = std::env::var("TRACE_MCP_CLIENT_PROFILE") {
        if !profile.is_empty() {
            let tools = merged
                .entry("tools".to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(tools_map) = tools {
                tools_map.insert("client_profile".to_string(), Value::String(profile));
            }
        }
    }

    if let Err(errors) = validate_raw_config(&merged) {
        return Err(format!("Config validation failed: {}", errors.join("; ")));
    }

    let mut config = Config {
        root: merged
            .get("root")
            .and_then(Value::as_str)
            .map(str::to_string),
        include: get_string_array(&merged, "include"),
        exclude: get_string_array(&merged, "exclude"),
        children: get_string_array(&merged, "children"),
        follow_symlinks: merged
            .get("follow_symlinks")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..Default::default()
    };

    if let Some(Value::Object(ignore)) = merged.get("ignore") {
        config.ignore_directories = get_string_array(ignore, "directories");
        config.ignore_patterns = get_string_array(ignore, "patterns");
        config.ignore_gitignore = ignore
            .get("gitignore")
            .and_then(Value::as_bool)
            .unwrap_or(true);
    }

    let (mut mode, mut extra_exclude) = {
        if let Some(Value::Object(auto)) = merged.get("auto_register") {
            (
                auto.get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("always")
                    .to_string(),
                get_string_array(auto, "exclude"),
            )
        } else {
            ("always".to_string(), Vec::new())
        }
    };
    if let Ok(env_mode) = std::env::var("TRACE_MCP_AUTO_REGISTER_MODE") {
        let lower = env_mode.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "always" | "never" | "ask") {
            mode = lower;
        }
    }
    if let Ok(env_exclude) = std::env::var("TRACE_MCP_AUTO_REGISTER_EXCLUDE") {
        for p in env_exclude.split(',') {
            let p = p.trim();
            if !p.is_empty() {
                extra_exclude.push(p.to_string());
            }
        }
    }
    config.auto_register_mode = mode;
    config.auto_register_exclude = extra_exclude;

    if let Some(Value::Object(security)) = merged.get("security") {
        if let Some(v) = security.get("max_file_size_bytes").and_then(Value::as_i64) {
            if v > 0 {
                config.security_max_file_size_bytes = v as u64;
            }
        }
        if let Some(v) = security.get("max_files").and_then(Value::as_i64) {
            if v >= 0 {
                config.security_max_files = v as usize;
                config.security_max_files_configured = true;
            }
        }
        if let Some(v) = security.get("max_total_bytes").and_then(Value::as_i64) {
            if v >= 0 {
                config.security_max_total_bytes = v as u64;
                config.security_max_total_bytes_configured = true;
            }
        }
    }

    if let Some(v) = merged.get("idle_timeout_minutes").and_then(Value::as_i64) {
        config.idle_timeout_minutes = v.clamp(0, 1440);
    }

    if let Some(Value::Object(tools)) = merged.get("tools") {
        config.tools_preset = tools
            .get("preset")
            .and_then(Value::as_str)
            .map(str::to_string);
        config.client_profile = tools
            .get("client_profile")
            .and_then(Value::as_str)
            .map(str::to_string);
    }

    if let Some(Value::Object(watch)) = merged.get("watch") {
        config.watch_enabled = watch
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if let Some(ms) = watch.get("debounceMs").and_then(Value::as_i64) {
            config.watch_debounce_ms = ms;
        }
    }

    normalize_excludes(&mut config.exclude);
    config.raw = merged;
    Ok(config)
}

/// Fresh auto-register settings (`mode`, `exclude`) used by registration
/// paths, including env overrides (mirrors `readAutoRegisterConfig`).
#[allow(dead_code)]
pub fn read_auto_register(paths: &Paths) -> (String, Vec<String>) {
    let raw = load_global_config_raw(paths);
    let mut mode = "always".to_string();
    let mut exclude = Vec::new();
    if let Some(Value::Object(section)) = raw.get("auto_register") {
        if let Some(m) = section.get("mode").and_then(Value::as_str) {
            if matches!(m, "always" | "never" | "ask") {
                mode = m.to_string();
            }
        }
        if let Some(arr) = section.get("exclude").and_then(Value::as_array) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    exclude.push(s.to_string());
                }
            }
        }
    }
    if let Ok(env_mode) = std::env::var("TRACE_MCP_AUTO_REGISTER_MODE") {
        let lower = env_mode.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "always" | "never" | "ask") {
            mode = lower;
        }
    }
    if let Ok(env_exclude) = std::env::var("TRACE_MCP_AUTO_REGISTER_EXCLUDE") {
        for p in env_exclude.split(',') {
            let p = p.trim();
            if !p.is_empty() {
                exclude.push(p.to_string());
            }
        }
    }
    (mode, exclude)
}

/// Read global config text (seeding when missing).
pub fn read_global_config_text(paths: &Paths) -> Result<String, String> {
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    Ok(read_to_string_if_exists(&paths.global_config_path)
        .unwrap_or_else(|| super::paths::DEFAULT_CONFIG_JSONC.to_string()))
}

/// Merge a per-project section into `.config.json` (`projects[<root>]`),
/// preserving existing keys/comments in that section and elsewhere.
pub fn save_project_config(
    paths: &Paths,
    project_root: &str,
    config: &Map<String, Value>,
) -> Result<(), String> {
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    let _guard = acquire_named_lock(paths, "global-config", "config-write", 3000);
    let text = read_global_config_text(paths)?;
    let abs_root = trace_core::normalize_abs(Path::new(project_root))
        .to_string_lossy()
        .into_owned();

    let mut merged_section = Map::new();
    if let Ok(doc) = jsonc::parse_doc(&text) {
        if let Some(props) = doc.root.as_object_props() {
            if let Some(projects) = props.iter().find(|p| p.key == "projects") {
                if let Some(entries) = projects.value.as_object_props() {
                    if let Some(existing) = entries.iter().find(|p| p.key == abs_root) {
                        if let Some(existing_map) = existing.value.to_value().as_object() {
                            merged_section = existing_map.clone();
                        }
                    }
                }
            }
        }
    }
    for (k, v) in config {
        merged_section.insert(k.clone(), v.clone());
    }
    let updated = set_project_section(&text, &abs_root, &Value::Object(merged_section))?;
    if updated != text {
        atomic_write_string(&paths.global_config_path, &updated, Some(0o600))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Merge `patch` keys into `projects[<root>].security`, preserving sibling
/// security keys and section keys. Backs the per-project "Raise limit and
/// index" action without clobbering user comments or other overrides.
pub fn update_project_security(
    paths: &Paths,
    project_root: &str,
    patch: &Map<String, Value>,
) -> Result<(), String> {
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    let _guard = acquire_named_lock(paths, "global-config", "config-write", 3000);
    let text = read_global_config_text(paths)?;
    let abs_root = trace_core::normalize_abs(Path::new(project_root))
        .to_string_lossy()
        .into_owned();

    let mut section = Map::new();
    let mut security = Map::new();
    if let Ok(doc) = jsonc::parse_doc(&text) {
        if let Some(props) = doc.root.as_object_props() {
            if let Some(projects) = props.iter().find(|p| p.key == "projects") {
                if let Some(entries) = projects.value.as_object_props() {
                    if let Some(existing) = entries.iter().find(|p| p.key == abs_root) {
                        if let Some(existing_map) = existing.value.to_value().as_object() {
                            section = existing_map.clone();
                            if let Some(existing_security) =
                                section.get("security").and_then(Value::as_object)
                            {
                                security = existing_security.clone();
                            }
                        }
                    }
                }
            }
        }
    }
    for (k, v) in patch {
        security.insert(k.clone(), v.clone());
    }
    section.insert("security".to_string(), Value::Object(security));
    let updated = set_project_section(&text, &abs_root, &Value::Object(section))?;
    if updated != text {
        atomic_write_string(&paths.global_config_path, &updated, Some(0o600))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Remove `projects[<root>]` from `.config.json` (JSONC-safe).
pub fn remove_project_config(paths: &Paths, project_root: &str) -> Result<bool, String> {
    let _guard = acquire_named_lock(paths, "global-config", "config-write", 3000);
    let Some(text) = read_to_string_if_exists(&paths.global_config_path) else {
        return Ok(false);
    };
    let abs_root = trace_core::normalize_abs(Path::new(project_root))
        .to_string_lossy()
        .into_owned();
    let (updated, removed) = jsonc::remove_project_section(&text, &abs_root)?;
    if removed {
        atomic_write_string(&paths.global_config_path, &updated, Some(0o600))
            .map_err(|e| e.to_string())?;
    }
    Ok(removed)
}

/// Config migration result (`init` / `upgrade`).
#[derive(Debug, Clone, Default)]
pub struct MigrateResult {
    pub added: Vec<String>,
    pub changed: bool,
}

/// Add missing top-level keys and one-level nested keys from the shipped
/// default template without overwriting existing values or comments.
pub fn migrate_global_config(paths: &Paths) -> Result<MigrateResult, String> {
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    let _guard = acquire_named_lock(paths, "global-config", "config-write", 3000);
    let template_val =
        jsonc::parse_value(super::paths::DEFAULT_CONFIG_JSONC).map_err(|e| e.to_string())?;
    let Some(template) = template_val.as_object() else {
        return Ok(MigrateResult::default());
    };
    let mut text = read_to_string_if_exists(&paths.global_config_path)
        .unwrap_or_else(|| super::paths::DEFAULT_CONFIG_JSONC.to_string());
    let mut added = Vec::new();

    for (key, value) in template {
        let current = jsonc::parse_doc(&text)
            .map(|d| d.root.to_value())
            .unwrap_or(Value::Object(Map::new()));
        let current_obj = current.as_object().cloned().unwrap_or_default();
        if !current_obj.contains_key(key) {
            if let Some(updated) = insert_root_prop_if_missing(&text, key, value)? {
                text = updated;
                added.push(key.clone());
            }
            continue;
        }
        if let (Some(template_obj), Some(Value::Object(current_section))) =
            (value.as_object(), current_obj.get(key))
        {
            for (child_key, child_value) in template_obj {
                if !current_section.contains_key(child_key) {
                    if let Some(updated) =
                        insert_nested_prop_if_missing(&text, key, child_key, child_value)?
                    {
                        text = updated;
                        added.push(format!("{key}.{child_key}"));
                    }
                }
            }
        }
    }

    let changed = !added.is_empty();
    if changed {
        atomic_write_string(&paths.global_config_path, &text, Some(0o600))
            .map_err(|e| e.to_string())?;
    }
    Ok(MigrateResult { added, changed })
}

/// Find per-project config sections whose root no longer exists / is
/// unregistered or ephemeral, and stale orphan tmp files under the home.
/// Used by `doctor` and `prune`.
pub fn find_prunable_project_sections(paths: &Paths, registered_roots: &[String]) -> Vec<String> {
    let Some(text) = read_to_string_if_exists(&paths.global_config_path) else {
        return Vec::new();
    };
    let Ok(doc) = jsonc::parse_doc(&text) else {
        return Vec::new();
    };
    let Some(props) = doc.root.as_object_props() else {
        return Vec::new();
    };
    let Some(projects) = props.iter().find(|p| p.key == "projects") else {
        return Vec::new();
    };
    let Some(entries) = projects.value.as_object_props() else {
        return Vec::new();
    };
    let registered: BTreeSet<&str> = registered_roots.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    for entry in entries {
        let root = entry.key.as_str();
        if registered.contains(root) {
            continue;
        }
        let exists = Path::new(root).exists();
        let ephemeral = super::registry::is_ephemeral_project_root(Path::new(root));
        let dangerous = super::project_root::dangerous_root_reason(root).is_some();
        if dangerous || !exists || ephemeral {
            out.push(root.to_string());
        }
    }
    out
}

/// Remove the given dead `projects[...]` sections from `.config.json`.
pub fn prune_project_sections(paths: &Paths, roots: &[String]) -> Result<Vec<String>, String> {
    let Some(_guard) = acquire_named_lock(paths, "global-config", "config-prune", 3000) else {
        return Ok(Vec::new());
    };
    let Some(mut text) = read_to_string_if_exists(&paths.global_config_path) else {
        return Ok(Vec::new());
    };
    let mut removed = Vec::new();
    for root in roots {
        let (updated, did) = jsonc::remove_project_section(&text, root)?;
        if did {
            text = updated;
            removed.push(root.clone());
        }
    }
    if !removed.is_empty() {
        atomic_write_string(&paths.global_config_path, &text, Some(0o600))
            .map_err(|e| e.to_string())?;
    }
    Ok(removed)
}

/// Orphan atomic-write tmp files across the state dirs (home, sessions,
/// locks, bundles, bin, index) older than 24h, mirroring
/// `findOrphanTmpFilesUnderHome`.
pub fn find_orphan_tmp_files_under_home(paths: &Paths) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in [
        paths.home.clone(),
        paths.sessions_dir.clone(),
        paths.locks_dir.clone(),
        paths.home.join("bundles"),
        paths.home.join("bin"),
        paths.index_dir.clone(),
    ] {
        out.extend(find_orphan_tmp_files(&dir));
    }
    out
}

/// Orphan atomic-write tmp files under a state directory (older than 24h).
pub fn find_orphan_tmp_files(dir: &Path) -> Vec<PathBuf> {
    let cutoff = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
        - 24 * 60 * 60 * 1000;
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !looks_like_atomic_tmp(&name) {
            continue;
        }
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path) {
            let mtime = super::paths::file_mtime_ms(&meta);
            if mtime > 0 && mtime < cutoff {
                out.push(path);
            }
        }
    }
    out
}

fn looks_like_atomic_tmp(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.') else {
        // pid-lock tmp files may omit the leading dot.
        return looks_like_tmp_body(name);
    };
    looks_like_tmp_body(rest)
}

fn looks_like_tmp_body(body: &str) -> bool {
    let Some((before, tail)) = body.rsplit_once('.') else {
        return false;
    };
    if tail.len() != 12 || !tail.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    let Some((name, pid)) = before.rsplit_once(".tmp.") else {
        return false;
    };
    !name.is_empty() && !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use trace_testkit::TempDir;

    #[test]
    fn cli_config_does_not_treat_home_global_config_as_local() {
        let tmp = TempDir::new("cli-config-home-global");
        let home = tmp.path().join("home");
        let state_home = home.join(".trace");
        let project = home.join("workspace").join("project");
        fs::create_dir_all(&state_home).unwrap();
        fs::create_dir_all(&project).unwrap();
        let project_key = trace_core::normalize_abs(&project)
            .to_string_lossy()
            .into_owned();
        fs::write(
            state_home.join(".config.json"),
            json!({
                "security": {},
                "ignore": { "directories": ["global-ignored"] },
                "projects": {
                    project_key: {
                        "security": { "max_files": 40000 },
                        "ignore": { "directories": ["project-ignored"] }
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            home.join(".trace.json"),
            json!({ "security": { "max_files": 7 } }).to_string(),
        )
        .unwrap();

        let paths = Paths::with_home_and_user_home(state_home, home.clone());
        let config = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(config.security_max_files, 40_000);
        assert_eq!(
            config.ignore_directories,
            vec!["project-ignored".to_string()]
        );
        assert_eq!(raised_file_limit(config.security_max_files), 400_000);

        let home_dir = canonical_compare_path(&local_config_home(&paths));
        let globals = paths_global_config_documents(&paths);
        assert!(discover_local_config_in(&project, &home_dir, &globals)
            .unwrap()
            .is_empty());

        // Project-local overrides still win.
        fs::write(
            project.join(".trace.json"),
            json!({ "security": { "max_files": 500 } }).to_string(),
        )
        .unwrap();
        let local = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(local.security_max_files, 500);
    }
}
