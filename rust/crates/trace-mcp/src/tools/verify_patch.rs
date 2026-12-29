// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `verify_patch` — delegated one-shot task workflow verifier.
//!
//! Loads a persisted task pack (`<data_dir>/task_packs/<packId>.json`), applies
//! the model's patch in an isolated temporary copy of the working tree, runs
//! the pack's (or configured/detected) checks with per-check timeouts, writes
//! the full check log to `<data_dir>/verify_logs/<packId>/attempt-<n>.log`,
//! and applies the same patch to the real workspace only when every check
//! passes, `apply_on_pass` is true, and all pack pre-image sha256 digests still
//! match. The real workspace is never touched during verification and failed
//! attempts never write to it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use trace_config::config::{load_config, VerifyConfig};
use trace_config::paths::Paths;
use trace_core::{Result, TraceError};

use crate::tools::navigation::{
    pack_is_automation_path, pack_is_restricted_path, pack_protected_check_kind,
    pack_protected_check_paths,
};
use crate::tools::{Tool, ToolContext};

const VERIFY_PATCH_DESCRIPTION: &str = "Apply a patch in an isolated copy, run detected/configured checks, and return compact results. Optionally applies to the workspace only if all checks pass.";

/// Hard ceiling for a single check (contract: default 60s, max 180s).
const MAX_CHECK_TIMEOUT_MS: u64 = 180_000;
/// Compact `failure` field cap (chars).
const FAILURE_CHARS: usize = 240;
/// How much raw output is scanned to choose failing lines (contract: 8 KiB).
const FAILURE_SCAN_BYTES: u64 = 8 * 1024;
/// Working-tree entries excluded from the isolated copy.
const COPY_EXCLUDES: &[&str] = &[
    ".git",
    "node_modules",
    "vendor",
    "target",
    "dist",
    ".next",
    ".trace-mcp",
];
/// Excluded top-level directories copied into the isolated tree so checks can
/// run. Never symlinked back into the live workspace: a check that writes
/// through a symlink must not mutate the real fixture.
const TOP_LEVEL_COPY_DIRS: &[&str] = &["node_modules", "vendor", "target", "dist"];
/// package.json scripts considered by conservative detection.
const PACKAGE_SCRIPTS: &[&str] = &["test", "lint", "typecheck", "build", "check"];
/// Substrings that identify a failing output line.
const FAILING_HINTS: &[&str] = &[
    "error",
    "fail",
    "panic",
    "exception",
    "assert",
    "expected",
    "unexpected",
    "cannot find",
    "not found",
    "syntaxerror",
    "referenceerror",
    "typeerror",
];

static VERIFY_LOCK: Mutex<()> = Mutex::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct VerifyPatchTool;

impl Tool for VerifyPatchTool {
    fn name(&self) -> &'static str {
        "verify_patch"
    }

    fn description(&self) -> &'static str {
        VERIFY_PATCH_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pack_id": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Task pack id returned by get_task_context mode:pack"
                },
                "patch": {
                    "type": "object",
                    "properties": {
                        "files": {
                            "type": "object",
                            "additionalProperties": {"type": "string"}
                        },
                        "edits": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "file": {"type": "string"},
                                    "old": {"type": "string"},
                                    "new": {"type": "string"}
                                },
                                "required": ["file", "old", "new"]
                            }
                        }
                    }
                },
                "apply_on_pass": {
                    "type": "boolean",
                    "description": "Apply the patch to the real workspace only if all checks pass (default false)"
                }
            },
            "required": ["pack_id", "patch"]
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = match args {
            Value::Object(map) => map,
            _ => {
                return Err(TraceError::InvalidInput(
                    "arguments must be an object".to_string(),
                ))
            }
        };
        let pack_id = args
            .get("pack_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| TraceError::InvalidInput("pack_id is required".to_string()))?;
        let patch = args
            .get("patch")
            .filter(|v| v.is_object())
            .ok_or_else(|| TraceError::InvalidInput("patch must be an object".to_string()))?;
        let apply_on_pass = match args.get("apply_on_pass") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(TraceError::InvalidInput(
                    "apply_on_pass must be a boolean".to_string(),
                ))
            }
        };
        let _guard = VERIFY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        run_verify_patch(ctx, pack_id, patch, apply_on_pass)
    }
}

// ── Main flow ──────────────────────────────────────────────────────────────

fn run_verify_patch(
    ctx: &ToolContext,
    pack_id: &str,
    patch_value: &Value,
    apply_on_pass: bool,
) -> Result<Value> {
    let vcfg = load_verify_config(&ctx.project_root);
    if !is_safe_pack_id(pack_id) {
        return Ok(error_response(
            pack_id,
            0,
            vcfg.max_attempts,
            "invalid pack_id",
        ));
    }

    let data_dir = trace_core::data_dir();
    let pack_path = data_dir.join("task_packs").join(format!("{pack_id}.json"));
    let pack_text = match fs::read_to_string(&pack_path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(error_response(
                pack_id,
                0,
                vcfg.max_attempts,
                "unknown pack",
            ))
        }
        Err(err) => {
            return Ok(error_response(
                pack_id,
                0,
                vcfg.max_attempts,
                &format!("cannot read pack: {err}"),
            ))
        }
    };
    let mut pack: Value = match serde_json::from_str::<Value>(&pack_text) {
        Ok(value) if value.is_object() => value,
        _ => {
            return Ok(error_response(
                pack_id,
                0,
                vcfg.max_attempts,
                "invalid pack",
            ))
        }
    };

    let max_attempts = pack_max_attempts(&pack, &vcfg);
    let attempt_key = pack_attempt_key(&pack);
    let attempts = pack_attempts(&pack);

    if !vcfg.enabled {
        return Ok(error_response(
            pack_id,
            attempts,
            max_attempts,
            "verification disabled",
        ));
    }

    if let Some(root) = pack.get("root").and_then(Value::as_str) {
        let pack_root = trace_core::normalize_abs(Path::new(root));
        if pack_root != ctx.project_root {
            return Ok(error_response(
                pack_id,
                attempts,
                max_attempts,
                "pack root mismatch",
            ));
        }
    }

    let last_path = data_dir
        .join("verify_logs")
        .join(pack_id)
        .join("last-result.json");
    if attempts >= max_attempts {
        let last = fs::read_to_string(&last_path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let last_failed = last
            .as_ref()
            .map(|value| value.get("ok").and_then(Value::as_bool) != Some(true))
            .unwrap_or(true);
        if last_failed {
            let mut payload = match last {
                Some(Value::Object(map)) => map,
                _ => {
                    let mut map = Map::new();
                    map.insert("ok".into(), Value::Bool(false));
                    map.insert("checks".into(), json!([]));
                    map.insert("changedFiles".into(), json!([]));
                    map
                }
            };
            payload.insert("ok".into(), Value::Bool(false));
            payload.insert("packId".into(), Value::String(pack_id.to_string()));
            payload.insert("attempt".into(), json!(attempts));
            payload.insert("maxAttempts".into(), json!(max_attempts));
            payload.insert("applied".into(), Value::Bool(false));
            payload.insert("exhausted".into(), Value::Bool(true));
            payload.insert("next".into(), json!("exhausted"));
            return Ok(Value::Object(payload));
        }
    }

    let pack_checks: Vec<Value> = pack
        .get("checks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let pack_paths = pack_file_paths(&pack);
    let extra_commands: Vec<String> = vcfg
        .checks
        .iter()
        .map(|check| check.command.clone())
        .collect();
    let protected_paths = pack_protected_check_paths(
        &pack_checks,
        &extra_commands,
        &vcfg.protected_paths,
        &ctx.project_root,
        &pack_paths,
    );
    let parsed = match parse_patch(patch_value, &pack, &ctx.project_root, &protected_paths) {
        Ok(parsed) => parsed,
        Err(message) => {
            return Ok(error_response(
                pack_id,
                attempts,
                max_attempts,
                &truncate_chars(&message, FAILURE_CHARS),
            ))
        }
    };

    let scratch = match ScratchDir::create(pack_id) {
        Ok(scratch) => scratch,
        Err(err) => {
            return Ok(error_response(
                pack_id,
                attempts,
                max_attempts,
                &format!("cannot create temp dir: {err}"),
            ))
        }
    };
    let touched: Vec<&str> = parsed
        .files
        .keys()
        .map(String::as_str)
        .chain(parsed.edits.iter().map(|edit| edit.file.as_str()))
        .collect();
    let sparse = is_php_lint_only(&pack, &vcfg, &ctx.project_root, &touched)
        .then(|| php_lint_files(&ctx.project_root, &touched))
        .flatten();
    let copied = match sparse {
        Some(files) => copy_files(&ctx.project_root, &scratch.tree, &files),
        None => copy_workspace(&ctx.project_root, &scratch.tree),
    };
    if let Err(err) = copied {
        return Ok(error_response(
            pack_id,
            attempts,
            max_attempts,
            &format!("copy failed: {err}"),
        ));
    }
    if let Err(message) = apply_patch_in_copy(&scratch.tree, &parsed) {
        return Ok(error_response(
            pack_id,
            attempts,
            max_attempts,
            &truncate_chars(&message, FAILURE_CHARS),
        ));
    }

    // Create-mode completeness: one patch must include every new pack file
    // (or the file already exists in the scratch tree). Validation error:
    // no checks run and the attempt counter is untouched.
    let missing = missing_new_files(&pack, &parsed, &scratch.tree);
    if !missing.is_empty() {
        let mut response = error_response(
            pack_id,
            attempts,
            max_attempts,
            &truncate_chars(
                &format!("missing new files: {}", missing.join(", ")),
                FAILURE_CHARS,
            ),
        );
        if let Some(obj) = response.as_object_mut() {
            obj.insert("missingFiles".into(), json!(missing));
        }
        return Ok(response);
    }

    // Compare against the real workspace: a sparse PHP-lint copy only holds
    // root-level and touched files, not linked subdirectory check files.
    if let Some(changed) = first_changed_check_source(&pack, &ctx.project_root) {
        let mut response = error_response(
            pack_id,
            attempts,
            max_attempts,
            &truncate_chars(
                &format!("check source changed since pack was built: {changed}"),
                FAILURE_CHARS,
            ),
        );
        if let Some(obj) = response.as_object_mut() {
            obj.insert("next".into(), json!("agent"));
        }
        return Ok(response);
    }

    let checks = match resolve_checks(&pack, &vcfg, &scratch.tree, &parsed.changed_files) {
        Ok(checks) => checks,
        Err(message) => {
            return Ok(error_response(
                pack_id,
                attempts,
                max_attempts,
                &truncate_chars(&message, FAILURE_CHARS),
            ))
        }
    };
    if checks.is_empty() {
        return Ok(error_response(pack_id, attempts, max_attempts, "no_checks"));
    }

    let attempt = attempts + 1;
    let log_dir = data_dir.join("verify_logs").join(pack_id);
    if let Err(err) = fs::create_dir_all(&log_dir) {
        return Ok(error_response(
            pack_id,
            attempts,
            max_attempts,
            &format!("cannot create log dir: {err}"),
        ));
    }
    let log_path = log_dir.join(format!("attempt-{attempt}.log"));
    let mut log = match File::create(&log_path) {
        Ok(file) => file,
        Err(err) => {
            return Ok(error_response(
                pack_id,
                attempts,
                max_attempts,
                &format!("cannot create log: {err}"),
            ))
        }
    };
    let _ = writeln!(
        log,
        "packId: {pack_id}\nattempt: {attempt}/{max_attempts}\nchecks: {}",
        checks.len()
    );

    let mut check_results: Vec<Value> = Vec::with_capacity(checks.len());
    let mut all_ok = true;
    for (index, check) in checks.iter().enumerate() {
        let outcome = run_check(check, &scratch.tree, &scratch.io, attempt, index, &mut log);
        if !outcome.ok {
            all_ok = false;
        }
        check_results.push(outcome.to_json());
    }

    let mut result = Map::new();
    result.insert("ok".into(), Value::Bool(all_ok));
    result.insert("packId".into(), Value::String(pack_id.to_string()));
    result.insert("attempt".into(), json!(attempt));
    result.insert("maxAttempts".into(), json!(max_attempts));
    result.insert("checks".into(), Value::Array(check_results));
    result.insert("changedFiles".into(), json!(parsed.changed_files));
    result.insert("applied".into(), Value::Bool(false));
    result.insert(
        "logRef".into(),
        Value::String(log_path.to_string_lossy().into_owned()),
    );

    if all_ok {
        if apply_on_pass {
            match apply_to_workspace(ctx, &pack, &parsed) {
                ApplyOutcome::Applied => {
                    result.insert("applied".into(), Value::Bool(true));
                    result.insert("next".into(), json!("done"));
                }
                ApplyOutcome::Stale => {
                    result.insert("ok".into(), Value::Bool(false));
                    result.insert("error".into(), json!("stale"));
                    result.insert("next".into(), json!("fix"));
                }
                ApplyOutcome::Failed(message) => {
                    result.insert("ok".into(), Value::Bool(false));
                    result.insert(
                        "error".into(),
                        Value::String(truncate_chars(&message, FAILURE_CHARS)),
                    );
                    result.insert("next".into(), json!("fix"));
                }
            }
        } else {
            result.insert("next".into(), json!("apply"));
        }
    } else if attempt >= max_attempts {
        result.insert("exhausted".into(), Value::Bool(true));
        result.insert("next".into(), json!("exhausted"));
    } else {
        result.insert("next".into(), json!("fix"));
    }

    persist_attempt(&pack_path, &mut pack, &attempt_key, attempt);
    if let Ok(text) = serde_json::to_string(&Value::Object(result.clone())) {
        let _ = write_atomic(&last_path, text.as_bytes());
    }

    Ok(Value::Object(result))
}

fn load_verify_config(project_root: &Path) -> VerifyConfig {
    let paths = Paths::resolve();
    match load_config(&paths, Some(project_root)) {
        Ok(config) => config.verify,
        Err(_) => VerifyConfig::default(),
    }
}

fn error_response(pack_id: &str, attempt: i64, max_attempts: i64, error: &str) -> Value {
    json!({
        "ok": false,
        "packId": pack_id,
        "attempt": attempt,
        "maxAttempts": max_attempts,
        "error": error,
        "applied": false,
        "next": "fix"
    })
}

// ── Pack parsing ───────────────────────────────────────────────────────────

fn is_safe_pack_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn pack_max_attempts(pack: &Value, config: &VerifyConfig) -> i64 {
    for key in ["maxAttempts", "max_attempts"] {
        if let Some(value) = pack.get(key).and_then(Value::as_i64) {
            if value >= 1 {
                return value;
            }
        }
    }
    config.max_attempts.max(1)
}

fn pack_attempt_key(pack: &Value) -> String {
    for key in ["attempts", "attemptCount", "attempt_count", "attempt"] {
        if pack.get(key).and_then(Value::as_i64).is_some() {
            return key.to_string();
        }
    }
    "attempts".to_string()
}

fn pack_attempts(pack: &Value) -> i64 {
    for key in ["attempts", "attemptCount", "attempt_count", "attempt"] {
        if let Some(value) = pack.get(key).and_then(Value::as_i64) {
            return value.max(0);
        }
    }
    0
}

fn persist_attempt(pack_path: &Path, pack: &mut Value, key: &str, attempt: i64) {
    if let Some(map) = pack.as_object_mut() {
        map.insert(key.to_string(), json!(attempt));
    }
    if let Ok(text) = serde_json::to_string_pretty(pack) {
        let _ = write_atomic(pack_path, format!("{text}\n").as_bytes());
    }
}

fn normalize_rel_path(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') || raw.starts_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn pack_allowed_paths(pack: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for key in ["allowedPaths", "allowed_paths", "allowed", "paths"] {
        if let Some(items) = pack.get(key).and_then(Value::as_array) {
            for item in items {
                if let Some(path) = item.as_str() {
                    if let Some(normalized) = normalize_rel_path(path) {
                        out.insert(normalized);
                    }
                }
            }
        }
    }
    match pack.get("files") {
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(path) = item.get("path").and_then(Value::as_str) {
                    if let Some(normalized) = normalize_rel_path(path) {
                        out.insert(normalized);
                    }
                }
            }
        }
        Some(Value::Object(map)) => {
            for path in map.keys() {
                if let Some(normalized) = normalize_rel_path(path) {
                    out.insert(normalized);
                }
            }
        }
        _ => {}
    }
    // Create-mode packs allow any safe new path under the project root.
    if pack
        .get("mode")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode.eq_ignore_ascii_case("create"))
    {
        out.insert("*".to_string());
    }
    out
}

fn pack_preimages(pack: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut push = |path: &str, status: Option<&str>, sha: Option<&str>| {
        if status == Some("new") {
            return;
        }
        let Some(sha) = sha.filter(|value| !value.is_empty()) else {
            return;
        };
        let Some(normalized) = normalize_rel_path(path) else {
            return;
        };
        out.push((normalized, sha.to_string()));
    };
    match pack.get("files") {
        Some(Value::Array(items)) => {
            for item in items {
                let path = item.get("path").and_then(Value::as_str);
                let status = item.get("status").and_then(Value::as_str);
                let sha = item
                    .get("sha256")
                    .or_else(|| item.get("sha_256"))
                    .and_then(Value::as_str);
                if let Some(path) = path {
                    push(path, status, sha);
                }
            }
        }
        Some(Value::Object(map)) => {
            for (path, entry) in map {
                let status = entry.get("status").and_then(Value::as_str);
                let sha = entry
                    .get("sha256")
                    .or_else(|| entry.get("sha_256"))
                    .and_then(Value::as_str);
                push(path, status, sha);
            }
        }
        _ => {}
    }
    out
}

// ── Patch parsing + validation ─────────────────────────────────────────────

struct EditOp {
    file: String,
    old: String,
    new: String,
}

struct ParsedPatch {
    files: BTreeMap<String, String>,
    edits: Vec<EditOp>,
    changed_files: Vec<String>,
    exclusive_paths: BTreeSet<String>,
}

fn pack_file_paths(pack: &Value) -> HashSet<String> {
    let mut out = HashSet::new();
    match pack.get("files") {
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(path) = item.get("path").and_then(Value::as_str) {
                    if let Some(norm) = normalize_rel_path(path) {
                        out.insert(norm);
                    }
                }
            }
        }
        Some(Value::Object(map)) => {
            for path in map.keys() {
                if let Some(norm) = normalize_rel_path(path) {
                    out.insert(norm);
                }
            }
        }
        _ => {}
    }
    out
}

/// First check-defining file whose content differs from the pack snapshot.
fn first_changed_check_source(pack: &Value, root: &Path) -> Option<String> {
    let sources = pack.get("checkSources")?.as_object()?;
    for (rel, expected) in sources {
        let expected = expected.as_str()?;
        let Some(norm) = normalize_rel_path(rel) else {
            continue;
        };
        let abs = root.join(norm.split('/').collect::<PathBuf>());
        let Ok(content) = fs::read(&abs) else {
            return Some(norm);
        };
        let text = String::from_utf8_lossy(&content);
        let mut hasher = Sha256::new();
        hasher.update(text.as_bytes());
        let digest = format!("{:x}", hasher.finalize());
        if digest != expected {
            return Some(norm);
        }
    }
    None
}

fn validate_patch_path(
    raw: &str,
    allowed: &BTreeSet<String>,
    root: &Path,
    protected: &BTreeSet<String>,
    create_mode: bool,
) -> std::result::Result<String, String> {
    let normalized = normalize_rel_path(raw).ok_or_else(|| format!("invalid path: {raw}"))?;
    if normalized != raw {
        return Err(format!("invalid path: {raw}"));
    }
    if normalized
        .split('/')
        .any(|part| part.eq_ignore_ascii_case(".git"))
    {
        return Err(format!("path not allowed: {raw}"));
    }
    if pack_is_restricted_path(&normalized) && !allowed.contains(&normalized) {
        return Err(format!("path not allowed: {raw}"));
    }
    if pack_is_automation_path(&normalized) {
        return Err(format!("path not allowed (automation dot-path): {raw}"));
    }
    if let Some(kind) = pack_protected_check_kind(&normalized, protected) {
        let exists = root
            .join(normalized.split('/').collect::<PathBuf>())
            .symlink_metadata()
            .is_ok();
        let scaffold = kind == "manifest" && create_mode && !exists;
        if !scaffold {
            return Err(if kind == "manifest" {
                format!("path defines the project checks and is read-only: {raw}")
            } else {
                format!("path defines the checks and is read-only: {raw}")
            });
        }
    }
    let explicitly_allowed = allowed.contains(&normalized);
    if !explicitly_allowed {
        if !allowed.contains("*") || pack_is_restricted_path(&normalized) {
            return Err(format!("path not allowed: {raw}"));
        }
        // A wildcard only covers *new* files; existing unlisted files stay denied.
        if root.join(&normalized).symlink_metadata().is_ok() {
            return Err(format!("path not allowed: {raw}"));
        }
    }
    Ok(normalized)
}

fn parse_patch(
    value: &Value,
    pack: &Value,
    root: &Path,
    protected: &BTreeSet<String>,
) -> std::result::Result<ParsedPatch, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "patch must be an object".to_string())?;
    let allowed = pack_allowed_paths(pack);
    let create_mode = pack
        .get("mode")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode.eq_ignore_ascii_case("create"));

    let mut files = BTreeMap::new();
    if let Some(files_value) = obj.get("files") {
        match files_value {
            Value::Null => {}
            Value::Object(map) => {
                for (raw_path, content) in map {
                    let path =
                        validate_patch_path(raw_path, &allowed, root, protected, create_mode)?;
                    let Some(text) = content.as_str() else {
                        return Err(format!("patch.files.{raw_path} must be a string"));
                    };
                    files.insert(path, text.to_string());
                }
            }
            _ => return Err("patch.files must be an object".to_string()),
        }
    }

    let mut edits = Vec::new();
    if let Some(edits_value) = obj.get("edits") {
        match edits_value {
            Value::Null => {}
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let Some(edit) = item.as_object() else {
                        return Err(format!("patch.edits.{index} must be an object"));
                    };
                    let raw_file = edit
                        .get("file")
                        .and_then(Value::as_str)
                        .ok_or_else(|| format!("patch.edits.{index}.file must be a string"))?;
                    let old = edit
                        .get("old")
                        .and_then(Value::as_str)
                        .ok_or_else(|| format!("patch.edits.{index}.old must be a string"))?;
                    let new = edit
                        .get("new")
                        .and_then(Value::as_str)
                        .ok_or_else(|| format!("patch.edits.{index}.new must be a string"))?;
                    if old.is_empty() {
                        return Err(format!("patch.edits.{index}.old must not be empty"));
                    }
                    let file =
                        validate_patch_path(raw_file, &allowed, root, protected, create_mode)?;
                    edits.push(EditOp {
                        file,
                        old: old.to_string(),
                        new: new.to_string(),
                    });
                }
            }
            _ => return Err("patch.edits must be an array".to_string()),
        }
    }

    let mut changed: BTreeSet<String> = files.keys().cloned().collect();
    for edit in &edits {
        changed.insert(edit.file.clone());
    }
    let exclusive_paths = changed
        .iter()
        .filter(|path| {
            !allowed.contains(*path)
                || (create_mode
                    && root
                        .join(path)
                        .symlink_metadata()
                        .is_err_and(|err| err.kind() == io::ErrorKind::NotFound))
        })
        .cloned()
        .collect();
    Ok(ParsedPatch {
        exclusive_paths,
        files,
        edits,
        changed_files: changed.into_iter().collect(),
    })
}

/// Every required pack file with `status: "new"` must be included in `patch.files` or
/// already exist in the isolated tree when the pack is in create mode.
fn missing_new_files(pack: &Value, patch: &ParsedPatch, tree: &Path) -> Vec<String> {
    let create_mode = pack
        .get("mode")
        .and_then(Value::as_str)
        .map(|mode| mode.eq_ignore_ascii_case("create"))
        .unwrap_or(false);
    if !create_mode {
        return Vec::new();
    }
    let mut missing = BTreeSet::new();
    let mut inspect = |raw_path: &str, entry: &Value| {
        if entry.get("status").and_then(Value::as_str) != Some("new")
            || entry.get("optional").and_then(Value::as_bool) == Some(true)
        {
            return;
        }
        let Some(path) = normalize_rel_path(raw_path) else {
            return;
        };
        if patch.files.contains_key(&path) {
            return;
        }
        if tree.join(&path).exists() {
            return;
        }
        missing.insert(path);
    };
    match pack.get("files") {
        Some(Value::Array(items)) => {
            for item in items {
                let path = item.get("path").and_then(Value::as_str).unwrap_or_default();
                inspect(path, item);
            }
        }
        Some(Value::Object(map)) => {
            for (path, entry) in map {
                inspect(path, entry);
            }
        }
        _ => {}
    }
    missing.into_iter().collect()
}

// ── Isolated working-tree copy ─────────────────────────────────────────────

struct ScratchDir {
    root: PathBuf,
    tree: PathBuf,
    io: PathBuf,
}

impl ScratchDir {
    fn create(pack_id: &str) -> io::Result<Self> {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "trace-mcp-verify-{}-{}-{counter}-{nanos}",
            std::process::id(),
            pack_id
        ));
        let tree = root.join("tree");
        let io = root.join("io");
        fs::create_dir_all(&tree)?;
        fs::create_dir_all(&io)?;
        Ok(Self { root, tree, io })
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct CopyContext {
    workspace_root: PathBuf,
    dest_root: PathBuf,
}

/// Project paths a `php` version-manager shim or repo-local wrapper may read.
const PHP_TOOLCHAIN_PATHS: &[&str] = &[".config", ".hermit", ".mise", "bin/php"];

/// True when `resolve_checks` can only yield the built-in `php -l` for this
/// plan. `php -l` reads nothing but the linted file, so the rest of the project
/// does not have to be copied.
fn is_php_lint_only(pack: &Value, vcfg: &VerifyConfig, root: &Path, touched: &[&str]) -> bool {
    let is_php = |path: &&str| Path::new(path).extension().is_some_and(|ext| ext == "php");
    let create_mode = pack
        .get("mode")
        .and_then(Value::as_str)
        .is_some_and(|mode| mode.eq_ignore_ascii_case("create"));
    if create_mode || !touched.iter().all(is_php) {
        return false;
    }
    match pack.get("checks").and_then(Value::as_array) {
        Some(items) if !items.is_empty() => items.iter().all(|item| {
            let Some(command) = parse_pack_command(item.get("command")) else {
                return false;
            };
            let name = item.get("name").and_then(Value::as_str);
            let check = CheckDef {
                name: name.unwrap_or_default().to_string(),
                command,
                timeout_ms: 0,
            };
            // `resolve_checks` rewrites every PHP auto check to `php -l <target>`.
            matches!(auto_syntax_info(&check), Some((AutoSyntaxKind::Php, _)))
        }),
        _ => {
            vcfg.checks.is_empty()
                && (!vcfg.run_detected || detect_package_script_checks(root, 0).is_empty())
        }
    }
}

/// Root-level files (PHP version selection reads composer.json and dotfiles
/// there) plus the touched files. `None` whenever a sparse tree could differ
/// from a full copy (symlinks, excluded dirs, a project-local toolchain).
fn php_lint_files(root: &Path, touched: &[&str]) -> Option<BTreeSet<PathBuf>> {
    let excluded = |name: &str| {
        COPY_EXCLUDES
            .iter()
            .any(|excluded| excluded.eq_ignore_ascii_case(name))
    };
    if PHP_TOOLCHAIN_PATHS
        .iter()
        .any(|rel| root.join(rel).exists())
    {
        return None;
    }
    let mut files = BTreeSet::new();
    for entry in fs::read_dir(root).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        if excluded(&name.to_string_lossy()) {
            continue;
        }
        let file_type = entry.file_type().ok()?;
        if file_type.is_symlink() {
            return None;
        }
        if file_type.is_file() {
            files.insert(PathBuf::from(name));
        }
    }
    for rel in touched {
        let mut prefix = PathBuf::new();
        let mut parts = Path::new(rel).components().peekable();
        while let Some(part) = parts.next() {
            if excluded(&part.as_os_str().to_string_lossy()) {
                return None;
            }
            prefix.push(part);
            let meta = match fs::symlink_metadata(root.join(&prefix)) {
                Ok(meta) => meta,
                Err(err) if err.kind() == io::ErrorKind::NotFound => break,
                Err(_) => return None,
            };
            if meta.file_type().is_symlink() {
                return None;
            }
            if parts.peek().is_none() {
                if !meta.is_file() {
                    return None;
                }
                files.insert(prefix.clone());
            }
        }
    }
    Some(files)
}

fn copy_files(src: &Path, dst: &Path, files: &BTreeSet<PathBuf>) -> io::Result<()> {
    for rel in files {
        let target = dst.join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src.join(rel), target)?;
    }
    Ok(())
}

fn copy_workspace(src: &Path, dst: &Path) -> io::Result<()> {
    let src_root = fs::canonicalize(src)?;
    let dst_root = fs::canonicalize(dst)?;
    let ctx = CopyContext {
        workspace_root: src_root.clone(),
        dest_root: dst_root.clone(),
    };
    copy_dir_contents(&src_root, &dst_root, &src_root, &dst_root, &ctx, true)?;
    for name in TOP_LEVEL_COPY_DIRS {
        let src_entry = src_root.join(name);
        let Ok(meta) = fs::symlink_metadata(&src_entry) else {
            continue;
        };
        let dst_entry = dst_root.join(name);
        if meta.is_dir() {
            copy_dir_tree(&src_entry, &dst_entry, &ctx)?;
        } else if meta.file_type().is_symlink() {
            if let Ok(resolved) = fs::canonicalize(&src_entry) {
                if resolved.is_dir() {
                    copy_dir_tree(&resolved, &dst_entry, &ctx)?;
                } else if resolved.is_file() {
                    fs::copy(&resolved, &dst_entry)?;
                }
            }
        }
    }
    Ok(())
}

/// Copy a directory tree into the isolated workspace, preferring an APFS
/// clonefile (copy-on-write) on macOS and falling back to a real recursive copy.
fn copy_dir_tree(src: &Path, dst: &Path, ctx: &CopyContext) -> io::Result<()> {
    let src_root = fs::canonicalize(src)?;
    let dst_root = trace_core::normalize_abs(dst);
    #[cfg(target_os = "macos")]
    {
        if try_clonefile(&src_root, dst) {
            rewrite_tree_symlinks(&src_root, &dst_root, Path::new(""), ctx)?;
            return Ok(());
        }
        let _ = fs::remove_dir_all(dst);
    }
    fs::create_dir_all(&dst_root)?;
    copy_dir_contents(&src_root, &dst_root, &src_root, &dst_root, ctx, false)
}

#[cfg(target_os = "macos")]
fn try_clonefile(src: &Path, dst: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_src) = CString::new(src.as_os_str().as_bytes()) else {
        return false;
    };
    let Ok(c_dst) = CString::new(dst.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::clonefile(c_src.as_ptr(), c_dst.as_ptr(), 0) == 0 }
}

#[cfg(target_os = "macos")]
fn rewrite_tree_symlinks(
    src_prefix: &Path,
    dst_prefix: &Path,
    rel_dir: &Path,
    ctx: &CopyContext,
) -> io::Result<()> {
    for entry in fs::read_dir(dst_prefix.join(rel_dir))? {
        let entry = entry?;
        let rel = rel_dir.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            rewrite_tree_symlinks(src_prefix, dst_prefix, &rel, ctx)?;
        } else if file_type.is_symlink() {
            let src_link = src_prefix.join(&rel);
            let dst_link = dst_prefix.join(&rel);
            let target = fs::read_link(&dst_link)?;
            let rewritten =
                rewrite_symlink_target(&src_link, &dst_link, &target, src_prefix, dst_prefix, ctx);
            if rewritten != target {
                fs::remove_file(&dst_link)?;
                std::os::unix::fs::symlink(rewritten, &dst_link)?;
            }
        }
    }
    Ok(())
}

fn copy_dir_contents(
    src: &Path,
    dst: &Path,
    src_prefix: &Path,
    dst_prefix: &Path,
    ctx: &CopyContext,
    apply_excludes: bool,
) -> io::Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        let excluded = name_text.as_ref() == ".git"
            || (apply_excludes
                && COPY_EXCLUDES
                    .iter()
                    .any(|excluded| *excluded == name_text.as_ref()));
        if excluded {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(&name);
        if file_type.is_dir() {
            fs::create_dir_all(&dst_path)?;
            copy_dir_contents(
                &src_path,
                &dst_path,
                src_prefix,
                dst_prefix,
                ctx,
                apply_excludes,
            )?;
        } else if file_type.is_symlink() {
            #[cfg(unix)]
            {
                if let Ok(target) = fs::read_link(&src_path) {
                    let rewritten = rewrite_symlink_target(
                        &src_path, &dst_path, &target, src_prefix, dst_prefix, ctx,
                    );
                    let _ = std::os::unix::fs::symlink(rewritten, &dst_path);
                }
            }
        } else if file_type.is_file() {
            fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

/// Rewrite a symlink so links inside the workspace or copied tree resolve
/// within the isolated copy; only targets leaving both are absolutized.
#[cfg(unix)]
fn rewrite_symlink_target(
    src_link: &Path,
    dst_link: &Path,
    target: &Path,
    src_prefix: &Path,
    dst_prefix: &Path,
    ctx: &CopyContext,
) -> PathBuf {
    let resolved = if target.is_absolute() {
        trace_core::normalize_abs(target)
    } else {
        let joined = src_link
            .parent()
            .map(|parent| parent.join(target))
            .unwrap_or_else(|| target.to_path_buf());
        trace_core::normalize_abs(&joined)
    };
    let workspace_root = trace_core::normalize_abs(&ctx.workspace_root);
    let src_root = trace_core::normalize_abs(src_prefix);
    // Map targets inside the subtree currently being copied first: when a
    // top-level directory is itself an in-repo symlink (e.g. `node_modules` →
    // `deps/node_modules`), its copy lives at `dst_prefix` (`node_modules`),
    // not at the mirror of its canonical workspace path.
    let mapped = resolved
        .strip_prefix(&src_root)
        .ok()
        .map(|rel| trace_core::normalize_abs(&dst_prefix.join(rel)))
        .or_else(|| {
            resolved
                .strip_prefix(&workspace_root)
                .ok()
                .map(|rel| trace_core::normalize_abs(&ctx.dest_root.join(rel)))
        });
    match mapped {
        Some(dest_target) => {
            let dest_parent = dst_link.parent().unwrap_or(&ctx.dest_root);
            relative_between(dest_parent, &dest_target)
        }
        None => resolved,
    }
}

#[cfg(unix)]
fn relative_between(from_dir: &Path, to: &Path) -> PathBuf {
    let from: Vec<_> = from_dir.components().collect();
    let to_parts: Vec<_> = to.components().collect();
    let mut common = 0;
    while common < from.len() && common < to_parts.len() && from[common] == to_parts[common] {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for part in &to_parts[common..] {
        out.push(part.as_os_str());
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Reject patch targets whose realpath (including through symlinked parents)
/// escapes `root`.
fn validate_contained_in(root: &Path, rel: &str) -> std::result::Result<(), String> {
    let root_canon =
        fs::canonicalize(root).map_err(|err| format!("cannot resolve workspace root: {err}"))?;
    let joined = root_canon.join(rel);
    match fs::symlink_metadata(&joined) {
        Ok(_) => {
            let canon = fs::canonicalize(&joined)
                .map_err(|_| format!("path escapes isolated workspace: {rel}"))?;
            if !canon.starts_with(&root_canon) {
                return Err(format!("path escapes isolated workspace: {rel}"));
            }
            return Ok(());
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(format!("cannot validate {rel}: {err}")),
    }
    let mut cursor = joined.parent();
    while let Some(parent) = cursor {
        if parent == root_canon {
            break;
        }
        match fs::symlink_metadata(parent) {
            Ok(_) => {
                let canon = fs::canonicalize(parent)
                    .map_err(|_| format!("path escapes isolated workspace: {rel}"))?;
                if !canon.starts_with(&root_canon) {
                    return Err(format!("path escapes isolated workspace: {rel}"));
                }
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => cursor = parent.parent(),
            Err(err) => return Err(format!("cannot validate {rel}: {err}")),
        }
    }
    Ok(())
}

fn apply_patch_in_copy(tree: &Path, patch: &ParsedPatch) -> std::result::Result<(), String> {
    for path in patch.files.keys() {
        validate_contained_in(tree, path)?;
    }
    for edit in &patch.edits {
        validate_contained_in(tree, &edit.file)?;
    }
    for (path, content) in &patch.files {
        let abs = tree.join(path);
        write_atomic_with(
            &abs,
            content.as_bytes(),
            patch.exclusive_paths.contains(path),
        )
        .map_err(|err| format!("write failed for {path}: {err}"))?;
    }
    for edit in &patch.edits {
        let abs = tree.join(&edit.file);
        let current =
            fs::read_to_string(&abs).map_err(|_| format!("file not found: {}", edit.file))?;
        let (old, new) = in_file_eol(&current, &edit.old, &edit.new);
        let count = current.matches(&old).count();
        if count == 0 {
            return Err(format!(
                "edit failed for {}: old string not found",
                edit.file
            ));
        }
        if count > 1 {
            return Err(format!(
                "edit failed for {}: old string occurs {count} times",
                edit.file
            ));
        }
        let updated = current.replacen(&old, &new, 1);
        write_atomic(&abs, updated.as_bytes())
            .map_err(|err| format!("write failed for {}: {err}", edit.file))?;
    }
    Ok(())
}

/// Agents write "\n"; match and keep the file's own CRLF line endings.
fn in_file_eol(current: &str, old: &str, new: &str) -> (String, String) {
    if !current.contains(old) && current.contains("\r\n") && !old.contains('\r') {
        let crlf = |text: &str| text.replace("\r\n", "\n").replace('\n', "\r\n");
        (crlf(old), crlf(new))
    } else {
        (old.to_string(), new.to_string())
    }
}

// ── Check resolution + execution ───────────────────────────────────────────

enum CheckCommand {
    Args(Vec<String>),
    Shell(String),
}

struct CheckDef {
    name: String,
    command: CheckCommand,
    timeout_ms: u64,
}

impl CheckDef {
    fn display(&self) -> String {
        match &self.command {
            CheckCommand::Args(args) => args.join(" "),
            CheckCommand::Shell(script) => script.clone(),
        }
    }
}

struct CheckOutcome {
    name: String,
    ok: bool,
    exit_code: Option<i32>,
    failure: Option<String>,
}

impl CheckOutcome {
    fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".into(), Value::String(self.name.clone()));
        map.insert("ok".into(), Value::Bool(self.ok));
        map.insert(
            "exitCode".into(),
            self.exit_code.map(Value::from).unwrap_or(Value::Null),
        );
        if let Some(failure) = &self.failure {
            map.insert("failure".into(), Value::String(failure.clone()));
        }
        Value::Object(map)
    }
}

fn clamp_timeout(ms: u64) -> u64 {
    ms.clamp(1, MAX_CHECK_TIMEOUT_MS)
}

fn parse_pack_command(value: Option<&Value>) -> Option<CheckCommand> {
    match value? {
        Value::Array(args) => {
            let mut out = Vec::with_capacity(args.len());
            for arg in args {
                out.push(arg.as_str()?.to_string());
            }
            if out.is_empty() || out[0].is_empty() {
                None
            } else {
                Some(CheckCommand::Args(out))
            }
        }
        Value::String(script) if !script.trim().is_empty() => {
            Some(CheckCommand::Shell(script.clone()))
        }
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct PhpVersion {
    major: u64,
    minor: u64,
    patch: u64,
}

fn extract_php_versions(text: &str) -> Vec<PhpVersion> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut major = 0u64;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            major = major * 10 + u64::from(bytes[i] - b'0');
            i += 1;
        }
        let mut minor = 0u64;
        let mut patch = 0u64;
        if i < bytes.len() && bytes[i] == b'.' {
            let dot = i;
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                minor = minor * 10 + u64::from(bytes[i] - b'0');
                i += 1;
            }
            if i == start {
                i = dot;
            } else if i < bytes.len() && bytes[i] == b'.' {
                i += 1;
                let start2 = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    patch = patch * 10 + u64::from(bytes[i] - b'0');
                    i += 1;
                }
                if i == start2 {
                    patch = 0;
                }
            }
        }
        out.push(PhpVersion {
            major,
            minor,
            patch,
        });
    }
    out
}

fn parse_php_version(text: &str) -> Option<PhpVersion> {
    extract_php_versions(text).into_iter().next()
}

fn composer_php_minimum(tree: &Path) -> Option<PhpVersion> {
    let text = fs::read_to_string(tree.join("composer.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let raw = value.get("require")?.get("php")?.as_str()?;
    extract_php_versions(raw).into_iter().min()
}

struct PhpProbe {
    exists: bool,
    version: Option<PhpVersion>,
}

/// Bound every PHP runtime probe so a hanging `php` wrapper or repo-local shim
/// cannot stall `verify_patch` while `VERIFY_LOCK` is held.
const PHP_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

enum ProbeRun {
    Exited { success: bool, stdout: String },
    TimedOut,
}

fn open_new_capture(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // `create_new(true)` uses O_CREAT|O_EXCL and never follows an existing
    // symlink or overwrites an existing capture.
    options.open(path)
}

fn create_probe_capture() -> io::Result<(PathBuf, File)> {
    let dir = std::env::temp_dir();
    for _ in 0..32 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = dir.join(format!(
            "trace-mcp-php-probe-{}-{counter}-{nanos}.out",
            std::process::id()
        ));
        match open_new_capture(&path) {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique PHP probe capture file",
    ))
}

fn run_probe(bin: &str, args: &[&str]) -> io::Result<ProbeRun> {
    let (out_path, out_file) = create_probe_capture()?;
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let _ = fs::remove_file(&out_path);
            return Err(err);
        }
    };
    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if start.elapsed() >= PHP_PROBE_TIMEOUT {
                    timed_out = true;
                    #[cfg(unix)]
                    unsafe {
                        libc::kill(-(child.id() as i32), libc::SIGKILL);
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    if timed_out {
        let _ = fs::remove_file(&out_path);
        return Ok(ProbeRun::TimedOut);
    }
    let stdout = fs::read_to_string(&out_path).unwrap_or_default();
    let _ = fs::remove_file(&out_path);
    Ok(ProbeRun::Exited {
        success: status.map(|status| status.success()).unwrap_or(false),
        stdout,
    })
}

fn probe_php(bin: &str) -> PhpProbe {
    match run_probe(bin, &["-r", "echo PHP_VERSION;"]) {
        Ok(ProbeRun::Exited { success, stdout }) => {
            let version = parse_php_version(&stdout);
            if success && version.is_some() {
                return PhpProbe {
                    exists: true,
                    version,
                };
            }
            if let Ok(ProbeRun::Exited {
                stdout: verbose, ..
            }) = run_probe(bin, &["-v"])
            {
                return PhpProbe {
                    exists: true,
                    version: version.or_else(|| parse_php_version(&verbose)),
                };
            }
            PhpProbe {
                exists: true,
                version,
            }
        }
        Ok(ProbeRun::TimedOut) => PhpProbe {
            exists: true,
            version: None,
        },
        Err(err) => PhpProbe {
            exists: err.kind() != io::ErrorKind::NotFound,
            version: None,
        },
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn is_php_project(tree: &Path) -> bool {
    tree.join("artisan").exists() || tree.join("composer.json").exists()
}

/// Choose the PHP interpreter for auto-detected `php -l` checks: a newer /
/// suitable project runtime (Herd's bundled PHP, or a repo-local Hermit
/// `bin/php`) wins over an older PATH `php`; otherwise PATH `php` is used.
/// A PATH binary whose version cannot be probed is respected as-is.
fn resolve_php_interpreter(tree: &Path) -> String {
    if !is_php_project(tree) {
        return "php".to_string();
    }
    let path_probe = probe_php("php");
    if path_probe.exists && path_probe.version.is_none() {
        return "php".to_string();
    }
    let requirement = composer_php_minimum(tree);
    let satisfies = |version: PhpVersion| requirement.map(|req| version >= req).unwrap_or(true);

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Herd")
                .join("bin")
                .join("php"),
        );
    }
    candidates.push(tree.join("bin").join("php"));
    candidates.push(tree.join(".hermit").join("bin").join("php"));

    for candidate in candidates {
        if !is_executable_file(&candidate) {
            continue;
        }
        let Some(bin) = candidate.to_str() else {
            continue;
        };
        let probe = probe_php(bin);
        let Some(version) = probe.version else {
            continue;
        };
        if !probe.exists || !satisfies(version) {
            continue;
        }
        if !path_probe.exists {
            return bin.to_string();
        }
        let Some(path_version) = path_probe.version else {
            return "php".to_string();
        };
        if !satisfies(path_version) || version > path_version {
            return bin.to_string();
        }
    }
    "php".to_string()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum AutoSyntaxKind {
    Node,
    Php,
    Python,
}

fn normalize_check_target(raw: &str) -> String {
    normalize_rel_path(raw).unwrap_or_else(|| raw.to_string())
}

fn name_auto_syntax_info(name: &str) -> Option<(AutoSyntaxKind, String)> {
    let (kind, target) = if let Some(rest) = name.strip_prefix("node-check-") {
        (AutoSyntaxKind::Node, rest)
    } else if let Some(rest) = name.strip_prefix("php-lint-") {
        (AutoSyntaxKind::Php, rest)
    } else {
        let rest = name.strip_prefix("python-compile-")?;
        (AutoSyntaxKind::Python, rest)
    };
    if target.is_empty() {
        return None;
    }
    Some((kind, normalize_check_target(target)))
}

/// Recognize a pack's auto-detected syntax check (argv pattern or name). A
/// shell command string is a configured/custom check and is never filtered.
fn auto_syntax_info(check: &CheckDef) -> Option<(AutoSyntaxKind, String)> {
    let CheckCommand::Args(args) = &check.command else {
        return None;
    };
    if args.is_empty() {
        return None;
    }
    let exe = Path::new(&args[0])
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if exe == "node" || exe == "nodejs" {
        if let Some(index) = args.iter().position(|arg| arg == "--check") {
            if index >= 1 {
                let mut target_index = index + 1;
                if args.get(target_index).map(String::as_str) == Some("--") {
                    target_index += 1;
                }
                if let Some(target) = args.get(target_index) {
                    return Some((AutoSyntaxKind::Node, normalize_check_target(target)));
                }
            }
        }
    }
    let php_like = exe == "php"
        || (exe.starts_with("php") && exe[3..].chars().all(|c| c.is_ascii_digit() || c == '.'));
    if php_like {
        if let Some(index) = args.iter().position(|arg| arg == "-l") {
            if index >= 1 {
                let mut target_index = index + 1;
                if args.get(target_index).map(String::as_str) == Some("--") {
                    target_index += 1;
                }
                if let Some(target) = args.get(target_index) {
                    return Some((AutoSyntaxKind::Php, normalize_check_target(target)));
                }
            }
        }
    }
    if exe.starts_with("python") {
        if let Some(index) = args.iter().position(|arg| arg == "-m") {
            if args.get(index + 1).map(String::as_str) == Some("py_compile") {
                if let Some(target) = args.get(index + 2) {
                    return Some((AutoSyntaxKind::Python, normalize_check_target(target)));
                }
            }
        }
    }
    name_auto_syntax_info(&check.name)
}

fn resolve_checks(
    pack: &Value,
    vcfg: &VerifyConfig,
    tree: &Path,
    changed: &[String],
) -> std::result::Result<Vec<CheckDef>, String> {
    let default_timeout = clamp_timeout(vcfg.timeout_ms.max(1) as u64);
    if let Some(items) = pack.get("checks").and_then(Value::as_array) {
        if !items.is_empty() {
            let changed_set: BTreeSet<String> = changed
                .iter()
                .map(|path| normalize_check_target(path))
                .collect();
            let mut out = Vec::with_capacity(items.len());
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut covered_targets: BTreeSet<(AutoSyntaxKind, String)> = BTreeSet::new();
            let mut php_bin: Option<String> = None;
            for (index, item) in items.iter().enumerate() {
                let obj = item
                    .as_object()
                    .ok_or_else(|| format!("invalid check at index {index}"))?;
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("check-{}", index + 1));
                let command = parse_pack_command(obj.get("command"))
                    .ok_or_else(|| format!("invalid check command at index {index}"))?;
                let timeout_ms = obj
                    .get("timeoutMs")
                    .or_else(|| obj.get("timeout_ms"))
                    .and_then(Value::as_u64)
                    .map(clamp_timeout)
                    .unwrap_or(default_timeout);
                let mut check = CheckDef {
                    name,
                    command,
                    timeout_ms,
                };
                if let Some((kind, target)) = auto_syntax_info(&check) {
                    // Auto-detected syntax checks apply only to files changed
                    // by this patch.
                    if !changed_set.contains(&target) {
                        continue;
                    }
                    if kind == AutoSyntaxKind::Php {
                        let bin = php_bin
                            .get_or_insert_with(|| resolve_php_interpreter(tree))
                            .clone();
                        check.command =
                            CheckCommand::Args(vec![bin, "-l".to_string(), target.clone()]);
                    }
                    if seen.insert(check.name.clone()) {
                        covered_targets.insert((kind, target));
                        out.push(check);
                    }
                    continue;
                }
                if seen.insert(check.name.clone()) {
                    out.push(check);
                }
            }
            if vcfg.run_detected {
                for detected in detect_syntax_checks(tree, changed, default_timeout, &mut php_bin) {
                    if seen.contains(&detected.name) {
                        continue;
                    }
                    if let Some((kind, target)) = auto_syntax_info(&detected) {
                        if covered_targets.contains(&(kind, target)) {
                            continue;
                        }
                    }
                    seen.insert(detected.name.clone());
                    out.push(detected);
                }
            }
            return Ok(out);
        }
    }

    let mut out: Vec<CheckDef> = vcfg
        .checks
        .iter()
        .map(|check| CheckDef {
            name: check.name.clone(),
            command: CheckCommand::Shell(check.command.clone()),
            timeout_ms: check
                .timeout_ms
                .map(clamp_timeout)
                .unwrap_or(default_timeout),
        })
        .collect();
    if vcfg.run_detected {
        for detected in detect_checks(tree, changed, default_timeout) {
            if !out.iter().any(|check| check.name == detected.name) {
                out.push(detected);
            }
        }
    }
    Ok(out)
}

fn detect_syntax_checks(
    tree: &Path,
    changed: &[String],
    default_timeout_ms: u64,
    php_bin: &mut Option<String>,
) -> Vec<CheckDef> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for path in changed {
        let ext = Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("");
        let (name, args) = match ext {
            "js" | "cjs" | "mjs" => (
                format!("node-check-{path}"),
                vec!["node".to_string(), "--check".to_string(), path.clone()],
            ),
            "php" => {
                let bin = php_bin
                    .get_or_insert_with(|| resolve_php_interpreter(tree))
                    .clone();
                (
                    format!("php-lint-{path}"),
                    vec![bin, "-l".to_string(), path.clone()],
                )
            }
            "py" => (
                format!("python-compile-{path}"),
                vec![
                    "python3".to_string(),
                    "-m".to_string(),
                    "py_compile".to_string(),
                    path.clone(),
                ],
            ),
            _ => continue,
        };
        if seen.insert(name.clone()) {
            out.push(CheckDef {
                name,
                command: CheckCommand::Args(args),
                timeout_ms: default_timeout_ms,
            });
        }
    }
    out
}

fn detect_package_script_checks(tree: &Path, default_timeout_ms: u64) -> Vec<CheckDef> {
    let mut out = Vec::new();
    if !tree.join("node_modules").exists() {
        return out;
    }
    let Ok(text) = fs::read_to_string(tree.join("package.json")) else {
        return out;
    };
    let Ok(package) = serde_json::from_str::<Value>(&text) else {
        return out;
    };
    let Some(scripts) = package.get("scripts").and_then(Value::as_object) else {
        return out;
    };
    let pm = detect_package_manager(tree);
    for script in PACKAGE_SCRIPTS {
        let configured = scripts
            .get(*script)
            .and_then(Value::as_str)
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        if !configured {
            continue;
        }
        out.push(CheckDef {
            name: format!("{pm}-{script}"),
            command: CheckCommand::Shell(format!("{pm} run {script}")),
            timeout_ms: default_timeout_ms,
        });
    }
    out
}

fn detect_checks(tree: &Path, changed: &[String], default_timeout_ms: u64) -> Vec<CheckDef> {
    let mut php_bin = None;
    let mut out = detect_syntax_checks(tree, changed, default_timeout_ms, &mut php_bin);
    let seen: BTreeSet<String> = out.iter().map(|check| check.name.clone()).collect();
    for detected in detect_package_script_checks(tree, default_timeout_ms) {
        if !seen.contains(&detected.name) {
            out.push(detected);
        }
    }
    out
}

fn detect_package_manager(tree: &Path) -> &'static str {
    if tree.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if tree.join("yarn.lock").exists() {
        "yarn"
    } else if tree.join("bun.lock").exists() || tree.join("bun.lockb").exists() {
        "bun"
    } else {
        "npm"
    }
}

const SENSITIVE_ENV_MARKERS: &[&str] = &["TOKEN", "SECRET", "PASSWORD", "API_KEY", "CREDENTIAL"];

/// Environment variable names matching this rule are withheld from checks.
fn is_sensitive_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    SENSITIVE_ENV_MARKERS
        .iter()
        .any(|marker| upper.contains(marker))
}

fn run_check(
    check: &CheckDef,
    tree: &Path,
    io_dir: &Path,
    attempt: i64,
    index: usize,
    log: &mut File,
) -> CheckOutcome {
    let _ = writeln!(
        log,
        "\n=== check {} ===\ncommand: {}\ntimeout_ms: {}",
        check.name,
        check.display(),
        check.timeout_ms
    );
    let out_path = io_dir.join(format!("a{attempt}-{index}.out"));
    let err_path = io_dir.join(format!("a{attempt}-{index}.err"));

    let prepare = |path: &Path| -> io::Result<File> { File::create(path) };
    let (out_file, err_file) = match (prepare(&out_path), prepare(&err_path)) {
        (Ok(out_file), Ok(err_file)) => (out_file, err_file),
        (Err(err), _) | (_, Err(err)) => {
            let failure = truncate_chars(&format!("failed to prepare check: {err}"), FAILURE_CHARS);
            let _ = writeln!(log, "error: {failure}");
            return CheckOutcome {
                name: check.name.clone(),
                ok: false,
                exit_code: None,
                failure: Some(failure),
            };
        }
    };

    let mut cmd = match &check.command {
        CheckCommand::Args(args) => {
            let mut cmd = Command::new(&args[0]);
            cmd.args(&args[1..]);
            cmd
        }
        CheckCommand::Shell(script) => {
            #[cfg(unix)]
            {
                let mut cmd = Command::new("sh");
                cmd.arg("-c").arg(script);
                cmd
            }
            #[cfg(not(unix))]
            {
                let mut cmd = Command::new("cmd");
                cmd.arg("/C").arg(script);
                cmd
            }
        }
    };
    // Never hand credential-looking variables from the parent process to a
    // project check (same rule as the TypeScript checks runner).
    for (key, _) in std::env::vars_os() {
        if let Some(name) = key.to_str() {
            if is_sensitive_env_name(name) {
                cmd.env_remove(&key);
            }
        }
    }
    cmd.current_dir(tree)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let start = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            let failure = truncate_chars(&format!("failed to start: {err}"), FAILURE_CHARS);
            let _ = writeln!(log, "error: {failure}");
            return CheckOutcome {
                name: check.name.clone(),
                ok: false,
                exit_code: None,
                failure: Some(failure),
            };
        }
    };

    let timeout = Duration::from_millis(check.timeout_ms);
    let mut timed_out = false;
    let mut wait_error: Option<String> = None;
    let exit_code: Option<i32> = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    timed_out = true;
                    #[cfg(unix)]
                    unsafe {
                        libc::kill(-(child.id() as i32), libc::SIGKILL);
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(err) => {
                wait_error = Some(err.to_string());
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let duration_ms = start.elapsed().as_millis() as u64;

    let status_label = if timed_out {
        "timeout".to_string()
    } else if let Some(code) = exit_code {
        code.to_string()
    } else {
        "signal".to_string()
    };
    let _ = writeln!(
        log,
        "exit_code: {status_label}\nduration_ms: {duration_ms}\n--- stdout ---"
    );
    append_file(log, &out_path);
    let _ = writeln!(log, "\n--- stderr ---");
    append_file(log, &err_path);

    let ok = !timed_out && wait_error.is_none() && exit_code == Some(0);
    let failure = if ok {
        None
    } else if timed_out {
        let base = format!("timeout after {}ms", check.timeout_ms);
        let stderr = read_prefix(&err_path, FAILURE_SCAN_BYTES);
        let stdout = read_prefix(&out_path, FAILURE_SCAN_BYTES);
        let line = failing_lines(&stderr, &stdout);
        let message = if line.is_empty() {
            base
        } else {
            format!("{base}: {line}")
        };
        Some(truncate_chars(&message, FAILURE_CHARS))
    } else if let Some(err) = wait_error {
        Some(truncate_chars(
            &format!("check failed: {err}"),
            FAILURE_CHARS,
        ))
    } else {
        let stderr = read_prefix(&err_path, FAILURE_SCAN_BYTES);
        let stdout = read_prefix(&out_path, FAILURE_SCAN_BYTES);
        let lines = failing_lines(&stderr, &stdout);
        let message = if lines.is_empty() {
            match exit_code {
                Some(code) => format!("exit code {code}"),
                None => "check terminated by signal".to_string(),
            }
        } else {
            lines
        };
        Some(truncate_chars(&message, FAILURE_CHARS))
    };

    CheckOutcome {
        name: check.name.clone(),
        ok,
        exit_code,
        failure,
    }
}

fn append_file(log: &mut File, path: &Path) {
    if let Ok(mut raw) = File::open(path) {
        let _ = io::copy(&mut raw, log);
    }
}

fn read_prefix(path: &Path, max_bytes: u64) -> String {
    let Ok(file) = File::open(path) else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let _ = file.take(max_bytes).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn failing_lines(stderr: &str, stdout: &str) -> String {
    let mut picked: Vec<String> = Vec::new();
    for text in [stderr, stdout] {
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            let lower = line.to_ascii_lowercase();
            if FAILING_HINTS.iter().any(|hint| lower.contains(hint)) {
                picked.push(line.to_string());
                if picked.len() >= 4 {
                    break;
                }
            }
        }
        if !picked.is_empty() {
            break;
        }
    }
    if picked.is_empty() {
        for text in [stderr, stdout] {
            if let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) {
                picked.push(line.to_string());
                break;
            }
        }
    }
    picked.join("\n")
}

fn truncate_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        value.chars().take(max).collect()
    }
}

// ── Workspace apply after pass ─────────────────────────────────────────────

enum ApplyOutcome {
    Applied,
    Stale,
    Failed(String),
}

fn apply_to_workspace(ctx: &ToolContext, pack: &Value, patch: &ParsedPatch) -> ApplyOutcome {
    for (path, sha) in pack_preimages(pack) {
        if let Err(err) = validate_contained_in(&ctx.project_root, &path) {
            return ApplyOutcome::Failed(err);
        }
        let abs = ctx.project_root.join(&path);
        let bytes = match fs::read(&abs) {
            Ok(bytes) => bytes,
            Err(_) => return ApplyOutcome::Stale,
        };
        if !sha256_hex(&bytes).eq_ignore_ascii_case(&sha) {
            return ApplyOutcome::Stale;
        }
    }

    let mut final_contents: BTreeMap<String, String> = patch
        .files
        .iter()
        .map(|(path, content)| (path.clone(), content.clone()))
        .collect();
    for path in patch.files.keys() {
        if let Err(err) = validate_contained_in(&ctx.project_root, path) {
            return ApplyOutcome::Failed(err);
        }
    }
    for edit in &patch.edits {
        if let Err(err) = validate_contained_in(&ctx.project_root, &edit.file) {
            return ApplyOutcome::Failed(err);
        }
        let current = match final_contents.get(&edit.file) {
            Some(content) => content.clone(),
            None => match fs::read_to_string(ctx.project_root.join(&edit.file)) {
                Ok(content) => content,
                Err(_) => return ApplyOutcome::Failed(format!("apply failed for {}", edit.file)),
            },
        };
        let (old, new) = in_file_eol(&current, &edit.old, &edit.new);
        let count = current.matches(&old).count();
        if count != 1 {
            return ApplyOutcome::Failed(format!("apply conflict for {}", edit.file));
        }
        final_contents.insert(edit.file.clone(), current.replacen(&old, &new, 1));
    }

    // Snapshot every pre-write target so a later write failure can roll back
    // already-written files instead of leaving a partial application.
    let mut originals: Vec<(String, Option<Vec<u8>>)> = Vec::with_capacity(final_contents.len());
    for path in final_contents.keys() {
        if let Err(err) = validate_contained_in(&ctx.project_root, path) {
            return ApplyOutcome::Failed(err);
        }
        let abs = ctx.project_root.join(path);
        match fs::symlink_metadata(&abs) {
            Ok(_) if patch.exclusive_paths.contains(path) => return ApplyOutcome::Stale,
            Ok(meta) if meta.is_dir() => {
                return ApplyOutcome::Failed(format!("apply failed for {path}: is a directory"));
            }
            Ok(_) => match fs::read(&abs) {
                Ok(bytes) => originals.push((path.clone(), Some(bytes))),
                Err(err) => {
                    return ApplyOutcome::Failed(format!("apply failed for {path}: {err}"));
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                originals.push((path.clone(), None));
            }
            Err(err) => return ApplyOutcome::Failed(format!("apply failed for {path}: {err}")),
        }
    }

    for (index, (path, _)) in originals.iter().enumerate() {
        let abs = ctx.project_root.join(path);
        let exclusive = patch.exclusive_paths.contains(path);
        if let Err(err) = write_atomic_with(&abs, final_contents[path].as_bytes(), exclusive) {
            for (rollback_path, original) in &originals[..index] {
                let rollback_abs = ctx.project_root.join(rollback_path);
                match original {
                    Some(bytes) => {
                        let _ = write_atomic(&rollback_abs, bytes);
                    }
                    None => {
                        let _ = fs::remove_file(&rollback_abs);
                    }
                }
            }
            if exclusive && err.kind() == io::ErrorKind::AlreadyExists {
                return ApplyOutcome::Stale;
            }
            return ApplyOutcome::Failed(format!("apply failed for {path}: {err}"));
        }
    }
    ApplyOutcome::Applied
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, false)
}

fn write_atomic_with(path: &Path, bytes: &[u8], no_replace: bool) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let existing_perms = fs::metadata(path).ok().map(|meta| meta.permissions());
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let tmp = path.with_file_name(format!(".{name}.tmp-{}-{counter}", std::process::id()));
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Some(perms) = existing_perms {
        if let Err(err) = fs::set_permissions(&tmp, perms) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    }
    if no_replace {
        let result = fs::hard_link(&tmp, path);
        let _ = fs::remove_file(&tmp);
        return result;
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::TempDir;

    #[test]
    fn relative_path_validation_rejects_escapes() {
        assert_eq!(normalize_rel_path("src/a.js").as_deref(), Some("src/a.js"));
        assert!(normalize_rel_path("../x").is_none());
        assert!(normalize_rel_path("/abs/x").is_none());
        assert!(normalize_rel_path("./x").is_none());
        assert!(normalize_rel_path("a//b").is_none());
        assert!(normalize_rel_path("").is_none());
        assert!(normalize_rel_path("a\\b").is_none());
    }

    #[test]
    fn apply_preserves_wildcard_destination_created_after_validation() {
        let dir = TempDir::new("verify-wildcard-concurrent");
        let ctx = ToolContext::new(dir.path(), trace_store::Store::open_in_memory().unwrap());
        let pack = json!({"mode": "create", "allowedPaths": ["*"], "files": []});
        let patch = parse_patch(
            &json!({"files": {"new.js": "console.log(1);"}}),
            &pack,
            dir.path(),
            &BTreeSet::new(),
        )
        .unwrap();
        let destination = dir.path().join("new.js");
        fs::write(&destination, "keep").unwrap();
        let copy_error = apply_patch_in_copy(dir.path(), &patch).unwrap_err();
        assert!(
            copy_error.contains("write failed for new.js"),
            "{copy_error}"
        );
        assert!(matches!(
            apply_to_workspace(&ctx, &pack, &patch),
            ApplyOutcome::Stale
        ));
        let err = write_atomic_with(&destination, b"replacement", true).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&destination).unwrap(), "keep");
    }

    #[test]
    fn failure_lines_and_truncation_stay_compact() {
        let lines = failing_lines("info\nError: bad value\nhelp\n", "ok\nError: second\n");
        assert!(lines.contains("Error: bad value"), "{lines}");
        assert!(!lines.contains("info"), "{lines}");
        assert!(!lines.contains("second"), "{lines}");
        assert_eq!(failing_lines("plain line\n", ""), "plain line");
        let long = "x".repeat(500);
        assert_eq!(truncate_chars(&long, 240).chars().count(), 240);
        assert_eq!(clamp_timeout(0), 1);
        assert_eq!(clamp_timeout(1_000_000), 180_000);
    }

    #[test]
    fn sensitive_env_names_are_filtered() {
        for name in [
            "GITHUB_TOKEN",
            "OPENAI_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "DB_PASSWORD",
            "GOOGLE_CREDENTIALS",
            "my_api_key",
        ] {
            assert!(is_sensitive_env_name(name), "{name}");
        }
        for name in ["PATH", "HOME", "NODE_ENV", "LANG", "SystemRoot"] {
            assert!(!is_sensitive_env_name(name), "{name}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn run_check_drops_secret_looking_env_variables() {
        std::env::set_var("TRACE_CHK_TEST_SAFE", "visible");
        std::env::set_var("TRACE_CHK_TEST_API_KEY", "leaked-api-key");
        std::env::set_var("TRACE_CHK_TEST_SECRET", "leaked-secret");
        let dir = TempDir::new("verify-check-env");
        let io_dir = dir.path().join("io");
        fs::create_dir_all(&io_dir).unwrap();
        let log_path = dir.path().join("attempt.log");
        let mut log = File::create(&log_path).unwrap();
        let check = CheckDef {
            name: "env".into(),
            command: CheckCommand::Shell(
                "printf 'safe=%s api=%s secret=%s' \"$TRACE_CHK_TEST_SAFE\" \
                 \"${TRACE_CHK_TEST_API_KEY-unset}\" \"${TRACE_CHK_TEST_SECRET-unset}\""
                    .into(),
            ),
            timeout_ms: 10_000,
        };
        let outcome = run_check(&check, dir.path(), &io_dir, 1, 0, &mut log);
        let body = fs::read_to_string(&log_path).unwrap();
        std::env::remove_var("TRACE_CHK_TEST_SAFE");
        std::env::remove_var("TRACE_CHK_TEST_API_KEY");
        std::env::remove_var("TRACE_CHK_TEST_SECRET");
        assert!(outcome.ok, "{body}");
        assert!(
            body.contains("safe=visible api=unset secret=unset"),
            "{body}"
        );
        assert!(!body.contains("leaked"), "{body}");
    }

    #[test]
    #[cfg(unix)]
    fn probe_capture_never_follows_an_existing_symlink() {
        let dir = TempDir::new("probe-capture-symlink");
        let victim = dir.path().join("victim.txt");
        fs::write(&victim, "keep\n").unwrap();
        let link = dir.path().join("pre-existing.out");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        let err = open_new_capture(&link).expect_err("symlink target must not be opened");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep\n");

        let regular = dir.path().join("regular.out");
        fs::write(&regular, "existing\n").unwrap();
        let err = open_new_capture(&regular).expect_err("existing file must not be truncated");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&regular).unwrap(), "existing\n");
    }
}

#[cfg(test)]
mod eol_tests {
    use super::in_file_eol;

    #[test]
    fn lf_edit_matches_a_crlf_file_and_keeps_its_endings() {
        let file = "a();\r\nb();\r\n";
        let (old, new) = in_file_eol(file, "a();\nb();", "a();\nc();");
        assert_eq!(file.replacen(&old, &new, 1), "a();\r\nc();\r\n");
        assert_eq!(in_file_eol("a\nb", "a\nb", "c").0, "a\nb");
    }
}
