// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

#![allow(dead_code)]

//! MCP client integrations: path resolution, detection, status grading and
//! config writers for the 21 client identifiers recognized by trace-mcp.
//!
//! Ported from `src/init/mcp-client.ts`, `packages/app/src/shared/mcp-detector.ts`
//! and `src/cli/clients.ts` (contract:
//! `artifacts/trace-mcp-20/client-config-contract.md`).
//!
//! Module layout:
//! - [`paths`]: platform/home-aware path resolution + `detect_mcp_clients`
//! - [`entry`]: expected server entry + per-format drift matching
//! - [`jsonc`], [`toml`], [`yaml`]: comment-preserving config codecs
//! - [`writer`]: `configure_clients` / `remove_clients` dispatch
//! - [`status`]: `get_client_statuses` + `project_prompts_status`
//! - [`blocks`]: CLAUDE.md / AGENTS.md routing blocks and IDE rules

pub mod blocks;
pub mod cli;
pub mod entry;
pub mod jsonc;
pub mod paths;
pub mod status;
pub mod toml;
pub mod writer;
pub mod yaml;

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[allow(unused_imports)]
pub use blocks::{
    agents_routing_block, cursor_rule, install_cursor_rules, install_windsurf_rules,
    trace_routing_block, upsert_agents_md_block, upsert_claude_md_block, upsert_trace_block,
    windsurf_block,
};
#[allow(unused_imports)]
pub use entry::{build_expected_entry, build_expected_opencode_entry, McpServerEntry};
#[allow(unused_imports)]
pub use paths::{detect_mcp_clients, ClientEnv, DetectedMcpClient, Platform};
#[allow(unused_imports)]
pub use status::{
    get_client_statuses, get_project_prompts_status, ClientConfigStatus, ClientHookState,
    EnforcementLevel, McpClientPickup, McpClientStatus, ProjectPromptsStatus,
};
#[allow(unused_imports)]
pub use writer::{configure_clients, remove_clients};

/// Server key written for new configs.
pub const MCP_KEY: &str = "trace";
/// Pre-TRA-611 server key recognized on disk and deleted/replaced on write.
pub const LEGACY_MCP_KEY: &str = "trace-mcp";

/// The 21 client identifiers in the canonical order used by
/// `ALL_MCP_CLIENT_NAMES` and `clients status` / desktop app rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ClientId {
    #[serde(rename = "claude-code")]
    ClaudeCode,
    #[serde(rename = "claw-code")]
    ClawCode,
    #[serde(rename = "claude-desktop")]
    ClaudeDesktop,
    #[serde(rename = "cursor")]
    Cursor,
    #[serde(rename = "windsurf")]
    Windsurf,
    #[serde(rename = "continue")]
    Continue,
    #[serde(rename = "junie")]
    Junie,
    #[serde(rename = "jetbrains-ai")]
    JetbrainsAi,
    #[serde(rename = "codex")]
    Codex,
    #[serde(rename = "hermes")]
    Hermes,
    #[serde(rename = "amp")]
    Amp,
    #[serde(rename = "warp")]
    Warp,
    #[serde(rename = "factory-droid")]
    FactoryDroid,
    #[serde(rename = "cline")]
    Cline,
    #[serde(rename = "kilocode")]
    Kilocode,
    #[serde(rename = "antigravity")]
    Antigravity,
    #[serde(rename = "minimax-code")]
    MinimaxCode,
    #[serde(rename = "zed")]
    Zed,
    #[serde(rename = "kimi")]
    Kimi,
    #[serde(rename = "opencode")]
    Opencode,
    #[serde(rename = "orchestrator")]
    Orchestrator,
}

pub const ALL_CLIENTS: [ClientId; 21] = [
    ClientId::ClaudeCode,
    ClientId::ClawCode,
    ClientId::ClaudeDesktop,
    ClientId::Cursor,
    ClientId::Windsurf,
    ClientId::Continue,
    ClientId::Junie,
    ClientId::JetbrainsAi,
    ClientId::Codex,
    ClientId::Hermes,
    ClientId::Amp,
    ClientId::Warp,
    ClientId::FactoryDroid,
    ClientId::Cline,
    ClientId::Kilocode,
    ClientId::Antigravity,
    ClientId::MinimaxCode,
    ClientId::Zed,
    ClientId::Kimi,
    ClientId::Opencode,
    ClientId::Orchestrator,
];

impl ClientId {
    /// Canonical kebab-case identifier (`claude-code`, …).
    pub const fn as_str(self) -> &'static str {
        match self {
            ClientId::ClaudeCode => "claude-code",
            ClientId::ClawCode => "claw-code",
            ClientId::ClaudeDesktop => "claude-desktop",
            ClientId::Cursor => "cursor",
            ClientId::Windsurf => "windsurf",
            ClientId::Continue => "continue",
            ClientId::Junie => "junie",
            ClientId::JetbrainsAi => "jetbrains-ai",
            ClientId::Codex => "codex",
            ClientId::Hermes => "hermes",
            ClientId::Amp => "amp",
            ClientId::Warp => "warp",
            ClientId::FactoryDroid => "factory-droid",
            ClientId::Cline => "cline",
            ClientId::Kilocode => "kilocode",
            ClientId::Antigravity => "antigravity",
            ClientId::MinimaxCode => "minimax-code",
            ClientId::Zed => "zed",
            ClientId::Kimi => "kimi",
            ClientId::Opencode => "opencode",
            ClientId::Orchestrator => "orchestrator",
        }
    }

    /// Display name shown in human reports (`MCP_CLIENT_DISPLAY_NAMES`).
    pub const fn display_name(self) -> &'static str {
        match self {
            ClientId::ClaudeCode => "Claude Code",
            ClientId::ClawCode => "Claw Code",
            ClientId::ClaudeDesktop => "Claude Desktop",
            ClientId::Cursor => "Cursor",
            ClientId::Windsurf => "Windsurf",
            ClientId::Continue => "Continue",
            ClientId::Junie => "Junie",
            ClientId::JetbrainsAi => "JetBrains AI Assistant",
            ClientId::Codex => "Codex",
            ClientId::Hermes => "Hermes Agent",
            ClientId::Amp => "AMP",
            ClientId::Warp => "Warp",
            ClientId::FactoryDroid => "Factory Droid",
            ClientId::Cline => "Cline",
            ClientId::Kilocode => "KiloCode",
            ClientId::Antigravity => "Antigravity",
            ClientId::MinimaxCode => "MiniMax Code",
            ClientId::Zed => "Zed",
            ClientId::Kimi => "Kimi Code CLI",
            ClientId::Opencode => "OpenCode",
            ClientId::Orchestrator => "Orchestrator",
        }
    }

    /// Clients whose config file is always global even under `--scope project`.
    pub const fn is_always_global(self) -> bool {
        matches!(
            self,
            ClientId::ClaudeDesktop
                | ClientId::Hermes
                | ClientId::Cline
                | ClientId::Kilocode
                | ClientId::Antigravity
                | ClientId::MinimaxCode
                | ClientId::Kimi
                | ClientId::Orchestrator
        )
    }

    /// Clients with a writable config file.
    pub const fn is_writable(self) -> bool {
        !matches!(self, ClientId::JetbrainsAi | ClientId::Warp)
    }

    /// Claude-family settings directory (hooks / enforcement level).
    pub const fn claude_config_dir(self) -> Option<&'static str> {
        match self {
            ClientId::ClaudeCode | ClientId::ClaudeDesktop => Some(".claude"),
            ClientId::ClawCode => Some(".claw"),
            _ => None,
        }
    }
}

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ClientId {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "claude-code" => Ok(ClientId::ClaudeCode),
            "claw-code" => Ok(ClientId::ClawCode),
            "claude-desktop" => Ok(ClientId::ClaudeDesktop),
            "cursor" => Ok(ClientId::Cursor),
            "windsurf" => Ok(ClientId::Windsurf),
            "continue" => Ok(ClientId::Continue),
            "junie" => Ok(ClientId::Junie),
            "jetbrains-ai" => Ok(ClientId::JetbrainsAi),
            "codex" => Ok(ClientId::Codex),
            "hermes" => Ok(ClientId::Hermes),
            "amp" => Ok(ClientId::Amp),
            "warp" => Ok(ClientId::Warp),
            "factory-droid" => Ok(ClientId::FactoryDroid),
            "cline" => Ok(ClientId::Cline),
            "kilocode" => Ok(ClientId::Kilocode),
            "antigravity" => Ok(ClientId::Antigravity),
            "minimax-code" => Ok(ClientId::MinimaxCode),
            "zed" => Ok(ClientId::Zed),
            "kimi" => Ok(ClientId::Kimi),
            "opencode" => Ok(ClientId::Opencode),
            "orchestrator" => Ok(ClientId::Orchestrator),
            other => Err(format!("unknown client: {other}")),
        }
    }
}

/// Config scope requested by `init --scope` / `clients --scope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum McpScope {
    #[default]
    Global,
    Project,
}

impl McpScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            McpScope::Global => "global",
            McpScope::Project => "project",
        }
    }
}

impl FromStr for McpScope {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "project" => Ok(McpScope::Project),
            "global" => Ok(McpScope::Global),
            other => Err(format!(
                "invalid scope: {other} (expected global | project)"
            )),
        }
    }
}

/// Result row produced by `configure_clients` / `remove_clients`
/// (`InitStepResult` in `src/init/types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitStepResult {
    pub target: String,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl InitStepResult {
    pub fn new(target: impl Into<String>, action: &str, detail: Option<String>) -> Self {
        Self {
            target: target.into(),
            action: action.to_string(),
            detail,
        }
    }

    /// True when this row carries the `Error:` failure marker that drives
    /// `clients update/disconnect`'s non-zero exit code.
    pub fn is_error(&self) -> bool {
        self.action == "skipped"
            && self
                .detail
                .as_deref()
                .is_some_and(|detail| detail.starts_with("Error:"))
    }
}
