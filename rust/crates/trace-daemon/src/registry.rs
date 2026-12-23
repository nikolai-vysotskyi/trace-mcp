// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Global project registry (`<data_dir>/registry.json`) plus the shared
//! project-root guards (dangerous roots, root markers, DB path naming).
//!
//! Wire/disk compatibility: registry keys are resolved absolute roots and each
//! entry carries `name`, `root`, `dbPath`, `lastIndexed` and `addedAt`
//! (`src/registry.ts` `RegistryEntry`). Unknown fields written by the TS
//! implementation are preserved verbatim via `#[serde(flatten)]`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use trace_core::{normalize_abs, project_hash, project_name, TraceError};

use crate::time::{iso8601_now, uuid_v4};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Root markers mirroring `ROOT_MARKERS` in `src/project-root.ts`.
pub const ROOT_MARKERS: &[&str] = &[
    ".git",
    "package.json",
    "go.mod",
    "Cargo.toml",
    "composer.json",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "Gemfile",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "meson.build",
    "Directory.Build.props",
    "pubspec.yaml",
    "mix.exs",
    "Package.swift",
    "build.sbt",
    "dune-project",
    "stack.yaml",
    "cabal.project",
    "rebar.config",
    "project.clj",
    "deno.json",
    "deno.jsonc",
    "bun.lockb",
    "bun.lock",
    "uv.lock",
    "poetry.lock",
    "Pipfile",
];

/// True when `dir` contains at least one project root marker.
pub fn has_root_markers(dir: &Path) -> bool {
    ROOT_MARKERS.iter().any(|marker| dir.join(marker).exists())
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn normalised_str(path: &Path) -> String {
    normalize_abs(path).to_string_lossy().into_owned()
}

pub(crate) fn same_path(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    // macOS `/tmp` -> `/private/tmp`, `/var` -> `/private/var` aliases. Strip
    // the `/private` component while keeping the leading slash so the result
    // still compares equal to a `/tmp/...` (or `/var/...`) spelling.
    let strip_private = |p: &str| {
        p.strip_prefix("/private")
            .filter(|rest| rest.starts_with('/'))
            .map(str::to_string)
    };
    match (strip_private(a), strip_private(b)) {
        (Some(ua), _) if ua == b => true,
        (_, Some(ub)) if a == ub => true,
        (Some(ua), Some(ub)) if ua == ub => true,
        _ => false,
    }
}

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}

/// True when this process is an isolated test/QA context where temporary
/// fixture roots are allowed (`TRACE_MCP_ALLOW_TEST_ROOTS=1`,
/// `TRACE_MCP_MANAGED_BY=test`, `VITEST` or `NODE_ENV=test`; mirrors
/// `isTestContext` in `src/dangerous-root.ts`). A live daemon never sets any
/// of these, so OS temp trees stay rejected in production.
pub fn is_test_context() -> bool {
    env_nonempty("TRACE_MCP_ALLOW_TEST_ROOTS").as_deref() == Some("1")
        || env_nonempty("TRACE_MCP_MANAGED_BY").as_deref() == Some("test")
        || env_nonempty("VITEST").is_some()
        || env_nonempty("NODE_ENV").as_deref() == Some("test")
}

/// Reject obviously-wrong project roots: filesystem root, user home, OS
/// scratch/system trees (`$TMPDIR`, `/tmp`, `/var/tmp`, `/var/folders/**`,
/// `/private/var/db`, ...), top-level system dirs, and trace-mcp's own state
/// tree. Temp trees are allowed only in an isolated test context (see
/// [`is_test_context`]) or when the caller explicitly sets `allow_test_roots`.
pub fn is_dangerous_root(abs_root: &str, data_dir: &Path) -> Option<&'static str> {
    is_dangerous_root_for(abs_root, data_dir, is_test_context())
}

/// Like [`is_dangerous_root`], with an explicit test-context switch so the
/// daemon config can be deterministic instead of reading process environment.
pub fn is_dangerous_root_for(
    abs_root: &str,
    data_dir: &Path,
    allow_test_roots: bool,
) -> Option<&'static str> {
    let abs = normalize_abs(Path::new(abs_root));
    let root_str = abs.to_string_lossy();

    // Filesystem root (`/` POSIX, `C:\` Windows).
    if abs.parent().is_none() || root_str == "/" {
        return Some("filesystem root");
    }
    if is_windows_drive_root(&root_str) {
        return Some("filesystem root");
    }

    // User home directory.
    if let Some(home) = home_dir() {
        let home_str = normalised_str(&home);
        if same_path(&root_str, &home_str) {
            return Some("home directory");
        }
    }

    // OS scratch directory itself (never its subdirectories).
    let temp_str = normalised_str(&std::env::temp_dir());
    if same_path(&root_str, &temp_str) {
        return Some("system directory");
    }

    const SYSTEM_DIRS: &[&str] = &[
        "/Users",
        "/home",
        "/root",
        "/System",
        "/Library",
        "/private",
        "/tmp",
        "/private/tmp",
        "/var",
        "/etc",
        "/bin",
        "/sbin",
        "/usr",
        "/opt",
        "/dev",
        "/Volumes",
        "/Applications",
        "/Network",
        "/cores",
        "/proc",
        "/sys",
    ];
    if SYSTEM_DIRS.iter().any(|dir| same_path(&root_str, dir)) {
        return Some("system directory");
    }

    // Windows top-level system directories (checked on every platform like TS).
    if let Some(tail) = windows_path_tail(&root_str) {
        if tail.is_empty() {
            return Some("filesystem root");
        }
        const WINDOWS_SYSTEM_DIRS: &[&str] = &[
            "windows",
            "windows\\system32",
            "windows\\temp",
            "users",
            "program files",
            "program files (x86)",
            "programdata",
        ];
        if WINDOWS_SYSTEM_DIRS.contains(&tail.as_str()) {
            return Some("system directory");
        }
    }

    // Trace-mcp state directories: configured data dir plus ~/.trace / ~/.trace-mcp.
    let state_roots = trace_state_roots(data_dir);
    if state_roots.iter().any(|dir| is_inside_or_equal(&abs, dir)) {
        return Some("trace state directory");
    }

    // Any path component named `.trace` / `.trace-mcp` is internal state.
    if abs.components().any(|comp| {
        matches!(
            comp,
            Component::Normal(name)
                if name == ".trace" || name == ".trace-mcp"
        )
    }) {
        return Some("trace state directory");
    }

    // OS temp trees (`$TMPDIR`, `/tmp`, `/var/tmp`, macOS per-user
    // `/var/folders/**` and `/private/var/db`). Unlike the exact-root checks
    // above, every descendant is refused: an MCP client spawned in a scratch
    // subdirectory must not auto-register that tree as a project. Isolated
    // test daemons opt back in via `allow_test_roots`.
    if !allow_test_roots && is_under_temp_directory(&abs) {
        return Some("system directory");
    }

    // Overbroad ancestors that *contain* the trace state directory are refused
    // too: registering e.g. the parent of a custom TRACE_MCP_DATA_DIR would
    // index the state tree and everything beside it. Home and `/` are already
    // rejected above; this catches a data dir nested below another directory
    // the user might accidentally point an MCP client at. Skipped in an
    // isolated test context, whose temp HOME lives inside the fixture root.
    if !allow_test_roots && state_roots.iter().any(|dir| is_inside_or_equal(dir, &abs)) {
        return Some("contains trace state directory");
    }

    None
}

/// True when `abs` is inside an OS temporary/system scratch tree. Boundary
/// checked on path components (and `/private` symlink aliases).
fn is_under_temp_directory(abs: &Path) -> bool {
    const TEMP_TREES: &[&str] = &[
        "/tmp",
        "/private/tmp",
        "/var/tmp",
        "/private/var/tmp",
        "/var/folders",
        "/private/var/folders",
        "/var/db",
        "/private/var/db",
    ];
    if TEMP_TREES
        .iter()
        .any(|base| is_inside_or_equal(abs, Path::new(base)))
    {
        return true;
    }
    let mut candidates: Vec<PathBuf> = vec![normalize_abs(&std::env::temp_dir())];
    for key in ["TMPDIR", "TEMP", "TMP"] {
        if let Some(raw) = env_nonempty(key) {
            candidates.push(normalize_abs(Path::new(&raw)));
        }
    }
    candidates
        .iter()
        .any(|candidate| candidate.as_os_str().len() > 1 && is_inside_or_equal(abs, candidate))
}

fn trace_state_roots(data_dir: &Path) -> Vec<PathBuf> {
    let mut roots = vec![normalize_abs(data_dir)];
    if let Some(home) = home_dir() {
        roots.push(normalize_abs(&home.join(".trace")));
        roots.push(normalize_abs(&home.join(".trace-mcp")));
    }
    for key in ["TRACE_MCP_DATA_DIR", "TRACE_MCP_HOME", "TRACE_HOME"] {
        if let Some(raw) = std::env::var_os(key) {
            let raw = raw.to_string_lossy();
            if raw.is_empty() {
                continue;
            }
            let expanded: PathBuf = match raw.strip_prefix('~') {
                Some(rest) => {
                    let rest = rest.trim_start_matches(['/', '\\']);
                    match home_dir() {
                        Some(home) if rest.is_empty() => home,
                        Some(home) => home.join(rest),
                        None => PathBuf::from(raw.as_ref()),
                    }
                }
                None => PathBuf::from(raw.as_ref()),
            };
            roots.push(normalize_abs(&expanded));
        }
    }
    roots
}

fn is_inside_or_equal(candidate: &Path, target: &Path) -> bool {
    let variants = |path: &Path| {
        let mut out = vec![path.to_path_buf()];
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix("/private") {
            if rest.starts_with('/') {
                // Rebuild the absolute `/tmp/...` spelling from
                // `/private/tmp/...` (Path::strip_prefix drops the leading `/`).
                out.push(PathBuf::from(rest.to_string()));
            }
        }
        out
    };
    let candidates = variants(candidate);
    let targets = variants(target);
    candidates
        .iter()
        .any(|c| targets.iter().any(|t| c == t || c.starts_with(t)))
}

fn is_windows_drive_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn windows_path_tail(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    if bytes[2] != b'\\' && bytes[2] != b'/' {
        return None;
    }
    let tail = path[3..]
        .split(['\\', '/'])
        .filter(|seg| !seg.is_empty())
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase();
    Some(tail)
}

/// Default per-project SQLite path for an explicit data directory:
/// `<data_dir>/index/<projectName>-<projectHash12>.db`.
pub fn db_path_for(data_dir: &Path, project_root: &str) -> PathBuf {
    let abs = normalize_abs(Path::new(project_root));
    let abs_str = abs.to_string_lossy();
    let name = project_name(&abs_str);
    let hash = project_hash(&abs_str);
    normalize_abs(data_dir)
        .join("index")
        .join(format!("{name}-{hash}.db"))
}

/// Ephemeral per-project SQLite path for unpersisted (read-mostly) roots:
/// `<data_dir>/index/ephemeral/<projectName>-<projectHash12>.db`
/// (`getDbPath(root, { ephemeral: true })` / `EPHEMERAL_INDEX_DIR`).
pub fn ephemeral_db_path_for(data_dir: &Path, project_root: &str) -> PathBuf {
    let abs = normalize_abs(Path::new(project_root));
    let abs_str = abs.to_string_lossy();
    let name = project_name(&abs_str);
    let hash = project_hash(&abs_str);
    normalize_abs(data_dir)
        .join("index")
        .join("ephemeral")
        .join(format!("{name}-{hash}.db"))
}

/// One persistent registry row (`RegistryEntry` in `src/registry.ts`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegistryEntry {
    pub name: String,
    pub root: String,
    #[serde(rename = "dbPath")]
    pub db_path: String,
    #[serde(rename = "lastIndexed", default)]
    pub last_indexed: Option<String>,
    #[serde(rename = "addedAt")]
    pub added_at: String,
    /// Unknown/optional fields from the TS schema (`type`, `children`,
    /// `explicit`, `remoteIdentity`, `pendingReindexForVersion`, ...) kept
    /// verbatim so Rust writes never drop them.
    #[serde(flatten, default)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    #[serde(default)]
    projects: BTreeMap<String, RegistryEntry>,
}

impl Default for RegistryFile {
    fn default() -> Self {
        Self {
            version: 1,
            projects: BTreeMap::new(),
        }
    }
}

const DANGEROUS_REGISTRY_KEYS: &[&str] = &["__proto__", "constructor", "prototype"];

/// JS truthiness for the optional registry-extra flags (`explicit`,
/// `autoRegisterNoticedAt`): a TS entry object stores them verbatim.
fn json_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

fn map_get_alias_ref<'a>(
    map: &'a BTreeMap<String, RegistryEntry>,
    root: &str,
) -> Option<&'a RegistryEntry> {
    let abs = normalize_abs(Path::new(root));
    let key = abs.to_string_lossy();
    if let Some(entry) = map.get(key.as_ref()) {
        return Some(entry);
    }
    // Alias-tolerant lookup: `/tmp/x` vs `/private/tmp/x` on macOS.
    let real = fs::canonicalize(&abs).ok()?;
    let real_key = real.to_string_lossy();
    if let Some(entry) = map.get(real_key.as_ref()) {
        return Some(entry);
    }
    for entry in map.values() {
        if let Ok(entry_real) = fs::canonicalize(&entry.root) {
            if entry_real == real {
                return Some(entry);
            }
        }
    }
    None
}

fn map_get_alias(map: &BTreeMap<String, RegistryEntry>, root: &str) -> Option<RegistryEntry> {
    map_get_alias_ref(map, root).cloned()
}

fn map_key_alias(map: &BTreeMap<String, RegistryEntry>, root: &str) -> Option<String> {
    let abs = normalize_abs(Path::new(root));
    let key = abs.to_string_lossy().into_owned();
    if map.contains_key(&key) {
        return Some(key);
    }
    let real = fs::canonicalize(&abs).ok()?;
    let real_key = real.to_string_lossy().into_owned();
    if map.contains_key(&real_key) {
        return Some(real_key);
    }
    for (entry_key, entry) in map {
        if let Ok(entry_real) = fs::canonicalize(&entry.root) {
            if entry_real == real {
                return Some(entry_key.clone());
            }
        }
    }
    None
}

/// First registered strict ancestor of `root` (never `root` itself).
fn registered_strict_ancestor(
    projects: &BTreeMap<String, RegistryEntry>,
    root: &Path,
) -> Option<String> {
    let mut dir = root.parent();
    while let Some(current) = dir {
        if let Some(entry) = map_get_alias_ref(projects, current.to_string_lossy().as_ref()) {
            return Some(entry.root.clone());
        }
        dir = current.parent();
    }
    None
}

type FileMeta = (SystemTime, u64);

fn file_meta(path: &Path) -> Option<FileMeta> {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok().map(|modified| (modified, meta.len())))
}

struct RegistryCache {
    file: RegistryFile,
    meta: Option<FileMeta>,
}

/// How recent a file write must be before we bypass the mtime/size cache
/// (mirrors TS `MTIME_GRANULARITY_MS = 50`: coarse filesystems can give two
/// writes the same timestamp).
const MTIME_GRANULARITY_MS: u128 = 50;

/// In-process handle to `<data_dir>/registry.json` with atomic writes and
/// cross-process reload (mtime + size invalidation) before reads and saves.
pub struct RegistryStore {
    path: PathBuf,
    /// Mirrors the owning daemon's test-root policy so the single registration
    /// choke point rejects OS temp trees on a live daemon but keeps isolated
    /// test fixtures working.
    allow_test_roots: bool,
    inner: Mutex<RegistryCache>,
}

impl RegistryStore {
    /// Load the registry from `<data_dir>/registry.json` (missing/corrupt
    /// files read as an empty v1 registry, matching `loadRegistry`).
    pub fn load(data_dir: &Path) -> Self {
        Self::load_with_policy(data_dir, is_test_context())
    }

    /// Like [`RegistryStore::load`] with an explicit test-root policy for the
    /// registration guard (daemons pass `DaemonConfig.allow_test_roots`).
    pub fn load_with_policy(data_dir: &Path, allow_test_roots: bool) -> Self {
        let path = normalize_abs(data_dir).join("registry.json");
        let (file, meta) = read_registry_file_with_meta(&path);
        Self {
            path,
            allow_test_roots,
            inner: Mutex::new(RegistryCache { file, meta }),
        }
    }

    /// Path of the backing `registry.json`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reload from disk when the file changed externally (mtime/size), or when
    /// the file is younger than one filesystem timestamp tick. Must be called
    /// with the store lock held.
    fn sync_locked(&self, cache: &mut RegistryCache) {
        let meta = file_meta(&self.path);
        let young = meta
            .as_ref()
            .map(|(modified, _)| {
                SystemTime::now()
                    .duration_since(*modified)
                    .map(|elapsed| elapsed.as_millis() < MTIME_GRANULARITY_MS)
                    .unwrap_or(true)
            })
            .unwrap_or(false);
        if meta != cache.meta || (young && cache.meta.is_some()) {
            let (file, actual_meta) = read_registry_file_with_meta(&self.path);
            cache.file = file;
            cache.meta = actual_meta;
        }
    }

    /// All registered entries (sorted by root because the map is a `BTreeMap`).
    pub fn list(&self) -> Vec<RegistryEntry> {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        guard.file.projects.values().cloned().collect()
    }

    /// Look up one entry by exact root or filesystem alias.
    pub fn get(&self, root: &str) -> Option<RegistryEntry> {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        map_get_alias(&guard.file.projects, root)
    }

    /// Resolve a registered root (or alias) to its canonical root string
    /// without cloning the whole entry (including `extra` fields).
    pub fn root_for(&self, root: &str) -> Option<String> {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        map_get_alias_ref(&guard.file.projects, root).map(|entry| entry.root.clone())
    }

    /// Normalised DB path for a registered root, without cloning the entry.
    pub fn db_path_for(&self, root: &str) -> Option<PathBuf> {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        map_get_alias_ref(&guard.file.projects, root)
            .map(|entry| normalize_abs(Path::new(&entry.db_path)))
    }

    /// True when `root` (or its filesystem alias) is registered.
    pub fn contains(&self, root: &str) -> bool {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        map_get_alias_ref(&guard.file.projects, root).is_some()
    }

    /// Registered root strings only (no per-entry clone).
    pub fn roots(&self) -> Vec<String> {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        guard
            .file
            .projects
            .values()
            .map(|entry| entry.root.clone())
            .collect()
    }

    /// True when another registered root references the same `db_path`.
    pub fn db_shared_with_sibling(&self, db_path: &Path, root: &str) -> bool {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        guard
            .file
            .projects
            .values()
            .any(|entry| entry.root != root && normalize_abs(Path::new(&entry.db_path)) == db_path)
    }

    /// Register `root` unless it already exists. Existing rows keep their
    /// original `dbPath`/`addedAt` (and any TS-specific extra fields).
    ///
    /// Reloads external writes first, and rolls the in-memory insert back
    /// when the persistence write fails so a failed registration can never be
    /// reported as successful or mask a later retry.
    pub fn register(&self, root: &str, db_path: &str) -> Result<RegistryEntry, TraceError> {
        let abs = normalize_abs(Path::new(root));
        let root_str = abs.to_string_lossy().into_owned();
        let data_dir = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        if let Some(reason) = is_dangerous_root_for(&root_str, &data_dir, self.allow_test_roots) {
            return Err(TraceError::InvalidInput(format!(
                "refusing to register \"{root_str}\" as a project: {reason}"
            )));
        }
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        if let Some(existing) = map_get_alias(&guard.file.projects, &root_str) {
            return Ok(existing);
        }
        if let Some(ancestor) = registered_strict_ancestor(&guard.file.projects, &abs) {
            return Err(TraceError::InvalidInput(format!(
                "root \"{root_str}\" is inside already-registered project \"{ancestor}\"; \
                 use the registered parent instead"
            )));
        }
        let entry = RegistryEntry {
            name: project_name(&root_str),
            root: root_str.clone(),
            db_path: normalize_abs(Path::new(db_path))
                .to_string_lossy()
                .into_owned(),
            last_indexed: None,
            added_at: iso8601_now(),
            extra: Map::new(),
        };
        guard.file.projects.insert(root_str.clone(), entry.clone());
        if let Err(err) = self.save_locked(&mut guard) {
            guard.file.projects.remove(&root_str);
            return Err(err);
        }
        Ok(entry)
    }

    /// Remove `root` from the registry, returning the removed row if present.
    ///
    /// Also strips the removed root from every multi-root entry's `children`
    /// list (the TS schema stores that list in `extra`) so a stale child path
    /// can never resurface from the parent row across restarts.
    pub fn unregister(&self, root: &str) -> Option<RegistryEntry> {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        let key = map_key_alias(&guard.file.projects, root)?;
        let removed = guard.file.projects.remove(&key)?;
        let mut stripped = false;
        for entry in guard.file.projects.values_mut() {
            let Some(Value::Array(children)) = entry.extra.get_mut("children") else {
                continue;
            };
            let before = children.len();
            children.retain(|child| match child.as_str() {
                Some(child) => !same_path(child, &removed.root),
                None => true,
            });
            if children.len() != before {
                stripped = true;
            }
        }
        if let Err(err) = self.save_locked(&mut guard) {
            eprintln!("trace-daemon: failed to persist registry after unregister: {err}");
            guard.file.projects.insert(key, removed);
            return None;
        }
        if stripped {
            eprintln!(
                "trace-daemon: removed {} from parent children list(s)",
                removed.root
            );
        }
        Some(removed)
    }

    /// Stamp `lastIndexed` (ISO-8601) for a registered root and persist.
    pub fn update_last_indexed(&self, root: &str, timestamp: &str) {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        let Some(key) = map_key_alias(&guard.file.projects, root) else {
            return;
        };
        let Some(entry) = guard.file.projects.get_mut(&key) else {
            return;
        };
        let previous = entry.last_indexed.clone();
        entry.last_indexed = Some(timestamp.to_string());
        if let Err(err) = self.save_locked(&mut guard) {
            eprintln!("trace-daemon: failed to persist registry lastIndexed: {err}");
            if let Some(entry) = guard.file.projects.get_mut(&key) {
                entry.last_indexed = previous;
            }
        }
    }

    /// Claim the one-time auto-registration notice for `root`
    /// (`claimAutoRegisterNotice` in `src/registry.ts`, #936).
    ///
    /// True exactly once per registry entry: the first caller stamps
    /// `autoRegisterNoticedAt` and persists; every later caller reads it back
    /// and gets false. A root the user registered deliberately (`explicit`)
    /// and one that never reached `registry.json` answer false too.
    pub fn claim_auto_register_notice(&self, root: &str) -> bool {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        let Some(key) = map_key_alias(&guard.file.projects, root) else {
            return false;
        };
        let Some(entry) = guard.file.projects.get_mut(&key) else {
            return false;
        };
        if json_truthy(entry.extra.get("explicit"))
            || json_truthy(entry.extra.get("autoRegisterNoticedAt"))
        {
            return false;
        }
        let previous = entry
            .extra
            .insert("autoRegisterNoticedAt".into(), Value::String(iso8601_now()));
        if let Err(err) = self.save_locked(&mut guard) {
            eprintln!("trace-daemon: failed to persist autoRegisterNoticedAt: {err}");
            if let Some(entry) = guard.file.projects.get_mut(&key) {
                match previous {
                    Some(value) => {
                        entry.extra.insert("autoRegisterNoticedAt".into(), value);
                    }
                    None => {
                        entry.extra.remove("autoRegisterNoticedAt");
                    }
                }
            }
            return false;
        }
        true
    }

    /// Walk up from `root` and return the first registered ancestor-or-self,
    /// mirroring `resolveRegisteredAncestor` (`src/registry.ts`).
    pub fn resolve_ancestor(&self, root: &str) -> Option<RegistryEntry> {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        let abs = normalize_abs(Path::new(root));
        let mut dir = Some(abs.as_path());
        while let Some(current) = dir {
            if let Some(entry) =
                map_get_alias_ref(&guard.file.projects, current.to_string_lossy().as_ref())
            {
                return Some(entry.clone());
            }
            dir = current.parent();
        }
        None
    }

    /// Like [`RegistryStore::resolve_ancestor`] but only returns the root.
    pub fn resolve_ancestor_root(&self, root: &str) -> Option<String> {
        let mut guard = self.lock();
        self.sync_locked(&mut guard);
        let abs = normalize_abs(Path::new(root));
        let mut dir = Some(abs.as_path());
        while let Some(current) = dir {
            if let Some(entry) =
                map_get_alias_ref(&guard.file.projects, current.to_string_lossy().as_ref())
            {
                return Some(entry.root.clone());
            }
            dir = current.parent();
        }
        None
    }

    /// Most-specific known root for a client cwd: registered ancestor if any,
    /// otherwise the raw normalised path (mirrors `resolveDeepestKnownRoot`).
    pub fn resolve_deepest_known_root(&self, root: &str) -> String {
        match self.resolve_ancestor_root(root) {
            Some(root) => root,
            None => normalize_abs(Path::new(root))
                .to_string_lossy()
                .into_owned(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RegistryCache> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save_locked(&self, cache: &mut RegistryCache) -> Result<(), TraceError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let rendered = serde_json::to_string_pretty(&cache.file)
            .map_err(|e| TraceError::Parse(format!("serialize registry: {e}")))?;
        let tmp = self.path.with_file_name(format!(
            ".registry.json.tmp.{}.{}.{}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::SeqCst),
            uuid_v4()
        ));
        fs::write(&tmp, format!("{rendered}\n"))?;
        match fs::rename(&tmp, &self.path) {
            Ok(()) => {
                cache.meta = file_meta(&self.path);
                Ok(())
            }
            Err(first) => {
                // Windows cannot rename over an existing file.
                if fs::remove_file(&self.path).is_ok() && fs::rename(&tmp, &self.path).is_ok() {
                    cache.meta = file_meta(&self.path);
                    Ok(())
                } else {
                    let _ = fs::remove_file(&tmp);
                    Err(TraceError::Io(first))
                }
            }
        }
    }
}

fn read_registry_file_with_meta(path: &Path) -> (RegistryFile, Option<FileMeta>) {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return (RegistryFile::default(), None),
    };
    let meta = file
        .metadata()
        .ok()
        .and_then(|meta| meta.modified().ok().map(|modified| (modified, meta.len())));
    let mut raw = String::new();
    if file.read_to_string(&mut raw).is_err() {
        return (RegistryFile::default(), meta);
    }
    let mut parsed: RegistryFile = match serde_json::from_str(&raw) {
        Ok(parsed) => parsed,
        Err(_) => return (RegistryFile::default(), meta),
    };
    if parsed.version != 1 {
        return (RegistryFile::default(), meta);
    }
    for key in DANGEROUS_REGISTRY_KEYS {
        parsed.projects.remove(*key);
    }
    (parsed, meta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_testkit::TempDir;

    /// Unit tests create their fixtures under the OS temp tree; opt into the
    /// same isolated-test policy the daemon uses for `allow_test_roots`.
    fn test_store(data: &Path) -> RegistryStore {
        RegistryStore::load_with_policy(data, true)
    }

    #[test]
    fn db_path_matches_ts_naming() {
        let data = Path::new("/data/trace");
        let root = "/work/my-app";
        let path = db_path_for(data, root);
        let expected = format!(
            "/data/trace/index/{}-{}.db",
            project_name(root),
            project_hash(root)
        );
        assert_eq!(path.to_string_lossy(), expected);
    }

    #[test]
    fn root_markers_detected() {
        let tmp = TempDir::new("markers");
        let root = tmp.path();
        assert!(!has_root_markers(root));
        fs::write(root.join("package.json"), "{}").unwrap();
        assert!(has_root_markers(root));
        let plain = root.join("nested");
        fs::create_dir_all(&plain).unwrap();
        assert!(!has_root_markers(&plain));
    }

    #[test]
    fn dangerous_roots_reject_os_temp_trees_but_allow_isolated_test_roots() {
        let tmp = TempDir::new("danger");
        let data = tmp.db_path().parent().unwrap().join("data");
        // Production context: OS temp/system trees are rejected at every depth.
        assert_eq!(
            is_dangerous_root_for("/", &data, false),
            Some("filesystem root")
        );
        if let Some(home) = home_dir() {
            assert_eq!(
                is_dangerous_root_for(home.to_string_lossy().as_ref(), &data, false),
                Some("home directory")
            );
        }
        let temp = std::env::temp_dir();
        assert_eq!(
            is_dangerous_root_for(temp.to_string_lossy().as_ref(), &data, false),
            Some("system directory")
        );
        for path in [
            "/tmp",
            "/tmp/some-project",
            "/private/tmp/some-project",
            "/var/tmp/some-project",
            "/private/var/tmp/some-project",
            "/var/folders/ab/cd/T/some-project",
            "/private/var/folders/ab/cd/T/some-project",
            "/private/var/db/anything",
            "/etc",
        ] {
            assert_eq!(
                is_dangerous_root_for(path, &data, false),
                Some("system directory"),
                "expected {path} to be rejected"
            );
        }
        // The configured data dir and subpaths are internal state.
        assert_eq!(
            is_dangerous_root_for(data.to_string_lossy().as_ref(), &data, false),
            Some("trace state directory")
        );
        assert_eq!(
            is_dangerous_root_for(data.join("index").to_string_lossy().as_ref(), &data, false),
            Some("trace state directory")
        );
        // An isolated test daemon may index temp fixtures, but never state dirs.
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        assert_eq!(
            is_dangerous_root_for(repo.to_string_lossy().as_ref(), &data, true),
            None
        );
        assert_eq!(
            is_dangerous_root_for(data.to_string_lossy().as_ref(), &data, true),
            Some("trace state directory")
        );
        assert_eq!(
            is_dangerous_root_for(std::env::temp_dir().to_string_lossy().as_ref(), &data, true),
            Some("system directory")
        );

        // An overbroad ancestor that contains the configured state dir is
        // refused on a live daemon, and exempt in an isolated test context.
        let custom_root = Path::new("/Users/someone/workspace");
        let nested_data = custom_root.join("app/.trace-state");
        assert_eq!(
            is_dangerous_root_for(custom_root.to_string_lossy().as_ref(), &nested_data, false),
            Some("contains trace state directory")
        );
        assert_eq!(
            is_dangerous_root_for(custom_root.to_string_lossy().as_ref(), &nested_data, true),
            None
        );
    }

    #[test]
    fn unregister_strips_removed_root_from_parent_children() {
        let tmp = TempDir::new("unregister-children");
        let data = tmp.db_path().parent().unwrap().join("data");
        let repo = tmp.path().join("monorepo");
        let child = repo.join("packages/app");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir_all(&data).unwrap();
        let repo_root = normalize_abs(&repo).to_string_lossy().into_owned();
        let child_root = normalize_abs(&child).to_string_lossy().into_owned();

        // Seed a multi-root parent entry carrying the child (plus the child's
        // own row) before loading the store.
        let mut projects = serde_json::Map::new();
        projects.insert(
            repo_root.clone(),
            serde_json::json!({
                "name": "monorepo",
                "root": repo_root,
                "dbPath": db_path_for(&data, &repo_root).to_string_lossy(),
                "addedAt": "2026-01-01T00:00:00.000Z",
                "type": "multi-root",
                "children": [child_root.clone()],
            }),
        );
        projects.insert(
            child_root.clone(),
            serde_json::json!({
                "name": "app",
                "root": child_root,
                "dbPath": db_path_for(&data, &child_root).to_string_lossy(),
                "addedAt": "2026-01-01T00:00:00.000Z",
            }),
        );
        let seeded = serde_json::json!({ "version": 1, "projects": projects });
        fs::write(
            data.join("registry.json"),
            serde_json::to_string(&seeded).unwrap(),
        )
        .unwrap();

        let store = test_store(&data);
        assert!(store.unregister(&child_root).is_some());

        let raw = fs::read_to_string(store.path()).unwrap();
        let value: Value = serde_json::from_str(&raw).unwrap();
        assert!(value["projects"][&child_root].is_null());
        let children = value["projects"][&repo_root]["children"]
            .as_array()
            .unwrap_or_else(|| panic!("parent children array survives: {value}"));
        assert!(
            children.is_empty(),
            "removed child must be stripped from parent children: {value}"
        );
    }

    #[test]
    fn same_path_handles_macos_private_aliases() {
        assert!(same_path("/private/tmp/foo", "/tmp/foo"));
        assert!(same_path("/tmp/foo", "/private/tmp/foo"));
        assert!(same_path(
            "/private/var/folders/a/T/x",
            "/var/folders/a/T/x"
        ));
        assert!(same_path("/private", "/private"));
        assert!(!same_path("/private/tmp/foo", "/tmp/bar"));
        assert!(is_inside_or_equal(
            Path::new("/private/tmp/foo/bar"),
            Path::new("/tmp/foo")
        ));
        assert!(is_inside_or_equal(
            Path::new("/tmp/foo/bar"),
            Path::new("/private/tmp/foo")
        ));
    }

    #[test]
    fn registering_under_an_existing_ancestor_is_rejected() {
        let tmp = TempDir::new("nested-register");
        let data = tmp.db_path().parent().unwrap().join("data");
        let repo = tmp.path().join("repo");
        let nested = repo.join("packages").join("app");
        fs::create_dir_all(&nested).unwrap();
        let root = normalize_abs(&repo).to_string_lossy().into_owned();
        let nested_root = normalize_abs(&nested).to_string_lossy().into_owned();
        let store = test_store(&data);
        store
            .register(&root, db_path_for(&data, &root).to_string_lossy().as_ref())
            .unwrap();
        let err = store
            .register(
                &nested_root,
                db_path_for(&data, &nested_root).to_string_lossy().as_ref(),
            )
            .expect_err("nested registration must be rejected");
        assert!(err.to_string().contains("already-registered"), "{err}");
        assert_eq!(store.list().len(), 1);
        // Idempotent re-register of the ancestor itself still succeeds.
        assert!(store
            .register(&root, db_path_for(&data, &root).to_string_lossy().as_ref())
            .is_ok());
    }

    #[test]
    fn registry_roundtrips_preserves_extras_and_aliases() {
        let tmp = TempDir::new("registry");
        let data = tmp.db_path().parent().unwrap().join("data");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let root = normalize_abs(&repo).to_string_lossy().into_owned();
        let db_path = db_path_for(&data, &root);
        let store = test_store(&data);
        assert!(store.list().is_empty());

        let entry = store
            .register(&root, db_path.to_string_lossy().as_ref())
            .unwrap();
        assert_eq!(entry.name, "repo");
        assert_eq!(entry.root, root);
        assert!(entry.last_indexed.is_none());
        assert!(store.path().is_file());

        // Idempotent re-register preserves addedAt/lastIndexed.
        store.update_last_indexed(&root, "2026-01-01T00:00:00.000Z");
        let again = store
            .register(&root, db_path.to_string_lossy().as_ref())
            .unwrap();
        assert_eq!(
            again.last_indexed.as_deref(),
            Some("2026-01-01T00:00:00.000Z")
        );

        // Unknown TS fields survive a reload + write cycle.
        {
            let raw = fs::read_to_string(store.path()).unwrap();
            let mut value: Value = serde_json::from_str(&raw).unwrap();
            value["projects"][&root]["explicit"] = Value::Bool(true);
            value["projects"][&root]["remoteIdentity"] = Value::String("github.com/a/b".into());
            fs::write(store.path(), serde_json::to_string(&value).unwrap()).unwrap();
        }
        let reloaded = test_store(&data);
        let got = reloaded.get(&root).unwrap();
        assert_eq!(got.extra.get("explicit"), Some(&Value::Bool(true)));
        assert_eq!(
            got.extra.get("remoteIdentity"),
            Some(&Value::String("github.com/a/b".into()))
        );

        // Ancestor lookup returns the registered parent for a subdirectory.
        let sub = repo.join("src");
        fs::create_dir_all(&sub).unwrap();
        let ancestor = reloaded
            .resolve_ancestor(sub.to_string_lossy().as_ref())
            .unwrap();
        assert_eq!(ancestor.root, root);
        assert_eq!(
            reloaded.resolve_deepest_known_root(sub.to_string_lossy().as_ref()),
            root
        );

        let removed = reloaded.unregister(&root).unwrap();
        assert_eq!(removed.root, root);
        assert!(reloaded.list().is_empty());
    }

    #[test]
    fn claim_auto_register_notice_is_once_per_non_explicit_entry() {
        let tmp = TempDir::new("registry-notice");
        let data = tmp.db_path().parent().unwrap().join("data");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let root = normalize_abs(&repo).to_string_lossy().into_owned();
        let store = test_store(&data);
        // Unregistered root: nothing claimed.
        assert!(!store.claim_auto_register_notice(&root));
        store
            .register(&root, db_path_for(&data, &root).to_string_lossy().as_ref())
            .unwrap();
        // First claim stamps + persists `autoRegisterNoticedAt`.
        assert!(store.claim_auto_register_notice(&root));
        let raw: Value = serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
        assert!(raw["projects"][&root]["autoRegisterNoticedAt"]
            .as_str()
            .is_some_and(|value| !value.is_empty()));
        // Second claim (even after a reload) is refused.
        let reloaded = test_store(&data);
        assert!(!reloaded.claim_auto_register_notice(&root));

        // A deliberately registered (`explicit`) entry is never owed a notice.
        let repo2 = tmp.path().join("repo2");
        fs::create_dir_all(&repo2).unwrap();
        let root2 = normalize_abs(&repo2).to_string_lossy().into_owned();
        reloaded
            .register(
                &root2,
                db_path_for(&data, &root2).to_string_lossy().as_ref(),
            )
            .unwrap();
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
        raw["projects"][&root2]["explicit"] = Value::Bool(true);
        fs::write(store.path(), serde_json::to_string(&raw).unwrap()).unwrap();
        assert!(!reloaded.claim_auto_register_notice(&root2));
    }

    #[test]
    fn borrowed_lookups_and_shared_db_detection() {
        let tmp = TempDir::new("registry-borrowed");
        let data = tmp.db_path().parent().unwrap().join("data");
        let repo_a = tmp.path().join("a");
        let repo_b = tmp.path().join("b");
        fs::create_dir_all(&repo_a).unwrap();
        fs::create_dir_all(&repo_b).unwrap();
        let root_a = normalize_abs(&repo_a).to_string_lossy().into_owned();
        let root_b = normalize_abs(&repo_b).to_string_lossy().into_owned();
        let shared_db = db_path_for(&data, &root_a);
        let store = test_store(&data);
        store
            .register(&root_a, shared_db.to_string_lossy().as_ref())
            .unwrap();
        store
            .register(&root_b, shared_db.to_string_lossy().as_ref())
            .unwrap();

        assert!(store.contains(&root_a));
        assert_eq!(store.root_for(&root_a).as_deref(), Some(root_a.as_str()));
        assert_eq!(store.db_path_for(&root_a).as_ref(), Some(&shared_db));
        assert_eq!(
            store.roots(),
            vec![root_a.clone(), root_b.clone()],
            "roots keep BTreeMap order"
        );
        assert!(store.db_shared_with_sibling(&shared_db, &root_a));
        assert!(
            store.db_shared_with_sibling(&shared_db, "not-a-registered-root"),
            "any sibling root keeps the DB"
        );
        store.unregister(&root_b);
        assert!(!store.db_shared_with_sibling(&shared_db, &root_a));
    }

    #[test]
    fn corrupt_or_foreign_registry_reads_as_empty() {
        let tmp = TempDir::new("bad-registry");
        let data = tmp.db_path().parent().unwrap().join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("registry.json"), "{ not json").unwrap();
        assert!(test_store(&data).list().is_empty());
        fs::write(
            data.join("registry.json"),
            r#"{"version":2,"projects":{"x":{"name":"x","root":"x","dbPath":"x","addedAt":"t"}}}"#,
        )
        .unwrap();
        assert!(test_store(&data).list().is_empty());
    }

    #[test]
    fn register_rolls_back_in_memory_entry_when_persistence_fails() {
        let tmp = TempDir::new("registry-save-fail");
        let data = tmp.db_path().parent().unwrap().join("data");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let root = normalize_abs(&repo).to_string_lossy().into_owned();
        let db_path = db_path_for(&data, &root);
        let store = test_store(&data);

        // A directory at registry.json makes the atomic rename fail.
        fs::create_dir_all(store.path()).unwrap();
        let err = store
            .register(&root, db_path.to_string_lossy().as_ref())
            .expect_err("persistence must fail");
        assert!(!err.to_string().is_empty());
        assert!(
            store.list().is_empty(),
            "failed insert must not remain in memory"
        );
        assert!(store.get(&root).is_none());

        // Retrying after the cause is fixed registers and persists normally.
        fs::remove_dir(store.path()).unwrap();
        let entry = store
            .register(&root, db_path.to_string_lossy().as_ref())
            .unwrap();
        assert_eq!(entry.root, root);
        assert_eq!(store.list().len(), 1);
        assert!(store.path().is_file());
    }

    #[test]
    fn reloads_external_registry_changes_before_reads_and_saves() {
        let tmp = TempDir::new("registry-reload");
        let data = tmp.db_path().parent().unwrap().join("data");
        let repo_a = tmp.path().join("a");
        let repo_b = tmp.path().join("b");
        fs::create_dir_all(&repo_a).unwrap();
        fs::create_dir_all(&repo_b).unwrap();
        let root_a = normalize_abs(&repo_a).to_string_lossy().into_owned();
        let root_b = normalize_abs(&repo_b).to_string_lossy().into_owned();
        let db_a = db_path_for(&data, &root_a);
        let db_b = db_path_for(&data, &root_b);
        let store = test_store(&data);
        store
            .register(&root_a, db_a.to_string_lossy().as_ref())
            .unwrap();

        // Another process adds a project while this store holds a snapshot.
        let mut raw: Value =
            serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
        raw["projects"][&root_b] = serde_json::json!({
            "name": "b",
            "root": root_b,
            "dbPath": db_b.to_string_lossy(),
            "lastIndexed": null,
            "addedAt": "2026-01-01T00:00:00.000Z"
        });
        fs::write(store.path(), serde_json::to_string_pretty(&raw).unwrap()).unwrap();

        // Reads see the external addition...
        let listed = store.list();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().any(|entry| entry.root == root_b));
        assert!(store.get(&root_b).is_some());

        // ...and the next mutation preserves it instead of clobbering the file.
        store.update_last_indexed(&root_a, "2026-02-02T00:00:00.000Z");
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
        assert_eq!(
            saved["projects"][&root_a]["lastIndexed"],
            "2026-02-02T00:00:00.000Z"
        );
        assert!(saved["projects"].get(&root_b).is_some());

        // An external removal is also picked up (no resurrected entry).
        let mut without_a = saved.clone();
        without_a["projects"]
            .as_object_mut()
            .unwrap()
            .remove(&root_a);
        fs::write(
            store.path(),
            serde_json::to_string_pretty(&without_a).unwrap(),
        )
        .unwrap();
        assert!(store.get(&root_a).is_none());
        let listed = store.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].root, root_b);
        store.update_last_indexed(&root_b, "2026-03-03T00:00:00.000Z");
        let final_raw: Value =
            serde_json::from_str(&fs::read_to_string(store.path()).unwrap()).unwrap();
        assert!(final_raw["projects"].get(&root_a).is_none());
        assert_eq!(
            final_raw["projects"][&root_b]["lastIndexed"],
            "2026-03-03T00:00:00.000Z"
        );
    }
}
