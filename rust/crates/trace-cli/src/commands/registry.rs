// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Global project registry (`<data_dir>/registry.json`) and DB-family
//! helpers mirroring `src/registry.ts` / `src/utils/db-family.ts`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::paths::{
    atomic_write_json, ensure_global_dirs, file_mtime_ms, now_iso8601, parse_iso_ms, Paths,
};

/// One registered project row.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryEntry {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub db_path: String,
    #[serde(default)]
    pub last_indexed: Option<String>,
    #[serde(default)]
    pub added_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_identity: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub entry_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit: Option<bool>,
    /// Preserve unknown fields written by other tooling/versions.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl RegistryEntry {
    pub fn is_explicit(&self) -> bool {
        self.explicit.unwrap_or(false)
    }

    pub fn is_multi_root(&self) -> bool {
        self.entry_type.as_deref() == Some("multi-root")
    }
}

#[derive(Debug, Deserialize)]
struct RegistryFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    projects: Map<String, Value>,
}

#[derive(Debug, Serialize)]
struct RegistryFileOut<'a> {
    version: u32,
    projects: &'a BTreeMap<String, RegistryEntry>,
}

const DANGEROUS_KEYS: &[&str] = &["__proto__", "constructor", "prototype"];

fn entry_from_value(key: &str, value: Value) -> Result<RegistryEntry, serde_json::Error> {
    let mut entry: RegistryEntry = serde_json::from_value(value)?;
    if entry.root.is_empty() {
        entry.root = key.to_string();
    }
    if entry.name.is_empty() {
        entry.name = trace_core::project_name(&entry.root);
    }
    Ok(entry)
}

/// Load the registry map (empty on missing/invalid file). Dangerous prototype
/// keys are dropped, matching TS `loadRegistry`.
pub fn load_registry(paths: &Paths) -> BTreeMap<String, RegistryEntry> {
    let Ok(text) = fs::read_to_string(&paths.registry_path) else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<RegistryFile>(&text) else {
        return BTreeMap::new();
    };
    if parsed.version != 1 {
        return BTreeMap::new();
    }
    let _ = &parsed;
    let mut out = BTreeMap::new();
    for (key, value) in parsed.projects {
        if DANGEROUS_KEYS.contains(&key.as_str()) {
            continue;
        }
        if let Ok(entry) = entry_from_value(&key, value) {
            out.insert(key, entry);
        }
    }
    out
}

/// Save the registry atomically (pretty JSON + newline).
pub fn save_registry(
    paths: &Paths,
    projects: &BTreeMap<String, RegistryEntry>,
) -> Result<(), String> {
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    let out = RegistryFileOut {
        version: 1,
        projects,
    };
    let value = serde_json::to_value(&out).map_err(|e| e.to_string())?;
    atomic_write_json(&paths.registry_path, &value, None).map_err(|e| e.to_string())
}

pub fn list_projects(paths: &Paths) -> Vec<RegistryEntry> {
    load_registry(paths).into_values().collect()
}

/// Find a registry entry by root (exact key, then realpath alias matching).
pub fn get_project(paths: &Paths, root: &Path) -> Option<RegistryEntry> {
    let abs = trace_core::normalize_abs(root);
    let key = abs.to_string_lossy().into_owned();
    let map = load_registry(paths);
    if let Some(entry) = map.get(&key) {
        return Some(entry.clone());
    }
    let Ok(real) = fs::canonicalize(&abs) else {
        return None;
    };
    for (k, entry) in &map {
        if k == &key {
            continue;
        }
        if let Ok(ck) = fs::canonicalize(k) {
            if ck == real {
                return Some(entry.clone());
            }
        }
        if let Ok(cr) = fs::canonicalize(&entry.root) {
            if cr == real {
                return Some(entry.clone());
            }
        }
    }
    None
}

/// Options for `register_project`.
#[derive(Debug, Clone, Default)]
pub struct RegisterOptions {
    pub entry_type: Option<String>,
    pub children: Option<Vec<String>>,
    pub explicit: bool,
}

/// Register a project (or promote an existing implicit row when `explicit`).
pub fn register_project(
    paths: &Paths,
    root: &Path,
    opts: &RegisterOptions,
) -> Result<RegistryEntry, String> {
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    let abs = trace_core::normalize_abs(root);
    let key = abs.to_string_lossy().into_owned();
    // Defense in depth: every registration path (add, init, multi-root parent
    // synthesis, REST/MCP, restore) must reject the shared dangerous-root set.
    if let Some(reason) = super::project_root::dangerous_root_reason(&key) {
        return Err(format!(
            "Refusing to register \"{key}\" as a project: {reason}"
        ));
    }
    let mut map = load_registry(paths);

    if let Some(existing) = map.get_mut(&key) {
        if opts.entry_type.is_none() && opts.children.is_none() {
            let mut changed = false;
            if opts.explicit && !existing.is_explicit() {
                existing.explicit = Some(true);
                changed = true;
            }
            let cloned = existing.clone();
            if changed {
                save_registry(paths, &map)?;
            }
            return Ok(cloned);
        }
    }

    let ephemeral = !opts.explicit && opts.entry_type.is_none() && is_ephemeral_project_root(&abs);
    let db_path = if ephemeral {
        paths.ephemeral_db_path_for(&abs)
    } else {
        paths.db_path_for(&abs)
    };
    let entry = RegistryEntry {
        name: trace_core::project_name(&key),
        root: key.clone(),
        db_path: db_path.to_string_lossy().into_owned(),
        last_indexed: None,
        added_at: now_iso8601(),
        remote_identity: git_remote_identity(&abs),
        entry_type: opts.entry_type.clone(),
        children: opts.children.clone(),
        explicit: if opts.explicit { Some(true) } else { None },
        extra: Map::new(),
    };
    map.insert(key, entry.clone());
    save_registry(paths, &map)?;
    Ok(entry)
}

/// Remove a registry entry (exact key, then realpath alias). Returns whether
/// a row was removed. Also strips the root from any multi-root entry's
/// `children` list so a stale child path cannot survive in the persisted model.
pub fn unregister_project(paths: &Paths, root: &Path) -> bool {
    let abs = trace_core::normalize_abs(root);
    let key = abs.to_string_lossy().into_owned();
    let mut map = load_registry(paths);
    let removed_key = match map.remove(&key) {
        Some(entry) => Some((key, entry.root)),
        None => {
            let Ok(real) = fs::canonicalize(&abs) else {
                return false;
            };
            let mut target: Option<String> = None;
            for k in map.keys() {
                if let Ok(ck) = fs::canonicalize(k) {
                    if ck == real {
                        target = Some(k.clone());
                        break;
                    }
                }
            }
            target.and_then(|k| map.remove(&k).map(|entry| (k, entry.root)))
        }
    };
    let Some((_, removed_root)) = removed_key else {
        return false;
    };
    let removed_norm = trace_core::normalize_abs(Path::new(&removed_root));
    for entry in map.values_mut() {
        let Some(children) = entry.children.as_mut() else {
            continue;
        };
        children.retain(|child| trace_core::normalize_abs(Path::new(child)) != removed_norm);
    }
    let _ = save_registry(paths, &map);
    true
}

pub fn update_last_indexed(paths: &Paths, root: &Path) {
    let abs = trace_core::normalize_abs(root);
    let key = abs.to_string_lossy().into_owned();
    let mut map = load_registry(paths);
    if let Some(entry) = map.get_mut(&key) {
        entry.last_indexed = Some(now_iso8601());
        let _ = save_registry(paths, &map);
        return;
    }
    // Canonical alias lookup.
    if let Some(entry) = get_project(paths, &abs) {
        if let Some(row) = map.get_mut(&entry.root) {
            row.last_indexed = Some(now_iso8601());
            let _ = save_registry(paths, &map);
        }
    }
}

/// Multi-root parent whose `children` lists `child_root`.
pub fn find_parent_project(paths: &Paths, child_root: &Path) -> Option<RegistryEntry> {
    let abs_child = trace_core::normalize_abs(child_root)
        .to_string_lossy()
        .into_owned();
    list_projects(paths).into_iter().find(|entry| {
        entry.is_multi_root()
            && entry
                .children
                .as_ref()
                .is_some_and(|children| children.iter().any(|c| c == &abs_child))
    })
}

/// Closest registered ancestor (including multi-root parent membership).
pub fn resolve_registered_ancestor(paths: &Paths, requested: &Path) -> Option<RegistryEntry> {
    let abs = trace_core::normalize_abs(requested);
    let map = load_registry(paths);
    let mut child_to_parent: Map<String, Value> = Map::new();
    for entry in map.values() {
        if entry.is_multi_root() {
            if let Some(children) = &entry.children {
                for child in children {
                    if let Ok(v) = serde_json::to_value(entry) {
                        child_to_parent.insert(child.clone(), v);
                    }
                }
            }
        }
    }
    let mut dir = abs;
    loop {
        let key = dir.to_string_lossy().into_owned();
        if let Some(entry) = map.get(&key) {
            return Some(entry.clone());
        }
        if let Some(v) = child_to_parent.get(&key) {
            if let Ok(entry) = serde_json::from_value::<RegistryEntry>(v.clone()) {
                return Some(entry);
            }
        }
        let parent = dir.parent()?.to_path_buf();
        if parent == dir {
            return None;
        }
        dir = parent;
    }
}

#[derive(Debug, Clone)]
pub struct NewRootOverlap {
    pub existing: RegistryEntry,
    pub relation: &'static str,
}

fn is_ancestor_dir(ancestor: &str, descendant: &str) -> bool {
    if ancestor == descendant {
        return false;
    }
    let a = Path::new(ancestor);
    let d = Path::new(descendant);
    match d.strip_prefix(a) {
        Ok(rel) => !rel.as_os_str().is_empty(),
        Err(_) => false,
    }
}

/// Check whether registering `candidate` would create an ancestor/descendant
/// overlap with an existing registration (declared multi-root pairs excluded).
pub fn find_overlap_for_new_root(paths: &Paths, candidate: &Path) -> Option<NewRootOverlap> {
    let abs_candidate = trace_core::normalize_abs(candidate)
        .to_string_lossy()
        .into_owned();
    for entry in list_projects(paths) {
        if entry.root == abs_candidate {
            continue;
        }
        if entry.is_multi_root()
            && entry
                .children
                .as_ref()
                .is_some_and(|c| c.iter().any(|x| x == &abs_candidate))
        {
            continue;
        }
        if is_ancestor_dir(&entry.root, &abs_candidate) {
            return Some(NewRootOverlap {
                existing: entry,
                relation: "existing_contains_candidate",
            });
        }
        if is_ancestor_dir(&abs_candidate, &entry.root) {
            return Some(NewRootOverlap {
                existing: entry,
                relation: "candidate_contains_existing",
            });
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct RegistryOverlap {
    pub ancestor: RegistryEntry,
    pub descendant: RegistryEntry,
}

pub fn find_overlapping_projects(paths: &Paths) -> Vec<RegistryOverlap> {
    let entries = list_projects(paths);
    let mut out = Vec::new();
    for ancestor in &entries {
        for descendant in &entries {
            if ancestor.root == descendant.root {
                continue;
            }
            if !is_ancestor_dir(&ancestor.root, &descendant.root) {
                continue;
            }
            if ancestor.is_multi_root()
                && ancestor
                    .children
                    .as_ref()
                    .is_some_and(|c| c.iter().any(|x| x == &descendant.root))
            {
                continue;
            }
            out.push(RegistryOverlap {
                ancestor: ancestor.clone(),
                descendant: descendant.clone(),
            });
        }
    }
    out
}

/// Remove registry rows whose project root no longer exists. Returns removed roots.
pub fn prune_stale_projects(paths: &Paths) -> Vec<String> {
    let mut map = load_registry(paths);
    let stale: Vec<String> = map
        .iter()
        .filter(|(_, entry)| {
            !Path::new(&entry.root).exists()
                || super::project_root::dangerous_root_reason(&entry.root).is_some()
        })
        .map(|(k, _)| k.clone())
        .collect();
    if stale.is_empty() {
        return Vec::new();
    }
    for key in &stale {
        map.remove(key);
    }
    let _ = save_registry(paths, &map);
    stale
}

/// Pattern match one-shot agent-run workdirs mirroring
/// `isEphemeralProjectRoot` (`multica_workspaces_*/*/workdir`, `multica-task-<id>`).
pub fn is_ephemeral_project_root(path: &Path) -> bool {
    let s = trace_core::normalize_abs(path)
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if s.contains("/multica_workspaces") && s.contains("/workdir") {
        return true;
    }
    if let Some(idx) = s.find("/multica-task-") {
        let rest = &s[idx + "/multica-task-".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EphemeralProjectCandidate {
    pub root: String,
    pub name: String,
    pub added_at: String,
    pub age_hours: f64,
}

pub fn find_ephemeral_projects(
    paths: &Paths,
    min_age_hours: f64,
) -> Vec<EphemeralProjectCandidate> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut out = Vec::new();
    for entry in list_projects(paths) {
        if !is_ephemeral_project_root(Path::new(&entry.root)) {
            continue;
        }
        let age_hours = parse_iso_ms(&entry.added_at)
            .map(|added| ((now_ms - added) as f64) / 3_600_000.0)
            .unwrap_or(0.0);
        if age_hours >= min_age_hours {
            out.push(EphemeralProjectCandidate {
                root: entry.root,
                name: entry.name,
                added_at: entry.added_at,
                age_hours,
            });
        }
    }
    out
}

/// `{ exists, corrupt, entries }` inspection for `doctor`.
pub struct RegistryInspection {
    pub exists: bool,
    pub corrupt: bool,
    pub entries: Vec<RegistryEntry>,
}

pub fn inspect_registry(paths: &Paths) -> RegistryInspection {
    let Ok(text) = fs::read_to_string(&paths.registry_path) else {
        return RegistryInspection {
            exists: false,
            corrupt: false,
            entries: Vec::new(),
        };
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return RegistryInspection {
            exists: true,
            corrupt: true,
            entries: Vec::new(),
        };
    };
    let Some(obj) = value.as_object() else {
        return RegistryInspection {
            exists: true,
            corrupt: true,
            entries: Vec::new(),
        };
    };
    let Some(projects) = obj.get("projects").and_then(Value::as_object) else {
        return RegistryInspection {
            exists: true,
            corrupt: true,
            entries: Vec::new(),
        };
    };
    if obj.get("version").and_then(Value::as_u64) != Some(1) {
        return RegistryInspection {
            exists: true,
            corrupt: true,
            entries: Vec::new(),
        };
    }
    let entries = projects
        .iter()
        .filter(|(k, _)| !DANGEROUS_KEYS.contains(&k.as_str()))
        .filter_map(|(k, v)| entry_from_value(k, v.clone()).ok())
        .collect();
    RegistryInspection {
        exists: true,
        corrupt: false,
        entries,
    }
}

pub const DB_FAMILY_SUFFIXES: &[&str] = &["", "-wal", "-shm", "-journal", ".watcher-snapshot"];

/// Delete a DB base path + WAL/SHM/journal sidecars + watcher snapshot +
/// `.holders/` directory. Returns deleted paths and freed bytes.
pub fn delete_db_family(base_path: &Path) -> (Vec<PathBuf>, u64) {
    let mut deleted = Vec::new();
    let mut freed = 0u64;
    let holders = PathBuf::from(format!("{}.holders", base_path.to_string_lossy()));
    if holders.is_dir() {
        if let Ok(entries) = fs::read_dir(&holders) {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        freed += meta.len();
                    }
                }
                let _ = fs::remove_file(entry.path());
            }
        }
        let _ = fs::remove_dir_all(&holders);
        deleted.push(holders);
    }
    for suffix in DB_FAMILY_SUFFIXES {
        let path = if suffix.is_empty() {
            base_path.to_path_buf()
        } else {
            PathBuf::from(format!("{}{}", base_path.to_string_lossy(), suffix))
        };
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_file() || meta.file_type().is_symlink() {
                freed += meta.len();
                if fs::remove_file(&path).is_ok() {
                    deleted.push(path);
                }
            }
        }
    }
    (deleted, freed)
}

/// Reason a remove must keep the DB because another registered project shares
/// its `dbPath` (`sibling`).
pub fn shared_db_reason(paths: &Paths, db_path: &str, self_root: &str) -> Option<&'static str> {
    let self_abs = trace_core::normalize_abs(Path::new(self_root))
        .to_string_lossy()
        .into_owned();
    let db_abs = trace_core::normalize_abs(Path::new(db_path))
        .to_string_lossy()
        .into_owned();
    let map = load_registry(paths);
    let shared = map.iter().any(|(_root, entry)| {
        let entry_root = trace_core::normalize_abs(Path::new(&entry.root))
            .to_string_lossy()
            .into_owned();
        entry_root != self_abs
            && trace_core::normalize_abs(Path::new(&entry.db_path))
                .to_string_lossy()
                .into_owned()
                == db_abs
    });
    if shared {
        Some("sibling")
    } else {
        None
    }
}

/// Minimal git remote identity (`host/org/repo`) for a root, or None.
pub fn git_remote_identity(root: &Path) -> Option<String> {
    let git_dir = if root.join(".git").is_dir() {
        root.join(".git")
    } else {
        let content = fs::read_to_string(root.join(".git")).ok()?;
        let line = content.trim();
        let gitdir = line.strip_prefix("gitdir:")?.trim();
        let admin = if Path::new(gitdir).is_absolute() {
            PathBuf::from(gitdir)
        } else {
            trace_core::normalize_abs(&root.join(gitdir))
        };
        if let Ok(common) = fs::read_to_string(admin.join("commondir")) {
            let p = Path::new(common.trim());
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                trace_core::normalize_abs(&admin.join(p))
            }
        } else {
            admin
        }
    };
    let config = fs::read_to_string(git_dir.join("config")).ok()?;
    let mut in_origin = false;
    let mut in_remote = false;
    let mut first_url: Option<String> = None;
    for line in config.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_origin = trimmed.starts_with("[remote \"origin\"]");
            in_remote = trimmed.starts_with("[remote ");
            continue;
        }
        if !(in_origin || in_remote) {
            continue;
        }
        if let Some(url) = trimmed.strip_prefix("url") {
            let url = url.trim().trim_start_matches('=').trim();
            if url.is_empty() {
                continue;
            }
            if in_origin {
                return normalize_git_remote(url);
            }
            if first_url.is_none() {
                first_url = Some(url.to_string());
            }
        }
    }
    first_url.and_then(|u| normalize_git_remote(&u))
}

fn normalize_git_remote(url: &str) -> Option<String> {
    let url = url.trim();
    let (host, path) = if let Some(rest) = url.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        (host.to_string(), path.to_string())
    } else {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .or_else(|| url.strip_prefix("ssh://"))?;
        let after_auth = rest.split_once('@').map(|(_, r)| r).unwrap_or(rest);
        let (host, path) = after_auth.split_once('/')?;
        (host.to_string(), path.to_string())
    };
    let path = path
        .trim_matches('/')
        .trim_end_matches(".git")
        .trim_end_matches('/');
    if host.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("{}/{}", host.to_lowercase(), path))
}

/// File metadata helper for prune candidates (kept here to avoid duplicate imports).
pub fn db_family_size_and_mtime(base: &Path) -> (u64, i64) {
    let mut bytes = 0u64;
    let mut mtime = 0i64;
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let p = if suffix.is_empty() {
            base.to_path_buf()
        } else {
            PathBuf::from(format!("{}{}", base.to_string_lossy(), suffix))
        };
        if let Ok(meta) = fs::metadata(&p) {
            bytes += meta.len();
            if suffix.is_empty() {
                mtime = file_mtime_ms(&meta);
            }
        }
    }
    (bytes, mtime)
}
