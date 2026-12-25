// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Filesystem watcher with TS-compatible debounce, filtering, dropped-event
//! tally and reconcile storm breaker.
//!
//! Mirrors `src/indexer/watcher.ts` semantics:
//! - changes (create/update) accumulate in a debounce queue and fire one
//!   batch per quiet window (`DEFAULT_DEBOUNCE_MS = 300`);
//! - deletions fire immediately (`onDeletes`);
//! - SQLite sidecars, hot-churn runtime state, ignored dirs and configured
//!   exclude/include globs are dropped before the debounce queue;
//! - a bulk overflow reports a "dropped events" drop, counted in the
//!   process-wide tally, and reconciled through the storm breaker (after
//!   `RECONCILE_STORM_THRESHOLD` drops inside `RECONCILE_STORM_WINDOW_MS`,
//!   further drops coalesce into one trailing reconcile after
//!   `RECONCILE_STORM_COOLDOWN_MS`).
//!
//! The transport is a polling snapshot walker (no native dependency): each
//! scan walks the root with the indexer's own ignore stack and diffs
//! `(size, mtime_ms)`. A change set larger than the configured batch cap is
//! treated like an OS event-queue overflow and repaired by a full reconcile.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use trace_index::{walk_repo_report, CancelToken, PathFilter, WalkOptions, WalkedFile};

use crate::time::now_ms;

/// Debounce window in ms — coalesces rapid saves from editors.
pub const DEFAULT_DEBOUNCE_MS: u64 = 300;
/// Default polling scan cadence (ms) for the snapshot watcher. Small trees
/// are polled at this base cadence; larger trees back off adaptively.
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 1_000;
/// Ceiling for the file-count adaptive poll interval (ms). The walk-duration
/// floor is not clamped here: a slow walk always leaves idle time between
/// scans (see [`adaptive_poll_interval_ms`]).
pub const MAX_ADAPTIVE_POLL_INTERVAL_MS: u64 = 30_000;
/// Ceiling for idle backoff on unchanged trees (ms).
pub const MAX_IDLE_POLL_INTERVAL_MS: u64 = 10_000;
/// Number of consecutive unchanged scans that double the poll interval before
/// the idle ceiling is reached (base × 16).
const IDLE_BACKOFF_MAX_SHIFT: u32 = 4;
/// A walk that took `d` ms sets an uncapped floor of `d * factor` before the
/// next scan so each watcher stays well below one core of walk duty, even
/// when one walk takes longer than the file-count ceiling.
const WALK_DURATION_POLL_FACTOR: u64 = 10;
/// `(max_files, multiplier)` tiers for scaling the configured base interval.
const POLL_INTERVAL_TIERS: &[(usize, u64)] = &[(1_000, 1), (10_000, 2), (25_000, 5), (50_000, 10)];
/// Multiplier above the largest tier (> 50k files).
const POLL_INTERVAL_ABOVE_TIERS_MULTIPLIER: u64 = 20;
/// Bound for one native `subscribe()` round-trip (TS parity constant).
pub const WATCHER_SUBSCRIBE_TIMEOUT_MS: u64 = 60_000;
/// Change count in one scan at/above which the event is treated as an
/// overflow drop and repaired by a full reconcile walk.
pub const DEFAULT_MAX_CHANGED_PER_SCAN: usize = 1_024;
/// Reconcile storm window: drops within this window count toward the
/// threshold.
pub const RECONCILE_STORM_WINDOW_MS: u64 = 5 * 60_000;
/// Drops inside the window before the breaker opens.
pub const RECONCILE_STORM_THRESHOLD: usize = 3;
/// How long the breaker stays open once tripped.
pub const RECONCILE_STORM_COOLDOWN_MS: u64 = 5 * 60_000;

// ── Process-wide dropped-event tally ─────────────────────────────────────

/// Process-wide tally of drop reports, reconcile passes they triggered and
/// reports coalesced by the storm breaker (mirrors `getDroppedEventStats`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DroppedEventStats {
    pub drops: u64,
    pub reconciles: u64,
    pub suppressed: u64,
}

static DROPS: AtomicU64 = AtomicU64::new(0);
static RECONCILES: AtomicU64 = AtomicU64::new(0);
static SUPPRESSED: AtomicU64 = AtomicU64::new(0);

/// Snapshot the process-wide dropped-event tally.
pub fn get_dropped_event_stats() -> DroppedEventStats {
    DroppedEventStats {
        drops: DROPS.load(Ordering::Relaxed),
        reconciles: RECONCILES.load(Ordering::Relaxed),
        suppressed: SUPPRESSED.load(Ordering::Relaxed),
    }
}

/// Test-only reset of the process-wide tally.
pub fn reset_dropped_event_stats() {
    DROPS.store(0, Ordering::Relaxed);
    RECONCILES.store(0, Ordering::Relaxed);
    SUPPRESSED.store(0, Ordering::Relaxed);
}

// ── Path filters ─────────────────────────────────────────────────────────

/// True when the basename ends in a SQLite sidecar suffix (`-wal`, `-shm`,
/// `-journal`), matched on the basename so directories ending in `-wal` do
/// not hide their contents (TS `isSqliteSidecarPath`).
pub fn is_sqlite_sidecar_path(path: &str) -> bool {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    ["-wal", "-shm", "-journal"]
        .iter()
        .any(|suffix| base.ends_with(suffix))
}

const SOURCE_DIR_SEGMENTS: &[&str] = &["src", "lib", "packages", "internal", "app"];
const HOT_CHURN_BASENAMES: &[&str] = &["gateway.heartbeat", ".tick.lock"];
const ML_WEIGHT_DIRECTORIES: &[&str] = &["runs", "artifacts", "checkpoints", "train", "ocr_train"];
const BROWSER_CACHE_SEGMENTS: &[&str] = &[
    "cache_data",
    "code cache",
    "gpucache",
    "gpupersistentcache",
    "dawngraphitecache",
    "dawnwebgpucache",
    "graphitedawncache",
    "shadercache",
    "grshadercache",
    "cache2",
    "startupcache",
    "jumplistcache",
    "webkitcache",
];
const NON_PHP_SOURCE_EXTS: &[&str] = &[
    ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".py", ".go", ".rs", ".java", ".c", ".cpp",
    ".cs", ".rb", ".swift", ".kt", ".scala",
];

/// Target of a Claude Code atomic-write sibling, or `None` for other paths
/// (TS `atomicWriteTargetPath`): `<name>.<ext>.tmp.<digits>.<hex8+>`.
pub fn atomic_write_target_path(path: &str) -> Option<String> {
    let base = path.rsplit(['/', '\\']).next().unwrap_or("");
    // `<stem>.<ext>.tmp.<digits>.<hex>=8+` — split from the right.
    let mut parts = base.rsplitn(4, '.');
    let hex = parts.next()?;
    let digits = parts.next()?;
    let tmp = parts.next()?;
    let stem = parts.next()?;
    if tmp != "tmp"
        || !stem.contains('.')
        || stem.starts_with('.')
        || digits.is_empty()
        || !digits.chars().all(|c| c.is_ascii_digit())
        || hex.len() < 8
        || !hex.chars().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    let target = stem;
    let prefix_len = path.len() - base.len();
    Some(format!("{}{target}", &path[..prefix_len]))
}

/// Whether a project-relative (or absolute) path is hot-churn runtime state
/// (mirrors `isHotChurnPath` in `src/utils/hot-churn.ts`).
pub fn is_hot_churn_path(path: &str) -> bool {
    let segments: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return false;
    }
    let base = segments[segments.len() - 1].to_ascii_lowercase();
    if HOT_CHURN_BASENAMES.contains(&base.as_str()) {
        return true;
    }
    if atomic_write_target_path(path).is_some() {
        return true;
    }
    let parents_lc: Vec<String> = segments[..segments.len() - 1]
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if parents_lc
        .iter()
        .any(|s| BROWSER_CACHE_SEGMENTS.contains(&s.as_str()))
        || BROWSER_CACHE_SEGMENTS.contains(&base.as_str())
    {
        return true;
    }
    if parents_lc.iter().any(|s| s == "service worker")
        && (parents_lc.iter().any(|s| s == "cachestorage")
            || parents_lc.iter().any(|s| s == "scriptcache")
            || base == "cachestorage"
            || base == "scriptcache")
    {
        return true;
    }
    if base.starts_with("ticker_") && parents_lc.iter().any(|s| s == "cron") {
        return true;
    }
    if base.starts_with('.') && base.ends_with(".tmp") {
        if (base.starts_with(".hb_") || base.starts_with(".gateway_"))
            && (parents_lc.iter().any(|s| s == "cron") || parents_lc.iter().any(|s| s == "state"))
        {
            return true;
        }
        if base.starts_with(".reasoning_caps_") && parents_lc.iter().any(|s| s == "cache") {
            return true;
        }
    }
    if (base.ends_with(".npz.tmp") || base.ends_with(".onnx.data.tmp"))
        && parents_lc
            .iter()
            .any(|s| s == "artifacts" || s == "checkpoints")
    {
        return true;
    }
    if (base.ends_with(".pt.tmp") || base.ends_with(".pth.tmp"))
        && parents_lc
            .iter()
            .any(|s| ML_WEIGHT_DIRECTORIES.contains(&s.as_str()))
    {
        return true;
    }
    if base.ends_with(".log")
        && parents_lc
            .iter()
            .any(|s| ML_WEIGHT_DIRECTORIES.contains(&s.as_str()))
    {
        return true;
    }
    // Laravel runtime storage churn: `storage/framework/*`, `storage/logs/*`.
    for i in 0..segments.len().saturating_sub(1) {
        if segments[i].eq_ignore_ascii_case("storage") {
            let next = segments[i + 1].to_ascii_lowercase();
            if next == "framework" || next == "logs" {
                let prefix: Vec<String> = segments[..i]
                    .iter()
                    .map(|s| s.to_ascii_lowercase())
                    .collect();
                if prefix
                    .iter()
                    .any(|s| SOURCE_DIR_SEGMENTS.contains(&s.as_str()))
                {
                    break;
                }
                let ext = base.rfind('.').map(|idx| base[idx..].to_string());
                if ext
                    .as_deref()
                    .map(|e| NON_PHP_SOURCE_EXTS.contains(&e))
                    .unwrap_or(false)
                {
                    break;
                }
                return true;
            }
        }
    }
    // Codex CLI REPL active executions.
    for i in 0..segments.len().saturating_sub(1) {
        if segments[i].eq_ignore_ascii_case("node_repl")
            && segments[i + 1].eq_ignore_ascii_case("active_execs")
        {
            let prefix: Vec<String> = segments[..i]
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            if prefix
                .iter()
                .any(|s| SOURCE_DIR_SEGMENTS.contains(&s.as_str()))
            {
                break;
            }
            return true;
        }
    }
    // Codex CLI command execution trampolines: `tmp/arg0-*/*`.
    for i in 0..segments.len().saturating_sub(1) {
        if segments[i].eq_ignore_ascii_case("tmp")
            && segments[i + 1].to_ascii_lowercase().starts_with("arg0-")
        {
            let prefix: Vec<String> = segments[..i]
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            if prefix
                .iter()
                .any(|s| SOURCE_DIR_SEGMENTS.contains(&s.as_str()))
            {
                break;
            }
            return true;
        }
    }
    // Codex plugin installation scratch trees.
    for i in 0..segments.len().saturating_sub(1) {
        if segments[i].eq_ignore_ascii_case("plugins")
            && segments[i + 1].eq_ignore_ascii_case("cache")
        {
            let prefix: Vec<String> = segments[..i]
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            if prefix
                .iter()
                .any(|s| SOURCE_DIR_SEGMENTS.contains(&s.as_str()))
            {
                break;
            }
            let remainder: Vec<String> = segments[i + 2..]
                .iter()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            if remainder.iter().any(|s| s.starts_with("plugin-install-")) {
                return true;
            }
        }
    }
    // Codex CLI shell state snapshots: `shell_snapshots/*.sh`.
    if base.ends_with(".sh") {
        for i in 0..segments.len().saturating_sub(1) {
            if segments[i].eq_ignore_ascii_case("shell_snapshots") {
                let prefix: Vec<String> = segments[..i]
                    .iter()
                    .map(|s| s.to_ascii_lowercase())
                    .collect();
                if prefix
                    .iter()
                    .any(|s| SOURCE_DIR_SEGMENTS.contains(&s.as_str()))
                {
                    break;
                }
                return true;
            }
        }
    }
    false
}

// ── Minimal path glob matcher (picomatch subset) ─────────────────────────

/// Match `path` against `pattern` with `**` (any number of segments), `*`
/// (any run within a segment) and `?` (one character). Relative paths use
/// forward slashes.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let pat: Vec<&str> = pattern
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    let parts: Vec<&str> = path
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect();
    match_segments(&pat, &parts)
}

fn match_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.first() {
        None => path.is_empty(),
        Some(&"**") => {
            // `**` matches zero or more segments.
            if match_segments(&pattern[1..], path) {
                return true;
            }
            !path.is_empty() && match_segments(pattern, &path[1..])
        }
        Some(seg) => {
            !path.is_empty()
                && segment_match(seg, path[0])
                && match_segments(&pattern[1..], &path[1..])
        }
    }
}

fn segment_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let mut pi = 0usize;
    let mut ti = 0usize;
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(star_idx) = star {
            pi = star_idx + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

// ── Watch options and path eligibility ───────────────────────────────────

/// Watcher configuration (defaults mirror the TS watcher).
#[derive(Debug, Clone)]
pub struct WatchOptions {
    pub debounce_ms: u64,
    pub poll_interval_ms: u64,
    pub max_file_bytes: u64,
    pub ignored_dirs: Vec<String>,
    /// Project include/exclude/ignore filter shared with indexing/preflight.
    pub filter: Option<Arc<PathFilter>>,
    /// Config `exclude` globs (project-relative).
    pub exclude_globs: Vec<String>,
    /// Config `include` globs; empty means every eligible file.
    pub include_globs: Vec<String>,
    /// Registered descendant project globs (`child/**`) owned elsewhere.
    pub descendant_exclude_globs: Vec<String>,
    /// Storm-breaker tuning (tests override; production uses the constants).
    pub storm_window_ms: u64,
    pub storm_threshold: usize,
    pub storm_cooldown_ms: u64,
    /// Diff size treated as a dropped-event overflow.
    pub max_changed_per_scan: usize,
}

impl Default for WatchOptions {
    fn default() -> Self {
        let walk = WalkOptions::default();
        Self {
            debounce_ms: DEFAULT_DEBOUNCE_MS,
            poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
            max_file_bytes: walk.max_file_bytes,
            ignored_dirs: walk.ignored_dirs,
            filter: None,
            exclude_globs: Vec::new(),
            include_globs: Vec::new(),
            descendant_exclude_globs: Vec::new(),
            storm_window_ms: RECONCILE_STORM_WINDOW_MS,
            storm_threshold: RECONCILE_STORM_THRESHOLD,
            storm_cooldown_ms: RECONCILE_STORM_COOLDOWN_MS,
            max_changed_per_scan: DEFAULT_MAX_CHANGED_PER_SCAN,
        }
    }
}

impl WatchOptions {
    /// True when a repo-relative path passes every shallow filter (sidecars,
    /// hot-churn, exclude/include globs, descendant exclude globs).
    pub fn should_process(&self, rel_posix: &str) -> bool {
        if is_sqlite_sidecar_path(rel_posix) || is_hot_churn_path(rel_posix) {
            return false;
        }
        if let Some(filter) = self.filter.as_deref() {
            if !filter.allows_file(rel_posix) {
                return false;
            }
        }
        if self.exclude_globs.iter().any(|g| glob_match(g, rel_posix)) {
            return false;
        }
        if self
            .descendant_exclude_globs
            .iter()
            .any(|g| glob_match(g, rel_posix))
        {
            return false;
        }
        if !self.include_globs.is_empty() {
            let mut included = false;
            for pattern in &self.include_globs {
                if let Some(neg) = pattern.strip_prefix('!') {
                    if !pattern.starts_with("!(") && glob_match(neg, rel_posix) {
                        return false;
                    }
                } else if glob_match(pattern, rel_posix) {
                    included = true;
                }
            }
            // Include fallback: `**/<pattern>` for bare include patterns.
            if !included {
                for pattern in &self.include_globs {
                    if pattern.starts_with('!') || pattern.starts_with("**/") {
                        continue;
                    }
                    if glob_match(&format!("**/{pattern}"), rel_posix) {
                        included = true;
                        break;
                    }
                }
            }
            if !included {
                return false;
            }
        }
        true
    }
}

// ── Debounce queue ───────────────────────────────────────────────────────

/// Accumulates changed paths and fires one batch when the quiet window since
/// the last change elapses. Pure clock input so tests can drive it.
#[derive(Debug, Default)]
pub struct DebounceQueue {
    pending: Vec<String>,
    seen: HashSet<String>,
    deadline_ms: Option<u64>,
    debounce_ms: u64,
}

impl DebounceQueue {
    pub fn new(debounce_ms: u64) -> Self {
        Self {
            debounce_ms,
            ..Self::default()
        }
    }

    /// Accumulate paths and (re)arm the debounce deadline.
    pub fn push(&mut self, paths: &[String], now: u64) {
        if paths.is_empty() {
            return;
        }
        for path in paths {
            if self.seen.insert(path.clone()) {
                self.pending.push(path.clone());
            }
        }
        self.deadline_ms = Some(now.saturating_add(self.debounce_ms));
    }

    /// Accumulate owned paths without re-cloning the batch vectors.
    pub fn push_owned(&mut self, paths: Vec<String>, now: u64) {
        if paths.is_empty() {
            return;
        }
        for path in paths {
            if self.seen.insert(path.clone()) {
                self.pending.push(path);
            }
        }
        self.deadline_ms = Some(now.saturating_add(self.debounce_ms));
    }

    pub fn deadline_ms(&self) -> Option<u64> {
        self.deadline_ms
    }

    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Drain the batch when its debounce deadline has elapsed.
    pub fn poll_due(&mut self, now: u64) -> Option<Vec<String>> {
        let due = self.deadline_ms?;
        if now < due {
            return None;
        }
        self.deadline_ms = None;
        self.seen.clear();
        Some(std::mem::take(&mut self.pending))
    }

    /// Clear everything (terminal stop).
    pub fn clear(&mut self) {
        self.pending.clear();
        self.seen.clear();
        self.deadline_ms = None;
    }
}

// ── Reconcile storm breaker ──────────────────────────────────────────────

/// What the caller should do after reporting a dropped-event drop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StormDropAction {
    /// Run the reconcile immediately (legacy path, including storm onset).
    RunReconcile,
    /// Breaker is open: drop coalesced into the single trailing pass.
    Coalesced,
    /// Caller has no rescan hook; nothing to defer or run.
    NoRescan,
}

/// Per-watcher storm breaker for dropped-event reconciles (TRA-1665).
#[derive(Debug, Clone)]
pub struct StormBreaker {
    window_ms: u64,
    threshold: usize,
    cooldown_ms: u64,
    drop_timestamps: Vec<u64>,
    quiet_until_ms: u64,
    coalesced: u64,
    pending: bool,
}

impl StormBreaker {
    pub fn new(window_ms: u64, threshold: usize, cooldown_ms: u64) -> Self {
        Self {
            window_ms,
            threshold: threshold.max(1),
            cooldown_ms,
            drop_timestamps: Vec::new(),
            quiet_until_ms: 0,
            coalesced: 0,
            pending: false,
        }
    }

    pub fn from_options(opts: &WatchOptions) -> Self {
        Self::new(
            opts.storm_window_ms,
            opts.storm_threshold,
            opts.storm_cooldown_ms,
        )
    }

    /// Record a drop report and decide whether to run, defer, or ignore.
    pub fn record_drop(&mut self, now: u64, has_rescan: bool) -> StormDropAction {
        if !has_rescan {
            return StormDropAction::NoRescan;
        }
        let window_start = now.saturating_sub(self.window_ms);
        self.drop_timestamps.retain(|t| *t >= window_start);
        self.drop_timestamps.push(now);
        if now < self.quiet_until_ms {
            self.coalesced += 1;
            self.pending = true;
            return StormDropAction::Coalesced;
        }
        if self.drop_timestamps.len() >= self.threshold {
            self.quiet_until_ms = now.saturating_add(self.cooldown_ms);
            self.coalesced = 0;
        }
        StormDropAction::RunReconcile
    }

    /// When the trailing pass should fire, if one is pending.
    pub fn trailing_deadline_ms(&self) -> Option<u64> {
        if self.pending && self.quiet_until_ms > 0 {
            Some(self.quiet_until_ms)
        } else {
            None
        }
    }

    /// Close the breaker when its cooldown elapsed; returns the coalesced
    /// drop count so the caller logs and runs the single trailing reconcile.
    pub fn poll_trailing(&mut self, now: u64) -> Option<u64> {
        if !self.pending || self.quiet_until_ms == 0 || now < self.quiet_until_ms {
            return None;
        }
        let coalesced = self.coalesced;
        self.pending = false;
        self.quiet_until_ms = 0;
        self.drop_timestamps.clear();
        self.coalesced = 0;
        Some(coalesced)
    }

    /// Terminal stop: drop any pending trailing pass and close the breaker.
    pub fn reset(&mut self) {
        self.drop_timestamps.clear();
        self.quiet_until_ms = 0;
        self.coalesced = 0;
        self.pending = false;
    }
}

// ── Adaptive poll cadence ────────────────────────────────────────────────

/// Scale the configured poll cadence by the scanned file count and the
/// representative walk duration.
///
/// Small trees keep the configured base interval (1 s by default). Larger
/// trees scale by [`POLL_INTERVAL_TIERS`] (`5x` around 25k files, `20x` above
/// 50k), capped at [`MAX_ADAPTIVE_POLL_INTERVAL_MS`] (30 s). A walk that took
/// `last_walk_ms` imposes a `10x` duration floor that is deliberately not
/// clamped to that ceiling: clamping it below the walk time re-walked a slow
/// tree almost continuously and pinned one CPU core. The configured base
/// interval is always a floor, even above the 30 s ceiling.
pub fn adaptive_poll_interval_ms(
    base_interval_ms: u64,
    file_count: usize,
    last_walk_ms: u64,
) -> u64 {
    let multiplier = POLL_INTERVAL_TIERS
        .iter()
        .find(|(max_files, _)| file_count <= *max_files)
        .map(|(_, multiplier)| *multiplier)
        .unwrap_or(POLL_INTERVAL_ABOVE_TIERS_MULTIPLIER);
    let cap = MAX_ADAPTIVE_POLL_INTERVAL_MS.max(base_interval_ms);
    let by_count = base_interval_ms.saturating_mul(multiplier).min(cap);
    let by_duration = last_walk_ms.saturating_mul(WALK_DURATION_POLL_FACTOR);
    by_count.max(by_duration).max(base_interval_ms)
}

/// Back off the poll cadence for an unchanged tree.
///
/// With zero idle scans this returns the adaptive interval unchanged. Each
/// consecutive scan that found no changes doubles the configured base interval
/// (`1s → 2s → 4s → 8s → 10s` with defaults), bounded by
/// [`MAX_IDLE_POLL_INTERVAL_MS`] and scaled with the base so a short test
/// cadence (e.g. 20 ms) stays short (`≤ 320 ms`). The adaptive interval for
/// large trees or slow walks is always a floor, so backoff never shortens it.
/// A detected change resets the idle-scan counter to zero.
pub fn idle_poll_interval_ms(
    adaptive_interval_ms: u64,
    base_interval_ms: u64,
    idle_scans: u32,
) -> u64 {
    let shift = idle_scans.min(IDLE_BACKOFF_MAX_SHIFT);
    let shifted_base = base_interval_ms.saturating_mul(1u64 << shift);
    let idle_cap = MAX_IDLE_POLL_INTERVAL_MS
        .min(base_interval_ms.saturating_mul(1u64 << IDLE_BACKOFF_MAX_SHIFT));
    let backoff = shifted_base.min(idle_cap);
    adaptive_interval_ms.max(backoff)
}

/// Number of recent monotonic walk-duration samples used by the adaptive
/// cadence.
const WALK_DURATION_SAMPLES: usize = 3;

/// Recent monotonic walk-duration samples used by the adaptive cadence.
///
/// The median of three zero-padded samples ignores a single stall (scheduler
/// preemption, sleep/resume, slow stat) so one outlier cannot push a small
/// tree into a multi-second backoff, while repeated slow walks still ramp the
/// interval up. The zero padding means the first one or two samples after a
/// watcher starts never impose a duration floor on their own.
#[derive(Debug, Default)]
struct WalkDurationWindow {
    samples: [u64; WALK_DURATION_SAMPLES],
    next: usize,
}

impl WalkDurationWindow {
    fn record(&mut self, walk_ms: u64) {
        self.samples[self.next] = walk_ms;
        self.next = (self.next + 1) % WALK_DURATION_SAMPLES;
    }

    /// Median of the last three samples (with zero padding before the window
    /// fills), robust to a single outlier.
    fn median_ms(&self) -> u64 {
        let mut sorted = self.samples;
        sorted.sort_unstable();
        sorted[WALK_DURATION_SAMPLES / 2]
    }
}

// ── Snapshot diffing ─────────────────────────────────────────────────────

/// One watched file's change signature. `mtime_ms` uses [NO_MTIME_MS] when the
/// platform/stat call has no mtime, keeping the struct at 16 bytes instead of
/// 24 (`Option<i64>` would pad it); a watcher holds one per watched file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub size: u64,
    pub mtime_ms: i64,
}

/// Sentinel for [`FileStamp::mtime_ms`] when no modification time is known.
pub const NO_MTIME_MS: i64 = i64::MIN;

fn stamp_from_walk(file: &WalkedFile) -> FileStamp {
    FileStamp {
        size: file.size,
        mtime_ms: file.mtime_ms.unwrap_or(NO_MTIME_MS),
    }
}

/// In-memory watcher snapshot: repo-relative POSIX path → change signature.
/// Keys are boxed slices rather than `String` (16 B vs 24 B) because a large
/// watched repo keeps one entry per file resident (plus a scratch copy while
/// a scan refreshes it).
pub type SnapshotMap = HashMap<Box<str>, FileStamp>;

/// Result of diffing two snapshots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotDiff {
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
}

fn build_walk_options(opts: &WatchOptions, cancel: Option<&CancelToken>) -> WalkOptions {
    WalkOptions {
        ignored_dirs: opts.ignored_dirs.clone(),
        max_file_bytes: opts.max_file_bytes,
        filter: opts.filter.clone(),
        cancel: cancel.cloned(),
    }
}

/// Release an oversized map after the watched tree shrank substantially.
fn shrink_map_if_oversized(map: &mut SnapshotMap) {
    let len = map.len();
    let cap = map.capacity();
    let target = if len == 0 {
        0
    } else {
        len.saturating_add(len / 8).max(32)
    };
    if cap > 256 && cap > len.saturating_mul(4).saturating_add(256) {
        map.shrink_to(target);
    }
}

/// Release an oversized diff buffer after a one-off burst/overflow scan.
fn shrink_vec_if_oversized<T>(vec: &mut Vec<T>) {
    let len = vec.len();
    let cap = vec.capacity();
    let target = if len == 0 {
        0
    } else {
        len.saturating_add(len / 8).max(32)
    };
    if cap > 256 && cap > len.saturating_mul(4).saturating_add(256) {
        vec.shrink_to(target);
    }
}

fn snapshot_root_with_walk(
    root: &Path,
    opts: &WatchOptions,
    walk_opts: &WalkOptions,
    snapshot: &mut SnapshotMap,
) -> bool {
    let Ok(report) = walk_repo_report(root, walk_opts) else {
        return false;
    };
    if !report.complete {
        return false;
    }
    snapshot.clear();
    if snapshot.capacity() < report.files.len() {
        snapshot.reserve(report.files.len());
    }
    for file in report.files {
        if !opts.should_process(&file.relative_path) {
            continue;
        }
        let stamp = stamp_from_walk(&file);
        snapshot.insert(file.relative_path.into(), stamp);
    }
    shrink_map_if_oversized(snapshot);
    true
}

/// Walk `root` and overwrite `snapshot` with every watch-eligible file,
/// reusing the map's capacity. Returns `false` and leaves `snapshot` untouched
/// when the walk fails, is incomplete or is cancelled.
pub fn snapshot_root_into(
    root: &Path,
    opts: &WatchOptions,
    snapshot: &mut SnapshotMap,
    cancel: Option<&CancelToken>,
) -> bool {
    let walk_opts = build_walk_options(opts, cancel);
    snapshot_root_with_walk(root, opts, &walk_opts, snapshot)
}

/// Like [`snapshot_root`] with a cooperative cancellation token checked
/// throughout the walk so a stopping watcher exits promptly.
pub fn snapshot_root_cancellable(
    root: &Path,
    opts: &WatchOptions,
    cancel: Option<&CancelToken>,
) -> Option<SnapshotMap> {
    let mut snapshot = SnapshotMap::new();
    snapshot_root_into(root, opts, &mut snapshot, cancel).then_some(snapshot)
}

/// Walk `root` and snapshot every watch-eligible file (relative POSIX path →
/// size/mtime). Returns `None` when the walk could not run or was incomplete:
/// callers must not treat an incomplete walk as deletions.
pub fn snapshot_root(root: &Path, opts: &WatchOptions) -> Option<SnapshotMap> {
    snapshot_root_cancellable(root, opts, None)
}

/// Diff two snapshots (previous → next). Deterministic sorted output.
pub fn diff_snapshots(previous: &SnapshotMap, next: &SnapshotMap) -> SnapshotDiff {
    let mut changed = Vec::new();
    let mut deleted = Vec::new();
    for (path, stamp) in next {
        match previous.get(path.as_ref()) {
            Some(old) if old == stamp => {}
            _ => changed.push(path.to_string()),
        }
    }
    for path in previous.keys() {
        if !next.contains_key(path.as_ref()) {
            deleted.push(path.to_string());
        }
    }
    changed.sort();
    deleted.sort();
    SnapshotDiff { changed, deleted }
}

/// Walk `root` and reconcile `snapshot` in place, writing the diff into
/// `diff`. Unchanged paths keep their existing key allocation (moved through
/// `snapshot` → `scratch`, then swapped back) and deletions reuse the removed
/// key strings. `scratch` is left empty for the next scan. Returns `false`
/// without touching `snapshot`, `scratch` or `diff` when the walk fails, is
/// incomplete or is cancelled.
fn refresh_snapshot(
    root: &Path,
    opts: &WatchOptions,
    walk_opts: &WalkOptions,
    snapshot: &mut SnapshotMap,
    scratch: &mut SnapshotMap,
    diff: &mut SnapshotDiff,
) -> bool {
    let Ok(report) = walk_repo_report(root, walk_opts) else {
        return false;
    };
    if !report.complete {
        return false;
    }
    diff.changed.clear();
    diff.deleted.clear();
    scratch.clear();
    if scratch.capacity() < report.files.len() {
        scratch.reserve(report.files.len());
    }
    for file in report.files {
        if !opts.should_process(&file.relative_path) {
            continue;
        }
        let stamp = stamp_from_walk(&file);
        match snapshot.remove_entry(file.relative_path.as_str()) {
            Some((old_key, old_stamp)) => {
                if old_stamp != stamp {
                    // Reuse the old key in the next map and move the
                    // walker-allocated path into the diff.
                    diff.changed.push(file.relative_path);
                }
                scratch.insert(old_key, stamp);
            }
            None => {
                // New path: one copy because the map and the diff both keep
                // the path.
                scratch.insert(file.relative_path.as_str().into(), stamp);
                diff.changed.push(file.relative_path);
            }
        }
    }
    for (path, _) in snapshot.drain() {
        diff.deleted.push(String::from(path));
    }
    std::mem::swap(snapshot, scratch);
    if diff.changed.len() > 1 {
        diff.changed.sort();
    }
    if diff.deleted.len() > 1 {
        diff.deleted.sort();
    }
    // Keep `scratch`'s drained capacity for the next scan; only the map that
    // holds the new state is shrunk when the watched tree shrank a lot.
    shrink_map_if_oversized(snapshot);
    true
}

// ── FileWatcher ──────────────────────────────────────────────────────────

/// Callback receiving repo-relative POSIX paths (changes or deletions).
pub type WatchCallback = Arc<dyn Fn(Vec<String>) + Send + Sync>;
/// Callback performing a full reconcile walk after dropped events.
pub type RescanCallback = Arc<dyn Fn() + Send + Sync>;

/// Wakeable stop signal so the watcher thread can block until its next scan
/// (instead of polling in 25 ms slices) while `request_stop` still wakes it
/// immediately.
struct StopSignal {
    lock: Mutex<()>,
    cv: Condvar,
}

impl StopSignal {
    fn new() -> Self {
        Self {
            lock: Mutex::new(()),
            cv: Condvar::new(),
        }
    }

    fn notify(&self) {
        // Hold the lock while notifying so a stop signal cannot slip between
        // the waiter's `stop` check and its `wait_timeout`.
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.cv.notify_all();
    }

    /// Wait until `deadline` or `stop`; returns true when stopped.
    fn wait_until(&self, stop: &AtomicBool, deadline: Instant) -> bool {
        let mut guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if stop.load(Ordering::SeqCst) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .cv
                .wait_timeout(guard, deadline.saturating_duration_since(now))
                .unwrap_or_else(|e| e.into_inner());
            guard = next;
        }
    }
}

/// Polling file watcher for one project root. Dropping it stops the thread.
pub struct FileWatcher {
    root: String,
    stop: Arc<AtomicBool>,
    signal: Arc<StopSignal>,
    cancel: CancelToken,
    done: Receiver<()>,
    thread: Option<JoinHandle<()>>,
    ready: Receiver<()>,
}

impl FileWatcher {
    /// Start watching `root`. `on_changes` receives debounced changed paths,
    /// `on_deletes` receives deleted paths immediately, `on_rescan` runs a
    /// full reconcile after a dropped-event overflow.
    pub fn start(
        root: impl Into<String>,
        opts: WatchOptions,
        on_changes: WatchCallback,
        on_deletes: Option<WatchCallback>,
        on_rescan: Option<RescanCallback>,
    ) -> Option<Self> {
        Self::start_with_baseline(root, opts, None, on_changes, on_deletes, on_rescan)
    }

    /// Start watching `root` seeded with a snapshot captured before indexing
    /// completed. The first poll diffs against `baseline`, so edits made while
    /// the initial index ran are reported as changes instead of being adopted
    /// as the already-indexed state. `None` captures the baseline in the
    /// watcher thread (default).
    pub fn start_with_baseline(
        root: impl Into<String>,
        opts: WatchOptions,
        baseline: Option<SnapshotMap>,
        on_changes: WatchCallback,
        on_deletes: Option<WatchCallback>,
        on_rescan: Option<RescanCallback>,
    ) -> Option<Self> {
        let root = root.into();
        let root_path = Path::new(&root).to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = CancelToken::new();
        let signal = Arc::new(StopSignal::new());
        let thread_cancel = cancel.clone();
        let thread_signal = Arc::clone(&signal);
        let (done_tx, done) = mpsc::channel();
        let (ready_tx, ready) = mpsc::channel();
        let thread_stop = Arc::clone(&stop);
        let root_for_thread = root.clone();
        let spawned = thread::Builder::new()
            .name("trace-daemon-watch".into())
            .spawn(move || {
                watch_loop(
                    root_path,
                    root_for_thread,
                    opts,
                    baseline,
                    on_changes,
                    on_deletes,
                    on_rescan,
                    thread_stop,
                    thread_signal,
                    thread_cancel,
                    ready_tx,
                );
                let _ = done_tx.send(());
            });
        match spawned {
            Ok(handle) => Some(Self {
                root,
                stop,
                signal,
                cancel,
                done,
                thread: Some(handle),
                ready,
            }),
            Err(err) => {
                eprintln!("trace-daemon: failed to spawn watcher for {root}: {err}");
                None
            }
        }
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    /// Wait until the initial snapshot is captured (bounded).
    pub fn wait_ready(&self, timeout: Duration) -> bool {
        self.ready.recv_timeout(timeout).is_ok()
    }

    /// Signal the watcher thread to stop and wake it from its scan wait.
    fn signal_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.signal.notify();
        self.cancel.cancel();
    }

    /// Signal the watcher thread to stop without waiting for it. Also cancels
    /// an in-flight snapshot walk at its next checkpoint.
    pub fn request_stop(&self) {
        self.signal_stop();
    }

    /// Join the (already signalled or still running) watcher thread within
    /// `budget`; a thread still inside a callback is detached instead.
    pub fn wait_with_budget(mut self, budget: Duration) {
        self.signal_stop();
        if self.done.recv_timeout(budget).is_ok() {
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        } else {
            self.thread.take();
        }
    }

    /// Signal the thread and wait up to `budget` for it to finish. A thread
    /// still inside a callback is detached rather than blocking shutdown; a
    /// detached thread's in-flight snapshot walk is cancelled via its token.
    pub fn stop_with_budget(&mut self, budget: Duration) {
        self.signal_stop();
        if self.done.recv_timeout(budget).is_ok() {
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        } else {
            // Detach: the thread observes `stop`/cancel before any next step
            // and aborts an in-flight walk at the next walker checkpoint.
            self.thread.take();
        }
    }

    pub fn stop(&mut self) {
        self.stop_with_budget(Duration::from_secs(2));
    }
}

impl Drop for FileWatcher {
    fn drop(&mut self) {
        self.stop_with_budget(Duration::from_millis(500));
    }
}

#[allow(clippy::too_many_arguments)]
fn watch_loop(
    root_path: std::path::PathBuf,
    root_label: String,
    opts: WatchOptions,
    baseline: Option<SnapshotMap>,
    on_changes: WatchCallback,
    on_deletes: Option<WatchCallback>,
    on_rescan: Option<RescanCallback>,
    stop: Arc<AtomicBool>,
    stop_signal: Arc<StopSignal>,
    cancel: CancelToken,
    ready: mpsc::Sender<()>,
) {
    // Build the walk options once; every scan reuses the same ignore stack
    // and cooperative cancel token instead of cloning them per poll.
    let walk_opts = build_walk_options(&opts, Some(&cancel));
    let mut snapshot = match baseline {
        Some(baseline) => baseline,
        None => {
            let mut initial = HashMap::new();
            if snapshot_root_with_walk(&root_path, &opts, &walk_opts, &mut initial) {
                initial
            } else {
                HashMap::new()
            }
        }
    };
    let _ = ready.send(());
    if stop.load(Ordering::SeqCst) || cancel.is_cancelled() {
        return;
    }
    let mut scratch: SnapshotMap = HashMap::new();
    let mut diff = SnapshotDiff::default();
    let mut walk_samples = WalkDurationWindow::default();
    let mut queue = DebounceQueue::new(opts.debounce_ms);
    let mut breaker = StormBreaker::from_options(&opts);
    let mut next_scan = now_ms().saturating_add(opts.poll_interval_ms);
    let mut root_missing = false;
    // Consecutive scans with no changes; resets to zero on any change.
    let mut idle_scans: u32 = 0;

    let run_reconcile = |root_label: &str,
                         on_rescan: &Option<RescanCallback>,
                         coalesced: Option<u64>| {
        let Some(rescan) = on_rescan else {
            return;
        };
        RECONCILES.fetch_add(1, Ordering::Relaxed);
        if let Some(count) = coalesced {
            eprintln!(
                "trace-daemon: reconcile storm cooldown elapsed for {root_label} — running deferred full-walk ({count} coalesced drops)"
            );
        }
        rescan();
    };

    while !stop.load(Ordering::SeqCst) {
        let now = now_ms();

        // 1. Poll the filesystem snapshot. There is only one scanner thread
        // per watcher, and the next tick is scheduled from walk completion
        // (below), so a slow walk can never overlap or queue missed ticks.
        if now >= next_scan {
            // Measure walk cost with a monotonic clock: wall-clock steps or
            // sleep/resume must not turn into a multi-second poll backoff.
            let walk_started = Instant::now();
            let scanned = refresh_snapshot(
                &root_path,
                &opts,
                &walk_opts,
                &mut snapshot,
                &mut scratch,
                &mut diff,
            );
            if stop.load(Ordering::SeqCst) || cancel.is_cancelled() {
                break;
            }
            let scan_finished = now_ms();
            let walk_ms = u64::try_from(walk_started.elapsed().as_millis()).unwrap_or(u64::MAX);
            walk_samples.record(walk_ms);
            if scanned {
                root_missing = false;
                let overflow_paths = diff.changed.len() + diff.deleted.len();
                if overflow_paths > 0 {
                    idle_scans = 0;
                } else {
                    idle_scans = idle_scans.saturating_add(1).min(IDLE_BACKOFF_MAX_SHIFT);
                }
                if overflow_paths > opts.max_changed_per_scan {
                    DROPS.fetch_add(1, Ordering::Relaxed);
                    match breaker.record_drop(scan_finished, on_rescan.is_some()) {
                        StormDropAction::Coalesced => {
                            SUPPRESSED.fetch_add(1, Ordering::Relaxed);
                            eprintln!(
                                "trace-daemon: watcher event overflow for {root_label} coalesced by reconcile storm breaker"
                            );
                        }
                        StormDropAction::RunReconcile => {
                            eprintln!(
                                "trace-daemon: watcher event overflow for {root_label} ({overflow_paths} paths) — reconciling index with disk"
                            );
                            run_reconcile(&root_label, &on_rescan, None);
                        }
                        StormDropAction::NoRescan => {
                            // No reconcile hook: keep the snapshot, drop this
                            // tick's batch (same as TS legacy log-and-ignore).
                            eprintln!(
                                "trace-daemon: watcher event overflow for {root_label} ({overflow_paths} paths) with no rescan hook"
                            );
                        }
                    }
                    // Drop the overflow batch (it is reconciled, not queued)
                    // and release oversized diff buffers only after clearing.
                    diff.changed.clear();
                    diff.deleted.clear();
                    shrink_vec_if_oversized(&mut diff.changed);
                    shrink_vec_if_oversized(&mut diff.deleted);
                } else {
                    // Move the diff vectors into callbacks/queue instead of
                    // cloning them.
                    let mut changed = std::mem::take(&mut diff.changed);
                    let mut deleted = std::mem::take(&mut diff.deleted);
                    if !deleted.is_empty() {
                        if let Some(on_deletes) = &on_deletes {
                            on_deletes(deleted);
                        } else {
                            // No delete callback: route deletions through the
                            // change batch so the indexer prunes them.
                            changed.append(&mut deleted);
                        }
                    }
                    if !changed.is_empty() {
                        queue.push_owned(changed, scan_finished);
                    }
                }
            } else if !root_path.is_dir() {
                if !root_missing {
                    // `walk_repo_report` errors with NotFound when the root is
                    // gone; treat that as a vanished root (never as an empty
                    // tick): fire the reconcile/unload path once per missing
                    // episode instead of polling the missing path forever.
                    root_missing = true;
                    idle_scans = 0;
                    eprintln!("trace-daemon: watcher root missing for {root_label} — reconciling");
                    if let Some(rescan) = &on_rescan {
                        rescan();
                    }
                } else {
                    idle_scans = idle_scans.saturating_add(1).min(IDLE_BACKOFF_MAX_SHIFT);
                }
            } else {
                // Transient incomplete walk (not a vanished root): retry at
                // the base cadence instead of backing off a failed scan.
                idle_scans = 0;
            }
            // Schedule the next poll after the walk and its callbacks finish:
            // large trees back off via file count and a stall-resistant
            // median walk duration, unchanged trees ramp to the idle cap,
            // and missed ticks are skipped rather than queued.
            let adaptive = adaptive_poll_interval_ms(
                opts.poll_interval_ms,
                snapshot.len(),
                walk_samples.median_ms(),
            );
            next_scan = now_ms().saturating_add(idle_poll_interval_ms(
                adaptive,
                opts.poll_interval_ms,
                idle_scans,
            ));
        }

        let now = now_ms();
        // 2. Fire the debounced change batch when due.
        if let Some(batch) = queue.poll_due(now) {
            if !batch.is_empty() {
                on_changes(batch);
            }
        }

        // 3. Close the storm breaker when its cooldown elapsed.
        if let Some(coalesced) = breaker.poll_trailing(now) {
            run_reconcile(&root_label, &on_rescan, Some(coalesced));
        }

        if stop.load(Ordering::SeqCst) {
            break;
        }
        // Sleep in short slices so stop() is observed promptly.
        let mut next_wake = next_scan;
        if let Some(deadline) = queue.deadline_ms() {
            next_wake = next_wake.min(deadline);
        }
        if let Some(deadline) = breaker.trailing_deadline_ms() {
            next_wake = next_wake.min(deadline);
        }
        // Block until the next scan/debounce/breaker deadline instead of
        // waking in short slices; `signal_stop` wakes the condvar immediately.
        let wait_ms = next_wake.saturating_sub(now_ms());
        if wait_ms > 0 {
            let deadline = Instant::now() + Duration::from_millis(wait_ms);
            stop_signal.wait_until(&stop, deadline);
        }
    }
    queue.clear();
    breaker.reset();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn sidecar_and_hot_churn_filters_match_ts() {
        assert!(is_sqlite_sidecar_path("app.db-wal"));
        assert!(is_sqlite_sidecar_path("dir/app.db-shm"));
        assert!(is_sqlite_sidecar_path("app.db-journal"));
        assert!(!is_sqlite_sidecar_path("app.db"));
        assert!(!is_sqlite_sidecar_path("wal/wal-file.txt"));

        assert!(is_hot_churn_path("state/gateway.heartbeat"));
        assert!(is_hot_churn_path("cron/.tick.lock"));
        assert!(is_hot_churn_path("cron/ticker_abc"));
        assert!(is_hot_churn_path("cron/.hb_12.tmp"));
        assert!(is_hot_churn_path("state/.gateway_99.tmp"));
        assert!(is_hot_churn_path("cache/.reasoning_caps_1.tmp"));
        assert!(is_hot_churn_path("runs/ckpt.pt.tmp"));
        assert!(is_hot_churn_path("artifacts/model.npz.tmp"));
        assert!(is_hot_churn_path("runs/train.log"));
        assert!(is_hot_churn_path("storage/framework/x.php"));
        assert!(is_hot_churn_path("foo/Claude Cache/Code Cache/data"));
        assert!(is_hot_churn_path("node_repl/active_execs/1"));
        assert!(is_hot_churn_path("tmp/arg0-macos/foo"));
        assert!(is_hot_churn_path("plugins/cache/plugin-install-123/a"));
        assert!(is_hot_churn_path("shell_snapshots/abc.123.sh"));
        assert!(is_hot_churn_path("src/main.ts.tmp.123.abcdef12"));

        // Source files and protected paths are preserved.
        assert!(!is_hot_churn_path("src/gateway.heartbeat.ts"));
        assert!(!is_hot_churn_path("src/app.log"));
        assert!(!is_hot_churn_path("src/storage/framework/helper.ts"));
        assert!(!is_hot_churn_path("src/state/.env.tmp"));
        assert!(!is_hot_churn_path("src/codex/shell_snapshots/handler.sh"));
        assert!(!is_hot_churn_path("app/main.rs"));
    }

    #[test]
    fn atomic_write_target_extracts_target() {
        assert_eq!(
            atomic_write_target_path("src/foo.ts.tmp.123.abcdef12").as_deref(),
            Some("src/foo.ts")
        );
        assert_eq!(atomic_write_target_path("src/foo.ts"), None);
        assert_eq!(atomic_write_target_path("src/foo.ts.tmp.12"), None);
    }

    #[test]
    fn glob_matcher_covers_doublestar_and_wildcards() {
        assert!(glob_match("**/node_modules/**", "a/b/node_modules/x.js"));
        assert!(glob_match("**/node_modules/**", "node_modules/x.js"));
        assert!(glob_match("storage/**", "storage/framework/a.php"));
        assert!(!glob_match("storage/**", "app/storage/a.php"));
        assert!(glob_match("**/*.log", "runs/a.log"));
        assert!(glob_match("cron/ticker_*", "cron/ticker_1"));
        assert!(glob_match("*.tmp", "a.tmp"));
        assert!(!glob_match("*.tmp", "dir/a.tmp"));
        assert!(glob_match("**/*.tmp", "dir/a.tmp"));
        assert!(glob_match("the/**", "the/sub/a.ts"));
    }

    #[test]
    fn watch_options_apply_exclude_include_and_descendant_globs() {
        let opts = WatchOptions {
            exclude_globs: vec!["**/ignored/**".into()],
            include_globs: vec!["src/**".into()],
            descendant_exclude_globs: vec!["child/**".into()],
            ..WatchOptions::default()
        };
        assert!(opts.should_process("src/main.rs"));
        assert!(!opts.should_process("docs/readme.md"));
        assert!(!opts.should_process("ignored/x.ts"));
        assert!(!opts.should_process("child/lib.ts"));
        assert!(!opts.should_process("data.db-wal"));
    }

    #[test]
    fn debounce_queue_coalesces_and_fires_once() {
        let mut q = DebounceQueue::new(300);
        q.push(&["a.rs".into(), "b.rs".into()], 1_000);
        assert_eq!(q.deadline_ms(), Some(1_300));
        assert!(q.poll_due(1_299).is_none());
        // A rapid save refreshes the window and deduplicates.
        q.push(&["b.rs".into(), "c.rs".into()], 1_100);
        assert_eq!(q.deadline_ms(), Some(1_400));
        assert!(q.poll_due(1_399).is_none());
        let batch = q.poll_due(1_400).unwrap();
        assert_eq!(batch, vec!["a.rs", "b.rs", "c.rs"]);
        assert!(q.poll_due(1_500).is_none());
        assert!(q.is_empty());
    }

    #[test]
    fn storm_breaker_matches_ts_threshold_and_cooldown() {
        let mut b = StormBreaker::new(300_000, 3, 300_000);
        // No rescan hook → legacy path, no state.
        assert_eq!(b.record_drop(1_000, false), StormDropAction::NoRescan);
        // First two drops are below threshold: run immediately.
        assert_eq!(b.record_drop(1_000, true), StormDropAction::RunReconcile);
        assert_eq!(b.record_drop(2_000, true), StormDropAction::RunReconcile);
        // Third drop trips the breaker but still runs immediately.
        assert_eq!(b.record_drop(3_000, true), StormDropAction::RunReconcile);
        // Further drops inside the cooldown are coalesced.
        assert_eq!(b.record_drop(4_000, true), StormDropAction::Coalesced);
        assert_eq!(b.record_drop(5_000, true), StormDropAction::Coalesced);
        assert_eq!(b.trailing_deadline_ms(), Some(303_000));
        assert!(b.poll_trailing(302_999).is_none());
        assert_eq!(b.poll_trailing(303_000), Some(2));
        // Breaker closed: a drop right after runs immediately again.
        assert_eq!(b.record_drop(303_001, true), StormDropAction::RunReconcile);
    }

    #[test]
    fn storm_breaker_window_slides() {
        let mut b = StormBreaker::new(1_000, 2, 5_000);
        assert_eq!(b.record_drop(1_000, true), StormDropAction::RunReconcile);
        // The first drop fell out of the 1 s window before the second.
        assert_eq!(b.record_drop(2_500, true), StormDropAction::RunReconcile);
        // Now inside the window of 2_500 → trips on the next drop.
        assert_eq!(b.record_drop(2_600, true), StormDropAction::RunReconcile);
        assert_eq!(b.record_drop(2_700, true), StormDropAction::Coalesced);
    }

    #[test]
    fn snapshot_and_diff_detect_change_delete_and_filter() {
        let tmp = trace_testkit::TempDir::new("watcher-diff");
        let root = tmp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() {}").unwrap();
        fs::write(root.join("src/b.rs"), "fn b() {}").unwrap();
        fs::write(root.join("app.db-wal"), "sidecar").unwrap();
        let opts = WatchOptions::default();
        let before = snapshot_root(root, &opts).unwrap();
        assert!(before.contains_key("src/a.rs"));
        assert!(!before.contains_key("app.db-wal"));

        // Modify a, delete b, add c.
        std::thread::sleep(Duration::from_millis(20));
        fs::write(root.join("src/a.rs"), "fn a() { let x = 1; }").unwrap();
        fs::remove_file(root.join("src/b.rs")).unwrap();
        fs::write(root.join("src/c.rs"), "fn c() {}").unwrap();
        let after = snapshot_root(root, &opts).unwrap();
        let diff = diff_snapshots(&before, &after);
        assert_eq!(diff.changed, vec!["src/a.rs", "src/c.rs"]);
        assert_eq!(diff.deleted, vec!["src/b.rs"]);
    }

    #[test]
    fn polling_watcher_debounces_changes_and_reports_deletes() {
        let tmp = trace_testkit::TempDir::new("watcher-live");
        let root = tmp.path().join("proj");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() {}").unwrap();

        let changes: Arc<std::sync::Mutex<Vec<Vec<String>>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let deletes: Arc<std::sync::Mutex<Vec<Vec<String>>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let changes_cb = Arc::clone(&changes);
        let deletes_cb = Arc::clone(&deletes);
        let opts = WatchOptions {
            poll_interval_ms: 20,
            debounce_ms: 80,
            ..WatchOptions::default()
        };
        let watcher = FileWatcher::start(
            root.to_string_lossy().into_owned(),
            opts,
            Arc::new(move |paths| changes_cb.lock().unwrap().push(paths)),
            Some(Arc::new(move |paths| {
                deletes_cb.lock().unwrap().push(paths)
            })),
            None,
        )
        .expect("start watcher");
        assert!(watcher.wait_ready(Duration::from_secs(1)));

        fs::write(root.join("src/a.rs"), "fn a() { let y = 2; }").unwrap();
        fs::write(root.join("src/b.rs"), "fn b() {}").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let got = changes.lock().unwrap().clone();
            if got
                .iter()
                .any(|batch| batch.iter().any(|p| p == "src/b.rs"))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no debounced change batch"
            );
            thread::sleep(Duration::from_millis(10));
        }
        // Both rapid writes collapsed into one batch.
        assert_eq!(changes.lock().unwrap().len(), 1);

        fs::remove_file(root.join("src/b.rs")).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if deletes
                .lock()
                .unwrap()
                .iter()
                .any(|batch| batch == &vec!["src/b.rs".to_string()])
            {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "no delete callback");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn polling_watcher_overflow_triggers_reconcile_storm_breaker() {
        reset_dropped_event_stats();
        let tmp = trace_testkit::TempDir::new("watcher-storm");
        let root = tmp.path().join("proj");
        fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..8 {
            fs::write(root.join(format!("src/f{i}.rs")), "fn f() {}").unwrap();
        }
        let rescans = Arc::new(AtomicU64::new(0));
        let rescans_cb = Arc::clone(&rescans);
        let opts = WatchOptions {
            poll_interval_ms: 20,
            debounce_ms: 20,
            max_changed_per_scan: 2,
            storm_window_ms: 60_000,
            storm_threshold: 2,
            storm_cooldown_ms: 60_000,
            ..WatchOptions::default()
        };
        let watcher = FileWatcher::start(
            root.to_string_lossy().into_owned(),
            opts,
            Arc::new(|_| {}),
            None,
            Some(Arc::new(move || {
                rescans_cb.fetch_add(1, Ordering::SeqCst);
            })),
        )
        .expect("start watcher");
        assert!(watcher.wait_ready(Duration::from_secs(1)));

        // First overflow: reconcile runs immediately (drops=1 < threshold 2).
        for i in 0..8 {
            fs::write(
                root.join(format!("src/f{i}.rs")),
                format!("fn f() {{ let x = {i}; }}"),
            )
            .unwrap();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while rescans.load(Ordering::SeqCst) < 1 {
            assert!(
                std::time::Instant::now() < deadline,
                "first overflow never reconciled"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let stats = get_dropped_event_stats();
        assert_eq!(stats.drops, 1);
        assert_eq!(stats.reconciles, 1);
        assert_eq!(stats.suppressed, 0);
    }

    #[test]
    fn polling_watcher_missing_root_triggers_rescan_once() {
        let tmp = trace_testkit::TempDir::new("watcher-root-gone");
        let root = tmp.path().join("proj");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() {}").unwrap();
        let rescans = Arc::new(AtomicU64::new(0));
        let rescans_cb = Arc::clone(&rescans);
        let opts = WatchOptions {
            poll_interval_ms: 20,
            debounce_ms: 20,
            ..WatchOptions::default()
        };
        let watcher = FileWatcher::start(
            root.to_string_lossy().into_owned(),
            opts,
            Arc::new(|_| {}),
            None,
            Some(Arc::new(move || {
                rescans_cb.fetch_add(1, Ordering::SeqCst);
            })),
        )
        .expect("start watcher");
        assert!(watcher.wait_ready(Duration::from_secs(1)));
        fs::remove_dir_all(&root).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while rescans.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "missing root never triggered rescan"
            );
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(150));
        assert_eq!(
            rescans.load(Ordering::SeqCst),
            1,
            "vanished root triggers one reconcile per missing episode"
        );
    }

    #[test]
    fn start_with_baseline_reports_edits_made_after_capture() {
        let tmp = trace_testkit::TempDir::new("watcher-baseline");
        let root = tmp.path().join("proj");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() {}").unwrap();
        let opts = WatchOptions {
            poll_interval_ms: 20,
            debounce_ms: 20,
            ..WatchOptions::default()
        };
        // Capture the baseline before "indexing", then edit while the index
        // runs — index_repository does not see the edit, so the watcher must.
        let baseline = snapshot_root(&root, &opts).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() { let changed = 1; }").unwrap();

        let changes: Arc<std::sync::Mutex<Vec<Vec<String>>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let changes_cb = Arc::clone(&changes);
        let watcher = FileWatcher::start_with_baseline(
            root.to_string_lossy().into_owned(),
            opts,
            Some(baseline),
            Arc::new(move |paths| changes_cb.lock().unwrap().push(paths)),
            None,
            None,
        )
        .expect("start watcher");
        assert!(watcher.wait_ready(Duration::from_secs(1)));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            if changes
                .lock()
                .unwrap()
                .iter()
                .any(|batch| batch.iter().any(|p| p == "src/a.rs"))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "edit made after baseline capture never reported"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn adaptive_poll_interval_scales_with_file_count_and_walk_duration() {
        // Small trees keep the configured base cadence.
        assert_eq!(adaptive_poll_interval_ms(1_000, 0, 0), 1_000);
        assert_eq!(adaptive_poll_interval_ms(1_000, 1_000, 0), 1_000);
        assert_eq!(adaptive_poll_interval_ms(20, 8, 1), 20);
        // File-count tiers back off large roots (23k files -> 5 s at the
        // default 1 s base).
        assert_eq!(adaptive_poll_interval_ms(1_000, 5_000, 0), 2_000);
        assert_eq!(adaptive_poll_interval_ms(1_000, 23_657, 0), 5_000);
        assert_eq!(adaptive_poll_interval_ms(1_000, 50_000, 0), 10_000);
        assert_eq!(adaptive_poll_interval_ms(1_000, 100_000, 0), 20_000);
        // File-count tiers are capped at 30 s.
        assert_eq!(adaptive_poll_interval_ms(1_000, 10_000_000, 0), 20_000);
        assert_eq!(adaptive_poll_interval_ms(5_000, 10_000_000, 0), 30_000);
        // A slow walk imposes a 10x duration floor that is not clamped to the
        // file-count ceiling.
        assert_eq!(adaptive_poll_interval_ms(1_000, 100, 1_500), 15_000);
        assert_eq!(adaptive_poll_interval_ms(1_000, 100, 5_000), 50_000);
        // The configured base is always a floor (even above the 30 s cap).
        assert_eq!(adaptive_poll_interval_ms(60_000, 100, 0), 60_000);
    }

    #[test]
    fn slow_walk_poll_interval_is_not_clamped_to_the_file_count_ceiling() {
        // Observed in production: a multi-root container tree whose watcher
        // scan took ~97 s while only ~2.7k files were watch-eligible. The
        // 30 s ceiling turned the walk-duration floor into a near-continuous
        // re-walk loop that pinned one CPU core.
        let walk_ms = 97_000;
        let interval = adaptive_poll_interval_ms(1_000, 2_693, walk_ms);
        assert_eq!(interval, walk_ms * WALK_DURATION_POLL_FACTOR);
        // Idle backoff never shortens the duration floor.
        assert_eq!(idle_poll_interval_ms(interval, 1_000, 4), interval);
        // Walk duty stays at or below 1/10 of wall time (one core not pinned).
        assert!(walk_ms * 100 / interval <= 100 / WALK_DURATION_POLL_FACTOR);
        // Even a walk just over the ceiling leaves proportional idle time.
        assert_eq!(adaptive_poll_interval_ms(1_000, 100, 31_000), 310_000);
    }

    #[test]
    fn idle_poll_interval_backs_off_unchanged_trees_and_resets() {
        // Default 1 s base ramps 1 → 2 → 4 → 8 → 10 s and holds the cap.
        assert_eq!(idle_poll_interval_ms(1_000, 1_000, 0), 1_000);
        assert_eq!(idle_poll_interval_ms(1_000, 1_000, 1), 2_000);
        assert_eq!(idle_poll_interval_ms(1_000, 1_000, 2), 4_000);
        assert_eq!(idle_poll_interval_ms(1_000, 1_000, 3), 8_000);
        assert_eq!(idle_poll_interval_ms(1_000, 1_000, 4), 10_000);
        assert_eq!(idle_poll_interval_ms(1_000, 1_000, 99), 10_000);
        // A detected change resets idle_scans to 0 → base cadence again.
        assert_eq!(idle_poll_interval_ms(1_000, 1_000, 0), 1_000);

        // Short test cadences stay short: cap scales with base × 16.
        assert_eq!(idle_poll_interval_ms(20, 20, 0), 20);
        assert_eq!(idle_poll_interval_ms(20, 20, 1), 40);
        assert_eq!(idle_poll_interval_ms(20, 20, 4), 320);
        assert_eq!(idle_poll_interval_ms(20, 20, 99), 320);

        // Adaptive floors for large trees / slow walks are never shortened.
        assert_eq!(idle_poll_interval_ms(30_000, 1_000, 0), 30_000);
        assert_eq!(idle_poll_interval_ms(30_000, 1_000, 4), 30_000);
        assert_eq!(idle_poll_interval_ms(60_000, 60_000, 4), 60_000);
    }

    #[test]
    fn walk_duration_stall_outlier_does_not_back_off_small_tree() {
        let mut window = WalkDurationWindow::default();
        // A huge first sample is zero-padded out and cannot trigger backoff.
        window.record(5_000);
        assert_eq!(window.median_ms(), 0);
        assert_eq!(
            adaptive_poll_interval_ms(1_000, 100, window.median_ms()),
            1_000
        );

        // A single stalled scan inside a fast window is ignored.
        window.record(5);
        window.record(5);
        assert_eq!(window.median_ms(), 5);
        window.record(5_000);
        assert_eq!(window.median_ms(), 5);
        assert_eq!(
            adaptive_poll_interval_ms(1_000, 100, window.median_ms()),
            1_000
        );

        // Repeated slow walks are real; the median rises and backs off.
        window.record(5_000);
        assert_eq!(window.median_ms(), 5_000);
        assert_eq!(
            adaptive_poll_interval_ms(1_000, 100, window.median_ms()),
            50_000
        );
    }

    #[test]
    fn file_stamp_and_snapshot_key_stay_compact() {
        // One entry exists per watched file (snapshot + scratch during a scan).
        // `Option<i64>` would pad FileStamp to 24 bytes and `String` is 24
        // bytes on 64-bit, so keep both compact and fail if a field regresses.
        assert_eq!(std::mem::size_of::<FileStamp>(), 16);
        assert!(std::mem::size_of::<Box<str>>() <= 16);
    }

    #[test]
    fn snapshot_root_into_reuses_map_capacity_and_shrinks_when_tree_shrinks() {
        let tmp = trace_testkit::TempDir::new("watcher-reuse");
        let root = tmp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..400 {
            fs::write(root.join(format!("src/f{i}.rs")), "fn f() {}").unwrap();
        }
        let opts = WatchOptions::default();
        let mut snapshot = HashMap::new();
        assert!(snapshot_root_into(root, &opts, &mut snapshot, None));
        assert_eq!(snapshot.len(), 400);
        let initial_capacity = snapshot.capacity();

        // A second scan reuses the map allocation instead of rebuilding it.
        assert!(snapshot_root_into(root, &opts, &mut snapshot, None));
        assert_eq!(snapshot.capacity(), initial_capacity);

        // Shrinking the tree releases the oversized map on the next scan.
        for i in 1..400 {
            fs::remove_file(root.join(format!("src/f{i}.rs"))).unwrap();
        }
        assert!(snapshot_root_into(root, &opts, &mut snapshot, None));
        assert_eq!(snapshot.len(), 1);
        assert!(snapshot.capacity() < initial_capacity);
    }

    #[test]
    fn refresh_snapshot_matches_diff_and_reuses_existing_keys() {
        let tmp = trace_testkit::TempDir::new("watcher-refresh");
        let root = tmp.path().join("proj");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/a.rs"), "fn a() {}").unwrap();
        fs::write(root.join("src/b.rs"), "fn b() {}").unwrap();
        let opts = WatchOptions::default();
        let before = snapshot_root(&root, &opts).unwrap();
        let mut snapshot = before.clone();
        let mut scratch = HashMap::new();
        let mut diff = SnapshotDiff::default();
        let walk_opts = build_walk_options(&opts, None);
        let a_key_ptr = snapshot.get_key_value("src/a.rs").unwrap().0.as_ptr();

        std::thread::sleep(Duration::from_millis(20));
        fs::write(root.join("src/a.rs"), "fn a() { let changed = 1; }").unwrap();
        fs::remove_file(root.join("src/b.rs")).unwrap();
        fs::write(root.join("src/c.rs"), "fn c() {}").unwrap();
        fs::write(root.join("app.db-wal"), "sidecar").unwrap();

        assert!(refresh_snapshot(
            &root,
            &opts,
            &walk_opts,
            &mut snapshot,
            &mut scratch,
            &mut diff,
        ));
        let expected = snapshot_root(&root, &opts).unwrap();
        assert_eq!(snapshot, expected);
        assert_eq!(diff, diff_snapshots(&before, &expected));
        assert_eq!(diff.changed, vec!["src/a.rs", "src/c.rs"]);
        assert_eq!(diff.deleted, vec!["src/b.rs"]);
        assert!(scratch.is_empty());
        // The existing path's key allocation moved into the new snapshot
        // instead of being reallocated.
        assert_eq!(
            snapshot.get_key_value("src/a.rs").unwrap().0.as_ptr(),
            a_key_ptr,
            "modified path should reuse its existing key allocation"
        );

        // A steady-state refresh produces an empty diff and swaps back.
        assert!(refresh_snapshot(
            &root,
            &opts,
            &walk_opts,
            &mut snapshot,
            &mut scratch,
            &mut diff,
        ));
        assert!(diff.changed.is_empty());
        assert!(diff.deleted.is_empty());
        assert_eq!(snapshot, expected);
        assert!(scratch.is_empty());
    }

    #[test]
    fn stop_during_walk_cancels_snapshot_promptly() {
        let tmp = trace_testkit::TempDir::new("watcher-stop-walk");
        let root = tmp.path().join("proj");
        fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..200 {
            fs::write(root.join(format!("src/f{i}.rs")), "fn f() {}").unwrap();
        }
        let opts = WatchOptions::default();

        // A cancelled token short-circuits the snapshot walk and leaves an
        // existing snapshot map untouched.
        let token = CancelToken::new();
        token.cancel();
        let started = std::time::Instant::now();
        assert!(snapshot_root_cancellable(&root, &opts, Some(&token)).is_none());
        assert!(started.elapsed() < Duration::from_secs(1));
        let mut existing = snapshot_root(&root, &opts).unwrap();
        let before_len = existing.len();
        assert!(!snapshot_root_into(
            &root,
            &opts,
            &mut existing,
            Some(&token)
        ));
        assert_eq!(existing.len(), before_len);

        // A stop request cancels the watcher's walk token and the thread
        // joins promptly.
        let watcher = FileWatcher::start(
            root.to_string_lossy().into_owned(),
            WatchOptions {
                poll_interval_ms: 1_000,
                ..WatchOptions::default()
            },
            Arc::new(|_| {}),
            None,
            None,
        )
        .expect("start watcher");
        watcher.request_stop();
        assert!(
            watcher.cancel.is_cancelled(),
            "request_stop must cancel the in-flight snapshot walk token"
        );
        let started = std::time::Instant::now();
        watcher.wait_with_budget(Duration::from_secs(2));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "watcher did not stop promptly: {:?}",
            started.elapsed()
        );
    }
}
