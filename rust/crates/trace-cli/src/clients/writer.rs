// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `configure_clients` / `remove_clients`: per-client write and removal
//! dispatch, ported from `src/init/mcp-client.ts`.

use std::path::Path;

use serde_json::{json, Map, Value};

use super::entry::{
    amp_entry_matches, build_expected_entry, build_expected_opencode_cst,
    build_expected_opencode_entry, codex_entry_matches, factory_entry_matches,
    hermes_entry_matches, opencode_entry_matches, zed_entry_matches, McpServerEntry,
};
use super::jsonc;
use super::paths::{
    codex_content_has_key, effective_scope, get_config_path, list_orchestrator_connectors,
    orchestrator_connector_matches, run_ao_cli, ClientEnv,
};
use super::toml::{remove_codex_toml_entries, render_codex_toml};
use super::yaml::{remove_hermes_yaml_entries, render_hermes_yaml};
use super::{ClientId, InitStepResult, McpScope, LEGACY_MCP_KEY, MCP_KEY};
use crate::fsutil::{
    atomic_write_json, atomic_write_string, ensure_dir, is_symlink, path_string, read_if_exists,
};

const LEGACY_TOOL_PREFIX: &str = "mcp__trace-mcp__";
const NEW_TOOL_PREFIX: &str = "mcp__trace__";

fn scope_label(scope: McpScope) -> &'static str {
    scope.as_str()
}

fn detail_for(client: ClientId, scope: McpScope) -> String {
    format!("{} ({})", client, scope_label(scope))
}

fn skipped_error(target: impl Into<String>, message: impl Into<String>) -> InitStepResult {
    InitStepResult::new(
        target,
        "skipped",
        Some(format!("Error: {}", message.into())),
    )
}

// ---------------------------------------------------------------------------
// Tool-prefix migration (TRA-650) — runs for Claude-family clients after write
// ---------------------------------------------------------------------------

fn migrate_tool_name_prefix_in_file(path: &Path, dry_run: bool) -> Result<(bool, usize), String> {
    if is_symlink(path) {
        return Err(format!(
            "Refusing to write through symlink at \"{}\".",
            path_string(path)
        ));
    }
    let Ok(Some(raw)) = read_if_exists(path) else {
        return Ok((false, 0));
    };
    let occurrences = raw.matches(LEGACY_TOOL_PREFIX).count();
    if occurrences == 0 {
        return Ok((false, 0));
    }
    if dry_run {
        return Ok((true, occurrences));
    }
    // Preserve existing permissions (fall back to 0600), byte-for-byte
    // replacement (no trailing-newline normalization).
    let mode = std::fs::metadata(path)
        .ok()
        .map(|meta| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                meta.permissions().mode() & 0o777
            }
            #[cfg(not(unix))]
            {
                let _ = meta;
                0o600
            }
        })
        .unwrap_or(0o600);
    let updated = raw.replace(LEGACY_TOOL_PREFIX, NEW_TOOL_PREFIX);
    atomic_write_string(path, &updated, Some(mode), true).map_err(|e| e.to_string())?;
    Ok((true, occurrences))
}

pub fn build_tool_prefix_migration_step(path: &Path, dry_run: bool) -> Option<InitStepResult> {
    match migrate_tool_name_prefix_in_file(path, dry_run) {
        Err(err) => Some(InitStepResult::new(path_string(path), "skipped", Some(err))),
        Ok((false, _)) => None,
        Ok((true, occurrences)) => {
            let plural = if occurrences == 1 { "" } else { "s" };
            let detail = if dry_run {
                format!(
                    "Would rewrite {occurrences} legacy tool-prefix reference{plural} (mcp__trace-mcp__ → mcp__trace__)"
                )
            } else {
                format!(
                    "Rewrote {occurrences} legacy tool-prefix reference{plural} (mcp__trace-mcp__ → mcp__trace__)"
                )
            };
            Some(InitStepResult::new(
                path_string(path),
                "updated",
                Some(detail),
            ))
        }
    }
}

// ---------------------------------------------------------------------------
// Standard JSON writer
// ---------------------------------------------------------------------------

fn write_json_entry(config_path: &Path, entry: &McpServerEntry) -> Result<&'static str, String> {
    if let Some(dir) = config_path.parent() {
        ensure_dir(dir, None).map_err(|e| e.to_string())?;
    }
    let raw = read_if_exists(config_path).map_err(|e| e.to_string())?;
    let mut is_new = true;
    let mut config = Map::new();
    if let Some(raw) = raw.as_deref() {
        match serde_json::from_str::<Value>(raw) {
            Ok(Value::Object(map)) => {
                config = map;
                is_new = false;
            }
            Ok(_) => {
                // Non-object root: overwrite with an object (matches TS clobber).
                is_new = false;
            }
            Err(_) => {
                // Malformed JSON — overwrite; TS reports `created` here.
            }
        }
    }
    let servers = config
        .entry("mcpServers".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !servers.is_object() {
        *servers = Value::Object(Map::new());
    }
    let servers = servers.as_object_mut().expect("object");
    servers.remove(LEGACY_MCP_KEY);
    servers.insert(MCP_KEY.to_string(), entry.to_value());
    atomic_write_json(config_path, &Value::Object(config), None, true)
        .map_err(|e| e.to_string())?;
    Ok(if is_new { "created" } else { "updated" })
}

// ---------------------------------------------------------------------------
// JSONC writers (AMP, Zed, OpenCode)
// ---------------------------------------------------------------------------

fn write_amp_jsonc_entry(
    config_path: &Path,
    entry: &McpServerEntry,
) -> Result<&'static str, String> {
    if let Some(dir) = config_path.parent() {
        ensure_dir(dir, None).map_err(|e| e.to_string())?;
    }
    let existing = read_if_exists(config_path).map_err(|e| e.to_string())?;
    let is_new = existing.is_none();
    let content = existing.unwrap_or_else(|| "{}".to_string());
    // Remove legacy key first if present, then set our entry (CST edits keep
    // comments/formatting around untouched regions).
    let (cleaned, _) =
        jsonc::remove_properties(&content, Some("amp.mcpServers"), &[LEGACY_MCP_KEY])?;
    let updated =
        jsonc::set_property_cst(&cleaned, &["amp.mcpServers", MCP_KEY], entry.to_cst_input())?;
    atomic_write_string(
        config_path,
        &jsonc::with_trailing_newline(&updated),
        None,
        true,
    )
    .map_err(|e| e.to_string())?;
    Ok(if is_new { "created" } else { "updated" })
}

fn write_zed_jsonc_entry(
    config_path: &Path,
    entry: &McpServerEntry,
) -> Result<&'static str, String> {
    if let Some(dir) = config_path.parent() {
        ensure_dir(dir, None).map_err(|e| e.to_string())?;
    }
    let existing = read_if_exists(config_path).map_err(|e| e.to_string())?;
    let is_new = existing.is_none();
    let content = existing.unwrap_or_else(|| "{}".to_string());
    let (cleaned, _) =
        jsonc::remove_properties(&content, Some("context_servers"), &[LEGACY_MCP_KEY])?;
    let mut fields: Vec<(&str, Value)> = vec![
        ("source", json!("custom")),
        ("command", json!(entry.command)),
        ("args", json!(entry.args)),
    ];
    if let Some(cwd) = &entry.cwd {
        fields.push(("cwd", json!(cwd)));
    }
    if let Some(env) = &entry.env {
        fields.push(("env", json!(env)));
    }
    let value = jsonc::ordered_object(fields);
    let updated = jsonc::set_property_cst(&cleaned, &["context_servers", MCP_KEY], value)?;
    atomic_write_string(
        config_path,
        &jsonc::with_trailing_newline(&updated),
        None,
        true,
    )
    .map_err(|e| e.to_string())?;
    Ok(if is_new { "created" } else { "updated" })
}

fn write_opencode_jsonc_entry(config_path: &Path, env: &ClientEnv) -> Result<&'static str, String> {
    if let Some(dir) = config_path.parent() {
        ensure_dir(dir, None).map_err(|e| e.to_string())?;
    }
    let existing = read_if_exists(config_path).map_err(|e| e.to_string())?;
    let is_new = existing.is_none();
    let content = existing.unwrap_or_else(|| "{}".to_string());
    let (cleaned, _) = jsonc::remove_properties(&content, Some("mcp"), &[LEGACY_MCP_KEY])?;
    let updated = jsonc::set_property_cst(
        &cleaned,
        &["mcp", MCP_KEY],
        build_expected_opencode_cst(env),
    )?;
    atomic_write_string(
        config_path,
        &jsonc::with_trailing_newline(&updated),
        None,
        true,
    )
    .map_err(|e| e.to_string())?;
    Ok(if is_new { "created" } else { "updated" })
}

// ---------------------------------------------------------------------------
// Codex TOML / Hermes YAML writers
// ---------------------------------------------------------------------------

fn write_codex_toml_entry(
    config_path: &Path,
    entry: &McpServerEntry,
) -> Result<&'static str, String> {
    if let Some(dir) = config_path.parent() {
        ensure_dir(dir, None).map_err(|e| e.to_string())?;
    }
    let existing = read_if_exists(config_path).map_err(|e| e.to_string())?;
    let is_new = existing.is_none();
    let rendered = render_codex_toml(existing.as_deref(), entry);
    atomic_write_string(config_path, &rendered, None, true).map_err(|e| e.to_string())?;
    Ok(if is_new { "created" } else { "updated" })
}

fn write_hermes_yaml_entry(
    config_path: &Path,
    entry: &McpServerEntry,
) -> Result<&'static str, String> {
    if let Some(dir) = config_path.parent() {
        ensure_dir(dir, None).map_err(|e| e.to_string())?;
    }
    let existing = read_if_exists(config_path).map_err(|e| e.to_string())?;
    let is_new = existing.is_none();
    let rendered = render_hermes_yaml(existing.as_deref(), entry, 180, 120)?;
    atomic_write_string(config_path, &rendered, None, true).map_err(|e| e.to_string())?;
    Ok(if is_new { "created" } else { "updated" })
}

// ---------------------------------------------------------------------------
// Removal helpers
// ---------------------------------------------------------------------------

fn verify_trace_entry(config_path: &Path) -> bool {
    let Ok(Some(raw)) = read_if_exists(config_path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    value
        .get("mcpServers")
        .and_then(|s| s.get(MCP_KEY))
        .is_some_and(|v| !v.is_null() && *v != Value::Bool(false))
}

fn verify_trace_entry_absent(config_path: &Path) -> bool {
    let Ok(Some(raw)) = read_if_exists(config_path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    let Some(servers) = value.get("mcpServers") else {
        return true;
    };
    if !servers.is_object() {
        return true;
    }
    !servers
        .as_object()
        .is_some_and(|obj| obj.contains_key(MCP_KEY) || obj.contains_key(LEGACY_MCP_KEY))
}

fn remove_entry_for_client(
    client: ClientId,
    config_path: &Path,
    dry_run: bool,
) -> Result<&'static str, String> {
    match client {
        ClientId::Codex => {
            let Ok(Some(existing)) = read_if_exists(config_path) else {
                return Ok("already_absent");
            };
            let present = codex_content_has_key(&existing, MCP_KEY)
                || codex_content_has_key(&existing, LEGACY_MCP_KEY);
            if !present {
                return Ok("already_absent");
            }
            if dry_run {
                return Ok("removed");
            }
            let out = remove_codex_toml_entries(&existing);
            if !out.removed {
                return Ok("already_absent");
            }
            atomic_write_string(config_path, &out.content, None, true)
                .map_err(|e| e.to_string())?;
            Ok("removed")
        }
        ClientId::Hermes => {
            let Ok(Some(existing)) = read_if_exists(config_path) else {
                return Ok("already_absent");
            };
            let (updated, removed) = remove_hermes_yaml_entries(&existing)?;
            if !removed {
                return Ok("already_absent");
            }
            if dry_run {
                return Ok("removed");
            }
            atomic_write_string(config_path, &updated, None, true).map_err(|e| e.to_string())?;
            Ok("removed")
        }
        _ => {
            let top_key = match client {
                ClientId::Amp => "amp.mcpServers",
                ClientId::Zed => "context_servers",
                ClientId::Opencode => "mcp",
                _ => "mcpServers",
            };
            let Ok(Some(content)) = read_if_exists(config_path) else {
                return Ok("already_absent");
            };
            let (updated, removed) =
                jsonc::remove_properties(&content, Some(top_key), &[MCP_KEY, LEGACY_MCP_KEY])?;
            if removed.is_empty() {
                return Ok("already_absent");
            }
            if dry_run {
                return Ok("removed");
            }
            atomic_write_string(
                config_path,
                &jsonc::with_trailing_newline(&updated),
                None,
                true,
            )
            .map_err(|e| e.to_string())?;
            Ok("removed")
        }
    }
}

// ---------------------------------------------------------------------------
// Orchestrator add/remove via `ao connector`
// ---------------------------------------------------------------------------

fn configure_orchestrator(env: &ClientEnv, scope: McpScope, dry_run: bool) -> InitStepResult {
    let ao_cli = env.resolve_orchestrator_cli();
    let default_path = env.default_orchestrator_cli_path();
    let config_path = ao_cli.clone().unwrap_or_else(|| default_path.clone());
    let target = path_string(&config_path);
    let Some(ao_cli) = ao_cli else {
        return InitStepResult::new(
            target,
            "skipped",
            Some(
                "Error: Orchestrator CLI (ao) not found — install Orchestrator from https://orchestrator.inc and retry."
                    .to_string(),
            ),
        );
    };
    let launcher = env.launcher_path().to_string_lossy().to_string();
    let args = vec!["serve".to_string()];
    let listing = list_orchestrator_connectors(env, &ao_cli);
    let connectors = listing.map(|l| l.connectors).unwrap_or_default();
    let trace = connectors.iter().find(|c| c.key == MCP_KEY);
    let legacy = connectors.iter().find(|c| c.key == LEGACY_MCP_KEY);
    let trace_matches = trace.is_some_and(|c| orchestrator_connector_matches(c, &launcher, &args));
    if trace_matches && legacy.is_none() {
        return InitStepResult::new(target, "already_configured", Some("orchestrator".into()));
    }
    if dry_run {
        return InitStepResult::new(
            target,
            "skipped",
            Some(format!(
                "Would configure orchestrator ({})",
                scope_label(scope)
            )),
        );
    }
    let run = |args: &[&str]| run_ao_cli(env, &ao_cli, args);
    let outcome = (|| -> Result<&'static str, String> {
        if trace_matches {
            // Trace connector is already correct; only the legacy key lingers.
            run(&["connector", "remove", LEGACY_MCP_KEY])?;
            return Ok("updated");
        }
        if legacy.is_some() {
            run(&["connector", "remove", LEGACY_MCP_KEY])?;
        }
        if trace.is_some() {
            run(&["connector", "remove", MCP_KEY])?;
        }
        let mut add_args = vec!["connector", "add", MCP_KEY, "--", launcher.as_str()];
        add_args.extend(args.iter().map(String::as_str));
        run(&add_args)?;
        Ok(if trace.is_some() || legacy.is_some() {
            "updated"
        } else {
            "created"
        })
    })();
    match outcome {
        Ok(action) => InitStepResult::new(
            target,
            action,
            Some(format!("orchestrator ({})", scope_label(scope))),
        ),
        Err(err) => skipped_error(target, err),
    }
}

fn disconnect_orchestrator(env: &ClientEnv, scope: McpScope, dry_run: bool) -> InitStepResult {
    let ao_cli = env.resolve_orchestrator_cli();
    let default_path = env.default_orchestrator_cli_path();
    let config_path = ao_cli.clone().unwrap_or(default_path);
    let target = path_string(&config_path);
    let Some(ao_cli) = ao_cli else {
        return InitStepResult::new(
            target,
            "already_absent",
            Some(format!("orchestrator ({})", scope_label(scope))),
        );
    };
    let listing = match list_orchestrator_connectors(env, &ao_cli) {
        Ok(listing) => listing,
        Err(err) => return skipped_error(target, err),
    };
    let keys: Vec<&str> = [MCP_KEY, LEGACY_MCP_KEY]
        .into_iter()
        .filter(|key| listing.connectors.iter().any(|c| c.key == *key))
        .collect();
    if keys.is_empty() {
        return InitStepResult::new(
            target,
            "already_absent",
            Some(format!("orchestrator ({})", scope_label(scope))),
        );
    }
    if dry_run {
        return InitStepResult::new(
            target,
            "skipped",
            Some(format!(
                "Would disconnect orchestrator ({})",
                scope_label(scope)
            )),
        );
    }
    for key in keys {
        if let Err(err) = run_ao_cli(env, &ao_cli, &["connector", "remove", key]) {
            return skipped_error(target, err);
        }
    }
    InitStepResult::new(
        target,
        "removed",
        Some(format!("orchestrator ({})", scope_label(scope))),
    )
}

// ---------------------------------------------------------------------------
// Public configure / remove entry points
// ---------------------------------------------------------------------------

/// Configure selected MCP clients (`configureMcpClients` in TS).
/// Returns one `InitStepResult` per client plus any legacy tool-prefix
/// migration steps for Claude-family settings files.
pub fn configure_clients(
    env: &ClientEnv,
    client_names: &[ClientId],
    project_root: &Path,
    scope: McpScope,
    dry_run: bool,
) -> Vec<InitStepResult> {
    let project_root = trace_core::normalize_abs(project_root);
    let mut results: Vec<InitStepResult> = Vec::new();
    let launcher = env.launcher_path().to_string_lossy().to_string();

    for &name in client_names {
        match name {
            ClientId::JetbrainsAi => {
                let has_claude_desktop = client_names.contains(&ClientId::ClaudeDesktop);
                let detail = if has_claude_desktop {
                    "Use \"Import from Claude\" in Settings → Tools → AI Assistant → MCP"
                        .to_string()
                } else {
                    format!(
                        "Add via Settings → Tools → AI Assistant → MCP → Add → Command: {launcher}, Args: serve"
                    )
                };
                results.push(InitStepResult::new(
                    "JetBrains AI Assistant",
                    "skipped",
                    Some(detail),
                ));
                continue;
            }
            ClientId::Warp => {
                let has_claude_code = client_names.contains(&ClientId::ClaudeCode);
                let launcher_json =
                    serde_json::to_string(&launcher).unwrap_or_else(|_| "\"\"".to_string());
                let snippet = format!(
                    "{{\"mcpServers\":{{\"{MCP_KEY}\":{{\"command\":{launcher_json},\"args\":[\"serve\"]}}}}}}"
                );
                let detail = if has_claude_code {
                    format!(
                        "Enable Settings → Agents → MCP servers → \"File-based MCP servers\" to inherit trace from Claude Code, or paste: {snippet}"
                    )
                } else {
                    format!("Open Settings → Agents → MCP servers → + Add → paste: {snippet}")
                };
                results.push(InitStepResult::new("Warp", "skipped", Some(detail)));
                continue;
            }
            ClientId::Orchestrator => {
                results.push(configure_orchestrator(env, scope, dry_run));
                continue;
            }
            ClientId::Amp => {
                let Some(config_path) = get_config_path(env, name, &project_root, scope) else {
                    results.push(InitStepResult::new(
                        name.as_str(),
                        "skipped",
                        Some("Unknown client".into()),
                    ));
                    continue;
                };
                let expected = build_expected_entry(env, name, &project_root, scope);
                if config_path.exists() {
                    let raw = read_if_exists(&config_path)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let matches = jsonc::parse_value(&raw)
                        .map(|value| amp_entry_matches(&value, &expected))
                        .unwrap_or(false);
                    if matches {
                        results.push(InitStepResult::new(
                            path_string(&config_path),
                            "already_configured",
                            Some("amp".into()),
                        ));
                        continue;
                    }
                }
                if dry_run {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(format!("Would configure amp ({})", scope_label(scope))),
                    ));
                    continue;
                }
                match write_amp_jsonc_entry(&config_path, &expected) {
                    Ok(action) => results.push(InitStepResult::new(
                        path_string(&config_path),
                        action,
                        Some(detail_for(name, scope)),
                    )),
                    Err(err) => {
                        results.push(skipped_error(path_string(&config_path), err));
                    }
                }
                continue;
            }
            ClientId::FactoryDroid => {
                let Some(config_path) = get_config_path(env, name, &project_root, scope) else {
                    results.push(InitStepResult::new(
                        name.as_str(),
                        "skipped",
                        Some("Unknown client".into()),
                    ));
                    continue;
                };
                let expected = build_expected_entry(env, name, &project_root, scope);
                if config_path.exists() {
                    let raw = read_if_exists(&config_path)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let matches = serde_json::from_str::<Value>(&raw)
                        .map(|value| factory_entry_matches(&value, &expected))
                        .unwrap_or(false);
                    if matches {
                        results.push(InitStepResult::new(
                            path_string(&config_path),
                            "already_configured",
                            Some("factory-droid".into()),
                        ));
                        continue;
                    }
                }
                if dry_run {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(format!(
                            "Would configure factory-droid ({})",
                            scope_label(scope)
                        )),
                    ));
                    continue;
                }
                match write_json_entry(&config_path, &expected) {
                    Ok(action) => results.push(InitStepResult::new(
                        path_string(&config_path),
                        action,
                        Some(detail_for(name, scope)),
                    )),
                    Err(err) => results.push(skipped_error(path_string(&config_path), err)),
                }
                continue;
            }
            ClientId::Zed => {
                let Some(config_path) = get_config_path(env, name, &project_root, scope) else {
                    results.push(InitStepResult::new(
                        name.as_str(),
                        "skipped",
                        Some("Unknown client".into()),
                    ));
                    continue;
                };
                let expected = build_expected_entry(env, name, &project_root, scope);
                if config_path.exists() {
                    let raw = read_if_exists(&config_path)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let matches = jsonc::parse_value(&raw)
                        .map(|value| zed_entry_matches(&value, &expected))
                        .unwrap_or(false);
                    if matches {
                        results.push(InitStepResult::new(
                            path_string(&config_path),
                            "already_configured",
                            Some("zed".into()),
                        ));
                        continue;
                    }
                }
                if dry_run {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(format!("Would configure zed ({})", scope_label(scope))),
                    ));
                    continue;
                }
                match write_zed_jsonc_entry(&config_path, &expected) {
                    Ok(action) => results.push(InitStepResult::new(
                        path_string(&config_path),
                        action,
                        Some(detail_for(name, scope)),
                    )),
                    Err(err) => results.push(skipped_error(path_string(&config_path), err)),
                }
                continue;
            }
            ClientId::Opencode => {
                let Some(config_path) = get_config_path(env, name, &project_root, scope) else {
                    results.push(InitStepResult::new(
                        name.as_str(),
                        "skipped",
                        Some("Unknown client".into()),
                    ));
                    continue;
                };
                let expected = build_expected_opencode_entry(env);
                if config_path.exists() {
                    let raw = read_if_exists(&config_path)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let matches = jsonc::parse_value(&raw)
                        .map(|value| opencode_entry_matches(&value, &expected))
                        .unwrap_or(false);
                    if matches {
                        results.push(InitStepResult::new(
                            path_string(&config_path),
                            "already_configured",
                            Some("opencode".into()),
                        ));
                        continue;
                    }
                }
                if dry_run {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(format!("Would configure opencode ({})", scope_label(scope))),
                    ));
                    continue;
                }
                match write_opencode_jsonc_entry(&config_path, env) {
                    Ok(action) => results.push(InitStepResult::new(
                        path_string(&config_path),
                        action,
                        Some(detail_for(name, scope)),
                    )),
                    Err(err) => results.push(skipped_error(path_string(&config_path), err)),
                }
                continue;
            }
            ClientId::Hermes => {
                let Some(config_path) = get_config_path(env, name, &project_root, scope) else {
                    results.push(InitStepResult::new(
                        name.as_str(),
                        "skipped",
                        Some("Unknown client".into()),
                    ));
                    continue;
                };
                let expected = build_expected_entry(env, name, &project_root, scope);
                if config_path.exists() {
                    let raw = read_if_exists(&config_path)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let matches = super::yaml::parse_yaml_value(&raw)
                        .map(|value| hermes_entry_matches(&value, &expected))
                        .unwrap_or(false);
                    if matches {
                        results.push(InitStepResult::new(
                            path_string(&config_path),
                            "already_configured",
                            Some("hermes".into()),
                        ));
                        continue;
                    }
                }
                if dry_run {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(format!("Would configure hermes ({})", scope_label(scope))),
                    ));
                    continue;
                }
                match write_hermes_yaml_entry(&config_path, &expected) {
                    Ok(action) => results.push(InitStepResult::new(
                        path_string(&config_path),
                        action,
                        Some(detail_for(name, scope)),
                    )),
                    Err(err) => results.push(skipped_error(path_string(&config_path), err)),
                }
                continue;
            }
            ClientId::Codex => {
                let Some(config_path) = get_config_path(env, name, &project_root, scope) else {
                    results.push(InitStepResult::new(
                        name.as_str(),
                        "skipped",
                        Some("Unknown client".into()),
                    ));
                    continue;
                };
                let expected = build_expected_entry(env, name, &project_root, scope);
                if config_path.exists() {
                    let raw = read_if_exists(&config_path)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    if codex_entry_matches(&raw, &expected) {
                        results.push(InitStepResult::new(
                            path_string(&config_path),
                            "already_configured",
                            Some("codex".into()),
                        ));
                        continue;
                    }
                }
                if dry_run {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(format!("Would configure codex ({})", scope_label(scope))),
                    ));
                    continue;
                }
                match write_codex_toml_entry(&config_path, &expected) {
                    Ok(action) => results.push(InitStepResult::new(
                        path_string(&config_path),
                        action,
                        Some(detail_for(name, scope)),
                    )),
                    Err(err) => results.push(skipped_error(path_string(&config_path), err)),
                }
                continue;
            }
            _ => {}
        }

        // Standard `mcpServers` JSON clients (claude-code, claw-code,
        // claude-desktop, cursor, windsurf, continue, junie, cline, kilocode,
        // antigravity, minimax-code, kimi, factory handled above).
        let Some(config_path) = get_config_path(env, name, &project_root, scope) else {
            results.push(InitStepResult::new(
                name.as_str(),
                "skipped",
                Some("Unknown client".into()),
            ));
            continue;
        };
        if name == ClientId::ClaudeDesktop && !dry_run && env.is_claude_desktop_running() {
            results.push(InitStepResult::new(
                path_string(&config_path),
                "skipped",
                Some(
                    "Error: Claude.app is running — it will overwrite mcpServers. Quit Claude.app completely (Cmd+Q on macOS), then re-run `trace-mcp init`."
                        .to_string(),
                ),
            ));
            continue;
        }
        if dry_run {
            results.push(InitStepResult::new(
                path_string(&config_path),
                "skipped",
                Some(format!(
                    "Would configure {} ({})",
                    name.as_str(),
                    scope_label(scope)
                )),
            ));
            continue;
        }
        let expected = build_expected_entry(env, name, &project_root, scope);
        if config_path.exists() {
            let raw = read_if_exists(&config_path)
                .ok()
                .flatten()
                .unwrap_or_default();
            let matches = serde_json::from_str::<Value>(&raw)
                .map(|value| super::entry::entry_matches(&value, &expected))
                .unwrap_or(false);
            if matches {
                results.push(InitStepResult::new(
                    path_string(&config_path),
                    "already_configured",
                    Some(name.as_str().into()),
                ));
                continue;
            }
        }
        let outcome = write_json_entry(&config_path, &expected);
        match outcome {
            Ok(action) => {
                if name == ClientId::ClaudeDesktop && !verify_trace_entry(&config_path) {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(
                            "Error: Write was overwritten by Claude.app. Quit Claude.app completely (Cmd+Q on macOS), then re-run `trace-mcp init`."
                                .to_string(),
                        ),
                    ));
                } else {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        action,
                        Some(detail_for(name, scope)),
                    ));
                }
            }
            Err(err) => results.push(skipped_error(path_string(&config_path), err)),
        }
    }

    // TRA-650: rewrite legacy tool-name prefixes in Claude-family settings
    // files (global settings.json / project settings.local.json) as part of
    // the same consistency boundary.
    for &name in client_names {
        let Some(config_dir) = name.claude_config_dir() else {
            continue;
        };
        let effective = effective_scope(name, scope);
        let settings_file = if effective == McpScope::Global {
            env.home().join(config_dir).join("settings.json")
        } else {
            project_root.join(config_dir).join("settings.local.json")
        };
        if let Some(step) = build_tool_prefix_migration_step(&settings_file, dry_run) {
            results.push(step);
        }
    }

    results
}

/// Remove trace entries for selected clients (`removeMcpClients` in TS).
pub fn remove_clients(
    env: &ClientEnv,
    client_names: &[ClientId],
    project_root: &Path,
    scope: McpScope,
    dry_run: bool,
) -> Vec<InitStepResult> {
    let project_root = trace_core::normalize_abs(project_root);
    let mut results = Vec::new();
    for &name in client_names {
        match name {
            ClientId::JetbrainsAi | ClientId::Warp => {
                results.push(InitStepResult::new(
                    name.as_str(),
                    "skipped",
                    Some(format!(
                        "Remove the trace entry for {} in its Settings UI (managed outside trace-mcp)",
                        name.as_str()
                    )),
                ));
                continue;
            }
            ClientId::Orchestrator => {
                results.push(disconnect_orchestrator(env, scope, dry_run));
                continue;
            }
            _ => {}
        }
        let Some(config_path) = get_config_path(env, name, &project_root, scope) else {
            results.push(InitStepResult::new(
                name.as_str(),
                "skipped",
                Some("Unknown client".into()),
            ));
            continue;
        };
        if name == ClientId::ClaudeDesktop && !dry_run && env.is_claude_desktop_running() {
            results.push(InitStepResult::new(
                path_string(&config_path),
                "skipped",
                Some(
                    "Error: Claude.app is running — it will overwrite mcpServers. Quit Claude.app completely (Cmd+Q on macOS), then re-run `trace-mcp clients disconnect`."
                        .to_string(),
                ),
            ));
            continue;
        }
        match remove_entry_for_client(name, &config_path, dry_run) {
            Ok(action) => {
                if dry_run && action == "removed" {
                    results.push(InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(format!(
                            "Would disconnect {} ({})",
                            name.as_str(),
                            scope_label(scope)
                        )),
                    ));
                    continue;
                }
                results.push(InitStepResult::new(
                    path_string(&config_path),
                    action,
                    Some(detail_for(name, scope)),
                ));
                if name == ClientId::ClaudeDesktop
                    && !dry_run
                    && action == "removed"
                    && !verify_trace_entry_absent(&config_path)
                {
                    let last = results.len() - 1;
                    results[last] = InitStepResult::new(
                        path_string(&config_path),
                        "skipped",
                        Some(
                            "Error: Removal was overwritten by Claude.app. Quit Claude.app completely (Cmd+Q on macOS), then re-run `trace-mcp clients disconnect`."
                                .to_string(),
                        ),
                    );
                }
            }
            Err(err) => results.push(skipped_error(path_string(&config_path), err)),
        }
    }
    results
}
