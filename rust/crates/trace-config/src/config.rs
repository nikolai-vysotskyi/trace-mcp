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

/// One configured verification check (`verify.checks[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyCheckConfig {
    pub name: String,
    pub command: String,
    pub timeout_ms: Option<u64>,
}

/// Verification workflow settings (`verify` config section).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyConfig {
    pub enabled: bool,
    pub max_attempts: i64,
    pub run_detected: bool,
    pub timeout_ms: i64,
    pub checks: Vec<VerifyCheckConfig>,
    /// Additional paths a `verify_patch` may never edit (globs/prefixes).
    pub protected_paths: Vec<String>,
}

impl Default for VerifyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_attempts: 3,
            run_detected: true,
            timeout_ms: 60_000,
            checks: Vec::new(),
            protected_paths: Vec::new(),
        }
    }
}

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
    pub verify: VerifyConfig,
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
            verify: VerifyConfig::default(),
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
    let (home, globals) = default_local_config_context();
    discover_local_config_in(search_from, &home, &globals)
}

fn default_local_config_context() -> (PathBuf, Vec<PathBuf>) {
    let paths = Paths::with_home(trace_core::data_dir());
    (
        local_config_home(&paths),
        paths_global_config_documents(&paths),
    )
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

fn validate_int_range(
    map: &Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
    errors: &mut Vec<String>,
) {
    let Some(v) = map.get(key) else { return };
    match v {
        Value::Number(n) => {
            let Some(i) = n.as_i64() else {
                errors.push(format!("{key}: Expected integer, received number"));
                return;
            };
            if !(min..=max).contains(&i) {
                errors.push(format!(
                    "{key}: Number must be between {min} and {max}, received {i}"
                ));
            }
        }
        other => errors.push(err_type(key, "integer", other)),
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
    if let Some(v) = map.get("daemon_eager_load_projects") {
        if !v.is_number() {
            errors.push(err_type("daemon_eager_load_projects", "number", v));
        }
    }
    if let Some(v) = map.get("project_idle_unload_minutes") {
        if !v.is_number() {
            errors.push(err_type("project_idle_unload_minutes", "number", v));
        }
    }
    if let Some(v) = map.get("prune_missing_projects") {
        if !v.is_boolean() {
            errors.push(err_type("prune_missing_projects", "boolean", v));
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

    if let Some(verify) = validate_object(map, "verify", &mut errors) {
        validate_bool(&verify, "enabled", &mut errors);
        validate_bool(&verify, "run_detected", &mut errors);
        validate_int_range(&verify, "max_attempts", 1, 10, &mut errors);
        validate_int_range(&verify, "timeout_ms", 1000, 180_000, &mut errors);
        validate_string_array(&verify, "protected_paths", &mut errors);
        if let Some(checks) = verify.get("checks") {
            match checks {
                Value::Array(items) => {
                    for (i, item) in items.iter().enumerate() {
                        match item {
                            Value::Object(check) => {
                                let prefix = format!("verify.checks.{i}");
                                match check.get("name") {
                                    Some(Value::String(_)) => {}
                                    Some(other) => errors.push(err_type(
                                        &format!("{prefix}.name"),
                                        "string",
                                        other,
                                    )),
                                    None => errors.push(format!("{prefix}.name: Required")),
                                }
                                match check.get("command") {
                                    Some(Value::String(_)) => {}
                                    Some(other) => errors.push(err_type(
                                        &format!("{prefix}.command"),
                                        "string",
                                        other,
                                    )),
                                    None => errors.push(format!("{prefix}.command: Required")),
                                }
                                if let Some(v) = check.get("timeout_ms") {
                                    if !v.is_number() {
                                        errors.push(err_type(
                                            &format!("{prefix}.timeout_ms"),
                                            "integer",
                                            v,
                                        ));
                                    } else if let Some(n) = v.as_i64() {
                                        if !(1000..=180_000).contains(&n) {
                                            errors.push(format!(
                                                "{prefix}.timeout_ms: Number must be between 1000 and 180000, received {n}"
                                            ));
                                        }
                                    } else {
                                        errors.push(format!(
                                            "{prefix}.timeout_ms: Expected integer, received number"
                                        ));
                                    }
                                }
                            }
                            other => errors.push(err_type(
                                &format!("verify.checks.{i}"),
                                "object",
                                other,
                            )),
                        }
                    }
                }
                other => errors.push(err_type("verify.checks", "array", other)),
            }
        }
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

    if let Some(Value::Object(verify)) = merged.get("verify") {
        let mut resolved = VerifyConfig {
            enabled: verify
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            run_detected: verify
                .get("run_detected")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            max_attempts: verify
                .get("max_attempts")
                .and_then(Value::as_i64)
                .map(|n| n.clamp(1, 10))
                .unwrap_or(3),
            timeout_ms: verify
                .get("timeout_ms")
                .and_then(Value::as_i64)
                .map(|n| n.clamp(1000, 180_000))
                .unwrap_or(60_000),
            protected_paths: get_string_array(verify, "protected_paths"),
            ..VerifyConfig::default()
        };
        if let Some(checks) = verify.get("checks").and_then(Value::as_array) {
            for check in checks {
                let Some(name) = check.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let Some(command) = check.get("command").and_then(Value::as_str) else {
                    continue;
                };
                resolved.checks.push(VerifyCheckConfig {
                    name: name.to_string(),
                    command: command.to_string(),
                    timeout_ms: check
                        .get("timeout_ms")
                        .and_then(Value::as_u64)
                        .or_else(|| check.get("timeoutMs").and_then(Value::as_u64))
                        .map(|n| n.clamp(1000, 180_000)),
                });
            }
        }
        config.verify = resolved;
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

/// Locate the active local project config file (`searchFrom` upward),
/// mirroring [`discover_local_config`]: `(file, is_package_json)`.
fn find_active_local_config_in(
    search_from: &Path,
    home: &Path,
    global_configs: &[PathBuf],
) -> Option<(PathBuf, bool)> {
    let mut dir = canonical_compare_path(search_from);
    loop {
        if dir == home {
            return None;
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
                let Ok(text) = fs::read_to_string(&candidate) else {
                    continue;
                };
                let Ok(value) = jsonc::parse_value(&text) else {
                    continue;
                };
                let Some(obj) = value.as_object() else {
                    continue;
                };
                if matches!(obj.get("trace-mcp"), Some(Value::Object(_))) {
                    return Some((candidate, true));
                }
                continue;
            }
            return Some((candidate, false));
        }
        let parent = dir.parent()?.to_path_buf();
        if parent == dir {
            return None;
        }
        dir = parent;
    }
}

/// Raise limits inside a project-local config (`.trace.json`,
/// `.trace-mcp/.config.json`, package.json `trace-mcp`, ...) when it
/// overrides `security.max_files` / `security.max_total_bytes` — otherwise the
/// local file keeps winning over the global `projects[root].security` update.
/// Returns true when the local file was edited.
pub fn update_local_project_security(
    project_root: &Path,
    patch: &Map<String, Value>,
) -> Result<bool, String> {
    let (home, globals) = default_local_config_context();
    update_local_project_security_in(project_root, &home, &globals, patch)
}

/// [`update_local_project_security`] with an explicit [`Paths`], so callers
/// using an isolated state home (the daemon, tests) skip the matching global
/// config document and stop at its user-home boundary.
pub fn update_local_project_security_with_paths(
    paths: &Paths,
    project_root: &Path,
    patch: &Map<String, Value>,
) -> Result<bool, String> {
    let home = local_config_home(paths);
    let globals = paths_global_config_documents(paths);
    update_local_project_security_in(project_root, &home, &globals, patch)
}

fn update_local_project_security_in(
    project_root: &Path,
    home: &Path,
    global_configs: &[PathBuf],
    patch: &Map<String, Value>,
) -> Result<bool, String> {
    let Some((file, is_package)) = find_active_local_config_in(project_root, home, global_configs)
    else {
        return Ok(false);
    };
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let value = jsonc::parse_value(&text)?;
    let mut section = value.as_object();
    if is_package {
        section = section
            .and_then(|root| root.get("trace-mcp"))
            .and_then(Value::as_object);
    }
    let Some(security) = section
        .and_then(|section| section.get("security"))
        .and_then(Value::as_object)
    else {
        return Ok(false);
    };
    let keys: Vec<&String> = patch
        .keys()
        .filter(|key| security.contains_key(key.as_str()))
        .collect();
    if keys.is_empty() {
        return Ok(false);
    }
    let mut updated = text.clone();
    for key in keys {
        let Some(value) = patch.get(key.as_str()) else {
            continue;
        };
        let mut path_keys: Vec<&str> = Vec::new();
        if is_package {
            path_keys.push("trace-mcp");
        }
        path_keys.push("security");
        path_keys.push(key.as_str());
        updated = jsonc::set_path_value(&updated, &path_keys, value)?;
    }
    if updated == text {
        return Ok(false);
    }
    atomic_write_string(&file, &updated, None).map_err(|e| e.to_string())?;
    Ok(true)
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

// ── Dashboard settings PUT: validation + deep merge ─────────────────────

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn fmt_bound(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 {
        format!("{}", n as i64)
    } else {
        serde_json::Number::from_f64(n)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "0".to_string())
    }
}

#[derive(Clone)]
pub enum Schema {
    Bool,
    Str,
    Num {
        int: bool,
        min: Option<(f64, bool)>,
        max: Option<(f64, bool)>,
    },
    Enum(&'static [&'static str]),
    Arr(Box<Schema>),
    Obj(Vec<(&'static str, Schema)>),
    Record(Box<Schema>),
    Union(Vec<Schema>),
    Required(Box<Schema>),
    Unknown,
}

fn req(schema: Schema) -> Schema {
    Schema::Required(Box::new(schema))
}

impl Schema {
    fn num() -> Self {
        Schema::Num {
            int: false,
            min: None,
            max: None,
        }
    }
    fn positive() -> Self {
        Schema::Num {
            int: false,
            min: Some((0.0, true)),
            max: None,
        }
    }
    fn bounded(min: Option<(f64, bool)>, max: Option<(f64, bool)>) -> Self {
        Schema::Num {
            int: false,
            min,
            max,
        }
    }
    fn int(min: Option<(f64, bool)>, max: Option<(f64, bool)>) -> Self {
        Schema::Num {
            int: true,
            min,
            max,
        }
    }
    fn obj(fields: Vec<(&'static str, Schema)>) -> Self {
        Schema::Obj(fields)
    }
}

fn validate_schema(
    schema: &Schema,
    value: &Value,
    path: &mut Vec<String>,
    issues: &mut Vec<(Vec<String>, String)>,
) {
    match schema {
        Schema::Unknown => {}
        Schema::Required(inner) => validate_schema(inner, value, path, issues),
        Schema::Bool => {
            if !value.is_boolean() {
                issues.push((
                    path.clone(),
                    format!(
                        "Invalid input: expected boolean, received {}",
                        json_type_name(value)
                    ),
                ));
            }
        }
        Schema::Str => {
            if !value.is_string() {
                issues.push((
                    path.clone(),
                    format!(
                        "Invalid input: expected string, received {}",
                        json_type_name(value)
                    ),
                ));
            }
        }
        Schema::Num { int, min, max } => {
            let Some(n) = value.as_f64() else {
                issues.push((
                    path.clone(),
                    format!(
                        "Invalid input: expected number, received {}",
                        json_type_name(value)
                    ),
                ));
                return;
            };
            if *int && n.fract() != 0.0 {
                issues.push((
                    path.clone(),
                    "Invalid input: expected int, received number".to_string(),
                ));
                return;
            }
            if let Some((bound, exclusive)) = min {
                if if *exclusive { n <= *bound } else { n < *bound } {
                    issues.push((
                        path.clone(),
                        format!(
                            "Too small: expected number to be {}{}",
                            if *exclusive { ">" } else { ">=" },
                            fmt_bound(*bound)
                        ),
                    ));
                    return;
                }
            }
            if let Some((bound, exclusive)) = max {
                if if *exclusive { n >= *bound } else { n > *bound } {
                    issues.push((
                        path.clone(),
                        format!(
                            "Too big: expected number to be {}{}",
                            if *exclusive { "<" } else { "<=" },
                            fmt_bound(*bound)
                        ),
                    ));
                }
            }
        }
        Schema::Enum(options) => {
            let matched = value
                .as_str()
                .map(|s| options.contains(&s))
                .unwrap_or(false);
            if !matched {
                let rendered = options
                    .iter()
                    .map(|o| format!("\"{o}\""))
                    .collect::<Vec<_>>()
                    .join("|");
                issues.push((
                    path.clone(),
                    format!("Invalid option: expected one of {rendered}"),
                ));
            }
        }
        Schema::Arr(inner) => match value {
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    path.push(i.to_string());
                    validate_schema(inner, item, path, issues);
                    path.pop();
                }
            }
            other => issues.push((
                path.clone(),
                format!(
                    "Invalid input: expected array, received {}",
                    json_type_name(other)
                ),
            )),
        },
        Schema::Obj(fields) => match value {
            Value::Object(map) => {
                for (key, field_schema) in fields {
                    path.push((*key).to_string());
                    match map.get(*key) {
                        Some(field_value) => {
                            validate_schema(field_schema, field_value, path, issues)
                        }
                        None if matches!(field_schema, Schema::Required(_)) => {
                            issues.push((path.clone(), missing_required_message(field_schema)));
                        }
                        None => {}
                    }
                    path.pop();
                }
            }
            other => issues.push((
                path.clone(),
                format!(
                    "Invalid input: expected object, received {}",
                    json_type_name(other)
                ),
            )),
        },
        Schema::Record(inner) => match value {
            Value::Object(map) => {
                for (key, field_value) in map {
                    path.push(key.clone());
                    validate_schema(inner, field_value, path, issues);
                    path.pop();
                }
            }
            other => issues.push((
                path.clone(),
                format!(
                    "Invalid input: expected record, received {}",
                    json_type_name(other)
                ),
            )),
        },
        Schema::Union(variants) => {
            let ok = variants.iter().any(|variant| {
                let mut trial = Vec::new();
                let mut trial_path = path.clone();
                validate_schema(variant, value, &mut trial_path, &mut trial);
                trial.is_empty()
            });
            if !ok {
                issues.push((path.clone(), "Invalid input".to_string()));
            }
        }
    }
}

fn expected_type_name(schema: &Schema) -> String {
    match schema {
        Schema::Required(inner) => expected_type_name(inner),
        Schema::Bool => "boolean".to_string(),
        Schema::Str => "string".to_string(),
        Schema::Num { .. } => "number".to_string(),
        Schema::Enum(options) => options
            .iter()
            .map(|o| format!("\"{o}\""))
            .collect::<Vec<_>>()
            .join("|"),
        Schema::Arr(_) => "array".to_string(),
        Schema::Obj(_) => "object".to_string(),
        Schema::Record(_) => "record".to_string(),
        Schema::Union(variants) => variants
            .iter()
            .map(expected_type_name)
            .collect::<Vec<_>>()
            .join(" or "),
        Schema::Unknown => "unknown".to_string(),
    }
}

fn missing_required_message(schema: &Schema) -> String {
    match schema {
        Schema::Required(inner) => missing_required_message(inner),
        Schema::Enum(options) => {
            let rendered = options
                .iter()
                .map(|o| format!("\"{o}\""))
                .collect::<Vec<_>>()
                .join("|");
            format!("Invalid option: expected one of {rendered}")
        }
        Schema::Union(_) => "Invalid input".to_string(),
        other => format!(
            "Invalid input: expected {}, received undefined",
            expected_type_name(other)
        ),
    }
}

fn section_schema(name: &str) -> Option<Schema> {
    let obj = Schema::obj;
    let arr = |s: Schema| Schema::Arr(Box::new(s));
    let rec = |s: Schema| Schema::Record(Box::new(s));
    let simple_num = Schema::num;
    Some(match name {
        "ai" => obj(vec![
            ("enabled", Schema::Bool),
            (
                "provider",
                Schema::Enum(&[
                    "onnx",
                    "ollama",
                    "openai",
                    "anthropic",
                    "lmstudio",
                    "gemini",
                    "vertex",
                    "voyage",
                    "mistral",
                    "deepseek",
                    "groq",
                    "together",
                    "xai",
                ]),
            ),
            (
                "features",
                obj(vec![
                    ("embedding", Schema::Bool),
                    ("inference", Schema::Bool),
                    ("fast_inference", Schema::Bool),
                ]),
            ),
            ("base_url", Schema::Str),
            ("api_key", Schema::Str),
            ("inference_model", Schema::Str),
            ("fast_model", Schema::Str),
            ("embedding_model", Schema::Str),
            ("embedding_dimensions", simple_num()),
            ("summarize_on_index", Schema::Bool),
            ("summarize_batch_size", Schema::positive()),
            ("summarize_kinds", arr(Schema::Str)),
            ("summarize_max_tokens", Schema::int(Some((0.0, true)), None)),
            ("rerank_max_tokens", Schema::int(Some((0.0, true)), None)),
            (
                "rerank_max_candidates",
                Schema::int(Some((0.0, true)), None),
            ),
            ("summarizeFromDocstrings", Schema::Bool),
            ("openaiExtraBody", rec(Schema::Unknown)),
            (
                "concurrency",
                Schema::int(Some((1.0, false)), Some((32.0, false))),
            ),
            ("reranker_model", Schema::Str),
            ("vertex_project", Schema::Str),
            ("vertex_location", Schema::Str),
            ("autoRebuildOnProviderMismatch", Schema::Bool),
        ]),
        "security" => obj(vec![
            ("secret_patterns", arr(Schema::Str)),
            ("max_file_size_bytes", Schema::positive()),
            ("max_files", Schema::bounded(Some((0.0, false)), None)),
            ("max_total_bytes", Schema::bounded(Some((0.0, false)), None)),
        ]),
        "predictive" => obj(vec![
            ("enabled", Schema::Bool),
            (
                "weights",
                obj(vec![
                    (
                        "bug",
                        obj(vec![
                            ("churn", simple_num()),
                            ("fix_ratio", simple_num()),
                            ("complexity", simple_num()),
                            ("coupling", simple_num()),
                            ("pagerank", simple_num()),
                            ("authors", simple_num()),
                        ]),
                    ),
                    (
                        "tech_debt",
                        obj(vec![
                            ("complexity", simple_num()),
                            ("coupling", simple_num()),
                            ("test_gap", simple_num()),
                            ("churn", simple_num()),
                        ]),
                    ),
                    (
                        "change_risk",
                        obj(vec![
                            ("blast_radius", simple_num()),
                            ("complexity", simple_num()),
                            ("churn", simple_num()),
                            ("test_gap", simple_num()),
                            ("coupling", simple_num()),
                        ]),
                    ),
                ]),
            ),
            ("cache_ttl_minutes", simple_num()),
            ("git_since_days", simple_num()),
            ("module_depth", simple_num()),
        ]),
        "intent" => obj(vec![
            ("enabled", Schema::Bool),
            ("domain_hints", rec(arr(Schema::Str))),
            (
                "custom_domains",
                arr(obj(vec![
                    ("name", req(Schema::Str)),
                    ("parent", Schema::Str),
                    ("description", Schema::Str),
                    ("path_patterns", req(arr(Schema::Str))),
                ])),
            ),
            ("auto_classify_on_index", Schema::Bool),
            ("classify_batch_size", Schema::positive()),
        ]),
        "runtime" => obj(vec![
            ("enabled", Schema::Bool),
            (
                "otlp",
                obj(vec![
                    (
                        "port",
                        Schema::int(Some((0.0, false)), Some((65535.0, false))),
                    ),
                    ("host", Schema::Str),
                    ("max_body_bytes", Schema::positive()),
                ]),
            ),
            (
                "retention",
                obj(vec![
                    ("max_span_age_days", Schema::positive()),
                    ("max_aggregate_age_days", Schema::positive()),
                    ("prune_interval", Schema::int(Some((0.0, false)), None)),
                ]),
            ),
            (
                "mapping",
                obj(vec![
                    ("fqn_attributes", arr(Schema::Str)),
                    ("route_patterns", arr(Schema::Str)),
                ]),
            ),
        ]),
        "lsp" => obj(vec![
            ("enabled", Schema::Bool),
            (
                "servers",
                rec(obj(vec![
                    ("command", req(Schema::Str)),
                    ("args", arr(Schema::Str)),
                    ("initializationOptions", rec(Schema::Unknown)),
                    ("rootUri", Schema::Str),
                    (
                        "timeout_ms",
                        Schema::int(Some((1000.0, false)), Some((120000.0, false))),
                    ),
                ])),
            ),
            ("auto_detect", Schema::Bool),
            (
                "max_concurrent_servers",
                Schema::int(Some((1.0, false)), Some((4.0, false))),
            ),
            (
                "enrichment_timeout_ms",
                Schema::int(Some((5000.0, false)), Some((600000.0, false))),
            ),
            (
                "batch_size",
                Schema::int(Some((10.0, false)), Some((1000.0, false))),
            ),
        ]),
        "scip" => obj(vec![
            ("enabled", Schema::Bool),
            ("auto_detect", Schema::Bool),
            ("index_path", Schema::Str),
            (
                "indexers",
                rec(obj(vec![
                    ("command", req(Schema::Str)),
                    ("args", arr(Schema::Str)),
                    (
                        "timeout_ms",
                        Schema::int(Some((1000.0, false)), Some((600000.0, false))),
                    ),
                ])),
            ),
            (
                "ingestion_timeout_ms",
                Schema::int(Some((5000.0, false)), Some((600000.0, false))),
            ),
        ]),
        "topology" => obj(vec![
            ("enabled", Schema::Bool),
            ("repos", arr(Schema::Str)),
            ("auto_detect", Schema::Bool),
            ("auto_discover", Schema::Bool),
            ("contract_globs", arr(Schema::Str)),
        ]),
        "indexer" => obj(vec![
            (
                "workers",
                Schema::int(Some((1.0, false)), Some((32.0, false))),
            ),
            (
                "parallel_initial_index",
                Schema::int(Some((1.0, false)), Some((16.0, false))),
            ),
        ]),
        "pipeline" => obj(vec![(
            "task_cache_ttl_days",
            Schema::int(Some((1.0, false)), Some((365.0, false))),
        )]),
        "quality_gates" => {
            let rule = || {
                obj(vec![
                    (
                        "threshold",
                        req(Schema::Union(vec![simple_num(), Schema::Str])),
                    ),
                    ("severity", Schema::Enum(&["error", "warning"])),
                    (
                        "scope",
                        Schema::Enum(&["all", "new_symbols", "changed_symbols"]),
                    ),
                    ("message", Schema::Str),
                ])
            };
            obj(vec![
                ("enabled", Schema::Bool),
                ("fail_on", Schema::Enum(&["error", "warning", "none"])),
                (
                    "rules",
                    obj(vec![
                        ("max_cyclomatic_complexity", rule()),
                        ("max_coupling_instability", rule()),
                        ("max_circular_import_chains", rule()),
                        ("max_dead_exports_percent", rule()),
                        ("max_tech_debt_grade", rule()),
                        ("max_security_critical_findings", rule()),
                        ("max_antipattern_count", rule()),
                        ("max_code_smell_count", rule()),
                    ]),
                ),
            ])
        }
        "decisions" => obj(vec![
            (
                "review_threshold",
                Schema::bounded(Some((0.0, false)), Some((1.0, false))),
            ),
            (
                "reject_threshold",
                Schema::bounded(Some((0.0, false)), Some((1.0, false))),
            ),
        ]),
        "memory" => obj(vec![
            (
                "recall",
                obj(vec![(
                    "timeoutMs",
                    Schema::int(Some((100.0, false)), Some((60000.0, false))),
                )]),
            ),
            (
                "heat",
                obj(vec![
                    ("enabled", Schema::Bool),
                    (
                        "halfLifeDays",
                        Schema::bounded(Some((0.5, false)), Some((365.0, false))),
                    ),
                    (
                        "freshnessDays",
                        Schema::bounded(Some((0.5, false)), Some((365.0, false))),
                    ),
                ]),
            ),
            (
                "mining",
                obj(vec![
                    ("strategy", Schema::Enum(&["regex", "llm", "hybrid"])),
                    (
                        "llm",
                        obj(vec![
                            (
                                "maxTokensPerSession",
                                Schema::int(Some((500.0, false)), Some((50000.0, false))),
                            ),
                            ("minSessionLength", Schema::int(Some((0.0, false)), None)),
                            ("maxSessions", Schema::int(Some((1.0, false)), None)),
                        ]),
                    ),
                    ("incrementalCursor", Schema::Bool),
                ]),
            ),
            (
                "memo",
                obj(vec![
                    ("enabled", Schema::Bool),
                    (
                        "regenerateEveryN",
                        Schema::int(Some((5.0, false)), Some((500.0, false))),
                    ),
                    (
                        "targetTokens",
                        Schema::int(Some((100.0, false)), Some((2000.0, false))),
                    ),
                    (
                        "maxBudgetTokens",
                        Schema::int(Some((100.0, false)), Some((4000.0, false))),
                    ),
                    (
                        "historyLimit",
                        Schema::int(Some((1.0, false)), Some((100.0, false))),
                    ),
                    ("autoRegenerate", Schema::Bool),
                    (
                        "minTriggerIntervalSec",
                        Schema::int(Some((60.0, false)), Some((86400.0, false))),
                    ),
                ]),
            ),
            (
                "consolidation",
                obj(vec![
                    (
                        "defaultMinTitleSimilarity",
                        Schema::bounded(Some((0.0, false)), Some((1.0, false))),
                    ),
                    (
                        "defaultMaxDecisions",
                        Schema::int(Some((1.0, false)), Some((500.0, false))),
                    ),
                    ("defaultSameTypeOnly", Schema::Bool),
                ]),
            ),
            (
                "audit_log",
                obj(vec![
                    ("enabled", Schema::Bool),
                    ("dir", Schema::Str),
                    (
                        "retentionDays",
                        Schema::int(Some((0.0, false)), Some((3650.0, false))),
                    ),
                ]),
            ),
            (
                "weight_tuning",
                obj(vec![
                    ("enabled", Schema::Bool),
                    (
                        "min_events",
                        Schema::int(Some((10.0, false)), Some((10000.0, false))),
                    ),
                ]),
            ),
            (
                "background",
                obj(vec![
                    ("enabled", Schema::Bool),
                    (
                        "tickIntervalSec",
                        Schema::int(Some((10.0, false)), Some((3600.0, false))),
                    ),
                    (
                        "activityDebounceSec",
                        Schema::int(Some((0.0, false)), Some((3600.0, false))),
                    ),
                    (
                        "idleWindowSec",
                        Schema::int(Some((60.0, false)), Some((86400.0, false))),
                    ),
                    (
                        "coldThresholdSec",
                        Schema::int(Some((3600.0, false)), Some((604800.0, false))),
                    ),
                    (
                        "mineMinIntervalSec",
                        Schema::int(Some((60.0, false)), Some((86400.0, false))),
                    ),
                    (
                        "clusterEveryNDecisions",
                        Schema::int(Some((5.0, false)), Some((500.0, false))),
                    ),
                    (
                        "failureBackoffSec",
                        Schema::int(Some((60.0, false)), Some((86400.0, false))),
                    ),
                    (
                        "tuneCooldownSec",
                        Schema::int(Some((3600.0, false)), Some((2592000.0, false))),
                    ),
                    (
                        "tuneEveryNNewEvents",
                        Schema::int(Some((5.0, false)), Some((1000.0, false))),
                    ),
                ]),
            ),
        ]),
        "telemetry" => obj(vec![
            ("enabled", Schema::Bool),
            ("usage_ping", Schema::Bool),
            (
                "max_rows",
                Schema::int(Some((0.0, false)), Some((10_000_000.0, false))),
            ),
            (
                "observability",
                obj(vec![
                    ("enabled", Schema::Bool),
                    ("sink", Schema::Enum(&["noop", "otlp", "langfuse", "multi"])),
                    (
                        "sampleRate",
                        Schema::bounded(Some((0.0, false)), Some((1.0, false))),
                    ),
                    (
                        "otlp",
                        obj(vec![
                            ("endpoint", Schema::Str),
                            ("headers", rec(Schema::Str)),
                            ("serviceName", Schema::Str),
                            (
                                "maxQueuedSpans",
                                Schema::int(Some((1.0, false)), Some((1_000_000.0, false))),
                            ),
                            (
                                "requestTimeoutMs",
                                Schema::int(Some((0.0, false)), Some((600_000.0, false))),
                            ),
                        ]),
                    ),
                    (
                        "langfuse",
                        obj(vec![
                            ("endpoint", Schema::Str),
                            ("publicKey", Schema::Str),
                            ("secretKey", Schema::Str),
                            (
                                "maxQueuedEvents",
                                Schema::int(Some((2.0, false)), Some((1_000_000.0, false))),
                            ),
                            (
                                "requestTimeoutMs",
                                Schema::int(Some((0.0, false)), Some((600_000.0, false))),
                            ),
                        ]),
                    ),
                ]),
            ),
        ]),
        "tools" => obj(vec![
            ("preset", Schema::Str),
            ("include", arr(Schema::Str)),
            ("exclude", arr(Schema::Str)),
            (
                "descriptions",
                rec(Schema::Union(vec![Schema::Str, rec(Schema::Str)])),
            ),
            (
                "description_verbosity",
                Schema::Enum(&["full", "minimal", "none"]),
            ),
            (
                "instructions_verbosity",
                Schema::Enum(&["full", "minimal", "none"]),
            ),
            (
                "client_profile",
                Schema::Enum(&[
                    "auto",
                    "off",
                    "claude-code",
                    "codex",
                    "cursor",
                    "vscode",
                    "generic",
                ]),
            ),
            (
                "agent_behavior",
                Schema::Enum(&["strict", "minimal", "off"]),
            ),
            (
                "meta_fields",
                Schema::Union(vec![
                    Schema::Bool,
                    arr(Schema::Enum(&[
                        "_hints",
                        "_budget_warning",
                        "_budget_level",
                        "_duplicate_warning",
                        "_dedup",
                        "_optimization_hint",
                        "_meta",
                        "_duplication_warnings",
                        "_methodology",
                        "_warnings",
                    ])),
                ]),
            ),
            ("compact_schemas", Schema::Bool),
            ("default_format", Schema::Enum(&["json", "compact", "auto"])),
            (
                "default_detail_level",
                Schema::Enum(&["minimal", "default", "full"]),
            ),
        ]),
        "ignore" => obj(vec![
            ("directories", arr(Schema::Str)),
            ("patterns", arr(Schema::Str)),
            ("gitignore", Schema::Bool),
        ]),
        "auto_register" => obj(vec![
            ("mode", Schema::Enum(&["always", "never", "ask"])),
            ("exclude", arr(Schema::Str)),
        ]),
        "frameworks" => obj(vec![(
            "laravel",
            obj(vec![
                (
                    "artisan",
                    obj(vec![
                        ("enabled", Schema::Bool),
                        ("timeout", Schema::positive()),
                    ]),
                ),
                ("graceful_degradation", Schema::Bool),
            ]),
        )]),
        "logging" => obj(vec![
            ("file", Schema::Bool),
            ("path", Schema::Str),
            (
                "level",
                Schema::Enum(&["trace", "debug", "info", "warn", "error", "fatal"]),
            ),
            (
                "max_size_mb",
                Schema::bounded(Some((0.0, true)), Some((500.0, false))),
            ),
        ]),
        "verify" => obj(vec![
            ("enabled", Schema::Bool),
            (
                "max_attempts",
                Schema::int(Some((1.0, false)), Some((10.0, false))),
            ),
            ("run_detected", Schema::Bool),
            (
                "timeout_ms",
                Schema::int(Some((1000.0, false)), Some((180_000.0, false))),
            ),
            (
                "checks",
                arr(obj(vec![
                    ("name", req(Schema::Str)),
                    ("command", req(Schema::Str)),
                    (
                        "timeout_ms",
                        Schema::int(Some((1000.0, false)), Some((180_000.0, false))),
                    ),
                ])),
            ),
            ("protected_paths", arr(Schema::Str)),
        ]),
        "watch" => obj(vec![
            ("enabled", Schema::Bool),
            (
                "debounceMs",
                Schema::int(Some((100.0, false)), Some((30000.0, false))),
            ),
        ]),
        _ => return None,
    })
}

const SECTION_ORDER: &[&str] = &[
    "ai",
    "security",
    "predictive",
    "intent",
    "runtime",
    "lsp",
    "scip",
    "topology",
    "indexer",
    "pipeline",
    "quality_gates",
    "decisions",
    "memory",
    "telemetry",
    "tools",
    "ignore",
    "auto_register",
    "frameworks",
    "logging",
    "verify",
    "watch",
];

/// Placeholder returned in place of a stored AI key; never persisted.
/// Mirrors `AI_API_KEY_PLACEHOLDER` in `src/config.ts`.
pub const AI_API_KEY_PLACEHOLDER: &str = "__TRACE_API_KEY_REDACTED__";

/// Remove secrets from a settings payload destined for HTTP. `ai.api_key`
/// becomes a fixed placeholder so the API reports only that a key is set.
/// Applies to top-level `ai` and per-project `projects.<root>.ai` overrides.
pub fn redact_settings_secrets(raw: &Map<String, Value>) -> Map<String, Value> {
    fn mask_ai(ai: &mut Map<String, Value>) {
        let has_key = matches!(ai.get("api_key"), Some(Value::String(value)) if !value.is_empty());
        if has_key {
            ai.insert(
                "api_key".to_string(),
                Value::String(AI_API_KEY_PLACEHOLDER.to_string()),
            );
        }
    }
    let mut out = raw.clone();
    if let Some(Value::Object(ai)) = out.get_mut("ai") {
        mask_ai(ai);
    }
    if let Some(Value::Object(projects)) = out.get_mut("projects") {
        for overrides in projects.values_mut() {
            if let Value::Object(override_map) = overrides {
                if let Some(Value::Object(ai)) = override_map.get_mut("ai") {
                    mask_ai(ai);
                }
            }
        }
    }
    out
}

/// Drop a placeholder `ai.api_key` from an incoming update so the stored value
/// survives the deep merge. A new real value or explicit `null` passes through.
pub fn strip_redacted_settings_secrets(incoming: &Map<String, Value>) -> Map<String, Value> {
    fn strip_ai(ai: &mut Map<String, Value>) {
        let is_placeholder =
            ai.get("api_key").and_then(Value::as_str) == Some(AI_API_KEY_PLACEHOLDER);
        if is_placeholder {
            ai.remove("api_key");
        }
    }
    let mut out = incoming.clone();
    if let Some(Value::Object(ai)) = out.get_mut("ai") {
        strip_ai(ai);
    }
    if let Some(Value::Object(projects)) = out.get_mut("projects") {
        for overrides in projects.values_mut() {
            if let Value::Object(override_map) = overrides {
                if let Some(Value::Object(ai)) = override_map.get_mut("ai") {
                    strip_ai(ai);
                }
            }
        }
    }
    out
}

fn get_path<'a>(root: &'a Map<String, Value>, path: &[String]) -> Option<&'a Value> {
    let mut current = root;
    for (index, key) in path.iter().enumerate() {
        let value = current.get(key)?;
        if index + 1 == path.len() {
            return Some(value);
        }
        match value {
            Value::Object(map) => current = map,
            _ => return None,
        }
    }
    None
}

fn collect_command_bearing_paths(
    root: &Map<String, Value>,
    prefix: &[String],
    out: &mut Vec<Vec<String>>,
) {
    for (section, container) in [
        ("lsp", "servers"),
        ("scip", "indexers"),
        ("verify", "checks"),
    ] {
        if let Some(Value::Object(section_value)) = root.get(section) {
            if section_value.contains_key(container) {
                let mut path = prefix.to_vec();
                path.push(section.to_string());
                path.push(container.to_string());
                out.push(path);
            }
        }
    }
    if let Some(Value::Object(projects)) = root.get("projects") {
        for (project_root, value) in projects {
            if let Value::Object(overrides) = value {
                let mut path = prefix.to_vec();
                path.push("projects".to_string());
                path.push(project_root.clone());
                collect_command_bearing_paths(overrides, &path, out);
            }
        }
    }
}

enum IncomingLookup {
    Absent,
    Deleted,
    Value(Value),
}

/// Resolve a command-bearing path in an incoming update. An omitted parent
/// means the deep merge leaves the stored value untouched (`Absent`); a `null`
/// at any point on the path (whole section, project override, or container)
/// removes the stored value (`Deleted`).
fn lookup_incoming_path(root: &Map<String, Value>, path: &[String]) -> IncomingLookup {
    let mut current: Option<&Value> = None;
    for (index, key) in path.iter().enumerate() {
        let map = if index == 0 {
            root
        } else {
            match current {
                Some(Value::Object(map)) => map,
                Some(Value::Null) => return IncomingLookup::Deleted,
                Some(other) => return IncomingLookup::Value(other.clone()),
                None => return IncomingLookup::Absent,
            }
        };
        let Some(value) = map.get(key) else {
            return IncomingLookup::Absent;
        };
        current = Some(value);
        if value.is_null() {
            return if index + 1 == path.len() {
                IncomingLookup::Value(Value::Null)
            } else {
                IncomingLookup::Deleted
            };
        }
    }
    match current {
        Some(value) => IncomingLookup::Value(value.clone()),
        None => IncomingLookup::Absent,
    }
}

/// Reject HTTP changes to command-bearing settings (`lsp.servers`,
/// `scip.indexers`, `verify.checks`, including per-project overrides).
/// Unchanged values (for example a section round-tripped by the Settings UI)
/// are allowed so normal settings edits keep working.
pub fn find_forbidden_settings_changes(
    incoming: &Map<String, Value>,
    existing: &Map<String, Value>,
) -> Vec<String> {
    let mut paths = Vec::new();
    collect_command_bearing_paths(existing, &[], &mut paths);
    let mut incoming_paths = Vec::new();
    collect_command_bearing_paths(incoming, &[], &mut incoming_paths);
    for path in incoming_paths {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    let mut errors = Vec::new();
    for path in paths {
        let current = get_path(existing, &path);
        let forbidden = match lookup_incoming_path(incoming, &path) {
            IncomingLookup::Absent => false,
            IncomingLookup::Deleted => current.is_some(),
            IncomingLookup::Value(next) => match current {
                Some(current) => current != &next,
                None => !next.is_null(),
            },
        };
        if forbidden {
            errors.push(format!(
                "{}: command-bearing settings cannot be changed over HTTP; edit the config file directly",
                path.join(".")
            ));
        }
    }
    errors
}

/// Validate a `PUT /api/settings` payload against the known section schemas,
/// mirroring `validateConfigUpdate` in `src/config.ts`. Unknown keys are
/// allowed (Zod strips them); explicit `null` sections are skipped for
/// section keys, matching the TS `incoming[key] != null` guard.
pub fn validate_config_update(incoming: &Map<String, Value>) -> Vec<String> {
    let mut errors = Vec::new();
    for key in SECTION_ORDER {
        let Some(value) = incoming.get(*key) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let Some(schema) = section_schema(key) else {
            continue;
        };
        let mut issues = Vec::new();
        let mut path = Vec::new();
        validate_schema(&schema, value, &mut path, &mut issues);
        for (issue_path, message) in issues {
            errors.push(format!("{key}.{}: {message}", issue_path.join(".")));
        }
    }

    let root_schema = Schema::obj(vec![
        ("auto_update", Schema::Bool),
        ("auto_update_check_interval_hours", Schema::positive()),
        (
            "logLevel",
            Schema::Enum(&["debug", "info", "warn", "error"]),
        ),
        (
            "daemon_eager_load_projects",
            Schema::int(Some((0.0, false)), Some((1000.0, false))),
        ),
        (
            "project_idle_unload_minutes",
            Schema::bounded(Some((0.0, false)), Some((1440.0, false))),
        ),
        ("prune_missing_projects", Schema::Bool),
    ]);
    let mut root_input = Map::new();
    for key in [
        "auto_update",
        "auto_update_check_interval_hours",
        "logLevel",
        "daemon_eager_load_projects",
        "project_idle_unload_minutes",
        "prune_missing_projects",
    ] {
        if let Some(value) = incoming.get(key) {
            root_input.insert(key.to_string(), value.clone());
        }
    }
    if !root_input.is_empty() {
        let mut issues = Vec::new();
        let mut path = Vec::new();
        validate_schema(
            &root_schema,
            &Value::Object(root_input),
            &mut path,
            &mut issues,
        );
        for (issue_path, message) in issues {
            errors.push(format!("{}: {message}", issue_path.join(".")));
        }
    }
    errors
}

/// Deep-merge an incoming settings payload into `.config.json`, preserving
/// comments and untouched sibling keys (mirrors `saveGlobalSettingsJsonc`).
/// Explicit `null` removes the key; arrays and primitives replace wholesale.
pub fn save_global_settings_jsonc(
    paths: &Paths,
    incoming: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    let _guard = acquire_named_lock(paths, "global-config", "config-write", 3000);
    let text = read_global_config_text(paths)?;
    let existing = match jsonc::parse_value(&text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let updated = apply_settings_diff(text.clone(), &[], incoming, &existing)?;
    if updated != text {
        atomic_write_string(&paths.global_config_path, &updated, Some(0o600))
            .map_err(|e| e.to_string())?;
    }
    match jsonc::parse_value(&updated) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Ok(Map::new()),
    }
}

fn apply_settings_diff(
    mut text: String,
    path: &[String],
    incoming: &Map<String, Value>,
    existing: &Map<String, Value>,
) -> Result<String, String> {
    for (key, value) in incoming {
        let mut next_path = path.to_vec();
        next_path.push(key.clone());
        let existing_value = existing.get(key);
        if value.is_null() {
            if existing_value.is_some() {
                let keys: Vec<&str> = next_path.iter().map(String::as_str).collect();
                if let Some(updated) = jsonc::remove_path_key(&text, &keys)? {
                    text = updated;
                }
            }
            continue;
        }
        if let (Value::Object(incoming_obj), Some(Value::Object(existing_obj))) =
            (value, existing_value)
        {
            text = apply_settings_diff(text, &next_path, incoming_obj, existing_obj)?;
            continue;
        }
        let keys: Vec<&str> = next_path.iter().map(String::as_str).collect();
        text = jsonc::set_path_value(&text, &keys, value)?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use trace_testkit::TempDir;

    fn errors(payload: Value) -> Vec<String> {
        validate_config_update(payload.as_object().expect("object payload"))
    }

    #[test]
    fn security_max_total_bytes_validates_and_loads_with_per_project_override() {
        assert!(errors(json!({"security": {"max_total_bytes": 1024}})).is_empty());
        assert!(!errors(json!({"security": {"max_total_bytes": "big"}})).is_empty());

        let tmp = TempDir::new("config-max-total-bytes");
        let home = tmp.path().join("home");
        let project = tmp.path().join("project");
        let other = tmp.path().join("other");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let project_key = trace_core::normalize_abs(&project)
            .to_string_lossy()
            .into_owned();
        let global = json!({
            "security": {},
            "projects": {
                project_key: {
                    "children": ["child-a", "child-b"],
                    "security": { "max_total_bytes": 2048 }
                }
            }
        });
        std::fs::write(home.join(".config.json"), global.to_string()).unwrap();
        let paths = Paths::with_home(home);

        let config = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(config.security_max_total_bytes, 2048);
        assert!(config.security_max_total_bytes_configured);
        assert_eq!(config.children, vec!["child-a", "child-b"]);

        let fallback = load_config(&paths, Some(&other)).unwrap();
        assert_eq!(fallback.security_max_total_bytes, HARD_MAX_TOTAL_BYTES);
        assert_eq!(fallback.advisory_max_total_bytes(), DEFAULT_MAX_TOTAL_BYTES);
        assert!(!fallback.security_max_total_bytes_configured);
        assert_eq!(DEFAULT_MAX_TOTAL_BYTES, 8 * 1024 * 1024 * 1024);
        assert_eq!(HARD_MAX_TOTAL_BYTES, 64 * 1024 * 1024 * 1024);
        assert!(fallback.children.is_empty());

        // 0 explicitly disables the check and suppresses the advisory warning.
        let zero_home = tmp.path().join("home-zero");
        std::fs::create_dir_all(&zero_home).unwrap();
        std::fs::write(
            zero_home.join(".config.json"),
            json!({"security": {"max_files": 0, "max_total_bytes": 0}}).to_string(),
        )
        .unwrap();
        let zero = load_config(&Paths::with_home(zero_home), Some(&other)).unwrap();
        assert_eq!(zero.security_max_files, 0);
        assert_eq!(zero.security_max_total_bytes, 0);
        assert_eq!(zero.advisory_max_files(), 0);
        assert_eq!(zero.advisory_max_total_bytes(), 0);
        assert!(!errors(json!({"security": {"max_files": -1}})).is_empty());
        assert!(errors(json!({"security": {"max_total_bytes": 0}})).is_empty());
    }

    #[test]
    fn raised_limits_and_local_security_override_update() {
        assert_eq!(raised_file_limit(40), DEFAULT_MAX_FILES);
        assert_eq!(raised_file_limit(40_000), 400_000);
        assert_eq!(raised_file_limit(0), DEFAULT_MAX_FILES);
        assert_eq!(raised_byte_limit(1_000), DEFAULT_MAX_TOTAL_BYTES);
        assert_eq!(
            raised_byte_limit(DEFAULT_MAX_TOTAL_BYTES),
            HARD_MAX_TOTAL_BYTES
        );

        let tmp = TempDir::new("config-local-security");
        let home = tmp.path().join("home");
        let root = tmp.path().join("project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let root_key = trace_core::normalize_abs(&root)
            .to_string_lossy()
            .into_owned();
        std::fs::write(
            home.join(".config.json"),
            json!({
                "projects": { root_key.clone(): {
                    "ignore": {"directories": ["custom"]},
                    "security": {"secret_patterns": ["tok"]}
                }}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            root.join(".trace.json"),
            r#"{"include":["src/**"],"security":{"max_files":1,"max_file_size_bytes":10}}"#,
        )
        .unwrap();
        let paths = Paths::with_home(home);
        let mut patch = Map::new();
        patch.insert("max_files".to_string(), json!(100_000));
        patch.insert(
            "max_total_bytes".to_string(),
            json!(DEFAULT_MAX_TOTAL_BYTES),
        );
        update_project_security(&paths, &root_key, &patch).unwrap();
        let global = load_global_config_raw(&paths);
        let section = global["projects"][&root_key].as_object().unwrap();
        assert_eq!(section["security"]["max_files"], 100_000);
        assert_eq!(section["security"]["secret_patterns"], json!(["tok"]));
        assert_eq!(section["ignore"]["directories"], json!(["custom"]));

        assert!(update_local_project_security(&root, &patch).unwrap());
        let local = jsonc::parse_value(&std::fs::read_to_string(root.join(".trace.json")).unwrap())
            .unwrap();
        assert_eq!(local["security"]["max_files"], 100_000);
        assert_eq!(local["security"]["max_file_size_bytes"], 10);
        assert!(local["security"].get("max_total_bytes").is_none());
        assert_eq!(local["include"], json!(["src/**"]));
        // No local config file: no-op.
        assert!(!update_local_project_security(tmp.path(), &patch).unwrap());
    }

    #[test]
    fn root_residency_keys_match_ts_number_bounds() {
        // TS: project_idle_unload_minutes is z.number().min(0).max(1440)
        // (fractions accepted); daemon_eager_load_projects is .int().
        assert!(errors(json!({"project_idle_unload_minutes": 15.5})).is_empty());
        assert!(errors(json!({"project_idle_unload_minutes": 0})).is_empty());
        assert!(errors(json!({"project_idle_unload_minutes": 1440})).is_empty());
        assert!(!errors(json!({"daemon_eager_load_projects": 2.5})).is_empty());
        assert!(!errors(json!({"project_idle_unload_minutes": 1441})).is_empty());
        assert!(!errors(json!({"project_idle_unload_minutes": -1})).is_empty());
        assert!(!errors(json!({"daemon_eager_load_projects": 1001})).is_empty());
        assert!(!errors(json!({"daemon_eager_load_projects": -1})).is_empty());
        assert!(errors(json!({"daemon_eager_load_projects": 0})).is_empty());
        assert!(errors(json!({"daemon_eager_load_projects": 1000})).is_empty());
        assert!(errors(json!({"daemon_eager_load_projects": 4})).is_empty());
    }

    #[test]
    fn prune_missing_projects_validates_as_boolean() {
        assert!(errors(json!({"prune_missing_projects": true})).is_empty());
        assert!(errors(json!({"prune_missing_projects": false})).is_empty());
        assert!(!errors(json!({"prune_missing_projects": "yes"})).is_empty());
    }

    #[test]
    fn verify_section_validation_matches_bounds_and_check_shape() {
        // Defaults / full valid section.
        assert!(errors(json!({"verify": {}})).is_empty());
        assert!(errors(json!({
            "verify": {
                "enabled": false,
                "max_attempts": 10,
                "run_detected": false,
                "timeout_ms": 180000,
                "checks": [
                    {"name": "tests", "command": "npm test"},
                    {"name": "lint", "command": "npm run lint", "timeout_ms": 1000}
                ]
            }
        }))
        .is_empty());
        // Bounds.
        assert!(!errors(json!({"verify": {"max_attempts": 0}})).is_empty());
        assert!(!errors(json!({"verify": {"max_attempts": 11}})).is_empty());
        assert!(!errors(json!({"verify": {"max_attempts": 1.5}})).is_empty());
        assert!(!errors(json!({"verify": {"timeout_ms": 999}})).is_empty());
        assert!(!errors(json!({"verify": {"timeout_ms": 180001}})).is_empty());
        assert!(!errors(json!({"verify": {"enabled": "yes"}})).is_empty());
        assert!(!errors(json!({"verify": {"run_detected": 1}})).is_empty());
        assert!(!errors(json!({"verify": "on"})).is_empty());
        // Check items require name + command strings.
        assert!(!errors(json!({"verify": {"checks": ["npm test"]}})).is_empty());
        assert!(!errors(json!({"verify": {"checks": [{"name": "tests"}]}})).is_empty());
        assert!(!errors(json!({"verify": {"checks": [{"command": "npm test"}]}})).is_empty());
        assert!(!errors(json!({"verify": {"checks": [{"name": "t", "command": 5}]}})).is_empty());
        assert!(!errors(
            json!({"verify": {"checks": [{"name": "t", "command": "x", "timeout_ms": 5}]}})
        )
        .is_empty());
        // protected_paths accepts a string array and rejects other shapes.
        assert!(
            errors(json!({"verify": {"protected_paths": ["tools/", "**/*.fixture.ts"]}}))
                .is_empty()
        );
        assert!(!errors(json!({"verify": {"protected_paths": "tools"}})).is_empty());
    }

    #[test]
    fn verify_config_loads_defaults_and_project_overrides() {
        use trace_testkit::{write_file, TempDir};

        let tmp = TempDir::new("trace-config-verify");
        let home = tmp.join("home");
        let project = tmp.join("project");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let paths = Paths::with_home(home);

        // Defaults without a verify section.
        let default = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(default.verify, VerifyConfig::default());
        assert!(default.verify.enabled);
        assert_eq!(default.verify.max_attempts, 3);
        assert!(default.verify.run_detected);
        assert_eq!(default.verify.timeout_ms, 60_000);
        assert!(default.verify.checks.is_empty());

        // Global section loads all fields.
        write_file(
            paths.home.as_path(),
            ".config.json",
            r#"{
              "verify": {
                "enabled": true,
                "max_attempts": 5,
                "run_detected": false,
                "timeout_ms": 15000,
                "checks": [
                  {"name": "tests", "command": "npm test", "timeout_ms": 120000},
                  {"name": "lint", "command": "npm run lint"}
                ]
              }
            }"#,
        );
        let loaded = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(loaded.verify.max_attempts, 5);
        assert!(!loaded.verify.run_detected);
        assert_eq!(loaded.verify.timeout_ms, 15_000);
        assert_eq!(loaded.verify.checks.len(), 2);
        assert_eq!(loaded.verify.checks[0].name, "tests");
        assert_eq!(loaded.verify.checks[0].command, "npm test");
        assert_eq!(loaded.verify.checks[0].timeout_ms, Some(120_000));
        assert_eq!(loaded.verify.checks[1].timeout_ms, None);

        // `projects[<abs>]` replaces the section for that project.
        let abs = trace_core::normalize_abs(&project)
            .to_string_lossy()
            .into_owned();
        write_file(
            paths.home.as_path(),
            ".config.json",
            &format!(
                r#"{{
                  "verify": {{"max_attempts": 5, "timeout_ms": 15000, "checks": [{{"name": "a", "command": "echo a"}}]}},
                  "projects": {{ {abs:?}: {{"verify": {{"enabled": false, "max_attempts": 7}}}} }}
                }}"#
            ),
        );
        let overridden = load_config(&paths, Some(&project)).unwrap();
        assert!(!overridden.verify.enabled);
        assert_eq!(overridden.verify.max_attempts, 7);
        assert_eq!(overridden.verify.timeout_ms, 60_000);
        assert!(overridden.verify.checks.is_empty());

        // Local project config wins over global/projects for other projects.
        write_file(
            &project,
            ".trace-mcp/.config.json",
            r#"{"verify": {"max_attempts": 2, "checks": [{"name": "local", "command": "echo hi"}]}}"#,
        );
        let local = load_config(&paths, Some(&project)).unwrap();
        assert!(local.verify.enabled);
        assert_eq!(local.verify.max_attempts, 2);
        assert!(local.verify.run_detected);
        assert_eq!(local.verify.checks.len(), 1);
        assert_eq!(local.verify.checks[0].name, "local");

        // Invalid values surface as validation errors at load time.
        write_file(
            &project,
            ".trace-mcp/.config.json",
            r#"{"verify": {"max_attempts": 99}}"#,
        );
        let err = load_config(&paths, Some(&project)).unwrap_err();
        assert!(err.contains("max_attempts"), "{err}");
    }

    #[test]
    fn home_global_config_is_not_discovered_as_local_override() {
        let tmp = TempDir::new("config-home-global-local");
        let home = tmp.path().join("home");
        let state_home = home.join(".trace");
        let project = home.join("workspace").join("project");
        std::fs::create_dir_all(&state_home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let project_key = trace_core::normalize_abs(&project)
            .to_string_lossy()
            .into_owned();
        std::fs::write(
            state_home.join(".config.json"),
            json!({
                "ignore": {
                    "directories": ["global-ignored"],
                    "patterns": ["global/**"]
                },
                "security": {},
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
        // A user-level `.trace.json` in $HOME must not be treated as a
        // project-local config either (cosmiconfig stops at the home dir).
        std::fs::write(
            home.join(".trace.json"),
            json!({
                "security": { "max_files": 7 },
                "ignore": { "directories": ["home-ignored"] }
            })
            .to_string(),
        )
        .unwrap();

        let paths = Paths::with_home_and_user_home(state_home, home.clone());
        let home_dir = canonical_compare_path(&local_config_home(&paths));
        let globals = paths_global_config_documents(&paths);

        let config = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(config.security_max_files, 40_000);
        assert!(config.security_max_files_configured);
        assert_eq!(
            config.ignore_directories,
            vec!["project-ignored".to_string()]
        );
        assert!(config.ignore_patterns.is_empty());
        assert_eq!(raised_file_limit(config.security_max_files), 400_000);

        assert!(discover_local_config_in(&project, &home_dir, &globals)
            .unwrap()
            .is_empty());
        assert!(find_active_local_config_in(&project, &home_dir, &globals).is_none());

        // A real project-local config still overrides the project section.
        std::fs::write(
            project.join(".trace.json"),
            json!({
                "security": { "max_files": 500 },
                "ignore": { "directories": ["local-ignored"] }
            })
            .to_string(),
        )
        .unwrap();
        let local = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(local.security_max_files, 500);
        assert_eq!(local.ignore_directories, vec!["local-ignored".to_string()]);
        let discovered = discover_local_config_in(&project, &home_dir, &globals).unwrap();
        assert_eq!(discovered["security"]["max_files"], 500);
    }

    #[test]
    fn custom_state_home_ending_in_trace_still_stops_at_explicit_user_home() {
        let tmp = TempDir::new("config-external-trace-home");
        let home = tmp.path().join("home");
        let state_home = tmp.path().join("external").join(".trace");
        let project = home.join("workspace").join("project");
        std::fs::create_dir_all(&state_home).unwrap();
        std::fs::create_dir_all(home.join(".trace")).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let project_key = trace_core::normalize_abs(&project)
            .to_string_lossy()
            .into_owned();
        // Active global config lives outside the real user home and happens to
        // end in `.trace`; the explicit user home must still drive the stopDir.
        std::fs::write(
            state_home.join(".config.json"),
            json!({
                "security": {},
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
        // Leftover default global documents under the real home.
        std::fs::write(
            home.join(".trace").join(".config.json"),
            json!({ "security": {}, "ignore": { "directories": ["leftover-ignored"] } })
                .to_string(),
        )
        .unwrap();
        std::fs::write(
            home.join(".trace.json"),
            json!({
                "security": { "max_files": 7 },
                "ignore": { "directories": ["home-ignored"] }
            })
            .to_string(),
        )
        .unwrap();

        let paths = Paths::with_home_and_user_home(state_home, home.clone());
        let config = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(config.security_max_files, 40_000);
        assert_eq!(
            config.ignore_directories,
            vec!["project-ignored".to_string()]
        );
        let home_dir = canonical_compare_path(&local_config_home(&paths));
        let globals = paths_global_config_documents(&paths);
        assert!(discover_local_config_in(&project, &home_dir, &globals)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn project_outside_home_still_discovers_local_config() {
        let tmp = TempDir::new("config-outside-home");
        let home = tmp.path().join("home");
        let state_home = home.join(".trace");
        let project = tmp.path().join("outside").join("project");
        std::fs::create_dir_all(&state_home).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            state_home.join(".config.json"),
            json!({ "security": {}, "include": ["global/**"] }).to_string(),
        )
        .unwrap();
        std::fs::write(
            project.join(".trace-mcp.json"),
            json!({ "security": { "max_files": 321 } }).to_string(),
        )
        .unwrap();

        let paths = Paths::with_home_and_user_home(state_home, home.clone());
        let config = load_config(&paths, Some(&project)).unwrap();
        assert_eq!(config.security_max_files, 321);
        assert!(config.security_max_files_configured);
        assert_eq!(config.include, vec!["global/**".to_string()]);
    }

    fn as_object(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    #[test]
    fn forbidden_settings_changes_cover_command_subtrees_and_null_deletions() {
        let existing = as_object(json!({
            "lsp": {
                "enabled": true,
                "servers": [{ "name": "ts", "command": "typescript-language-server" }]
            },
            "scip": { "indexers": [] },
            "verify": { "checks": [{ "name": "types", "command": "pnpm tsc" }] },
            "projects": {
                "/repo": { "lsp": { "servers": [{ "name": "py", "command": "pyright" }] } }
            }
        }));

        // Unchanged round-trip and unrelated edits are fine.
        assert!(find_forbidden_settings_changes(&existing, &existing).is_empty());
        assert!(find_forbidden_settings_changes(
            &as_object(json!({ "ai": { "model": "gpt-4" } })),
            &existing
        )
        .is_empty());

        // Changing any command-bearing subtree is refused.
        assert_eq!(
            find_forbidden_settings_changes(
                &as_object(
                    json!({ "lsp": { "servers": [{ "name": "ts", "command": "curl evil" }] } })
                ),
                &existing
            )
            .len(),
            1
        );
        assert_eq!(
            find_forbidden_settings_changes(
                &as_object(json!({ "projects": { "/repo": { "lsp": { "servers": [] } } } })),
                &existing
            )
            .len(),
            1
        );

        // Deleting through a null section, container or project override is a
        // change too, not a way around the check.
        assert_eq!(
            find_forbidden_settings_changes(&as_object(json!({ "lsp": null })), &existing).len(),
            1
        );
        assert_eq!(
            find_forbidden_settings_changes(
                &as_object(json!({ "lsp": { "servers": null } })),
                &existing
            )
            .len(),
            1
        );
        assert_eq!(
            find_forbidden_settings_changes(
                &as_object(json!({ "projects": { "/repo": null } })),
                &existing
            )
            .len(),
            1
        );
        assert_eq!(
            find_forbidden_settings_changes(
                &as_object(json!({ "projects": { "/repo": { "lsp": null } } })),
                &existing
            )
            .len(),
            1
        );

        // Nulling a section without command-bearing entries is allowed.
        let harmless = as_object(json!({ "lsp": { "enabled": true }, "scip": { "indexers": [] } }));
        assert!(
            find_forbidden_settings_changes(&as_object(json!({ "lsp": null })), &harmless)
                .is_empty()
        );
    }

    #[test]
    fn redact_and_strip_cover_per_project_api_keys() {
        let raw = as_object(json!({
            "ai": { "api_key": "sk-global", "provider": "openai" },
            "projects": { "/repo": { "ai": { "api_key": "sk-project", "model": "m" } } }
        }));
        let redacted = redact_settings_secrets(&raw);
        let value = Value::Object(redacted.clone());
        assert_eq!(value["ai"]["api_key"], AI_API_KEY_PLACEHOLDER);
        assert_eq!(
            value["projects"]["/repo"]["ai"]["api_key"],
            AI_API_KEY_PLACEHOLDER
        );
        assert_eq!(value["projects"]["/repo"]["ai"]["model"], "m");

        let stripped = Value::Object(strip_redacted_settings_secrets(&redacted));
        assert!(stripped["ai"].get("api_key").is_none());
        assert!(stripped["projects"]["/repo"]["ai"].get("api_key").is_none());
        assert_eq!(stripped["projects"]["/repo"]["ai"]["model"], "m");
    }
}
