// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Git/analysis tool family (`src/tools/register/git.ts` — git churn, hotspots,
//! artifacts, batch-change planning, complexity report, rename check).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

use crate::tools::{Tool, ToolContext};

use super::helpers::*;
use super::schemas;

// ── Git helpers ────────────────────────────────────────────────────────────

const IGNORED_GIT_SCAN_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "dist",
    "build",
    ".cache",
    ".next",
    ".turbo",
    "vendor",
    "target",
];

#[derive(Debug, Clone)]
pub(super) struct GitRoot {
    pub dir: PathBuf,
    pub is_ancestor: bool,
}

/// Mirrors TS `execFileSync` `maxBuffer: 10 MB, timeout: 30 s` for git calls.
const GIT_OUTPUT_LIMIT: usize = 10 * 1024 * 1024;
const GIT_TIMEOUT: Duration = Duration::from_secs(30);

fn read_capped<R: Read>(mut reader: R, limit: usize, overflow: &AtomicBool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return Some(out),
            Ok(n) => {
                if out.len().saturating_add(n) > limit {
                    overflow.store(true, Ordering::Relaxed);
                    return None;
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                overflow.store(true, Ordering::Relaxed);
                return None;
            }
        }
    }
}

/// Run a command with a hard output cap and wall-clock deadline. Returns
/// `None` on spawn failure, non-zero exit, overflow or timeout (the child is
/// killed on overflow/timeout so a huge git history cannot wedge the server).
fn run_command_bounded(mut cmd: Command, timeout: Duration, limit: usize) -> Option<String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let overflow = Arc::new(AtomicBool::new(false));
    let overflow_reader = Arc::clone(&overflow);
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let result = read_capped(stdout, limit, &overflow_reader);
        let _ = tx.send(result);
    });
    let deadline = Instant::now() + timeout;
    loop {
        if overflow.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            // Do not join: a surviving grandchild may still hold stdout open.
            drop(reader);
            return None;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .ok();
                drop(reader);
                if !status.success() || overflow.load(Ordering::Relaxed) {
                    return None;
                }
                let bytes = output??;
                return Some(String::from_utf8_lossy(&bytes).into_owned());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    drop(reader);
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                drop(reader);
                return None;
            }
        }
    }
}

fn run_git(args: &[&str], cwd: &Path) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.args(args).current_dir(cwd);
    run_command_bounded(cmd, GIT_TIMEOUT, GIT_OUTPUT_LIMIT)
}

fn git_toplevel(dir: &Path) -> Option<String> {
    let out = run_git(&["rev-parse", "--show-toplevel"], dir)?;
    let raw = out.trim();
    if raw.is_empty() {
        return None;
    }
    Some(raw.to_string())
}

/// Map git's (possibly canonicalized, e.g. `/private/var`) toplevel back to
/// the lexical spelling of `cwd` so mapped repo paths stay project-relative.
fn harmonize_git_top(top: PathBuf, cwd: &Path) -> PathBuf {
    let Ok(top_canon) = fs::canonicalize(&top) else {
        return top;
    };
    let Ok(cwd_canon) = fs::canonicalize(cwd) else {
        return top;
    };
    if top_canon == cwd_canon {
        return cwd.to_path_buf();
    }
    if cwd_canon.starts_with(&top_canon) {
        let rel = relative_path(&top_canon, &cwd_canon);
        let mut ancestor = cwd.to_path_buf();
        for _ in rel.split('/').filter(|s| !s.is_empty()) {
            ancestor = ancestor.join("..");
        }
        return trace_core::normalize_abs(&ancestor);
    }
    if top_canon.starts_with(&cwd_canon) {
        let rel = relative_path(&cwd_canon, &top_canon);
        return trace_core::normalize_abs(&cwd.join(rel));
    }
    top
}

fn normalize_git_top(raw: &str, cwd: &Path) -> PathBuf {
    let path = Path::new(raw);
    let top = if path.is_absolute() {
        trace_core::normalize_abs(path)
    } else {
        trace_core::normalize_abs(cwd)
    };
    harmonize_git_top(top, cwd)
}

/// Resolve the git roots covering `cwd` (upward `rev-parse --show-toplevel`
/// plus nested `.git` directories up to depth 2), mirroring `resolveGitRoots`.
pub(super) fn resolve_git_roots(cwd: &Path) -> Vec<GitRoot> {
    let cwd = trace_core::normalize_abs(cwd);
    let mut roots: Vec<GitRoot> = Vec::new();

    if let Some(raw) = git_toplevel(&cwd) {
        let top = normalize_git_top(&raw, &cwd);
        let is_ancestor = top != cwd && cwd.starts_with(&top);
        roots.push(GitRoot {
            dir: top,
            is_ancestor,
        });
    }

    let check_dir = |dir: &Path| -> Option<PathBuf> {
        if !dir.join(".git").exists() {
            return None;
        }
        let raw = git_toplevel(dir)?;
        Some(normalize_git_top(&raw, dir))
    };

    if let Ok(level1) = fs::read_dir(&cwd) {
        for entry in level1.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || IGNORED_GIT_SCAN_DIRS.contains(&name.as_str()) {
                continue;
            }
            let path1 = entry.path();
            if !path1.is_dir() {
                continue;
            }
            if let Some(top) = check_dir(&path1) {
                if !roots.iter().any(|r| r.dir == top) {
                    roots.push(GitRoot {
                        dir: harmonize_git_top(top, &cwd),
                        is_ancestor: false,
                    });
                }
                continue;
            }
            if let Ok(level2) = fs::read_dir(&path1) {
                for child in level2.flatten() {
                    let cname = child.file_name().to_string_lossy().into_owned();
                    if cname.starts_with('.') || IGNORED_GIT_SCAN_DIRS.contains(&cname.as_str()) {
                        continue;
                    }
                    let path2 = child.path();
                    if !path2.is_dir() {
                        continue;
                    }
                    if let Some(top) = check_dir(&path2) {
                        if !roots.iter().any(|r| r.dir == top) {
                            roots.push(GitRoot {
                                dir: harmonize_git_top(top, &cwd),
                                is_ancestor: false,
                            });
                        }
                    }
                }
            }
        }
    }

    roots
}

pub(super) fn is_git_repo(cwd: &Path) -> bool {
    !resolve_git_roots(cwd).is_empty()
}

fn map_repo_path_to_cwd(root: &GitRoot, repo_rel: &str, cwd: &Path) -> Option<String> {
    let normalized_cwd = trace_core::normalize_abs(cwd);
    let normalized_file = repo_rel.replace('\\', "/");
    if root.dir == normalized_cwd {
        return Some(normalized_file);
    }
    if root.is_ancestor {
        let mut prefix = relative_path(&root.dir, &normalized_cwd).replace('\\', "/");
        if !prefix.ends_with('/') {
            prefix.push('/');
        }
        if normalized_file.starts_with(&prefix) {
            return Some(normalized_file[prefix.len()..].to_string());
        }
        return None;
    }
    let prefix = relative_path(&normalized_cwd, &root.dir).replace('\\', "/");
    if prefix.is_empty() {
        Some(normalized_file)
    } else {
        Some(format!("{prefix}/{normalized_file}"))
    }
}

fn is_file_covered_by_git(file: &str, roots: &[GitRoot], cwd: &Path) -> bool {
    if roots.is_empty() {
        return false;
    }
    let normalized_cwd = trace_core::normalize_abs(cwd);
    let normalized_file = file.replace('\\', "/");
    for root in roots {
        if root.dir == normalized_cwd || root.is_ancestor {
            return true;
        }
        let prefix = relative_path(&normalized_cwd, &root.dir).replace('\\', "/");
        if !prefix.is_empty()
            && (normalized_file == prefix || normalized_file.starts_with(&format!("{prefix}/")))
        {
            return true;
        }
    }
    false
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Parse git `%aI` (strict ISO-8601) into (epoch seconds, `YYYY-MM-DD`).
fn parse_git_iso(raw: &str) -> Option<(i64, String)> {
    let bytes = raw.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let date_part = &raw[0..10];
    let date: Vec<i64> = date_part
        .split('-')
        .map(|p| p.parse::<i64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if date.len() != 3 {
        return None;
    }
    let time_part = &raw[11..19];
    let time: Vec<i64> = time_part
        .split(':')
        .map(|p| p.parse::<i64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if time.len() != 3 {
        return None;
    }
    let mut epoch = days_from_civil(date[0], date[1], date[2]) * 86400
        + time[0] * 3600
        + time[1] * 60
        + time[2];
    let rest = &raw[19..];
    let tz = rest.trim_start();
    if tz.starts_with('+') || tz.starts_with('-') {
        let sign = if tz.starts_with('-') { -1 } else { 1 };
        let off = &tz[1..];
        let mut parts = off.split(':');
        let oh = parts
            .next()
            .and_then(|p| p.parse::<i64>().ok())
            .unwrap_or(0);
        let om = parts
            .next()
            .and_then(|p| p.parse::<i64>().ok())
            .unwrap_or(0);
        epoch -= sign * (oh * 3600 + om * 60);
    }
    Some((epoch, date_part.to_string()))
}

#[derive(Debug, Clone)]
struct GitLogEntry {
    commits: i64,
    authors: HashSet<String>,
    first_ts: i64,
    last_ts: i64,
    first_date: String,
    last_date: String,
}

fn collect_git_logs(cwd: &Path, since_days: Option<i64>) -> Vec<(String, GitLogEntry)> {
    let roots = resolve_git_roots(cwd);
    if roots.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<String> = Vec::new();
    let mut by_file: HashMap<String, GitLogEntry> = HashMap::new();

    for root in &roots {
        let since;
        let mut args: Vec<&str> = vec![
            "log",
            "--pretty=format:__COMMIT__%H|%aI|%aN",
            "--name-only",
            "--no-merges",
            "--diff-filter=ACDMR",
        ];
        if let Some(days) = since_days {
            since = format!("--since={days} days ago");
            args.push(&since);
        }
        let Some(output) = run_git(&args, &root.dir) else {
            continue;
        };
        let mut current_ts: Option<i64> = None;
        let mut current_date: Option<String> = None;
        let mut current_author: Option<String> = None;
        for line in output.lines() {
            if let Some(rest) = line.strip_prefix("__COMMIT__") {
                let parts: Vec<&str> = rest.split('|').collect();
                if parts.len() >= 3 {
                    let (ts, date) = parse_git_iso(parts[1])
                        .unwrap_or_else(|| (0, parts[1].chars().take(10).collect()));
                    current_ts = Some(ts);
                    current_date = Some(date);
                    current_author = Some(parts[2].to_string());
                }
                continue;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let (Some(ts), Some(date), Some(author)) = (
                current_ts,
                current_date.as_deref(),
                current_author.as_deref(),
            ) else {
                continue;
            };
            let Some(mapped) = map_repo_path_to_cwd(root, trimmed, cwd) else {
                continue;
            };
            match by_file.get_mut(&mapped) {
                Some(entry) => {
                    entry.commits += 1;
                    entry.authors.insert(author.to_string());
                    if ts < entry.first_ts {
                        entry.first_ts = ts;
                        entry.first_date = date.to_string();
                    }
                    if ts > entry.last_ts {
                        entry.last_ts = ts;
                        entry.last_date = date.to_string();
                    }
                }
                None => {
                    let mut authors = HashSet::new();
                    authors.insert(author.to_string());
                    by_file.insert(
                        mapped.clone(),
                        GitLogEntry {
                            commits: 1,
                            authors,
                            first_ts: ts,
                            last_ts: ts,
                            first_date: date.to_string(),
                            last_date: date.to_string(),
                        },
                    );
                    order.push(mapped);
                }
            }
        }
    }

    order
        .into_iter()
        .filter_map(|file| by_file.remove(&file).map(|entry| (file, entry)))
        .collect()
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

const GIT_CHURN_METHODOLOGY: &str = r#"{"algorithm":"git_log_file_stats","signals":["commit count per file from git log --name-only","unique author count per file","first-seen and last-modified timestamps"],"confidence_formula":"high — derived directly from git history, which is ground truth for change frequency. Volatility buckets: stable (≤1 commit/week), active (≤3), volatile (>3).","limitations":["requires git history; returns empty on non-git repos","file renames are not followed (git log runs without --follow) and may split history","binary files counted but not semantically meaningful"]}"#;

const HOTSPOT_METHODOLOGY: &str = r#"{"algorithm":"tornhill_complexity_churn_hotspots","signals":["complexity: max cyclomatic complexity among symbols in the file","churn: number of git commits touching the file in the analysis window"],"confidence_formula":"score = max_cyclomatic × log(1 + commits). assessment buckets the score (≤3=low, ≤10=medium, >10=high). confidence_level counts signals that fired strongly (complexity > 10, commits > 5): 0=low, 1=medium, 2=multi_signal.","limitations":["heuristic triage ranking, not a validated risk metric — calibration (scripts/calibrate-health-metrics.mjs) shows churn correlates only moderately (Spearman ~0.3) with where bugs are later fixed","requires git history; falls back to complexity-only ranking when git is unavailable","max-per-file complexity is dominated by the single hottest function","analysis window is fixed by sinceDays — files outside the window are ignored","rename detection follows git defaults; aggressive renames may split history"]}"#;

fn methodology_from(raw: &str) -> Value {
    serde_json::from_str(raw).expect("methodology constant is valid JSON")
}

// ── get_git_churn ──────────────────────────────────────────────────────────

pub struct GetGitChurnTool;

fn call_get_git_churn(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let since_days = optional_i64(args, "since_days")?;
    if let Some(d) = since_days {
        check_range(d, "since_days", 1, 9_007_199_254_740_991)?;
    }
    let limit = optional_i64(args, "limit")?.unwrap_or(50);
    check_range(limit, "limit", 1, 500)?;
    let file_pattern = optional_str(args, "file_pattern")?;
    if let Some(p) = &file_pattern {
        check_max_len(p, "file_pattern", 256)?;
    }
    let _ = optional_enum(args, "output_format", &["json", "markdown", "toon", "auto"])?;

    if !is_git_repo(&ctx.project_root) {
        return Ok(json!({
            "message": "No git history available or no matching files",
            "results": [],
            "total": 0,
            "_methodology": methodology_from(GIT_CHURN_METHODOLOGY),
            "recommendations": [
                "get_git_churn needs git history — initialise a repository or use get_complexity_report for complexity-only triage."
            ],
        }));
    }
    let logs = collect_git_logs(&ctx.project_root, since_days);
    let mut results: Vec<Value> = Vec::new();
    for (file, data) in logs {
        if let Some(pattern) = &file_pattern {
            if !file.contains(pattern) {
                continue;
            }
        }
        let lifespan_ms = (data.last_ts - data.first_ts).max(0) as f64 * 1000.0;
        let lifespan_weeks = (lifespan_ms / (7.0 * 24.0 * 60.0 * 60.0 * 1000.0)).max(1.0);
        let churn_per_week = round2(data.commits as f64 / lifespan_weeks);
        let assessment = if churn_per_week <= 1.0 {
            "stable"
        } else if churn_per_week <= 3.0 {
            "active"
        } else {
            "volatile"
        };
        results.push(json!({
            "file": file,
            "commits": data.commits,
            "unique_authors": data.authors.len(),
            "first_seen": data.first_date,
            "last_modified": data.last_date,
            "churn_per_week": churn_per_week,
            "assessment": assessment,
        }));
    }
    results.sort_by(|a, b| {
        b["commits"]
            .as_i64()
            .unwrap_or(0)
            .cmp(&a["commits"].as_i64().unwrap_or(0))
            .then_with(|| {
                a["file"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["file"].as_str().unwrap_or(""))
            })
    });
    results.truncate(limit as usize);
    if results.is_empty() {
        let hint = if file_pattern.is_some() {
            "No files matched file_pattern — widen the substring or remove the filter."
        } else {
            "No commits matched the since_days window — increase since_days or remove it to scan all history."
        };
        return Ok(json!({
            "message": "No git history available or no matching files",
            "results": [],
            "total": 0,
            "_methodology": methodology_from(GIT_CHURN_METHODOLOGY),
            "recommendations": [hint],
        }));
    }
    let total = results.len();
    Ok(json!({ "results": results, "total": total }))
}

impl Tool for GetGitChurnTool {
    fn name(&self) -> &'static str {
        "get_git_churn"
    }
    fn description(&self) -> &'static str {
        schemas::get_git_churn_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_git_churn_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_git_churn_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_git_churn(ctx, args)
    }
    fn supports_toon(&self) -> bool {
        true
    }
}

// ── get_risk_hotspots ──────────────────────────────────────────────────────

pub struct GetRiskHotspotsTool;

fn max_cyclomatic_per_file(store: &Store) -> Result<Vec<(String, i64)>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT f.path, MAX(s.cyclomatic) AS max_cyclomatic \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             WHERE s.cyclomatic IS NOT NULL \
             GROUP BY f.path ORDER BY f.path",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(TraceError::db)?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

/// Shared with `get_minimal_context`.
pub(super) fn compute_hotspot_entries(
    store: &Store,
    cwd: &Path,
    since_days: Option<i64>,
    limit: i64,
    min_cyclomatic: i64,
) -> Result<Vec<Value>> {
    let file_complexity = max_cyclomatic_per_file(store)?;
    let roots = resolve_git_roots(cwd);
    let mut entries: Vec<Value> = Vec::new();

    if roots.is_empty() {
        for (file, max_cyclo) in file_complexity {
            if max_cyclo < min_cyclomatic {
                continue;
            }
            let assessment = if max_cyclo <= 3 {
                "low"
            } else if max_cyclo <= 10 {
                "medium"
            } else {
                "high"
            };
            entries.push(json!({
                "file": file,
                "max_cyclomatic": max_cyclo,
                "commits": Value::Null,
                "score": max_cyclo,
                "assessment": assessment,
                "confidence_level": "low",
                "signals_fired": if max_cyclo > 10 { 1 } else { 0 },
            }));
        }
    } else {
        let logs = collect_git_logs(cwd, Some(since_days.unwrap_or(90)));
        let stats: HashMap<String, GitLogEntry> = logs.into_iter().collect();
        for (file, max_cyclo) in file_complexity {
            if max_cyclo < min_cyclomatic {
                continue;
            }
            let covered = is_file_covered_by_git(&file, &roots, cwd);
            if !covered {
                let score = max_cyclo;
                let assessment = if score <= 3 {
                    "low"
                } else if score <= 10 {
                    "medium"
                } else {
                    "high"
                };
                entries.push(json!({
                    "file": file,
                    "max_cyclomatic": max_cyclo,
                    "commits": Value::Null,
                    "score": score,
                    "assessment": assessment,
                    "confidence_level": "low",
                    "signals_fired": if max_cyclo > 10 { 1 } else { 0 },
                }));
            } else {
                let commits = stats.get(&file).map(|e| e.commits).unwrap_or(0);
                let score = round2(max_cyclo as f64 * (1.0 + commits as f64).ln());
                if score <= 0.0 {
                    continue;
                }
                let assessment = if score <= 3.0 {
                    "low"
                } else if score <= 10.0 {
                    "medium"
                } else {
                    "high"
                };
                let signals_fired =
                    (if max_cyclo > 10 { 1 } else { 0 }) + (if commits > 5 { 1 } else { 0 });
                entries.push(json!({
                    "file": file,
                    "max_cyclomatic": max_cyclo,
                    "commits": commits,
                    "score": score,
                    "assessment": assessment,
                    "confidence_level": classify_confidence(signals_fired, 2),
                    "signals_fired": signals_fired,
                }));
            }
        }
    }

    entries.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["score"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a["file"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["file"].as_str().unwrap_or(""))
            })
    });
    entries.truncate(limit as usize);
    Ok(entries)
}

fn call_get_risk_hotspots(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let since_days = optional_i64(args, "since_days")?;
    if let Some(d) = since_days {
        check_range(d, "since_days", 1, 9_007_199_254_740_991)?;
    }
    let limit = optional_i64(args, "limit")?.unwrap_or(20);
    check_range(limit, "limit", 1, 100)?;
    let min_cyclomatic = optional_i64(args, "min_cyclomatic")?.unwrap_or(3);
    check_range(min_cyclomatic, "min_cyclomatic", 1, 9_007_199_254_740_991)?;
    let _ = optional_enum(args, "output_format", &["json", "markdown", "toon", "auto"])?;

    let results = compute_hotspot_entries(
        &ctx.store,
        &ctx.project_root,
        since_days,
        limit,
        min_cyclomatic,
    )?;
    let mut warnings: Vec<String> = Vec::new();
    let mut recommendations: Vec<String> = Vec::new();
    if !is_git_repo(&ctx.project_root) {
        warnings.push(
            "Git history unavailable. Falling back to complexity-only ranking; churn signal cannot fire, so all results are confidence_level=low.".into(),
        );
        recommendations.push(
            "Initialise git history and re-run to add churn to the ranking, or use get_complexity_report for a complexity-only view.".into(),
        );
    }
    if results.is_empty() {
        let mut payload = Map::new();
        payload.insert(
            "message".into(),
            json!("No hotspots found (no complex files with git churn)"),
        );
        payload.insert("hotspots".into(), json!([]));
        payload.insert("total".into(), json!(0));
        payload.insert("_methodology".into(), methodology_from(HOTSPOT_METHODOLOGY));
        if !warnings.is_empty() {
            payload.insert("_warnings".into(), json!(warnings));
        }
        recommendations.push(
            "Lower min_cyclomatic or increase since_days to widen the hotspot search.".into(),
        );
        payload.insert("recommendations".into(), json!(recommendations));
        return Ok(Value::Object(payload));
    }
    let total = results.len();
    let mut out = Map::new();
    out.insert("hotspots".into(), json!(results));
    out.insert("total".into(), json!(total));
    if !warnings.is_empty() {
        out.insert("_warnings".into(), json!(warnings));
    }
    if !recommendations.is_empty() {
        out.insert("recommendations".into(), json!(recommendations));
    }
    Ok(Value::Object(out))
}

impl Tool for GetRiskHotspotsTool {
    fn name(&self) -> &'static str {
        "get_risk_hotspots"
    }
    fn description(&self) -> &'static str {
        schemas::get_risk_hotspots_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_risk_hotspots_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_risk_hotspots_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_risk_hotspots(ctx, args)
    }
    fn supports_toon(&self) -> bool {
        true
    }
}

// ── get_artifacts ──────────────────────────────────────────────────────────

pub struct GetArtifactsTool;

fn artifact(
    category: &str,
    kind: &str,
    name: &str,
    file: &str,
    line: Option<i64>,
    details: Option<Value>,
) -> Value {
    let mut map = Map::new();
    map.insert("category".into(), json!(category));
    map.insert("kind".into(), json!(kind));
    map.insert("name".into(), json!(name));
    map.insert("file".into(), json!(file));
    if let Some(l) = line {
        map.insert("line".into(), json!(l));
    }
    if let Some(d) = details {
        map.insert("details".into(), d);
    }
    Value::Object(map)
}

fn call_get_artifacts(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let category = optional_enum(
        args,
        "category",
        &["database", "api", "infra", "ci", "config", "all"],
    )?
    .unwrap_or_else(|| "all".to_string());
    let query = optional_str(args, "query")?;
    if let Some(q) = &query {
        check_max_len(q, "query", 256)?;
    }
    let limit = optional_i64(args, "limit")?.unwrap_or(200);
    check_range(limit, "limit", 1, 1000)?;
    let conn = ctx.store.connection();
    let mut artifacts: Vec<Value> = Vec::new();

    let include = |cat: &str| category == "all" || category == cat;

    if include("database") {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT m.name, m.orm, m.collection_or_table, f.path, s.line_start \
             FROM orm_models m \
             LEFT JOIN files f ON m.file_id = f.id \
             LEFT JOIN symbols s ON s.file_id = f.id AND s.name = m.name AND s.kind = 'class' \
             ORDER BY f.path, m.name, m.id",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                ))
            }) {
                for row in rows.flatten() {
                    let mut details = Map::new();
                    details.insert("orm".into(), json!(row.1));
                    if let Some(table) = row.2 {
                        details.insert("table".into(), json!(table));
                    }
                    artifacts.push(artifact(
                        "database",
                        "orm_model",
                        &row.0,
                        row.3.as_deref().unwrap_or(""),
                        row.4,
                        Some(Value::Object(details)),
                    ));
                }
            }
        }
        if let Ok(mut stmt) = conn.prepare(
            "SELECT m.table_name, m.operation, f.path FROM migrations m LEFT JOIN files f ON m.file_id = f.id \
             ORDER BY f.path, m.table_name, m.operation, m.id",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    let mut details = Map::new();
                    if let Some(table) = &row.0 {
                        details.insert("table".into(), json!(table));
                    }
                    if let Some(operation) = &row.1 {
                        details.insert("operation".into(), json!(operation));
                    }
                    artifacts.push(artifact(
                        "database",
                        "migration",
                        row.0.as_deref().unwrap_or("unknown"),
                        row.2.as_deref().unwrap_or(""),
                        None,
                        (!details.is_empty()).then_some(Value::Object(details)),
                    ));
                }
            }
        }
    }

    if include("api") {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT r.uri, r.method, r.handler, r.middleware, f.path FROM routes r \
             LEFT JOIN files f ON r.file_id = f.id \
             WHERE r.method NOT IN ('STORE','SLICE','DISPATCH','TASK','SIGNAL','EVENT','LISTENER','SUBSCRIBE') \
             ORDER BY f.path, r.method, r.uri, r.id",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            }) {
                for row in rows.flatten() {
                    let mut details = Map::new();
                    details.insert("method".into(), json!(row.1));
                    details.insert("uri".into(), json!(row.0));
                    if let Some(handler) = row.2 {
                        details.insert("handler".into(), json!(handler));
                    }
                    if let Some(mw) = row.3 {
                        details.insert("middleware".into(), json!(mw));
                    }
                    artifacts.push(artifact(
                        "api",
                        "route",
                        &format!("{} {}", row.1, row.0),
                        row.4.as_deref().unwrap_or(""),
                        None,
                        Some(Value::Object(details)),
                    ));
                }
            }
        }
    }

    // yamlKind symbols shared by api/infra/ci/config
    if include("api") || include("infra") || include("ci") || include("config") {
        let mut stmt = conn
            .prepare(
                "SELECT s.name, s.metadata, f.path, s.line_start \
                 FROM symbols s JOIN files f ON s.file_id = f.id \
                 WHERE s.metadata LIKE '%\"yamlKind\"%' \
                 ORDER BY f.path, s.line_start, s.name",
            )
            .map_err(TraceError::db)?;
        let rows: Vec<(String, Option<String>, String, Option<i64>)> = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            })
            .map_err(TraceError::db)?
            .filter_map(|r| r.ok())
            .collect();
        for (name, metadata, file, line) in rows {
            let meta = parse_metadata(metadata.as_deref());
            let yaml_kind = meta.get("yamlKind").and_then(Value::as_str).unwrap_or("");
            if yaml_kind.is_empty() {
                continue;
            }
            if include("api") && yaml_kind == "endpoint" {
                let mut details = Map::new();
                if let Some(method) = meta.get("method").filter(|v| !v.is_null()) {
                    details.insert("method".into(), method.clone());
                }
                if let Some(path) = meta.get("path").filter(|v| !v.is_null()) {
                    details.insert("path".into(), path.clone());
                }
                artifacts.push(artifact(
                    "api",
                    "openapi_endpoint",
                    &name,
                    &file,
                    line,
                    (!details.is_empty()).then_some(Value::Object(details)),
                ));
            }
            if include("api") && yaml_kind == "schema" {
                artifacts.push(artifact("api", "openapi_schema", &name, &file, line, None));
            }
            if include("infra") {
                let infra_kinds = [
                    "service",
                    "image",
                    "port",
                    "volume",
                    "volumeDef",
                    "network",
                    "networkDef",
                    "k8sKind",
                    "k8sName",
                    "container",
                    "containerImage",
                    "volumeMount",
                    "configMapRef",
                    "secretRef",
                    "serviceSelector",
                    "chartName",
                ];
                if infra_kinds.contains(&yaml_kind) {
                    let details = meta.as_object().cloned().map(|mut map| {
                        map.remove("yamlKind");
                        Value::Object(map)
                    });
                    artifacts.push(artifact(
                        "infra",
                        yaml_kind,
                        &name,
                        &file,
                        line,
                        details.filter(|v| v.as_object().is_some_and(|m| !m.is_empty())),
                    ));
                }
            }
            if include("ci") && matches!(yaml_kind, "job" | "step" | "stage") {
                let details = meta.as_object().cloned().map(|mut map| {
                    map.remove("yamlKind");
                    Value::Object(map)
                });
                artifacts.push(artifact(
                    "ci",
                    yaml_kind,
                    &name,
                    &file,
                    line,
                    details.filter(|v| v.as_object().is_some_and(|m| !m.is_empty())),
                ));
            }
            if include("config") && yaml_kind == "envVar" {
                let env_name = meta
                    .get("key")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| name.clone());
                let mut details = Map::new();
                if let Some(service) = meta.get("service").filter(|v| !v.is_null()) {
                    details.insert("service".into(), service.clone());
                }
                artifacts.push(artifact(
                    "config",
                    "compose_env",
                    &env_name,
                    &file,
                    line,
                    (!details.is_empty()).then_some(Value::Object(details)),
                ));
            }
        }
    }

    if include("config") {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT ev.key, ev.value_type, ev.value_format, f.path \
             FROM env_vars ev JOIN files f ON ev.file_id = f.id \
             ORDER BY f.path, ev.line, ev.key",
        ) {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            }) {
                for row in rows.flatten() {
                    let mut details = Map::new();
                    details.insert("type".into(), json!(row.1));
                    if let Some(format) = row.2 {
                        details.insert("format".into(), json!(format));
                    }
                    artifacts.push(artifact(
                        "config",
                        "env_var",
                        &row.0,
                        &row.3,
                        None,
                        Some(Value::Object(details)),
                    ));
                }
            }
        }
    }

    if let Some(q) = &query {
        let q = q.to_ascii_lowercase();
        artifacts.retain(|a| {
            let name = a["name"].as_str().unwrap_or("").to_ascii_lowercase();
            let kind = a["kind"].as_str().unwrap_or("").to_ascii_lowercase();
            let file = a["file"].as_str().unwrap_or("").to_ascii_lowercase();
            name.contains(&q) || kind.contains(&q) || file.contains(&q)
        });
    }
    let total_matched = artifacts.len();
    artifacts.truncate(limit as usize);
    let truncated = artifacts.len() < total_matched;

    let mut summary: Map<String, Value> = Map::new();
    for a in &artifacts {
        if let Some(cat) = a["category"].as_str() {
            let entry = summary.entry(cat.to_string()).or_insert_with(|| json!(0));
            if let Some(n) = entry.as_i64() {
                *entry = json!(n + 1);
            }
        }
    }
    if truncated {
        Ok(json!({
            "artifacts": artifacts,
            "summary": summary,
            "truncated": true,
            "total_matching": total_matched,
        }))
    } else {
        Ok(json!({ "artifacts": artifacts, "summary": summary }))
    }
}

impl Tool for GetArtifactsTool {
    fn name(&self) -> &'static str {
        "get_artifacts"
    }
    fn description(&self) -> &'static str {
        schemas::get_artifacts_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_artifacts_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_artifacts_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_artifacts(ctx, args)
    }
}

// ── plan_batch_change ──────────────────────────────────────────────────────

pub struct PlanBatchChangeTool;

fn generate_pr_template(
    package: &str,
    from_version: Option<&str>,
    to_version: Option<&str>,
    breaking_changes: &[String],
    affected: &[Value],
    risk: &str,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("## Update `{package}`"));
    if let (Some(from), Some(to)) = (from_version, to_version) {
        lines.push(format!("`{from}` → `{to}`"));
    }
    lines.push(String::new());
    lines.push("### Impact".into());
    lines.push(format!("- **Risk level**: {risk}"));
    lines.push(format!("- **Affected files**: {}", affected.len()));
    lines.push(String::new());
    if !breaking_changes.is_empty() {
        lines.push("### Breaking Changes".into());
        for bc in breaking_changes {
            lines.push(format!("- {bc}"));
        }
        lines.push(String::new());
    }
    if !affected.is_empty() {
        lines.push("### Affected Files".into());
        for af in affected.iter().take(20) {
            let file = af["file"].as_str().unwrap_or("");
            let line_refs: Vec<i64> = af["line_references"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_i64()).collect())
                .unwrap_or_default();
            let refs = if line_refs.is_empty() {
                String::new()
            } else {
                format!(
                    " (lines: {})",
                    line_refs
                        .iter()
                        .map(|l| l.to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            lines.push(format!("- `{file}`{refs}"));
            let imports: Vec<&str> = af["imports"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            if !imports.is_empty() {
                lines.push(format!("  - Imports: {}", imports.join(", ")));
            }
        }
        if affected.len() > 20 {
            lines.push(format!("- ... and {} more files", affected.len() - 20));
        }
        lines.push(String::new());
    }
    lines.push("### Checklist".into());
    lines.push("- [ ] Update package version in manifest".into());
    lines.push("- [ ] Run full test suite".into());
    if !breaking_changes.is_empty() {
        lines.push("- [ ] Address all breaking changes listed above".into());
    }
    lines.push("- [ ] Verify affected files compile correctly".into());
    lines.push("- [ ] Manual smoke test for critical paths".into());
    lines.join("\n")
}

fn call_plan_batch_change(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let package = require_str(args, "package")?.to_string();
    check_max_len(&package, "package", 256)?;
    let from_version = optional_str(args, "from_version")?;
    if let Some(v) = &from_version {
        check_max_len(v, "from_version", 64)?;
    }
    let to_version = optional_str(args, "to_version")?;
    if let Some(v) = &to_version {
        check_max_len(v, "to_version", 64)?;
    }
    let breaking_changes = optional_str_array(args, "breaking_changes")?.unwrap_or_default();
    if breaking_changes.len() > 20 {
        return Err(TraceError::InvalidInput(
            "breaking_changes must have at most 20 items".into(),
        ));
    }
    for bc in &breaking_changes {
        check_max_len(bc, "breaking_changes", 500)?;
    }

    let conn = ctx.store.connection();
    let mut file_order: Vec<(String, i64)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add_files = |rows: Vec<(String, i64)>| {
        for (path, id) in rows {
            if seen.insert(path.clone()) {
                file_order.push((path, id));
            }
        }
    };

    // 1. symbol metadata module references
    let mut files: Vec<(String, i64)> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT f.path, f.id FROM symbols s JOIN files f ON s.file_id = f.id WHERE s.metadata LIKE ?1 ORDER BY f.path",
    ) {
        if let Ok(rows) = stmt.query_map([format!("%\"module\":\"{package}%")], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        }) {
            files.extend(rows.filter_map(|r| r.ok()));
        }
    }
    add_files(files);

    // 2. direct symbol references
    let mut direct: Vec<(String, i64)> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT f.path, f.id FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE (s.symbol_id LIKE ?1 OR s.fqn LIKE ?1 OR s.name LIKE ?1) \
         AND f.path NOT LIKE '%node_modules%' AND f.path NOT LIKE '%vendor%'",
    ) {
        let pat = format!("%{package}%");
        if let Ok(rows) = stmt.query_map([pat], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        }) {
            direct.extend(rows.filter_map(|r| r.ok()));
        }
    }
    add_files(direct);

    // 3. import edges referencing package
    let mut edges: Vec<(String, i64)> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT f.path, f.id FROM edges e \
         JOIN edge_types et ON e.edge_type_id = et.id \
         JOIN nodes ns ON e.source_node_id = ns.id AND ns.node_type = 'symbol' \
         JOIN symbols ss ON ns.ref_id = ss.id \
         JOIN files f ON ss.file_id = f.id \
         WHERE et.name IN ('imports', 'requires') AND e.metadata LIKE ?1",
    ) {
        if let Ok(rows) = stmt.query_map([format!("%{package}%")], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        }) {
            edges.extend(rows.filter_map(|r| r.ok()));
        }
    }
    add_files(edges);

    let tail = package
        .split('/')
        .next_back()
        .unwrap_or(&package)
        .to_string();
    let mut affected_files: Vec<Value> = Vec::new();
    for (file_path, file_id) in &file_order {
        let mut stmt = match conn
            .prepare("SELECT name, symbol_id, line_start, metadata FROM symbols WHERE file_id = ?1")
        {
            Ok(s) => s,
            Err(_) => continue,
        };
        let rows: Vec<(String, String, Option<i64>, Option<String>)> = stmt
            .query_map([file_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map(|r| r.filter_map(|x| x.ok()).collect())
            .unwrap_or_default();
        let mut imports: Vec<String> = Vec::new();
        let mut symbols_using: Vec<String> = Vec::new();
        let mut line_refs: Vec<i64> = Vec::new();
        for (name, symbol_id, line_start, metadata) in rows {
            let meta = parse_metadata(metadata.as_deref());
            let module_match = meta
                .get("module")
                .and_then(Value::as_str)
                .map(|m| m.contains(&package))
                .unwrap_or(false);
            if module_match {
                if !imports.contains(&name) {
                    imports.push(name.clone());
                }
                if let Some(l) = line_start {
                    line_refs.push(l);
                }
            }
            if symbol_id.contains(&package) || name.contains(&tail) {
                if !symbols_using.contains(&name) {
                    symbols_using.push(name);
                }
                if let Some(l) = line_start {
                    line_refs.push(l);
                }
            }
        }
        line_refs.sort_unstable();
        line_refs.dedup();
        affected_files.push(json!({
            "file": file_path,
            "imports": imports,
            "symbols_using": symbols_using,
            "line_references": line_refs,
        }));
    }

    affected_files.sort_by(|a, b| {
        a["file"]
            .as_str()
            .unwrap_or("")
            .cmp(b["file"].as_str().unwrap_or(""))
    });
    let risk = if affected_files.len() > 20 {
        "high"
    } else if affected_files.len() > 5 {
        "medium"
    } else {
        "low"
    };
    let pr_template = generate_pr_template(
        &package,
        from_version.as_deref(),
        to_version.as_deref(),
        &breaking_changes,
        &affected_files,
        risk,
    );
    let mut out = Map::new();
    out.insert("package".into(), json!(package));
    if let Some(v) = from_version {
        out.insert("from_version".into(), json!(v));
    }
    if let Some(v) = to_version {
        out.insert("to_version".into(), json!(v));
    }
    let affected_count = affected_files.len();
    out.insert("affected_files".into(), json!(affected_files));
    out.insert("affected_count".into(), json!(affected_count));
    out.insert("breaking_changes".into(), json!(breaking_changes));
    out.insert("pr_template".into(), json!(pr_template));
    out.insert("risk_level".into(), json!(risk));
    if affected_count == 0 {
        out.insert(
            "recommendations".into(),
            json!([
                "No indexed files reference this package — confirm the package name, or run reindex after installing it so imports are indexed."
            ]),
        );
    }
    Ok(Value::Object(out))
}

impl Tool for PlanBatchChangeTool {
    fn name(&self) -> &'static str {
        "plan_batch_change"
    }
    fn description(&self) -> &'static str {
        schemas::plan_batch_change_description()
    }
    fn input_schema(&self) -> Value {
        schemas::plan_batch_change_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::plan_batch_change_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_plan_batch_change(ctx, args)
    }
}

// ── get_complexity_report ──────────────────────────────────────────────────

pub struct GetComplexityReportTool;

fn call_get_complexity_report(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let file_path = match optional_str(args, "file_path")? {
        Some(p) => {
            check_max_len(&p, "file_path", 512)?;
            let Some(abs) = resolve_contained(&ctx.project_root, &p) else {
                return Err(TraceError::InvalidInput(format!(
                    "path escapes project root: {p}. Pass a path relative to {} instead.",
                    ctx.project_root.display()
                )));
            };
            Some(relative_path(&ctx.project_root, &abs))
        }
        None => None,
    };
    let min_cyclomatic = optional_i64(args, "min_cyclomatic")?;
    if let Some(v) = min_cyclomatic {
        check_range(v, "min_cyclomatic", 1, 9_007_199_254_740_991)?;
    }
    let limit = optional_i64(args, "limit")?.unwrap_or(30);
    check_range(limit, "limit", 1, 200)?;
    let sort_by = optional_enum(args, "sort_by", &["cyclomatic", "nesting", "params"])?
        .unwrap_or_else(|| "cyclomatic".to_string());
    let _ = optional_enum(args, "output_format", &["json", "markdown", "toon", "auto"])?;

    let sort_col = match sort_by.as_str() {
        "nesting" => "s.max_nesting",
        "params" => "s.param_count",
        _ => "s.cyclomatic",
    };
    let threshold = min_cyclomatic.unwrap_or(if file_path.is_some() { 1 } else { 5 });

    let conn = ctx.store.connection();
    let sql = format!(
        "SELECT s.symbol_id, s.name, s.kind, f.path AS file, s.line_start AS line, \
         s.cyclomatic, s.max_nesting, s.param_count \
         FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.cyclomatic IS NOT NULL AND s.cyclomatic >= ?1{} \
         ORDER BY {sort_col} DESC, s.cyclomatic DESC, f.path ASC, s.line_start ASC, s.symbol_id ASC \
         LIMIT ?{}",
        if file_path.is_some() {
            " AND f.path = ?2"
        } else {
            ""
        },
        if file_path.is_some() { 3 } else { 2 }
    );
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Value> {
        Ok(json!({
            "symbol_id": row.get::<_, String>(0)?,
            "name": row.get::<_, String>(1)?,
            "kind": row.get::<_, String>(2)?,
            "file": row.get::<_, String>(3)?,
            "line": row.get::<_, Option<i64>>(4)?,
            "cyclomatic": row.get::<_, Option<i64>>(5)?,
            "max_nesting": row.get::<_, Option<i64>>(6)?,
            "param_count": row.get::<_, Option<i64>>(7)?,
        }))
    };
    let symbols: Vec<Value> = match &file_path {
        Some(path) => {
            let mapped = stmt
                .query_map(rusqlite::params![threshold, path, limit], map_row)
                .map_err(TraceError::db)?;
            mapped.filter_map(|r| r.ok()).collect()
        }
        None => {
            let mapped = stmt
                .query_map(rusqlite::params![threshold, limit], map_row)
                .map_err(TraceError::db)?;
            mapped.filter_map(|r| r.ok()).collect()
        }
    };
    let total = symbols.len();
    let mut out = Map::new();
    out.insert("symbols".into(), json!(symbols));
    out.insert("total".into(), json!(total));
    if total as i64 >= limit {
        let count_sql = format!(
            "SELECT COUNT(*) FROM symbols s JOIN files f ON s.file_id = f.id \
             WHERE s.cyclomatic IS NOT NULL AND s.cyclomatic >= ?1{}",
            if file_path.is_some() {
                " AND f.path = ?2"
            } else {
                ""
            }
        );
        let total_matching: i64 = match &file_path {
            Some(path) => conn
                .query_row(&count_sql, rusqlite::params![threshold, path], |row| {
                    row.get(0)
                })
                .unwrap_or(total as i64),
            None => conn
                .query_row(&count_sql, rusqlite::params![threshold], |row| row.get(0))
                .unwrap_or(total as i64),
        };
        if total_matching > total as i64 {
            out.insert("truncated".into(), json!(true));
            out.insert("total_matching".into(), json!(total_matching));
        }
    }
    if total == 0 {
        out.insert(
            "recommendations".into(),
            json!([
                format!(
                    "No symbols met the complexity threshold (min_cyclomatic={threshold}{}). Lower min_cyclomatic or omit it to widen the report.",
                    if file_path.is_some() { ", file-scoped default=1" } else { ", project default=5" }
                )
            ]),
        );
    }
    Ok(Value::Object(out))
}

impl Tool for GetComplexityReportTool {
    fn name(&self) -> &'static str {
        "get_complexity_report"
    }
    fn description(&self) -> &'static str {
        schemas::get_complexity_report_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_complexity_report_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_complexity_report_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_complexity_report(ctx, args)
    }
    fn supports_toon(&self) -> bool {
        true
    }
}

// ── check_rename ───────────────────────────────────────────────────────────

pub struct CheckRenameTool;

fn call_check_rename(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let symbol_id = require_str_allow_empty(args, "symbol_id")?.to_string();
    check_max_len(&symbol_id, "symbol_id", 512)?;
    let target_name = require_str(args, "target_name")?.to_string();
    check_max_len(&target_name, "target_name", 256)?;

    let store = &ctx.store;
    let conn = store.connection();
    let Some(symbol) = store.get_symbol_by_symbol_id(&symbol_id)? else {
        return Ok(json!({
            "symbol_id": symbol_id,
            "current_name": "",
            "target_name": target_name,
            "safe": false,
            "conflicts": [],
            "reason": "symbol_not_found",
            "recommendations": [
                "No indexed symbol matches symbol_id. Use search to resolve the correct symbol_id (format path/to/file.ts::Name#kind), then retry check_rename."
            ],
        }));
    };
    let target_lower = target_name.to_ascii_lowercase();
    let mut conflicts: Vec<Value> = Vec::new();
    let own_file_path = store
        .get_file_by_id(symbol.file_id)?
        .map(|f| f.path)
        .unwrap_or_else(|| format!("[file:{}]", symbol.file_id));

    // 1. Same-file collisions
    for other in store.get_symbols_by_file(symbol.file_id)? {
        if other.id == symbol.id {
            continue;
        }
        if other.name.to_ascii_lowercase() == target_lower {
            conflicts.push(json!({
                "file": own_file_path,
                "existing_symbol_id": other.symbol_id,
                "existing_name": other.name,
                "kind": other.kind,
                "line": other.line_start,
                "reason": "same_file",
            }));
        }
    }

    // 2. Importing files collisions
    let file_node_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM nodes WHERE node_type = 'file' AND ref_id = ?1",
            [symbol.file_id],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    if let Some(file_node_id) = file_node_id {
        let mut incoming_importing: Vec<i64> = Vec::new();
        let mut seen: HashSet<i64> = HashSet::new();
        if let Ok(mut stmt) =
            conn.prepare("SELECT source_node_id FROM edges WHERE target_node_id = ?1")
        {
            if let Ok(rows) = stmt.query_map([file_node_id], |row| row.get::<_, i64>(0)) {
                for source_node_id in rows.filter_map(|r| r.ok()) {
                    let node: Option<(String, i64)> = conn
                        .query_row(
                            "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                            [source_node_id],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()
                        .ok()
                        .flatten();
                    if let Some((node_type, ref_id)) = node {
                        let importing_file_id = if node_type == "file" {
                            Some(ref_id)
                        } else if node_type == "symbol" {
                            conn.query_row(
                                "SELECT file_id FROM symbols WHERE id = ?1",
                                [ref_id],
                                |row| row.get::<_, i64>(0),
                            )
                            .optional()
                            .ok()
                            .flatten()
                        } else {
                            None
                        };
                        if let Some(id) = importing_file_id {
                            if seen.insert(id) {
                                incoming_importing.push(id);
                            }
                        }
                    }
                }
            }
        }
        incoming_importing.sort_unstable();
        for importing_file_id in incoming_importing {
            if importing_file_id == symbol.file_id {
                continue;
            }
            let importing_path = store
                .get_file_by_id(importing_file_id)?
                .map(|f| f.path)
                .unwrap_or_else(|| format!("[file:{importing_file_id}]"));
            for other in store.get_symbols_by_file(importing_file_id)? {
                if other.name.to_ascii_lowercase() == target_lower {
                    conflicts.push(json!({
                        "file": importing_path,
                        "existing_symbol_id": other.symbol_id,
                        "existing_name": other.name,
                        "kind": other.kind,
                        "line": other.line_start,
                        "reason": "importing_file",
                    }));
                }
            }
        }
    }

    let safe = conflicts.is_empty();
    if safe {
        return Ok(json!({
            "symbol_id": symbol_id,
            "current_name": symbol.name,
            "target_name": target_name,
            "safe": true,
            "conflicts": conflicts,
        }));
    }
    conflicts.sort_by(|a, b| {
        let reason_rank = |r: &Value| match r.as_str().unwrap_or("") {
            "same_file" => 0,
            "importing_file" => 1,
            _ => 2,
        };
        reason_rank(&a["reason"])
            .cmp(&reason_rank(&b["reason"]))
            .then_with(|| {
                a["file"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["file"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                a["line"]
                    .as_i64()
                    .unwrap_or(i64::MAX)
                    .cmp(&b["line"].as_i64().unwrap_or(i64::MAX))
            })
            .then_with(|| {
                a["existing_symbol_id"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["existing_symbol_id"].as_str().unwrap_or(""))
            })
    });
    let same_file = conflicts
        .iter()
        .filter(|c| c["reason"] == "same_file")
        .count();
    let importing_file = conflicts
        .iter()
        .filter(|c| c["reason"] == "importing_file")
        .count();
    Ok(json!({
        "symbol_id": symbol_id,
        "current_name": symbol.name,
        "target_name": target_name,
        "safe": false,
        "conflicts": conflicts,
        "summary": {
            "total": same_file + importing_file,
            "same_file": same_file,
            "importing_file": importing_file,
        },
        "recommendations": [
            format!(
                "Rename target collides with {} existing symbol(s) — pick a different target_name or resolve the listed conflicts first.",
                same_file + importing_file
            )
        ],
    }))
}

impl Tool for CheckRenameTool {
    fn name(&self) -> &'static str {
        "check_rename"
    }
    fn description(&self) -> &'static str {
        schemas::check_rename_description()
    }
    fn input_schema(&self) -> Value {
        schemas::check_rename_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::check_rename_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_check_rename(ctx, args)
    }
}

#[cfg(test)]
mod bounded_command_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn read_capped_accepts_within_limit_and_rejects_overflow() {
        let ok = AtomicBool::new(false);
        let data = vec![b'a'; 16];
        let read = read_capped(Cursor::new(data.clone()), 16, &ok).expect("within limit");
        assert_eq!(read, data);
        assert!(!ok.load(Ordering::Relaxed));

        let over = AtomicBool::new(false);
        assert!(read_capped(Cursor::new(data), 15, &over).is_none());
        assert!(over.load(Ordering::Relaxed));
    }

    #[cfg(unix)]
    #[test]
    fn run_command_bounded_captures_small_output() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "printf hello"]);
        assert_eq!(
            run_command_bounded(cmd, Duration::from_secs(5), 1024).as_deref(),
            Some("hello")
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_command_bounded_kills_on_output_overflow() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "head -c 100000 /dev/zero"]);
        let started = Instant::now();
        let out = run_command_bounded(cmd, Duration::from_secs(5), 1024);
        assert!(out.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "overflow should kill the child quickly"
        );
    }

    #[cfg(unix)]
    #[test]
    fn run_command_bounded_kills_on_timeout() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 5"]);
        let started = Instant::now();
        let out = run_command_bounded(cmd, Duration::from_millis(100), 1024);
        assert!(out.is_none());
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "timeout should return promptly (took {:?})",
            started.elapsed()
        );
    }
}
