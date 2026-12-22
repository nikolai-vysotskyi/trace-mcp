// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace remove [dir]` — unregister a project and delete its index family.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use trace_core::{normalize_abs, Result, TraceError};

use super::config::remove_project_config;
use super::holders::has_live_holder_or_unknown;
use super::paths::{short_path, Paths};
use super::project_root::find_project_root;
use super::registry::{
    delete_db_family, find_parent_project, get_project, shared_db_reason, unregister_project,
    RegistryEntry,
};

struct DbDeleteOutcome {
    db_deleted: bool,
    db_kept: bool,
    reason: Option<&'static str>,
}

fn guarded_delete_db(
    paths: &Paths,
    db_path: &str,
    self_root: &str,
    keep_db: bool,
) -> DbDeleteOutcome {
    let db = Path::new(db_path);
    if keep_db {
        return DbDeleteOutcome {
            db_deleted: false,
            db_kept: db.exists(),
            reason: None,
        };
    }
    if !db.exists() {
        return DbDeleteOutcome {
            db_deleted: false,
            db_kept: false,
            reason: None,
        };
    }
    if let Some(reason) = shared_db_reason(paths, db_path, self_root) {
        return DbDeleteOutcome {
            db_deleted: false,
            db_kept: true,
            reason: Some(reason),
        };
    }
    if has_live_holder_or_unknown(db, Some(self_root)) {
        return DbDeleteOutcome {
            db_deleted: false,
            db_kept: true,
            reason: Some("holder"),
        };
    }
    let (deleted, _) = delete_db_family(db);
    let base_deleted = deleted
        .iter()
        .any(|p| normalize_abs(p) == normalize_abs(db));
    DbDeleteOutcome {
        db_deleted: base_deleted,
        db_kept: false,
        reason: None,
    }
}

fn delete_status_sentinels(paths: &Paths, root: &str) {
    let hash = trace_core::project_hash(root);
    let Ok(entries) = fs::read_dir(&paths.status_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(&hash) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn clean_topology(_root: &str) -> (u64, u64) {
    // Topology store is ported by another work package; nothing to clean yet.
    (0, 0)
}

fn human_note(lines: &[String], title: &str) {
    println!("\n{title}");
    for line in lines {
        println!("  {line}");
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_remove_from_multi_root(
    paths: &Paths,
    child_root: &str,
    parent: &RegistryEntry,
    force: bool,
    keep_db: bool,
    json_output: bool,
) -> Result<i32> {
    let _ = force;
    let current_children = parent.children.clone().unwrap_or_default();
    let new_children: Vec<String> = current_children
        .into_iter()
        .filter(|c| normalize_abs(Path::new(c)) != normalize_abs(Path::new(child_root)))
        .collect();
    let excluded = Path::new(child_root)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| child_root.to_string());

    if new_children.is_empty() {
        let outcome = guarded_delete_db(paths, &parent.db_path, &parent.root, keep_db);
        clean_topology(&parent.root);
        let _ = remove_project_config(paths, &parent.root);
        unregister_project(paths, Path::new(&parent.root));
        delete_status_sentinels(paths, &parent.root);
        if json_output {
            let mut value = json!({
                "status": "removed_multi_root",
                "reason": "no children remaining",
                "parent": parent.name,
                "dbDeleted": outcome.db_deleted,
                "dbKept": outcome.db_kept,
                "dbShared": outcome.reason.is_some(),
            });
            if let Some(reason) = outcome.reason {
                value["dbSharedReason"] = Value::String(reason.into());
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&value)
                    .map_err(|e| TraceError::Parse(e.to_string()))?
            );
        } else {
            println!("No children remaining — entire multi-root project removed.");
            println!("Multi-root project unregistered.");
        }
        return Ok(0);
    }

    let outcome = guarded_delete_db(paths, &parent.db_path, &parent.root, keep_db);
    clean_topology(&parent.root);
    let _ = remove_project_config(paths, &parent.root);
    unregister_project(paths, Path::new(&parent.root));
    delete_status_sentinels(paths, &parent.root);

    let hint = if new_children.len() == 1 {
        format!(
            "Run `trace-mcp add {}` to re-register the remaining project individually.",
            new_children[0]
        )
    } else {
        format!(
            "Run `trace-mcp add {}` to re-register with {} children.",
            parent.root,
            new_children.len()
        )
    };
    if json_output {
        let remaining = if new_children.len() == 1 {
            Value::String(
                Path::new(&new_children[0])
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| new_children[0].clone()),
            )
        } else {
            Value::Array(
                new_children
                    .iter()
                    .map(|c| {
                        Value::String(
                            Path::new(c)
                                .file_name()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_else(|| c.clone()),
                        )
                    })
                    .collect(),
            )
        };
        let mut value = json!({
            "status": "excluded_from_multi_root",
            "excluded": excluded,
            "remaining": remaining,
            "dbDeleted": outcome.db_deleted,
            "dbKept": outcome.db_kept,
            "dbShared": outcome.reason.is_some(),
            "hint": hint,
        });
        if let Some(reason) = outcome.reason {
            value["dbSharedReason"] = Value::String(reason.into());
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|e| TraceError::Parse(e.to_string()))?
        );
    } else {
        println!("Excluded: {excluded}");
        println!("{hint}");
    }
    Ok(0)
}

pub fn run(
    paths: &Paths,
    dir: Option<PathBuf>,
    force: bool,
    keep_db: bool,
    json_output: bool,
) -> Result<i32> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let resolved = normalize_abs(&cwd.join(dir.unwrap_or_else(|| PathBuf::from("."))));
    let project_root = find_project_root(paths, &resolved).unwrap_or_else(|_| resolved.clone());
    let root_str = project_root.to_string_lossy().into_owned();

    if let Some(parent) = find_parent_project(paths, &project_root) {
        return handle_remove_from_multi_root(
            paths,
            &root_str,
            &parent,
            force,
            keep_db,
            json_output,
        );
    }

    let Some(entry) = get_project(paths, &project_root) else {
        if json_output {
            println!(
                "{}",
                serde_json::to_string(&json!({
                    "status": "not_registered",
                    "dir": root_str,
                }))
                .map_err(|e| TraceError::Parse(e.to_string()))?
            );
        } else {
            eprintln!("Project not registered: {root_str}");
            println!("Use `trace-mcp list` to see registered projects.");
        }
        return Ok(0);
    };

    let outcome = guarded_delete_db(paths, &entry.db_path, &entry.root, keep_db);
    let (topo_sub, topo_svc) = clean_topology(&entry.root);
    let _ = remove_project_config(paths, &entry.root);
    unregister_project(paths, Path::new(&entry.root));
    delete_status_sentinels(paths, &entry.root);

    if json_output {
        let mut value = json!({
            "status": "removed",
            "project": entry.name,
            "root": entry.root,
            "dbDeleted": outcome.db_deleted,
            "dbKept": outcome.db_kept,
            "dbShared": outcome.reason.is_some(),
            "topologyCleaned": topo_sub > 0 || topo_svc > 0,
        });
        if let Some(reason) = outcome.reason {
            value["dbSharedReason"] = Value::String(reason.into());
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&value).map_err(|e| TraceError::Parse(e.to_string()))?
        );
    } else {
        let mut lines = Vec::new();
        lines.push(format!("Project: {}", entry.name));
        if outcome.db_deleted {
            lines.push(format!(
                "Database deleted: {}",
                short_path(Path::new(&entry.db_path))
            ));
        } else if outcome.reason.is_some() {
            lines.push(format!(
                "Database kept (shared with another project): {}",
                short_path(Path::new(&entry.db_path))
            ));
        } else if keep_db {
            lines.push(format!(
                "Database kept: {}",
                short_path(Path::new(&entry.db_path))
            ));
        }
        if topo_sub > 0 || topo_svc > 0 {
            lines.push(format!(
                "Topology cleaned: {topo_svc} service(s), {topo_sub} subproject(s)"
            ));
        }
        lines.push("Config removed".to_string());
        human_note(&lines, "Removed");
        println!("Project unregistered.");
    }
    Ok(0)
}
