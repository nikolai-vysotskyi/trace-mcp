// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Differential conformance gate for the HTTP daemon REST/SSE contract.
//!
//! Boots the Rust `trace serve-http` binary against an isolated temp data dir
//! seeded from `rust/fixtures/contracts/daemon_rest/manifest.json`, replays the
//! captured TypeScript request sequence, normalizes volatile fields with the
//! documented rules and compares each response with the TS golden.
//!
//! Gate semantics:
//! - **matched** — the Rust response equals the golden after normalization.
//! - **expected_missing** — the route is not implemented by the Rust daemon
//!   yet (`IMPLEMENTED_ROUTES` does not list it) and the daemon answered with
//!   its documented empty `404` fallthrough. Reported in the known-gaps list,
//!   never a failure.
//! - **expected_gap** — the route is implemented, but the response differs
//!   only in the explicitly documented post-MVP fields listed in
//!   `KNOWN_PARTIAL_GAPS` (e.g. minimal `/api/events` progress snapshot).
//! - **failed** — a mismatch on an implemented route (including an empty 404
//!   from a route that should be implemented) or an unexpected difference on a
//!   partially implemented route. Any failure fails the gate.

use std::collections::HashMap;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::normalize::{diff_values, JsonDiff};
use crate::paths::{copy_dir_recursive, default_daemon_rest_goldens, fixtures_dir, TempDir};

pub const DAEMON_REST_SCHEMA: &str = "trace-mcp.daemon-rest-diff.v1";

/// REST routes currently implemented by `trace-daemon` (mirrors `api.rs` plus
/// the transport-level preflight and `/mcp` handled in `daemon.rs`). Keep this
/// list in sync when `api.rs` gains a route: until then that route is reported
/// as an expected-missing gap instead of a failure.
pub const IMPLEMENTED_ROUTES: &[(&str, &str)] = &[
    ("GET", "/health"),
    ("GET", "/debug/memory"),
    ("GET", "/api/projects"),
    ("POST", "/api/projects"),
    ("DELETE", "/api/projects"),
    ("POST", "/api/projects/reindex"),
    ("POST", "/api/projects/reindex-file"),
    ("GET", "/api/clients"),
    ("POST", "/api/clients"),
    ("PATCH", "/api/clients"),
    ("DELETE", "/api/clients"),
    ("GET", "/api/events"),
    ("GET", "/mcp"),
    ("POST", "/mcp"),
    ("DELETE", "/mcp"),
    // `api_analysis::dispatch` (project analysis)
    ("GET", "/api/projects/symbols"),
    ("GET", "/api/projects/symbol/edges"),
    ("GET", "/api/projects/graph"),
    ("GET", "/api/projects/graph/html"),
    ("GET", "/api/projects/graph-stats"),
    ("GET", "/api/projects/stats"),
    ("GET", "/api/projects/smells"),
    ("GET", "/api/projects/security"),
    ("GET", "/api/projects/coverage"),
    ("GET", "/api/projects/files"),
    ("GET", "/api/projects/full-stats"),
    // `api_core::route` (WAVE D settings/stats/savings/dashboard/AI).
    ("GET", "/api/settings"),
    ("PUT", "/api/settings"),
    ("GET", "/api/stats"),
    ("GET", "/api/savings"),
    ("GET", "/api/dashboard/projects"),
    ("POST", "/api/dashboard/refresh"),
    ("GET", "/api/ai/activity"),
    // `api_projects_extra::route` (projects extras)
    ("GET", "/api/projects/journal"),
    ("GET", "/api/projects/journal/stats"),
    ("GET", "/api/projects/subprojects"),
    ("POST", "/api/projects/subprojects"),
    ("DELETE", "/api/projects/subprojects"),
    ("PATCH", "/api/projects/services"),
];

/// Implemented routes whose response intentionally diverges from the TS
/// golden in documented post-MVP fields. `allowed_paths` are JSON-diff path
/// prefixes; any diff outside them still fails the gate.
struct KnownPartialGap {
    route: &'static str,
    allowed_paths: &'static [&'static str],
    note: &'static str,
}

const KNOWN_PARTIAL_GAPS: &[KnownPartialGap] = &[
    KnownPartialGap {
        route: "GET /api/events",
        allowed_paths: &["/0/progress"],
        note: "Rust MVP emits progress:{phase,processed,total}; the TS contract emits progress:{indexing,summarization,embedding} snapshots.",
    },
    KnownPartialGap {
        route: "DELETE /api/projects",
        allowed_paths: &["/deletedFiles", "/topology", "/decisions"],
        note: "Rust MVP reports zero topology/decision store counts and deletes only the main DB file; the TS daemon reports topology/decision store counts and deletes the DB + WAL sidecar.",
    },
    KnownPartialGap {
        route: "GET /api/projects/subprojects",
        allowed_paths: &["/repos", "/services"],
        note: "Rust reads topology.db but does not run the TS store initialization on project add/index (per-project subproject row + monolith service detection), so a fresh store lists no repos/services until POST /api/projects/subprojects or PATCH /api/projects/services writes to it.",
    },
    KnownPartialGap {
        route: "DELETE /api/projects/subprojects",
        allowed_paths: &["/error"],
        note: "With no topology.db yet (TS auto-creates subproject/service rows on project add), Rust answers 404 {\"error\":\"No subproject data\"} where TS answers \"Subproject '<name>' not found\".",
    },
    KnownPartialGap {
        route: "GET /api/projects/symbols",
        allowed_paths: &["/symbols/0/fqn", "/symbols/1/fqn", "/symbols/2/fqn", "/symbols/3/fqn"],
        note: "Rust's TS parser populates symbols.fqn (Greeter, Greeter.greet, ...); the TS indexer leaves fqn NULL for the fixture, so the golden's fqn fields are null.",
    },
    KnownPartialGap {
        route: "GET /api/projects/symbol/edges",
        allowed_paths: &["/nodeId", "/symbol/fqn", "/incoming", "/outgoing"],
        note: "Indexer data differs: Rust node ids follow its own insertion order (nodeId 5 vs 2), it does not emit TS member_of symbol edges, and calls edge metadata omits the callee object.",
    },
    KnownPartialGap {
        route: "GET /api/projects/graph-stats",
        allowed_paths: &["/totalEdges", "/edgeBreakdown"],
        note: "Rust indexer does not emit member_of symbol edges yet, so totalEdges/edgeBreakdown omit the TS member_of entry.",
    },
    KnownPartialGap {
        route: "GET /api/projects/stats",
        allowed_paths: &["/edges"],
        note: "Rust indexer does not emit member_of symbol edges yet, so the edge count is 3 vs TS's 4.",
    },
    KnownPartialGap {
        route: "GET /api/projects/full-stats",
        allowed_paths: &[
            "/index/edges",
            "/index/resolution_tiers/ast_resolved",
            "/quality/complexity_hotspots",
            "/subprojects",
        ],
        note: "Rust indexer lacks member_of edges and symbol cyclomatic metrics (complexity_hotspots empty), and project add does not initialize topology.db subproject rows (same gap as GET /api/projects/subprojects).",
    },
    KnownPartialGap {
        route: "GET /debug/memory",
        allowed_paths: &["/process/footprint"],
        note: "Rust reports its guard metric as `process.footprint` (phys_footprint on macOS, RSS fallback elsewhere) beside `process.rss`; the TS golden only carries RSS and V8 heap fields. RSS and heap fields match the golden.",
    },
];

// ── Options / report ────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct DaemonRestOptions {
    pub rust_bin: PathBuf,
    pub goldens_dir: PathBuf,
    pub report: Option<PathBuf>,
    pub timeout: Duration,
    pub startup_timeout: Duration,
    pub keep_temp: bool,
    pub fail_on_gaps: bool,
    pub max_diffs: usize,
}

impl DaemonRestOptions {
    pub fn defaults(rust_bin: PathBuf) -> Self {
        Self {
            rust_bin,
            goldens_dir: default_daemon_rest_goldens(),
            report: None,
            timeout: Duration::from_secs(15),
            startup_timeout: Duration::from_secs(90),
            keep_temp: false,
            fail_on_gaps: false,
            max_diffs: 25,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DaemonRestGate {
    pub passed: bool,
    #[serde(default)]
    pub failures: Vec<String>,
    #[serde(default)]
    pub fail_on_gaps: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteOutcome {
    pub id: String,
    pub family: String,
    pub route: String,
    pub golden_status: u16,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub rust_status: Option<u16>,
    /// `matched`, `expected_missing`, `expected_gap`, or `failed`.
    pub status: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub diffs: Vec<JsonDiff>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub reasons: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub gap_note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct DaemonRestCounts {
    pub total: usize,
    pub matched: usize,
    pub expected_missing: usize,
    pub expected_gap: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonRestReport {
    pub schema: String,
    pub goldens_dir: String,
    pub rust_bin: String,
    pub seed: String,
    pub normalization: String,
    pub counts: DaemonRestCounts,
    pub routes: Vec<RouteOutcome>,
    pub gate: DaemonRestGate,
}

// ── Golden manifest / entries ───────────────────────────────────────────

#[derive(Debug, Clone, Deserialize)]
struct Manifest {
    #[serde(default)]
    families: Vec<ManifestFamily>,
    #[serde(default)]
    sequence: Vec<ManifestSequence>,
    #[serde(default)]
    seed: SeedSpec,
}

#[derive(Debug, Clone, Deserialize)]
struct ManifestFamily {
    family: String,
    file: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ManifestSequence {
    index: usize,
    id: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct SeedSpec {
    #[serde(default)]
    files: Vec<SeedFile>,
    #[serde(default)]
    databases: Vec<SeedDatabase>,
    #[serde(default)]
    activity: SeedActivity,
}

#[derive(Debug, Clone, Deserialize)]
struct SeedFile {
    path: String,
    content: String,
}

#[derive(Debug, Clone, Deserialize)]
struct SeedDatabase {
    file: String,
    sql: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct SeedActivity {
    #[serde(default, rename = "relativeNowOffsetsMs")]
    relative_now_offsets_ms: Vec<i64>,
}

#[derive(Debug, Clone, Deserialize)]
struct FamilyFile {
    requests: Vec<GoldenEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct GoldenEntry {
    id: String,
    family: String,
    route: String,
    request: GoldenRequest,
    expect: GoldenExpect,
}

#[derive(Debug, Clone, Deserialize)]
struct GoldenRequest {
    method: String,
    path: String,
    #[serde(default)]
    query: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    headers: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    body: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct GoldenExpect {
    status: u16,
    #[serde(default, rename = "contentType")]
    content_type: Option<String>,
    #[serde(default)]
    headers: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    json: Option<Value>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    sse: Option<Vec<Value>>,
}

fn load_manifest(dir: &Path) -> Result<Manifest, String> {
    let path = dir.join("manifest.json");
    let text =
        fs::read_to_string(&path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|e| format!("invalid {}: {e}", path.display()))?;
    if manifest.families.is_empty() || manifest.sequence.is_empty() {
        return Err(format!(
            "{} has no families/sequence — run scripts/capture-daemon-rest-contracts.ts",
            path.display()
        ));
    }
    Ok(manifest)
}

fn load_entries(dir: &Path, manifest: &Manifest) -> Result<Vec<GoldenEntry>, String> {
    let mut by_id: HashMap<String, GoldenEntry> = HashMap::new();
    for family in &manifest.families {
        let path = dir.join(&family.file);
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        let file: FamilyFile = serde_json::from_str(&text)
            .map_err(|e| format!("invalid family {}: {e}", family.family))?;
        for entry in file.requests {
            if by_id.insert(entry.id.clone(), entry).is_some() {
                return Err(format!(
                    "duplicate golden id in {} / family {}",
                    path.display(),
                    family.family
                ));
            }
        }
    }
    let mut sequence = manifest.sequence.clone();
    sequence.sort_by_key(|item| item.index);
    let mut entries = Vec::with_capacity(sequence.len());
    for item in sequence {
        let entry = by_id.remove(&item.id).ok_or_else(|| {
            format!(
                "manifest sequence id `{}` missing from family files",
                item.id
            )
        })?;
        entries.push(entry);
    }
    if !by_id.is_empty() {
        return Err(format!(
            "{} golden entries are not listed in manifest.sequence",
            by_id.len()
        ));
    }
    Ok(entries)
}

// ── Workspace / seeding ─────────────────────────────────────────────────

struct Workspace {
    temp_root: PathBuf,
    home_dir: PathBuf,
    data_dir: PathBuf,
    repo_dir: PathBuf,
    second_dir: PathBuf,
}

impl Workspace {
    fn create(temp_root: PathBuf) -> Result<Self, String> {
        let temp_root = fs::canonicalize(&temp_root).unwrap_or(temp_root);
        let home_dir = temp_root.join("home");
        let data_dir = temp_root.join("data");
        let repo_dir = temp_root.join("repo");
        let second_dir = temp_root.join("second");
        fs::create_dir_all(&home_dir)
            .map_err(|e| format!("failed to create {}: {e}", home_dir.display()))?;
        fs::create_dir_all(&data_dir)
            .map_err(|e| format!("failed to create {}: {e}", data_dir.display()))?;
        let fixtures = fixtures_dir().join("daemon");
        copy_dir_recursive(&fixtures.join("repo"), &repo_dir)?;
        copy_dir_recursive(&fixtures.join("second"), &second_dir)?;
        Ok(Self {
            temp_root,
            home_dir,
            data_dir,
            repo_dir,
            second_dir,
        })
    }

    fn path_string(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// Per-install daemon token written by the Rust daemon at boot.
    fn daemon_token(&self) -> String {
        fs::read_to_string(self.data_dir.join("daemon-token"))
            .map(|raw| raw.trim().to_string())
            .unwrap_or_default()
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn apply_substitutions(text: &str, subs: &[(String, String)]) -> String {
    let mut out = text.to_string();
    for (from, to) in subs {
        if out.contains(from.as_str()) {
            out = out.replace(from.as_str(), to.as_str());
        }
    }
    out
}

fn seed_workspace(manifest: &Manifest, ws: &Workspace) -> Result<(), String> {
    let now = now_ms();
    let mut subs: Vec<(String, String)> = vec![
        (
            "{{PROJECT_ROOT}}".to_string(),
            Workspace::path_string(&ws.repo_dir),
        ),
        (
            "{{SECOND_PROJECT_ROOT}}".to_string(),
            Workspace::path_string(&ws.second_dir),
        ),
        (
            "{{TRACE_MCP_HOME}}".to_string(),
            Workspace::path_string(&ws.data_dir),
        ),
        (
            "{{CAPTURE_HOME}}".to_string(),
            Workspace::path_string(&ws.home_dir),
        ),
        (
            "{{TEMP_ROOT}}".to_string(),
            Workspace::path_string(&ws.temp_root),
        ),
    ];
    for offset in &manifest.seed.activity.relative_now_offsets_ms {
        subs.push((
            format!("{{{{NOW_MS_MINUS_{offset}}}}}"),
            (now - *offset).to_string(),
        ));
    }

    for file in &manifest.seed.files {
        let dest = ws.data_dir.join(&file.path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        fs::write(&dest, apply_substitutions(&file.content, &subs))
            .map_err(|e| format!("failed to write seed file {}: {e}", dest.display()))?;
    }

    for database in &manifest.seed.databases {
        let path = if Path::new(&database.file).is_absolute() {
            PathBuf::from(&database.file)
        } else {
            ws.data_dir.join(&database.file)
        };
        let conn = rusqlite::Connection::open(&path)
            .map_err(|e| format!("failed to open seed db {}: {e}", path.display()))?;
        for statement in &database.sql {
            let sql = apply_substitutions(statement, &subs);
            conn.execute_batch(&sql).map_err(|e| {
                format!(
                    "failed to apply seed SQL to {}: {e}\nSQL: {}",
                    path.display(),
                    preview(&sql, 200)
                )
            })?;
        }
    }
    Ok(())
}

// ── Response normalization (mirrors scripts/capture-daemon-rest-contracts.ts) ──

const TIMESTAMP_KEYS: &[&str] = &[
    "connectedAt",
    "lastSeen",
    "createdAt",
    "updatedAt",
    "created_at",
    "updated_at",
    "mined_at",
    "valid_from",
    "valid_until",
    "indexed_at",
    "lastIndexed",
    "last_indexed",
    "mtime",
    "mtimeMs",
    "session_mtime_ms",
    "recording_since",
    "computedAt",
    "computed_at",
    "generated_at",
    "generatedAt",
    "ts",
    "timestamp",
    "startedAt",
    "started_at",
    "completedAt",
    "completed_at",
    "finishedAt",
    "finished_at",
    "window_end",
    "lastSynced",
    "last_synced",
    "lastProgressEmittedAt",
    "lastProgressEmitted",
    "firstSeen",
    "first_seen",
    "last_msg_at",
    "lastActivityAt",
    "last_activity_at",
    "as_of",
    "asOf",
];

const VOLATILE_NUMBER_KEYS: &[&str] = &[
    "pid",
    "uptime",
    "uptime_seconds",
    "duration_ms",
    "durationMs",
    "elapsed_ms",
    "elapsedMs",
    "freedBytes",
    "freed_bytes",
    "rss",
    "rssBytes",
    "rss_bytes",
    "rss_mb",
    "heapTotal",
    "heapUsed",
    "heapTotalBytes",
    "heapUsedBytes",
    "heap_total_bytes",
    "heap_used_bytes",
    "heapUsedMb",
    "heapTotalMb",
    "external",
    "externalBytes",
    "external_bytes",
    "arrayBuffers",
    "arrayBuffersBytes",
    "array_buffers_bytes",
    "rss_mb_peak",
    "approxBytes",
    "approx_bytes",
    "compactBytes",
    "compact_bytes",
    "dbBytes",
    "db_bytes",
    "dbSizeBytes",
    "db_size_bytes",
    "fileBytes",
    "file_bytes",
    "dbFileBytes",
    "db_file_bytes",
    "walBytes",
    "wal_bytes",
    "shmBytes",
    "shm_bytes",
    "totalBytes",
    "total_bytes",
    "size_bytes",
    "bytes",
    "memoryUsage",
    "native_rss",
    "nativeRss",
    "cpu_ms",
    "cpuMs",
    "port",
    "age_ms",
    "ageMs",
    "indexer_throughput_files_per_sec",
    "tree_cache_entries",
    "tree_cache_approx_bytes",
];

fn iso_ts_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\b")
            .expect("iso timestamp regex")
    })
}

fn uuid_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b",
        )
        .expect("uuid regex")
    })
}

/// `encodeURIComponent` equivalent so encoded temp paths normalize too.
fn encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if keep {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

struct DaemonNormalizer {
    replacements: Vec<(String, String)>,
}

impl DaemonNormalizer {
    fn new(ws: &Workspace) -> Self {
        let mut raw: Vec<(String, String)> = Vec::new();
        let mut push_variants = |dir: &Path, token: &str| {
            let raw_path = Workspace::path_string(dir);
            if !raw_path.is_empty() {
                raw.push((raw_path, token.to_string()));
            }
            if let Ok(canonical) = fs::canonicalize(dir) {
                let canonical = canonical.to_string_lossy().into_owned();
                if !canonical.is_empty() {
                    raw.push((canonical, token.to_string()));
                }
            }
        };
        push_variants(&ws.second_dir, "<SECOND_PROJECT_ROOT>");
        push_variants(&ws.repo_dir, "<PROJECT_ROOT>");
        push_variants(&ws.data_dir, "<TRACE_MCP_HOME>");
        push_variants(&ws.home_dir, "<CAPTURE_HOME>");
        push_variants(&ws.temp_root, "<TEMP_ROOT>");

        let mut expanded: Vec<(String, String)> = Vec::new();
        for (from, to) in raw {
            if from.len() <= 1 {
                continue;
            }
            let encoded = encode_uri_component(&from);
            if encoded != from {
                expanded.push((encoded, to.clone()));
            }
            expanded.push((from, to));
        }
        expanded.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        let mut seen = std::collections::HashSet::new();
        expanded.retain(|(from, _)| seen.insert(from.clone()));
        Self {
            replacements: expanded,
        }
    }

    fn normalize_text(&self, input: &str) -> String {
        let mut out = input.to_string();
        for (from, to) in &self.replacements {
            if out.contains(from.as_str()) {
                out = out.replace(from.as_str(), to.as_str());
            }
        }
        out = iso_ts_regex().replace_all(&out, "<TIMESTAMP>").into_owned();
        uuid_regex().replace_all(&out, "<UUID>").into_owned()
    }

    fn normalize_value(
        &self,
        value: &Value,
        key_hint: Option<&str>,
        parent_key: Option<&str>,
    ) -> Value {
        if let Some(key) = key_hint {
            // `/health` reports the running binary's Cargo version. The TS
            // golden was captured at 3.48.1 and the Rust binary tracks the
            // release version, so compare it as a token; dedicated integration
            // tests assert /health reports CARGO_PKG_VERSION.
            if parent_key.is_none() && key == "version" && matches!(value, Value::String(_)) {
                return Value::String("<VERSION>".to_string());
            }
            if TIMESTAMP_KEYS.contains(&key) {
                match value {
                    Value::Null => return Value::Null,
                    Value::String(s) if s.is_empty() || s == "0" => return value.clone(),
                    Value::Number(n) if n.as_i64() == Some(0) || n.as_u64() == Some(0) => {
                        return value.clone()
                    }
                    Value::String(_) | Value::Number(_) => {
                        return Value::String("<TIMESTAMP>".to_string())
                    }
                    _ => {}
                }
            }
            if VOLATILE_NUMBER_KEYS.contains(&key) && value.is_number() {
                return Value::String("<NUMBER>".to_string());
            }
        }
        if parent_key == Some("heap") && value.is_number() {
            return Value::String("<NUMBER>".to_string());
        }
        match value {
            Value::Null | Value::Bool(_) => value.clone(),
            Value::String(s) => Value::String(self.normalize_text(s)),
            Value::Number(n) => {
                if n.is_i64() || n.is_u64() {
                    value.clone()
                } else {
                    n.as_f64()
                        .map(|f| (f * 10_000.0).round() / 10_000.0)
                        .filter(|f| f.is_finite())
                        .and_then(serde_json::Number::from_f64)
                        .map(Value::Number)
                        .unwrap_or_else(|| value.clone())
                }
            }
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.normalize_value(item, None, None))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut out = Map::new();
                for (key, child) in map {
                    let normalized_key = self.normalize_text(key);
                    out.insert(
                        normalized_key,
                        self.normalize_value(child, Some(key.as_str()), key_hint),
                    );
                }
                Value::Object(out)
            }
        }
    }
}

// ── Minimal HTTP/1.1 client on TcpStream ────────────────────────────────

#[derive(Debug, Clone)]
struct HttpResponseData {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponseData {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn content_type(&self) -> String {
        self.header("content-type")
            .map(|value| value.split(';').next().unwrap_or("").trim().to_string())
            .unwrap_or_default()
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

type HttpHead = (usize, u16, Vec<(String, String)>);

fn parse_http_head(raw: &[u8]) -> Result<HttpHead, String> {
    let head_end = find_bytes(raw, b"\r\n\r\n")
        .ok_or_else(|| "response closed before the header terminator".to_string())?;
    let head = String::from_utf8_lossy(&raw[..head_end]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| format!("malformed HTTP status line: {status_line:?}"))?;
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    Ok((head_end, status, headers))
}

fn is_chunked(headers: &[(String, String)]) -> bool {
    headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    })
}

/// Decode as many complete HTTP chunks as currently available.
fn decode_chunked_bytes(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = find_bytes(&raw[pos..], b"\r\n") {
        let line = String::from_utf8_lossy(&raw[pos..pos + rel]);
        let size_part = line.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_part, 16) else {
            break;
        };
        pos += rel + 2;
        if size == 0 {
            break;
        }
        if raw.len() < pos + size {
            break;
        }
        out.extend_from_slice(&raw[pos..pos + size]);
        pos += size;
        if raw.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        } else {
            break;
        }
    }
    out
}

fn decode_body(raw: &[u8], head_end: usize, headers: &[(String, String)]) -> Vec<u8> {
    let body = &raw[head_end + 4..];
    if is_chunked(headers) {
        decode_chunked_bytes(body)
    } else {
        body.to_vec()
    }
}

fn parse_sse_events(text: &str) -> Vec<Value> {
    let normalized = text.replace("\r\n", "\n");
    let mut events = Vec::new();
    let mut rest = normalized.as_str();
    while let Some(index) = rest.find("\n\n") {
        let block = &rest[..index];
        rest = &rest[index + 2..];
        let mut data_lines: Vec<&str> = Vec::new();
        for line in block.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                data_lines.push(data.strip_prefix(' ').unwrap_or(data));
            }
        }
        if data_lines.is_empty() {
            continue;
        }
        let joined = data_lines.join("\n");
        let trimmed = joined.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => events.push(value),
            Err(_) => events.push(Value::String(trimmed.to_string())),
        }
    }
    events
}

fn http_roundtrip(
    port: u16,
    request: &[u8],
    timeout: Duration,
    is_sse: bool,
    expected_sse_events: usize,
) -> Result<HttpResponseData, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let connect_timeout = timeout.min(Duration::from_secs(5));
    let mut stream = TcpStream::connect_timeout(&addr, connect_timeout)
        .map_err(|e| format!("connect to 127.0.0.1:{port} failed: {e}"))?;
    let _ = stream.set_nodelay(true);
    stream
        .write_all(request)
        .map_err(|e| format!("write request failed: {e}"))?;
    let _ = stream.flush();

    let started = Instant::now();
    let deadline = started
        + if is_sse {
            timeout.min(Duration::from_millis(2500))
        } else {
            timeout
        };
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 8192];
    let mut header_end = None;

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let mut wait = deadline.saturating_duration_since(now);
        if is_sse {
            if let Some(end) = header_end {
                if let Ok((_, _, headers)) = parse_http_head(&raw) {
                    let body = decode_body(&raw, end, &headers);
                    let count = parse_sse_events(&String::from_utf8_lossy(&body)).len();
                    if count >= expected_sse_events {
                        wait = wait.min(Duration::from_millis(120));
                    }
                }
            }
        }
        let _ = stream.set_read_timeout(Some(wait.max(Duration::from_millis(1))));
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if header_end.is_none() {
                    header_end = find_bytes(&raw, b"\r\n\r\n");
                }
            }
            Err(err)
                if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::TimedOut =>
            {
                if is_sse {
                    if let Some(end) = header_end {
                        if let Ok((_, _, headers)) = parse_http_head(&raw) {
                            let body = decode_body(&raw, end, &headers);
                            let count = parse_sse_events(&String::from_utf8_lossy(&body)).len();
                            if count >= expected_sse_events {
                                break;
                            }
                        }
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                    continue;
                }
                break;
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(format!("read response failed: {err}")),
        }
    }

    // SSE teardown parity: the TS capture aborts the stream (`AbortController`)
    // and the Node daemon unsubscribes on the socket `close` event before the
    // next captured request runs. The Rust SSE handler polls `peer_closed()`
    // on its ≤1 s loop tick, so send FIN and wait (bounded) for the daemon to
    // end the chunked response (which happens after it unsubscribes) before
    // returning. This keeps later reads such as `/debug/memory`
    // `caches.sseConnections` deterministic at 0.
    if is_sse && header_end.is_some() {
        let _ = stream.shutdown(Shutdown::Write);
        let drain_deadline = Instant::now() + timeout.min(Duration::from_secs(3));
        loop {
            let now = Instant::now();
            if now >= drain_deadline {
                break;
            }
            let wait = drain_deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(250));
            let _ = stream.set_read_timeout(Some(wait));
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => {}
                Err(err)
                    if err.kind() == ErrorKind::WouldBlock
                        || err.kind() == ErrorKind::TimedOut
                        || err.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }

    if raw.is_empty() {
        return Err("connection closed before any response bytes".to_string());
    }
    let (head_end, status, headers) = parse_http_head(&raw)?;
    let body = decode_body(&raw, head_end, &headers);
    Ok(HttpResponseData {
        status,
        headers,
        body,
    })
}

// ── Daemon process ──────────────────────────────────────────────────────

struct DaemonGuard {
    child: Child,
    pid: u32,
    log_path: PathBuf,
    stopped: bool,
}

impl DaemonGuard {
    fn spawn(bin: &Path, port: u16, ws: &Workspace) -> Result<Self, String> {
        let log_path = ws.temp_root.join("daemon.stderr.log");
        let log = fs::File::create(&log_path)
            .map_err(|e| format!("failed to create {}: {e}", log_path.display()))?;
        let mut cmd = Command::new(bin);
        cmd.arg("serve-http")
            .arg("-p")
            .arg(port.to_string())
            .arg("--host")
            .arg("127.0.0.1");
        cmd.current_dir(&ws.repo_dir);
        cmd.env("TRACE_MCP_DATA_DIR", &ws.data_dir)
            .env("HOME", &ws.home_dir)
            // Isolated fixture workspace under the OS temp tree: opt into the
            // test-root policy so the temp project root may register.
            .env("TRACE_MCP_ALLOW_TEST_ROOTS", "1")
            .env("NO_COLOR", "1");
        cmd.env_remove("TRACE_MCP_HOME")
            .env_remove("TRACE_HOME")
            .env_remove("TRACE_MCP_PRESET")
            .env_remove("TRACE_MCP_DAEMON_PORT");
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log));
        let child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn {}: {e}", bin.display()))?;
        let pid = child.id();
        Ok(Self {
            child,
            pid,
            log_path,
            stopped: false,
        })
    }

    fn logs(&self) -> String {
        fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    fn stop(&mut self) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        #[cfg(unix)]
        unsafe {
            libc::kill(self.pid as libc::pid_t, libc::SIGTERM);
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.kill();
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => return,
            }
        }
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

fn free_port() -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("failed to allocate a loopback port: {e}"))?;
    listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|e| format!("failed to read allocated port: {e}"))
}

fn simple_health(port: u16, timeout: Duration) -> Result<Value, String> {
    let request =
        format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    let response = http_roundtrip(port, request.as_bytes(), timeout, false, 0)?;
    serde_json::from_slice::<Value>(&response.body)
        .map_err(|e| format!("invalid /health JSON: {e}"))
}

/// Mirror the TS capture's pre-replay dashboard wait: GET
/// `/api/dashboard/projects` until the computed cache settles (no in-flight
/// `computing` flag or placeholder row) so the committed golden request sees
/// the same steady-state snapshot instead of the first computing transient.
fn wait_for_dashboard_settled(
    port: u16,
    daemon: &mut DaemonGuard,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last = "not polled".to_string();
    while Instant::now() < deadline {
        if let Ok(Some(status)) = daemon.child.try_wait() {
            return Err(format!(
                "Rust daemon exited while waiting for dashboard ({status}):\n{}",
                daemon.logs()
            ));
        }
        let request = format!(
            "GET /api/dashboard/projects HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        );
        match http_roundtrip(port, request.as_bytes(), Duration::from_secs(3), false, 0).and_then(
            |response| {
                serde_json::from_slice::<Value>(&response.body)
                    .map_err(|e| format!("invalid dashboard JSON: {e}"))
            },
        ) {
            Ok(body) => {
                let computing = body
                    .get("computing")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let any_computing = body
                    .get("projects")
                    .and_then(Value::as_array)
                    .map(|projects| {
                        projects.iter().any(|project| {
                            project.get("status").and_then(Value::as_str) == Some("computing")
                        })
                    })
                    .unwrap_or(false);
                if !computing && !any_computing {
                    return Ok(());
                }
                last = format!("computing={computing} any_computing={any_computing}");
            }
            Err(err) => last = err,
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!(
        "Rust daemon dashboard cache did not settle within {} ms ({last}):\n{}",
        timeout.as_millis(),
        daemon.logs()
    ))
}

fn wait_for_ready(
    port: u16,
    repo_dir: &Path,
    daemon: &mut DaemonGuard,
    timeout: Duration,
) -> Result<(), String> {
    let wanted = fs::canonicalize(repo_dir)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| repo_dir.to_string_lossy().into_owned());
    let deadline = Instant::now() + timeout;
    let mut last = "not polled".to_string();
    while Instant::now() < deadline {
        if let Ok(Some(status)) = daemon.child.try_wait() {
            return Err(format!(
                "Rust daemon exited early ({status}):\n{}",
                daemon.logs()
            ));
        }
        match simple_health(port, Duration::from_secs(3)) {
            Ok(health) => {
                let status = health.get("status").and_then(Value::as_str).unwrap_or("");
                let ready = health
                    .get("projects")
                    .and_then(Value::as_array)
                    .map(|projects| {
                        projects.iter().any(|project| {
                            let root = project.get("root").and_then(Value::as_str).unwrap_or("");
                            let canonical = fs::canonicalize(root)
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or_else(|_| root.to_string());
                            canonical == wanted
                                && project.get("status").and_then(Value::as_str) == Some("ready")
                        })
                    })
                    .unwrap_or(false);
                if status == "ok" && ready {
                    return Ok(());
                }
                last = format!("status={status} ready={ready}");
            }
            Err(err) => last = err,
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!(
        "Rust daemon did not become ready within {} ms ({last}):\n{}",
        timeout.as_millis(),
        daemon.logs()
    ))
}

// ── Request construction / token substitution ───────────────────────────

fn substitute_tokens(text: &str, ws: &Workspace) -> String {
    text.replace("{{PROJECT_ROOT}}", &Workspace::path_string(&ws.repo_dir))
        .replace(
            "{{SECOND_PROJECT_ROOT}}",
            &Workspace::path_string(&ws.second_dir),
        )
        .replace("{{TRACE_MCP_HOME}}", &Workspace::path_string(&ws.data_dir))
        .replace("{{CAPTURE_HOME}}", &Workspace::path_string(&ws.home_dir))
        .replace("{{TEMP_ROOT}}", &Workspace::path_string(&ws.temp_root))
        .replace("{{TRACE_MCP_TOKEN}}", &ws.daemon_token())
}

fn substitute_value(value: &Value, ws: &Workspace) -> Value {
    match value {
        Value::String(text) => Value::String(substitute_tokens(text, ws)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| substitute_value(item, ws))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, child) in map {
                out.insert(substitute_tokens(key, ws), substitute_value(child, ws));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn form_urlencode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'*');
        if keep {
            out.push(byte as char);
        } else if byte == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn value_to_query_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        other => other.to_string(),
    }
}

fn build_request_bytes(port: u16, entry: &GoldenEntry, ws: &Workspace) -> Vec<u8> {
    let mut target = substitute_tokens(&entry.request.path, ws);
    if let Some(query) = &entry.request.query {
        let mut pairs: Vec<String> = Vec::new();
        for (key, value) in query {
            let substituted = substitute_value(value, ws);
            pairs.push(format!(
                "{}={}",
                form_urlencode(&substitute_tokens(key, ws)),
                form_urlencode(&value_to_query_string(&substituted))
            ));
        }
        if !pairs.is_empty() {
            target.push('?');
            target.push_str(&pairs.join("&"));
        }
    }

    let mut body_bytes: Vec<u8> = Vec::new();
    let mut has_content_type = false;
    let mut head = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n",
        entry.request.method, target
    );
    if let Some(headers) = &entry.request.headers {
        for (key, value) in headers {
            if key.eq_ignore_ascii_case("content-type") {
                has_content_type = true;
            }
            let value_text = match value {
                Value::String(text) => substitute_tokens(text, ws),
                other => value_to_query_string(&substitute_value(other, ws)),
            };
            head.push_str(&format!("{key}: {value_text}\r\n"));
        }
    }
    if let Some(body) = &entry.request.body {
        let substituted = substitute_value(body, ws);
        body_bytes = serde_json::to_vec(&substituted).unwrap_or_default();
        if !has_content_type {
            head.push_str("Content-Type: application/json\r\n");
        }
        head.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(&body_bytes);
    out
}

// ── Comparison ──────────────────────────────────────────────────────────

fn bytes_preview(bytes: &[u8], limit: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    preview(&text, limit)
}

fn preview(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        let truncated: String = text.chars().take(limit).collect();
        format!("{truncated}…")
    }
}

fn first_text_mismatch(expected: &str, actual: &str) -> String {
    let expected_bytes = expected.as_bytes();
    let actual_bytes = actual.as_bytes();
    let common = expected_bytes.len().min(actual_bytes.len());
    let mut index = common;
    for i in 0..common {
        if expected_bytes[i] != actual_bytes[i] {
            index = i;
            break;
        }
    }
    let start = index.saturating_sub(60);
    let expected_slice =
        String::from_utf8_lossy(&expected_bytes[start..expected_bytes.len().min(start + 180)]);
    let actual_slice =
        String::from_utf8_lossy(&actual_bytes[start..actual_bytes.len().min(start + 180)]);
    format!(
        "text differs at byte {index} (expected {} bytes, actual {} bytes)\n  expected: {:?}\n  actual:   {:?}",
        expected_bytes.len(),
        actual_bytes.len(),
        expected_slice,
        actual_slice
    )
}

enum BodyComparison {
    Matched,
    JsonDiffs { diffs: Vec<JsonDiff>, total: usize },
    TextMismatch(String),
    BodyMismatch { expected: String, actual: String },
    ParseError(String),
}

fn compare_body(
    entry: &GoldenEntry,
    response: &HttpResponseData,
    normalizer: &DaemonNormalizer,
) -> BodyComparison {
    if let Some(expected_sse) = &entry.expect.sse {
        let text = String::from_utf8_lossy(&response.body);
        let actual_events: Vec<Value> = parse_sse_events(&text)
            .iter()
            .map(|event| normalizer.normalize_value(event, None, None))
            .collect();
        let expected_value = Value::Array(expected_sse.clone());
        let actual_value = Value::Array(actual_events);
        let (diffs, total) = diff_values(&expected_value, &actual_value, usize::MAX);
        if diffs.is_empty() {
            return BodyComparison::Matched;
        }
        return BodyComparison::JsonDiffs { diffs, total };
    }
    if let Some(expected_text) = &entry.expect.text {
        let actual_text = normalizer.normalize_text(&String::from_utf8_lossy(&response.body));
        if *expected_text == actual_text {
            return BodyComparison::Matched;
        }
        return BodyComparison::TextMismatch(first_text_mismatch(expected_text, &actual_text));
    }
    if let Some(expected_json) = &entry.expect.json {
        if response.body.is_empty() {
            return BodyComparison::BodyMismatch {
                expected: preview(&expected_json.to_string(), 200),
                actual: "<empty body>".to_string(),
            };
        }
        let actual_json: Value = match serde_json::from_slice(&response.body) {
            Ok(value) => value,
            Err(err) => {
                return BodyComparison::ParseError(format!(
                    "invalid JSON body: {err}; body starts with {:?}",
                    bytes_preview(&response.body, 200)
                ))
            }
        };
        let normalized = normalizer.normalize_value(&actual_json, None, None);
        let (diffs, total) = diff_values(expected_json, &normalized, usize::MAX);
        if diffs.is_empty() {
            return BodyComparison::Matched;
        }
        return BodyComparison::JsonDiffs { diffs, total };
    }
    if response.body.is_empty() {
        BodyComparison::Matched
    } else {
        BodyComparison::BodyMismatch {
            expected: "<empty body>".to_string(),
            actual: bytes_preview(&response.body, 200),
        }
    }
}

fn is_implemented(method: &str, path: &str) -> bool {
    if method == "OPTIONS" {
        return true;
    }
    IMPLEMENTED_ROUTES
        .iter()
        .any(|(known_method, known_path)| *known_method == method && *known_path == path)
}

fn known_partial_gap(route: &str) -> Option<&'static KnownPartialGap> {
    KNOWN_PARTIAL_GAPS.iter().find(|gap| gap.route == route)
}

fn diff_within_allowed(path: &str, allowed: &[&str]) -> bool {
    allowed.iter().any(|prefix| {
        path == *prefix
            || path
                .strip_prefix(prefix)
                .map(|rest| rest.starts_with('/'))
                .unwrap_or(false)
    })
}

fn check_envelope(entry: &GoldenEntry, response: &HttpResponseData) -> Vec<String> {
    let mut reasons = Vec::new();
    if response.status != entry.expect.status {
        if entry.expect.status != 404 && response.status == 404 && response.body.is_empty() {
            reasons.push(format!(
                "implemented/documented route answered 404 with an empty body (golden status {})",
                entry.expect.status
            ));
        } else {
            reasons.push(format!(
                "status expected {} got {} (body {:?})",
                entry.expect.status,
                response.status,
                bytes_preview(&response.body, 160)
            ));
        }
    }
    let expected_ct = entry.expect.content_type.clone().unwrap_or_default();
    let actual_ct = response.content_type();
    if !actual_ct.eq_ignore_ascii_case(&expected_ct) {
        reasons.push(format!(
            "content-type expected {:?} got {:?}",
            expected_ct, actual_ct
        ));
    }
    if let Some(expected_headers) = &entry.expect.headers {
        for (name, value) in expected_headers {
            let expected_value = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            match response.header(name) {
                Some(actual) if actual.trim() == expected_value.trim() => {}
                Some(actual) => reasons.push(format!(
                    "header {name} expected {:?} got {:?}",
                    expected_value, actual
                )),
                None => reasons.push(format!(
                    "header {name} missing (expected {:?})",
                    expected_value
                )),
            }
        }
    }
    reasons
}

struct EntryEvaluation {
    outcome: RouteOutcome,
    failure: Option<String>,
}

fn evaluate_entry(
    port: u16,
    entry: &GoldenEntry,
    ws: &Workspace,
    normalizer: &DaemonNormalizer,
    options: &DaemonRestOptions,
) -> EntryEvaluation {
    let is_sse = entry.expect.sse.is_some();
    let expected_sse_events = entry
        .expect
        .sse
        .as_ref()
        .map(|events| events.len())
        .unwrap_or(0);
    let request = build_request_bytes(port, entry, ws);
    let response =
        match http_roundtrip(port, &request, options.timeout, is_sse, expected_sse_events) {
            Ok(response) => response,
            Err(err) => {
                let reason = format!("{}: request failed: {err}", entry.id);
                return EntryEvaluation {
                    outcome: RouteOutcome {
                        id: entry.id.clone(),
                        family: entry.family.clone(),
                        route: entry.route.clone(),
                        golden_status: entry.expect.status,
                        rust_status: None,
                        status: "failed".to_string(),
                        diffs: Vec::new(),
                        reasons: vec![reason.clone()],
                        gap_note: None,
                    },
                    failure: Some(reason),
                };
            }
        };

    // Not-yet-implemented route answering with the documented empty 404
    // fallthrough: record as an expected-missing gap, not a failure.
    if !is_implemented(&entry.request.method, &entry.request.path)
        && response.status == 404
        && response.body.is_empty()
    {
        return EntryEvaluation {
            outcome: RouteOutcome {
                id: entry.id.clone(),
                family: entry.family.clone(),
                route: entry.route.clone(),
                golden_status: entry.expect.status,
                rust_status: Some(response.status),
                status: "expected_missing".to_string(),
                diffs: Vec::new(),
                reasons: Vec::new(),
                gap_note: None,
            },
            failure: None,
        };
    }

    let mut envelope_reasons = check_envelope(entry, &response);
    let body = compare_body(entry, &response, normalizer);

    let mut diffs: Vec<JsonDiff> = Vec::new();
    let mut total_diffs = 0usize;
    let mut body_reason: Option<String> = None;
    match body {
        BodyComparison::Matched => {}
        BodyComparison::JsonDiffs { diffs: all, total } => {
            // Keep up to max_diffs in the report/outcome but filter the full
            // set against documented partial-gap prefixes.
            total_diffs = total;
            diffs = all;
        }
        BodyComparison::TextMismatch(reason) => body_reason = Some(reason),
        BodyComparison::BodyMismatch { expected, actual } => {
            body_reason = Some(format!("body mismatch: expected {expected}, got {actual}"));
        }
        BodyComparison::ParseError(reason) => body_reason = Some(reason),
    }

    if let Some(reason) = &body_reason {
        envelope_reasons.push(reason.clone());
    }

    if !envelope_reasons.is_empty() {
        let recorded_diffs: Vec<JsonDiff> = diffs.iter().take(options.max_diffs).cloned().collect();
        let first = format!(
            "{}{}",
            entry.id,
            envelope_reasons
                .first()
                .map(|r| format!(": {r}"))
                .unwrap_or_default()
        );
        let failure_line = if envelope_reasons.len() > 1 && body_reason.is_none() {
            format!(
                "{}: {}; {}",
                entry.id,
                envelope_reasons[0],
                envelope_reasons[1..].join("; ")
            )
        } else if envelope_reasons.len() > 1 {
            format!("{}: {}", entry.id, envelope_reasons.join("; "))
        } else {
            first
        };
        return EntryEvaluation {
            outcome: RouteOutcome {
                id: entry.id.clone(),
                family: entry.family.clone(),
                route: entry.route.clone(),
                golden_status: entry.expect.status,
                rust_status: Some(response.status),
                status: "failed".to_string(),
                diffs: recorded_diffs,
                reasons: envelope_reasons,
                gap_note: None,
            },
            failure: Some(failure_line),
        };
    }

    if diffs.is_empty() {
        return EntryEvaluation {
            outcome: RouteOutcome {
                id: entry.id.clone(),
                family: entry.family.clone(),
                route: entry.route.clone(),
                golden_status: entry.expect.status,
                rust_status: Some(response.status),
                status: "matched".to_string(),
                diffs: Vec::new(),
                reasons: Vec::new(),
                gap_note: None,
            },
            failure: None,
        };
    }

    // A documented partial gap absorbs only the allowed diff paths; any other
    // divergence still fails the gate.
    if let Some(partial) = known_partial_gap(&entry.route) {
        let all_allowed = diffs
            .iter()
            .all(|diff| diff_within_allowed(&diff.path, partial.allowed_paths));
        if all_allowed {
            let reported: Vec<JsonDiff> = diffs.iter().take(options.max_diffs).cloned().collect();
            return EntryEvaluation {
                outcome: RouteOutcome {
                    id: entry.id.clone(),
                    family: entry.family.clone(),
                    route: entry.route.clone(),
                    golden_status: entry.expect.status,
                    rust_status: Some(response.status),
                    status: "expected_gap".to_string(),
                    diffs: reported,
                    reasons: Vec::new(),
                    gap_note: Some(partial.note.to_string()),
                },
                failure: None,
            };
        }
    }

    let reason = format!(
        "{}: {} field divergence(s) outside the documented gap allowance (first: {})",
        entry.id,
        total_diffs,
        diffs
            .first()
            .map(|diff| format!(
                "{} {}",
                diff.signature(),
                preview(diff.expected.as_deref().unwrap_or(""), 60)
            ))
            .unwrap_or_default()
    );
    EntryEvaluation {
        outcome: RouteOutcome {
            id: entry.id.clone(),
            family: entry.family.clone(),
            route: entry.route.clone(),
            golden_status: entry.expect.status,
            rust_status: Some(response.status),
            status: "failed".to_string(),
            diffs: diffs.into_iter().take(options.max_diffs).collect(),
            reasons: vec![format!("{} field divergence(s)", total_diffs)],
            gap_note: None,
        },
        failure: Some(reason),
    }
}

// ── Driver ──────────────────────────────────────────────────────────────

pub fn execute_daemon_rest(options: &DaemonRestOptions) -> Result<DaemonRestReport, String> {
    let manifest = load_manifest(&options.goldens_dir)?;
    let entries = load_entries(&options.goldens_dir, &manifest)?;

    let mut temp = TempDir::new("daemon-rest")?;
    if options.keep_temp {
        temp.keep();
    }
    let workspace = Workspace::create(temp.path().to_path_buf())?;
    seed_workspace(&manifest, &workspace)?;

    let port = free_port()?;
    let mut daemon = DaemonGuard::spawn(&options.rust_bin, port, &workspace)?;
    wait_for_ready(
        port,
        &workspace.repo_dir,
        &mut daemon,
        options.startup_timeout,
    )?;
    wait_for_dashboard_settled(port, &mut daemon, Duration::from_secs(30))?;

    let normalizer = DaemonNormalizer::new(&workspace);
    let mut routes = Vec::with_capacity(entries.len());
    let mut gate_failures: Vec<String> = Vec::new();
    for entry in &entries {
        let evaluated = evaluate_entry(port, entry, &workspace, &normalizer, options);
        if let Some(failure) = evaluated.failure {
            gate_failures.push(failure);
        }
        routes.push(evaluated.outcome);
    }
    daemon.stop();

    let mut counts = DaemonRestCounts::default();
    for route in &routes {
        counts.total += 1;
        match route.status.as_str() {
            "matched" => counts.matched += 1,
            "expected_missing" => counts.expected_missing += 1,
            "expected_gap" => counts.expected_gap += 1,
            _ => counts.failed += 1,
        }
    }
    let gaps_present = counts.expected_missing + counts.expected_gap > 0;
    let passed = gate_failures.is_empty() && (!options.fail_on_gaps || !gaps_present);
    if options.fail_on_gaps && gaps_present && gate_failures.is_empty() {
        gate_failures.push(format!(
            "--fail-on-gaps: {} expected-missing + {} expected-gap request(s) remain",
            counts.expected_missing, counts.expected_gap
        ));
    }

    let report = DaemonRestReport {
        schema: DAEMON_REST_SCHEMA.to_string(),
        goldens_dir: options.goldens_dir.to_string_lossy().into_owned(),
        rust_bin: options.rust_bin.to_string_lossy().into_owned(),
        seed: format!(
            "seeded {} database(s) and {} corpus file(s) from manifest.json before daemon boot",
            manifest.seed.databases.len(),
            manifest.seed.files.len()
        ),
        normalization: format!(
            "{} path replacement(s); timestamp keys ({}), volatile number keys ({}), ISO timestamps, UUIDs, top-level version, 4-decimal float quantization",
            normalizer.replacements.len(),
            TIMESTAMP_KEYS.len(),
            VOLATILE_NUMBER_KEYS.len()
        ),
        counts,
        routes,
        gate: DaemonRestGate {
            passed,
            failures: gate_failures,
            fail_on_gaps: options.fail_on_gaps,
        },
    };

    if let Some(path) = &options.report {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(&report)
            .map_err(|e| format!("failed to serialize report: {e}"))?;
        fs::write(path, format!("{text}\n"))
            .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    }
    Ok(report)
}

pub fn format_daemon_rest_summary(report: &DaemonRestReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Daemon REST contract: {} ({} requests: {} match, {} expected-missing, {} expected-gap, {} fail)\n",
        if report.gate.passed { "PASS" } else { "FAIL" },
        report.counts.total,
        report.counts.matched,
        report.counts.expected_missing,
        report.counts.expected_gap,
        report.counts.failed
    ));
    out.push_str(&format!("  seed: {}\n", report.seed));
    out.push_str(&format!("  normalization: {}\n", report.normalization));
    if report.counts.expected_missing > 0 {
        out.push_str(&format!(
            "  known gaps — not implemented in Rust yet ({} requests; empty 404):\n",
            report.counts.expected_missing
        ));
        for route in &report.routes {
            if route.status == "expected_missing" {
                out.push_str(&format!(
                    "    gap {} (golden status {})\n",
                    route.route, route.golden_status
                ));
            }
        }
    }
    if report.counts.expected_gap > 0 {
        out.push_str(&format!(
            "  known partial-contract gaps ({} requests):\n",
            report.counts.expected_gap
        ));
        for route in &report.routes {
            if route.status == "expected_gap" {
                out.push_str(&format!(
                    "    partial {} — {}\n",
                    route.route,
                    route
                        .gap_note
                        .as_deref()
                        .unwrap_or("documented post-MVP fields")
                ));
            }
        }
    }
    for failure in &report.gate.failures {
        out.push_str(&format!("  FAILURE: {failure}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizer_matches_capture_rules() {
        let dir = TempDir::new("daemon-diff-norm").unwrap();
        let ws = Workspace::create(dir.path().to_path_buf()).unwrap();
        let normalizer = DaemonNormalizer::new(&ws);
        let repo = Workspace::path_string(&ws.repo_dir);
        let input = json!({
            "version": "3.48.1",
            "root": repo,
            "connectedAt": "2026-12-23T10:00:00.000Z",
            "startedAt": 0,
            "uptime": 7,
            "heap": {"used": 12345, "usedRatio": 0.123456789},
            "decisions": [{"created_at": 1767225600000i64}],
            "id": "11111111-1111-4111-8111-111111111111",
            "nested": {"text": format!("{repo}/src/app.ts"), "version": "1.2.3"}
        });
        let normalized = normalizer.normalize_value(&input, None, None);
        assert_eq!(normalized["version"], "<VERSION>");
        assert_eq!(normalized["nested"]["version"], "1.2.3");
        assert_eq!(normalized["root"], "<PROJECT_ROOT>");
        assert_eq!(normalized["connectedAt"], "<TIMESTAMP>");
        assert_eq!(normalized["startedAt"], 0);
        assert_eq!(normalized["uptime"], "<NUMBER>");
        assert_eq!(normalized["heap"]["used"], "<NUMBER>");
        assert_eq!(normalized["heap"]["usedRatio"], "<NUMBER>");
        assert_eq!(normalized["decisions"][0]["created_at"], "<TIMESTAMP>");
        assert_eq!(normalized["id"], "<UUID>");
        assert_eq!(normalized["nested"]["text"], "<PROJECT_ROOT>/src/app.ts");
    }

    #[test]
    fn sse_and_chunked_parsing() {
        let body = "10\r\ndata: {\"a\":1}\n\n\r\n1a\r\ndata: {\"b\":2}\n\ndata: partial";
        // Note: malformed second chunk length on purpose; only complete chunk decodes.
        let decoded = decode_chunked_bytes(body.as_bytes());
        let text = String::from_utf8_lossy(&decoded);
        let events = parse_sse_events(&text);
        assert_eq!(events, vec![json!({"a": 1})]);
        let events =
            parse_sse_events("data: {\"a\":1}\n\n: ping\n\ndata: {\"b\":2}\n\ndata: partial");
        assert_eq!(events, vec![json!({"a": 1}), json!({"b": 2})]);
    }

    #[test]
    fn partial_gap_prefixes_only_match_segment_boundaries() {
        assert!(diff_within_allowed("/deletedFiles", &["/deletedFiles"]));
        assert!(diff_within_allowed("/topology/subprojects", &["/topology"]));
        assert!(diff_within_allowed(
            "/0/progress/indexing/phase",
            &["/0/progress"]
        ));
        assert!(!diff_within_allowed("/0/progressed", &["/0/progress"]));
        assert!(!diff_within_allowed("/topologyX", &["/topology"]));
    }

    #[test]
    fn load_manifest_reads_committed_goldens() {
        let dir = default_daemon_rest_goldens();
        let manifest = load_manifest(&dir).expect("committed daemon_rest manifest");
        let entries = load_entries(&dir, &manifest).expect("golden entries");
        assert!(
            entries.len() >= 80,
            "expected full captured sequence, got {}",
            entries.len()
        );
        assert!(entries.iter().any(|entry| entry.id == "core.health"));
        assert!(!manifest.seed.databases.is_empty());
    }
}
