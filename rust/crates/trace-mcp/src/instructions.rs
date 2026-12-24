// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP `initialize.instructions` composition and client-profile retargeting.
//!
//! Ported from `src/server/instructions.ts` and `src/server/client-profile.ts`:
//! - `build_instructions` builds the full / minimal / none verbosity variants,
//!   filtered to the tools on the session's preset surface.
//! - `retarget_instructions` swaps the generic host-tool vocabulary for the
//!   connected host's own tool names (Claude Code's `Read`/`Grep`, Codex's
//!   shell, Cursor, VS Code, OpenCode, Antigravity).
//! - Profiles and detection mirror `CLIENT_PROFILE_NAMES`, `DETECTION`, and
//!   `resolveClientProfile` (env `TRACE_MCP_CLIENT_PROFILE` > config > detection).

use std::collections::HashSet;

/// Host tool vocabulary used in the instructions' THE RULE lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostToolNames {
    pub rubric: &'static str,
    pub read: &'static str,
    pub grep: &'static str,
    pub glob: &'static str,
    pub edit: &'static str,
}

pub const HOST_TOOLS_GENERIC: HostToolNames = HostToolNames {
    rubric: "host tool names vary — map `read`, `content-match`/grep, `glob` to yours",
    read: "`read`",
    grep: "`content-match`",
    glob: "`glob`",
    edit: "Edit/Write",
};

/// Every instructions line that names a host tool, in fixed order.
///
/// Retargeting swaps this array (generic → profile), so both sides build from
/// the same function.
pub fn host_tool_lines(h: &HostToolNames) -> [String; 6] {
    [
        format!("THE RULE ({}):", h.rubric),
        format!(
            "- Full-file {} for discovery: not the move. Take `get_outline`, then `get_symbol`. Read directly only when you already have the outline and the span you want is a few lines — or the file is not code (.md/.json/.yaml/config), or you are about to edit it.",
            h.read
        ),
        format!(
            "- {} or {} over source: not the move. `search` and `find_usages` resolve symbols, imports, call sites; text scans miss re-exports, aliases, dynamic dispatch.",
            h.grep, h.glob
        ),
        format!(
            "- After every {} → `register_edit` {{ file_path }} (reindexes it); review returned `_duplication_warnings`.",
            h.edit
        ),
        format!(
            "Use trace-mcp tools instead of {}/{}/{} for source code.",
            h.read, h.grep, h.glob
        ),
        format!(
            "Use {}/{} only for non-code files (.md, .json, .yaml) or before {}.",
            h.read, h.grep, h.edit
        ),
    ]
}

/// Same as `host_tool_lines`, with the static strings preserved. Used by
/// `retarget_instructions` so substring swaps compare equal to `build_instructions`.
fn host_tool_lines_joined(h: &HostToolNames) -> [String; 6] {
    host_tool_lines(h)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    Full,
    Minimal,
    None,
}

impl Verbosity {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "full" => Some(Self::Full),
            "minimal" => Some(Self::Minimal),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentBehavior {
    Strict,
    Minimal,
    Off,
}

impl AgentBehavior {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "strict" => Some(Self::Strict),
            "minimal" => Some(Self::Minimal),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// A routing line and the tools it names — the line ships only if they all do.
struct RoutingLine {
    tools: &'static [&'static str],
    text: String,
}

impl RoutingLine {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            tools: &[],
            text: text.into(),
        }
    }

    fn gated(tools: &'static [&'static str], text: impl Into<String>) -> Self {
        Self {
            tools,
            text: text.into(),
        }
    }
}

fn live(lines: Vec<RoutingLine>, on_surface: &dyn Fn(&str) -> bool) -> Vec<String> {
    lines
        .into_iter()
        .filter(|line| line.tools.iter().all(|tool| on_surface(tool)))
        .map(|line| line.text)
        .collect()
}

fn section(
    heading: &str,
    lines: Vec<RoutingLine>,
    on_surface: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let kept = live(lines, on_surface);
    if kept.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(kept.len() + 2);
    out.push(heading.to_string());
    out.extend(kept);
    out.push(String::new());
    out
}

fn refactor_line(on_surface: &dyn Fn(&str) -> bool) -> Vec<RoutingLine> {
    let mut ops: Vec<&'static str> = Vec::new();
    if on_surface("apply_rename") {
        ops.push("rename → `apply_rename`");
    }
    if on_surface("apply_move") {
        ops.push("move → `apply_move`");
    }
    if on_surface("change_signature") {
        ops.push("change params → `change_signature`");
    }
    if on_surface("remove_dead_code") {
        ops.push("delete → `remove_dead_code`");
    }
    if ops.is_empty() {
        return Vec::new();
    }
    let preview = if on_surface("plan_refactoring") {
        "; preview with `plan_refactoring`"
    } else {
        ""
    };
    let list = ops.join("; ");
    let mut chars = list.chars();
    let first = chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default();
    let rest: String = chars.collect();
    vec![RoutingLine::plain(format!(
        "- {first}{rest}. Dry-run by default: review, then re-call with `dry_run: false` (`confirm_large: true` past 20 files){preview}."
    ))]
}

/// Builds the MCP server instructions string based on verbosity level and
/// the session's advertised tool surface.
pub fn build_instructions(
    detected_frameworks: &str,
    verbosity: Verbosity,
    agent_behavior: AgentBehavior,
    on_surface: &dyn Fn(&str) -> bool,
) -> String {
    let behavior_block = build_behavior_block(agent_behavior);
    let host = host_tool_lines(&HOST_TOOLS_GENERIC);

    match verbosity {
        Verbosity::None => return behavior_block,
        Verbosity::Minimal => {
            let key_tools: Vec<&str> = [
                "search",
                "get_outline",
                "get_symbol",
                "get_task_context",
                "get_change_impact",
                "find_usages",
                "batch",
            ]
            .into_iter()
            .filter(|tool| on_surface(tool))
            .collect();
            let mut parts: Vec<String> = vec![
                format!("trace-mcp: framework-aware code intelligence. Detected: {detected_frameworks}."),
                host[4].clone(),
            ];
            if !key_tools.is_empty() {
                parts.push(format!("Key tools: {}.", key_tools.join(", ")));
            }
            if on_surface("batch") {
                parts.push("Use batch for 2+ independent queries.".to_string());
            }
            if on_surface("get_task_context") {
                parts.push("Use get_task_context to start tasks.".to_string());
            }
            parts.push(host[5].clone());
            let core = parts.join(" ");
            return if behavior_block.is_empty() {
                core
            } else {
                format!("{core}\n\n{behavior_block}")
            };
        }
        Verbosity::Full => {}
    }

    let rule = live(
        vec![
            RoutingLine::gated(&["get_outline", "get_symbol"], host[1].clone()),
            RoutingLine::gated(&["search", "find_usages"], host[2].clone()),
        ],
        on_surface,
    );

    let rationalizations = live(
        vec![
            RoutingLine::plain(
                "- \"I already know the path, so one read is cheaper than a lookup\" — the path does not shrink the file; the lookup returns the symbol.",
            ),
            RoutingLine::plain(
                "- \"The read tool's description says to use it when I know the file\" — written for hosts without a symbol index; this project has one.",
            ),
            RoutingLine::gated(
                &["batch"],
                "- \"Three of these calls versus one built-in call\" — what costs is context tokens, not calls; `batch` sends up to 10 at once.",
            ),
            RoutingLine::gated(
                &["get_symbol"],
                "- \"This is a quick check, not exploration\" — a 500-line quick check is still 500 lines; `get_symbol` is one symbol.",
            ),
            RoutingLine::gated(
                &["get_outline"],
                "- \"I read this file already, re-reading is free\" — it is not; use `get_outline`.",
            ),
        ],
        on_surface,
    );

    let mut routing: Vec<String> = Vec::new();
    routing.extend(section(
        "Navigation & search:",
        vec![
            RoutingLine::gated(
                &["search"],
                "- Find function/class/method → `search` (`fusion=true` ranks best; `implements`/`extends` filter)",
            ),
            RoutingLine::gated(&["get_outline"], "- Understand file before editing → `get_outline`"),
            RoutingLine::gated(&["get_symbol"], "- One symbol's source → `get_symbol`"),
            RoutingLine::gated(
                &["get_context_bundle"],
                "- Symbol + imports → `get_context_bundle`",
            ),
            RoutingLine::gated(
                &["get_feature_context"],
                "- Quick keyword context → `get_feature_context`",
            ),
            RoutingLine::gated(&["get_task_context"], "- Start a task → `get_task_context`"),
        ],
        on_surface,
    ));
    routing.extend(section(
        "Relationships & impact:",
        vec![
            RoutingLine::gated(
                &["get_change_impact"],
                "- What breaks if I change X → `get_change_impact`",
            ),
            RoutingLine::gated(
                &["get_call_graph"],
                "- Callers / callees → `get_call_graph`",
            ),
            RoutingLine::gated(&["find_usages"], "- All symbol usages → `find_usages`"),
            RoutingLine::gated(
                &["get_tests_for"],
                "- Tests for symbol/file → `get_tests_for`",
            ),
        ],
        on_surface,
    ));
    routing.extend(section(
        "Architecture & meta-analysis:",
        vec![
            RoutingLine::gated(
                &["get_implementations"],
                "- Interface implementations → `get_implementations`",
            ),
            RoutingLine::gated(
                &["self_audit"],
                "- Health, dead exports, hotspots → `self_audit`",
            ),
            RoutingLine::gated(
                &["get_untested_symbols"],
                "- Untested symbols → `get_untested_symbols`",
            ),
            RoutingLine::gated(
                &["get_dead_code"],
                "- Dead code → `get_dead_code` (`mode: \"exports_only\"`)",
            ),
            RoutingLine::gated(&["get_import_graph"], "- Imports → `get_import_graph`"),
            RoutingLine::gated(
                &["get_circular_imports"],
                "- Import cycles → `get_circular_imports`",
            ),
            RoutingLine::gated(&["get_coupling"], "- Coupling → `get_coupling`"),
        ],
        on_surface,
    ));
    if detected_frameworks != "none" {
        routing.extend(section(
            "Framework-specific:",
            vec![
                RoutingLine::gated(
                    &["get_request_flow"],
                    "- HTTP route→controller → `get_request_flow`",
                ),
                RoutingLine::gated(&["get_model_context"], "- DB models → `get_model_context`"),
                RoutingLine::gated(&["get_schema"], "- DB schema → `get_schema`"),
                RoutingLine::gated(
                    &["get_component_tree"],
                    "- React/Vue/Angular components → `get_component_tree`",
                ),
                RoutingLine::gated(&["get_state_stores"], "- State stores → `get_state_stores`"),
                RoutingLine::gated(&["get_event_graph"], "- Events → `get_event_graph`"),
                RoutingLine::gated(
                    &["get_module_graph"],
                    "- NestJS modules → `get_module_graph`",
                ),
            ],
            on_surface,
        ));
    }
    routing.extend(section(
        "Token optimization:",
        vec![
            RoutingLine::gated(
                &["batch"],
                "- 2+ independent queries → `batch` ({ calls: [{ tool, args }, ...] }), max 10 per request",
            ),
            RoutingLine::gated(
                &["get_task_context"],
                "- `get_task_context` replaces an exploration subagent — same context, one call, within a token budget",
            ),
            RoutingLine::gated(
                &["get_optimization_report", "get_session_stats", "get_real_savings"],
                "- Waste → `get_optimization_report`; savings → `get_session_stats`, `get_real_savings`",
            ),
        ],
        on_surface,
    ));
    let mut editing_lines = vec![
        RoutingLine::gated(&["register_edit"], host[3].clone()),
        RoutingLine::gated(
            &["check_duplication"],
            "- Before writing a new function/class → `check_duplication` { name, kind }",
        ),
    ];
    editing_lines.extend(refactor_line(on_surface));
    editing_lines.push(RoutingLine::gated(
        &["apply_codemod"],
        "- Same mechanical change 2+ times → `apply_codemod` { pattern, replacement, file_pattern }, not repeated edits.",
    ));
    routing.extend(section("Editing:", editing_lines, on_surface));

    let mut lines: Vec<String> = vec![
        format!(
            "trace-mcp: framework-aware code intelligence server for this project. Detected: {detected_frameworks}."
        ),
        String::new(),
    ];
    if !rule.is_empty() {
        lines.push(host[0].clone());
        lines.extend(rule);
        lines.push(String::new());
    }
    if !rationalizations.is_empty() {
        lines.push(
            "Catch yourself thinking one of these — that is the signal to switch:".to_string(),
        );
        lines.extend(rationalizations);
        lines.push(String::new());
    }
    lines.push("WHEN TO USE trace-mcp tools (descriptions carry details):".to_string());
    lines.push(String::new());
    lines.extend(routing);
    lines.push("Unlisted tools are deferred, not missing: `load_tools` registers one; `batch` calls one by name.".to_string());
    if on_surface("get_project_map") {
        lines.push("Start with `get_project_map` (summary_only=true).".to_string());
    }
    if !behavior_block.is_empty() {
        lines.push(String::new());
        lines.push(behavior_block);
    }
    lines.join("\n")
}

fn build_behavior_block(level: AgentBehavior) -> String {
    match level {
        AgentBehavior::Off => String::new(),
        AgentBehavior::Minimal => [
            "Agent Behavior:",
            "- Never fabricate file paths, symbols, APIs, signatures, or test output. Call `search` / `get_symbol` / run the command. \"I don't know, let me check\" beats a plausible guess.",
        ]
        .join("\n"),
        AgentBehavior::Strict => [
            "Agent Behavior (applies to all tasks, not just code exploration):",
            "- No flattery, no filler. Skip openers like \"Great question\", \"You're absolutely right\", \"Excellent idea\", \"I'd be happy to\". Start with the answer or the action.",
            "- Disagree when the user's premise is wrong. Agreeing to be polite produces worse outcomes than pushback — say so before doing the work.",
            "- Never fabricate paths, symbols, APIs, signatures, or test output. Call `search` / `get_symbol` / run the command. \"I don't know, let me check\" beats a plausible guess.",
            "- When a task has two plausible interpretations that materially change the diff — ask, don't pick silently. For trivial/reversible tasks (typo, local rename), proceed.",
            "- Rewrite vague asks into verifiable goals before coding: \"Fix the bug\" → write a failing test reproducing the symptom, then fix. \"Make it faster\" → benchmark first, identify bottleneck, show benchmark improved.",
            "- Never report \"done\" based on a plausible-looking diff. Run the test/build/typecheck. Plausibility is not correctness.",
            "- After two failed attempts at the same issue, stop. Summarize what was tried and suggest a fresh session — polluted context + third attempt is worse than fresh context + sharper prompt.",
            "- Touch only what the request requires. No drive-by refactors, reformatting, or cleanups of unrelated code while you're in the file.",
        ]
        .join("\n"),
    }
}

// ── Client profiles (mirrors src/server/client-profile.ts) ───────────────

pub const CLIENT_PROFILE_NAMES: [&str; 7] = [
    "claude-code",
    "codex",
    "cursor",
    "vscode",
    "opencode",
    "antigravity",
    "generic",
];

/// `search_text` is regex-over-indexed-files; every host below ships an
/// equivalent. `discover_hermes_sessions` is harness-specific and inert here.
const HOST_COVERED: [&str; 2] = ["search_text", "discover_hermes_sessions"];

#[derive(Debug, Clone)]
pub struct ClientProfile {
    pub name: &'static str,
    pub suppress: Vec<&'static str>,
    pub host_tools: HostToolNames,
}

impl ClientProfile {
    pub fn suppresses(&self, tool_name: &str) -> bool {
        self.suppress.contains(&tool_name)
    }
}

fn profile(
    name: &'static str,
    suppress: &[&'static str],
    rubric: &'static str,
    read: &'static str,
    grep: &'static str,
    glob: &'static str,
    edit: &'static str,
) -> ClientProfile {
    ClientProfile {
        name,
        suppress: suppress.to_vec(),
        host_tools: HostToolNames {
            rubric,
            read,
            grep,
            glob,
            edit,
        },
    }
}

pub fn get_client_profile(name: &str) -> Option<ClientProfile> {
    let covered = &HOST_COVERED[..];
    Some(match name {
        "claude-code" => profile(
            "claude-code",
            covered,
            "your host's own tools are `Read`, `Grep`, `Glob`, `Edit`",
            "`Read`",
            "`Grep`",
            "`Glob`",
            "Edit/Write",
        ),
        "codex" => profile(
            "codex",
            covered,
            "your host reads and searches through `shell` — cat, rg, find — and edits with `apply_patch`",
            "`shell` (cat)",
            "`shell` (rg)",
            "`shell` (find)",
            "apply_patch",
        ),
        "cursor" => profile(
            "cursor",
            covered,
            "your host's own tools are `read_file`, `grep_search`, `file_search`, `edit_file`",
            "`read_file`",
            "`grep_search`",
            "`file_search`",
            "edit_file",
        ),
        "vscode" => profile(
            "vscode",
            covered,
            "your host's own tools are `readFile`, `textSearch`, `fileSearch`, `editFile`",
            "`readFile`",
            "`textSearch`",
            "`fileSearch`",
            "editFile",
        ),
        "opencode" => profile(
            "opencode",
            covered,
            "your host's own tools are `read_file`, `grep`, `glob`, `edit_file`",
            "`read_file`",
            "`grep`",
            "`glob`",
            "edit_file",
        ),
        "antigravity" => profile(
            "antigravity",
            covered,
            "your host's own tools are `view_file`, `grep_search`, `find_by_name`, `replace_file_content`",
            "`view_file`",
            "`grep_search`",
            "`find_by_name`",
            "replace_file_content/write_to_file",
        ),
        "generic" => profile(
            "generic",
            &[],
            HOST_TOOLS_GENERIC.rubric,
            HOST_TOOLS_GENERIC.read,
            HOST_TOOLS_GENERIC.grep,
            HOST_TOOLS_GENERIC.glob,
            HOST_TOOLS_GENERIC.edit,
        ),
        _ => return None,
    })
}

pub fn is_profile_name(value: &str) -> bool {
    CLIENT_PROFILE_NAMES.contains(&value)
}

/// Substring → profile; first hit wins.
fn detect_profile_name(client_name: &str) -> &'static str {
    let normalized: String = {
        let mut out = String::with_capacity(client_name.len());
        let mut in_sep = false;
        for c in client_name.to_lowercase().chars() {
            if c.is_whitespace() || c == '_' || c == '.' {
                if !in_sep {
                    out.push('-');
                    in_sep = true;
                }
            } else {
                out.push(c);
                in_sep = false;
            }
        }
        out
    };
    if normalized.is_empty() {
        return "generic";
    }
    const DETECTION: [(&str, &str); 9] = [
        ("claude-code", "claude-code"),
        ("codex", "codex"),
        ("cursor", "cursor"),
        ("visual-studio-code", "vscode"),
        ("vscode", "vscode"),
        ("copilot", "vscode"),
        ("opencode", "opencode"),
        ("open-code", "opencode"),
        ("antigravity", "antigravity"),
    ];
    for (needle, profile_name) in DETECTION {
        if normalized.contains(needle) {
            return profile_name;
        }
    }
    "generic"
}

/// Resolve the client profile from `initialize.clientInfo.name`.
pub fn detect_client_profile(client_name: Option<&str>) -> &'static str {
    detect_profile_name(client_name.unwrap_or(""))
}

/// Resolve the session profile. `override_value` is the configured value
/// (equivalent to `config.tools.client_profile`); the environment variable
/// `TRACE_MCP_CLIENT_PROFILE` beats it, matching the TS precedence.
/// Returns `None` when the layer is switched `off`.
pub fn resolve_client_profile(
    client_name: Option<&str>,
    override_value: Option<&str>,
) -> Option<ClientProfile> {
    let env_override = std::env::var("TRACE_MCP_CLIENT_PROFILE").ok();
    let chosen = env_override
        .as_deref()
        .filter(|v| !v.is_empty())
        .or(override_value)
        .unwrap_or("auto");
    if chosen == "off" {
        return None;
    }
    if chosen != "auto" && is_profile_name(chosen) {
        return get_client_profile(chosen);
    }
    get_client_profile(detect_client_profile(client_name))
}

/// Rewrite the host-tool names in a built instructions string.
/// Both sides build from `host_tool_lines`, so the substring swap is exact.
pub fn retarget_instructions(instructions: &str, profile: &ClientProfile) -> String {
    if instructions.is_empty() || profile.host_tools == HOST_TOOLS_GENERIC {
        return instructions.to_string();
    }
    let from = host_tool_lines_joined(&HOST_TOOLS_GENERIC);
    let to = host_tool_lines_joined(&profile.host_tools);
    let mut out = instructions.to_string();
    for i in 0..from.len() {
        if from[i] != to[i] {
            out = out.replace(&from[i], &to[i]);
        }
    }
    out
}

/// One line telling the session what the profile took away.
pub fn suppression_notice(profile: &ClientProfile, hidden: &[&str]) -> String {
    if hidden.is_empty() {
        return String::new();
    }
    format!(
        "Client profile \"{}\": {} tool(s) your host already covers are hidden from tools/list — {}. Use your host's equivalent. They remain reachable through load_tools, which re-sends the entire tool list, so escalate only if the host tool is genuinely unavailable.",
        profile.name,
        hidden.len(),
        hidden.join(", ")
    )
}

/// Names in `profile.suppress` that are not reinstated via `load_tools`.
pub fn hidden_suppressed<'a>(
    profile: &'a ClientProfile,
    reinstated: &HashSet<String>,
) -> Vec<&'a str> {
    profile
        .suppress
        .iter()
        .copied()
        .filter(|name| !reinstated.contains(*name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_verbosity_all_surface_matches_expected_shape() {
        let text = build_instructions("none", Verbosity::Minimal, AgentBehavior::Off, &|_| true);
        assert!(text.starts_with("trace-mcp: framework-aware code intelligence. Detected: none."));
        assert!(text.contains("Key tools: search, get_outline, get_symbol, get_task_context, get_change_impact, find_usages, batch."));
        assert!(text.contains("Use batch for 2+ independent queries."));
        assert!(text.ends_with(
            "Use `read`/`content-match` only for non-code files (.md, .json, .yaml) or before Edit/Write."
        ));
    }

    #[test]
    fn none_verbosity_returns_behavior_block_only() {
        assert_eq!(
            build_instructions("none", Verbosity::None, AgentBehavior::Off, &|_| true),
            ""
        );
        let strict = build_instructions("none", Verbosity::None, AgentBehavior::Strict, &|_| true);
        assert!(strict.starts_with("Agent Behavior (applies to all tasks"));
    }

    #[test]
    fn detection_rules_match_ts() {
        assert_eq!(detect_client_profile(Some("claude-code")), "claude-code");
        assert_eq!(detect_client_profile(Some("Claude Code")), "claude-code");
        assert_eq!(detect_client_profile(Some("claude-ai")), "generic");
        assert_eq!(detect_client_profile(Some("codex")), "codex");
        assert_eq!(detect_client_profile(Some("visual-studio-code")), "vscode");
        assert_eq!(detect_client_profile(Some("Copilot")), "vscode");
        assert_eq!(detect_client_profile(Some("open-code")), "opencode");
        assert_eq!(detect_client_profile(Some("Antigravity")), "antigravity");
        assert_eq!(detect_client_profile(None), "generic");
    }

    #[test]
    fn retarget_swaps_host_tool_lines() {
        let full = build_instructions("none", Verbosity::Full, AgentBehavior::Off, &|_| true);
        let claude = get_client_profile("claude-code").unwrap();
        let retargeted = retarget_instructions(&full, &claude);
        assert!(retargeted
            .contains("THE RULE (your host's own tools are `Read`, `Grep`, `Glob`, `Edit`):"));
        assert!(retargeted.contains("- Full-file `Read` for discovery"));
        assert!(retargeted.contains("- `Grep` or `Glob` over source"));
        assert!(retargeted.contains("- After every Edit/Write → `register_edit`"));
        let minimal = build_instructions("none", Verbosity::Minimal, AgentBehavior::Off, &|_| true);
        let retargeted_minimal = retarget_instructions(&minimal, &claude);
        assert!(retargeted_minimal
            .contains("Use trace-mcp tools instead of `Read`/`Grep`/`Glob` for source code."));
        assert!(retargeted_minimal.contains(
            "Use `Read`/`Grep` only for non-code files (.md, .json, .yaml) or before Edit/Write."
        ));
        let generic = retarget_instructions(&full, &get_client_profile("generic").unwrap());
        assert_eq!(generic, full);
    }

    #[test]
    fn retarget_is_idempotent_and_leaks_no_generic_vocabulary() {
        let full = build_instructions("none", Verbosity::Full, AgentBehavior::Off, &|_| true);
        let minimal = build_instructions("none", Verbosity::Minimal, AgentBehavior::Off, &|_| true);
        let minimal_members = crate::presets::preset_members("minimal").unwrap_or(&[]);
        let minimal_preset =
            build_instructions("none", Verbosity::Full, AgentBehavior::Off, &|n| {
                minimal_members.contains(&n) || crate::presets::is_ungated_meta_tool(n)
            });
        // Minimal preset ships without `register_edit`; its Editing section
        // must not advertise it. Surfaces that include it still do.
        assert!(
            !minimal_preset.contains("register_edit"),
            "minimal preset instructions advertised register_edit"
        );
        let with_register_edit =
            build_instructions("none", Verbosity::Full, AgentBehavior::Off, &|n| {
                minimal_members.contains(&n) || n == "register_edit"
            });
        assert!(with_register_edit.contains("Editing:"));
        assert!(with_register_edit.contains("- After every Edit/Write → `register_edit`"));
        for name in [
            "claude-code",
            "codex",
            "cursor",
            "vscode",
            "opencode",
            "antigravity",
        ] {
            let profile = get_client_profile(name).unwrap();
            let retargeted = retarget_instructions(&full, &profile);
            assert!(
                !retargeted.contains("host tool names vary"),
                "{name} leaked the generic rubric"
            );
            assert!(
                !retargeted.contains("`content-match`"),
                "{name} leaked the generic grep name"
            );
            assert!(
                retargeted.contains(profile.host_tools.rubric),
                "{name} rubric missing"
            );
            assert!(
                retargeted.contains(&format!(
                    "- After every {} → `register_edit`",
                    profile.host_tools.edit
                )),
                "{name} edit tool missing"
            );
            assert_eq!(
                retargeted.lines().count(),
                full.lines().count(),
                "{name} changed the line count"
            );
            assert_eq!(
                retarget_instructions(&retargeted, &profile),
                retargeted,
                "{name} retarget is not idempotent"
            );

            let retargeted_minimal = retarget_instructions(&minimal, &profile);
            assert!(
                !retargeted_minimal.contains("`content-match`"),
                "{name} minimal leaked generic"
            );
            assert!(retargeted_minimal.contains(&format!(
                "Use trace-mcp tools instead of {}/{}/{} for source code.",
                profile.host_tools.read, profile.host_tools.grep, profile.host_tools.glob
            )));

            let retargeted_preset = retarget_instructions(&minimal_preset, &profile);
            assert!(
                !retargeted_preset.contains("host tool names vary"),
                "{name} preset leaked the generic rubric"
            );
            assert!(retargeted_preset.contains(profile.host_tools.rubric));
        }
    }

    #[test]
    fn suppression_notice_lists_names_without_a_load_call() {
        let claude = get_client_profile("claude-code").unwrap();
        let notice = suppression_notice(&claude, &["search_text", "discover_hermes_sessions"]);
        assert!(notice.contains("Client profile \"claude-code\": 2 tool(s)"));
        assert!(notice.contains("search_text, discover_hermes_sessions"));
        assert!(!notice.contains("load_tools("));
        assert_eq!(suppression_notice(&claude, &[]), "");
    }
}
