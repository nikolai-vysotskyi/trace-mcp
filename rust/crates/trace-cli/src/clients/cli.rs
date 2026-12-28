// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! CLI rendering/adapters for `trace clients ...`.
//!
//! WP-H provides the clap surface in `main.rs` and routes `clients` through
//! `commands::clients::run_*`; those functions delegate here so the WP-K
//! client-config engine (writers/detection/status/pickup metadata) is the one
//! actual implementation. Output shapes, pickup hints and exit codes mirror
//! the TypeScript `src/cli/clients.ts` contract.

use std::path::PathBuf;

use serde_json::{json, Value};
use trace_core::{Result, TraceError};

use super::status::pickup_for;
use super::{
    configure_clients, get_client_statuses, get_project_prompts_status, remove_clients,
    ClientConfigStatus, ClientEnv, ClientId, InitStepResult, McpClientPickup, McpClientStatus,
    McpScope,
};

fn parse_scope(raw: &str) -> McpScope {
    if raw == "project" {
        McpScope::Project
    } else {
        McpScope::Global
    }
}

fn normalize_requested(names: &[String]) -> Vec<String> {
    names
        .iter()
        .flat_map(|raw| raw.split(','))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// `clients status` — JSON/human report; returns process exit code (always 0).
pub fn run_status(
    env: &ClientEnv,
    scope_raw: &str,
    project_root: PathBuf,
    client_names: &[String],
    json_output: bool,
) -> Result<i32> {
    let scope = parse_scope(scope_raw);
    let requested = normalize_requested(client_names);
    let requested = if requested.is_empty() {
        None
    } else {
        Some(requested)
    };
    let statuses_json: Vec<Value>;
    let statuses: Vec<McpClientStatus>;
    if let Some(names) = requested {
        let mut values = Vec::new();
        let mut typed = Vec::new();
        for raw in &names {
            match raw.parse::<ClientId>() {
                Ok(id) => {
                    let rows = get_client_statuses(env, &project_root, scope, Some(&[id]));
                    for row in rows {
                        values.push(
                            serde_json::to_value(&row)
                                .map_err(|e| TraceError::Parse(e.to_string()))?,
                        );
                        typed.push(row);
                    }
                }
                Err(_) => {
                    // Unknown client name: TS grades no config path as
                    // `unmanageable` with `hook: na`, `pickup: null`.
                    values.push(json!({
                        "client": raw,
                        "configPath": null,
                        "status": "unmanageable",
                        "hook": "na",
                        "pickup": null,
                        "level": null,
                        "configExists": false
                    }));
                }
            }
        }
        statuses_json = values;
        statuses = typed;
    } else {
        let rows = get_client_statuses(env, &project_root, scope, None);
        statuses_json = rows
            .iter()
            .map(serde_json::to_value)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| TraceError::Parse(e.to_string()))?;
        statuses = rows;
    }
    if json_output {
        let payload = json!({
            "scope": scope.as_str(),
            "projectRoot": project_root.to_string_lossy(),
            "statuses": statuses_json,
        });
        let rendered =
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?;
        println!("{rendered}");
    } else {
        print_status_report(scope, &statuses, &statuses_json);
    }
    Ok(0)
}

/// `clients update` — repair entries; returns 1 when a step carries `Error:`.
pub fn run_update(
    env: &ClientEnv,
    scope_raw: &str,
    project_root: PathBuf,
    requested_clients: Vec<String>,
    dry_run: bool,
    json_output: bool,
) -> Result<i32> {
    let scope = parse_scope(scope_raw);
    let requested = normalize_requested(&requested_clients);
    let (targets_raw, targets): (Vec<String>, Vec<ClientId>) = if !requested.is_empty() {
        let raw = requested;
        let known = raw
            .iter()
            .filter_map(|name| name.parse::<ClientId>().ok())
            .collect::<Vec<_>>();
        (raw, known)
    } else {
        let stale: Vec<ClientId> = get_client_statuses(env, &project_root, scope, None)
            .into_iter()
            .filter(|s| s.status == ClientConfigStatus::Stale)
            .map(|s| s.client)
            .collect();
        let raw = stale.iter().map(|c| c.as_str().to_string()).collect();
        (raw, stale)
    };
    let mut steps = if targets.is_empty() {
        Vec::new()
    } else {
        configure_clients(env, &targets, &project_root, scope, dry_run)
    };
    for name in &targets_raw {
        if name.parse::<ClientId>().is_err() {
            steps.push(InitStepResult::new(
                name.clone(),
                "skipped",
                Some("Unknown client".into()),
            ));
        }
    }
    if json_output {
        let payload = json!({
            "scope": scope.as_str(),
            "projectRoot": project_root.to_string_lossy(),
            "clients": targets_raw,
            "steps": steps,
        });
        let rendered =
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?;
        println!("{rendered}");
    } else {
        print_update_report(&targets_raw, &steps);
    }
    Ok(if steps.iter().any(|s| s.is_error()) {
        1
    } else {
        0
    })
}

/// `clients disconnect` — remove entries; returns 1 when a step carries `Error:`.
pub fn run_disconnect(
    env: &ClientEnv,
    scope_raw: &str,
    project_root: PathBuf,
    requested_clients: Vec<String>,
    dry_run: bool,
    json_output: bool,
) -> Result<i32> {
    let scope = parse_scope(scope_raw);
    let requested = normalize_requested(&requested_clients);
    let (targets_raw, targets): (Vec<String>, Vec<ClientId>) = if !requested.is_empty() {
        let raw = requested;
        let known = raw
            .iter()
            .filter_map(|name| name.parse::<ClientId>().ok())
            .collect::<Vec<_>>();
        (raw, known)
    } else {
        let configured: Vec<ClientId> = get_client_statuses(env, &project_root, scope, None)
            .into_iter()
            .filter(|s| {
                matches!(
                    s.status,
                    ClientConfigStatus::UpToDate | ClientConfigStatus::Stale
                )
            })
            .map(|s| s.client)
            .collect();
        let raw = configured.iter().map(|c| c.as_str().to_string()).collect();
        (raw, configured)
    };
    let mut steps = if targets.is_empty() {
        Vec::new()
    } else {
        remove_clients(env, &targets, &project_root, scope, dry_run)
    };
    for name in &targets_raw {
        if name.parse::<ClientId>().is_err() {
            steps.push(InitStepResult::new(
                name.clone(),
                "skipped",
                Some("Unknown client".into()),
            ));
        }
    }
    if json_output {
        let payload = json!({
            "scope": scope.as_str(),
            "projectRoot": project_root.to_string_lossy(),
            "clients": targets_raw,
            "steps": steps,
        });
        let rendered =
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?;
        println!("{rendered}");
    } else {
        print_disconnect_report(&targets_raw, &steps);
    }
    Ok(if steps.iter().any(|s| s.is_error()) {
        1
    } else {
        0
    })
}

/// `clients prompts` — read-only project prompt/hook status.
pub fn run_prompts(env: &ClientEnv, project_root: PathBuf, json_output: bool) -> Result<i32> {
    let status = get_project_prompts_status(env, &project_root);
    if json_output {
        let rendered =
            serde_json::to_string_pretty(&status).map_err(|e| TraceError::Parse(e.to_string()))?;
        println!("{rendered}");
    } else {
        println!("Project prompts ({})\n", status.project_root);
        let block = |exists: bool, has_block: bool| {
            if !exists {
                "[absent]"
            } else if has_block {
                "[ok]    "
            } else {
                "[plain] "
            }
        };
        println!(
            "  CLAUDE.md  {}  trace block",
            block(status.claude_md_exists, status.claude_md_has_trace_block)
        );
        println!(
            "  AGENTS.md  {}  trace block",
            block(status.agents_md_exists, status.agents_md_has_trace_block)
        );
        println!(
            "  hook       {}  {}",
            if status.project_hook == "active" {
                "[ok]    "
            } else {
                "[missing]"
            },
            status
                .project_hook_path
                .as_deref()
                .unwrap_or("no settings.local.json")
        );
        println!(
            "  tweakcc    {}  system prompts",
            if status.tweakcc_prompts {
                "[ok]    "
            } else {
                "[absent]"
            }
        );
    }
    Ok(0)
}

// ---------------------------------------------------------------------------
// Human report helpers (mirrors our WP-K CLI output / src/cli/clients.ts)
// ---------------------------------------------------------------------------

fn status_tag(status: ClientConfigStatus) -> &'static str {
    match status {
        ClientConfigStatus::UpToDate => "[ok]      ",
        ClientConfigStatus::Missing => "[install] ",
        ClientConfigStatus::Stale => "[update]  ",
        ClientConfigStatus::Unmanageable => "[manual]  ",
        ClientConfigStatus::Unknown => "[present] ",
    }
}

fn print_status_report(scope: McpScope, _statuses: &[McpClientStatus], raw_rows: &[Value]) {
    println!("MCP client configurations (scope: {})\n", scope.as_str());
    for row in raw_rows {
        let name = row
            .get("client")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let status = row
            .get("status")
            .and_then(Value::as_str)
            .map(|s| match s {
                "up_to_date" => ClientConfigStatus::UpToDate,
                "missing" => ClientConfigStatus::Missing,
                "stale" => ClientConfigStatus::Stale,
                "unmanageable" => ClientConfigStatus::Unmanageable,
                _ => ClientConfigStatus::Unknown,
            })
            .unwrap_or(ClientConfigStatus::Unknown);
        let path = row.get("configPath").and_then(Value::as_str).unwrap_or("—");
        let reason = row
            .get("staleReason")
            .and_then(Value::as_str)
            .map(|r| format!("  (drift: {r})"))
            .unwrap_or_default();
        let level = row
            .get("level")
            .and_then(Value::as_str)
            .map(|l| format!("  level: {l}"))
            .unwrap_or_default();
        let hook = row
            .get("hook")
            .and_then(Value::as_str)
            .filter(|h| *h != "na")
            .map(|h| format!("  hook: {h}"))
            .unwrap_or_default();
        println!(
            "  {}  {}  {path}{level}{hook}{reason}",
            name,
            status_tag(status)
        );
    }
}

fn display_label(name: &str) -> String {
    name.parse::<ClientId>()
        .map(|id| id.display_name().to_string())
        .unwrap_or_else(|_| name.to_string())
}

fn print_update_report(targets: &[String], steps: &[InitStepResult]) {
    if targets.is_empty() {
        println!("Every MCP client config already matches what trace-mcp writes.");
        return;
    }
    for step in steps {
        let detail = step
            .detail
            .as_ref()
            .map(|d| format!("  ({d})"))
            .unwrap_or_default();
        println!("  {:<18}  {}{detail}", step.action, step.target);
    }
    for name in targets {
        let Ok(id) = name.parse::<ClientId>() else {
            continue;
        };
        let Some(pickup) = pickup_for(id) else {
            continue;
        };
        if pickup == McpClientPickup::HotReload {
            continue;
        }
        let wrote = steps.iter().any(|s| {
            (s.action == "created" || s.action == "updated")
                && s.detail
                    .as_deref()
                    .is_some_and(|d| d.starts_with(&format!("{name} (")))
        });
        if wrote {
            println!("  → {}", pickup_hint(name, pickup, false));
        }
    }
}

fn print_disconnect_report(targets: &[String], steps: &[InitStepResult]) {
    if targets.is_empty() {
        println!("No client config holds a trace-mcp entry.");
        return;
    }
    for step in steps {
        let detail = step
            .detail
            .as_ref()
            .map(|d| format!("  ({d})"))
            .unwrap_or_default();
        println!("  {:<18}  {}{detail}", step.action, step.target);
    }
    for name in targets {
        let Ok(id) = name.parse::<ClientId>() else {
            continue;
        };
        let Some(pickup) = pickup_for(id) else {
            continue;
        };
        if pickup == McpClientPickup::HotReload {
            continue;
        }
        let removed = steps.iter().any(|s| {
            s.action == "removed"
                && s.detail
                    .as_deref()
                    .is_some_and(|d| d.starts_with(&format!("{name} (")))
        });
        if removed {
            println!("  → {}", pickup_hint(name, pickup, true));
        }
    }
}

pub(crate) fn pickup_hint(name: &str, pickup: McpClientPickup, disconnect: bool) -> String {
    let label = display_label(name);
    match (pickup, disconnect) {
        (McpClientPickup::RestartApp, false) => format!("Restart {label} to apply the update."),
        (McpClientPickup::RestartSession, false) => {
            format!("Restart the {label} session to apply the update.")
        }
        (McpClientPickup::ReloadWindow, false) => {
            format!("Reload the {label} window to apply the update.")
        }
        (McpClientPickup::RestartApp, true) => format!("Restart {label} to unload the server."),
        (McpClientPickup::RestartSession, true) => {
            format!("Restart the {label} session to unload the server.")
        }
        (McpClientPickup::ReloadWindow, true) => {
            format!("Reload the {label} window to unload the server.")
        }
        (McpClientPickup::HotReload, _) => String::new(),
    }
}
