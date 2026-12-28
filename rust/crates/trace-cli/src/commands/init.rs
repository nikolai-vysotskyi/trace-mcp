// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace init` — one-time global setup (non-interactive safe).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use trace_core::{normalize_abs, Result, TraceError};

use crate::clients::{cli::pickup_hint, status::pickup_for, ClientId, McpClientPickup};

use super::add::{run_add_indexing, setup_project_for_init};
use super::clients;
use super::config::{load_config, migrate_global_config};
use super::index_cmd::build_index_options;
use super::jsonc;
use super::paths::{
    atomic_write_string, ensure_global_dirs, raw_home_dir, read_to_string_if_exists, short_path,
    Paths,
};
use super::project_root::{discover_child_projects, find_project_root, has_root_markers};
use super::registry::{get_project, list_projects, update_last_indexed};

const CLAUDE_BLOCK: &str = "<!-- trace:start -->\n# trace-mcp\n\nUse trace-mcp tools (`get_outline`, `get_symbol`, `search`) for code intelligence instead of reading whole files.\n<!-- trace:end -->\n";
const AGENTS_BLOCK: &str = "<!-- trace:start -->\n# trace-mcp\n\nUse trace-mcp tools (`get_outline`, `get_symbol`, `search`) for code intelligence instead of reading whole files.\n<!-- trace:end -->\n";

fn has_trace_block(text: &str) -> bool {
    text.contains("<!-- trace:start -->") || text.contains("<!-- trace-mcp:start -->")
}

fn upsert_md_block(path: &Path, label: &str, block: &str, dry_run: bool) -> Value {
    let target = path.to_string_lossy().into_owned();
    let existing = fs::read_to_string(path).ok();
    if existing.as_ref().is_some_and(|t| has_trace_block(t)) {
        return json!({
            "target": target,
            "action": "already_configured",
            "detail": format!("{label} trace block"),
        });
    }
    if dry_run {
        return json!({
            "target": target,
            "action": "skipped",
            "detail": format!("Would add trace-mcp block to {label}"),
        });
    }
    let mut body = existing.unwrap_or_default();
    if !body.is_empty() && !body.ends_with('\n') {
        body.push('\n');
    }
    if !body.is_empty() {
        body.push('\n');
    }
    body.push_str(block);
    let action = if path.exists() { "updated" } else { "created" };
    match atomic_write_string(path, &body, None) {
        Ok(()) => json!({
            "target": target,
            "action": action,
            "detail": format!("{label} trace block"),
        }),
        Err(err) => json!({
            "target": target,
            "action": "skipped",
            "detail": format!("Error: {err}"),
        }),
    }
}

fn apply_agent_behavior(paths: &Paths, target: &str, dry_run: bool) -> Value {
    let config_path = &paths.global_config_path;
    let target_str = config_path.to_string_lossy().into_owned();
    if dry_run {
        return json!({
            "target": target_str,
            "action": "skipped",
            "detail": format!("Would set tools.agent_behavior = \"{target}\""),
        });
    }
    let _guard = super::lock::acquire_named_lock(paths, "global-config", "agent-behavior", 3000);
    let text = read_to_string_if_exists(config_path)
        .unwrap_or_else(|| super::paths::DEFAULT_CONFIG_JSONC.to_string());
    let current = jsonc::parse_value(&text)
        .ok()
        .and_then(|v| {
            v.get("tools")
                .and_then(|t| t.get("agent_behavior"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "off".to_string());
    if current == target {
        return json!({
            "target": target_str,
            "action": "already_configured",
            "detail": format!("tools.agent_behavior = \"{target}\""),
        });
    }
    match jsonc::set_nested_prop(
        &text,
        "tools",
        "agent_behavior",
        &Value::String(target.to_string()),
    )
    .and_then(|updated| {
        atomic_write_string(config_path, &updated, Some(0o600)).map_err(|e| e.to_string())
    }) {
        Ok(()) => json!({
            "target": target_str,
            "action": "updated",
            "detail": format!("tools.agent_behavior: \"{current}\" → \"{target}\""),
        }),
        Err(err) => json!({
            "target": target_str,
            "action": "skipped",
            "detail": format!("Failed to set agent_behavior: {err}"),
        }),
    }
}

fn register_and_index_project(
    paths: &Paths,
    project_root: &Path,
    force: bool,
    dry_run: bool,
) -> Value {
    if dry_run {
        return json!({
            "target": project_root.to_string_lossy(),
            "action": "skipped",
            "detail": "Would register and index project",
        });
    }
    let existed = get_project(paths, project_root).is_some();
    match setup_project_for_init(paths, project_root, force) {
        Ok((entry, _)) => {
            let index = run_add_indexing(paths, project_root);
            let detail = match index {
                Some(index) => format!(
                    "Registered and indexed: {} — {} files in {}ms ({} skipped, {} errors)",
                    entry.name,
                    index["indexed"],
                    index["durationMs"],
                    index["skipped"],
                    index["errors"]
                ),
                None => format!("Registered project: {} (indexing failed)", entry.name),
            };
            json!({
                "target": project_root.to_string_lossy(),
                "action": if existed { "updated" } else { "created" },
                "detail": detail,
            })
        }
        Err(err) => json!({
            "target": project_root.to_string_lossy(),
            "action": "skipped",
            "detail": format!("Failed to register project: {err}"),
        }),
    }
}

fn run_index_step(paths: &Paths, cwd: &Path, force: bool, dry_run: bool) -> Value {
    let resolved = normalize_abs(cwd);
    let mut project_root: Option<PathBuf> = None;
    if has_root_markers(&resolved) {
        project_root = Some(resolved.clone());
    } else if let Ok(parent) = find_project_root(paths, &resolved) {
        if get_project(paths, &parent).is_some() {
            project_root = Some(parent);
        }
    }
    let Some(root) = project_root else {
        let children = discover_child_projects(&resolved);
        if children.is_empty() {
            return json!({
                "target": resolved.to_string_lossy(),
                "action": "skipped",
                "detail": "Could not detect project root or child projects",
            });
        }
        if dry_run {
            return json!({
                "target": resolved.to_string_lossy(),
                "action": "skipped",
                "detail": format!(
                    "Would register multi-root with {} children: {}",
                    children.len(),
                    children
                        .iter()
                        .map(|c| c
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            });
        }
        return json!({
            "target": resolved.to_string_lossy(),
            "action": "skipped",
            "detail": "Run `trace-mcp add` to register a multi-root project",
        });
    };
    register_and_index_project(paths, &root, force, dry_run)
}

fn upgrade_existing_projects(paths: &Paths, dry_run: bool, steps: &mut Vec<Value>) {
    for project in list_projects(paths) {
        if !Path::new(&project.root).exists() {
            steps.push(json!({
                "target": project.root,
                "action": "skipped",
                "detail": "Directory not found (stale)",
            }));
            continue;
        }
        // A stale registry row on a temp/system/state root must never be
        // cold-indexed by init's upgrade pass; the daemon evicts it on boot.
        if let Some(reason) = super::project_root::dangerous_root_reason(&project.root) {
            steps.push(json!({
                "target": project.root,
                "action": "skipped",
                "detail": format!("Refusing to upgrade dangerous project root: {reason}"),
            }));
            continue;
        }
        if dry_run {
            steps.push(json!({
                "target": project.root,
                "action": "skipped",
                "detail": "Would run migrations + reindex",
            }));
            continue;
        }
        let root = PathBuf::from(&project.root);
        let Ok(config) = load_config(paths, Some(&root)) else {
            steps.push(json!({
                "target": project.root,
                "action": "skipped",
                "detail": "Config load failed",
            }));
            continue;
        };
        let db_path = paths.db_path_for(&root);
        let options = build_index_options(&root, &db_path, true, &config);
        match trace_index::index_repository(&options) {
            Ok(report) => {
                update_last_indexed(paths, &root);
                steps.push(json!({
                    "target": project.root,
                    "action": "updated",
                    "detail": format!(
                        "Upgraded: {} files, {} skipped, {} errors",
                        report.files_indexed, report.files_skipped, report.files_failed
                    ),
                }));
            }
            Err(err) => steps.push(json!({
                "target": project.root,
                "action": "skipped",
                "detail": format!("Upgrade failed: {err}"),
            })),
        }
    }
}

fn launcher_install_step(paths: &Paths, dry_run: bool) -> Value {
    use crate::clients::ClientEnv;
    use crate::launcher::{self, Engine, SetupLauncherOpts};
    use crate::launcher_route::{discover_node, discover_ts_cli, resolve_launcher_home};

    let target = paths.launcher_bin_path.to_string_lossy().to_string();
    if dry_run {
        return json!({
            "target": target,
            "action": "skipped",
            "detail": "Would install the stable launcher (native trace-mcp-launcher when available)",
        });
    }
    let env = ClientEnv::from_process();
    let exe = std::env::current_exe().ok();
    let home = resolve_launcher_home(&env, exe.as_deref());
    let env = env.with_var("TRACE_MCP_HOME", home.to_string_lossy().into_owned());
    let node = discover_node(&env);
    let cli = discover_ts_cli(&env, &home, node.as_deref());
    let (Some(node), Some(cli)) = (node, cli) else {
        return json!({
            "target": target,
            "action": "skipped",
            "detail": "Launcher setup skipped: Node.js and the TypeScript CLI are needed for the TS fallback",
        });
    };
    let existing = launcher::read_launcher_config(&env);
    let native_available = launcher::find_native_launcher_binary(&env).is_some();
    let rust_cli = existing
        .rust_cli
        .as_deref()
        .map(PathBuf::from)
        .or_else(|| exe.filter(|p| launcher::is_usable_binary(p)));
    // Preserve a persisted engine choice (`ts` opt-out stays `ts`). A fresh
    // install with the native launcher and a usable Rust binary defaults to
    // `rust`, mirroring the npm postinstall selection (`auto` is accepted as
    // a compatibility alias but not written).
    let engine = existing.persisted_engine().or_else(|| {
        (native_available && rust_cli.as_ref().is_some_and(|p| p.is_file())).then_some(Engine::Rust)
    });
    let active = engine.is_some();
    let rust_version = existing
        .rust_version
        .clone()
        .or_else(|| active.then(|| env!("CARGO_PKG_VERSION").to_string()));
    let opts = SetupLauncherOpts {
        cli_path: cli,
        node_path: node,
        pkg_version: env!("CARGO_PKG_VERSION").to_string(),
        dry_run: false,
        force: false,
        engine,
        rust_cli: active.then_some(rust_cli).flatten(),
        rust_version: active.then_some(rust_version).flatten(),
        launcher_version: None,
    };
    match launcher::setup_launcher(&env, &opts) {
        Ok(steps) => steps
            .into_iter()
            .next()
            .and_then(|step| serde_json::to_value(step).ok())
            .unwrap_or_else(|| {
                json!({
                    "target": target,
                    "action": "skipped",
                    "detail": "Launcher setup produced no steps",
                })
            }),
        Err(err) => json!({
            "target": target,
            "action": "skipped",
            "detail": format!("Launcher setup skipped: {err}"),
        }),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    paths: &Paths,
    skip_hooks: bool,
    skip_mcp_client: bool,
    skip_claude_md: bool,
    skip_app: bool,
    skip_upgrade: bool,
    mcp_client: Option<String>,
    scope: &str,
    force: bool,
    dry_run: bool,
    json_output: bool,
    do_index: bool,
    mirror: bool,
) -> Result<i32> {
    if scope != "project" && scope != "global" {
        eprintln!("Invalid --scope \"{scope}\" — must be \"project\" or \"global\".");
        return Ok(1);
    }
    let project_root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut steps: Vec<Value> = Vec::new();

    if !dry_run {
        ensure_global_dirs(paths)?;
        if let Ok(migration) = migrate_global_config(paths) {
            if migration.changed {
                steps.push(json!({
                    "target": "~/.trace/.config.json",
                    "action": "updated",
                    "detail": format!("Config migrated — added: {}", migration.added.join(", ")),
                }));
            }
        }
    }

    // 0. Stable launcher — native when shipped, shell shim otherwise.
    steps.push(launcher_install_step(paths, dry_run));

    // 1. MCP clients
    let selected_clients: Vec<String> = if skip_mcp_client {
        Vec::new()
    } else {
        match mcp_client {
            Some(client) => vec![client],
            None => vec!["claude-code".to_string()],
        }
    };
    if !selected_clients.is_empty() {
        steps.extend(clients::configure_for_init(
            paths,
            &selected_clients,
            &project_root,
            scope,
            dry_run,
        ));
    }

    // 2. Hooks / mirror (hook installers are not ported in this slice).
    if !skip_hooks {
        steps.push(json!({
            "target": paths.home.join("status").to_string_lossy(),
            "action": "skipped",
            "detail": "Guard hook installation is not ported yet",
        }));
    }
    if mirror {
        steps.push(json!({
            "target": paths.home.to_string_lossy(),
            "action": "skipped",
            "detail": "Mirror hook installation is not ported yet",
        }));
    }

    // 3. Global CLAUDE.md (always global during init, matching TS).
    if !skip_claude_md {
        steps.push(upsert_md_block(
            &raw_home_dir().join(".claude").join("CLAUDE.md"),
            "CLAUDE.md",
            CLAUDE_BLOCK,
            dry_run,
        ));
    }

    // 3b. Project AGENTS.md for clients that read it from the project root.
    let agents_clients = ["hermes", "amp", "warp", "factory-droid", "opencode"];
    if selected_clients
        .iter()
        .any(|c| agents_clients.contains(&c.as_str()))
    {
        steps.push(upsert_md_block(
            &project_root.join("AGENTS.md"),
            "AGENTS.md",
            AGENTS_BLOCK,
            dry_run,
        ));
    }

    // 4. agent_behavior config value (strict for Max tier, off otherwise).
    let claude_family = selected_clients
        .iter()
        .any(|c| matches!(c.as_str(), "claude-code" | "claw-code" | "claude-desktop"));
    let agent_behavior = if claude_family && !skip_hooks {
        "strict"
    } else {
        "off"
    };
    steps.push(apply_agent_behavior(paths, agent_behavior, dry_run));

    // 5. Menu bar app (packaging).
    if !skip_app && (cfg!(target_os = "macos") || cfg!(target_os = "windows")) {
        steps.push(json!({
            "target": paths.home.to_string_lossy(),
            "action": "skipped",
            "detail": "Menu bar app installation is not ported yet (WP-K)",
        }));
    }

    // 6. Optional project registration + indexing.
    if do_index {
        steps.push(run_index_step(paths, &project_root, force, dry_run));
    }

    // 7. Upgrade existing registered projects (automatic in non-interactive mode).
    if !skip_upgrade {
        upgrade_existing_projects(paths, dry_run, &mut steps);
    }

    // 8. Version stamp (pure side-effect; TS emits no step row for it).
    if !dry_run {
        let _ = atomic_write_string(
            &paths.last_init_version_path,
            env!("CARGO_PKG_VERSION"),
            Some(0o600),
        );
    }

    let client_actions: Vec<_> = selected_clients
        .iter()
        .filter_map(|name| {
            let id = name.parse::<ClientId>().ok()?;
            let pickup = pickup_for(id)?;
            let prefix = format!("{name} (");
            let wrote = steps.iter().any(|step| {
                matches!(step["action"].as_str(), Some("created" | "updated"))
                    && step["detail"]
                        .as_str()
                        .is_some_and(|detail| detail.starts_with(&prefix))
            });
            (!dry_run && wrote && pickup != McpClientPickup::HotReload).then_some((name, pickup))
        })
        .collect();

    if json_output {
        let client_actions: Vec<_> = client_actions
            .iter()
            .map(|(client, pickup)| json!({ "client": client, "pickup": pickup }))
            .collect();
        let payload = json!({ "steps": steps, "clientActions": client_actions });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?
        );
        return Ok(0);
    }

    let header = if dry_run {
        "trace-mcp init (dry run)"
    } else {
        "trace-mcp init"
    };
    println!("{header}");
    for step in &steps {
        println!(
            "  {}  {}",
            short_path(Path::new(step["target"].as_str().unwrap_or(""))),
            step["detail"].as_str().unwrap_or("")
        );
    }
    if !dry_run {
        for (client, pickup) in client_actions {
            println!("  {}", pickup_hint(client, pickup, false));
        }
        println!(
            "\n  Next: run `trace-mcp add` in a project directory to register it for indexing,\n  then ask your agent to call `get_project_map` to confirm it works.\n  If anything looks off, run `trace-mcp doctor`."
        );
    }
    Ok(0)
}
