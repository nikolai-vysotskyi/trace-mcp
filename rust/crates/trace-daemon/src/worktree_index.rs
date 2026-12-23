// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Branch index for linked git worktrees (port of TS `src/daemon/worktree-index.ts`).
//!
//! Per live linked worktree: copy the canonical SQLite DB with the online
//! backup API, re-index the worktree delta into the copy with an ordinary
//! incremental `index_paths` rooted at the worktree, and answer tool calls from
//! the copy. Copies are reused after an idle unload, rebuilt when the canonical
//! index moves to a new HEAD, garbage-collected once the worktree is gone and
//! dropped by the `WorktreeRemove` hook.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::backup::Backup;
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use trace_index::{index_paths, IndexOptions};
use trace_mcp::Server;

use crate::time::{iso8601_from_ms, now_ms};

pub use crate::worktree_delta::*;

// ─── Settings ──────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorktreeIndexSettings {
    pub enabled: bool,
    /// How long a session's first calls wait for a copy being built.
    pub initial_wait_ms: u64,
    /// How long a call waits for the delta re-check.
    pub sync_wait_ms: u64,
    /// Unload a copy unused for this long (0 disables).
    pub idle_unload_ms: u64,
    /// Copies held open at once.
    pub max_loaded: usize,
    /// Copies kept on disk.
    pub max_snapshots: usize,
    /// Total bytes of copies kept on disk. 0: unlimited.
    pub max_disk_bytes: u64,
    /// A worktree whose delta is larger than this gets no copy.
    pub max_delta_files: usize,
}

impl Default for WorktreeIndexSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            initial_wait_ms: 3_000,
            sync_wait_ms: 1_000,
            idle_unload_ms: 30 * 60_000,
            max_loaded: 3,
            max_snapshots: 8,
            max_disk_bytes: 8_192 * 1024 * 1024,
            max_delta_files: 2_000,
        }
    }
}

pub fn default_worktree_index_settings() -> WorktreeIndexSettings {
    WorktreeIndexSettings::default()
}

fn int_in_range(value: Option<&Value>, min: i64, max: i64) -> Option<i64> {
    let n = value?.as_i64()?;
    (min..=max).contains(&n).then_some(n)
}

fn number_in_range(value: Option<&Value>, min: f64, max: f64) -> Option<f64> {
    let n = value?.as_f64()?;
    (n >= min && n <= max).then_some(n)
}

/// Parse the `worktree_index` section of the global config, per-key fallback
/// on invalid values (mirrors TS `resolveWorktreeIndexSettings`). The
/// `TRACE_MCP_WORKTREE_INDEX` env switch forces the feature on/off.
pub fn resolve_worktree_index_settings(
    raw: Option<&Value>,
    env: Option<&str>,
) -> WorktreeIndexSettings {
    let mut s = WorktreeIndexSettings::default();
    if let Some(Value::Object(obj)) = raw {
        if let Some(v) = obj.get("enabled").and_then(Value::as_bool) {
            s.enabled = v;
        }
        if let Some(n) = int_in_range(obj.get("initial_wait_ms"), 0, 60_000) {
            s.initial_wait_ms = n as u64;
        }
        if let Some(n) = int_in_range(obj.get("sync_wait_ms"), 0, 60_000) {
            s.sync_wait_ms = n as u64;
        }
        if let Some(n) = number_in_range(obj.get("idle_unload_minutes"), 0.0, 1_440.0) {
            s.idle_unload_ms = (n * 60_000.0).round() as u64;
        }
        if let Some(n) = int_in_range(obj.get("max_loaded"), 1, 64) {
            s.max_loaded = n as usize;
        }
        if let Some(n) = int_in_range(obj.get("max_snapshots"), 1, 256) {
            s.max_snapshots = n as usize;
        }
        if let Some(n) = int_in_range(obj.get("max_disk_mb"), 0, 1_048_576) {
            s.max_disk_bytes = (n as u64) * 1024 * 1024;
        }
        if let Some(n) = int_in_range(obj.get("max_delta_files"), 1, 1_000_000) {
            s.max_delta_files = n as usize;
        }
    }
    if let Some(env_switch) = env.map(|e| e.trim().to_ascii_lowercase()) {
        if matches!(env_switch.as_str(), "0" | "off" | "false") {
            s.enabled = false;
        } else if matches!(env_switch.as_str(), "1" | "on" | "true") {
            s.enabled = true;
        }
    }
    s
}

// ─── Snapshot metadata ─────────────────────────────────────────────

const META_SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotMeta {
    pub schema: u32,
    pub worktree_root: String,
    pub canonical_root: String,
    pub canonical_head: String,
    pub version: String,
    pub created_at: u64,
    pub last_used_at: u64,
    pub applied: Vec<String>,
}

fn realpath_or(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    })
}

fn remove_db_files(db_path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut p = db_path.as_os_str().to_os_string();
        p.push(suffix);
        let _ = fs::remove_file(PathBuf::from(p));
    }
}

fn file_bytes(db_path: &Path) -> u64 {
    let mut total = 0u64;
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut p = db_path.as_os_str().to_os_string();
        p.push(suffix);
        if let Ok(meta) = fs::metadata(PathBuf::from(p)) {
            total += meta.len();
        }
    }
    total
}

fn read_meta(meta_path: &Path) -> Option<SnapshotMeta> {
    let raw = fs::read_to_string(meta_path).ok()?;
    let meta: SnapshotMeta = serde_json::from_str(&raw).ok()?;
    if meta.schema != META_SCHEMA
        || meta.worktree_root.is_empty()
        || meta.canonical_root.is_empty()
        || meta.canonical_head.is_empty()
    {
        return None;
    }
    Some(meta)
}

fn write_meta(meta_path: &Path, meta: &SnapshotMeta) -> std::io::Result<()> {
    let tmp = meta_path.with_extension(format!(
        "{}.tmp",
        meta_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("json")
    ));
    let data = serde_json::to_vec(meta).map_err(std::io::Error::other)?;
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        use std::io::Write;
        let mut file = opts.open(&tmp)?;
        file.write_all(&data)?;
    }
    fs::rename(&tmp, meta_path)
}

#[derive(Debug, Clone)]
struct SnapshotFile {
    db_path: PathBuf,
    meta_path: PathBuf,
    meta: SnapshotMeta,
}

fn read_indexed_head_conn(conn: &Connection) -> Option<String> {
    conn.query_row(
        "SELECT value FROM repo_metadata WHERE key = 'index_head_sha'",
        [],
        |row| row.get::<_, String>(0),
    )
    .ok()
    .filter(|s| !s.is_empty())
}

fn read_indexed_head(db_path: &Path) -> Option<String> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    read_indexed_head_conn(&conn)
}

fn stat_signature(abs: &Path) -> String {
    match fs::metadata(abs) {
        Ok(meta) if meta.is_file() => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            format!("{}:{}", mtime, meta.len())
        }
        _ => "absent".to_string(),
    }
}

fn snapshot_prefix(worktree_root: &str) -> String {
    format!(
        "{}-{}-",
        trace_core::project_name(worktree_root),
        trace_core::project_hash(worktree_root)
    )
}

// ─── One branch index copy ─────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexState {
    Opening,
    Ready,
    Retiring,
    Closed,
}

impl IndexState {
    fn as_str(&self) -> &'static str {
        match self {
            IndexState::Opening => "opening",
            IndexState::Ready => "ready",
            IndexState::Retiring => "retiring",
            IndexState::Closed => "closed",
        }
    }
}

struct BranchIndex {
    worktree_root: String,
    canonical_root: String,
    canonical_head: String,
    db_path: PathBuf,
    meta_path: PathBuf,
    meta: SnapshotMeta,
    state: IndexState,
    last_used_at: u64,
    built_at: u64,
    last_delta: Option<WorktreeDelta>,
    /// Path → stat signature of what the copy last indexed from the worktree.
    applied: HashMap<String, String>,
    pending_paths: HashSet<String>,
    queued_paths: HashMap<String, usize>,
    coarse_pending: HashSet<String>,
    unplanned: usize,
    unverified: bool,
    planned_delta: Option<WorktreeDelta>,
    planned_at: u64,
    meta_dirty: bool,
    server: Option<Server>,
}

impl BranchIndex {
    fn new(file: SnapshotFile, now: u64) -> Self {
        let mut applied = HashMap::new();
        // A reused copy: re-check everything it ever re-indexed.
        for p in &file.meta.applied {
            applied.insert(p.clone(), "unknown".to_string());
        }
        Self {
            worktree_root: file.meta.worktree_root.clone(),
            canonical_root: file.meta.canonical_root.clone(),
            canonical_head: file.meta.canonical_head.clone(),
            db_path: file.db_path,
            meta_path: file.meta_path,
            meta: file.meta,
            state: IndexState::Opening,
            last_used_at: now,
            built_at: 0,
            last_delta: None,
            applied,
            pending_paths: HashSet::new(),
            queued_paths: HashMap::new(),
            coarse_pending: HashSet::new(),
            unplanned: 0,
            unverified: false,
            planned_delta: None,
            planned_at: 0,
            meta_dirty: false,
            server: None,
        }
    }

    fn pending_delta(&self) -> Option<WorktreeDelta> {
        if self.pending_paths.is_empty()
            && self.queued_paths.is_empty()
            && self.coarse_pending.is_empty()
            && !self.unverified
        {
            return None;
        }
        let mut paths: HashSet<String> = self.pending_paths.clone();
        paths.extend(self.queued_paths.keys().cloned());
        paths.extend(self.coarse_pending.iter().cloned());
        if self.unverified {
            if let Some(delta) = &self.last_delta {
                paths.extend(worktree_delta_paths(delta));
            }
            paths.extend(self.applied.keys().cloned());
        }
        if paths.is_empty() {
            return None;
        }
        let mut modified: Vec<String> = paths.into_iter().collect();
        modified.sort();
        Some(WorktreeDelta {
            worktree_root: self.worktree_root.clone(),
            canonical_root: self.canonical_root.clone(),
            worktree_head: self
                .last_delta
                .as_ref()
                .map(|d| d.worktree_head.clone())
                .unwrap_or_default(),
            canonical_head: self.canonical_head.clone(),
            modified,
            deleted: Vec::new(),
            untracked: Vec::new(),
            computed_at: self.last_delta.as_ref().map(|d| d.computed_at).unwrap_or(0),
        })
    }

    fn pending_files(&self) -> Vec<String> {
        self.pending_delta()
            .map(|d| d.modified.into_iter().take(50).collect())
            .unwrap_or_default()
    }

    fn info(&self) -> BranchIndexInfo {
        BranchIndexInfo {
            state: self.state.as_str(),
            canonical_head_at_copy: Some(self.canonical_head.clone()),
            built_at: (self.built_at > 0).then(|| iso8601_from_ms(self.built_at)),
            pending: self.pending_files(),
            reindexed_files: self.applied.len(),
            last_error: None,
        }
    }

    fn flush_meta(&mut self, now: u64) {
        if !self.meta_dirty && now.saturating_sub(self.meta.last_used_at) < 5 * 60_000 {
            return;
        }
        let mut applied: Vec<String> = self.applied.keys().cloned().collect();
        applied.sort();
        self.meta.last_used_at = self.last_used_at;
        self.meta.applied = applied;
        if write_meta(&self.meta_path, &self.meta).is_ok() {
            self.meta_dirty = false;
        }
    }

    #[allow(clippy::type_complexity)]
    fn plan(
        &self,
        delta: &WorktreeDelta,
    ) -> (Vec<String>, Vec<String>, Vec<(String, String)>, usize) {
        let in_delta: HashSet<&str> = delta
            .modified
            .iter()
            .chain(delta.deleted.iter())
            .chain(delta.untracked.iter())
            .map(String::as_str)
            .collect();
        let mut candidates: Vec<String> = in_delta.iter().map(|s| (*s).to_string()).collect();
        for rel in self.applied.keys() {
            if !in_delta.contains(rel.as_str()) {
                candidates.push(rel.clone());
            }
        }
        let mut index = Vec::new();
        let mut remove = Vec::new();
        let mut signatures = Vec::new();
        let mut reverted = 0usize;
        for rel in candidates {
            let sig = stat_signature(&Path::new(&self.worktree_root).join(&rel));
            if self.applied.get(&rel).map(String::as_str) == Some(sig.as_str()) {
                continue;
            }
            if sig == "absent" {
                remove.push(rel.clone());
            } else {
                index.push(rel.clone());
            }
            if !in_delta.contains(rel.as_str()) {
                reverted += 1;
            }
            signatures.push((rel, sig));
        }
        (index, remove, signatures, reverted)
    }

    fn apply_plan(
        &mut self,
        index: &[String],
        remove: &[String],
        signatures: &[(String, String)],
    ) -> Result<(), String> {
        if index.is_empty() && remove.is_empty() {
            for (rel, sig) in signatures {
                self.applied.insert(rel.clone(), sig.clone());
            }
            return Ok(());
        }
        let files: Vec<String> = index.iter().chain(remove.iter()).cloned().collect();
        for p in &files {
            self.pending_paths.insert(p.clone());
        }
        let options = IndexOptions::new(&self.worktree_root, &self.db_path);
        let result = index_paths(&options, &files)
            .map(|_| ())
            .map_err(|e| e.to_string());
        match result {
            Ok(()) => {
                for (rel, sig) in signatures {
                    self.applied.insert(rel.clone(), sig.clone());
                }
                for p in &files {
                    self.pending_paths.remove(p);
                }
                self.meta_dirty = true;
                Ok(())
            }
            Err(err) => {
                for p in &files {
                    if !self.applied.contains_key(p) {
                        self.applied.insert(p.clone(), "unknown".to_string());
                    }
                }
                Err(err)
            }
        }
    }

    fn sync(&mut self, delta: &WorktreeDelta, now: u64) -> Result<usize, String> {
        self.unplanned += 1;
        for p in worktree_delta_paths(delta) {
            self.coarse_pending.insert(p);
        }
        for p in self.applied.keys() {
            self.coarse_pending.insert(p.clone());
        }
        let same = self.planned_delta.as_ref() == Some(delta);
        if same && now.saturating_sub(self.planned_at) < 2_000 {
            self.unplanned = self.unplanned.saturating_sub(1);
            if self.unplanned == 0 {
                self.coarse_pending.clear();
            }
            return Ok(0);
        }
        self.last_delta = Some(delta.clone());
        let (index, remove, signatures, reverted) = self.plan(delta);
        let result = self.apply_plan(&index, &remove, &signatures);
        match result {
            Ok(()) => {
                self.unverified = false;
                self.unplanned = self.unplanned.saturating_sub(1);
                if self.unplanned == 0 {
                    self.coarse_pending.clear();
                }
                self.planned_delta = Some(delta.clone());
                self.planned_at = now;
                self.meta_dirty = true;
                self.flush_meta(now);
                Ok(reverted)
            }
            Err(err) => {
                self.unplanned = self.unplanned.saturating_sub(1);
                if self.unplanned == 0 {
                    self.coarse_pending.clear();
                }
                Err(err)
            }
        }
    }

    fn reindex_paths(&mut self, rel_paths: &[String]) -> Result<(), String> {
        for rel in rel_paths {
            *self.queued_paths.entry(rel.clone()).or_insert(0) += 1;
        }
        if self.state != IndexState::Ready {
            for rel in rel_paths {
                if let Some(count) = self.queued_paths.get_mut(rel) {
                    if *count <= 1 {
                        self.queued_paths.remove(rel);
                    } else {
                        *count -= 1;
                    }
                }
            }
            return Ok(());
        }
        let mut index = Vec::new();
        let mut remove = Vec::new();
        let mut signatures = Vec::new();
        for rel in rel_paths {
            let sig = stat_signature(&Path::new(&self.worktree_root).join(rel));
            if sig == "absent" {
                remove.push(rel.clone());
            } else {
                index.push(rel.clone());
            }
            signatures.push((rel.clone(), sig));
        }
        let result = self.apply_plan(&index, &remove, &signatures);
        for rel in rel_paths {
            if let Some(count) = self.queued_paths.get_mut(rel) {
                if *count <= 1 {
                    self.queued_paths.remove(rel);
                } else {
                    *count -= 1;
                }
            }
        }
        match result {
            Ok(()) => {
                self.unverified = false;
                self.flush_meta(now_ms());
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    fn close(&mut self, now: u64) {
        if self.state == IndexState::Closed {
            return;
        }
        self.state = IndexState::Closed;
        self.flush_meta(now);
        self.server = None;
    }
}

// ─── Manager ───────────────────────────────────────────────────────

const BUILD_RETRY_MS: u64 = 60_000;
const BUILD_REFUSED_RETRY_MS: u64 = 10 * 60_000;
const SLOT_RETRY_MS: u64 = 30_000;
const LIVE_MS: u64 = 60_000;
const STALE_TMP_MS: u64 = 60 * 60_000;

struct Entry {
    link: WorktreeLink,
    current: Option<BranchIndex>,
    slot_reserved: bool,
    retry_at: u64,
    last_error: Option<String>,
}

struct Inner {
    entries: HashMap<String, Entry>,
    retiring: HashMap<String, String>,
    dropping: HashMap<String, usize>,
}

#[derive(Debug, Clone)]
pub struct WorktreeIndexStats {
    pub loaded: usize,
    pub retiring: usize,
    pub building: usize,
    pub on_disk: usize,
    pub disk_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReindexResult {
    NotOurs,
    Bad {
        status: u16,
        error: String,
    },
    Ok {
        rel_path: String,
        skipped_churn: bool,
        no_copy: Option<String>,
    },
}

#[allow(clippy::large_enum_variant)]
pub enum BranchCallResult {
    /// No ready copy (or feature off/dropping): answer from canonical.
    NotReady,
    /// Tool is not registered on the copy.
    UnknownTool,
    /// Copy answered (Ok payload or error from the tool itself).
    Served {
        result: Result<Value, String>,
        pending_after: Option<Box<WorktreeDelta>>,
        delta: Option<Box<WorktreeDelta>>,
        info: BranchIndexInfo,
    },
}

pub struct WorktreeIndexManager {
    settings: WorktreeIndexSettings,
    dir: PathBuf,
    version: String,
    inner: Mutex<Inner>,
}

impl WorktreeIndexManager {
    pub fn new(settings: WorktreeIndexSettings, dir: PathBuf, version: impl Into<String>) -> Self {
        Self {
            settings,
            dir,
            version: version.into(),
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                retiring: HashMap::new(),
                dropping: HashMap::new(),
            }),
        }
    }

    pub fn settings(&self) -> &WorktreeIndexSettings {
        &self.settings
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn snapshot_prefix(&self, worktree_root: &str) -> String {
        snapshot_prefix(worktree_root)
    }

    /// Validate a session's `?worktree=` hint / root and return its link.
    /// Starts no work; the copy is built on first use.
    pub fn route_for(
        &self,
        canonical_root: &str,
        worktree_hint: Option<&str>,
    ) -> Option<WorktreeLink> {
        if !self.settings.enabled {
            return None;
        }
        let link = resolve_worktree_link(canonical_root, worktree_hint)?;
        let mut inner = self.lock();
        if inner.dropping.contains_key(&link.worktree_root) {
            return None;
        }
        let entry = inner
            .entries
            .entry(link.worktree_root.clone())
            .or_insert_with(|| Entry {
                link: link.clone(),
                current: None,
                slot_reserved: false,
                retry_at: 0,
                last_error: None,
            });
        if entry.link.canonical_root != link.canonical_root {
            *entry = Entry {
                link: link.clone(),
                current: None,
                slot_reserved: false,
                retry_at: 0,
                last_error: None,
            };
        }
        Some(link)
    }

    fn list_snapshots(&self) -> Vec<SnapshotFile> {
        let Ok(read_dir) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in read_dir.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.ends_with(".json") || name.ends_with(".tmp") {
                continue;
            }
            let meta_path = entry.path();
            let Some(meta) = read_meta(&meta_path) else {
                continue;
            };
            let db_path = PathBuf::from(
                meta_path
                    .to_string_lossy()
                    .trim_end_matches(".json")
                    .to_string()
                    + ".db",
            );
            out.push(SnapshotFile {
                db_path,
                meta_path,
                meta,
            });
        }
        out
    }

    fn loaded_paths(inner: &Inner) -> HashSet<PathBuf> {
        let mut out = HashSet::new();
        for entry in inner.entries.values() {
            if let Some(idx) = &entry.current {
                if idx.state != IndexState::Closed {
                    out.insert(idx.db_path.clone());
                }
            }
        }
        for p in inner.retiring.keys() {
            out.insert(PathBuf::from(p));
        }
        out
    }

    fn delete_file(&self, db_path: &Path, meta_path: &Path) {
        remove_db_files(db_path);
        let _ = fs::remove_file(meta_path);
    }

    fn find_reusable(
        &self,
        inner: &mut Inner,
        link: &WorktreeLink,
        canonical_head: &str,
    ) -> Option<SnapshotFile> {
        let loaded = Self::loaded_paths(inner);
        let mut mine: Vec<SnapshotFile> = self
            .list_snapshots()
            .into_iter()
            .filter(|f| f.meta.worktree_root == link.worktree_root)
            .collect();
        mine.sort_by_key(|a| std::cmp::Reverse(a.meta.created_at));
        let mut pick = None;
        for f in mine {
            let usable = pick.is_none()
                && f.meta.canonical_root == link.canonical_root
                && f.meta.canonical_head == canonical_head
                && f.meta.version == self.version
                && f.db_path.is_file()
                && !loaded.contains(&f.db_path);
            if usable {
                pick = Some(f);
            } else if !loaded.contains(&f.db_path) {
                self.delete_file(&f.db_path, &f.meta_path);
            }
        }
        pick
    }

    fn make_room_for_load(&self, inner: &mut Inner, except_root: &str, now: u64) -> bool {
        loop {
            let mut used = 0usize;
            for (root, entry) in inner.entries.iter() {
                if root == except_root {
                    continue;
                }
                if entry.current.is_some() || entry.slot_reserved {
                    used += 1;
                }
            }
            used += inner.retiring.len();
            if used < self.settings.max_loaded {
                if let Some(entry) = inner.entries.get_mut(except_root) {
                    entry.slot_reserved = true;
                }
                return true;
            }
            let victim = inner
                .entries
                .iter()
                .filter(|(root, e)| {
                    root.as_str() != except_root
                        && !e.slot_reserved
                        && e.current
                            .as_ref()
                            .is_some_and(|i| i.state == IndexState::Ready)
                        && now.saturating_sub(
                            e.current.as_ref().map(|i| i.last_used_at).unwrap_or(now),
                        ) >= LIVE_MS
                })
                .min_by_key(|(_, e)| e.current.as_ref().map(|i| i.last_used_at).unwrap_or(0))
                .map(|(root, _)| root.clone());
            let Some(victim) = victim else {
                return false;
            };
            if let Some(mut entry) = inner.entries.remove(&victim) {
                if let Some(mut index) = entry.current.take() {
                    index.close(now);
                }
            }
        }
    }

    fn make_room_on_disk(&self, inner: &Inner, incoming_bytes: u64) -> bool {
        let loaded = Self::loaded_paths(inner);
        let mut files: Vec<(SnapshotFile, u64)> = self
            .list_snapshots()
            .into_iter()
            .map(|f| {
                let bytes = file_bytes(&f.db_path);
                (f, bytes)
            })
            .collect();
        files.sort_by_key(|(f, _)| f.meta.last_used_at);
        let mut count = files.len();
        let mut bytes: u64 = files.iter().map(|(_, b)| *b).sum();
        let fits = |count: usize, bytes: u64| {
            count < self.settings.max_snapshots
                && (self.settings.max_disk_bytes == 0
                    || bytes.saturating_add(incoming_bytes) <= self.settings.max_disk_bytes)
        };
        for (f, b) in &files {
            if fits(count, bytes) {
                break;
            }
            if loaded.contains(&f.db_path) {
                continue;
            }
            self.delete_file(&f.db_path, &f.meta_path);
            count -= 1;
            bytes = bytes.saturating_sub(*b);
        }
        fits(count, bytes)
    }

    fn copy_canonical(
        &self,
        link: &WorktreeLink,
        canonical_db: &Path,
        git_head: &str,
        now: u64,
    ) -> Result<SnapshotFile, String> {
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }
        let stamp = format!("{:x}", now);
        let tmp = self.dir.join(format!(
            "{}{}.db.tmp",
            self.snapshot_prefix(&link.worktree_root),
            stamp
        ));
        remove_db_files(&tmp);
        let copy_result = (|| -> Result<(), String> {
            let src = Connection::open_with_flags(
                canonical_db,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|e| e.to_string())?;
            let mut dst = Connection::open(&tmp).map_err(|e| e.to_string())?;
            {
                let backup = Backup::new(&src, &mut dst).map_err(|e| e.to_string())?;
                backup
                    .run_to_completion(1024, Duration::from_millis(0), None)
                    .map_err(|e| e.to_string())?;
            }
            drop(dst);
            drop(src);
            Ok(())
        })();
        if let Err(err) = copy_result {
            remove_db_files(&tmp);
            return Err(err);
        }
        let canonical_head = read_indexed_head(&tmp)
            .unwrap_or_else(|| git_head.to_string())
            .trim()
            .to_string();
        let prefix_head: String = canonical_head.chars().take(12).collect();
        let db_path = self.dir.join(format!(
            "{}{}-{}.db",
            self.snapshot_prefix(&link.worktree_root),
            prefix_head,
            stamp
        ));
        for suffix in ["-wal", "-shm"] {
            let mut from = tmp.as_os_str().to_os_string();
            from.push(suffix);
            let from = PathBuf::from(from);
            if from.exists() {
                let mut to = db_path.as_os_str().to_os_string();
                to.push(suffix);
                let _ = fs::rename(&from, PathBuf::from(to));
            }
        }
        if let Err(err) = fs::rename(&tmp, &db_path) {
            remove_db_files(&tmp);
            return Err(err.to_string());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600));
        }
        let meta_path = PathBuf::from(
            db_path
                .to_string_lossy()
                .trim_end_matches(".db")
                .to_string()
                + ".json",
        );
        let meta = SnapshotMeta {
            schema: META_SCHEMA,
            worktree_root: link.worktree_root.clone(),
            canonical_root: link.canonical_root.clone(),
            canonical_head,
            version: self.version.clone(),
            created_at: now,
            last_used_at: now,
            applied: Vec::new(),
        };
        write_meta(&meta_path, &meta).map_err(|e| e.to_string())?;
        Ok(SnapshotFile {
            db_path,
            meta_path,
            meta,
        })
    }

    fn refuse(
        &self,
        inner: &mut Inner,
        link: &WorktreeLink,
        reason: &str,
        retry_ms: u64,
        now: u64,
    ) {
        if let Some(entry) = inner.entries.get_mut(&link.worktree_root) {
            entry.last_error = Some(reason.to_string());
            entry.retry_at = now.saturating_add(retry_ms);
            entry.slot_reserved = false;
        }
    }

    /// Build (copy + initial sync) a fresh or reused copy for `link`.
    fn build_locked(
        &self,
        inner: &mut Inner,
        link: &WorktreeLink,
        canonical_db: &Path,
        delta: &WorktreeDelta,
        now: u64,
        replace: bool,
    ) -> Result<(), String> {
        if !self.make_room_for_load(inner, &link.worktree_root, now) {
            self.refuse(inner, link, "max_loaded", SLOT_RETRY_MS, now);
            return Err("max_loaded".into());
        }
        let delta_files = worktree_delta_size(delta);
        if delta_files > self.settings.max_delta_files {
            self.refuse(inner, link, "delta_too_large", BUILD_REFUSED_RETRY_MS, now);
            return Err("delta_too_large".into());
        }
        let canonical_head =
            read_indexed_head(canonical_db).unwrap_or_else(|| delta.canonical_head.clone());
        let mut file = self.find_reusable(inner, link, &canonical_head);
        let mut reused = file.is_some();
        fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let mut built: Option<BranchIndex> = None;
        let mut attempts = 0;
        while attempts < 2 {
            attempts += 1;
            let snapshot = match file.take() {
                Some(f) => f,
                None => {
                    reused = false;
                    let estimate = file_bytes(canonical_db);
                    if !self.make_room_on_disk(inner, estimate) {
                        self.refuse(inner, link, "disk_limit", BUILD_REFUSED_RETRY_MS, now);
                        return Err("disk_limit".into());
                    }
                    match self.copy_canonical(link, canonical_db, &delta.canonical_head, now) {
                        Ok(f) => f,
                        Err(err) => {
                            self.refuse(inner, link, &err, BUILD_RETRY_MS, now);
                            return Err(err);
                        }
                    }
                }
            };
            let db_path = snapshot.db_path.clone();
            let meta_path = snapshot.meta_path.clone();
            let mut index = BranchIndex::new(snapshot, now);
            let open = (|| -> Result<(), String> {
                let server =
                    Server::new(&link.worktree_root, &index.db_path).map_err(|e| e.to_string())?;
                index.server = Some(server);
                index.sync(delta, now)?;
                Ok(())
            })();
            match open {
                Ok(()) => {
                    built = Some(index);
                    break;
                }
                Err(err) => {
                    index.close(now);
                    self.delete_file(&db_path, &meta_path);
                    if !reused {
                        self.refuse(inner, link, &err, BUILD_RETRY_MS, now);
                        return Err(err);
                    }
                    // Retry once with a fresh copy.
                    file = None;
                }
            }
        }
        let Some(mut index) = built else {
            self.refuse(inner, link, "build failed", BUILD_RETRY_MS, now);
            return Err("build failed".into());
        };
        index.state = IndexState::Ready;
        index.built_at = now;
        index.last_used_at = now;
        index.flush_meta(now);
        let entry = inner
            .entries
            .entry(link.worktree_root.clone())
            .or_insert_with(|| Entry {
                link: link.clone(),
                current: None,
                slot_reserved: false,
                retry_at: 0,
                last_error: None,
            });
        let previous = entry.current.replace(index);
        entry.last_error = None;
        entry.retry_at = 0;
        entry.slot_reserved = false;
        if let Some(mut old) = previous {
            let old_db = old.db_path.clone();
            let old_meta = old.meta_path.clone();
            let new_db = entry.current.as_ref().map(|i| i.db_path.clone());
            old.close(now);
            if new_db.as_deref() != Some(old_db.as_path()) {
                self.delete_file(&old_db, &old_meta);
            }
        }
        let _ = replace;
        Ok(())
    }

    /// Ensure a ready copy for `link` and bring it in line with the current
    /// delta. Returns the last delta on success, None when no copy could be
    /// produced.
    pub fn ensure_ready(&self, link: &WorktreeLink, canonical_db: &Path) -> Option<WorktreeDelta> {
        if !self.settings.enabled || !canonical_db.is_file() {
            return None;
        }
        let now = now_ms();
        let mut inner = self.lock();
        if inner.dropping.contains_key(&link.worktree_root) {
            return None;
        }
        let need_build = !matches!(
            inner.entries.get(&link.worktree_root),
            Some(entry)
                if entry
                    .current
                    .as_ref()
                    .is_some_and(|i| i.state == IndexState::Ready)
        );
        if need_build {
            if let Some(entry) = inner.entries.get(&link.worktree_root) {
                if now < entry.retry_at {
                    return None;
                }
            }
            let delta = worktree_delta(link)?;
            if delta.worktree_root != link.worktree_root
                || delta.canonical_root != link.canonical_root
            {
                return None;
            }
            self.build_locked(&mut inner, link, canonical_db, &delta, now, false)
                .ok()?;
            return Some(delta);
        }
        // Ready: re-check delta and canonical HEAD.
        let delta = match worktree_delta(link) {
            Some(d) => d,
            None => {
                if let Some(entry) = inner.entries.get_mut(&link.worktree_root) {
                    if let Some(index) = entry.current.as_mut() {
                        index.unverified = true;
                        index.last_used_at = now;
                        return index.last_delta.clone();
                    }
                }
                return None;
            }
        };
        let canonical_head =
            read_indexed_head(canonical_db).unwrap_or_else(|| delta.canonical_head.clone());
        let current_head = inner
            .entries
            .get(&link.worktree_root)
            .and_then(|e| e.current.as_ref())
            .map(|i| i.canonical_head.clone())
            .unwrap_or_default();
        if canonical_head != current_head {
            // Keep serving the old copy if the rebuild is refused; sync it
            // with the delta meanwhile so edits after the move are not lost.
            let _ = self.build_locked(&mut inner, link, canonical_db, &delta, now, true);
        }
        let entry = inner.entries.get_mut(&link.worktree_root)?;
        let index = entry.current.as_mut()?;
        if index.state != IndexState::Ready {
            return None;
        }
        index.last_used_at = now;
        let reverted = index.sync(&delta, now);
        if let Ok(count) = reverted {
            if count > 200 && count > worktree_delta_size(&delta) {
                let _ = self.build_locked(&mut inner, link, canonical_db, &delta, now, true);
            }
        }
        inner
            .entries
            .get(&link.worktree_root)
            .and_then(|e| e.current.as_ref())
            .map(|i| i.last_delta.clone().unwrap_or_else(|| delta.clone()))
    }

    /// Run a tool against the ready branch copy.
    pub fn run_tool(
        &self,
        link: &WorktreeLink,
        canonical_db: &Path,
        tool: &str,
        args: &Value,
    ) -> BranchCallResult {
        if self.ensure_ready(link, canonical_db).is_none() {
            return BranchCallResult::NotReady;
        }
        let mut inner = self.lock();
        let Some(entry) = inner.entries.get_mut(&link.worktree_root) else {
            return BranchCallResult::NotReady;
        };
        let Some(index) = entry.current.as_mut() else {
            return BranchCallResult::NotReady;
        };
        if index.state != IndexState::Ready {
            return BranchCallResult::NotReady;
        }
        let Some(server) = index.server.as_ref() else {
            return BranchCallResult::NotReady;
        };
        if server.registry().get(tool).is_none() {
            return BranchCallResult::UnknownTool;
        }
        index.last_used_at = now_ms();
        let result = server
            .call_tool(tool, args.clone())
            .map_err(|e| e.to_string());
        let pending_after = index.pending_delta();
        let delta = index.last_delta.clone();
        let info = BranchIndexInfo {
            state: "ready",
            canonical_head_at_copy: Some(index.canonical_head.clone()),
            built_at: (index.built_at > 0).then(|| iso8601_from_ms(index.built_at)),
            pending: index.pending_files(),
            reindexed_files: index.applied.len(),
            last_error: None,
        };
        BranchCallResult::Served {
            result,
            pending_after: pending_after.map(Box::new),
            delta: delta.map(Box::new),
            info,
        }
    }

    pub fn pending_delta(&self, link: &WorktreeLink) -> Option<WorktreeDelta> {
        let guard = self.lock();
        guard
            .entries
            .get(&link.worktree_root)
            .and_then(|e| e.current.as_ref())
            .and_then(|i| i.pending_delta())
    }

    pub fn last_delta(&self, link: &WorktreeLink) -> Option<WorktreeDelta> {
        let guard = self.lock();
        guard
            .entries
            .get(&link.worktree_root)
            .and_then(|e| e.current.as_ref())
            .and_then(|i| i.last_delta.clone())
    }

    fn branch_info(entry: Option<&Entry>, index: Option<&BranchIndex>) -> BranchIndexInfo {
        match index {
            Some(idx) => {
                let mut info = idx.info();
                if let Some(e) = entry {
                    if e.last_error.is_some() && idx.state != IndexState::Ready {
                        info.last_error = e.last_error.clone();
                    }
                }
                info
            }
            None => BranchIndexInfo {
                state: "none",
                canonical_head_at_copy: None,
                built_at: None,
                pending: Vec::new(),
                reindexed_files: 0,
                last_error: entry.and_then(|e| e.last_error.clone()),
            },
        }
    }

    /// The branch index of `link` as GET /api/projects/worktree reports it.
    pub fn describe(&self, link: &WorktreeLink) -> Option<BranchIndexInfo> {
        let guard = self.lock();
        let entry = guard.entries.get(&link.worktree_root)?;
        Some(Self::branch_info(Some(entry), entry.current.as_ref()))
    }

    /// `POST /api/projects/reindex-file` for a path in a linked worktree.
    pub fn reindex_file(
        &self,
        project: &str,
        raw_path: &str,
        canonical_db: &Path,
    ) -> ReindexResult {
        if !self.settings.enabled || !canonical_db.is_file() {
            return ReindexResult::NotOurs;
        }
        let Some(found) = find_linked_worktree(Path::new(project)) else {
            return ReindexResult::NotOurs;
        };
        let wt_root = realpath_or(Path::new(&found.worktree_root));
        let project_dir = realpath_or(Path::new(project));
        let raw = Path::new(raw_path);
        let abs = if raw.is_absolute() {
            trace_core::normalize_abs(raw)
        } else {
            trace_core::normalize_abs(&project_dir.join(raw))
        };
        let rel = abs
            .strip_prefix(&wt_root)
            .map(|p| p.to_path_buf())
            .or_else(|_| {
                fs::canonicalize(&abs)
                    .ok()
                    .and_then(|real| real.strip_prefix(&wt_root).ok().map(|p| p.to_path_buf()))
                    .ok_or(())
            });
        let Ok(rel) = rel else {
            return ReindexResult::Bad {
                status: 400,
                error: "path is outside project root".into(),
            };
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if rel_str.is_empty() {
            return ReindexResult::Bad {
                status: 400,
                error: "path is required".into(),
            };
        }
        let link = WorktreeLink {
            worktree_root: found.worktree_root.clone(),
            canonical_root: found.main_root.clone(),
        };
        let now = now_ms();
        let mut inner = self.lock();
        let dropping = inner.dropping.contains_key(&link.worktree_root);
        let entry = inner.entries.get_mut(&link.worktree_root);
        let Some(entry) = entry else {
            invalidate_worktree_delta(&link);
            return ReindexResult::Ok {
                rel_path: rel_str,
                skipped_churn: false,
                no_copy: Some("canonical_not_ready".into()),
            };
        };
        let ready = entry
            .current
            .as_ref()
            .is_some_and(|i| i.state == IndexState::Ready);
        if !ready {
            invalidate_worktree_delta(&link);
            let reason = if dropping {
                "dropping".to_string()
            } else if let Some(err) = entry.last_error.clone() {
                if now < entry.retry_at {
                    err
                } else {
                    "canonical_not_ready".to_string()
                }
            } else {
                "canonical_not_ready".to_string()
            };
            return ReindexResult::Ok {
                rel_path: rel_str,
                skipped_churn: false,
                no_copy: Some(reason),
            };
        }
        invalidate_worktree_delta(&link);
        if let Some(index) = entry.current.as_mut() {
            index.last_used_at = now;
            if let Err(err) = index.reindex_paths(std::slice::from_ref(&rel_str)) {
                eprintln!(
                    "trace-daemon: branch index reindex-file failed for {}: {err}",
                    link.worktree_root
                );
            }
        }
        ReindexResult::Ok {
            rel_path: rel_str,
            skipped_churn: false,
            no_copy: None,
        }
    }

    /// Drop the copies of a worktree (WorktreeRemove hook). Returns count.
    pub fn drop_worktree(&self, worktree_path: &str) -> usize {
        let candidates: HashSet<String> = [
            realpath_or(Path::new(worktree_path))
                .to_string_lossy()
                .into_owned(),
            trace_core::normalize_abs(Path::new(worktree_path))
                .to_string_lossy()
                .into_owned(),
            worktree_path.to_string(),
        ]
        .into_iter()
        .collect();
        let mut inner = self.lock();
        for root in &candidates {
            *inner.dropping.entry(root.clone()).or_insert(0) += 1;
        }
        let mut dropped = 0usize;
        let keys: Vec<String> = inner
            .entries
            .keys()
            .filter(|k| candidates.contains(k.as_str()))
            .cloned()
            .collect();
        for key in keys {
            if let Some(mut entry) = inner.entries.remove(&key) {
                if let Some(mut index) = entry.current.take() {
                    index.close(now_ms());
                }
            }
        }
        let files = self.list_snapshots();
        for f in files {
            if !candidates.contains(&f.meta.worktree_root) {
                continue;
            }
            self.delete_file(&f.db_path, &f.meta_path);
            dropped += 1;
        }
        for root in &candidates {
            if let Some(count) = inner.dropping.get_mut(root) {
                if *count <= 1 {
                    inner.dropping.remove(root);
                } else {
                    *count -= 1;
                }
            }
        }
        dropped
    }

    /// Delete copies whose worktree is gone, plus stale temp copies and orphan
    /// DB files without a sidecar. Returns deleted DB paths.
    pub fn gc(&self) -> Vec<String> {
        let mut deleted = Vec::new();
        let mut lists: HashMap<String, Option<HashSet<String>>> = HashMap::new();
        for f in self.list_snapshots() {
            let wt = f.meta.worktree_root.clone();
            let mut gone = !Path::new(&wt).exists();
            if !gone {
                match find_linked_worktree(Path::new(&wt)) {
                    Some(found) => {
                        gone = found.worktree_root != wt || found.main_root != f.meta.canonical_root
                    }
                    None => gone = true,
                }
            }
            if !gone {
                let listed = lists
                    .entry(f.meta.canonical_root.clone())
                    .or_insert_with(|| {
                        list_git_worktrees(&f.meta.canonical_root)
                            .map(|roots| roots.into_iter().collect())
                    });
                if let Some(listed) = listed {
                    if !listed.contains(&wt) {
                        gone = true;
                    }
                }
            }
            if !gone {
                continue;
            }
            let dropped = self.drop_worktree(&wt);
            if dropped > 0 {
                deleted.push(f.db_path.to_string_lossy().into_owned());
            }
        }
        // Leftovers: interrupted copies and DBs whose sidecar was lost.
        let inner = self.lock();
        let still_loaded = Self::loaded_paths(&inner);
        if let Ok(read_dir) = fs::read_dir(&self.dir) {
            let now = now_ms();
            for entry in read_dir.flatten() {
                let path = entry.path();
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let is_tmp = name.contains(".db.tmp");
                let is_orphan_db = name.ends_with(".db")
                    && !path
                        .to_string_lossy()
                        .trim_end_matches(".db")
                        .to_string()
                        .chars()
                        .collect::<String>()
                        .is_empty()
                    && !PathBuf::from(
                        path.to_string_lossy().trim_end_matches(".db").to_string() + ".json",
                    )
                    .exists();
                if !is_tmp && !is_orphan_db {
                    continue;
                }
                if still_loaded.contains(&path) {
                    continue;
                }
                if is_tmp {
                    let young = fs::metadata(&path)
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| now.saturating_sub(d.as_millis() as u64) < STALE_TMP_MS)
                        .unwrap_or(false);
                    if young {
                        continue;
                    }
                    let _ = fs::remove_file(&path);
                } else {
                    remove_db_files(&path);
                }
                deleted.push(path.to_string_lossy().into_owned());
            }
        }
        deleted
    }

    /// Unload copies nobody used for `idle_unload_ms`. Returns worktree roots.
    pub fn sweep_idle(&self) -> Vec<String> {
        let now = now_ms();
        let idle_ms = self.settings.idle_unload_ms;
        let mut inner = self.lock();
        let roots: Vec<String> = inner.entries.keys().cloned().collect();
        let mut out = Vec::new();
        for root in roots {
            let remove = {
                let Some(entry) = inner.entries.get_mut(&root) else {
                    continue;
                };
                if let Some(index) = entry.current.as_mut() {
                    index.flush_meta(now);
                    idle_ms > 0 && now.saturating_sub(index.last_used_at) >= idle_ms
                } else {
                    now >= entry.retry_at && !entry.slot_reserved
                }
            };
            if remove {
                if let Some(mut entry) = inner.entries.remove(&root) {
                    if let Some(mut index) = entry.current.take() {
                        index.close(now);
                        out.push(root);
                    }
                }
            }
        }
        out
    }

    pub fn stats(&self) -> WorktreeIndexStats {
        let inner = self.lock();
        let mut loaded = 0usize;
        let mut building = 0usize;
        for entry in inner.entries.values() {
            if entry
                .current
                .as_ref()
                .is_some_and(|i| i.state != IndexState::Closed)
            {
                loaded += 1;
            }
            if entry.slot_reserved {
                building += 1;
            }
        }
        let files = self.list_snapshots();
        WorktreeIndexStats {
            loaded,
            retiring: inner.retiring.len(),
            building,
            on_disk: files.len(),
            disk_bytes: files.iter().map(|f| file_bytes(&f.db_path)).sum(),
        }
    }

    /// Close every copy. Files stay for reuse after the restart.
    pub fn shutdown(&self) {
        let mut inner = self.lock();
        let now = now_ms();
        let entries: Vec<Entry> = inner.entries.drain().map(|(_, e)| e).collect();
        for mut entry in entries {
            if let Some(mut index) = entry.current.take() {
                index.close(now);
            }
        }
        inner.retiring.clear();
    }
}
