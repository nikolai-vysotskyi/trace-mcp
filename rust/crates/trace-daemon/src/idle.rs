// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Resident-project bookkeeping: eager-load selection, idle-unload / LRU
//! planning, stalled-indexing latch, session idle bookkeeping, status
//! sentinels and the queued reindex-file drain.
//!
//! Pure planning functions mirror `src/daemon/eager-load.ts`,
//! `src/daemon/project-bookkeeping.ts` and the relevant `ProjectManager`
//! methods (`sweepEligibility`, `unloadIdleProjects`, `getStalledIndexing`,
//! `warnOnIndexingStalls`). Sentinel naming and shapes mirror
//! `src/server/heartbeat.ts` and `src/cli/prune.ts`.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::Value;

use trace_core::project_hash;

use crate::registry::RegistryEntry;
use crate::time::{iso8601_now, parse_iso8601_ms};

// ── Eager-load selection (TRA-278, TRA-1863) ─────────────────────────────

/// Result of splitting registered projects for startup load.
#[derive(Debug, Clone, Default)]
pub struct EagerLoadSelection {
    pub eager: Vec<RegistryEntry>,
    pub deferred: Vec<RegistryEntry>,
}

fn entry_recency_ms(entry: &RegistryEntry) -> u64 {
    let raw = entry
        .last_indexed
        .as_deref()
        .or(Some(entry.added_at.as_str()));
    raw.and_then(parse_iso8601_ms).unwrap_or(0)
}

fn multi_root_children(entry: &RegistryEntry) -> Vec<String> {
    if entry.extra.get("type").and_then(Value::as_str) != Some("multi-root") {
        return Vec::new();
    }
    entry
        .extra
        .get("children")
        .and_then(Value::as_array)
        .map(|children| {
            children
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Split registered projects into eager (loaded at boot) and deferred (lazy
/// load on first request). `cap <= 0` or `entries.len() <= cap` loads
/// everything. Ranking is recency (`lastIndexed`, falling back to `addedAt`).
/// A multi-root parent pulled into the eager set brings its still-deferred
/// registered children with it (one logical unit stays co-resident).
pub fn select_eager_load_roots(entries: &[RegistryEntry], cap: usize) -> EagerLoadSelection {
    if cap == 0 || entries.len() <= cap {
        return EagerLoadSelection {
            eager: entries.to_vec(),
            deferred: Vec::new(),
        };
    }
    let mut ranked: Vec<RegistryEntry> = entries.to_vec();
    // Stable sort: ties keep registry order.
    ranked.sort_by_key(|entry| std::cmp::Reverse(entry_recency_ms(entry)));
    let mut eager: Vec<RegistryEntry> = ranked[..cap].to_vec();
    let deferred: Vec<RegistryEntry> = ranked[cap..].to_vec();
    let mut eager_roots: HashSet<String> = eager.iter().map(|e| e.root.clone()).collect();
    let mut deferred_by_root: BTreeMap<String, RegistryEntry> = deferred
        .iter()
        .map(|entry| (entry.root.clone(), entry.clone()))
        .collect();
    let parents: Vec<RegistryEntry> = eager.clone();
    for parent in &parents {
        for child_root in multi_root_children(parent) {
            if let Some(child) = deferred_by_root.remove(&child_root) {
                eager_roots.insert(child.root.clone());
                eager.push(child);
            }
        }
    }
    let deferred = deferred
        .into_iter()
        .filter(|entry| !eager_roots.contains(&entry.root))
        .collect();
    EagerLoadSelection { eager, deferred }
}

// ── Session idle bookkeeping (TRA-1719) ──────────────────────────────────

/// Lower clamp for derived session idle reap thresholds.
pub const SESSION_IDLE_MIN_MS: u64 = 5 * 60 * 1000;
/// Upper clamp for derived session idle reap thresholds.
pub const SESSION_IDLE_MAX_MS: u64 = 60 * 60 * 1000;
/// Default session idle threshold (half of the 30-minute project TTL).
pub const DEFAULT_SESSION_IDLE_MS: u64 = 15 * 60 * 1000;

/// Resolve the session idle reap threshold: half the project idle-unload TTL
/// in minutes, clamped to `[5 min, 1 h]`. Accepts minutes (or ms above
/// 10 000, matching the TS coercion). Invalid/zero falls back to 30 minutes.
pub fn resolve_session_idle_ms(project_idle_unload: Option<f64>) -> u64 {
    let minutes = match project_idle_unload {
        Some(value) if value > 10_000.0 => value / 60_000.0,
        Some(value) if value.is_finite() && value > 0.0 => value,
        _ => 30.0,
    };
    let half = (minutes * 60_000.0 / 2.0).round() as u64;
    half.clamp(SESSION_IDLE_MIN_MS, SESSION_IDLE_MAX_MS)
}

/// Select sessions idle at least `idle_ms` (`now - last_seen >= idle_ms`).
/// `idle_ms == 0` disables the sweep.
pub fn collect_idle_sessions(
    last_seen: &BTreeMap<String, u64>,
    now: u64,
    idle_ms: u64,
) -> Vec<String> {
    if idle_ms == 0 {
        return Vec::new();
    }
    let mut out: Vec<String> = last_seen
        .iter()
        .filter(|(_, seen)| now.saturating_sub(**seen) >= idle_ms)
        .map(|(sid, _)| sid.clone())
        .collect();
    out.sort();
    out
}

// ── Daemon idle-exit monitor (DaemonIdleMonitor) ─────────────────────────

/// Pure idle-exit state machine: arms a deadline only while not busy,
/// cancels it on busy activity, and fires once when the deadline elapses
/// while still idle.
#[derive(Debug, Clone)]
pub struct IdleMonitor {
    idle_timeout_ms: u64,
    deadline_ms: Option<u64>,
    fired: bool,
}

impl IdleMonitor {
    pub fn new(idle_timeout_ms: u64) -> Self {
        Self {
            idle_timeout_ms,
            deadline_ms: None,
            fired: false,
        }
    }

    pub fn enabled(&self) -> bool {
        self.idle_timeout_ms > 0
    }

    /// Re-evaluate after client/session/request activity.
    pub fn on_activity(&mut self, now: u64, busy: bool) {
        if !self.enabled() || self.fired {
            return;
        }
        if busy {
            self.deadline_ms = None;
        } else {
            self.deadline_ms = Some(now.saturating_add(self.idle_timeout_ms));
        }
    }

    /// Poll the armed deadline; returns true exactly once when it fires.
    pub fn poll(&mut self, now: u64, busy: bool) -> bool {
        if !self.enabled() || self.fired || busy {
            return false;
        }
        let Some(deadline) = self.deadline_ms else {
            return false;
        };
        if now < deadline {
            return false;
        }
        self.fired = true;
        self.deadline_ms = None;
        true
    }

    pub fn deadline_ms(&self) -> Option<u64> {
        self.deadline_ms
    }

    pub fn stop(&mut self) {
        self.deadline_ms = None;
    }
}

// ── Idle unload / LRU sweep planning (TRA-422, TRA-1625, TRA-1738) ───────

/// Read-only classification of currently resident projects with the exact
/// exemptions `plan_unload` applies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepEligibility {
    pub loaded: usize,
    pub busy: usize,
    pub pinned: usize,
    pub fresh: usize,
    pub evictable: usize,
}

/// One resident project considered by the idle sweep.
#[derive(Debug, Clone)]
pub struct ResidentCandidate {
    pub root: String,
    pub last_accessed_at: u64,
    pub busy: bool,
    /// Connected clients / MCP sessions / in-flight references.
    pub ref_count: usize,
}

/// Planned sweep outcome: the eligibility breakdown plus the roots selected
/// for unload (TTL victims first, then LRU-first fill to the ceiling).
#[derive(Debug, Clone, Default)]
pub struct UnloadPlan {
    pub eligibility: SweepEligibility,
    pub roots: Vec<String>,
    /// True when the post-sweep size is still over `max_loaded`.
    pub still_over_cap: bool,
}

/// Compute `sweepEligibility` (read-only) for a resident set.
pub fn sweep_eligibility(
    residents: &[ResidentCandidate],
    now: u64,
    idle_ms: u64,
    max_loaded: usize,
) -> SweepEligibility {
    let mut out = SweepEligibility::default();
    let mut evictable: Vec<&ResidentCandidate> = Vec::new();
    for candidate in residents {
        out.loaded += 1;
        if candidate.busy {
            out.busy += 1;
            continue;
        }
        if candidate.ref_count > 0 {
            out.pinned += 1;
            continue;
        }
        evictable.push(candidate);
    }
    let mut selected: HashSet<&str> = HashSet::new();
    if idle_ms > 0 {
        for candidate in &evictable {
            if now.saturating_sub(candidate.last_accessed_at) >= idle_ms {
                selected.insert(candidate.root.as_str());
            }
        }
    }
    if max_loaded > 0 && out.loaded > max_loaded {
        let over_by = out.loaded - max_loaded;
        let mut lru_first: Vec<&ResidentCandidate> = evictable.clone();
        lru_first.sort_by_key(|candidate| candidate.last_accessed_at);
        for candidate in lru_first {
            if selected.len() >= over_by {
                break;
            }
            selected.insert(candidate.root.as_str());
        }
    }
    out.evictable = selected.len();
    out.fresh = evictable.len().saturating_sub(selected.len());
    out
}

/// Plan one idle-unload sweep tick. Exemptions: busy projects (`starting` /
/// `indexing`) and pinned projects (`ref_count > 0`). TTL victims are
/// uncapped; when still over `max_loaded`, LRU-first evictables fill up to
/// `over_by`.
pub fn plan_unload(
    residents: &[ResidentCandidate],
    now: u64,
    idle_ms: u64,
    max_loaded: usize,
) -> UnloadPlan {
    let eligibility = sweep_eligibility(residents, now, idle_ms, max_loaded);
    let mut roots: Vec<String> = Vec::new();
    if idle_ms == 0 && max_loaded == 0 {
        return UnloadPlan {
            eligibility,
            roots,
            still_over_cap: false,
        };
    }
    let mut evictable: Vec<&ResidentCandidate> = Vec::new();
    for candidate in residents {
        if candidate.busy || candidate.ref_count > 0 {
            continue;
        }
        evictable.push(candidate);
    }
    let mut selected: HashSet<String> = HashSet::new();
    if idle_ms > 0 {
        for candidate in &evictable {
            if now.saturating_sub(candidate.last_accessed_at) >= idle_ms {
                selected.insert(candidate.root.clone());
            }
        }
    }
    if max_loaded > 0 && residents.len() > max_loaded {
        let over_by = residents.len() - max_loaded;
        let mut lru_first: Vec<&ResidentCandidate> = evictable.clone();
        lru_first.sort_by_key(|candidate| candidate.last_accessed_at);
        for candidate in lru_first {
            if selected.len() >= over_by {
                break;
            }
            selected.insert(candidate.root.clone());
        }
    }
    // Deterministic order: oldest access first, then root name.
    let mut selected_list: Vec<&ResidentCandidate> = evictable
        .iter()
        .copied()
        .filter(|candidate| selected.contains(&candidate.root))
        .collect();
    selected_list.sort_by(|a, b| {
        a.last_accessed_at
            .cmp(&b.last_accessed_at)
            .then_with(|| a.root.cmp(&b.root))
    });
    roots.extend(selected_list.into_iter().map(|c| c.root.clone()));
    let post_loaded = residents.len().saturating_sub(roots.len());
    UnloadPlan {
        eligibility,
        roots,
        still_over_cap: max_loaded > 0 && post_loaded > max_loaded,
    }
}

/// Latch for the "still over ceiling after sweep" warning: warn once per
/// episode, reset once a sweep ends under the ceiling.
#[derive(Debug, Default)]
pub struct OverCapLatch {
    warned: bool,
}

impl OverCapLatch {
    /// Returns true when the caller should log the warning this tick.
    pub fn record(&mut self, still_over_cap: bool) -> bool {
        if still_over_cap {
            if self.warned {
                return false;
            }
            self.warned = true;
            true
        } else {
            self.warned = false;
            false
        }
    }

    pub fn is_warned(&self) -> bool {
        self.warned
    }
}

// ── Stalled-indexing warn latch (TRA-1843) ───────────────────────────────

/// How long a project may sit in `starting`/`indexing` before being called
/// stalled (warn-only).
pub const INDEXING_STALL_WARN_MS: u64 = 15 * 60_000;

/// One project stalled in `starting`/`indexing`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StalledProject {
    pub root: String,
    pub status: String,
    pub stalled_ms: u64,
}

/// Projects stuck in `starting`/`indexing` at least `threshold_ms`. Entries
/// without an `indexing_started_at` timestamp are skipped.
pub fn stalled_indexing(
    entries: &[(String, String, Option<u64>)],
    now: u64,
    threshold_ms: u64,
) -> Vec<StalledProject> {
    let mut out: Vec<StalledProject> = Vec::new();
    for (root, status, started_at) in entries {
        if status != "starting" && status != "indexing" {
            continue;
        }
        let Some(started_at) = started_at else {
            continue;
        };
        let stalled_ms = now.saturating_sub(*started_at);
        if stalled_ms >= threshold_ms {
            out.push(StalledProject {
                root: root.clone(),
                status: status.clone(),
                stalled_ms,
            });
        }
    }
    out.sort_by(|a, b| a.root.cmp(&b.root));
    out
}

/// Per-root warning latch: one warn per stall episode; a root leaving
/// `starting`/`indexing` re-arms its warning.
#[derive(Debug, Default)]
pub struct StallWarnLatch {
    warned: HashSet<String>,
}

impl StallWarnLatch {
    /// Prune exited roots and return the stalled roots that newly warrant a
    /// warning this tick.
    pub fn warn_new(&mut self, stalled: &[StalledProject]) -> Vec<StalledProject> {
        let current: HashSet<&str> = stalled.iter().map(|s| s.root.as_str()).collect();
        self.warned.retain(|root| current.contains(root.as_str()));
        let mut fresh = Vec::new();
        for item in stalled {
            if self.warned.insert(item.root.clone()) {
                fresh.push(item.clone());
            }
        }
        fresh
    }

    pub fn len(&self) -> usize {
        self.warned.len()
    }

    pub fn is_empty(&self) -> bool {
        self.warned.is_empty()
    }
}

// ── Status sentinels (heartbeat.ts / prune.ts) ───────────────────────────

/// Sentinel schema version (TS `STATUS_SCHEMA_VERSION`).
pub const STATUS_SCHEMA_VERSION: u32 = 2;
/// Flush cadence while at least one session is active for the project.
pub const SENTINEL_FLUSH_ACTIVE_MS: u64 = 5_000;
/// Slower flush cadence while no session is active.
pub const SENTINEL_FLUSH_IDLE_MS: u64 = 30_000;
/// Age after which a sentinel left by a crashed server is collected.
pub const STALE_SENTINEL_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// Default orphan-sentinel TTL in days (`DEFAULT_ORPHAN_STATUS_TTL_DAYS`).
pub const DEFAULT_ORPHAN_STATUS_TTL_DAYS: u64 = 1;

const SWEPT_SENTINEL_PREFIXES: &[&str] = &[
    "trace-mcp-status-",
    "trace-mcp-alive-",
    "trace-mcp-bypass-",
    "trace-mcp-consulted-",
];

/// Primary sentinel directory for this daemon instance (`<data_dir>/status`;
/// TS uses `$TRACE_MCP_HOME/status`).
pub fn status_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("status")
}

/// Project hash used in sentinel names (`projectHash(path.resolve(root))`).
pub fn sentinel_hash(root: &str) -> String {
    let normalized = trace_core::normalize_abs(Path::new(root));
    project_hash(normalized.to_string_lossy().as_ref())
}

pub fn status_file_name(root: &str) -> String {
    format!("trace-mcp-status-{}.json", sentinel_hash(root))
}

pub fn alive_file_name(root: &str) -> String {
    format!("trace-mcp-alive-{}", sentinel_hash(root))
}

pub fn consulted_file_name(root: &str) -> String {
    format!("trace-mcp-consulted-{}", sentinel_hash(root))
}

/// Rich status payload (wire/storage-compatible with TS `StatusState`).
#[derive(Debug, Clone, Serialize)]
pub struct StatusState {
    pub schema: u32,
    pub pid: u32,
    pub transport: String,
    pub started_at: String,
    pub last_heartbeat_at: String,
    pub last_successful_tool_call_at: Option<String>,
    pub last_failed_tool_call_at: Option<String>,
    pub tool_calls_total: u64,
    pub tool_calls_failed: u64,
    pub mcp_sessions_active: usize,
}

/// Per-resident-project heartbeat sentinel writer.
#[derive(Debug, Clone)]
pub struct StatusSentinel {
    pub root: String,
    pub status_dir: PathBuf,
    pub state: StatusState,
}

fn safe_tmp_write(dir: &Path, path: &Path, content: &[u8]) -> std::io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".tmp-{}-{}-{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed),
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("sentinel")
    ));
    {
        // Advisory heartbeat files: mirror TS `writeTmpFileSync`, which does
        // not fsync. `rename` still publishes atomically; skipping `sync_all`
        // avoids four disk syncs per resident project every idle interval.
        let mut file = fs::File::create(&tmp)?;
        file.write_all(content)?;
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

impl StatusSentinel {
    pub fn new(root: &str, data_dir: &Path, now_iso: String, transport: &str) -> Self {
        Self {
            root: root.to_string(),
            status_dir: status_dir(data_dir),
            state: StatusState {
                schema: STATUS_SCHEMA_VERSION,
                pid: std::process::id(),
                transport: transport.to_string(),
                started_at: now_iso.clone(),
                last_heartbeat_at: now_iso,
                last_successful_tool_call_at: None,
                last_failed_tool_call_at: None,
                tool_calls_total: 0,
                tool_calls_failed: 0,
                mcp_sessions_active: if transport == "stdio" { 1 } else { 0 },
            },
        }
    }

    pub fn path(&self) -> PathBuf {
        self.status_dir.join(status_file_name(&self.root))
    }

    pub fn legacy_path(&self) -> PathBuf {
        self.status_dir.join(alive_file_name(&self.root))
    }

    pub fn tmpdir_paths(&self) -> (PathBuf, PathBuf) {
        let tmp = std::env::temp_dir();
        (
            tmp.join(status_file_name(&self.root)),
            tmp.join(alive_file_name(&self.root)),
        )
    }

    pub fn record_tool_call(&mut self, success: bool) {
        self.state.tool_calls_total += 1;
        let now = iso8601_now();
        if success {
            self.state.last_successful_tool_call_at = Some(now);
        } else {
            self.state.tool_calls_failed += 1;
            self.state.last_failed_tool_call_at = Some(now);
        }
    }

    pub fn set_sessions_active(&mut self, count: usize) {
        self.state.mcp_sessions_active = count;
    }

    /// Best-effort flush to the primary directory and the `$TMPDIR` legacy
    /// copies (mirrors TS `flush()`).
    pub fn flush(&mut self) {
        self.state.last_heartbeat_at = iso8601_now();
        let payload = match serde_json::to_vec(&self.state) {
            Ok(bytes) => bytes,
            Err(_) => return,
        };
        let stamp = crate::time::now_ms().to_string().into_bytes();
        let _ = safe_tmp_write(&self.status_dir, &self.path(), &payload);
        let _ = safe_tmp_write(&self.status_dir, &self.legacy_path(), &stamp);
        let (tmp_file, tmp_legacy) = self.tmpdir_paths();
        if let Some(tmp_dir) = tmp_file.parent() {
            let _ = safe_tmp_write(tmp_dir, &tmp_file, &payload);
            let _ = safe_tmp_write(tmp_dir, &tmp_legacy, &stamp);
        }
    }

    /// Remove this root's sentinel files (primary + `$TMPDIR` copies).
    pub fn stop(&self) {
        let (tmp_file, tmp_legacy) = self.tmpdir_paths();
        for path in [self.path(), self.legacy_path(), tmp_file, tmp_legacy] {
            let _ = fs::remove_file(path);
        }
    }

    /// Cadence between flushes based on active sessions.
    pub fn flush_interval_ms(&self) -> u64 {
        if self.state.mcp_sessions_active > 0 {
            SENTINEL_FLUSH_ACTIVE_MS
        } else {
            SENTINEL_FLUSH_IDLE_MS
        }
    }
}

/// Sweep sentinels whose mtime is older than the stale window (7 days), by
/// prefix list in `status_dir` (TS `sweepStaleSentinels`).
pub fn sweep_stale_sentinels(data_dir: &Path, now_ms: u64) -> usize {
    let dir = status_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return 0;
    };
    let cutoff = now_ms.saturating_sub(STALE_SENTINEL_MAX_AGE_MS) as i64;
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !SWEPT_SENTINEL_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(i64::MAX);
        if mtime_ms > cutoff {
            continue;
        }
        if meta.is_dir() {
            if fs::remove_dir_all(&path).is_ok() {
                removed += 1;
            }
        } else if fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Delete every status sentinel belonging to one project root (TRA-2062):
/// status JSON, legacy alive file and consulted marker, in the primary
/// directory and the `$TMPDIR` copies. Symlinks are never followed.
pub fn delete_status_sentinels_for_root(root: &str, data_dir: &Path) -> Vec<PathBuf> {
    let hash = sentinel_hash(root);
    let names = [
        format!("trace-mcp-status-{hash}.json"),
        format!("trace-mcp-alive-{hash}"),
        format!("trace-mcp-consulted-{hash}"),
    ];
    let mut removed = Vec::new();
    for dir in [status_dir(data_dir), std::env::temp_dir()] {
        for name in &names {
            let full = dir.join(name);
            let Ok(meta) = fs::symlink_metadata(&full) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let ok = if meta.is_dir() {
                fs::remove_dir_all(&full).is_ok()
            } else if meta.is_file() {
                fs::remove_file(&full).is_ok()
            } else {
                false
            };
            if ok {
                removed.push(full);
            }
        }
    }
    removed
}

/// Result of the orphan status-sentinel sweep.
#[derive(Debug, Clone, Default)]
pub struct OrphanStatusSweepResult {
    pub removed: Vec<PathBuf>,
    pub scanned_orphans: usize,
    pub retained_within_ttl: usize,
    pub retained_live: usize,
}

fn extract_db_hash(basename: &str) -> Option<String> {
    let stem = basename.strip_suffix(".db")?;
    if let Some((prefix, _session)) = stem.split_once("-session-") {
        return prefix
            .rsplit('-')
            .next()
            .filter(|token| token.len() == 12 && token.chars().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase);
    }
    if let Some(rest) = stem.strip_prefix("daemon-task-cache-") {
        return rest
            .rsplit('-')
            .next()
            .filter(|token| token.len() == 12 && token.chars().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase);
    }
    stem.rsplit('-')
        .next()
        .filter(|token| token.len() == 12 && token.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
}

/// Collect hashes referenced by registered roots, their `dbPath` basenames
/// and multi-root children.
fn live_hashes(entries: &[RegistryEntry]) -> HashSet<String> {
    let mut hashes = HashSet::new();
    for entry in entries {
        hashes.insert(sentinel_hash(&entry.root));
        if let Some(file) = Path::new(&entry.db_path)
            .file_name()
            .and_then(|n| n.to_str())
        {
            if let Some(hash) = extract_db_hash(file) {
                hashes.insert(hash);
            }
        }
        if let Some(children) = entry.extra.get("children").and_then(Value::as_array) {
            for child in children.iter().filter_map(Value::as_str) {
                hashes.insert(sentinel_hash(child));
            }
        }
    }
    hashes
}

fn index_db_hashes(data_dir: &Path) -> HashSet<String> {
    let mut hashes = HashSet::new();
    for dir in [
        data_dir.join("index"),
        data_dir.join("index").join("ephemeral"),
    ] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".db") {
                continue;
            }
            if let Some(hash) = extract_db_hash(&name) {
                hashes.insert(hash);
            }
        }
    }
    hashes
}

/// Gated backstop sweeping orphan status sentinels: a sentinel is dead only
/// when its hash maps to no registered root, no registered `dbPath` and no
/// index DB basename — and only past `max_age_days`. Everything else in the
/// status dir is never matched.
pub fn sweep_orphan_status_sentinels(
    data_dir: &Path,
    entries: &[RegistryEntry],
    now_ms: u64,
    max_age_days: u64,
) -> OrphanStatusSweepResult {
    let mut result = OrphanStatusSweepResult::default();
    let dir = status_dir(data_dir);
    let Ok(names) = fs::read_dir(&dir) else {
        return result;
    };
    let live = live_hashes(entries);
    let index_hashes = index_db_hashes(data_dir);
    let cutoff = now_ms.saturating_sub(max_age_days.saturating_mul(24 * 60 * 60 * 1000)) as i64;
    for entry in names.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // ^trace-mcp-(status|alive|consulted)-([0-9a-f]{12})(\.json)?$ — case-insensitive.
        let lower = name.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("trace-mcp-") else {
            continue;
        };
        let Some((kind, tail)) = rest.split_once('-') else {
            continue;
        };
        if !matches!(kind, "status" | "alive" | "consulted") {
            continue;
        }
        let (hash_part, has_json) = match tail.strip_suffix(".json") {
            Some(head) => (head, true),
            None => (tail, false),
        };
        if hash_part.len() != 12 || !hash_part.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        // `status` always carries `.json`; `alive`/`consulted` never do.
        if (kind == "status") != has_json {
            continue;
        }
        let hash = hash_part.to_string();
        if live.contains(&hash) || index_hashes.contains(&hash) {
            result.retained_live += 1;
            continue;
        }
        result.scanned_orphans += 1;
        let full = entry.path();
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(i64::MAX);
        if meta.file_type().is_symlink() || mtime_ms >= cutoff {
            result.retained_within_ttl += 1;
            continue;
        }
        let ok = if meta.is_dir() {
            fs::remove_dir_all(&full).is_ok()
        } else {
            fs::remove_file(&full).is_ok()
        };
        if ok {
            result.removed.push(full);
        }
    }
    result
}

// ── Queued reindex-file orchestration (reindex-file-handler.ts) ──────────

/// Bound for draining in-flight reindex work (TS `REINDEX_DRAIN_TIMEOUT_MS`).
pub const REINDEX_DRAIN_TIMEOUT_MS: u64 = 5_000;
/// First pause between attempts when a queued batch finds the reindex lock busy.
pub const QUEUED_REINDEX_RETRY_DELAY_MS: u64 = 250;
/// Ceiling for the retry backoff.
pub const QUEUED_REINDEX_RETRY_MAX_DELAY_MS: u64 = 2_000;
/// A queued batch that waited this long logs one warn and keeps waiting.
pub const QUEUED_REINDEX_WAIT_WARN_MS: u64 = 30_000;
/// Max paths indexed per queued batch.
pub const QUEUED_REINDEX_MAX_BATCH: usize = 64;

/// Per-project pending reindex-file queue: insertion-ordered paths with the
/// epoch-ms each path was first accepted. Re-enqueuing an existing path keeps
/// its original position (Map semantics).
#[derive(Debug, Default)]
pub struct ReindexQueue {
    entries: VecDeque<(String, u64)>,
    known: HashSet<String>,
}

impl ReindexQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&mut self, rel_path: impl Into<String>, accepted_ms: u64) {
        let rel_path = rel_path.into();
        if let Some(existing) = self.entries.iter_mut().find(|(p, _)| *p == rel_path) {
            existing.1 = accepted_ms;
            return;
        }
        self.known.insert(rel_path.clone());
        self.entries.push_back((rel_path, accepted_ms));
    }

    /// Pop up to `max` paths from the front of the queue.
    pub fn take_batch(&mut self, max: usize) -> Vec<(String, u64)> {
        let count = max.min(self.entries.len());
        let mut batch = Vec::with_capacity(count);
        for _ in 0..count {
            if let Some((path, accepted)) = self.entries.pop_front() {
                self.known.remove(&path);
                batch.push((path, accepted));
            }
        }
        batch
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.known.clear();
    }
}

/// Next retry delay for the queued reindex lock backoff (doubling, capped).
pub fn next_retry_delay_ms(current_ms: u64) -> u64 {
    current_ms
        .saturating_mul(2)
        .min(QUEUED_REINDEX_RETRY_MAX_DELAY_MS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(root: &str, last_indexed: Option<&str>, added_at: &str) -> RegistryEntry {
        RegistryEntry {
            name: root.to_string(),
            root: root.to_string(),
            db_path: format!("{root}.db"),
            last_indexed: last_indexed.map(str::to_string),
            added_at: added_at.to_string(),
            extra: serde_json::Map::new(),
        }
    }

    #[test]
    fn eager_load_loads_all_under_cap_or_when_disabled() {
        let entries = vec![
            entry("/a", None, "2020-01-01T00:00:00.000Z"),
            entry("/b", None, "2020-01-01T00:00:00.000Z"),
        ];
        let all = select_eager_load_roots(&entries, 8);
        assert_eq!(all.eager.len(), 2);
        assert!(all.deferred.is_empty());
        let disabled = select_eager_load_roots(&entries, 0);
        assert_eq!(disabled.eager.len(), 2);
        assert!(disabled.deferred.is_empty());
    }

    #[test]
    fn eager_load_ranks_recency_and_falls_back_to_added_at() {
        let entries = vec![
            entry(
                "/old",
                Some("2026-01-01T00:00:00.000Z"),
                "2020-01-01T00:00:00.000Z",
            ),
            entry(
                "/newest",
                Some("2026-08-28T00:00:00.000Z"),
                "2020-01-01T00:00:00.000Z",
            ),
            entry(
                "/middle",
                Some("2026-06-01T00:00:00.000Z"),
                "2020-01-01T00:00:00.000Z",
            ),
        ];
        let out = select_eager_load_roots(&entries, 2);
        assert_eq!(
            out.eager
                .iter()
                .map(|e| e.root.as_str())
                .collect::<Vec<_>>(),
            vec!["/newest", "/middle"]
        );
        assert_eq!(
            out.deferred
                .iter()
                .map(|e| e.root.as_str())
                .collect::<Vec<_>>(),
            vec!["/old"]
        );

        let never = vec![
            entry("/a", None, "2020-01-01T00:00:00.000Z"),
            entry("/b", None, "2026-05-01T00:00:00.000Z"),
        ];
        let out = select_eager_load_roots(&never, 1);
        assert_eq!(out.eager[0].root, "/b");
        assert_eq!(out.deferred[0].root, "/a");
    }

    #[test]
    fn eager_load_pulls_registered_multi_root_children_with_parent() {
        let mut parent = entry(
            "/mono",
            Some("2026-08-01T00:00:00.000Z"),
            "2020-01-01T00:00:00.000Z",
        );
        parent.extra.insert("type".into(), json!("multi-root"));
        parent
            .extra
            .insert("children".into(), json!(["/mono/child-a", "/mono/child-b"]));
        let entries = vec![
            parent,
            entry(
                "/fresh",
                Some("2026-09-01T00:00:00.000Z"),
                "2020-01-01T00:00:00.000Z",
            ),
            entry(
                "/mono/child-a",
                Some("2025-01-01T00:00:00.000Z"),
                "2020-01-01T00:00:00.000Z",
            ),
            entry(
                "/mono/child-b",
                Some("2025-02-01T00:00:00.000Z"),
                "2020-01-01T00:00:00.000Z",
            ),
            entry(
                "/cold",
                Some("2024-01-01T00:00:00.000Z"),
                "2020-01-01T00:00:00.000Z",
            ),
        ];
        let out = select_eager_load_roots(&entries, 2);
        let eager: Vec<&str> = out.eager.iter().map(|e| e.root.as_str()).collect();
        assert!(eager.contains(&"/fresh"));
        assert!(eager.contains(&"/mono"));
        assert!(eager.contains(&"/mono/child-a"));
        assert!(eager.contains(&"/mono/child-b"));
        assert!(!eager.contains(&"/cold"));
        assert_eq!(
            out.deferred
                .iter()
                .map(|e| e.root.as_str())
                .collect::<Vec<_>>(),
            vec!["/cold"]
        );
    }

    #[test]
    fn session_idle_resolution_matches_ts() {
        assert_eq!(resolve_session_idle_ms(None), 15 * 60 * 1000);
        assert_eq!(resolve_session_idle_ms(Some(0.0)), 15 * 60 * 1000);
        assert_eq!(resolve_session_idle_ms(Some(30.0)), 15 * 60 * 1000);
        // Clamped to 5 minutes for short TTLs.
        assert_eq!(resolve_session_idle_ms(Some(2.0)), SESSION_IDLE_MIN_MS);
        // Clamped to 1 hour for long TTLs.
        assert_eq!(resolve_session_idle_ms(Some(600.0)), SESSION_IDLE_MAX_MS);
        // Millisecond input above 10 000 is converted to minutes.
        assert_eq!(
            resolve_session_idle_ms(Some(30.0 * 60_000.0)),
            15 * 60 * 1000
        );
    }

    #[test]
    fn collect_idle_sessions_uses_inclusive_threshold_and_disables_at_zero() {
        let mut map = BTreeMap::new();
        map.insert("a".to_string(), 1_000u64);
        map.insert("b".to_string(), 2_000u64);
        assert_eq!(
            collect_idle_sessions(&map, 250_000, 0),
            Vec::<String>::new()
        );
        // Threshold is `>=`: a at exactly 250 000 - 1 000 = 249 000 is due.
        assert_eq!(collect_idle_sessions(&map, 250_000, 249_000), vec!["a"]);
        assert_eq!(collect_idle_sessions(&map, 900_000, 60_000), vec!["a", "b"]);
    }

    #[test]
    fn idle_monitor_arms_only_when_idle_and_fires_once() {
        let mut monitor = IdleMonitor::new(1_000);
        monitor.on_activity(0, true);
        assert_eq!(monitor.deadline_ms(), None);
        monitor.on_activity(100, false);
        assert_eq!(monitor.deadline_ms(), Some(1_100));
        assert!(!monitor.poll(1_099, false));
        // Busy cancels the deadline.
        monitor.on_activity(500, true);
        assert!(!monitor.poll(5_000, false));
        assert_eq!(monitor.deadline_ms(), None);
        // Re-arms from the new idle timestamp and fires once.
        monitor.on_activity(6_000, false);
        assert!(!monitor.poll(6_999, false));
        assert!(monitor.poll(7_000, false));
        assert!(!monitor.poll(7_001, false));

        let mut disabled = IdleMonitor::new(0);
        disabled.on_activity(0, false);
        assert!(!disabled.poll(999_999, false));
    }

    fn resident(root: &str, accessed: u64, busy: bool, refs: usize) -> ResidentCandidate {
        ResidentCandidate {
            root: root.to_string(),
            last_accessed_at: accessed,
            busy,
            ref_count: refs,
        }
    }

    #[test]
    fn sweep_eligibility_exempts_busy_and_pinned() {
        let residents = vec![
            resident("/busy", 0, true, 0),
            resident("/pinned", 0, false, 2),
            resident("/fresh", 900, false, 0),
            resident("/ttl", 100, false, 0),
        ];
        let now = 1_000;
        let eligibility = sweep_eligibility(&residents, now, 500, 1);
        assert_eq!(eligibility.loaded, 4);
        assert_eq!(eligibility.busy, 1);
        assert_eq!(eligibility.pinned, 1);
        // TTL selects /ttl; over cap (4 loaded, ceiling 1 → 3 over) fills LRU
        // with /ttl, /fresh => 2 evictable; /fresh is no longer fresh.
        assert_eq!(eligibility.evictable, 2);
        assert_eq!(eligibility.fresh, 0);
    }

    #[test]
    fn plan_unload_selects_ttl_then_lru_and_reports_over_cap() {
        let residents = vec![
            resident("/a", 100, false, 0),
            resident("/b", 200, false, 0),
            resident("/c", 300, false, 0),
            resident("/d", 400, false, 0),
        ];
        // TTL 300 leaves /a only; ceiling 2 → overBy 2 → LRU fills /b.
        let plan = plan_unload(&residents, 500, 300, 2);
        assert_eq!(plan.roots, vec!["/a", "/b"]);
        assert!(!plan.still_over_cap);
        assert_eq!(plan.eligibility.evictable, 2);

        // All evictable but over cap and TTL disabled: LRU-first fill.
        let plan = plan_unload(&residents, 500, 0, 2);
        assert_eq!(plan.roots, vec!["/a", "/b"]);

        // Busy/pinned remainder keeps it over cap.
        let blocked = vec![
            resident("/busy", 0, true, 0),
            resident("/pinned", 0, false, 1),
        ];
        let plan = plan_unload(&blocked, 10_000, 100, 1);
        assert!(plan.roots.is_empty());
        assert!(plan.still_over_cap);
    }

    #[test]
    fn over_cap_latch_warns_once_per_episode() {
        let mut latch = OverCapLatch::default();
        assert!(latch.record(true));
        assert!(!latch.record(true));
        assert!(!latch.record(false));
        assert!(latch.record(true));
    }

    #[test]
    fn stalled_indexing_and_latch_episode_pruning() {
        let entries = vec![
            ("/idx".to_string(), "indexing".to_string(), Some(1_000u64)),
            ("/start".to_string(), "starting".to_string(), Some(1_000u64)),
            ("/ready".to_string(), "ready".to_string(), Some(1_000u64)),
            ("/nots".to_string(), "indexing".to_string(), None),
        ];
        let stalled = stalled_indexing(
            &entries,
            1_000 + INDEXING_STALL_WARN_MS,
            INDEXING_STALL_WARN_MS,
        );
        assert_eq!(stalled.len(), 2);
        assert_eq!(stalled[0].root, "/idx");
        assert_eq!(stalled[0].stalled_ms, INDEXING_STALL_WARN_MS);

        let mut latch = StallWarnLatch::default();
        assert_eq!(latch.warn_new(&stalled).len(), 2);
        assert!(latch.warn_new(&stalled).is_empty());
        // /idx finishes → its latch is pruned; a re-stall warns again.
        let remaining = vec![stalled[1].clone()];
        assert!(latch.warn_new(&remaining).is_empty());
        let restalled = stalled_indexing(
            &entries,
            1_000 + INDEXING_STALL_WARN_MS,
            INDEXING_STALL_WARN_MS,
        );
        assert_eq!(latch.warn_new(&restalled).len(), 1);
    }

    #[test]
    fn status_sentinel_writes_reads_and_removes() {
        let tmp = trace_testkit::TempDir::new("sentinel");
        let data_dir = tmp.path().join("data");
        let root = tmp.path().join("proj");
        fs::create_dir_all(&root).unwrap();
        let root_str = root.to_string_lossy().into_owned();
        let mut sentinel = StatusSentinel::new(&root_str, &data_dir, iso8601_now(), "http");
        sentinel.record_tool_call(true);
        sentinel.record_tool_call(false);
        sentinel.set_sessions_active(2);
        sentinel.flush();
        let path = sentinel.path();
        assert!(path.exists());
        assert!(sentinel.legacy_path().exists());
        let parsed: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(parsed["schema"], 2);
        assert_eq!(parsed["transport"], "http");
        assert_eq!(parsed["tool_calls_total"], 2);
        assert_eq!(parsed["tool_calls_failed"], 1);
        assert_eq!(parsed["mcp_sessions_active"], 2);
        assert!(parsed["last_successful_tool_call_at"].is_string());
        assert_eq!(sentinel.flush_interval_ms(), SENTINEL_FLUSH_ACTIVE_MS);

        let removed = delete_status_sentinels_for_root(&root_str, &data_dir);
        assert!(removed.contains(&path));
        assert!(!path.exists());
        assert!(!sentinel.legacy_path().exists());
    }

    #[test]
    fn orphan_sentinel_sweep_keeps_live_and_fresh_and_removes_stale() {
        let tmp = trace_testkit::TempDir::new("sentinel-sweep");
        let data_dir = tmp.path().join("data");
        let live_root = tmp.path().join("live");
        fs::create_dir_all(&live_root).unwrap();
        let statuses = status_dir(&data_dir);
        fs::create_dir_all(&statuses).unwrap();

        // Live sentinel for a registered root.
        let live_hash = sentinel_hash(&live_root.to_string_lossy());
        let live_file = statuses.join(format!("trace-mcp-status-{live_hash}.json"));
        fs::write(&live_file, b"{}").unwrap();

        // Orphan sentinels with a dead hash.
        let dead = "0123456789ab";
        let dead_status = statuses.join(format!("trace-mcp-status-{dead}.json"));
        let dead_alive = statuses.join(format!("trace-mcp-alive-{dead}"));
        let dead_consulted = statuses.join(format!("trace-mcp-consulted-{dead}"));
        fs::write(&dead_status, b"{}").unwrap();
        fs::write(&dead_alive, b"1").unwrap();
        fs::create_dir_all(&dead_consulted).unwrap();
        // Unrelated user file must never be touched.
        let user_file = statuses.join("notes.txt");
        fs::write(&user_file, b"keep").unwrap();

        let entries = vec![entry(
            &live_root.to_string_lossy(),
            None,
            "2020-01-01T00:00:00.000Z",
        )];

        // Within TTL (now): orphan retained, live retained.
        let live_now = crate::time::now_ms();
        let early = sweep_orphan_status_sentinels(&data_dir, &entries, live_now, 1);
        assert_eq!(early.scanned_orphans, 3);
        assert_eq!(early.retained_live, 1);
        assert_eq!(early.retained_within_ttl, 3);
        assert!(early.removed.is_empty());
        assert!(dead_status.exists());

        // Past TTL: dead sentinels removed, live + unrelated kept.
        let later = live_now + 2 * 24 * 60 * 60 * 1000;
        let late = sweep_orphan_status_sentinels(&data_dir, &entries, later, 1);
        assert_eq!(late.removed.len(), 3);
        assert!(live_file.exists());
        assert!(user_file.exists());
        assert!(!dead_status.exists());
        assert!(!dead_alive.exists());
        assert!(!dead_consulted.exists());
    }

    #[test]
    fn reindex_queue_coalesces_order_preserving_and_batches() {
        let mut queue = ReindexQueue::new();
        queue.enqueue("a.rs", 100);
        queue.enqueue("b.rs", 200);
        queue.enqueue("a.rs", 300); // re-enqueue keeps original position
        assert_eq!(queue.len(), 2);
        let batch = queue.take_batch(1);
        assert_eq!(batch, vec![("a.rs".to_string(), 300)]);
        assert_eq!(queue.len(), 1);
        queue.enqueue("c.rs", 400);
        let rest = queue.take_batch(QUEUED_REINDEX_MAX_BATCH);
        assert_eq!(
            rest,
            vec![("b.rs".to_string(), 200), ("c.rs".to_string(), 400)]
        );
        assert!(queue.is_empty());
        queue.enqueue("x", 1);
        queue.clear();
        assert!(queue.is_empty());

        assert_eq!(next_retry_delay_ms(250), 500);
        assert_eq!(next_retry_delay_ms(1_000), 2_000);
        assert_eq!(next_retry_delay_ms(2_000), 2_000);
    }

    #[test]
    fn db_hash_extraction_handles_plain_session_and_task_forms() {
        assert_eq!(
            extract_db_hash("my-app-0123456789ab.db").as_deref(),
            Some("0123456789ab")
        );
        assert_eq!(
            extract_db_hash("my-app-0123456789ab-session-abcdef01.db").as_deref(),
            Some("0123456789ab")
        );
        assert_eq!(
            extract_db_hash("daemon-task-cache-abcdef01-0123456789ab.db").as_deref(),
            Some("0123456789ab")
        );
        assert_eq!(extract_db_hash("no-hash.db"), None);
    }
}
