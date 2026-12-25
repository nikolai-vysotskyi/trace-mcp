// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Project-analysis REST routes for the daemon HTTP server.
//!
//! Wire-compatible Rust port of the TypeScript handlers:
//! - `GET /api/projects/symbols`          (inline in `src/cli.ts`)
//! - `GET /api/projects/symbol/edges`     (inline in `src/cli.ts`)
//! - `GET /api/projects/graph`            (`src/daemon/rest/graph-smells-routes.ts`)
//! - `GET /api/projects/graph/html`       (`src/daemon/rest/graph-smells-routes.ts`)
//! - `GET /api/projects/graph-stats`      (inline in `src/cli.ts`)
//! - `GET /api/projects/stats`            (inline in `src/cli.ts`)
//! - `GET /api/projects/smells`           (`src/daemon/rest/graph-smells-routes.ts`)
//! - `GET /api/projects/security`         (inline in `src/cli.ts`)
//! - `GET /api/projects/coverage`         (inline in `src/cli.ts`)
//! - `GET /api/projects/files`            (inline in `src/cli.ts`)
//! - `GET /api/projects/full-stats`       (`src/api/project-stats-routes.ts`)
//!
//! Graph, graph/html and smells responses share the bounded response cache,
//! ETag/If-None-Match handling, cache headers and pagination semantics of
//! `src/daemon/rest/response-cache.ts`. Serialized graph bodies use a
//! dedicated cache with its own budget so large (tens of MB) graphs are not
//! dropped by the 4 MB REST entry limit.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Serialize, Serializer};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use trace_mcp::tools::family_core::quality_tools::scan_code_smells_full;
use trace_store::Store;

use crate::analysis_coverage::{
    detect_coverage_recursive, CoverageGap, CoverageSummary, MergedCoverage, UnknownPackage,
};
use crate::analysis_graph::{
    build_graph_data, generate_html, GraphOptions, GraphResult, VizCommunity, VizEdge, VizNode,
};
use crate::analysis_security::scan_security;
use crate::api::{resolve_project_for_rest, RestResolutionError};
use crate::daemon::{ProjectRuntime, State};
use crate::http::{self, HttpRequest, HttpResponse};
use crate::time::{iso8601_from_ms, now_ms, parse_iso8601_ms};

// ── Entry point ──────────────────────────────────────────────────────────

/// Dispatch a project-analysis route. Returns `None` for any other path or
/// method so the caller falls through to the shared 404.
pub(crate) fn dispatch(state: &Arc<State>, request: &HttpRequest) -> Option<HttpResponse> {
    if request.method != "GET" {
        return None;
    }
    match request.path.as_str() {
        "/api/projects/symbols" => Some(handle_symbols(state, request)),
        "/api/projects/symbol/edges" => Some(handle_symbol_edges(state, request)),
        "/api/projects/graph" => Some(handle_graph(state, request)),
        "/api/projects/graph/html" => Some(handle_graph_html(state, request)),
        "/api/projects/graph-stats" => Some(handle_graph_stats(state, request)),
        "/api/projects/stats" => Some(handle_stats(state, request)),
        "/api/projects/smells" => Some(handle_smells(state, request)),
        "/api/projects/security" => Some(handle_security(state, request)),
        "/api/projects/coverage" => Some(handle_coverage(request)),
        "/api/projects/files" => Some(handle_files(state, request)),
        "/api/projects/full-stats" => Some(handle_full_stats(state, request)),
        _ => None,
    }
}

// ── Shared helpers ───────────────────────────────────────────────────────

fn json_error(status: u16, message: &str) -> HttpResponse {
    HttpResponse::json(status, &json!({ "error": message }))
}

fn non_empty_param<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request.query_param(name).filter(|value| !value.is_empty())
}

fn err_message(message: String, fallback: &str) -> String {
    if message.is_empty() {
        fallback.to_string()
    } else {
        message
    }
}

fn basename(root: &str) -> String {
    Path::new(root)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| root.to_string())
}

/// Response for a project-resolution failure; JSON by default, `text/plain`
/// for `/graph/html` (matching `writeProjectResolutionError`).
fn resolution_response(error: RestResolutionError, text_plain: bool) -> HttpResponse {
    if text_plain {
        let mut response = HttpResponse::text(error.status, "text/plain", error.message);
        if let Some(seconds) = error.retry_after {
            response.set_header("Retry-After", seconds.to_string());
        }
        response
    } else {
        crate::api::resolution_error_response(error)
    }
}

struct ResolvedProject {
    runtime: Arc<ProjectRuntime>,
    store: Store,
}

enum ResolveFailure {
    Resolution(RestResolutionError),
    Internal(String),
}

fn open_project(state: &Arc<State>, project: &str) -> Result<ResolvedProject, ResolveFailure> {
    let runtime = match resolve_project_for_rest(state, project) {
        Ok(runtime) => runtime,
        Err(error) => return Err(ResolveFailure::Resolution(error)),
    };
    if !runtime.db_path.exists() {
        return Err(ResolveFailure::Resolution(RestResolutionError {
            status: 503,
            reason: "loading",
            message: format!("Loading \"{}\"…", basename(&runtime.root)),
            retry_after: Some(5),
        }));
    }
    match Store::open(&runtime.db_path) {
        Ok(store) => {
            // REST handlers are short-lived, read-mostly connections. The
            // default Store profile is tuned for the indexer/write path (16 MiB
            // page cache, 64 MiB mmap, in-memory temp tables); shrink it after
            // open so per-request connections stay cheap to allocate and drop.
            configure_rest_read_profile(&store)
                .map_err(|error| ResolveFailure::Internal(error.to_string()))?;
            Ok(ResolvedProject { runtime, store })
        }
        Err(error) => Err(ResolveFailure::Internal(error.to_string())),
    }
}

const REST_READ_PROFILE_PRAGMAS: &str =
    "PRAGMA cache_size = -4096; PRAGMA mmap_size = 0; PRAGMA temp_store = FILE;";

fn configure_rest_read_profile(store: &Store) -> Result<(), rusqlite::Error> {
    store.connection().execute_batch(REST_READ_PROFILE_PRAGMAS)
}

fn resolve_failure_response(
    failure: ResolveFailure,
    fallback: &str,
    text_plain: bool,
) -> HttpResponse {
    match failure {
        ResolveFailure::Resolution(error) => resolution_response(error, text_plain),
        ResolveFailure::Internal(message) => {
            let message = err_message(message, fallback);
            if text_plain {
                HttpResponse::text(500, "text/plain", message)
            } else {
                json_error(500, &message)
            }
        }
    }
}

// ── JS-compatible parsing / number helpers ───────────────────────────────

/// JavaScript `parseInt(raw, 10)`: optional leading whitespace, optional sign,
/// leading decimal digits. Returns `None` for NaN.
fn js_parse_int(raw: &str) -> Option<f64> {
    let trimmed = raw.trim_start();
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    let mut negative = false;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        negative = bytes[i] == b'-';
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    let mut acc = 0.0f64;
    for byte in bytes[start..i].iter() {
        acc = acc * 10.0 + f64::from(byte - b'0');
    }
    Some(if negative { -acc } else { acc })
}

/// `Math.min(parseInt(raw ?? default, 10), cap)` for routes that bind the
/// result straight into `LIMIT ?`. `None` models a NaN bind (SQLite NULL).
fn parse_limit_or_null(raw: Option<&str>, default: &str, cap: i64) -> Option<i64> {
    let value = js_parse_int(raw.unwrap_or(default))?;
    let clamped = value.min(cap as f64);
    if clamped.is_nan() {
        None
    } else if clamped >= i64::MAX as f64 {
        Some(i64::MAX)
    } else if clamped <= i64::MIN as f64 {
        Some(i64::MIN)
    } else {
        Some(clamped as i64)
    }
}

/// `parseInt(raw ?? default, 10)` clamped to `0..=max`; non-finite → default.
fn parse_clamped_limit(raw: Option<&str>, default: i64, max: i64) -> i64 {
    let value = js_parse_int(raw.unwrap_or(&default.to_string()));
    match value {
        Some(v) if v.is_finite() => v.clamp(0.0, max as f64) as i64,
        _ => default,
    }
}

/// Strict optional integer param (`/^[+-]?\d+$/` + safe integer); malformed
/// values fall back to "omitted", matching `parseOptionalInt`.
fn parse_optional_int(request: &HttpRequest, name: &str) -> Option<i64> {
    let raw = request.query_param(name)?;
    if raw.is_empty() {
        return None;
    }
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let digits_start = i;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            return None;
        }
        i += 1;
    }
    if i == digits_start {
        return None;
    }
    let value = js_parse_int(raw)?;
    if !value.is_finite() || value.abs() > 9_007_199_254_740_991.0 {
        return None;
    }
    Some(value as i64)
}

/// Strict non-negative integer param used for pagination (`offset`, `limit`).
fn parse_strict_int(
    request: &HttpRequest,
    name: &str,
    max: Option<i64>,
) -> Result<Option<i64>, String> {
    let Some(raw) = request.query_param(name) else {
        return Ok(None);
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("Invalid {name} (non-negative integer)"));
    }
    let value = js_parse_int(raw).unwrap_or(f64::INFINITY);
    if !value.is_finite() || value < 0.0 || value > 9_007_199_254_740_991.0 {
        return Err(format!("Invalid {name} (non-negative integer)"));
    }
    let value = value as i64;
    if let Some(max) = max {
        if value > max {
            return Err(format!("Invalid {name} (maximum {max})"));
        }
    }
    Ok(Some(value))
}

fn serialize_f64_js<S>(value: &f64, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    if value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
        serializer.serialize_i64(*value as i64)
    } else if value.is_finite() {
        serializer.serialize_f64(*value)
    } else {
        serializer.serialize_none()
    }
}

fn serialize_opt_f64_js<S>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match value {
        Some(v) => serialize_f64_js(v, serializer),
        None => serializer.serialize_none(),
    }
}

fn js_round(x: f64) -> f64 {
    if x >= 0.0 {
        (x + 0.5).floor()
    } else {
        (x - 0.5).ceil()
    }
}

fn round_10(x: f64) -> f64 {
    js_round(x) / 10.0
}

// ── Timestamp conversion (`sqliteUtcToIso`) ─────────────────────────────

/// SQLite `datetime('now')` strings lack a zone marker; treat them as UTC and
/// return an ISO-8601 UTC string like `new Date(ms).toISOString()`.
fn sqlite_utc_to_iso(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    let ms = parse_zoned_ms(value)?;
    Some(iso8601_from_ms(ms))
}

fn has_zone_suffix(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.last() == Some(&b'Z') {
        return true;
    }
    let n = bytes.len();
    if n >= 6 && (bytes[n - 6] == b'+' || bytes[n - 6] == b'-') && bytes[n - 3] == b':' {
        return value[n - 5..n - 3].bytes().all(|b| b.is_ascii_digit())
            && value[n - 2..].bytes().all(|b| b.is_ascii_digit());
    }
    if n >= 5 && (bytes[n - 5] == b'+' || bytes[n - 5] == b'-') {
        return value[n - 4..].bytes().all(|b| b.is_ascii_digit());
    }
    false
}

fn parse_zoned_ms(value: &str) -> Option<u64> {
    let normalized = value.replacen(' ', "T", 1);
    let zoned = if has_zone_suffix(&normalized) {
        normalized
    } else {
        format!("{normalized}Z")
    };
    if zoned.ends_with('Z') {
        return parse_iso8601_ms(&zoned);
    }
    let bytes = zoned.as_bytes();
    let n = bytes.len();
    let (offset_start, sign) =
        if n >= 6 && (bytes[n - 6] == b'+' || bytes[n - 6] == b'-') && bytes[n - 3] == b':' {
            (n - 6, bytes[n - 6])
        } else if n >= 5 && (bytes[n - 5] == b'+' || bytes[n - 5] == b'-') {
            (n - 5, bytes[n - 5])
        } else {
            return None;
        };
    let digits: String = zoned[offset_start + 1..]
        .chars()
        .filter(|ch| *ch != ':')
        .collect();
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let hours: i64 = digits[0..2].parse().ok()?;
    let minutes: i64 = digits[2..4].parse().ok()?;
    let base = parse_iso8601_ms(&format!("{}Z", &zoned[..offset_start]))? as i64;
    let sign_val: i64 = if sign == b'+' { 1 } else { -1 };
    let offset_ms = sign_val * (hours * 3600 + minutes * 60) * 1000;
    let utc = base - offset_ms;
    if utc < 0 {
        None
    } else {
        Some(utc as u64)
    }
}

// ── Bounded response cache (graph, graph/html, smells) ──────────────────

const REST_CACHE_MAX_BYTES: usize = 24 * 1024 * 1024;
const REST_CACHE_MAX_ENTRY_BYTES: usize = 4 * 1024 * 1024;
const REST_CACHE_MAX_ENTRIES: usize = 64;
// Serialized `/api/projects/graph` bodies (100k-node graphs are 15–40 MB)
// live outside the 4 MB REST cap. Budget one large graph body (≤ 48 MiB) per
// graph result: the previous 128 MiB cap let four multi-MB bodies pin a
// third of the daemon's idle footprint after the TTL had already expired.
const GRAPH_BODY_CACHE_MAX_BYTES: usize = 48 * 1024 * 1024;
const GRAPH_BODY_CACHE_MAX_ENTRIES: usize = 4;
const GRAPH_CACHE_TTL_MS: u64 = 30_000;
const SMELLS_CACHE_TTL_MS: u64 = 10_000;
const GRAPH_RELIEF_THRESHOLD_BYTES: usize = 4 * 1024 * 1024;
const MAX_PAGINATION_OFFSET: i64 = 1_000_000;
const EXPOSE_CACHED_HEADERS: &str =
    "X-Graph-Nodes, X-Graph-Edges, X-Graph-Communities, X-Cache, ETag, X-Total-Count";

#[derive(Debug, Clone)]
struct CacheEntry {
    // Shared so cache hits/clones only bump a refcount instead of copying the
    // serialized response body.
    body: Arc<Vec<u8>>,
    etag: String,
    content_type: String,
    status: u16,
    headers: Vec<(String, String)>,
    expires_at: u64,
    bytes: usize,
    scope: String,
    version: String,
}

fn scope_targets_project(scope: &str, project_root: &str) -> bool {
    let target = scope
        .split_once('|')
        .map(|(_, target)| target)
        .unwrap_or(scope)
        .trim_end_matches('/');
    let root = project_root.trim_end_matches('/');
    if root.is_empty() {
        return false;
    }
    target == root
        || target
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

struct ResponseCache {
    /// Insertion order == LRU order (oldest first); hits move to the tail.
    entries: Vec<(String, Arc<CacheEntry>)>,
    max_bytes: usize,
    max_entry_bytes: usize,
    max_entries: usize,
}

impl ResponseCache {
    fn new() -> Self {
        Self::with_limits(
            REST_CACHE_MAX_BYTES,
            REST_CACHE_MAX_ENTRY_BYTES,
            REST_CACHE_MAX_ENTRIES,
        )
    }

    fn with_limits(max_bytes: usize, max_entry_bytes: usize, max_entries: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_bytes,
            max_entry_bytes,
            max_entries,
        }
    }

    fn total_bytes(&self) -> usize {
        self.entries.iter().map(|(_, entry)| entry.bytes).sum()
    }

    fn purge_expired(&mut self, now: u64) {
        self.entries.retain(|(_, entry)| now < entry.expires_at);
    }

    fn get(&mut self, key: &str, now: u64) -> Option<Arc<CacheEntry>> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        if now >= self.entries[pos].1.expires_at {
            self.entries.remove(pos);
            return None;
        }
        // Move the entry to the tail without cloning its metadata; handing
        // back the existing Arc also avoids copying the serialized body.
        let entry = self.entries.remove(pos);
        let cached = Arc::clone(&entry.1);
        self.entries.push(entry);
        Some(cached)
    }

    fn set(&mut self, key: String, entry: Arc<CacheEntry>, now: u64) {
        if entry.bytes > self.max_entry_bytes || entry.bytes > self.max_bytes {
            return;
        }
        self.purge_expired(now);
        self.entries.retain(|(_, existing)| {
            !(existing.scope == entry.scope && existing.version != entry.version)
        });
        if let Some(pos) = self.entries.iter().position(|(k, _)| *k == key) {
            self.entries.remove(pos);
        }
        while !self.entries.is_empty()
            && (self.total_bytes() + entry.bytes > self.max_bytes
                || self.entries.len() + 1 > self.max_entries)
        {
            self.entries.remove(0);
        }
        if entry.bytes > self.max_bytes {
            return;
        }
        self.entries.push((key, entry));
    }

    fn invalidate_project(&mut self, project_root: &str) {
        self.entries
            .retain(|(_, entry)| !scope_targets_project(&entry.scope, project_root));
    }
}

fn rest_cache() -> &'static Mutex<ResponseCache> {
    static CACHE: OnceLock<Mutex<ResponseCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ResponseCache::new()))
}

fn build_response_etag(body: &[u8]) -> String {
    let digest = Sha256::digest(body);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("\"{:x}-{}\"", body.len(), &hex[..16])
}

fn create_response_entry(
    body: Vec<u8>,
    content_type: &str,
    headers: Vec<(String, String)>,
    scope: &str,
    version: &str,
    ttl_ms: u64,
    now: u64,
) -> Arc<CacheEntry> {
    let etag = build_response_etag(&body);
    let bytes = body.len();
    Arc::new(CacheEntry {
        body: Arc::new(body),
        etag,
        content_type: content_type.to_string(),
        status: 200,
        headers,
        expires_at: now + ttl_ms,
        bytes,
        scope: scope.to_string(),
        version: version.to_string(),
    })
}

fn if_none_match_matches(header: Option<&str>, etag: &str) -> bool {
    let Some(header) = header else {
        return false;
    };
    if header.is_empty() {
        return false;
    }
    let target = etag.strip_prefix("W/").unwrap_or(etag);
    for part in header.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        if token == "*" {
            return true;
        }
        let candidate = token.strip_prefix("W/").unwrap_or(token);
        if candidate == target {
            return true;
        }
    }
    false
}

fn send_cached_entry(request: &HttpRequest, entry: &CacheEntry, hit: bool) -> HttpResponse {
    let mut response = if if_none_match_matches(request.header("if-none-match"), &entry.etag) {
        HttpResponse::new(304)
    } else {
        let mut r = HttpResponse::new(entry.status);
        r.set_header("Content-Type", &entry.content_type);
        // Write straight from the cached Arc body instead of copying it.
        r.set_shared_body(Arc::clone(&entry.body));
        r
    };
    response.set_header("Cache-Control", "private, max-age=0, must-revalidate");
    response.set_header("ETag", &entry.etag);
    response.set_header("X-Cache", if hit { "HIT" } else { "MISS" });
    for (key, value) in &entry.headers {
        response.set_header(key, value);
    }
    if http::response_origin().is_some() {
        response.set_header("Access-Control-Expose-Headers", EXPOSE_CACHED_HEADERS);
    }
    response
}

// ── Store change detector ────────────────────────────────────────────────

const OBSERVER_CACHE_MAX_ENTRIES: usize = 32;

struct VersionObserver {
    ino: u64,
    conn: Connection,
    /// Process-wide unique id for this observer instance. It is folded into
    /// `compute_store_cache_version` so reopening an observer after LRU
    /// eviction, clearing, or an inode replacement yields a different cache
    /// version even though `PRAGMA data_version` restarts at its initial
    /// value on the new connection.
    instance_id: u64,
}

fn next_observer_instance_id() -> u64 {
    static NEXT_OBSERVER_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);
    NEXT_OBSERVER_INSTANCE_ID.fetch_add(1, Ordering::Relaxed)
}

/// Bounded LRU of long-lived `PRAGMA data_version` observer connections.
/// Every entry pins a file descriptor for its DB path, so stale paths are
/// evicted (closing the connection) instead of accumulating forever.
struct ObserverCache {
    /// Insertion order == LRU order (oldest first); hits move to the tail.
    entries: Vec<(PathBuf, VersionObserver)>,
}

impl ObserverCache {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    fn data_version(&mut self, db_path: &Path, ino: u64) -> (i64, u64) {
        if let Some(pos) = self.entries.iter().position(|(path, _)| path == db_path) {
            let (path, observer) = self.entries.remove(pos);
            if observer.ino == ino {
                let dv = read_observer_data_version(&observer.conn);
                let instance_id = observer.instance_id;
                self.entries.push((path, observer));
                return (dv, instance_id);
            }
            // The DB file was replaced (new inode): keep `observer` out of the
            // cache and let it drop at the end of this block, closing its fd
            // before opening the replacement.
        }
        let observer = match Connection::open(db_path) {
            Ok(conn) => conn,
            Err(_) => return (0, 0),
        };
        let dv = read_observer_data_version(&observer);
        let instance_id = next_observer_instance_id();
        while self.entries.len() >= OBSERVER_CACHE_MAX_ENTRIES {
            self.entries.remove(0);
        }
        self.entries.push((
            db_path.to_path_buf(),
            VersionObserver {
                ino,
                conn: observer,
                instance_id,
            },
        ));
        (dv, instance_id)
    }

    fn clear(&mut self, db_path: &Path) {
        self.entries.retain(|(path, _)| path != db_path);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn contains(&self, db_path: &Path) -> bool {
        self.entries.iter().any(|(path, _)| path == db_path)
    }
}

fn read_observer_data_version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA data_version", [], |row| row.get(0))
        .unwrap_or(0)
}

fn observers() -> &'static Mutex<ObserverCache> {
    static OBSERVERS: OnceLock<Mutex<ObserverCache>> = OnceLock::new();
    OBSERVERS.get_or_init(|| Mutex::new(ObserverCache::new()))
}

fn file_inode(path: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).map(|meta| meta.ino()).unwrap_or(0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        0
    }
}

/// Cheap change detector for the managed store, mirroring the TS
/// `computeStoreCacheVersion`: `total_changes()` (this connection's writes)
/// plus `PRAGMA data_version` (commits made by any other connection). The
/// Rust daemon opens the store per request, so `data_version` is read from a
/// long-lived observer connection per DB path (otherwise a fresh connection
/// always reports the same value and cached responses would never expire).
fn compute_store_cache_version(db_path: &Path, store: &Store) -> Option<String> {
    let conn = store.connection();
    let total: i64 = conn
        .query_row("SELECT total_changes() AS c", [], |row| row.get(0))
        .ok()?;
    let fresh_data_version: i64 = conn
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .unwrap_or(0);

    let ino = file_inode(db_path);
    let (observer_dv, observer_instance) = observers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .data_version(db_path, ino);
    // The observer instance id keeps the version strictly new across eviction
    // or reopening: a replacement connection's `PRAGMA data_version` restarts
    // at its initial value, which could otherwise reproduce an earlier
    // version string and hit a stale graph/response cache entry.
    Some(format!(
        "{total}:{fresh_data_version}:{observer_dv}:{observer_instance}"
    ))
}

// ── /api/projects/symbols ────────────────────────────────────────────────

#[derive(Serialize)]
struct SymbolSearchRow {
    id: i64,
    name: Option<String>,
    fqn: Option<String>,
    kind: Option<String>,
    file_path: Option<String>,
    line_start: Option<i64>,
    line_end: Option<i64>,
}

#[derive(Serialize)]
struct SymbolsPayload {
    symbols: Vec<SymbolSearchRow>,
    count: usize,
}

fn handle_symbols(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "Missing ?project= query param");
    };
    let query = request.query_param("q").unwrap_or("");
    let kind = request.query_param("kind").unwrap_or("");
    let limit = parse_limit_or_null(request.query_param("limit"), "50", 200);
    let isolated = request.query_param("isolated") == Some("true");

    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => return resolve_failure_response(failure, "Query failed", false),
    };

    let mut sql = if isolated {
        "SELECT s.id, s.name, s.fqn, s.kind, f.path as file_path, s.line_start, s.line_end \
         FROM symbols s \
         JOIN files f ON f.id = s.file_id \
         LEFT JOIN nodes n ON n.ref_id = s.id AND n.node_type = 'symbol' \
         LEFT JOIN edges e_out ON e_out.source_node_id = n.id \
         LEFT JOIN edges e_in ON e_in.target_node_id = n.id \
         WHERE e_out.id IS NULL AND e_in.id IS NULL"
            .to_string()
    } else {
        "SELECT s.id, s.name, s.fqn, s.kind, f.path as file_path, s.line_start, s.line_end \
         FROM symbols s JOIN files f ON f.id = s.file_id WHERE 1=1"
            .to_string()
    };
    let mut bindings: Vec<SqlValue> = Vec::new();
    if !query.is_empty() {
        sql.push_str(" AND (s.name LIKE ? OR s.fqn LIKE ?)");
        let pattern = format!("%{query}%");
        bindings.push(SqlValue::Text(pattern.clone()));
        bindings.push(SqlValue::Text(pattern));
    }
    if !kind.is_empty() {
        sql.push_str(" AND s.kind = ?");
        bindings.push(SqlValue::Text(kind.to_string()));
    }
    sql.push_str(" ORDER BY s.name LIMIT ?");
    bindings.push(match limit {
        Some(value) => SqlValue::Integer(value),
        None => SqlValue::Null,
    });

    let conn = resolved.store.connection();
    let result = (|| -> Result<Vec<SymbolSearchRow>, rusqlite::Error> {
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(bindings.iter()), |row| {
            Ok(SymbolSearchRow {
                id: row.get(0)?,
                name: row.get(1)?,
                fqn: row.get(2)?,
                kind: row.get(3)?,
                file_path: row.get(4)?,
                line_start: row.get(5)?,
                line_end: row.get(6)?,
            })
        })?;
        rows.collect()
    })();

    match result {
        Ok(symbols) => {
            let count = symbols.len();
            HttpResponse::json_serialize(200, &SymbolsPayload { symbols, count })
        }
        Err(error) => json_error(500, &err_message(error.to_string(), "Query failed")),
    }
}

// ── /api/projects/symbol/edges ───────────────────────────────────────────

#[derive(Serialize)]
struct SymbolEdgeSymbol {
    id: i64,
    fqn: Option<String>,
    kind: Option<String>,
    file_path: Option<String>,
    line_start: Option<i64>,
    line_end: Option<i64>,
}

#[derive(Serialize)]
struct SymbolEdgeRow {
    #[serde(rename = "type")]
    edge_type: String,
    metadata: Option<String>,
    id: Option<i64>,
    fqn: Option<String>,
    kind: Option<String>,
    file_path: Option<String>,
}

#[derive(Serialize)]
struct SymbolEdgesPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    symbol: Option<SymbolEdgeSymbol>,
    #[serde(rename = "nodeId")]
    node_id: Option<i64>,
    outgoing: Vec<SymbolEdgeRow>,
    incoming: Vec<SymbolEdgeRow>,
}

fn handle_symbol_edges(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let project = non_empty_param(request, "project");
    let symbol_id = non_empty_param(request, "id");
    let (Some(project), Some(symbol_id)) = (project, symbol_id) else {
        return json_error(400, "Missing ?project= or ?id= query param");
    };
    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => return resolve_failure_response(failure, "Query failed", false),
    };

    let conn = resolved.store.connection();
    let result = (|| -> Result<SymbolEdgesPayload, rusqlite::Error> {
        let symbol = conn
            .query_row(
                "SELECT s.id, s.fqn, s.kind, f.path as file_path, s.line_start, s.line_end \
                 FROM symbols s JOIN files f ON f.id = s.file_id WHERE s.id = ?",
                [symbol_id],
                |row| {
                    Ok(SymbolEdgeSymbol {
                        id: row.get(0)?,
                        fqn: row.get(1)?,
                        kind: row.get(2)?,
                        file_path: row.get(3)?,
                        line_start: row.get(4)?,
                        line_end: row.get(5)?,
                    })
                },
            )
            .optional()?;
        let node_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM nodes WHERE node_type = 'symbol' AND ref_id = ?",
                [symbol_id],
                |row| row.get(0),
            )
            .optional()?;
        let mut outgoing: Vec<SymbolEdgeRow> = Vec::new();
        let mut incoming: Vec<SymbolEdgeRow> = Vec::new();
        if let Some(node_id) = node_id {
            let mut stmt = conn.prepare(
                "SELECT et.name as type, e.metadata, ts.id, ts.fqn, ts.kind, tf.path as file_path \
                 FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id \
                 JOIN nodes tn ON tn.id = e.target_node_id \
                 LEFT JOIN symbols ts ON tn.node_type = 'symbol' AND tn.ref_id = ts.id \
                 LEFT JOIN files tf ON tf.id = ts.file_id \
                 WHERE e.source_node_id = ?",
            )?;
            let rows = stmt.query_map([node_id], |row| {
                Ok(SymbolEdgeRow {
                    edge_type: row.get(0)?,
                    metadata: row.get(1)?,
                    id: row.get(2)?,
                    fqn: row.get(3)?,
                    kind: row.get(4)?,
                    file_path: row.get(5)?,
                })
            })?;
            for row in rows {
                outgoing.push(row?);
            }
            let mut stmt = conn.prepare(
                "SELECT et.name as type, e.metadata, ss.id, ss.fqn, ss.kind, sf.path as file_path \
                 FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id \
                 JOIN nodes sn ON sn.id = e.source_node_id \
                 LEFT JOIN symbols ss ON sn.node_type = 'symbol' AND sn.ref_id = ss.id \
                 LEFT JOIN files sf ON sf.id = ss.file_id \
                 WHERE e.target_node_id = ?",
            )?;
            let rows = stmt.query_map([node_id], |row| {
                Ok(SymbolEdgeRow {
                    edge_type: row.get(0)?,
                    metadata: row.get(1)?,
                    id: row.get(2)?,
                    fqn: row.get(3)?,
                    kind: row.get(4)?,
                    file_path: row.get(5)?,
                })
            })?;
            for row in rows {
                incoming.push(row?);
            }
        }
        Ok(SymbolEdgesPayload {
            symbol,
            node_id,
            outgoing,
            incoming,
        })
    })();

    match result {
        Ok(payload) => HttpResponse::json_serialize(200, &payload),
        Err(error) => json_error(500, &err_message(error.to_string(), "Query failed")),
    }
}

// ── /api/projects/graph + /graph/html + /smells helpers ─────────────────

#[derive(Debug, Clone)]
struct GraphParams {
    scope: String,
    depth: i64,
    granularity: String,
    layout: String,
    hide_isolated: bool,
    symbol_kinds: Option<Vec<String>>,
    max_files: Option<i64>,
    max_nodes: Option<i64>,
    include_bottlenecks: bool,
    highlight_depth: Option<i64>,
    offset: Option<i64>,
    limit: Option<i64>,
}

fn parse_graph_params(request: &HttpRequest) -> Result<GraphParams, String> {
    let offset = parse_strict_int(request, "offset", Some(MAX_PAGINATION_OFFSET))?;
    let limit = parse_strict_int(request, "limit", Some(MAX_PAGINATION_OFFSET))?;
    Ok(GraphParams {
        scope: request
            .query_param("scope")
            .unwrap_or("project")
            .to_string(),
        depth: parse_optional_int(request, "depth").unwrap_or(2),
        granularity: request
            .query_param("granularity")
            .unwrap_or("file")
            .to_string(),
        layout: request.query_param("layout").unwrap_or("force").to_string(),
        hide_isolated: request.query_param("hideIsolated") != Some("false"),
        symbol_kinds: request.query_param("symbolKinds").map(|raw| {
            raw.split(',')
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect()
        }),
        max_files: parse_optional_int(request, "maxFiles"),
        max_nodes: parse_optional_int(request, "maxNodes"),
        include_bottlenecks: request.query_param("includeBottlenecks") == Some("true"),
        highlight_depth: parse_optional_int(request, "highlightDepth"),
        offset,
        limit,
    })
}

fn graph_cache_key(
    route: &str,
    project_root: &str,
    version: &str,
    params: &GraphParams,
    extra: &[Value],
) -> String {
    let mut values: Vec<Value> = vec![
        json!(params.scope),
        json!(params.depth),
        json!(params.granularity),
        json!(params.layout),
        json!(params.hide_isolated),
        match &params.symbol_kinds {
            Some(kinds) => json!(kinds),
            None => Value::Null,
        },
        json!(params.max_files),
        json!(params.max_nodes),
        json!(params.include_bottlenecks),
        json!(params.highlight_depth),
        json!(params.offset),
        json!(params.limit),
    ];
    values.extend_from_slice(extra);
    format!("{route}|{project_root}|{version}|{}", Value::Array(values))
}

fn graph_options(params: &GraphParams, include_bottlenecks: bool) -> GraphOptions {
    GraphOptions {
        scope: params.scope.clone(),
        depth: params.depth,
        granularity: params.granularity.clone(),
        hide_isolated: params.hide_isolated,
        symbol_kinds: params.symbol_kinds.clone(),
        max_files: params.max_files,
        max_nodes: params.max_nodes,
        include_bottlenecks,
    }
}

// ── Per-version graph result cache ───────────────────────────────────────

const GRAPH_RESULT_CACHE_MAX_ENTRIES: usize = 4;
const GRAPH_RESULT_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Idle TTL for cached graph results. Unlike the body cache it is not keyed by
/// query params, but an idle UI project should not pin its whole `GraphResult`
/// (several MB) for the daemon's lifetime; a later request rebuilds it once.
const GRAPH_RESULT_CACHE_TTL_MS: u64 = 5 * 60_000;

struct GraphResultCacheEntry {
    project_root: String,
    version: String,
    bytes: usize,
    expires_at: u64,
    graph: Arc<GraphResult>,
}

fn graph_result_cache() -> &'static Mutex<Vec<(String, GraphResultCacheEntry)>> {
    static CACHE: OnceLock<Mutex<Vec<(String, GraphResultCacheEntry)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

fn graph_result_cache_key(project_root: &str, version: &str, opts: &GraphOptions) -> String {
    let symbol_kinds = match &opts.symbol_kinds {
        Some(kinds) => json!(kinds),
        None => Value::Null,
    };
    format!(
        "{}|{}|{}",
        project_root.trim_end_matches('/'),
        version,
        Value::Array(vec![
            json!(opts.scope),
            json!(opts.depth),
            json!(opts.granularity),
            json!(opts.hide_isolated),
            symbol_kinds,
            json!(opts.max_files),
            json!(opts.max_nodes),
            json!(opts.include_bottlenecks),
        ])
    )
}

// ── Per-version serialized graph body cache ──────────────────────────────

/// Serialized `/api/projects/graph` payloads keyed by the cached graph result
/// key plus pagination parameters. Shares `ResponseCache` semantics (LRU,
/// TTL, version-invalidated scopes) but has its own budget so multi-MB graph
/// JSON is not dropped by the general 4 MB REST entry cap.
fn graph_body_cache_key(graph_result_key: &str, params: &GraphParams) -> String {
    format!(
        "{graph_result_key}|page|{}|{}",
        json!(params.offset),
        json!(params.limit)
    )
}

fn graph_body_cache() -> &'static Mutex<ResponseCache> {
    static CACHE: OnceLock<Mutex<ResponseCache>> = OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(ResponseCache::with_limits(
            GRAPH_BODY_CACHE_MAX_BYTES,
            GRAPH_BODY_CACHE_MAX_BYTES,
            GRAPH_BODY_CACHE_MAX_ENTRIES,
        ))
    })
}

fn get_cached_graph_body(key: Option<&str>, now: u64) -> Option<Arc<CacheEntry>> {
    let key = key?;
    graph_body_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key, now)
}

fn set_cached_graph_body(key: Option<&str>, entry: Arc<CacheEntry>, now: u64) {
    let Some(key) = key else {
        return;
    };
    graph_body_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set(key.to_string(), entry, now);
}

fn estimate_graph_bytes(graph: &GraphResult) -> usize {
    let optional_len = |value: &Option<String>| value.as_deref().map_or(0, str::len);
    let node_bytes: usize = graph
        .nodes
        .iter()
        .map(|node| {
            std::mem::size_of::<VizNode>()
                + node.id.len()
                + node.label.len()
                + optional_len(&node.language)
                + optional_len(&node.framework_role)
        })
        .sum();
    let edge_bytes: usize = graph
        .edges
        .iter()
        .map(|edge| {
            std::mem::size_of::<VizEdge>()
                + edge.source.len()
                + edge.target.len()
                + edge.edge_type.len()
        })
        .sum();
    let community_bytes: usize = graph
        .communities
        .iter()
        .map(|community| {
            std::mem::size_of::<VizCommunity>() + community.label.len() + community.color.len()
        })
        .sum();
    node_bytes + edge_bytes + community_bytes
}

fn get_cached_graph_result(key: &str, now: u64) -> Option<Arc<GraphResult>> {
    let mut guard = graph_result_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let pos = guard.iter().position(|(existing, _)| existing == key)?;
    if now >= guard[pos].1.expires_at {
        guard.remove(pos);
        return None;
    }
    let (key, entry) = guard.remove(pos);
    let graph = Arc::clone(&entry.graph);
    guard.push((key, entry));
    Some(graph)
}

fn set_cached_graph_result(
    key: String,
    project_root: &str,
    version: &str,
    graph: Arc<GraphResult>,
    now: u64,
) {
    let bytes = estimate_graph_bytes(&graph);
    if bytes > GRAPH_RESULT_CACHE_MAX_BYTES {
        return;
    }
    let project_root = project_root.trim_end_matches('/');
    let mut guard = graph_result_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // A newer store version supersedes every cached graph shape for the project.
    guard.retain(|(_, entry)| !(entry.project_root == project_root && entry.version != version));
    if let Some(pos) = guard.iter().position(|(existing, _)| *existing == key) {
        guard.remove(pos);
    }
    let total_bytes = |entries: &[(String, GraphResultCacheEntry)]| -> usize {
        entries.iter().map(|(_, entry)| entry.bytes).sum()
    };
    while !guard.is_empty()
        && (guard.len() + 1 > GRAPH_RESULT_CACHE_MAX_ENTRIES
            || total_bytes(&guard) + bytes > GRAPH_RESULT_CACHE_MAX_BYTES)
    {
        guard.remove(0);
    }
    guard.push((
        key,
        GraphResultCacheEntry {
            project_root: project_root.to_string(),
            version: version.to_string(),
            bytes,
            expires_at: now + GRAPH_RESULT_CACHE_TTL_MS,
            graph,
        },
    ));
}

fn obtain_graph(
    store: &Store,
    project_root: &str,
    version: Option<&str>,
    opts: &GraphOptions,
) -> Result<(Arc<GraphResult>, bool), String> {
    let Some(version) = version else {
        return build_graph_data(store, opts).map(|graph| (Arc::new(graph), true));
    };
    let key = graph_result_cache_key(project_root, version, opts);
    let now = now_ms();
    if let Some(graph) = get_cached_graph_result(&key, now) {
        return Ok((graph, false));
    }
    let graph = Arc::new(build_graph_data(store, opts)?);
    set_cached_graph_result(key, project_root, version, Arc::clone(&graph), now);
    Ok((graph, true))
}

#[cfg(test)]
thread_local! {
    static GRAPH_ALLOCATOR_RELIEFS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn graph_allocator_reliefs() -> u64 {
    GRAPH_ALLOCATOR_RELIEFS.with(std::cell::Cell::get)
}

fn graph_response_needs_relief(body_bytes: usize, graph_rebuilt: bool) -> bool {
    graph_rebuilt || body_bytes > GRAPH_RELIEF_THRESHOLD_BYTES
}

/// Release retained allocator pages after a heavy graph response instead of
/// waiting for the next idle sweep. Cached body hits return before reaching
/// this helper, so repeat responses do no extra work.
fn maybe_relieve_graph_allocator(body_bytes: usize, graph_rebuilt: bool) {
    if !graph_response_needs_relief(body_bytes, graph_rebuilt) {
        return;
    }
    #[cfg(test)]
    GRAPH_ALLOCATOR_RELIEFS.with(|count| count.set(count.get() + 1));
    crate::memory::relieve_allocator_pressure();
}

#[derive(Serialize)]
struct GraphPage {
    offset: i64,
    limit: Option<i64>,
    total_nodes: usize,
    total_edges: usize,
    has_more: bool,
}

#[derive(Serialize)]
struct GraphPayload<'a, E> {
    nodes: &'a [VizNode],
    edges: E,
    communities: &'a [VizCommunity],
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<GraphPage>,
}

fn js_slice_bounds(len: usize, start: i64, end: Option<i64>) -> (usize, usize) {
    let len_i = len as i64;
    let norm = |v: i64| -> i64 {
        if v < 0 {
            (len_i + v).max(0)
        } else {
            v.min(len_i)
        }
    };
    let s = norm(start);
    let e = end.map(norm).unwrap_or(len_i);
    if e <= s {
        (s as usize, s as usize)
    } else {
        (s as usize, e as usize)
    }
}

#[cfg(test)]
thread_local! {
    static GRAPH_BODY_SERIALIZATIONS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn graph_body_serializations() -> u64 {
    GRAPH_BODY_SERIALIZATIONS.with(std::cell::Cell::get)
}

fn build_graph_json_body(graph: &GraphResult, params: &GraphParams) -> Vec<u8> {
    #[cfg(test)]
    GRAPH_BODY_SERIALIZATIONS.with(|count| count.set(count.get() + 1));
    let paginate = params.offset.is_some() || params.limit.is_some();
    if !paginate {
        let payload = GraphPayload {
            nodes: &graph.nodes,
            edges: &graph.edges,
            communities: &graph.communities,
            page: None,
        };
        return serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    }
    let offset = params.offset.unwrap_or(0);
    let end = params.limit.map(|limit| offset + limit);
    let (start_idx, end_idx) = js_slice_bounds(graph.nodes.len(), offset, end);
    let page_nodes = &graph.nodes[start_idx..end_idx];
    let page_ids: HashSet<&str> = page_nodes.iter().map(|node| node.id.as_str()).collect();
    // Borrow edges from the cached graph instead of cloning every VizEdge in
    // the page; serialization order and bytes stay identical.
    let page_edges: Vec<&VizEdge> = graph
        .edges
        .iter()
        .filter(|edge| {
            page_ids.contains(edge.source.as_str()) && page_ids.contains(edge.target.as_str())
        })
        .collect();
    let page = GraphPage {
        offset,
        limit: params.limit,
        total_nodes: graph.nodes.len(),
        total_edges: graph.edges.len(),
        has_more: offset + (page_nodes.len() as i64) < graph.nodes.len() as i64,
    };
    let payload = GraphPayload {
        nodes: page_nodes,
        edges: page_edges.as_slice(),
        communities: &graph.communities,
        page: Some(page),
    };
    serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec())
}

// ── /api/projects/graph ──────────────────────────────────────────────────

fn handle_graph(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "Missing ?project= query param");
    };
    let params = match parse_graph_params(request) {
        Ok(params) => params,
        Err(error) => return json_error(400, &error),
    };
    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => return resolve_failure_response(failure, "Graph build failed", false),
    };
    let version = compute_store_cache_version(&resolved.runtime.db_path, &resolved.store);
    let scope = format!("graph|{}", resolved.runtime.root);
    let opts = graph_options(&params, params.include_bottlenecks);
    let graph_result_key = version
        .as_deref()
        .map(|version| graph_result_cache_key(&resolved.runtime.root, version, &opts));
    let body_key = graph_result_key
        .as_deref()
        .map(|key| graph_body_cache_key(key, &params));
    let now = now_ms();
    if let Some(entry) = get_cached_graph_body(body_key.as_deref(), now) {
        return send_cached_entry(request, &entry, true);
    }

    let (graph, graph_rebuilt) = match obtain_graph(
        &resolved.store,
        &resolved.runtime.root,
        version.as_deref(),
        &opts,
    ) {
        Ok(graph) => graph,
        Err(message) => {
            return json_error(500, &err_message(message, "Graph build failed"));
        }
    };
    let body = build_graph_json_body(&graph, &params);
    let entry = create_response_entry(
        body,
        "application/json",
        Vec::new(),
        &scope,
        version.as_deref().unwrap_or("bypass"),
        GRAPH_CACHE_TTL_MS,
        now,
    );
    set_cached_graph_body(body_key.as_deref(), Arc::clone(&entry), now);
    let response = send_cached_entry(request, &entry, false);
    maybe_relieve_graph_allocator(entry.bytes, graph_rebuilt);
    response
}

// ── /api/projects/graph/html ─────────────────────────────────────────────

fn handle_graph_html(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return HttpResponse::text(400, "text/plain", "Missing ?project= query param");
    };
    let params = match parse_graph_params(request) {
        Ok(params) => params,
        Err(error) => return HttpResponse::text(400, "text/plain", error),
    };
    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => return resolve_failure_response(failure, "Graph build failed", true),
    };
    let embedded = request.query_param("embedded") == Some("true");
    let theme = request.query_param("theme").unwrap_or("dark");
    let version = compute_store_cache_version(&resolved.runtime.db_path, &resolved.store);
    let scope = format!("graph-html|{}", resolved.runtime.root);
    let key = version.as_deref().map(|version| {
        graph_cache_key(
            "graph-html",
            project,
            version,
            &params,
            &[json!(embedded), json!(theme)],
        )
    });
    let now = now_ms();
    if let Some(key) = &key {
        let cached = rest_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key, now);
        if let Some(entry) = cached {
            return send_cached_entry(request, &entry, true);
        }
    }

    let opts = graph_options(&params, false);
    let (graph, graph_rebuilt) = match obtain_graph(
        &resolved.store,
        &resolved.runtime.root,
        version.as_deref(),
        &opts,
    ) {
        Ok(graph) => graph,
        Err(message) => {
            return HttpResponse::text(
                500,
                "text/plain",
                err_message(message, "Graph build failed"),
            );
        }
    };
    let mut html = generate_html(&graph, &params.layout, params.highlight_depth);
    if embedded {
        let (bg, text_color) = if theme == "light" {
            ("#f0f0f0", "#333")
        } else {
            ("#1c1c1e", "#ccc")
        };
        let embedded_css = format!(
            "<style>\n                body {{ background: {bg} !important; }}\n                #controls {{ display: none !important; }}\n                #stats {{ display: none !important; }}\n                .node text {{ fill: {text_color} !important; }}\n              </style>"
        );
        html = html.replacen("</head>", &format!("{embedded_css}</head>"), 1);
    }
    let headers = vec![
        ("X-Graph-Nodes".to_string(), graph.nodes.len().to_string()),
        ("X-Graph-Edges".to_string(), graph.edges.len().to_string()),
        (
            "X-Graph-Communities".to_string(),
            graph.communities.len().to_string(),
        ),
    ];
    let entry = create_response_entry(
        html.into_bytes(),
        "text/html",
        headers,
        &scope,
        version.as_deref().unwrap_or("bypass"),
        GRAPH_CACHE_TTL_MS,
        now,
    );
    if let Some(key) = key {
        rest_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set(key, Arc::clone(&entry), now);
    }
    let response = send_cached_entry(request, &entry, false);
    maybe_relieve_graph_allocator(entry.bytes, graph_rebuilt);
    response
}

// ── /api/projects/smells ─────────────────────────────────────────────────

struct SmellsQuery {
    category: Option<Vec<String>>,
    priority_threshold: Option<String>,
    limit: i64,
}

fn parse_smells_query(request: &HttpRequest) -> Result<SmellsQuery, String> {
    let priority_threshold = request
        .query_param("priority_threshold")
        .map(str::to_string);
    if let Some(priority) = &priority_threshold {
        if !matches!(priority.as_str(), "high" | "medium" | "low") {
            return Err("Invalid priority_threshold (high|medium|low)".to_string());
        }
    }
    let category = request
        .query_param("category")
        .filter(|raw| !raw.is_empty())
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect::<Vec<String>>()
        });
    let limit = parse_clamped_limit(request.query_param("limit"), 500, 2000);
    Ok(SmellsQuery {
        category,
        priority_threshold,
        limit,
    })
}

#[derive(Serialize)]
struct SmellsPayload<'a> {
    files_scanned: i64,
    findings: &'a [Value],
    summary: &'a Map<String, Value>,
    total: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    offset: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    has_more: Option<bool>,
}

fn handle_smells(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "Missing ?project= query param");
    };
    let query = match parse_smells_query(request) {
        Ok(query) => query,
        Err(error) => return json_error(400, &error),
    };
    let offset = match parse_strict_int(request, "offset", Some(MAX_PAGINATION_OFFSET)) {
        Ok(value) => value.unwrap_or(0),
        Err(error) => return json_error(400, &error),
    };
    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => {
            return resolve_failure_response(failure, "Failed to scan code smells", false)
        }
    };
    let version = compute_store_cache_version(&resolved.runtime.db_path, &resolved.store);
    let scope = format!("smells|{}", resolved.runtime.root);
    let key = version.as_deref().map(|version| {
        let key_params = json!([
            match &query.category {
                Some(list) => json!(list),
                None => Value::Null,
            },
            match &query.priority_threshold {
                Some(value) => json!(value),
                None => Value::Null,
            },
            query.limit,
            offset,
        ]);
        format!("smells|{project}|{version}|{key_params}")
    });
    let now = now_ms();
    if let Some(key) = &key {
        let cached = rest_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key, now);
        if let Some(entry) = cached {
            return send_cached_entry(request, &entry, true);
        }
    }

    let categories: HashSet<String> = match &query.category {
        Some(list) => list.iter().cloned().collect(),
        None => [
            "todo_comment",
            "empty_function",
            "hardcoded_value",
            "debug_artifact",
        ]
        .iter()
        .map(|item| (*item).to_string())
        .collect(),
    };
    let threshold = query.priority_threshold.as_deref().unwrap_or("low");
    let scan = match scan_code_smells_full(
        Path::new(project),
        &resolved.store,
        &categories,
        threshold,
        false,
        None,
        None,
    ) {
        Ok(scan) => scan,
        Err(error) => {
            let message = error.to_string();
            let status = if message.contains("Invalid priority_threshold") {
                400
            } else {
                500
            };
            return json_error(status, &err_message(message, "Failed to scan code smells"));
        }
    };

    let total = scan.total;
    let scanner_limit = offset
        .saturating_add(query.limit)
        .min(MAX_PAGINATION_OFFSET) as usize;
    let limited_end = scanner_limit.min(scan.findings.len());
    let limited = &scan.findings[..limited_end];
    let findings: Vec<Value> = if offset > 0 {
        let start = (offset as usize).min(limited.len());
        let end = (offset as usize)
            .saturating_add(query.limit as usize)
            .min(limited.len());
        let end = end.max(start);
        limited[start..end].to_vec()
    } else {
        limited.to_vec()
    };
    let has_more = offset > 0;
    let payload = SmellsPayload {
        files_scanned: scan.files_scanned,
        findings: &findings,
        summary: &scan.summary,
        total,
        offset: if has_more { Some(offset) } else { None },
        limit: if has_more { Some(query.limit) } else { None },
        has_more: if has_more {
            Some(offset + (findings.len() as i64) < total)
        } else {
            None
        },
    };
    let body = match serde_json::to_vec(&payload) {
        Ok(body) => body,
        Err(error) => {
            return json_error(
                500,
                &err_message(error.to_string(), "Failed to scan code smells"),
            )
        }
    };
    let entry = create_response_entry(
        body,
        "application/json",
        vec![("X-Total-Count".to_string(), total.to_string())],
        &scope,
        version.as_deref().unwrap_or("bypass"),
        SMELLS_CACHE_TTL_MS,
        now,
    );
    if let Some(key) = key {
        rest_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set(key, Arc::clone(&entry), now);
    }
    send_cached_entry(request, &entry, false)
}

// ── /api/projects/graph-stats ────────────────────────────────────────────

#[derive(Serialize)]
struct KindCount {
    kind: Option<String>,
    count: i64,
}

#[derive(Serialize)]
struct EdgeTypeCount {
    #[serde(rename = "type")]
    edge_type: String,
    count: i64,
}

#[derive(Serialize)]
struct GraphStatsPayload {
    #[serde(rename = "totalSymbols")]
    total_symbols: i64,
    #[serde(rename = "totalEdges")]
    total_edges: i64,
    #[serde(rename = "isolatedCount")]
    isolated_count: i64,
    #[serde(rename = "kindBreakdown")]
    kind_breakdown: Vec<KindCount>,
    #[serde(rename = "edgeBreakdown")]
    edge_breakdown: Vec<EdgeTypeCount>,
}

fn handle_graph_stats(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "Missing ?project= query param");
    };
    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => return resolve_failure_response(failure, "Query failed", false),
    };
    let conn = resolved.store.connection();
    let result = (|| -> Result<GraphStatsPayload, rusqlite::Error> {
        let total_symbols: i64 =
            conn.query_row("SELECT COUNT(*) as c FROM symbols", [], |row| row.get(0))?;
        let total_edges: i64 =
            conn.query_row("SELECT COUNT(*) as c FROM edges", [], |row| row.get(0))?;
        let isolated_count: i64 = conn.query_row(
            "SELECT COUNT(*) as c FROM symbols s \
             WHERE NOT EXISTS ( \
               SELECT 1 FROM nodes n \
               JOIN edges e ON e.source_node_id = n.id OR e.target_node_id = n.id \
               WHERE n.node_type = 'symbol' AND n.ref_id = s.id \
             )",
            [],
            |row| row.get(0),
        )?;
        let kind_breakdown = {
            let mut stmt = conn.prepare(
                "SELECT kind, COUNT(*) as count FROM symbols GROUP BY kind ORDER BY count DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(KindCount {
                    kind: row.get(0)?,
                    count: row.get(1)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let edge_breakdown = {
            let mut stmt = conn.prepare(
                "SELECT et.name as type, COUNT(*) as count \
                 FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
                 GROUP BY et.name ORDER BY count DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(EdgeTypeCount {
                    edge_type: row.get(0)?,
                    count: row.get(1)?,
                })
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        Ok(GraphStatsPayload {
            total_symbols,
            total_edges,
            isolated_count,
            kind_breakdown,
            edge_breakdown,
        })
    })();
    match result {
        Ok(payload) => HttpResponse::json_serialize(200, &payload),
        Err(error) => json_error(500, &err_message(error.to_string(), "Query failed")),
    }
}

// ── /api/projects/stats ──────────────────────────────────────────────────

#[derive(Serialize)]
struct TruncationInfo {
    found: i64,
    limit: i64,
}

#[derive(Serialize)]
struct StatsPayload {
    files: i64,
    symbols: i64,
    edges: i64,
    #[serde(rename = "lastIndexed")]
    last_indexed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    truncated: Option<TruncationInfo>,
}

fn read_index_truncation(store: &Store) -> Option<TruncationInfo> {
    let flag = store.get_repo_metadata("index_truncated").ok()??;
    let found = store
        .get_repo_metadata("index_truncated_found")
        .ok()
        .flatten()
        .and_then(|raw| js_parse_int(&raw));
    let limit = store
        .get_repo_metadata("index_truncated_limit")
        .ok()
        .flatten()
        .and_then(|raw| js_parse_int(&raw));
    let (Some(found), Some(limit)) = (found, limit) else {
        return None;
    };
    if !found.is_finite() || !limit.is_finite() || limit <= 0.0 || found <= limit {
        return None;
    }
    if flag != "1" && flag != "0" {
        return None;
    }
    Some(TruncationInfo {
        found: found as i64,
        limit: limit as i64,
    })
}

fn handle_stats(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "Missing ?project= query param");
    };
    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => return resolve_failure_response(failure, "Failed to get stats", false),
    };
    let conn = resolved.store.connection();
    let result = (|| -> Result<StatsPayload, rusqlite::Error> {
        let files: i64 = conn.query_row("SELECT COUNT(*) as c FROM files", [], |row| row.get(0))?;
        let symbols: i64 =
            conn.query_row("SELECT COUNT(*) as c FROM symbols", [], |row| row.get(0))?;
        let edges: i64 = conn.query_row("SELECT COUNT(*) as c FROM edges", [], |row| row.get(0))?;
        let last_row: Option<Option<String>> = conn
            .query_row("SELECT MAX(indexed_at) as t FROM files", [], |row| {
                row.get(0)
            })
            .optional()?;
        let last_indexed = sqlite_utc_to_iso(last_row.flatten().as_deref());
        let truncated = read_index_truncation(&resolved.store);
        Ok(StatsPayload {
            files,
            symbols,
            edges,
            last_indexed,
            truncated,
        })
    })();
    match result {
        Ok(payload) => HttpResponse::json_serialize(200, &payload),
        Err(error) => json_error(500, &err_message(error.to_string(), "Failed to get stats")),
    }
}

// ── /api/projects/files ──────────────────────────────────────────────────

const CODE_FILTER: &str = "\
    AND f.path NOT LIKE '%.md'
    AND f.path NOT LIKE '%.json'
    AND f.path NOT LIKE '%.yaml'
    AND f.path NOT LIKE '%.yml'
    AND f.path NOT LIKE '%.toml'
    AND f.path NOT LIKE '%.txt'
    AND f.path NOT LIKE '%.css'
    AND f.path NOT LIKE '%.html'
    AND f.path NOT LIKE '%.svg'
    AND f.path NOT LIKE '%.lock'
    AND f.path NOT LIKE '%.env%'
    AND f.path NOT LIKE '%package.json'
    AND f.path NOT LIKE '%tsconfig%'
";

#[derive(Serialize)]
struct ProjectFileRow {
    path: String,
    symbols: i64,
    edges: i64,
}

#[derive(Serialize)]
struct ProjectFilesPayload {
    files: Vec<ProjectFileRow>,
    sort: String,
}

fn handle_files(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "Missing ?project= query param");
    };
    let sort_by = request.query_param("sort").unwrap_or("symbols").to_string();
    let limit = parse_limit_or_null(request.query_param("limit"), "30", 100);
    let scope = request
        .query_param("scope")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("");
    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => return resolve_failure_response(failure, "Query failed", false),
    };

    let mut scope_filter = String::new();
    let mut scope_params: Vec<SqlValue> = Vec::new();
    if !scope.is_empty() {
        if scope.contains('*') {
            scope_filter = "AND f.path LIKE ?".to_string();
            scope_params.push(SqlValue::Text(scope.replace('*', "%")));
        } else if scope.ends_with('/') {
            scope_filter = "AND f.path LIKE ?".to_string();
            scope_params.push(SqlValue::Text(format!("%{scope}%")));
        } else {
            scope_filter = "AND (f.path LIKE ? OR f.path LIKE ?)".to_string();
            scope_params.push(SqlValue::Text(format!("%/{scope}%")));
            scope_params.push(SqlValue::Text(format!("%{scope}/%")));
        }
    }

    let sql = if sort_by == "isolated" {
        format!(
            "SELECT f.path, COUNT(DISTINCT s.id) as symbols, 0 as edges \
             FROM files f \
             JOIN symbols s ON s.file_id = f.id \
             LEFT JOIN nodes n ON n.ref_id = s.id AND n.node_type = 'symbol' \
             LEFT JOIN edges e_out ON e_out.source_node_id = n.id \
             LEFT JOIN edges e_in ON e_in.target_node_id = n.id \
             WHERE e_out.id IS NULL AND e_in.id IS NULL \
             {CODE_FILTER} {scope_filter} \
             GROUP BY f.id \
             HAVING symbols > 0 \
             ORDER BY symbols DESC \
             LIMIT ?"
        )
    } else if sort_by == "edges" {
        format!(
            "SELECT f.path, COUNT(DISTINCT s.id) as symbols, COUNT(DISTINCT e.id) as edges \
             FROM files f \
             JOIN symbols s ON s.file_id = f.id \
             LEFT JOIN nodes n ON n.ref_id = s.id AND n.node_type = 'symbol' \
             LEFT JOIN edges e ON e.source_node_id = n.id OR e.target_node_id = n.id \
             WHERE 1=1 {CODE_FILTER} {scope_filter} \
             GROUP BY f.id \
             ORDER BY edges DESC \
             LIMIT ?"
        )
    } else if sort_by == "recent" {
        format!(
            "SELECT f.path, COUNT(DISTINCT s.id) as symbols, 0 as edges \
             FROM files f \
             LEFT JOIN symbols s ON s.file_id = f.id \
             WHERE 1=1 {CODE_FILTER} {scope_filter} \
             GROUP BY f.id \
             ORDER BY f.mtime_ms DESC NULLS LAST \
             LIMIT ?"
        )
    } else {
        format!(
            "SELECT f.path, COUNT(DISTINCT s.id) as symbols, 0 as edges \
             FROM files f \
             LEFT JOIN symbols s ON s.file_id = f.id \
             WHERE 1=1 {CODE_FILTER} {scope_filter} \
             GROUP BY f.id \
             ORDER BY symbols DESC \
             LIMIT ?"
        )
    };
    scope_params.push(match limit {
        Some(value) => SqlValue::Integer(value),
        None => SqlValue::Null,
    });

    let conn = resolved.store.connection();
    let result = (|| -> Result<Vec<ProjectFileRow>, rusqlite::Error> {
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(scope_params.iter()), |row| {
            Ok(ProjectFileRow {
                path: row.get(0)?,
                symbols: row.get(1)?,
                edges: row.get(2)?,
            })
        })?;
        rows.collect()
    })();
    match result {
        Ok(files) => HttpResponse::json_serialize(
            200,
            &ProjectFilesPayload {
                files,
                sort: sort_by,
            },
        ),
        Err(error) => json_error(500, &err_message(error.to_string(), "Query failed")),
    }
}

// ── /api/projects/security ───────────────────────────────────────────────

struct SecurityQuery {
    rules: Vec<String>,
    severity_threshold: Option<String>,
    include_low_confidence: bool,
    limit: i64,
}

fn parse_security_query(request: &HttpRequest) -> Result<SecurityQuery, String> {
    let severity_threshold = request
        .query_param("severity_threshold")
        .map(str::to_string);
    if let Some(severity) = &severity_threshold {
        if !matches!(severity.as_str(), "critical" | "high" | "medium" | "low") {
            return Err("Invalid severity_threshold (critical|high|medium|low)".to_string());
        }
    }
    let flag = request.query_param("include_low_confidence");
    let include_low_confidence = flag == Some("1") || flag == Some("true");
    let rules_param = request.query_param("rules").unwrap_or("all").trim();
    let rules: Vec<String> = if rules_param == "all" || rules_param.is_empty() {
        vec!["all".to_string()]
    } else {
        rules_param
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect()
    };
    if rules.is_empty() {
        return Err("No valid rules specified".to_string());
    }
    let limit = parse_clamped_limit(request.query_param("limit"), 500, 2000);
    Ok(SecurityQuery {
        rules,
        severity_threshold,
        include_low_confidence,
        limit,
    })
}

#[derive(Serialize)]
struct SecurityPayload {
    files_scanned: usize,
    findings: Vec<crate::analysis_security::SecurityFinding>,
    summary: crate::analysis_security::SeveritySummary,
    suppressed_low_confidence: usize,
}

fn handle_security(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "Missing ?project= query param");
    };
    let resolved = match open_project(state, project) {
        Ok(resolved) => resolved,
        Err(failure) => return resolve_failure_response(failure, "Failed to scan security", false),
    };
    let query = match parse_security_query(request) {
        Ok(query) => query,
        Err(error) => return json_error(400, &error),
    };
    let result = scan_security(
        &resolved.store,
        Path::new(project),
        &query.rules,
        query.severity_threshold.as_deref(),
        query.include_low_confidence,
    );
    match result {
        Ok(mut scan) => {
            let keep = (query.limit as usize).min(scan.findings.len());
            scan.findings.truncate(keep);
            HttpResponse::json_serialize(
                200,
                &SecurityPayload {
                    files_scanned: scan.files_scanned,
                    findings: scan.findings,
                    summary: scan.summary,
                    suppressed_low_confidence: scan.suppressed_low_confidence,
                },
            )
        }
        Err(message) => json_error(500, &err_message(message, "Failed to scan security")),
    }
}

// ── /api/projects/coverage ───────────────────────────────────────────────

const COVERAGE_CACHE_TTL_MS: u64 = 60_000;
const COVERAGE_CACHE_MAX_ENTRIES: usize = 64;

struct CoverageCacheEntry {
    cached_at: u64,
    data: MergedCoverage,
}

fn coverage_cache() -> &'static Mutex<HashMap<String, CoverageCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CoverageCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn coverage_entry_expired(entry: &CoverageCacheEntry, now: u64) -> bool {
    now.saturating_sub(entry.cached_at) > COVERAGE_CACHE_TTL_MS
}

fn get_cached_coverage(project_root: &str, now: u64) -> Option<MergedCoverage> {
    let mut guard = coverage_cache().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get(project_root)?;
    if coverage_entry_expired(entry, now) {
        guard.remove(project_root);
        return None;
    }
    Some(entry.data.clone())
}

fn set_cached_coverage(project_root: &str, data: &MergedCoverage, now: u64) {
    let mut guard = coverage_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|_, entry| !coverage_entry_expired(entry, now));
    guard.remove(project_root);
    while guard.len() >= COVERAGE_CACHE_MAX_ENTRIES {
        let Some(oldest) = guard
            .iter()
            .min_by_key(|(_, entry)| entry.cached_at)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        guard.remove(&oldest);
    }
    guard.insert(
        project_root.to_string(),
        CoverageCacheEntry {
            cached_at: now,
            data: data.clone(),
        },
    );
}

#[derive(Serialize)]
struct CoveragePayload<'a> {
    coverage: &'a CoverageSummary,
    gaps: &'a [CoverageGap],
    unknown: &'a [UnknownPackage],
}

fn handle_coverage(request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "Missing ?project= query param");
    };
    let limit: Option<i64> = request
        .query_param("limit")
        .map(|raw| match js_parse_int(raw) {
            Some(value) if value.is_finite() => value.clamp(0.0, 2000.0) as i64,
            _ => 500,
        });
    let now = now_ms();
    let merged = match get_cached_coverage(project, now) {
        Some(cached) => cached,
        None => {
            let computed = detect_coverage_recursive(Path::new(project));
            set_cached_coverage(project, &computed, now);
            computed
        }
    };
    let cap = limit.map(|value| value.max(0) as usize);
    let gaps: &[CoverageGap] = match cap {
        Some(cap) => &merged.gaps[..cap.min(merged.gaps.len())],
        None => &merged.gaps,
    };
    let unknown: &[UnknownPackage] = match cap {
        Some(cap) => &merged.unknown[..cap.min(merged.unknown.len())],
        None => &merged.unknown,
    };
    HttpResponse::json_serialize(
        200,
        &CoveragePayload {
            coverage: &merged.coverage,
            gaps,
            unknown,
        },
    )
}

// ── /api/projects/full-stats ─────────────────────────────────────────────

const FULL_STATS_CACHE_TTL_MS: u64 = 30_000;
const FULL_STATS_MAX_ENTRIES: usize = 32;
const FULL_STATS_MAX_BYTES: usize = 8 * 1024 * 1024;
const FULL_STATS_MAX_ENTRY_BYTES: usize = 4 * 1024 * 1024;
const TOOLS_WINDOW_MS: i64 = 86_400_000;

#[derive(Serialize)]
struct IndexSection {
    files: i64,
    symbols: i64,
    edges: i64,
    resolution_tiers: Map<String, Value>,
    last_indexed: Option<String>,
    #[serde(serialize_with = "serialize_opt_f64_js")]
    dependency_coverage_pct: Option<f64>,
}

#[derive(Serialize)]
struct ToolStat {
    tool: String,
    count: usize,
    median_ms: i64,
    p95_ms: i64,
}

#[derive(Serialize)]
struct ToolsSection {
    window_ms: i64,
    total_calls: usize,
    per_tool: Vec<ToolStat>,
}

#[derive(Serialize)]
struct TopLinkedDecision {
    id: i64,
    title: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    references: i64,
}

#[derive(Serialize)]
struct DecisionsSection {
    total: i64,
    by_type: Map<String, Value>,
    confidence_histogram: Option<Map<String, Value>>,
    top_linked: Vec<TopLinkedDecision>,
}

#[derive(Serialize)]
struct PerformanceSection {
    #[serde(serialize_with = "serialize_opt_f64_js")]
    embedding_cache_hit_rate: Option<f64>,
    search_latency_p50_ms: Option<i64>,
    search_latency_p95_ms: Option<i64>,
    #[serde(serialize_with = "serialize_opt_f64_js")]
    indexer_throughput_files_per_sec: Option<f64>,
    notes: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SubprojectInfo {
    name: String,
    repo_root: String,
    service_count: i64,
    endpoint_count: i64,
    link_health: String,
}

#[derive(Serialize)]
struct SubprojectsSection {
    count: usize,
    items: Vec<SubprojectInfo>,
}

#[derive(Serialize)]
struct ComplexityHotspot {
    name: Option<String>,
    file: Option<String>,
    line: i64,
    cyclomatic: i64,
}

#[derive(Serialize)]
struct QualitySection {
    dead_exports: Option<i64>,
    untested_symbols: Option<i64>,
    complexity_hotspots: Vec<ComplexityHotspot>,
}

#[derive(Serialize)]
struct LanguageCount {
    language: String,
    files: i64,
}

#[derive(Serialize)]
struct LargestFile {
    path: String,
    symbols: i64,
}

#[derive(Serialize)]
struct FrameworkCount {
    framework: String,
    files: i64,
}

#[derive(Serialize)]
struct ContentSection {
    languages: Vec<LanguageCount>,
    largest_files: Vec<LargestFile>,
    frameworks: Vec<FrameworkCount>,
}

#[derive(Serialize)]
struct ProjectStatsPayload<'a> {
    project: &'a str,
    generated_at: String,
    index: Option<IndexSection>,
    tools: Option<ToolsSection>,
    decisions: Option<DecisionsSection>,
    performance: Option<PerformanceSection>,
    subprojects: Option<SubprojectsSection>,
    quality: Option<QualitySection>,
    content: Option<ContentSection>,
}

struct FullStatsCacheEntry {
    expires_at: u64,
    body: Vec<u8>,
}

fn full_stats_cache() -> &'static Mutex<Vec<(String, FullStatsCacheEntry)>> {
    static CACHE: OnceLock<Mutex<Vec<(String, FullStatsCacheEntry)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Vec::new()))
}

fn full_stats_total_bytes(entries: &[(String, FullStatsCacheEntry)]) -> usize {
    entries.iter().map(|(_, entry)| entry.body.len()).sum()
}

fn purge_expired_full_stats(entries: &mut Vec<(String, FullStatsCacheEntry)>, now: u64) {
    entries.retain(|(_, entry)| entry.expires_at > now);
}

fn get_cached_full_stats(project: &str, now: u64) -> Option<Vec<u8>> {
    let mut guard = full_stats_cache().lock().unwrap_or_else(|e| e.into_inner());
    purge_expired_full_stats(&mut guard, now);
    let pos = guard.iter().position(|(key, _)| key == project)?;
    let (key, entry) = guard.remove(pos);
    let body = entry.body.clone();
    guard.push((key, entry));
    Some(body)
}

fn set_cached_full_stats(project: &str, body: &[u8], now: u64) {
    if body.len() > FULL_STATS_MAX_ENTRY_BYTES || body.len() > FULL_STATS_MAX_BYTES {
        return;
    }
    let mut guard = full_stats_cache().lock().unwrap_or_else(|e| e.into_inner());
    purge_expired_full_stats(&mut guard, now);
    if let Some(pos) = guard.iter().position(|(key, _)| key == project) {
        guard.remove(pos);
    }
    while !guard.is_empty()
        && (guard.len() + 1 > FULL_STATS_MAX_ENTRIES
            || full_stats_total_bytes(&guard) + body.len() > FULL_STATS_MAX_BYTES)
    {
        guard.remove(0);
    }
    guard.push((
        project.to_string(),
        FullStatsCacheEntry {
            expires_at: now + FULL_STATS_CACHE_TTL_MS,
            body: body.to_vec(),
        },
    ));
}

struct RegistryEntryLite {
    db_path: String,
}

fn find_registry_entry(data_dir: &Path, project_root: &str) -> Option<RegistryEntryLite> {
    let raw = fs::read_to_string(data_dir.join("registry.json")).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    if value.get("version").and_then(Value::as_i64) != Some(1) {
        return None;
    }
    let projects = value.get("projects")?.as_object()?;
    for entry in projects.values() {
        if entry.get("root").and_then(Value::as_str) == Some(project_root) {
            let db_path = entry.get("dbPath").and_then(Value::as_str)?;
            return Some(RegistryEntryLite {
                db_path: db_path.to_string(),
            });
        }
    }
    None
}

fn compute_index(conn: &Connection) -> Result<IndexSection, rusqlite::Error> {
    let files: i64 = conn.query_row(
        "SELECT COUNT(*) AS c FROM files WHERE status = 'ok'",
        [],
        |row| row.get(0),
    )?;
    let symbols: i64 = conn.query_row("SELECT COUNT(*) AS c FROM symbols", [], |row| row.get(0))?;
    let edges: i64 = conn.query_row("SELECT COUNT(*) AS c FROM edges", [], |row| row.get(0))?;

    let mut resolution_tiers: Map<String, Value> = Map::new();
    {
        let mut stmt = conn.prepare(
            "SELECT resolution_tier AS tier, COUNT(*) AS c FROM edges GROUP BY resolution_tier",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (tier, count) = row?;
            resolution_tiers.insert(tier, json!(count));
        }
    }

    let last: Option<String> = conn
        .query_row("SELECT MAX(indexed_at) AS t FROM files", [], |row| {
            row.get(0)
        })
        .optional()?
        .flatten();
    let last_indexed = sqlite_utc_to_iso(last.as_deref());

    let dependency_coverage_pct = if edges > 0 {
        let unresolved = resolution_tiers
            .get("text_matched")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let resolved = edges as f64 - unresolved;
        Some(round_10((resolved / edges as f64) * 1000.0))
    } else {
        None
    };

    Ok(IndexSection {
        files,
        symbols,
        edges,
        resolution_tiers,
        last_indexed,
        dependency_coverage_pct,
    })
}

struct ActivityEntry {
    ts: i64,
    tool: String,
    latency_ms: Option<i64>,
}

fn read_activity_entries(
    data_dir: &Path,
    project_root: &str,
    start_ms: i64,
    end_ms: i64,
) -> Vec<ActivityEntry> {
    let path = data_dir.join("activity.db");
    if !path.exists() {
        return Vec::new();
    }
    let Ok(conn) = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT ts, tool, latency_ms FROM journal_entries \
         WHERE project = ?1 AND ts >= ?2 AND ts <= ?3 ORDER BY ts ASC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![project_root, start_ms, end_ms], |row| {
        Ok(ActivityEntry {
            ts: row.get(0)?,
            tool: row.get(1)?,
            latency_ms: row.get(2)?,
        })
    }) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok).collect()
}

fn quantile(sorted: &[f64], q: f64) -> i64 {
    if sorted.is_empty() {
        return 0;
    }
    if sorted.len() == 1 {
        return js_round(sorted[0]) as i64;
    }
    let pos = (sorted.len() - 1) as f64 * q;
    let base = pos.floor() as usize;
    let rest = pos - base as f64;
    if base + 1 < sorted.len() {
        js_round(sorted[base] + rest * (sorted[base + 1] - sorted[base])) as i64
    } else {
        js_round(sorted[base]) as i64
    }
}

fn compute_tools(entries: &[ActivityEntry], window_ms: i64) -> ToolsSection {
    let now = now_ms() as i64;
    let cutoff = now - window_ms;
    let windowed: Vec<&ActivityEntry> = entries.iter().filter(|entry| entry.ts >= cutoff).collect();
    let mut per_tool: Vec<(String, Vec<f64>)> = Vec::new();
    for entry in &windowed {
        let latency = match entry.latency_ms {
            Some(value) if value >= 0 => value as f64,
            _ => 0.0,
        };
        if let Some((_, list)) = per_tool.iter_mut().find(|(tool, _)| *tool == entry.tool) {
            list.push(latency);
        } else {
            per_tool.push((entry.tool.clone(), vec![latency]));
        }
    }
    let mut stats: Vec<ToolStat> = per_tool
        .into_iter()
        .map(|(tool, latencies)| {
            let mut sorted = latencies.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            ToolStat {
                tool,
                count: latencies.len(),
                median_ms: quantile(&sorted, 0.5),
                p95_ms: quantile(&sorted, 0.95),
            }
        })
        .collect();
    stats.sort_by_key(|a| std::cmp::Reverse(a.count));
    ToolsSection {
        window_ms,
        total_calls: windowed.len(),
        per_tool: stats,
    }
}

fn compute_performance(
    conn: &Connection,
    entries: &[ActivityEntry],
) -> Result<PerformanceSection, rusqlite::Error> {
    let notes = vec!["embedding_cache_hit_rate is not recorded yet (TODO)".to_string()];
    let mut search_latencies: Vec<f64> = entries
        .iter()
        .filter(|entry| entry.tool == "search")
        .filter_map(|entry| entry.latency_ms)
        .filter(|value| *value >= 0)
        .map(|value| value as f64)
        .collect();
    search_latencies.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let (search_latency_p50_ms, search_latency_p95_ms) = if search_latencies.is_empty() {
        (None, None)
    } else {
        (
            Some(quantile(&search_latencies, 0.5)),
            Some(quantile(&search_latencies, 0.95)),
        )
    };

    let mut indexer_throughput_files_per_sec: Option<f64> = None;
    let row: Result<(Option<String>, Option<String>, i64), rusqlite::Error> = conn.query_row(
        "SELECT MIN(indexed_at) AS lo, MAX(indexed_at) AS hi, COUNT(*) AS c \
         FROM files WHERE indexed_at IS NOT NULL",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    );
    if let Ok((Some(lo), Some(hi), count)) = row {
        if count > 0 {
            if let (Some(lo_ms), Some(hi_ms)) = (parse_zoned_ms(&lo), parse_zoned_ms(&hi)) {
                let diff = (hi_ms as f64 - lo_ms as f64) / 1000.0;
                let rounded = js_round(diff);
                if rounded.is_finite() {
                    let seconds = rounded.max(1.0);
                    if seconds > 0.0 {
                        indexer_throughput_files_per_sec =
                            Some(js_round((count as f64 / seconds) * 100.0) / 100.0);
                    }
                }
            }
        }
    }

    Ok(PerformanceSection {
        embedding_cache_hit_rate: None,
        search_latency_p50_ms,
        search_latency_p95_ms,
        indexer_throughput_files_per_sec,
        notes,
    })
}

fn compute_decisions(data_dir: &Path, project_root: &str) -> Result<DecisionsSection, String> {
    let path = data_dir.join("decisions.db");
    if !path.exists() {
        return Ok(DecisionsSection {
            total: 0,
            by_type: Map::new(),
            confidence_histogram: None,
            top_linked: Vec::new(),
        });
    }
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;

    let total: i64 = conn
        .query_row(
            "SELECT COUNT(*) AS c FROM decisions WHERE project_root = ?1",
            [project_root],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;

    let mut by_type: Map<String, Value> = Map::new();
    if let Ok(mut stmt) = conn
        .prepare("SELECT type, COUNT(*) AS c FROM decisions WHERE project_root = ?1 GROUP BY type")
    {
        if let Ok(rows) = stmt.query_map([project_root], |row| {
            Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?))
        }) {
            for row in rows.flatten() {
                by_type.insert(row.0.unwrap_or_default(), json!(row.1));
            }
        }
    }

    let mut confidence_histogram: Option<Map<String, Value>> = None;
    let has_confidence = (|| -> Option<bool> {
        let mut stmt = conn.prepare("PRAGMA table_info('decisions')").ok()?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1)).ok()?;
        let names: Vec<String> = rows.flatten().collect();
        Some(names.iter().any(|name| name == "confidence"))
    })()
    .unwrap_or(false);
    if has_confidence {
        let hist: Result<Map<String, Value>, rusqlite::Error> = (|| {
            let mut stmt = conn.prepare(
                "SELECT \
                   CASE \
                     WHEN confidence IS NULL THEN 'unknown' \
                     WHEN confidence < 0.25 THEN '0-25' \
                     WHEN confidence < 0.5  THEN '25-50' \
                     WHEN confidence < 0.75 THEN '50-75' \
                     ELSE '75-100' \
                   END AS bucket, \
                   COUNT(*) AS c \
                 FROM decisions \
                 WHERE project_root = ?1 \
                 GROUP BY bucket",
            )?;
            let rows = stmt.query_map([project_root], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            let mut map = Map::new();
            for row in rows {
                let (bucket, count) = row?;
                map.insert(bucket, json!(count));
            }
            Ok(map)
        })();
        confidence_histogram = hist.ok();
    }

    let top_linked: Vec<TopLinkedDecision> =
        (|| -> Result<Vec<TopLinkedDecision>, rusqlite::Error> {
            let mut stmt = conn.prepare(
                "SELECT d.id AS id, d.title AS title, d.type AS type, \
                    (SELECT COUNT(*) FROM decisions x \
                     WHERE x.project_root = d.project_root \
                       AND x.symbol_id = d.symbol_id \
                       AND x.symbol_id IS NOT NULL) AS references \
             FROM decisions d \
             WHERE d.project_root = ?1 \
               AND d.symbol_id IS NOT NULL \
             ORDER BY references DESC, d.valid_from DESC \
             LIMIT 5",
            )?;
            let rows = stmt.query_map([project_root], |row| {
                Ok(TopLinkedDecision {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    kind: row.get(2)?,
                    references: row.get(3)?,
                })
            })?;
            rows.collect()
        })()
        .unwrap_or_default();

    Ok(DecisionsSection {
        total,
        by_type,
        confidence_histogram,
        top_linked,
    })
}

fn compute_subprojects(data_dir: &Path, project_root: &str) -> Result<SubprojectsSection, String> {
    let path = data_dir.join("topology.db");
    if !path.exists() {
        return Ok(SubprojectsSection {
            count: 0,
            items: Vec::new(),
        });
    }
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let mut table_names: Vec<String> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for row in rows {
            table_names.push(row.map_err(|e| e.to_string())?);
        }
    }
    let mut items: Vec<SubprojectInfo> = Vec::new();
    if table_names.iter().any(|name| name == "subprojects") {
        struct Row {
            name: String,
            repo_root: String,
            service_count: i64,
            endpoint_count: i64,
        }
        let primary = (|| -> Result<Vec<Row>, rusqlite::Error> {
            let mut stmt = conn.prepare(
                "SELECT name, repo_root, \
                        COALESCE((SELECT COUNT(*) FROM services s WHERE s.subproject_id = sp.id), 0) AS service_count, \
                        COALESCE((SELECT COUNT(*) FROM endpoints e WHERE e.subproject_id = sp.id), 0) AS endpoint_count \
                 FROM subprojects sp \
                 WHERE project_root = ?1",
            )?;
            let rows = stmt.query_map([project_root], |row| {
                Ok(Row {
                    name: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    repo_root: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    service_count: row.get(2)?,
                    endpoint_count: row.get(3)?,
                })
            })?;
            rows.collect()
        })();
        let rows = match primary {
            Ok(rows) => rows,
            Err(_) => (|| -> Result<Vec<Row>, rusqlite::Error> {
                let mut stmt = conn
                    .prepare("SELECT name, repo_root FROM subprojects WHERE project_root = ?1")?;
                let rows = stmt.query_map([project_root], |row| {
                    Ok(Row {
                        name: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        repo_root: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        service_count: 0,
                        endpoint_count: 0,
                    })
                })?;
                rows.collect()
            })()
            .unwrap_or_default(),
        };
        for row in rows {
            let link_health = if Path::new(&row.repo_root).exists() {
                "ok"
            } else {
                "missing"
            };
            items.push(SubprojectInfo {
                name: row.name,
                repo_root: row.repo_root,
                service_count: row.service_count,
                endpoint_count: row.endpoint_count,
                link_health: link_health.to_string(),
            });
        }
    }
    let count = items.len();
    Ok(SubprojectsSection { count, items })
}

fn compute_quality(conn: &Connection) -> Result<QualitySection, rusqlite::Error> {
    let dead_exports: Option<i64> = conn
        .query_row(
            "SELECT COUNT(*) AS c FROM symbols \
             WHERE json_extract(metadata, '$.is_exported') = 1 \
               AND name NOT IN ( \
                 SELECT DISTINCT json_each.value \
                 FROM edges, json_each(json_extract(metadata, '$.specifiers')) \
                 WHERE json_extract(metadata, '$.specifiers') IS NOT NULL \
               )",
            [],
            |row| row.get(0),
        )
        .ok();

    let untested_symbols: Option<i64> = conn
        .query_row(
            "SELECT COUNT(*) AS c FROM symbols s \
             WHERE s.kind IN ('function', 'method', 'class') \
               AND s.id NOT IN ( \
                 SELECT DISTINCT n.ref_id FROM nodes n \
                 JOIN edges e ON e.target_node_id = n.id \
                 JOIN nodes ns ON ns.id = e.source_node_id \
                 JOIN symbols src ON src.id = ns.ref_id AND ns.node_type = 'symbol' \
                 JOIN files f ON f.id = src.file_id \
                 WHERE n.node_type = 'symbol' \
                   AND (f.path LIKE '%.test.%' \
                     OR f.path LIKE '%.spec.%' \
                     OR f.path LIKE '%/tests/%' \
                     OR f.path LIKE '%/__tests__/%') \
               )",
            [],
            |row| row.get(0),
        )
        .ok();

    let complexity_hotspots: Vec<ComplexityHotspot> =
        (|| -> Result<Vec<ComplexityHotspot>, rusqlite::Error> {
            let mut stmt = conn.prepare(
                "SELECT s.name AS name, f.path AS file, COALESCE(s.line_start, 0) AS line, \
                    COALESCE(s.cyclomatic, 0) AS cyclomatic \
             FROM symbols s \
             JOIN files f ON f.id = s.file_id \
             WHERE s.cyclomatic IS NOT NULL AND s.cyclomatic > 0 \
             ORDER BY s.cyclomatic DESC \
             LIMIT 10",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(ComplexityHotspot {
                    name: row.get(0)?,
                    file: row.get(1)?,
                    line: row.get(2)?,
                    cyclomatic: row.get(3)?,
                })
            })?;
            rows.collect()
        })()
        .unwrap_or_default();

    Ok(QualitySection {
        dead_exports,
        untested_symbols,
        complexity_hotspots,
    })
}

fn compute_content(conn: &Connection) -> Result<ContentSection, rusqlite::Error> {
    let languages: Vec<LanguageCount> = {
        let mut stmt = conn.prepare(
            "SELECT COALESCE(language, 'unknown') AS language, COUNT(*) AS files \
             FROM files WHERE status = 'ok' \
             GROUP BY language ORDER BY files DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(LanguageCount {
                language: row.get(0)?,
                files: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let largest_files: Vec<LargestFile> = {
        let mut stmt = conn.prepare(
            "SELECT f.path AS path, COUNT(s.id) AS symbols \
             FROM files f \
             LEFT JOIN symbols s ON s.file_id = f.id \
             WHERE f.status = 'ok' \
             GROUP BY f.id \
             ORDER BY symbols DESC \
             LIMIT 10",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(LargestFile {
                path: row.get(0)?,
                symbols: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let frameworks: Vec<FrameworkCount> = {
        let mut stmt = conn.prepare(
            "SELECT COALESCE(framework_role, 'none') AS framework, COUNT(*) AS files \
             FROM files WHERE status = 'ok' \
             GROUP BY framework_role ORDER BY files DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(FrameworkCount {
                framework: row.get(0)?,
                files: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    Ok(ContentSection {
        languages,
        largest_files,
        frameworks,
    })
}

fn build_project_stats(state: &Arc<State>, project: &str) -> Result<Vec<u8>, String> {
    let now = now_ms();
    if let Some(body) = get_cached_full_stats(project, now) {
        return Ok(body);
    }
    let data_dir = state.config.data_dir.clone();

    let db_path = find_registry_entry(&data_dir, project).map(|entry| PathBuf::from(entry.db_path));
    let db: Option<Connection> = db_path.and_then(|path| {
        if !path.exists() {
            return None;
        }
        Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()
    });

    let now_ms_i64 = now as i64;
    let entries =
        read_activity_entries(&data_dir, project, now_ms_i64 - TOOLS_WINDOW_MS, now_ms_i64);

    let index = db.as_ref().and_then(|conn| compute_index(conn).ok());
    let performance = db
        .as_ref()
        .and_then(|conn| compute_performance(conn, &entries).ok());
    let quality = db.as_ref().and_then(|conn| compute_quality(conn).ok());
    let content = db.as_ref().and_then(|conn| compute_content(conn).ok());
    drop(db);

    let tools = Some(compute_tools(&entries, TOOLS_WINDOW_MS));
    let decisions = compute_decisions(&data_dir, project).ok();
    let subprojects = compute_subprojects(&data_dir, project).ok();

    let payload = ProjectStatsPayload {
        project,
        generated_at: iso8601_from_ms(now),
        index,
        tools,
        decisions,
        performance,
        subprojects,
        quality,
        content,
    };
    let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    set_cached_full_stats(project, &body, now);
    Ok(body)
}

fn handle_full_stats(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project) = non_empty_param(request, "project") else {
        return json_error(400, "project query param is required");
    };
    match build_project_stats(state, project) {
        Ok(body) => {
            let mut response = HttpResponse::json_bytes(200, body);
            response.set_header("Cache-Control", "no-store");
            response
        }
        Err(message) => json_error(500, &err_message(message, "Failed to build project stats")),
    }
}

/// Drop expired analysis cache entries. TTLs are short (graph 30 s, smells
/// 10 s, coverage/full-stats 60/30 s), but a cache only prunes lazily when that
/// same cache is read or written again — so multi-MB graph bodies and coverage
/// payloads for an idle project could stay resident indefinitely. The daemon
/// maintenance ticks call this so expiry alone releases the bodies.
pub(crate) fn purge_expired_analysis_caches(now: u64) {
    rest_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .purge_expired(now);
    graph_body_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .purge_expired(now);
    full_stats_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(_, entry)| entry.expires_at > now);
    coverage_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|_, entry| !coverage_entry_expired(entry, now));
    graph_result_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(_, entry)| now < entry.expires_at);
}

/// Drop every per-project analysis cache and observer connection for a root
/// that is being removed (or unloaded). Called from the project-removal path;
/// safe to call for an unknown root.
pub(crate) fn clear_project_analysis_caches(project_root: &str, db_path: &Path) {
    let root = project_root.trim_end_matches('/');
    rest_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .invalidate_project(root);
    graph_body_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .invalidate_project(root);
    graph_result_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(_, entry)| entry.project_root != root);
    coverage_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|key, _| key.trim_end_matches('/') != root);
    full_stats_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(key, _)| key.trim_end_matches('/') != root);
    observers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear(db_path);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes tests that share the process-wide analysis caches. Rust runs
    /// tests in parallel threads, and each uses synthetic timestamps that would
    /// otherwise purge or evict entries another test is still asserting on.
    static CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn test_graph_params(offset: Option<i64>, limit: Option<i64>) -> GraphParams {
        GraphParams {
            scope: "project".to_string(),
            depth: 2,
            granularity: "file".to_string(),
            layout: "force".to_string(),
            hide_isolated: true,
            symbol_kinds: None,
            max_files: None,
            max_nodes: None,
            include_bottlenecks: false,
            highlight_depth: None,
            offset,
            limit,
        }
    }

    fn test_viz_node(id: String, label: String) -> VizNode {
        VizNode {
            id,
            label,
            node_type: "file",
            language: Some("typescript".to_string()),
            framework_role: None,
            community: 0,
            importance: 0.0,
            is_articulation: None,
        }
    }

    #[test]
    fn graph_body_cache_serves_large_body_without_reserializing() {
        let _cache_guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = "/__trace_test_graph_body_large__/project";
        let params = test_graph_params(None, None);
        let opts = graph_options(&params, params.include_bottlenecks);
        let graph_key = graph_result_cache_key(root, "v1", &opts);
        let body_key = graph_body_cache_key(&graph_key, &params);
        let now = 50_000u64;
        graph_body_cache().lock().unwrap().invalidate_project(root);
        assert!(get_cached_graph_body(Some(&body_key), now).is_none());

        let graph = GraphResult {
            nodes: (0..30_000)
                .map(|i| {
                    test_viz_node(
                        format!("src/file_{i:06}.ts"),
                        format!("{i:06}_{}", "x".repeat(120)),
                    )
                })
                .collect(),
            edges: Vec::new(),
            communities: Vec::new(),
        };
        let before = graph_body_serializations();
        let body = build_graph_json_body(&graph, &params);
        let after_build = graph_body_serializations();
        assert_eq!(after_build - before, 1);
        assert!(
            body.len() > REST_CACHE_MAX_ENTRY_BYTES,
            "expected >4 MB body, got {} bytes",
            body.len()
        );
        let scope = format!("graph|{root}");
        let entry = create_response_entry(
            body,
            "application/json",
            Vec::new(),
            &scope,
            "v1",
            GRAPH_CACHE_TTL_MS,
            now,
        );
        set_cached_graph_body(Some(&body_key), Arc::clone(&entry), now);

        let hit = get_cached_graph_body(Some(&body_key), now + 1).expect("large body cache hit");
        assert_eq!(
            graph_body_serializations(),
            after_build,
            "cache hit must not re-serialize the graph body"
        );
        assert_eq!(hit.bytes, entry.bytes);
        assert_eq!(hit.etag, entry.etag);
        assert!(hit.bytes > REST_CACHE_MAX_ENTRY_BYTES);
        assert!(Arc::ptr_eq(&hit, &entry));
        assert!(Arc::ptr_eq(&hit.body, &entry.body));

        graph_body_cache().lock().unwrap().invalidate_project(root);
        assert!(get_cached_graph_body(Some(&body_key), now + 2).is_none());
    }

    #[test]
    fn paginated_graph_bodies_assemble_to_unpaginated_multiset() {
        let graph = GraphResult {
            nodes: (0..10)
                .map(|i| test_viz_node(format!("node-{i}"), format!("node {i}")))
                .collect(),
            // Keep both endpoints of each edge inside one 2-node page so the
            // union of page edge sets is comparable with the full graph.
            edges: (0..5)
                .map(|i| VizEdge {
                    source: format!("node-{}", i * 2),
                    target: format!("node-{}", i * 2 + 1),
                    edge_type: "calls".to_string(),
                    weight: 1,
                    bottleneck_score: None,
                    is_bridge: None,
                })
                .collect(),
            communities: vec![VizCommunity {
                id: 0,
                label: "root".to_string(),
                color: "#4e79a7".to_string(),
            }],
        };

        let full_params = test_graph_params(None, None);
        let full: Value =
            serde_json::from_slice(&build_graph_json_body(&graph, &full_params)).unwrap();
        assert!(full.get("page").is_none());
        let mut full_nodes: Vec<String> = full["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| node["id"].as_str().unwrap().to_string())
            .collect();
        let mut full_edges: Vec<(String, String, String)> = full["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|edge| {
                (
                    edge["source"].as_str().unwrap().to_string(),
                    edge["target"].as_str().unwrap().to_string(),
                    edge["type"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        full_nodes.sort();
        full_edges.sort();

        let page_size = 2i64;
        let mut offset = 0i64;
        let mut paged_nodes = Vec::new();
        let mut paged_edges = Vec::new();
        loop {
            let params = test_graph_params(Some(offset), Some(page_size));
            let page: Value =
                serde_json::from_slice(&build_graph_json_body(&graph, &params)).unwrap();
            let meta = &page["page"];
            assert_eq!(meta["offset"].as_i64(), Some(offset));
            assert_eq!(meta["limit"].as_i64(), Some(page_size));
            assert_eq!(meta["total_nodes"].as_i64(), Some(10));
            assert_eq!(meta["total_edges"].as_i64(), Some(5));
            for node in page["nodes"].as_array().unwrap() {
                paged_nodes.push(node["id"].as_str().unwrap().to_string());
            }
            for edge in page["edges"].as_array().unwrap() {
                paged_edges.push((
                    edge["source"].as_str().unwrap().to_string(),
                    edge["target"].as_str().unwrap().to_string(),
                    edge["type"].as_str().unwrap().to_string(),
                ));
            }
            let has_more = meta["has_more"].as_bool().unwrap();
            offset += page_size;
            if !has_more {
                break;
            }
        }
        paged_nodes.sort();
        paged_edges.sort();
        assert_eq!(paged_nodes, full_nodes);
        assert_eq!(paged_edges, full_edges);
    }

    #[test]
    fn graph_body_cache_invalidates_on_version_change_and_project_removal() {
        let _cache_guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = "/__trace_test_graph_body_version__/project";
        let scope = format!("graph|{root}");
        let params = test_graph_params(None, None);
        let opts = graph_options(&params, false);
        let key_v1 = graph_body_cache_key(&graph_result_cache_key(root, "v1", &opts), &params);
        let key_v2 = graph_body_cache_key(&graph_result_cache_key(root, "v2", &opts), &params);
        let now = 70_000u64;
        graph_body_cache().lock().unwrap().invalidate_project(root);
        let make = |version: &str, body: &[u8]| {
            create_response_entry(
                body.to_vec(),
                "application/json",
                Vec::new(),
                &scope,
                version,
                GRAPH_CACHE_TTL_MS,
                now,
            )
        };
        set_cached_graph_body(Some(&key_v1), make("v1", b"v1"), now);
        assert!(get_cached_graph_body(Some(&key_v1), now + 1).is_some());

        // A newer store version for the same project supersedes v1 bodies.
        set_cached_graph_body(Some(&key_v2), make("v2", b"v2"), now);
        assert!(get_cached_graph_body(Some(&key_v1), now + 2).is_none());
        assert!(get_cached_graph_body(Some(&key_v2), now + 2).is_some());

        graph_body_cache().lock().unwrap().invalidate_project(root);
        assert!(get_cached_graph_body(Some(&key_v2), now + 3).is_none());
    }

    #[test]
    fn js_parse_int_matches_parse_int_semantics() {
        assert_eq!(js_parse_int("42"), Some(42.0));
        assert_eq!(js_parse_int("  12abc"), Some(12.0));
        assert_eq!(js_parse_int("-7"), Some(-7.0));
        assert_eq!(js_parse_int("+8"), Some(8.0));
        assert_eq!(js_parse_int("abc"), None);
        assert_eq!(js_parse_int(""), None);
    }

    #[test]
    fn strict_int_validation_reports_ts_messages() {
        let make = |query: &str| HttpRequest {
            method: "GET".to_string(),
            target: "/api/projects/graph".to_string(),
            path: "/api/projects/graph".to_string(),
            query: crate::http::parse_query(query),
            headers: HashMap::new(),
            body: Vec::new(),
        };
        let req = make("offset=-1");
        assert_eq!(
            parse_strict_int(&req, "offset", Some(MAX_PAGINATION_OFFSET)),
            Err("Invalid offset (non-negative integer)".to_string())
        );
        let req = make("offset=9999999");
        assert_eq!(
            parse_strict_int(&req, "offset", Some(MAX_PAGINATION_OFFSET)),
            Err("Invalid offset (maximum 1000000)".to_string())
        );
        let req = make("depth=abc&maxFiles=7");
        assert_eq!(parse_optional_int(&req, "depth"), None);
        assert_eq!(parse_optional_int(&req, "maxFiles"), Some(7));
        let req = make("limit=1");
        assert_eq!(
            parse_strict_int(&req, "limit", Some(MAX_PAGINATION_OFFSET)),
            Ok(Some(1))
        );
    }

    #[test]
    fn sqlite_timestamps_convert_to_iso_utc() {
        assert_eq!(
            sqlite_utc_to_iso(Some("2026-08-29 09:23:45")).as_deref(),
            Some("2026-08-29T09:23:45.000Z")
        );
        assert_eq!(
            sqlite_utc_to_iso(Some("2026-08-29T09:23:45.000Z")).as_deref(),
            Some("2026-08-29T09:23:45.000Z")
        );
        assert_eq!(
            sqlite_utc_to_iso(Some("2026-08-29 09:23:45+02:00")).as_deref(),
            Some("2026-08-29T07:23:45.000Z")
        );
        assert_eq!(sqlite_utc_to_iso(None), None);
        assert_eq!(sqlite_utc_to_iso(Some("")), None);
    }

    #[test]
    fn etag_and_if_none_match_follow_rfc9110() {
        let body = b"{\"nodes\":[]}".to_vec();
        let etag = build_response_etag(&body);
        assert!(etag.starts_with('"'));
        assert!(if_none_match_matches(Some(&etag), &etag));
        assert!(if_none_match_matches(Some("*"), &etag));
        assert!(if_none_match_matches(Some(&format!("W/{etag}")), &etag));
        assert!(if_none_match_matches(
            Some(&format!("  \"other\", {etag} ")),
            &etag
        ));
        assert!(!if_none_match_matches(Some("\"other\""), &etag));
        assert!(!if_none_match_matches(None, &etag));
    }

    #[test]
    fn response_cache_respects_entry_budget_and_scope_version() {
        let mut cache = ResponseCache::new();
        let now = 1_000u64;
        let make = |scope: &str, version: &str, byte: u8| {
            create_response_entry(
                vec![byte; 4],
                "application/json",
                Vec::new(),
                scope,
                version,
                1_000,
                now,
            )
        };
        cache.set("a".into(), make("s", "v1", b'a'), now);
        cache.set("b".into(), make("s", "v1", b'b'), now);
        let hit_a = cache.get("a", now + 10).expect("cached entry");
        let hit_a_again = cache.get("a", now + 11).expect("cached entry");
        assert!(Arc::ptr_eq(&hit_a, &hit_a_again));
        assert!(Arc::ptr_eq(&hit_a.body, &hit_a_again.body));
        // The general REST cache still rejects entries above its 4 MB cap.
        let too_big = create_response_entry(
            vec![b'x'; REST_CACHE_MAX_ENTRY_BYTES + 1],
            "application/json",
            Vec::new(),
            "s",
            "v1",
            1_000,
            now,
        );
        cache.set("too-big".into(), too_big, now);
        assert!(cache.get("too-big", now + 10).is_none());
        // New store version for the same scope drops older variants.
        cache.set("c".into(), make("s", "v2", b'c'), now + 20);
        assert!(cache.get("a", now + 20).is_none());
        assert!(cache.get("b", now + 20).is_none());
        assert!(cache.get("c", now + 20).is_some());
        // TTL expiry.
        assert!(cache.get("c", now + 5_000).is_none());
    }

    #[test]
    fn response_cache_with_limits_accepts_larger_graph_body_entries() {
        let mut cache = ResponseCache::with_limits(100, 100, 2);
        let now = 2_000u64;
        let make = |scope: &str, byte: u8, len: usize| {
            create_response_entry(
                vec![byte; len],
                "application/json",
                Vec::new(),
                scope,
                "v1",
                1_000,
                now,
            )
        };
        cache.set("first".into(), make("graph|/p", b'a', 40), now);
        cache.set("second".into(), make("graph|/p", b'b', 40), now);
        assert!(cache.get("first", now + 1).is_some());
        // Touch "first" so "second" is the LRU victim.
        let _ = cache.get("first", now + 2);
        cache.set("third".into(), make("graph|/p", b'c', 40), now);
        assert!(cache.get("second", now + 3).is_none());
        assert!(cache.get("first", now + 3).is_some());
        assert!(cache.get("third", now + 3).is_some());
        // Entry larger than the cache limit is rejected.
        cache.set("oversized".into(), make("graph|/p", b'd', 101), now);
        assert!(cache.get("oversized", now + 4).is_none());
    }

    #[test]
    fn coverage_limit_parsing_matches_route_contract() {
        assert_eq!(parse_clamped_limit(None, 500, 2000), 500);
        assert_eq!(parse_clamped_limit(Some("10"), 500, 2000), 10);
        assert_eq!(parse_clamped_limit(Some("abc"), 500, 2000), 500);
        assert_eq!(parse_clamped_limit(Some("-5"), 500, 2000), 0);
        assert_eq!(parse_clamped_limit(Some("99999"), 500, 2000), 2000);
    }

    #[test]
    fn rest_read_profile_shrinks_cache_mapping_and_temp_store() {
        let tmp = trace_testkit::TempDir::new("rest-read-profile");
        let store = Store::open(tmp.path().join("profile.db")).unwrap();
        configure_rest_read_profile(&store).unwrap();
        let conn = store.connection();
        let cache_size: i64 = conn
            .query_row("PRAGMA cache_size", [], |row| row.get(0))
            .unwrap();
        let mmap_size: i64 = conn
            .query_row("PRAGMA mmap_size", [], |row| row.get(0))
            .unwrap();
        let temp_store: i64 = conn
            .query_row("PRAGMA temp_store", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cache_size, -4096);
        assert_eq!(mmap_size, 0);
        assert_eq!(temp_store, 1);
    }

    #[test]
    fn response_cache_invalidates_removed_project_scopes() {
        let mut cache = ResponseCache::new();
        let now = 10_000u64;
        let make = |scope: &str| {
            create_response_entry(
                vec![b'x'; 4],
                "application/json",
                Vec::new(),
                scope,
                "v1",
                60_000,
                now,
            )
        };
        cache.set("keep".into(), make("graph|/projects/keep"), now);
        cache.set("remove".into(), make("graph|/projects/removed"), now);
        cache.set(
            "remove-child".into(),
            make("smells|/projects/removed/pkg"),
            now,
        );
        cache.set(
            "prefix-sibling".into(),
            make("graph|/projects/removed-other"),
            now,
        );

        cache.invalidate_project("/projects/removed/");

        assert!(cache.get("keep", now + 1).is_some());
        assert!(cache.get("prefix-sibling", now + 1).is_some());
        assert!(cache.get("remove", now + 1).is_none());
        assert!(cache.get("remove-child", now + 1).is_none());
    }

    #[test]
    fn observer_cache_bounds_lru_and_clears_connections() {
        let tmp = trace_testkit::TempDir::new("observer-lru");
        let dir = tmp.path();
        let paths: Vec<PathBuf> = (0..OBSERVER_CACHE_MAX_ENTRIES + 8)
            .map(|index| dir.join(format!("obs-{index}.db")))
            .collect();
        let mut cache = ObserverCache::new();
        for (index, path) in paths.iter().enumerate() {
            cache.data_version(path, index as u64 + 1);
            assert!(cache.len() <= OBSERVER_CACHE_MAX_ENTRIES);
        }
        assert_eq!(cache.len(), OBSERVER_CACHE_MAX_ENTRIES);
        let first_kept_index = paths.len() - OBSERVER_CACHE_MAX_ENTRIES;
        assert!(!cache.contains(&paths[0]));
        assert!(cache.contains(&paths[first_kept_index]));
        assert!(cache.contains(paths.last().unwrap()));

        let oldest_kept = &paths[first_kept_index];
        cache.data_version(oldest_kept, OBSERVER_CACHE_MAX_ENTRIES as u64 + 1);
        let extra = dir.join("obs-extra.db");
        cache.data_version(&extra, 999);
        assert_eq!(cache.len(), OBSERVER_CACHE_MAX_ENTRIES);
        assert!(cache.contains(oldest_kept));
        assert!(!cache.contains(&paths[first_kept_index + 1]));
        assert!(cache.contains(&extra));

        let before_replace = cache.len();
        cache.data_version(oldest_kept, 42);
        assert_eq!(cache.len(), before_replace);

        cache.clear(&extra);
        assert!(!cache.contains(&extra));
        assert_eq!(cache.len(), OBSERVER_CACHE_MAX_ENTRIES - 1);
    }

    #[test]
    fn observer_reopen_gets_new_instance_id_even_when_data_version_resets() {
        let tmp = trace_testkit::TempDir::new("observer-instance");
        let dir = tmp.path();
        let target = dir.join("target.db");
        let mut cache = ObserverCache::new();

        let (first_dv, first_instance) = cache.data_version(&target, 7);
        assert!(first_instance > 0);
        let (second_dv, second_instance) = cache.data_version(&target, 7);
        assert_eq!(second_dv, first_dv);
        assert_eq!(second_instance, first_instance);

        // Evict the target by filling the bounded LRU with other paths.
        let others: Vec<PathBuf> = (0..OBSERVER_CACHE_MAX_ENTRIES)
            .map(|index| dir.join(format!("other-{index}.db")))
            .collect();
        for (index, path) in others.iter().enumerate() {
            cache.data_version(path, index as u64 + 1);
        }
        assert_eq!(cache.len(), OBSERVER_CACHE_MAX_ENTRIES);
        assert!(!cache.contains(&target));

        // The reopened observer restarts `PRAGMA data_version`, but its
        // instance id is new so the cache version cannot collide with the
        // pre-eviction version.
        let (reopened_dv, reopened_instance) = cache.data_version(&target, 7);
        assert_ne!((reopened_dv, reopened_instance), (first_dv, first_instance));
        assert!(reopened_instance > first_instance);

        // Clearing an observer has the same monotonic guarantee.
        cache.clear(&target);
        let (_, after_clear_instance) = cache.data_version(&target, 7);
        assert_ne!(after_clear_instance, reopened_instance);
        assert!(after_clear_instance > reopened_instance);

        // Replacing the DB file (new inode) also opens a new observer instance.
        let (_, inode_changed_instance) = cache.data_version(&target, 8);
        assert_ne!(inode_changed_instance, after_clear_instance);
        assert!(inode_changed_instance > after_clear_instance);
    }

    fn empty_coverage() -> MergedCoverage {
        MergedCoverage {
            coverage: CoverageSummary {
                total_significant: 0,
                covered: 0,
                coverage_pct: 100,
            },
            gaps: Vec::new(),
            unknown: Vec::new(),
        }
    }

    #[test]
    fn analysis_caches_prune_bound_and_clear_for_removed_root() {
        let _cache_guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // ── coverage cache: prune expired on insert + cap at 64 oldest-out ──
        let cov_base = "/__trace_test_cov__";
        let now = 5_000_000u64;
        let expired_key = format!("{cov_base}/expired");
        let live_key = format!("{cov_base}/live");
        {
            let mut guard = coverage_cache().lock().unwrap();
            guard.insert(
                expired_key.clone(),
                CoverageCacheEntry {
                    cached_at: now - COVERAGE_CACHE_TTL_MS - 1,
                    data: empty_coverage(),
                },
            );
            guard.insert(
                live_key.clone(),
                CoverageCacheEntry {
                    cached_at: now,
                    data: empty_coverage(),
                },
            );
        }
        let fresh_key = format!("{cov_base}/fresh");
        set_cached_coverage(&fresh_key, &empty_coverage(), now);
        {
            let guard = coverage_cache().lock().unwrap();
            assert!(!guard.contains_key(&expired_key));
            assert!(guard.contains_key(&live_key));
            assert!(guard.contains_key(&fresh_key));
        }
        for offset in 0..(COVERAGE_CACHE_MAX_ENTRIES as u64 + 8) {
            set_cached_coverage(
                &format!("{cov_base}/cap-{offset}"),
                &empty_coverage(),
                now + offset + 10,
            );
        }
        {
            let guard = coverage_cache().lock().unwrap();
            let cap_count = guard
                .keys()
                .filter(|key| key.starts_with(&format!("{cov_base}/cap-")))
                .count();
            assert!(cap_count <= COVERAGE_CACHE_MAX_ENTRIES);
            assert!(!guard.contains_key(&format!("{cov_base}/cap-0")));
            assert!(guard.contains_key(&format!(
                "{cov_base}/cap-{}",
                COVERAGE_CACHE_MAX_ENTRIES + 7
            )));
        }
        coverage_cache()
            .lock()
            .unwrap()
            .retain(|key, _| !key.starts_with(cov_base));

        // ── full-stats cache: total-byte and per-entry caps ──
        let fs_base = "/__trace_test_full_stats__";
        let big = vec![b'a'; 3 * 1024 * 1024];
        set_cached_full_stats(&format!("{fs_base}/a"), &big, now);
        set_cached_full_stats(&format!("{fs_base}/b"), &big, now + 1);
        set_cached_full_stats(&format!("{fs_base}/c"), &big, now + 2);
        assert!(get_cached_full_stats(&format!("{fs_base}/a"), now + 3).is_none());
        assert!(get_cached_full_stats(&format!("{fs_base}/b"), now + 3).is_some());
        assert!(get_cached_full_stats(&format!("{fs_base}/c"), now + 3).is_some());
        assert!(
            full_stats_total_bytes(&full_stats_cache().lock().unwrap()) <= FULL_STATS_MAX_BYTES
        );
        let too_big = vec![0u8; FULL_STATS_MAX_ENTRY_BYTES + 1];
        set_cached_full_stats(&format!("{fs_base}/too_big"), &too_big, now + 4);
        assert!(get_cached_full_stats(&format!("{fs_base}/too_big"), now + 5).is_none());
        full_stats_cache()
            .lock()
            .unwrap()
            .retain(|(key, _)| !key.starts_with(fs_base));

        // ── clear_project_analysis_caches drops every per-project cache ──
        let tmp = trace_testkit::TempDir::new("clear-analysis-caches");
        let root = "/__trace_test_clear__/project";
        let db_path = tmp.path().join("project.db");
        let rest_key = "graph|__trace_test_clear__|v1".to_string();
        rest_cache().lock().unwrap().set(
            rest_key.clone(),
            create_response_entry(
                vec![b'z'; 8],
                "application/json",
                Vec::new(),
                &format!("graph|{root}"),
                "v1",
                60_000,
                now,
            ),
            now,
        );
        set_cached_coverage(root, &empty_coverage(), now);
        set_cached_full_stats(root, b"{}", now);
        let graph_key = graph_result_cache_key(root, "v1", &GraphOptions::default());
        let graph = Arc::new(GraphResult {
            nodes: Vec::new(),
            edges: Vec::new(),
            communities: Vec::new(),
        });
        set_cached_graph_result(graph_key.clone(), root, "v1", Arc::clone(&graph), now);
        assert!(get_cached_graph_result(&graph_key, now + 1).is_some());
        assert!(
            get_cached_graph_result(&graph_key, now + GRAPH_RESULT_CACHE_TTL_MS + 1).is_none(),
            "idle graph result must expire so resident projects do not pin multi-MB graphs"
        );
        set_cached_graph_result(graph_key.clone(), root, "v1", graph, now);
        let body_key = graph_body_cache_key(&graph_key, &test_graph_params(None, None));
        set_cached_graph_body(
            Some(&body_key),
            create_response_entry(
                vec![b'g'; 8],
                "application/json",
                Vec::new(),
                &format!("graph|{root}"),
                "v1",
                60_000,
                now,
            ),
            now,
        );
        assert!(get_cached_graph_body(Some(&body_key), now + 1).is_some());
        observers().lock().unwrap().data_version(&db_path, 7);
        assert!(observers().lock().unwrap().contains(&db_path));

        clear_project_analysis_caches(root, &db_path);

        assert!(rest_cache()
            .lock()
            .unwrap()
            .get(&rest_key, now + 1)
            .is_none());
        assert!(get_cached_graph_body(Some(&body_key), now + 1).is_none());
        assert!(!coverage_cache().lock().unwrap().contains_key(root));
        assert!(!full_stats_cache()
            .lock()
            .unwrap()
            .iter()
            .any(|(key, _)| key == root));
        assert!(get_cached_graph_result(&graph_key, now + 1).is_none());
        assert!(!observers().lock().unwrap().contains(&db_path));
    }

    #[test]
    fn purge_expired_analysis_caches_releases_expired_entries() {
        let _cache_guard = CACHE_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // All four caches use their real TTLs; the purge time lies past every
        // TTL but below the timestamps other tests in this module use, and
        // CACHE_TEST_LOCK keeps their live entries from being mutated
        // concurrently while this test asserts on shared cache state.
        let base = 1u64;
        let purge_at = base + 65_000;
        let cov_root = "/__trace_test_purge__/coverage";
        let rest_key = "__trace_test_purge__|rest";
        let fs_key = "/__trace_test_purge__/full_stats";
        let body_key = "__trace_test_purge__|body";
        rest_cache().lock().unwrap().set(
            rest_key.to_string(),
            create_response_entry(
                vec![b'r'; 64],
                "application/json",
                Vec::new(),
                "purge-test",
                "v1",
                10_000,
                base,
            ),
            base,
        );
        set_cached_graph_body(
            Some(body_key),
            create_response_entry(
                vec![b'g'; 64],
                "application/json",
                Vec::new(),
                "purge-test",
                "v1",
                10_000,
                base,
            ),
            base,
        );
        set_cached_full_stats(fs_key, b"{}", base);
        set_cached_coverage(cov_root, &empty_coverage(), base);
        let graph_key = "__trace_test_purge__|graph_result";
        graph_result_cache().lock().unwrap().push((
            graph_key.to_string(),
            GraphResultCacheEntry {
                project_root: cov_root.to_string(),
                version: "v1".to_string(),
                bytes: 8,
                expires_at: base + 10,
                graph: Arc::new(GraphResult {
                    nodes: Vec::new(),
                    edges: Vec::new(),
                    communities: Vec::new(),
                }),
            },
        ));
        // Entries still exist before expiry.
        assert!(rest_cache()
            .lock()
            .unwrap()
            .get(rest_key, base + 800)
            .is_some());
        assert!(get_cached_graph_body(Some(body_key), base + 800).is_some());
        assert!(full_stats_cache()
            .lock()
            .unwrap()
            .iter()
            .any(|(key, _)| key == fs_key));
        assert!(coverage_cache().lock().unwrap().contains_key(cov_root));

        purge_expired_analysis_caches(purge_at);

        // The maintenance purge drops them even though no later request
        // touched these keys.
        assert!(!rest_cache()
            .lock()
            .unwrap()
            .entries
            .iter()
            .any(|(key, _)| key == rest_key));
        assert!(!graph_body_cache()
            .lock()
            .unwrap()
            .entries
            .iter()
            .any(|(key, _)| key == body_key));
        assert!(!full_stats_cache()
            .lock()
            .unwrap()
            .iter()
            .any(|(key, _)| key == fs_key));
        assert!(!coverage_cache().lock().unwrap().contains_key(cov_root));
        assert!(!graph_result_cache()
            .lock()
            .unwrap()
            .iter()
            .any(|(key, _)| key == graph_key));
    }

    #[test]
    fn graph_relief_hook_fires_for_built_or_large_responses_only() {
        let before = graph_allocator_reliefs();
        // Small cached/hit-shaped work needs no relief.
        maybe_relieve_graph_allocator(1_024, false);
        assert_eq!(graph_allocator_reliefs(), before);
        maybe_relieve_graph_allocator(GRAPH_RELIEF_THRESHOLD_BYTES, false);
        assert_eq!(graph_allocator_reliefs(), before);
        // A built graph or a body over the threshold releases allocator pages.
        maybe_relieve_graph_allocator(GRAPH_RELIEF_THRESHOLD_BYTES + 1, false);
        assert_eq!(graph_allocator_reliefs(), before + 1);
        maybe_relieve_graph_allocator(1_024, true);
        assert_eq!(graph_allocator_reliefs(), before + 2);
    }

    #[test]
    fn symbol_graph_isolated_nodes_serialize_valid_pages_without_community_bloat() {
        use trace_store::RawSymbol;
        let store = Store::open_in_memory().unwrap();
        let files = 60usize;
        let per_file = 10usize;
        for fi in 0..files {
            let path = format!("src/mod_{}/file_{fi}.ts", fi / 10);
            let file_id = store
                .insert_file(
                    &path,
                    Some("typescript"),
                    Some("hash"),
                    Some(100),
                    None,
                    None,
                )
                .unwrap();
            let symbols: Vec<RawSymbol> = (0..per_file)
                .map(|si| RawSymbol {
                    symbol_id: Some(format!("{path}::sym{si}#function")),
                    name: format!("sym{si}"),
                    kind: "function".to_string(),
                    ..Default::default()
                })
                .collect();
            store.insert_symbols(file_id, symbols).unwrap();
        }
        let opts = GraphOptions {
            scope: "project".to_string(),
            depth: 2,
            granularity: "symbol".to_string(),
            hide_isolated: false,
            symbol_kinds: None,
            max_files: None,
            max_nodes: Some(1_000),
            include_bottlenecks: false,
        };
        let graph = build_graph_data(&store, &opts).unwrap();
        assert_eq!(graph.nodes.len(), files * per_file);
        assert_eq!(graph.communities.len(), 1);

        let full_params = test_graph_params(None, None);
        let full: Value =
            serde_json::from_slice(&build_graph_json_body(&graph, &full_params)).unwrap();
        assert!(full.get("page").is_none());
        assert_eq!(full["nodes"].as_array().unwrap().len(), files * per_file);
        let full_communities = full["communities"].as_array().unwrap();
        assert_eq!(
            full_communities.len(),
            1,
            "isolated symbols must not become one community each"
        );
        assert_eq!(full_communities[0]["id"].as_i64(), Some(0));
        let mut full_ids: Vec<String> = full["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| node["id"].as_str().unwrap().to_string())
            .collect();
        full_ids.sort();

        let page_size = 100i64;
        let mut offset = 0i64;
        let mut paged_ids = Vec::new();
        loop {
            let params = test_graph_params(Some(offset), Some(page_size));
            let page: Value =
                serde_json::from_slice(&build_graph_json_body(&graph, &params)).unwrap();
            let meta = &page["page"];
            assert_eq!(meta["offset"].as_i64(), Some(offset));
            assert_eq!(meta["limit"].as_i64(), Some(page_size));
            assert_eq!(
                meta["total_nodes"].as_i64().unwrap(),
                (files * per_file) as i64
            );
            assert_eq!(meta["total_edges"].as_i64(), Some(0));
            assert_eq!(page["communities"].as_array().unwrap().len(), 1);
            for node in page["nodes"].as_array().unwrap() {
                paged_ids.push(node["id"].as_str().unwrap().to_string());
                assert_eq!(node["community"].as_i64(), Some(0));
            }
            let has_more = meta["has_more"].as_bool().unwrap();
            offset += page_size;
            if !has_more {
                break;
            }
        }
        paged_ids.sort();
        assert_eq!(paged_ids, full_ids);
    }
}
