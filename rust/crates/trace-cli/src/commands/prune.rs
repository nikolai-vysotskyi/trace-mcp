// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace prune` — audit and clean orphan/stale index DBs, registry rows,
//! config sections, tmp files and sidecars (dry-run by default).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use trace_core::Result;

use super::config::{
    find_orphan_tmp_files_under_home, find_prunable_project_sections, prune_project_sections,
};
use super::holders::has_live_holder_or_unknown;
use super::paths::{ensure_global_dirs, file_mtime_ms, fmt_bytes, short_path, Paths};
use super::registry::{
    db_family_size_and_mtime, delete_db_family, find_ephemeral_projects, list_projects,
    prune_stale_projects, unregister_project,
};

const DEFAULT_SESSION_TTL_DAYS: i64 = 7;
const STRAY_SMALL_MIN_FILES: i64 = 5;
const STRAY_SMALL_MIN_AGE_DAYS: i64 = 30;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

const CATEGORY_ORDER: &[&str] = &[
    "live",
    "session_active",
    "session_expired",
    "orphan_missing_root",
    "orphan_unregistered",
    "stale_registration",
    "stray_small",
];

struct RegistryHashIndex {
    by_hash: BTreeMap<String, Vec<(String, bool)>>,
}

fn extract_hash(basename: &str) -> Option<String> {
    // Session form: `<name>-<hash>-session-<sessionId>.db`
    if let Some(rest) = basename.strip_suffix(".db") {
        let lower = rest.to_ascii_lowercase();
        if let Some(idx) = lower.rfind("-session-") {
            let before = &lower[..idx];
            if let Some(hash) = before.rsplit('-').next() {
                if hash.len() == 12 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(hash.to_string());
                }
            }
        }
        if let Some(after_prefix) = lower.strip_prefix("daemon-task-cache-") {
            if let Some(hash) = after_prefix.rsplit('-').next() {
                if hash.len() == 12 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Some(hash.to_string());
                }
            }
        }
        if let Some(hash) = lower.rsplit('-').next() {
            if hash.len() == 12 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return Some(hash.to_string());
            }
        }
    }
    None
}

fn is_session_file(basename: &str) -> bool {
    let lower = basename.to_ascii_lowercase();
    lower.contains("-session-") || lower.starts_with("daemon-task-cache-")
}

fn build_registry_index(paths: &Paths) -> RegistryHashIndex {
    let entries = list_projects(paths);
    let mut by_hash: BTreeMap<String, Vec<(String, bool)>> = BTreeMap::new();
    let standalone: BTreeSet<String> = entries.iter().map(|e| e.root.clone()).collect();
    let add = |map: &mut BTreeMap<String, Vec<(String, bool)>>, hash: String, root: String| {
        let exists = Path::new(&root).exists();
        map.entry(hash).or_default().push((root, exists));
    };
    for entry in &entries {
        let abs_root = entry.root.clone();
        let db_hash = extract_hash(
            Path::new(&entry.db_path)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
                .as_str(),
        );
        if let Some(hash) = &db_hash {
            add(&mut by_hash, hash.clone(), abs_root.clone());
        }
        let path_hash = trace_core::project_hash(&abs_root);
        if db_hash.is_none() || db_hash.as_deref() == Some(path_hash.as_str()) {
            add(&mut by_hash, path_hash, abs_root.clone());
        }
        if let Some(children) = &entry.children {
            for child in children {
                if standalone.contains(child) {
                    let hash = trace_core::project_hash(child);
                    add(&mut by_hash, hash, child.clone());
                }
            }
        }
    }
    RegistryHashIndex { by_hash }
}

fn inspect_file_count(db_path: &Path) -> Option<i64> {
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.query_row("SELECT COUNT(*) FROM files", [], |row| row.get::<_, i64>(0))
        .ok()
}

struct Candidate {
    path: String,
    basename: String,
    bytes: u64,
    mtime_ms: i64,
    category: String,
    hash: Option<String>,
    registered_root: Option<String>,
}

fn scan_index_dir(paths: &Paths, stale_roots: &BTreeSet<String>, ttl_days: i64) -> Vec<Candidate> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&paths.index_dir) else {
        return out;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let ttl_cutoff = now - ttl_days * DAY_MS;
    let stray_cutoff = now - STRAY_SMALL_MIN_AGE_DAYS * DAY_MS;
    let registry = build_registry_index(paths);
    let mut files: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();

    for file in files {
        if file == "ephemeral" {
            continue;
        }
        if file.ends_with("-wal") || file.ends_with("-shm") || file.ends_with("-journal") {
            continue;
        }
        if !file.ends_with(".db") {
            continue;
        }
        let full = paths.index_dir.join(&file);
        if !full.is_file() {
            continue;
        }
        let (bytes, mtime_ms) = db_family_size_and_mtime(&full);
        let hash = extract_hash(&file);
        let session = is_session_file(&file);
        let anchors = hash.as_ref().and_then(|h| registry.by_hash.get(h));
        let live_anchor = anchors.and_then(|list| list.iter().find(|(_, exists)| *exists));
        let registered_root = live_anchor
            .or_else(|| anchors.and_then(|list| list.first()))
            .map(|(root, _)| root.clone());

        let held = !session && has_live_holder_or_unknown(&full, None);
        let category = if session {
            if mtime_ms < ttl_cutoff {
                "session_expired"
            } else {
                "session_active"
            }
        } else if held {
            "live"
        } else if anchors.is_none_or(|a| a.is_empty()) {
            "orphan_unregistered"
        } else if live_anchor.is_none() {
            "orphan_missing_root"
        } else if anchors
            .unwrap()
            .iter()
            .all(|(root, _)| stale_roots.contains(root))
        {
            "stale_registration"
        } else {
            let age_ok = mtime_ms > 0 && mtime_ms < stray_cutoff;
            let stray =
                age_ok && inspect_file_count(&full).is_some_and(|n| n < STRAY_SMALL_MIN_FILES);
            if stray {
                "stray_small"
            } else {
                "live"
            }
        };
        out.push(Candidate {
            path: full.to_string_lossy().into_owned(),
            basename: file,
            bytes,
            mtime_ms,
            category: category.to_string(),
            hash,
            registered_root,
        });
    }
    out
}

fn summarize(
    candidates: &[Candidate],
    apply: bool,
    aggressive: bool,
    ttl_days: i64,
) -> (Value, Vec<String>, u64) {
    let mut totals: BTreeMap<String, (i64, u64)> = BTreeMap::new();
    for category in CATEGORY_ORDER {
        totals.insert((*category).to_string(), (0, 0));
    }
    for c in candidates {
        let entry = totals.entry(c.category.clone()).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += c.bytes;
    }
    let mut deleted = Vec::new();
    let mut freed_bytes = 0u64;
    if apply {
        let mut allowed: BTreeSet<&str> = [
            "orphan_missing_root",
            "orphan_unregistered",
            "stale_registration",
            "session_expired",
        ]
        .into_iter()
        .collect();
        if aggressive {
            allowed.insert("stray_small");
        }
        for c in candidates {
            if !allowed.contains(c.category.as_str()) {
                continue;
            }
            let (files, freed) = delete_db_family(Path::new(&c.path));
            for path in files {
                deleted.push(path.to_string_lossy().into_owned());
            }
            freed_bytes += freed;
        }
    }

    let mut totals_json = Map::new();
    for category in CATEGORY_ORDER {
        let (count, bytes) = totals.get(*category).copied().unwrap_or((0, 0));
        totals_json.insert(
            (*category).to_string(),
            json!({ "count": count, "bytes": bytes }),
        );
    }
    let candidates_json: Vec<Value> = candidates
        .iter()
        .map(|c| {
            json!({
                "path": c.path,
                "basename": c.basename,
                "bytes": c.bytes,
                "mtimeMs": c.mtime_ms,
                "category": c.category,
                "hash": c.hash,
                "registeredRoot": c.registered_root,
            })
        })
        .collect();
    let summary = json!({
        "indexDir": "", // filled by caller
        "apply": apply,
        "aggressive": aggressive,
        "sessionTtlDays": ttl_days,
        "candidates": candidates_json,
        "totals": Value::Object(totals_json),
        "deleted": deleted,
        "freedBytes": freed_bytes,
    });
    (summary, deleted, freed_bytes)
}

fn scan_orphan_sidecars(dir: &Path) -> Vec<(String, Vec<String>, u64)> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut bytes_by_stem: BTreeMap<String, u64> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let stem = name
            .strip_suffix(".db-wal")
            .or_else(|| name.strip_suffix(".db-shm"))
            .or_else(|| name.strip_suffix(".db-journal"))
            .or_else(|| name.strip_suffix(".db.watcher-snapshot"))
            .map(|s| format!("{s}.db"));
        let Some(stem) = stem else { continue };
        let stem_path = dir.join(&stem);
        if stem_path.exists() {
            continue;
        }
        let path = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if !meta.file_type().is_file() && !meta.file_type().is_symlink() {
                continue;
            }
            *bytes_by_stem.entry(stem.clone()).or_insert(0) += meta.len();
            groups
                .entry(stem)
                .or_default()
                .push(path.to_string_lossy().into_owned());
        }
    }
    let mut out = Vec::new();
    for (stem, files) in groups {
        out.push((
            stem.clone(),
            files,
            bytes_by_stem.get(&stem).copied().unwrap_or(0),
        ));
    }
    out
}

fn scan_orphan_holder_dirs(dir: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".holders") else {
            continue;
        };
        if !stem.ends_with(".db") {
            continue;
        }
        if dir.join(stem).exists() {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            let stem_path = dir.join(stem);
            if has_live_holder_or_unknown(&stem_path, None) {
                continue;
            }
            out.push((path.to_string_lossy().into_owned(), name));
        }
    }
    out
}

fn scan_session_files(paths: &Paths) -> Vec<PathBuf> {
    let cutoff = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
        - DAY_MS;
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(&paths.sessions_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() && file_mtime_ms(&meta) < cutoff {
                out.push(entry.path());
            }
        }
    }
    out
}

fn scan_orphan_status_sentinels(paths: &Paths, apply: bool) -> Value {
    let known_hashes: BTreeSet<String> = list_projects(paths)
        .iter()
        .map(|e| trace_core::project_hash(&e.root))
        .collect();
    let cutoff = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
        - DEFAULT_SESSION_TTL_DAYS * DAY_MS;
    let mut removed = Vec::new();
    let mut scanned_orphans = 0;
    let mut retained_within_ttl = 0;
    if let Ok(entries) = fs::read_dir(&paths.status_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let hash = name
                .strip_prefix("trace-mcp-status-")
                .and_then(|s| s.strip_suffix(".json"))
                .or_else(|| name.strip_prefix("trace-mcp-alive-"));
            let Some(hash) = hash else { continue };
            if known_hashes.contains(hash) {
                continue;
            }
            scanned_orphans += 1;
            let path = entry.path();
            let mtime = entry.metadata().map(|m| file_mtime_ms(&m)).unwrap_or(0);
            if mtime >= cutoff {
                retained_within_ttl += 1;
                continue;
            }
            if apply && fs::remove_file(&path).is_ok() {
                removed.push(path.to_string_lossy().into_owned());
            }
        }
    }
    json!({
        "removed": if apply { removed } else { Vec::<String>::new() },
        "scannedOrphans": if apply { scanned_orphans } else { 0 },
        "retainedWithinTtl": if apply { retained_within_ttl } else { 0 },
        "retainedLive": 0,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    paths: &Paths,
    apply: bool,
    aggressive: bool,
    session_ttl_days: i64,
    json_output: bool,
) -> Result<i32> {
    let _ = ensure_global_dirs(paths);
    let ttl_days = if session_ttl_days == 0 {
        7
    } else {
        session_ttl_days
    }
    .max(0);

    let stale_ephemeral = find_ephemeral_projects(paths, 24.0);
    let stale_ephemeral_roots: Vec<String> =
        stale_ephemeral.iter().map(|e| e.root.clone()).collect();
    let stale_roots_set: BTreeSet<String> = stale_ephemeral_roots.iter().cloned().collect();

    let candidates = scan_index_dir(paths, &stale_roots_set, ttl_days);
    let (mut summary, _deleted, _freed) = summarize(&candidates, apply, aggressive, ttl_days);

    let stale_registry_roots: Vec<String> = list_projects(paths)
        .into_iter()
        .filter(|e| !Path::new(&e.root).exists())
        .map(|e| e.root)
        .collect();
    let removed_registry_roots = if apply {
        prune_stale_projects(paths)
    } else {
        Vec::new()
    };
    let mut removed_ephemeral_roots = Vec::new();
    if apply {
        for root in &stale_ephemeral_roots {
            if unregister_project(paths, Path::new(root)) {
                removed_ephemeral_roots.push(root.clone());
            }
        }
    }

    let registered: Vec<String> = list_projects(paths).into_iter().map(|e| e.root).collect();
    let prunable_sections = find_prunable_project_sections(paths, &registered);
    let removed_sections = if apply && !prunable_sections.is_empty() {
        prune_project_sections(paths, &prunable_sections).unwrap_or_default()
    } else {
        Vec::new()
    };

    let tmp_files: Vec<String> = find_orphan_tmp_files_under_home(paths)
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut removed_tmp = Vec::new();
    if apply {
        for path in &tmp_files {
            if fs::remove_file(path).is_ok() {
                removed_tmp.push(path.clone());
            }
        }
    }

    let stale_sessions = scan_session_files(paths);
    let mut deleted_sessions = Vec::new();
    let mut freed_sessions = 0u64;
    if apply {
        for path in &stale_sessions {
            let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(path).is_ok() {
                deleted_sessions.push(path.to_string_lossy().into_owned());
                freed_sessions += size;
            }
        }
    }

    let mut sidecar_groups = scan_orphan_sidecars(&paths.index_dir);
    sidecar_groups.extend(scan_orphan_sidecars(&paths.ephemeral_index_dir));
    let sidecar_count: usize = sidecar_groups.iter().map(|(_, files, _)| files.len()).sum();
    let sidecar_bytes: u64 = sidecar_groups.iter().map(|(_, _, bytes)| *bytes).sum();
    let mut sidecar_deleted = Vec::new();
    if apply {
        for (_, files, _) in &sidecar_groups {
            for file in files {
                if fs::remove_file(file).is_ok() {
                    sidecar_deleted.push(file.clone());
                }
            }
        }
    }

    let holder_dirs = {
        let mut dirs = scan_orphan_holder_dirs(&paths.index_dir);
        dirs.extend(scan_orphan_holder_dirs(&paths.ephemeral_index_dir));
        dirs
    };
    let mut removed_holder_dirs = Vec::new();
    if apply {
        for (path, _) in &holder_dirs {
            if fs::remove_dir_all(path).is_ok() {
                removed_holder_dirs.push(path.clone());
            }
        }
    }

    let orphan_status = scan_orphan_status_sentinels(paths, apply);

    if let Some(map) = summary.as_object_mut() {
        map.insert(
            "indexDir".into(),
            Value::String(paths.index_dir.to_string_lossy().into_owned()),
        );
        map.insert("staleRegistryRoots".into(), json!(stale_registry_roots));
        map.insert("removedRegistryRoots".into(), json!(removed_registry_roots));
        map.insert("staleEphemeralRoots".into(), json!(stale_ephemeral_roots));
        map.insert(
            "removedEphemeralRoots".into(),
            json!(removed_ephemeral_roots),
        );
        map.insert(
            "topology".into(),
            json!({
                "staleServices": [],
                "missingDbServices": [],
                "unindexedServices": [],
                "staleDbPathServices": [],
                "staleSubprojects": [],
                "removedServices": 0,
                "removedSubprojects": 0,
            }),
        );
        map.insert(
            "decisions".into(),
            json!({
                "staleRoots": [],
                "staleDecisionsCount": 0,
                "removedDecisions": 0,
                "removedChunks": 0,
                "removedClusters": 0,
                "removedMemos": 0,
            }),
        );
        map.insert(
            "sessions".into(),
            json!({
                "deletedFiles": deleted_sessions.len(),
                "freedBytes": freed_sessions,
            }),
        );
        map.insert(
            "config".into(),
            json!({
                "prunableSections": prunable_sections,
                "removedSections": removed_sections,
            }),
        );
        map.insert(
            "tmpFiles".into(),
            json!({
                "staleTmpFiles": tmp_files,
                "removedTmpFiles": removed_tmp,
            }),
        );
        map.insert(
            "orphanSidecars".into(),
            json!({
                "count": sidecar_count,
                "freedBytes": sidecar_bytes,
                "deleted": sidecar_deleted,
            }),
        );
        map.insert(
            "orphanHolderDirs".into(),
            json!({
                "count": if apply { removed_holder_dirs.len() } else { holder_dirs.len() },
                "removed": removed_holder_dirs,
                "dirs": if apply {
                    Vec::<String>::new()
                } else {
                    holder_dirs.iter().map(|(p, _)| p.clone()).collect()
                },
            }),
        );
        map.insert("orphanStatusSentinels".into(), orphan_status);
    }

    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&summary)
                .map_err(|e| trace_core::TraceError::Parse(e.to_string()))?
        );
        return Ok(0);
    }

    println!("prune ({})", if apply { "applied" } else { "dry-run" });
    println!("  Index dir: {}", short_path(&paths.index_dir));
    println!(
        "  Total candidates: {}",
        summary["candidates"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0)
    );
    println!("  Session TTL: {ttl_days} day(s)");
    println!();
    let descriptions: BTreeMap<&str, &str> = [
        (
            "live",
            "live (project still registered and directory exists)",
        ),
        ("session_active", "session_active (younger than TTL)"),
        (
            "session_expired",
            "session_expired (older than TTL — would delete)",
        ),
        (
            "orphan_missing_root",
            "orphan_missing_root (project root deleted — would delete)",
        ),
        (
            "orphan_unregistered",
            "orphan_unregistered (DB exists, not in registry — would delete)",
        ),
        (
            "stale_registration",
            "stale_registration (old implicit scratch registration — would delete)",
        ),
        (
            "stray_small",
            "stray_small (tiny + cold — would delete with --aggressive)",
        ),
    ]
    .into_iter()
    .collect();
    for category in CATEGORY_ORDER {
        let total = &summary["totals"][*category];
        let count = total["count"].as_i64().unwrap_or(0);
        if count == 0 {
            continue;
        }
        println!(
            "  {:<22} {:>4}  {}  {}",
            category,
            count,
            fmt_bytes(total["bytes"].as_u64().unwrap_or(0)),
            descriptions.get(category).copied().unwrap_or("")
        );
    }
    if apply {
        println!();
        println!(
            "  Deleted {} file(s), freed {}",
            summary["deleted"].as_array().map(|a| a.len()).unwrap_or(0),
            fmt_bytes(summary["freedBytes"].as_u64().unwrap_or(0))
        );
    }
    if !stale_registry_roots.is_empty() {
        println!();
        println!(
            "{} stale registry entr{} (folder deleted):",
            stale_registry_roots.len(),
            if stale_registry_roots.len() == 1 {
                "y"
            } else {
                "ies"
            }
        );
        for root in &stale_registry_roots {
            println!("  {}", short_path(Path::new(root)));
        }
    }
    let _ = file_mtime_ms;
    Ok(0)
}
