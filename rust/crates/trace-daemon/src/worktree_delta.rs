// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Worktree delta helpers: linked-worktree detection, the changed-file delta
//! (cached two seconds), its summary, and `stale_on_branch` response marking.
//!
//! Mirrors `src/worktree-delta.ts` and `src/server/worktree-stale.ts`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use serde_json::{Map, Value};

/// How long a computed delta is reused.
pub const WORKTREE_DELTA_TTL_MS: u64 = 2_000;
/// Entries kept in the per-process cache.
pub const WORKTREE_DELTA_CACHE_MAX: usize = 64;
/// Cap on paths listed per category in a summary.
pub const WORKTREE_DELTA_SUMMARY_LIMIT: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeLink {
    pub worktree_root: String,
    pub canonical_root: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedWorktree {
    pub worktree_root: String,
    pub main_root: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeDelta {
    pub worktree_root: String,
    pub canonical_root: String,
    pub worktree_head: String,
    pub canonical_head: String,
    pub modified: Vec<String>,
    pub deleted: Vec<String>,
    pub untracked: Vec<String>,
    pub computed_at: u64,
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

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Read `.git` (a file) + `commondir` without spawning git. Returns the
/// directory's real path and the main checkout root, or null for a main
/// checkout / plain directory.
pub fn detect_git_worktree(dir: &Path) -> Option<LinkedWorktree> {
    let project_dir = realpath_or(dir);
    let git_entry = project_dir.join(".git");
    let meta = fs::metadata(&git_entry).ok()?;
    if !meta.is_file() {
        return None;
    }
    let content = fs::read_to_string(&git_entry).ok()?;
    let line = content.trim();
    let raw_gitdir = line.strip_prefix("gitdir:")?.trim();
    if raw_gitdir.is_empty() {
        return None;
    }
    let admin = {
        let p = Path::new(raw_gitdir);
        if p.is_absolute() {
            realpath_or(p)
        } else {
            realpath_or(&project_dir.join(p))
        }
    };
    if admin
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        != Some("worktrees")
    {
        return None;
    }
    let main_git_dir = match fs::read_to_string(admin.join("commondir")) {
        Ok(raw) => realpath_or(&admin.join(raw.trim())),
        Err(_) => admin.parent()?.parent()?.to_path_buf(),
    };
    let main_root = main_git_dir.parent()?.to_path_buf();
    if !main_root.join(".git").is_dir() {
        return None;
    }
    Some(LinkedWorktree {
        worktree_root: path_string(&project_dir),
        main_root: path_string(&main_root),
    })
}

/// Walk up from `start` to the first directory holding `.git`; when it is a
/// file for a linked worktree return the worktree root and main checkout.
pub fn find_linked_worktree(start: &Path) -> Option<LinkedWorktree> {
    let mut dir = if start.is_absolute() {
        start.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(start)
    };
    dir = normalize_path(&dir);
    for _ in 0..64 {
        match fs::metadata(dir.join(".git")) {
            Ok(meta) if !meta.is_file() => return None,
            Ok(_) => return detect_git_worktree(&dir),
            Err(_) => {}
        }
        let parent = dir.parent()?.to_path_buf();
        if parent == dir {
            return None;
        }
        dir = parent;
    }
    None
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        use std::path::Component::*;
        match comp {
            CurDir => {}
            ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Decide whether `session_root` is a linked worktree and which checkout
/// serves its index. A `worktree_hint` is honoured only when that worktree's
/// main checkout is exactly `session_root`.
pub fn resolve_worktree_link(
    session_root: &str,
    worktree_hint: Option<&str>,
) -> Option<WorktreeLink> {
    let session = realpath_or(Path::new(session_root));
    if let Some(hint) = worktree_hint.filter(|hint| !hint.is_empty()) {
        let found = find_linked_worktree(Path::new(hint))?;
        if Path::new(&found.main_root) != session {
            return None;
        }
        return Some(WorktreeLink {
            worktree_root: found.worktree_root,
            canonical_root: found.main_root,
        });
    }
    let found = find_linked_worktree(Path::new(session_root))?;
    Some(WorktreeLink {
        worktree_root: found.worktree_root,
        canonical_root: found.main_root,
    })
}

fn git_env(cmd: &mut Command) {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1");
    cmd.env(
        "GIT_CONFIG_GLOBAL",
        if cfg!(windows) { "NUL" } else { "/dev/null" },
    );
    cmd.env("GIT_TERMINAL_PROMPT", "0");
    cmd.env("GIT_EDITOR", "true");
    cmd.env("GIT_ADVICE", "0");
    cmd.env("GIT_OPTIONAL_LOCKS", "0");
}

fn git(cwd: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd);
    cmd.args(["-c", "core.fsmonitor=false"]);
    cmd.args(args);
    git_env(&mut cmd);
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// List paths `git worktree list` reports for a repository, or null.
pub fn list_git_worktrees(canonical_root: &str) -> Option<Vec<String>> {
    let out = git(canonical_root, &["worktree", "list", "--porcelain", "-z"])?;
    let mut out_paths = Vec::new();
    for field in out.split('\0') {
        if let Some(raw) = field.strip_prefix("worktree ") {
            out_paths.push(path_string(&realpath_or(Path::new(raw))));
        }
    }
    Some(out_paths)
}

/// Parse `git diff --name-status -z --no-renames`: `<status>\0<path>\0` pairs.
pub fn parse_name_status_z(out: &str) -> (Vec<String>, Vec<String>) {
    let tokens: Vec<&str> = out.split('\0').filter(|s| !s.is_empty()).collect();
    let mut modified = Vec::new();
    let mut deleted = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        let status = tokens[i];
        let file = tokens[i + 1].to_string();
        if status.starts_with('D') {
            deleted.push(file);
        } else {
            modified.push(file);
        }
        i += 2;
    }
    (modified, deleted)
}

/// Compute the delta once, uncached. Null when git cannot answer.
pub fn compute_worktree_delta(link: &WorktreeLink, now: u64) -> Option<WorktreeDelta> {
    let wt_head = git(&link.worktree_root, &["rev-parse", "--verify", "HEAD"])?;
    let canon_head = git(&link.canonical_root, &["rev-parse", "--verify", "HEAD"])?;
    let worktree_head = wt_head.trim().to_string();
    let canonical_head = canon_head.trim().to_string();
    if worktree_head.is_empty() || canonical_head.is_empty() {
        return None;
    }
    let diff_out = git(
        &link.worktree_root,
        &[
            "diff",
            "--name-status",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--relative",
            &canonical_head,
            "--",
        ],
    )?;
    let untracked_out = git(
        &link.worktree_root,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    let (modified, deleted) = parse_name_status_z(&diff_out);
    let mut untracked: Vec<String> = untracked_out
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let mut modified = modified;
    let mut deleted = deleted;
    modified.sort();
    deleted.sort();
    untracked.sort();
    Some(WorktreeDelta {
        worktree_root: link.worktree_root.clone(),
        canonical_root: link.canonical_root.clone(),
        worktree_head,
        canonical_head,
        modified,
        deleted,
        untracked,
        computed_at: now,
    })
}

struct CacheEntry {
    at: u64,
    value: Option<WorktreeDelta>,
}

fn cache() -> &'static Mutex<HashMap<String, CacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_key(link: &WorktreeLink) -> String {
    format!("{}\0{}", link.worktree_root, link.canonical_root)
}

pub fn clear_worktree_delta_cache() {
    cache().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn invalidate_worktree_delta(link: &WorktreeLink) {
    cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&cache_key(link));
}

/// Cached delta; a result is reused within `ttl_ms`. Never panics.
pub fn get_worktree_delta(link: &WorktreeLink, ttl_ms: u64) -> Option<WorktreeDelta> {
    let now = crate::time::now_ms();
    let key = cache_key(link);
    {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = guard.get(&key) {
            if now.saturating_sub(hit.at) < ttl_ms {
                return hit.value.clone();
            }
        }
        if guard.len() >= WORKTREE_DELTA_CACHE_MAX {
            guard.retain(|_, entry| now.saturating_sub(entry.at) < ttl_ms);
            if guard.len() >= WORKTREE_DELTA_CACHE_MAX {
                if let Some(oldest) = guard
                    .iter()
                    .min_by_key(|(_, entry)| entry.at)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest);
                }
            }
        }
        // Hold the lock across the git call so concurrent callers share it.
        let value = compute_worktree_delta(link, now);
        guard.insert(
            key,
            CacheEntry {
                at: now,
                value: value.clone(),
            },
        );
        value
    }
}

/// The cached delta at the default TTL.
pub fn worktree_delta(link: &WorktreeLink) -> Option<WorktreeDelta> {
    get_worktree_delta(link, WORKTREE_DELTA_TTL_MS)
}

pub fn worktree_delta_paths(delta: &WorktreeDelta) -> Vec<String> {
    let mut out: Vec<String> =
        Vec::with_capacity(delta.modified.len() + delta.deleted.len() + delta.untracked.len());
    out.extend(delta.modified.iter().cloned());
    out.extend(delta.deleted.iter().cloned());
    out.extend(delta.untracked.iter().cloned());
    out
}

pub fn worktree_delta_size(delta: &WorktreeDelta) -> usize {
    delta.modified.len() + delta.deleted.len() + delta.untracked.len()
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BranchIndexInfo {
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canonical_head_at_copy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub built_at: Option<String>,
    pub pending: Vec<String>,
    pub reindexed_files: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Compact, size-bounded delta summary for health and API payloads.
pub fn summarize_worktree_delta(
    delta: &WorktreeDelta,
    limit: usize,
    branch_index: Option<&BranchIndexInfo>,
) -> Value {
    let served_from = match branch_index.map(|b| b.state) {
        Some("ready") => "branch_index",
        _ => "canonical_index",
    };
    let cut = |xs: &[String]| -> Vec<String> {
        if xs.len() > limit {
            xs[..limit].to_vec()
        } else {
            xs.to_vec()
        }
    };
    let truncated = delta.modified.len() > limit
        || delta.deleted.len() > limit
        || delta.untracked.len() > limit;
    let note = if served_from == "branch_index" {
        "This session is served from a branch index: a copy of the canonical checkout index with \
         the files listed here re-indexed from this worktree, so results describe the branch. A \
         file whose latest edit has not been re-indexed yet is flagged stale_on_branch."
    } else {
        "This session is served from the canonical checkout index. Files listed here differ on this \
         worktree: index results for them describe the canonical version (flagged stale_on_branch), \
         and untracked files are not indexed at all. Read these files from disk."
    };
    let mut obj = Map::new();
    obj.insert("is_linked_worktree".into(), Value::Bool(true));
    obj.insert(
        "worktree_root".into(),
        Value::String(delta.worktree_root.clone()),
    );
    obj.insert(
        "canonical_root".into(),
        Value::String(delta.canonical_root.clone()),
    );
    obj.insert(
        "worktree_head".into(),
        Value::String(delta.worktree_head.clone()),
    );
    obj.insert(
        "canonical_head".into(),
        Value::String(delta.canonical_head.clone()),
    );
    obj.insert(
        "total".into(),
        Value::from(worktree_delta_size(delta) as u64),
    );
    obj.insert(
        "modified".into(),
        serde_json::to_value(cut(&delta.modified)).unwrap(),
    );
    obj.insert(
        "deleted".into(),
        serde_json::to_value(cut(&delta.deleted)).unwrap(),
    );
    obj.insert(
        "untracked".into(),
        serde_json::to_value(cut(&delta.untracked)).unwrap(),
    );
    obj.insert("truncated".into(), Value::Bool(truncated));
    obj.insert("served_from".into(), Value::String(served_from.into()));
    if let Some(info) = branch_index {
        obj.insert("branch_index".into(), serde_json::to_value(info).unwrap());
    }
    obj.insert("note".into(), Value::String(note.into()));
    Value::Object(obj)
}

fn list_key_matches(key: &str) -> bool {
    if matches!(key, "files" | "file_paths" | "filePaths") {
        return true;
    }
    if key.ends_with("_files") {
        return key.len() > "_files".len();
    }
    key.ends_with("Files") && key.len() > "Files".len()
}

fn normalize_path_string(p: &str, roots: &[&str]) -> String {
    let mut out = p.replace('\\', "/");
    for root in roots {
        let root_norm = root.replace('\\', "/");
        let prefix = format!("{}/", root_norm.trim_end_matches('/'));
        if out.starts_with(&prefix) {
            out = out[prefix.len()..].to_string();
            break;
        }
    }
    while let Some(rest) = out.strip_prefix("./") {
        out = rest.to_string();
    }
    out
}

/// Mark delta files in a parsed tool response, in place. Returns distinct
/// affected files in order of first appearance.
pub fn mark_stale_on_branch(payload: &mut Value, delta: &WorktreeDelta) -> Vec<String> {
    let delta_paths: std::collections::HashSet<String> =
        worktree_delta_paths(delta).into_iter().collect();
    if delta_paths.is_empty() {
        return Vec::new();
    }
    let roots = [delta.worktree_root.as_str(), delta.canonical_root.as_str()];
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    visit_stale(payload, 0, &delta_paths, &roots, &mut found, &mut seen);
    found
}

fn lookup_rel_path(
    s: &str,
    delta_paths: &std::collections::HashSet<String>,
    roots: &[&str],
) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    let rel = normalize_path_string(s, roots);
    delta_paths.contains(&rel).then_some(rel)
}

fn lookup_delta_path(
    value: Option<&Value>,
    delta_paths: &std::collections::HashSet<String>,
    roots: &[&str],
) -> Option<String> {
    lookup_rel_path(value?.as_str()?, delta_paths, roots)
}

/// Compacted navigation rows (`get_symbol` inside a batch) omit `file`/
/// `filePath`; their `symbol_id`/`symbolId` starts with the repository-relative
/// file path before the first `::` (e.g. `src/a.ts::Foo#class`). Derive the
/// file from it so a canonical-server batch still flags `stale_on_branch` on a
/// linked worktree.
fn lookup_symbol_id_path(
    value: Option<&Value>,
    delta_paths: &std::collections::HashSet<String>,
    roots: &[&str],
) -> Option<String> {
    let id = value?.as_str()?;
    let (file, _) = id.split_once("::")?;
    lookup_rel_path(file, delta_paths, roots)
}

fn visit_stale(
    node: &mut Value,
    depth: usize,
    delta_paths: &std::collections::HashSet<String>,
    roots: &[&str],
    found: &mut Vec<String>,
    seen: &mut std::collections::HashSet<String>,
) {
    const MAX_DEPTH: usize = 16;
    if depth > MAX_DEPTH {
        return;
    }
    match node {
        Value::Array(items) => {
            for item in items {
                visit_stale(item, depth + 1, delta_paths, roots, found, seen);
            }
        }
        Value::Object(obj) => {
            let mut hit: Option<String> = None;
            for key in ["path", "file", "file_path", "filePath"] {
                hit = lookup_delta_path(obj.get(key), delta_paths, roots);
                if hit.is_some() {
                    break;
                }
            }
            if hit.is_none() {
                for key in ["symbol_id", "symbolId"] {
                    hit = lookup_symbol_id_path(obj.get(key), delta_paths, roots);
                    if hit.is_some() {
                        break;
                    }
                }
            }
            if let Some(hit) = hit {
                obj.insert("stale_on_branch".into(), Value::Bool(true));
                if seen.insert(hit.clone()) {
                    found.push(hit);
                }
            }
            let keys: Vec<String> = obj.keys().cloned().collect();
            for key in keys {
                if let Some(Value::Array(items)) = obj.get(&key) {
                    if list_key_matches(&key) {
                        for item in items {
                            if let Some(hit) = lookup_delta_path(Some(item), delta_paths, roots) {
                                if seen.insert(hit.clone()) {
                                    found.push(hit);
                                }
                            }
                        }
                    }
                }
            }
            for value in obj.values_mut() {
                visit_stale(value, depth + 1, delta_paths, roots, found, seen);
            }
        }
        _ => {}
    }
}

/// One-line warning for `_warnings`; None when no delta file was involved.
pub fn stale_on_branch_warning(files: &[String], pending: bool) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let shown: Vec<&str> = files.iter().take(5).map(String::as_str).collect();
    let more = if files.len() > shown.len() {
        format!(" (+{} more)", files.len() - shown.len())
    } else {
        String::new()
    };
    if pending {
        Some(format!(
            "Worktree: {} file(s) in this result changed after the branch index last re-indexed \
             them (marked stale_on_branch; re-indexing is under way). Read them from disk: {}{}.",
            files.len(),
            shown.join(", "),
            more
        ))
    } else {
        Some(format!(
            "Worktree: {} file(s) in this result changed on this branch and the shared index holds \
             the canonical version (marked stale_on_branch). Read them from disk: {}{}.",
            files.len(),
            shown.join(", "),
            more
        ))
    }
}

/// Append a warning to a parsed JSON object's `_warnings` array.
pub fn push_warning(payload: &mut Value, warning: &str) {
    let Some(obj) = payload.as_object_mut() else {
        return;
    };
    let mut warnings: Vec<Value> = obj
        .get("_warnings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    warnings.push(Value::String(warning.to_string()));
    obj.insert("_warnings".into(), Value::Array(warnings));
}

/// Run `mark_stale_on_branch` + append its warning to a tool payload.
pub fn flag_stale_payload(
    payload: &mut Value,
    delta: &WorktreeDelta,
    pending: bool,
) -> Vec<String> {
    let files = mark_stale_on_branch(payload, delta);
    if let Some(warning) = stale_on_branch_warning(&files, pending) {
        push_warning(payload, &warning);
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn delta() -> WorktreeDelta {
        WorktreeDelta {
            worktree_root: "/wt".into(),
            canonical_root: "/main".into(),
            worktree_head: "a".repeat(40),
            canonical_head: "b".repeat(40),
            modified: vec!["src/a.ts".into()],
            deleted: vec!["src/gone.ts".into()],
            untracked: vec!["src/new.ts".into()],
            computed_at: 0,
        }
    }

    #[test]
    fn flags_objects_by_path_file_fields() {
        let mut payload = json!({
            "items": [
                { "file": "src/a.ts", "name": "alpha" },
                { "file": "src/b.ts", "name": "beta" },
                { "path": "src/gone.ts" },
                { "file_path": "src/new.ts" },
                { "filePath": "/wt/src/a.ts" }
            ]
        });
        let files = mark_stale_on_branch(&mut payload, &delta());
        assert_eq!(files, vec!["src/a.ts", "src/gone.ts", "src/new.ts"]);
        let flags: Vec<Option<bool>> = payload["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i.get("stale_on_branch").and_then(Value::as_bool))
            .collect();
        assert_eq!(
            flags,
            vec![Some(true), None, Some(true), Some(true), Some(true)]
        );
    }

    #[test]
    fn derives_file_from_compacted_symbol_id_in_canonical_batch() {
        // `compact_batch_payload` drops `file` from `get_symbol` rows; the
        // `symbol_id` prefix before `::` still names the file, so a canonical
        // fallback batch on a linked worktree must flag those stale rows.
        let mut payload = json!({
            "batch_results": [
                {
                    "tool": "get_symbol",
                    "result": {
                        "symbol_id": "src/a.ts::alpha#function",
                        "name": "alpha",
                        "line_start": 1,
                        "line_end": 3,
                        "source": "function alpha() {}"
                    }
                },
                {
                    "tool": "get_symbol",
                    "result": {
                        "symbol_id": "/main/src/gone.ts::Foo#class",
                        "name": "Foo"
                    }
                },
                {
                    "tool": "get_symbol",
                    "result": {
                        "symbol_id": "src/other.ts::beta#function",
                        "name": "beta"
                    }
                },
                {
                    "tool": "get_symbol",
                    "result": { "symbolId": "src/new.ts::Bar#class", "name": "Bar" }
                }
            ],
            "total": 4
        });
        let files = mark_stale_on_branch(&mut payload, &delta());
        assert_eq!(files, vec!["src/a.ts", "src/gone.ts", "src/new.ts"]);
        let rows = payload["batch_results"].as_array().unwrap();
        assert_eq!(
            rows[0]["result"]["stale_on_branch"],
            Value::Bool(true),
            "{}",
            rows[0]
        );
        assert!(rows[1]["result"].get("stale_on_branch").is_some());
        assert!(rows[2]["result"].get("stale_on_branch").is_none());
        assert_eq!(rows[3]["result"]["stale_on_branch"], Value::Bool(true));
    }

    #[test]
    fn flag_stale_payload_adds_warning_for_compacted_symbol_rows() {
        let mut payload = json!({
            "symbol_id": "src/a.ts::alpha#function",
            "name": "alpha"
        });
        let files = flag_stale_payload(&mut payload, &delta(), false);
        assert_eq!(files, vec!["src/a.ts"]);
        assert_eq!(payload["stale_on_branch"], Value::Bool(true));
        let warning = payload["_warnings"][0].as_str().unwrap();
        assert!(warning.contains("src/a.ts"), "{warning}");
    }
}
