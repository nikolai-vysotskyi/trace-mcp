// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Per-client status grading (`clients status`) and project prompt status
//! (`clients prompts`), ported from `getMcpClientStatuses()` /
//! `getProjectPromptsStatus()` in `src/init/mcp-client.ts`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::entry::{
    amp_entry_matches, build_expected_entry, build_expected_opencode_entry, codex_entry_matches,
    factory_entry_matches, hermes_entry_matches, opencode_entry_matches, parse_codex_toml_section,
    pinpoint_codex_entry_drift, pinpoint_entry_drift, pinpoint_opencode_entry_drift,
    pinpoint_zed_entry_drift, zed_entry_matches,
};
use super::jsonc;
use super::paths::{
    codex_content_has_key, effective_scope, get_config_path, list_orchestrator_connectors,
    orchestrator_connector_matches, pinpoint_orchestrator_connector_drift, ClientEnv,
};
use super::yaml::parse_yaml_value;
use super::{ClientId, McpScope, ALL_CLIENTS, LEGACY_MCP_KEY, MCP_KEY};
use crate::fsutil::{path_string, read_if_exists};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientConfigStatus {
    Missing,
    UpToDate,
    Stale,
    Unmanageable,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum McpClientPickup {
    HotReload,
    ReloadWindow,
    RestartSession,
    RestartApp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnforcementLevel {
    Base,
    Standard,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClientHookState {
    Active,
    Missing,
    Na,
}

/// One row of `clients status --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpClientStatus {
    pub client: ClientId,
    pub config_path: Option<String>,
    pub status: ClientConfigStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
    pub hook: ClientHookState,
    pub pickup: Option<McpClientPickup>,
    pub level: Option<EnforcementLevel>,
    pub config_exists: bool,
}

/// Pickup code (`MCP_CLIENT_PICKUP` in TS). `None` for manual-only clients.
pub fn pickup_for(client: ClientId) -> Option<McpClientPickup> {
    use McpClientPickup::*;
    match client {
        ClientId::ClaudeCode => Some(RestartSession),
        ClientId::ClawCode => Some(RestartSession),
        ClientId::ClaudeDesktop => Some(RestartApp),
        ClientId::Cursor => Some(RestartApp),
        ClientId::Windsurf => Some(ReloadWindow),
        ClientId::Continue => Some(ReloadWindow),
        ClientId::Junie => Some(RestartApp),
        ClientId::JetbrainsAi => None,
        ClientId::Codex => Some(RestartSession),
        ClientId::Hermes => Some(RestartSession),
        ClientId::Amp => Some(RestartSession),
        ClientId::Warp => None,
        ClientId::FactoryDroid => Some(RestartSession),
        ClientId::Cline => Some(HotReload),
        ClientId::Kilocode => Some(ReloadWindow),
        ClientId::Antigravity => Some(ReloadWindow),
        ClientId::Zed => Some(RestartApp),
        ClientId::MinimaxCode => Some(RestartApp),
        ClientId::Kimi => Some(RestartSession),
        ClientId::Opencode => Some(RestartSession),
        ClientId::Orchestrator => Some(RestartSession),
    }
}

// ---------------------------------------------------------------------------
// Hook / enforcement-level detection
// ---------------------------------------------------------------------------

/// True when `settings` JSON has a `hooks.PreToolUse` entry whose inner
/// command mentions `trace-mcp-guard`.
pub fn settings_json_has_guard_hook(raw: &str) -> bool {
    let Ok(value) = jsonc::parse_value(raw) else {
        return false;
    };
    value
        .get("hooks")
        .and_then(|h| h.get("PreToolUse"))
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries.iter().any(|entry| {
                entry
                    .get("hooks")
                    .and_then(Value::as_array)
                    .is_some_and(|inner| {
                        inner.iter().any(|hook| {
                            hook.get("command")
                                .and_then(Value::as_str)
                                .is_some_and(|command| command.contains("trace-mcp-guard"))
                        })
                    })
            })
        })
}

/// `isGuardHookInstalled(configDir)` against the global settings.json.
pub fn is_guard_hook_installed(env: &ClientEnv, config_dir: &str) -> bool {
    let path = env.home().join(config_dir).join("settings.json");
    match read_if_exists(&path) {
        Ok(Some(raw)) => {
            // Global settings uses strict JSON in TS (`readSettings` -> JSON.parse).
            // Using the JSONC parser is a strict superset and never turns a valid
            // JSON file into a false result.
            settings_json_has_guard_hook(&raw)
        }
        _ => false,
    }
}

/// Filenames `tweakcc` system-prompts installation writes (from tweakcc.ts).
pub const TWEAKCC_PROMPT_FILES: [&str; 8] = [
    "tool-description-readfile.md",
    "tool-description-grep.md",
    "tool-description-glob.md",
    "tool-description-bash.md",
    "system-prompt-tool-usage-direct-search.md",
    "system-prompt-tool-usage-delegate-exploration.md",
    "system-prompt-tool-usage-subagent-guidance.md",
    "system-prompt-doing-tasks-read-first.md",
];

fn tweakcc_config_dir(env: &ClientEnv) -> Option<std::path::PathBuf> {
    if let Some(env_dir) = env
        .var("TWEAKCC_CONFIG_DIR")
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Some(std::path::PathBuf::from(env_dir));
    }
    let mut candidates = vec![
        env.home().join(".tweakcc"),
        env.home().join(".claude").join("tweakcc"),
    ];
    if let Some(xdg) = env.var("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        candidates.push(std::path::Path::new(xdg).join("tweakcc"));
    }
    candidates.into_iter().find(|dir| dir.exists())
}

/// `hasTweakccPrompts()`: our prompt files are present in the discovered
/// tweakcc config dir (filesystem-only detection; never runs `npx tweakcc`).
pub fn has_tweakcc_prompts(env: &ClientEnv) -> bool {
    let Some(config_dir) = tweakcc_config_dir(env) else {
        return false;
    };
    let prompts_dir = config_dir.join("system-prompts");
    TWEAKCC_PROMPT_FILES
        .iter()
        .any(|file| prompts_dir.join(file).exists())
}

fn detect_hook_state(env: &ClientEnv, client: ClientId) -> ClientHookState {
    let Some(config_dir) = client.claude_config_dir() else {
        return ClientHookState::Na;
    };
    if is_guard_hook_installed(env, config_dir) {
        ClientHookState::Active
    } else {
        ClientHookState::Missing
    }
}

fn detect_enforcement_level(env: &ClientEnv, client: ClientId) -> Option<EnforcementLevel> {
    let config_dir = client.claude_config_dir()?;
    if !is_guard_hook_installed(env, config_dir) {
        return Some(EnforcementLevel::Base);
    }
    if has_tweakcc_prompts(env) {
        Some(EnforcementLevel::Max)
    } else {
        Some(EnforcementLevel::Standard)
    }
}

// ---------------------------------------------------------------------------
// Presence heuristics used by status (exact TS regex behavior)
// ---------------------------------------------------------------------------

fn hermes_status_present(raw: &str) -> bool {
    // /(^|\n)\s*(trace|trace-mcp)\s*:/
    for line in raw.split('\n') {
        let trimmed = line.trim_start();
        for key in [MCP_KEY, LEGACY_MCP_KEY] {
            if let Some(after) = trimmed.strip_prefix(key) {
                if after.trim_start().starts_with(':') {
                    return true;
                }
            }
        }
    }
    false
}

fn amp_status_present(raw: &str) -> bool {
    // /["'](trace|trace-mcp)["']\s*:/
    for key in [MCP_KEY, LEGACY_MCP_KEY] {
        for quote in ['"', '\''] {
            let needle = format!("{quote}{key}{quote}");
            let mut rest = raw;
            while let Some(idx) = rest.find(&needle) {
                let after = &rest[idx + needle.len()..];
                if after.trim_start().starts_with(':') {
                    return true;
                }
                rest = after;
            }
        }
    }
    false
}

fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0 && !v.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

fn top_key_has_trace(content: &Value, top_key: &str) -> bool {
    // Mirrors `servers?.["trace"] ?? servers?.["trace-mcp"]` (nullish, not
    // truthy): a present-but-null `trace` falls back to the legacy key, while
    // `false`/`""` remain selected and grade falsy.
    let servers = content.get(top_key);
    let trace = servers
        .and_then(|s| s.get(MCP_KEY))
        .filter(|v| !v.is_null());
    let legacy = servers
        .and_then(|s| s.get(LEGACY_MCP_KEY))
        .filter(|v| !v.is_null());
    js_truthy(trace.or(legacy))
}

// ---------------------------------------------------------------------------
// Status dispatch
// ---------------------------------------------------------------------------

struct RawStatus {
    config_path: Option<String>,
    status: ClientConfigStatus,
    stale_reason: Option<String>,
}

fn detect_orchestrator_status(env: &ClientEnv) -> RawStatus {
    let ao_cli = env.resolve_orchestrator_cli();
    let default_path = env.default_orchestrator_cli_path();
    let config_path = Some(path_string(ao_cli.as_deref().unwrap_or(&default_path)));
    let Some(ao_cli) = ao_cli else {
        return RawStatus {
            config_path,
            status: ClientConfigStatus::Missing,
            stale_reason: None,
        };
    };
    let Ok(listing) = list_orchestrator_connectors(env, &ao_cli) else {
        return RawStatus {
            config_path,
            status: ClientConfigStatus::Missing,
            stale_reason: None,
        };
    };
    let trace = listing.connectors.iter().find(|c| c.key == MCP_KEY);
    let legacy = listing.connectors.iter().find(|c| c.key == LEGACY_MCP_KEY);
    if trace.is_none() && legacy.is_none() {
        return RawStatus {
            config_path,
            status: ClientConfigStatus::Missing,
            stale_reason: None,
        };
    }
    if legacy.is_some() {
        return RawStatus {
            config_path,
            status: ClientConfigStatus::Stale,
            stale_reason: Some("legacy-key".to_string()),
        };
    }
    let launcher = env.launcher_path().to_string_lossy().to_string();
    let args = vec!["serve".to_string()];
    let trace = trace.expect("present");
    if orchestrator_connector_matches(trace, &launcher, &args) {
        RawStatus {
            config_path,
            status: ClientConfigStatus::UpToDate,
            stale_reason: None,
        }
    } else {
        RawStatus {
            config_path,
            status: ClientConfigStatus::Stale,
            stale_reason: Some(pinpoint_orchestrator_connector_drift(
                trace, &launcher, &args,
            )),
        }
    }
}

fn detect_client_status(
    env: &ClientEnv,
    client: ClientId,
    project_root: &Path,
    scope: McpScope,
) -> RawStatus {
    if client == ClientId::JetbrainsAi || client == ClientId::Warp {
        return RawStatus {
            config_path: None,
            status: ClientConfigStatus::Unmanageable,
            stale_reason: None,
        };
    }
    if client == ClientId::Orchestrator {
        return detect_orchestrator_status(env);
    }
    let Some(config_path) = get_config_path(env, client, project_root, scope) else {
        return RawStatus {
            config_path: None,
            status: ClientConfigStatus::Unmanageable,
            stale_reason: None,
        };
    };
    let config_path_str = Some(path_string(&config_path));
    if !config_path.exists() {
        return RawStatus {
            config_path: config_path_str,
            status: ClientConfigStatus::Missing,
            stale_reason: None,
        };
    }
    let expected = build_expected_entry(env, client, project_root, scope);

    match client {
        ClientId::Hermes => {
            let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
            if !hermes_status_present(&raw) {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            }
            let matches = parse_yaml_value(&raw)
                .map(|value| hermes_entry_matches(&value, &expected))
                .unwrap_or(false);
            if matches {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::UpToDate,
                    stale_reason: None,
                }
            } else {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Stale,
                    stale_reason: Some("fields".to_string()),
                }
            }
        }
        ClientId::Amp => {
            let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
            if !amp_status_present(&raw) {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            }
            let matches = jsonc::parse_value(&raw)
                .map(|value| amp_entry_matches(&value, &expected))
                .unwrap_or(false);
            if matches {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::UpToDate,
                    stale_reason: None,
                }
            } else {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Stale,
                    stale_reason: Some("fields".to_string()),
                }
            }
        }
        ClientId::FactoryDroid => {
            let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
            let parsed = serde_json::from_str::<Value>(&raw).ok();
            let present = parsed
                .as_ref()
                .map(|v| top_key_has_trace(v, "mcpServers"))
                .unwrap_or(false);
            if !present {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            }
            let matches = parsed
                .map(|v| factory_entry_matches(&v, &expected))
                .unwrap_or(false);
            if matches {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::UpToDate,
                    stale_reason: None,
                }
            } else {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Stale,
                    stale_reason: Some("fields".to_string()),
                }
            }
        }
        ClientId::Zed => {
            let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
            let parsed = jsonc::parse_value(&raw).ok();
            let present = parsed
                .as_ref()
                .map(|v| top_key_has_trace(v, "context_servers"))
                .unwrap_or(false);
            if !present {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            }
            let Some(parsed) = parsed else {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            };
            if zed_entry_matches(&parsed, &expected) {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::UpToDate,
                    stale_reason: None,
                }
            } else {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Stale,
                    stale_reason: Some(pinpoint_zed_entry_drift(&parsed, &expected).to_string()),
                }
            }
        }
        ClientId::Codex => {
            let Ok(raw) = std::fs::read_to_string(&config_path) else {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            };
            let present =
                codex_content_has_key(&raw, MCP_KEY) || codex_content_has_key(&raw, LEGACY_MCP_KEY);
            if !present {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            }
            if codex_entry_matches(&raw, &expected) {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::UpToDate,
                    stale_reason: None,
                }
            } else {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Stale,
                    stale_reason: Some(pinpoint_codex_entry_drift(&raw, &expected).to_string()),
                }
            }
        }
        ClientId::Opencode => {
            let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
            let parsed = jsonc::parse_value(&raw).ok();
            let present = parsed
                .as_ref()
                .map(|v| top_key_has_trace(v, "mcp"))
                .unwrap_or(false);
            if !present {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            }
            let expected_oc = build_expected_opencode_entry(env);
            match parsed {
                Some(parsed) if opencode_entry_matches(&parsed, &expected_oc) => RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::UpToDate,
                    stale_reason: None,
                },
                Some(parsed) => RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Stale,
                    stale_reason: Some(
                        pinpoint_opencode_entry_drift(&parsed, &expected_oc).to_string(),
                    ),
                },
                None => RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                },
            }
        }
        _ => {
            let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
            let parsed = serde_json::from_str::<Value>(&raw).ok();
            let present = parsed
                .as_ref()
                .map(|v| top_key_has_trace(v, "mcpServers"))
                .unwrap_or(false);
            if !present {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            }
            let Some(parsed) = parsed else {
                return RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Missing,
                    stale_reason: None,
                };
            };
            if super::entry::entry_matches(&parsed, &expected) {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::UpToDate,
                    stale_reason: None,
                }
            } else {
                RawStatus {
                    config_path: config_path_str,
                    status: ClientConfigStatus::Stale,
                    stale_reason: Some(pinpoint_entry_drift(&parsed, &expected).to_string()),
                }
            }
        }
    }
}

/// Status rows for `clients status`, in `ALL_MCP_CLIENT_NAMES` order unless a
/// subset is provided.
pub fn get_client_statuses(
    env: &ClientEnv,
    project_root: &Path,
    scope: McpScope,
    client_names: Option<&[ClientId]>,
) -> Vec<McpClientStatus> {
    let targets: Vec<ClientId> = client_names
        .map(|names| names.to_vec())
        .unwrap_or_else(|| ALL_CLIENTS.to_vec());
    targets
        .into_iter()
        .map(|name| {
            let raw = detect_client_status(env, name, project_root, scope);
            let configured = raw.status != ClientConfigStatus::Missing
                && raw.status != ClientConfigStatus::Unmanageable;
            McpClientStatus {
                client: name,
                config_path: raw.config_path.clone(),
                status: raw.status,
                stale_reason: raw.stale_reason,
                hook: detect_hook_state(env, name),
                pickup: pickup_for(name),
                level: if configured {
                    detect_enforcement_level(env, name)
                } else {
                    None
                },
                config_exists: raw
                    .config_path
                    .as_ref()
                    .is_some_and(|p| Path::new(p).exists()),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Project prompts status (`clients prompts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPromptsStatus {
    pub project_root: String,
    pub claude_md_exists: bool,
    pub claude_md_has_trace_block: bool,
    pub agents_md_exists: bool,
    pub agents_md_has_trace_block: bool,
    pub project_hook: String,
    pub project_hook_path: Option<String>,
    pub tweakcc_prompts: bool,
}

const TRACE_BLOCK_MARKERS: [&str; 2] = ["<!-- trace:start -->", "<!-- trace-mcp:start -->"];

/// Read-only project prompt/hook status (mirrors `getProjectPromptsStatus`).
pub fn get_project_prompts_status(env: &ClientEnv, project_root: &Path) -> ProjectPromptsStatus {
    let root = trace_core::normalize_abs(project_root);
    let claude_md = read_if_exists(&root.join("CLAUDE.md")).ok().flatten();
    let agents_md = read_if_exists(&root.join("AGENTS.md")).ok().flatten();
    let candidates = [
        root.join(".claude").join("settings.local.json"),
        root.join(".claw").join("settings.local.json"),
    ];
    let existing: Vec<std::path::PathBuf> = candidates.into_iter().filter(|p| p.exists()).collect();
    let active_path = existing.iter().find(|p| {
        read_if_exists(p)
            .ok()
            .flatten()
            .is_some_and(|raw| settings_json_has_guard_hook(&raw))
    });
    let has_block = |content: &Option<String>| {
        content
            .as_deref()
            .is_some_and(|text| TRACE_BLOCK_MARKERS.iter().any(|m| text.contains(m)))
    };
    ProjectPromptsStatus {
        project_root: path_string(&root),
        claude_md_exists: claude_md.is_some(),
        claude_md_has_trace_block: has_block(&claude_md),
        agents_md_exists: agents_md.is_some(),
        agents_md_has_trace_block: has_block(&agents_md),
        project_hook: if active_path.is_some() {
            "active".to_string()
        } else {
            "missing".to_string()
        },
        project_hook_path: active_path.or(existing.first()).map(|p| path_string(p)),
        tweakcc_prompts: has_tweakcc_prompts(env),
    }
}

/// Helper used by tests and the CLI: expected entry for a client at scope.
pub fn expected_entry_for_client(
    env: &ClientEnv,
    client: ClientId,
    project_root: &Path,
    scope: McpScope,
) -> super::entry::McpServerEntry {
    let _ = effective_scope(client, scope);
    build_expected_entry(env, client, project_root, scope)
}

#[allow(dead_code)]
fn _parse_codex_check(content: &str) -> bool {
    parse_codex_toml_section(content, MCP_KEY).is_some()
}
