// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace doctor` — project serve-root, registry/DB integrity, state hygiene,
//! competing-tool conflicts, version drift and optional `--fix`.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Map, Value};
use trace_core::{Result, TraceError};

use super::config::{
    find_orphan_tmp_files_under_home, find_prunable_project_sections, prune_project_sections,
};
use super::paths::{ensure_global_dirs, raw_home_dir, short_path, Paths};
use super::project_root::{
    dangerous_root_reason, discover_child_projects, find_project_root, has_root_markers,
    resolve_serve_roots,
};
use super::registry::{
    find_ephemeral_projects, find_overlapping_projects, inspect_registry, list_projects,
    prune_stale_projects, unregister_project,
};
use super::savings::{build_savings_report, format_savings_report};

const SHIPPED_LAUNCHER_VERSION: &str = crate::launcher::LAUNCHER_VERSION;

fn diagnose_serve_root(paths: &Paths) -> Value {
    let roots = resolve_serve_roots(paths, None);
    let index_root_str = roots.index_root.to_string_lossy().into_owned();
    let danger = dangerous_root_reason(&index_root_str);
    let registered = super::registry::get_project(paths, &roots.index_root).is_some();

    let (status, detail) = if let Some(reason) = &danger {
        (
            "dangerous",
            format!(
                "{} is a {} — serve refuses to index it. Launch trace-mcp with the project as cwd, or set TRACE_MCP_REPO_ROOT.",
                short_path(&roots.index_root),
                reason
            ),
        )
    } else if registered {
        (
            "ok",
            format!(
                "{} is registered and would be served.",
                short_path(&roots.index_root)
            ),
        )
    } else if has_root_markers(&roots.index_root) {
        (
            "will-register",
            format!(
                "{} is not registered yet — serve would auto-register and index it.",
                short_path(&roots.index_root)
            ),
        )
    } else {
        let above = find_project_root(paths, &roots.index_root).ok();
        match above {
            Some(above) if above != roots.index_root => (
                "root-above-cwd",
                format!(
                    "{} has no project markers; the nearest project root is {}, above it. Serve will NOT auto-register — it indexes nothing until you launch it from the project or set TRACE_MCP_REPO_ROOT.",
                    short_path(&roots.index_root),
                    short_path(&above)
                ),
            ),
            _ => (
                "not-a-project",
                format!(
                    "{} has no project markers — serve would index nothing. Launch trace-mcp with the project as cwd, or set TRACE_MCP_REPO_ROOT.",
                    short_path(&roots.index_root)
                ),
            ),
        }
    };

    json!({
        "cwd": roots.cwd.to_string_lossy(),
        "indexRoot": index_root_str,
        "envOverride": roots.env_override,
        "worktreeMainRoot": roots.worktree_main_root,
        "registered": registered,
        "dangerReason": danger,
        "status": status,
        "detail": detail,
    })
}

fn check_db_readable(db_path: &str) -> bool {
    let Ok(conn) = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return false;
    };
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| {
        row.get::<_, i64>(0)
    })
    .is_ok()
}

fn diagnose_registry(paths: &Paths) -> Value {
    let inspection = inspect_registry(paths);
    let mut entries_json = Vec::new();
    let mut stale_count = 0;
    for entry in &inspection.entries {
        let status = if !Path::new(&entry.root).exists() {
            "missing_root"
        } else if !Path::new(&entry.db_path).exists() {
            "db_missing"
        } else if check_db_readable(&entry.db_path) {
            "ok"
        } else {
            "db_unreadable"
        };
        if status != "ok" {
            stale_count += 1;
        }
        entries_json.push(json!({
            "root": entry.root,
            "name": entry.name,
            "dbPath": entry.db_path,
            "status": status,
        }));
    }

    let overlaps: Vec<Value> = find_overlapping_projects(paths)
        .into_iter()
        .map(|o| {
            json!({
                "ancestorName": o.ancestor.name,
                "ancestorRoot": o.ancestor.root,
                "descendantName": o.descendant.name,
                "descendantRoot": o.descendant.root,
            })
        })
        .collect();

    let registered_roots: Vec<String> = list_projects(paths).into_iter().map(|e| e.root).collect();
    let mut unregistered_nested = Vec::new();
    for entry in list_projects(paths) {
        if entry.is_multi_root() {
            continue;
        }
        let root = PathBuf::from(&entry.root);
        if !root.is_dir() {
            continue;
        }
        for child in discover_child_projects(&root) {
            let child_str = child.to_string_lossy().into_owned();
            if registered_roots.contains(&child_str) {
                continue;
            }
            if entry
                .children
                .as_ref()
                .is_some_and(|c| c.iter().any(|x| x == &child_str))
            {
                continue;
            }
            unregistered_nested.push(json!({
                "parentName": entry.name,
                "parentRoot": entry.root,
                "nestedRepoRoot": child_str,
            }));
        }
    }

    let ephemeral: Vec<Value> = find_ephemeral_projects(paths, 24.0)
        .into_iter()
        .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
        .collect();

    json!({
        "registryPath": paths.registry_path.to_string_lossy(),
        "registryExists": inspection.exists,
        "registryCorrupt": inspection.corrupt,
        "entries": entries_json,
        "staleCount": stale_count,
        "truncatedCount": 0,
        "overlaps": overlaps,
        "unregisteredNestedRepos": unregistered_nested,
        "ephemeralProjects": ephemeral,
    })
}

fn diagnose_topology(paths: &Paths) -> Value {
    json!({
        "topologyPath": paths.topology_db_path.to_string_lossy(),
        "topologyExists": paths.topology_db_path.exists(),
        "staleServices": [],
        "missingDbServices": [],
        "unindexedServices": [],
        "staleDbPathServices": [],
        "staleSubprojects": [],
        "staleCount": 0,
    })
}

fn diagnose_decisions(paths: &Paths) -> Value {
    json!({
        "decisionsPath": paths.decisions_db_path.to_string_lossy(),
        "decisionsExists": paths.decisions_db_path.exists(),
        "staleRoots": [],
        "staleDecisionsCount": 0,
        "staleDecisions": [],
    })
}

fn diagnose_state_hygiene(paths: &Paths) -> Value {
    let registered: Vec<String> = list_projects(paths).into_iter().map(|e| e.root).collect();
    let prunable = find_prunable_project_sections(paths, &registered);
    let stale_tmp: Vec<String> = find_orphan_tmp_files_under_home(paths)
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    json!({
        "prunableConfigSections": prunable,
        "staleTmpFiles": stale_tmp,
        "staleCount": prunable.len() + stale_tmp.len(),
    })
}

fn version_drift(paths: &Paths) -> Value {
    let cli_version = env!("CARGO_PKG_VERSION");
    let health = super::http::get_json(paths.default_daemon_port, "/health", 300);
    let daemon_version = health
        .as_ref()
        .and_then(|h| h.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string);
    if daemon_version.is_none() {
        return json!({
            "drift": false,
            "cliVersion": cli_version,
            "daemonVersion": null,
            "launcherVersion": null,
            "daemonRunning": false,
            "status": "daemon_offline",
        });
    }
    let daemon_version = daemon_version.unwrap();
    let drift = daemon_version != cli_version;
    json!({
        "drift": drift,
        "cliVersion": cli_version,
        "daemonVersion": daemon_version,
        "launcherVersion": null,
        "daemonRunning": true,
        "status": if drift { if cli_version < daemon_version.as_str() { "cli_older" } else { "cli_newer" } } else { "in_sync" },
    })
}

fn diagnose_processes(paths: &Paths) -> Value {
    // Best-effort inventory via `ps`; failure is reported, never fatal.
    let registered_pid: Option<i64> = super::daemon::read_registered_daemon_pid(paths);
    if !cfg!(unix) {
        return json!({
            "processes": [],
            "daemons": [],
            "duplicates": [],
            "orphans": [],
            "registeredPid": registered_pid,
            "listFailed": true,
        });
    }
    let output = std::process::Command::new("ps")
        .args(["-ax", "-o", "pid=,ppid=,rss=,etime=,command="])
        .output();
    let Ok(output) = output else {
        return json!({
            "processes": [],
            "daemons": [],
            "duplicates": [],
            "orphans": [],
            "registeredPid": registered_pid,
            "listFailed": true,
        });
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let self_pid = std::process::id() as i64;
    let mut processes = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let pid = parts.next().and_then(|s| s.parse::<i64>().ok());
        let ppid = parts.next().and_then(|s| s.parse::<i64>().ok());
        let rss_kb = parts.next().and_then(|s| s.parse::<i64>().ok());
        let _etime = parts.next();
        let command = parts.collect::<Vec<_>>().join(" ");
        let Some(pid) = pid else { continue };
        if pid == self_pid {
            continue;
        }
        let is_trace = command.contains("trace-mcp")
            || command.contains("trace_mcp")
            || command.contains("serve-http")
            || command.contains("dist/cli.js")
            || command.contains("dist/proxy.js")
            || command.contains("/bin/trace ");
        if !is_trace {
            continue;
        }
        let role = if command.contains("serve-http") {
            "daemon"
        } else if command.contains("serve") || command.contains("proxy") {
            "stdio-session"
        } else if command.contains(".app/Contents/") || command.contains("--type=") {
            "desktop-app"
        } else {
            "cli"
        };
        processes.push(json!({
            "pid": pid,
            "ppid": ppid,
            "rssBytes": rss_kb.map(|kb| kb * 1024),
            "ageSec": null,
            "command": command,
            "role": role,
            "isSelf": false,
        }));
    }
    let daemons: Vec<Value> = processes
        .iter()
        .filter(|p| p["role"] == "daemon")
        .cloned()
        .collect();
    let duplicates: Vec<Value> = if daemons.len() > 1 {
        let keeper = registered_pid
            .filter(|pid| daemons.iter().any(|d| d["pid"] == *pid))
            .unwrap_or_else(|| daemons[0]["pid"].as_i64().unwrap_or(0));
        daemons
            .iter()
            .filter(|d| d["pid"].as_i64() != Some(keeper))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let orphans: Vec<Value> = processes
        .iter()
        .filter(|p| p["ppid"].as_i64() == Some(1) && p["role"] == "stdio-session")
        .cloned()
        .collect();
    json!({
        "processes": processes,
        "daemons": daemons,
        "duplicates": duplicates,
        "orphans": orphans,
        "registeredPid": registered_pid,
        "listFailed": false,
    })
}

fn competitor_for(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "jcodemunch" | "jcodemunch-mcp" => Some("jcodemunch-mcp"),
        "code-index" | "code-index-mcp" => Some("code-index"),
        "repomix" | "repomix-mcp" | "repopack" => Some("repomix"),
        "aider" | "aider-mcp" => Some("aider"),
        "sourcegraph" | "sourcegraph-mcp" => Some("sourcegraph"),
        "cody" | "cody-mcp" => Some("sourcegraph-cody"),
        "codebase-mcp" => Some("codebase-mcp"),
        "code-compass" | "code-compass-mcp" => Some("code-compass"),
        "repo-map" | "repo-map-mcp" => Some("repo-map"),
        "greptile" | "greptile-mcp" => Some("greptile"),
        "codegraph" | "codegraph-mcp" => Some("codegraph"),
        "codesearch" | "codesearch-mcp" => Some("codesearch"),
        _ => None,
    }
}

fn conflict_scan_paths(project_root: Option<&Path>) -> Vec<(&'static str, PathBuf)> {
    let home = raw_home_dir();
    let mut out: Vec<(&'static str, PathBuf)> = Vec::new();
    if let Some(root) = project_root {
        out.push(("claude-code", root.join(".mcp.json")));
        out.push(("claw-code", root.join(".claw.json")));
        out.push(("cursor", root.join(".cursor").join("mcp.json")));
        out.push(("windsurf", root.join(".windsurf").join("mcp.json")));
        out.push(("junie", root.join(".junie").join("mcp").join("mcp.json")));
    }
    out.push(("claude-code", home.join(".claude.json")));
    out.push(("claude-code", home.join(".claude").join("settings.json")));
    out.push(("claw-code", home.join(".claw").join("settings.json")));
    if cfg!(target_os = "macos") {
        out.push((
            "claude-desktop",
            home.join("Library")
                .join("Application Support")
                .join("Claude")
                .join("claude_desktop_config.json"),
        ));
    }
    out.push(("cursor", home.join(".cursor").join("mcp.json")));
    out.push(("windsurf", home.join(".windsurf").join("mcp.json")));
    out.push((
        "continue",
        home.join(".continue").join("mcpServers").join("mcp.json"),
    ));
    out.push(("junie", home.join(".junie").join("mcp").join("mcp.json")));
    out
}

fn detect_conflicts(project_root: Option<&Path>) -> Value {
    let mut conflicts: Vec<Value> = Vec::new();
    for (client, path) in conflict_scan_paths(project_root) {
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(Value::Object(obj)) = super::jsonc::parse_value(&raw) else {
            continue;
        };
        let servers = obj
            .get("mcpServers")
            .or_else(|| obj.get("servers"))
            .and_then(Value::as_object);
        let Some(servers) = servers else { continue };
        for server_name in servers.keys() {
            let Some(competitor) = competitor_for(server_name) else {
                continue;
            };
            let short = short_path(&path);
            conflicts.push(json!({
                "id": format!("mcp:{server_name}:{client}:{}", path.display()),
                "category": "mcp_server",
                "severity": "critical",
                "summary": format!("Competing MCP server \"{server_name}\" registered in {client}"),
                "detail": format!("Server \"{server_name}\" ({competitor}) is registered in {short}. It provides overlapping code intelligence tools that will conflict with trace-mcp."),
                "target": path.to_string_lossy(),
                "competitor": competitor,
                "fixable": true,
            }));
        }
    }

    // CLAUDE.md competitor markers/blocks.
    let mut claude_paths: Vec<PathBuf> = Vec::new();
    if let Some(root) = project_root {
        claude_paths.push(root.join("CLAUDE.md"));
    }
    let home = raw_home_dir();
    claude_paths.push(home.join(".claude").join("CLAUDE.md"));
    for path in claude_paths {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let lower = text.to_ascii_lowercase();
        for (needle, competitor, marker) in [
            (
                "<!-- jcodemunch:start -->",
                "jcodemunch-mcp",
                "jcodemunch:start",
            ),
            (
                "<!-- code-index:start -->",
                "code-index",
                "code-index:start",
            ),
            ("<!-- repomix:start -->", "repomix", "repomix:start"),
            ("<!-- aider:start -->", "aider", "aider:start"),
        ] {
            if lower.contains(needle) {
                conflicts.push(json!({
                    "id": format!("claude_md:{marker}:{}", path.display()),
                    "category": "claude_md",
                    "severity": "warning",
                    "summary": format!("Competing {competitor} block in CLAUDE.md"),
                    "detail": format!("{} contains a {competitor} instruction block that may conflict with trace-mcp.", short_path(&path)),
                    "target": path.to_string_lossy(),
                    "competitor": competitor,
                    "fixable": false,
                }));
            }
        }
    }

    // Competing project config files.
    if let Some(root) = project_root {
        for (file, competitor) in [
            (".jcodemunch.jsonc", "jcodemunch-mcp"),
            (".code-index.json", "code-index"),
            (".aider.conf.yml", "aider"),
            (".repomixignore", "repomix"),
        ] {
            let path = root.join(file);
            if path.exists() {
                conflicts.push(json!({
                    "id": format!("config_file:{competitor}:{}", path.display()),
                    "category": "config_file",
                    "severity": "warning",
                    "summary": format!("Competing {competitor} config file present"),
                    "detail": format!("{} is a {competitor} configuration file.", short_path(&path)),
                    "target": path.to_string_lossy(),
                    "competitor": competitor,
                    "fixable": false,
                }));
            }
        }
    }

    json!({
        "conflicts": conflicts,
        "scannedAt": super::paths::now_iso8601(),
        "projectRoot": project_root.map(|p| p.to_string_lossy().into_owned()),
    })
}

/// Comment out a `"key": <value>` entry with `// ` line prefixes (mirrors
/// `commentOutJsonKey` in `src/init/conflict-resolver.ts`).
fn comment_out_json_key(raw: &str, key: &str) -> Option<String> {
    let key_literal = serde_json::to_string(key).ok()?;
    let mut lines: Vec<String> = raw.split('\n').map(str::to_string).collect();
    let start = lines.iter().position(|line| {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            return false;
        }
        let Some(rest) = trimmed.strip_prefix(&key_literal) else {
            return false;
        };
        rest.trim_start().starts_with(':')
    })?;
    let mut end = start;
    let mut brace_depth: i64 = 0;
    let mut found_open = false;
    for (offset, line) in lines.iter().enumerate().skip(start) {
        let bytes = line.as_bytes();
        let mut in_string = false;
        let mut escaped = false;
        for &b in bytes {
            if in_string {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_string = false;
                }
                continue;
            }
            if b == b'"' {
                in_string = true;
            } else if b == b'{' || b == b'[' {
                brace_depth += 1;
                found_open = true;
            } else if b == b'}' || b == b']' {
                brace_depth -= 1;
            }
        }
        if found_open && brace_depth <= 0 {
            end = offset;
            break;
        }
        if !found_open && offset == start {
            end = offset;
            break;
        }
    }
    for line in lines.iter_mut().take(end + 1).skip(start) {
        *line = format!("// {line}");
    }
    Some(lines.join("\n"))
}

fn fix_conflicts(conflicts: &[Value], dry_run: bool) -> Vec<Value> {
    let mut results = Vec::new();
    for conflict in conflicts {
        if conflict.get("fixable").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let id = conflict.get("id").and_then(Value::as_str).unwrap_or("");
        let category = conflict
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or("");
        let target = conflict.get("target").and_then(Value::as_str).unwrap_or("");
        if category != "mcp_server" {
            results.push(json!({
                "conflictId": id,
                "action": "skipped",
                "detail": "No automatic fix strategy for this category",
                "target": target,
            }));
            continue;
        }
        let server_name = id.split(':').nth(1).unwrap_or("");
        if dry_run {
            results.push(json!({
                "conflictId": id,
                "action": "disabled",
                "detail": format!("Would comment out \"{server_name}\" in {}", short_path(Path::new(target))),
                "target": target,
            }));
            continue;
        }
        let Ok(raw) = fs::read_to_string(target) else {
            results.push(json!({
                "conflictId": id,
                "action": "skipped",
                "detail": "Config file no longer exists",
                "target": target,
            }));
            continue;
        };
        let Some(updated) = comment_out_json_key(&raw, server_name) else {
            results.push(json!({
                "conflictId": id,
                "action": "skipped",
                "detail": format!("Server \"{server_name}\" not found (already disabled?)"),
                "target": target,
            }));
            continue;
        };
        match super::paths::atomic_write_string(Path::new(target), &updated, None) {
            Ok(()) => results.push(json!({
                "conflictId": id,
                "action": "disabled",
                "detail": format!("Commented out \"{server_name}\" in {}", short_path(Path::new(target))),
                "target": target,
            })),
            Err(err) => results.push(json!({
                "conflictId": id,
                "action": "skipped",
                "detail": format!("Failed to update config: {err}"),
                "target": target,
            })),
        }
    }
    results
}

fn registry_fix(paths: &Paths, registry: &Value, dry_run: bool) -> Value {
    let entries = registry["entries"].as_array().cloned().unwrap_or_default();
    let missing_roots: Vec<String> = entries
        .iter()
        .filter(|e| e["status"] == "missing_root")
        .filter_map(|e| e["root"].as_str().map(str::to_string))
        .collect();
    let overlaps = registry["overlaps"].as_array().cloned().unwrap_or_default();
    let unregistered_nested = registry["unregisteredNestedRepos"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut overlap_containers: Vec<String> = Vec::new();
    let mut blocked_containers: Vec<Value> = Vec::new();
    for o in &overlaps {
        let Some(root) = o["ancestorRoot"].as_str() else {
            continue;
        };
        if overlap_containers.iter().any(|r| r == root)
            || blocked_containers
                .iter()
                .any(|b| b["root"].as_str() == Some(root))
        {
            continue;
        }
        let orphaned_paths: Vec<Value> = unregistered_nested
            .iter()
            .filter(|nr| nr["parentRoot"].as_str() == Some(root))
            .filter_map(|nr| {
                nr["nestedRepoRoot"]
                    .as_str()
                    .map(|p| Value::String(p.to_string()))
            })
            .collect();
        if !orphaned_paths.is_empty() {
            let name = o["ancestorName"].as_str().unwrap_or(root);
            blocked_containers.push(json!({
                "root": root,
                "name": name,
                "orphanedPaths": orphaned_paths,
            }));
        } else {
            overlap_containers.push(root.to_string());
        }
    }
    let ephemeral_roots: Vec<String> = registry["ephemeralProjects"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|e| e["root"].as_str().map(str::to_string))
        .collect();

    if dry_run {
        return json!({
            "removedMissingRoots": missing_roots,
            "removedOverlapContainers": overlap_containers,
            "blockedOverlapContainers": blocked_containers,
            "removedEphemeralProjects": ephemeral_roots,
        });
    }
    let removed_missing = prune_stale_projects(paths);
    for root in &overlap_containers {
        unregister_project(paths, Path::new(root));
    }
    for root in &ephemeral_roots {
        unregister_project(paths, Path::new(root));
    }
    json!({
        "removedMissingRoots": removed_missing,
        "removedOverlapContainers": overlap_containers,
        "blockedOverlapContainers": blocked_containers,
        "removedEphemeralProjects": ephemeral_roots,
    })
}

fn state_hygiene_fix(paths: &Paths, report: &Value, dry_run: bool) -> Value {
    let prunable: Vec<String> = report["prunableConfigSections"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let stale_tmp: Vec<String> = report["staleTmpFiles"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    if dry_run {
        return json!({
            "removedConfigSections": prunable,
            "removedTmpFiles": stale_tmp,
        });
    }
    let removed_sections = prune_project_sections(paths, &prunable).unwrap_or_default();
    let mut removed_tmp = Vec::new();
    for path in &stale_tmp {
        if fs::remove_file(path).is_ok() {
            removed_tmp.push(path.clone());
        }
    }
    json!({
        "removedConfigSections": removed_sections,
        "removedTmpFiles": removed_tmp,
    })
}

fn read_launcher_config(path: &Path) -> Map<String, Value> {
    let mut map = Map::new();
    let Ok(text) = fs::read_to_string(path) else {
        return map;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let value = v.trim().trim_matches('"').trim_matches('\'');
            map.insert(k.trim().to_string(), Value::String(value.to_string()));
        }
    }
    map
}

fn diagnose_launcher(paths: &Paths, json_output: bool) -> Result<i32> {
    let config = read_launcher_config(&paths.launcher_env_path);
    let node = config.get("TRACE_MCP_NODE").and_then(Value::as_str);
    let cli = config.get("TRACE_MCP_CLI").and_then(Value::as_str);
    let version = config.get("TRACE_MCP_VERSION").and_then(Value::as_str);
    let node_exists = node.is_some_and(|p| Path::new(p).exists());
    let cli_exists = cli.is_some_and(|p| Path::new(p).exists());
    let launcher_exists = paths.launcher_bin_path.exists();
    let (exec_ok, exec_detail) = if launcher_exists {
        let out = std::process::Command::new(&paths.launcher_bin_path)
            .arg("--version")
            .output();
        match out {
            Ok(out) if out.status.success() => (
                true,
                format!("trace-mcp {}", String::from_utf8_lossy(&out.stdout).trim()),
            ),
            Ok(out) => (
                false,
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ),
            Err(err) => (false, err.to_string()),
        }
    } else {
        (false, "launcher not installed".to_string())
    };
    let config_exists = paths.launcher_env_path.exists();
    let up_to_date = version == Some(SHIPPED_LAUNCHER_VERSION);
    let ok = up_to_date && config_exists && node_exists && cli_exists && exec_ok;
    let report = json!({
        "launcherDir": paths.home.to_string_lossy(),
        "launcherPath": paths.launcher_bin_path.to_string_lossy(),
        "configPath": paths.launcher_env_path.to_string_lossy(),
        "installedVersion": version,
        "shippedVersion": SHIPPED_LAUNCHER_VERSION,
        "upToDate": up_to_date,
        "configExists": config_exists,
        "config": {
            "node": node,
            "cli": cli,
            "version": version,
        },
        "nodeExists": node_exists,
        "cliExists": cli_exists,
        "executionCheck": { "ok": exec_ok, "detail": exec_detail },
        "registeredPaths": [],
        "ok": ok,
    });
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| TraceError::Parse(e.to_string()))?
        );
    } else {
        println!("trace-mcp doctor --launcher");
        println!("  Launcher dir:       {}", short_path(&paths.home));
        println!(
            "  Launcher path:      {}",
            short_path(&paths.launcher_bin_path)
        );
        println!(
            "  Installed version:  {}",
            version.unwrap_or("(not installed)")
        );
        println!("  Shipped version:    {SHIPPED_LAUNCHER_VERSION}");
        println!(
            "  Up-to-date:         {}",
            if up_to_date {
                "yes"
            } else {
                "NO — run `trace-mcp init` to upgrade"
            }
        );
        println!(
            "  Config file:        {}",
            short_path(&paths.launcher_env_path)
        );
        println!(
            "  Config exists:      {}",
            if config_exists { "yes" } else { "NO" }
        );
        println!(
            "  Execution check:    {}",
            if exec_ok { "OK" } else { "FAIL" }
        );
        println!("    {exec_detail}");
    }
    Ok(if ok { 0 } else { 1 })
}

pub fn run(
    paths: &Paths,
    fix: bool,
    fix_interactive: bool,
    dry_run: bool,
    json_output: bool,
    launcher: bool,
) -> Result<i32> {
    if launcher {
        return diagnose_launcher(paths, json_output);
    }
    let _ = ensure_global_dirs(paths);
    let serve_root = diagnose_serve_root(paths);
    let version_drift = version_drift(paths);
    let daemon_processes = diagnose_processes(paths);
    let registry = diagnose_registry(paths);
    let topology = diagnose_topology(paths);
    let decisions = diagnose_decisions(paths);
    let state_hygiene = diagnose_state_hygiene(paths);
    let savings = build_savings_report(paths);

    let project_root = find_project_root(
        paths,
        &std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    )
    .ok();
    let conflict_report = detect_conflicts(project_root.as_deref());
    let conflicts = conflict_report["conflicts"]
        .as_array()
        .cloned()
        .unwrap_or_default();

    let do_fix = fix || fix_interactive;
    let fix_mode = do_fix || dry_run;

    if json_output {
        if fix_mode {
            let reg_fix = registry_fix(paths, &registry, dry_run);
            let state_fix = state_hygiene_fix(paths, &state_hygiene, dry_run);
            let fixes = fix_conflicts(&conflicts, dry_run);
            let payload = json!({
                "serveRoot": serve_root,
                "versionDrift": version_drift,
                "daemonProcesses": daemon_processes,
                "registry": registry,
                "registryFix": reg_fix,
                "topology": topology,
                "topologyFix": { "removedServices": [], "removedSubprojects": [] },
                "decisions": decisions,
                "decisionsFix": { "removedRoots": [], "removedDecisions": 0 },
                "stateHygiene": state_hygiene,
                "stateHygieneFix": state_fix,
                "savings": savings,
                "conflicts": conflicts,
                "fixes": fixes,
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&payload)
                    .map_err(|e| TraceError::Parse(e.to_string()))?
            );
        } else {
            let mut payload = Map::new();
            payload.insert("serveRoot".into(), serve_root);
            payload.insert("versionDrift".into(), version_drift);
            payload.insert("daemonProcesses".into(), daemon_processes);
            payload.insert("registry".into(), registry);
            payload.insert("topology".into(), topology);
            payload.insert("decisions".into(), decisions);
            payload.insert("stateHygiene".into(), state_hygiene);
            payload.insert("savings".into(), savings);
            payload.insert("conflicts".into(), Value::Array(conflicts));
            payload.insert("scannedAt".into(), conflict_report["scannedAt"].clone());
            payload.insert("projectRoot".into(), conflict_report["projectRoot"].clone());
            println!(
                "{}",
                serde_json::to_string_pretty(&Value::Object(payload))
                    .map_err(|e| TraceError::Parse(e.to_string()))?
            );
        }
        return Ok(0);
    }

    let r = &serve_root;
    let label = if matches!(r["status"].as_str(), Some("ok") | Some("will-register")) {
        "Serve root"
    } else {
        "SERVE ROOT"
    };
    println!(
        "{label}: would index {} (cwd {})",
        short_path(Path::new(r["indexRoot"].as_str().unwrap_or(""))),
        short_path(Path::new(r["cwd"].as_str().unwrap_or("")))
    );
    if let Some(env) = r["envOverride"].as_str() {
        println!("  TRACE_MCP_REPO_ROOT={env}");
    }
    if let Some(main) = r["worktreeMainRoot"].as_str() {
        println!("  git worktree — main repo {}", short_path(Path::new(main)));
    }
    if r["status"].as_str() != Some("ok") {
        println!("  {}", r["detail"].as_str().unwrap_or(""));
    }
    println!();
    println!(
        "Registry: {} entr{}, {} stale, {} overlap(s), {} unregistered nested",
        registry["entries"].as_array().map(|a| a.len()).unwrap_or(0),
        if registry["entries"].as_array().map(|a| a.len()).unwrap_or(0) == 1 {
            "y"
        } else {
            "ies"
        },
        registry["staleCount"],
        registry["overlaps"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0),
        registry["unregisteredNestedRepos"]
            .as_array()
            .map(|a| a.len())
            .unwrap_or(0),
    );
    if state_hygiene["staleCount"].as_i64().unwrap_or(0) > 0 {
        println!(
            "State Hygiene: {} item(s) need cleanup:",
            state_hygiene["staleCount"]
        );
        for root in state_hygiene["prunableConfigSections"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            println!(
                "  [dead config section] {}",
                short_path(Path::new(root.as_str().unwrap_or("")))
            );
        }
        for tmp in state_hygiene["staleTmpFiles"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            println!(
                "  [orphan tmp file] {}",
                short_path(Path::new(tmp.as_str().unwrap_or("")))
            );
        }
    }
    println!("{}", format_savings_report(&savings));
    println!();
    if conflicts.is_empty() {
        println!("trace-mcp doctor");
        println!("  No competing tools or conflicting configurations detected.");
        println!("trace-mcp has exclusive control of code intelligence.");
    } else {
        println!("trace-mcp doctor");
        println!(
            "  Found {} conflict{}:",
            conflicts.len(),
            if conflicts.len() > 1 { "s" } else { "" }
        );
        for conflict in &conflicts {
            let severity = conflict["severity"]
                .as_str()
                .unwrap_or("info")
                .to_uppercase();
            println!(
                "  [{severity}] {}",
                conflict["summary"].as_str().unwrap_or("")
            );
            println!("    {}", conflict["detail"].as_str().unwrap_or(""));
            println!(
                "    Target: {}",
                short_path(Path::new(conflict["target"].as_str().unwrap_or("")))
            );
        }
    }

    if do_fix {
        let reg_fix = registry_fix(paths, &registry, dry_run);
        let state_fix = state_hygiene_fix(paths, &state_hygiene, dry_run);
        let fixes = fix_conflicts(&conflicts, dry_run);
        if dry_run {
            println!("\nDry run — no files were changed.");
        } else {
            println!("\nApplied fixes.");
        }
        if let Some(arr) = reg_fix["removedMissingRoots"].as_array() {
            if !arr.is_empty() {
                println!("  {} stale registry entr(ies)", arr.len());
            }
        }
        if let Some(arr) = state_fix["removedConfigSections"].as_array() {
            if !arr.is_empty() {
                println!("  {} config section(s)", arr.len());
            }
        }
        if let Some(blocked) = reg_fix["blockedOverlapContainers"].as_array() {
            for entry in blocked {
                println!(
                    "  Left overlap container {} ({}) in place — unregistering would drop index coverage for:",
                    entry["name"].as_str().unwrap_or(""),
                    short_path(Path::new(entry["root"].as_str().unwrap_or("")))
                );
                for orphan in entry["orphanedPaths"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                {
                    println!(
                        "    at risk: {}",
                        short_path(Path::new(orphan.as_str().unwrap_or("")))
                    );
                }
            }
        }
        for fix_result in &fixes {
            println!(
                "  [{}] {}",
                fix_result["action"].as_str().unwrap_or(""),
                fix_result["detail"].as_str().unwrap_or("")
            );
        }
    }
    Ok(0)
}
