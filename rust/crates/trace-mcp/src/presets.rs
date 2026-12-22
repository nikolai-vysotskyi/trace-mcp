// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Tool presets and progressive tool disclosure (`load_tools`).
//!
//! Data and semantics mirror `src/tools/project/presets.ts`,
//! `src/server/tool-filter.ts` and `src/server/tool-surface.ts`:
//! - 11 presets (router, minimal, standard, state, full, review, dev, security,
//!   design, perf, architecture); `full` means every registered tool.
//! - `UNGATED_META_TOOLS` are always advertised, independent of the preset.
//! - `expand_load_request` + `plan_tool_load` resolve and bucket a `load_tools`
//!   request into `load` / `already_loaded` / `unknown` / `blocked`.

use std::collections::HashSet;

use serde_json::{json, Value};

use trace_core::{Result, TraceError};

use crate::tools::{FastBuildHasher, Tool, ToolContext};

pub const DEFAULT_PRESET: &str = "minimal";

/// The lookup floor: what any code-intelligence surface has to answer
/// regardless of the role it is shaped for (TRA-1162).
pub const NAVIGATION_PRIMITIVES: [&str; 5] = [
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
];

/// Tools that bypass preset gating: every session can inspect its own preset
/// and usage, and `load_tools` itself must always be reachable.
pub const UNGATED_META_TOOLS: [&str; 10] = [
    "get_preset_info",
    "get_session_analytics",
    "get_optimization_report",
    "get_coverage_report",
    "get_real_savings",
    "get_usage_trends",
    "get_session_stats",
    "plan_turn",
    "batch",
    "load_tools",
];

/// Tools that should bypass Claude Code's ToolSearch deferral and stay eagerly
/// loaded (`_meta: { "anthropic/alwaysLoad": true }`).
pub const ALWAYS_LOAD_TOOLS: [&str; 15] = [
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_call_graph",
    "get_change_impact",
    "get_project_map",
    "get_index_health",
    "get_feature_context",
    "get_task_context",
    "get_context_bundle",
    "suggest_queries",
    "register_edit",
    "batch",
];

pub enum PresetDef {
    All,
    List(&'static [&'static str]),
}

const MINIMAL: &[&str] = &[
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_call_graph",
    "get_change_impact",
    "get_project_map",
    "get_feature_context",
    "get_task_context",
    "get_context_bundle",
    "suggest_queries",
    "get_index_health",
    "register_edit",
    "batch",
    "remember_decision",
    "query_decisions",
    "invalidate_decision",
    "mine_sessions",
    "get_diagnostics",
];

const STANDARD: &[&str] = &[
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_change_impact",
    "get_project_map",
    "get_feature_context",
    "suggest_queries",
    "get_index_health",
    "register_edit",
    "batch",
    "get_related_symbols",
    "get_context_bundle",
    "get_task_context",
    "get_call_graph",
    "get_tests_for",
    "get_implementations",
    "reindex",
    "get_env_vars",
    "get_changed_symbols",
    "get_dead_code",
    "remove_dead_code",
    "get_circular_imports",
    "get_complexity_report",
    "check_rename",
    "get_coupling",
    "detect_antipatterns",
    "check_duplication",
    "get_control_flow",
    "check_quality_gates",
    "scan_security",
    "self_audit",
    "apply_codemod",
    "get_request_flow",
    "get_component_tree",
    "get_model_context",
    "get_event_graph",
    "get_schema",
    "predict_bugs",
    "assess_change_risk",
    "get_tech_debt",
    "get_complexity_trend",
    "get_coupling_trend",
    "get_symbol_complexity_trend",
    "get_workspace_map",
    "get_wake_up",
    "remember_decision",
    "query_decisions",
    "invalidate_decision",
    "mine_sessions",
    "get_diagnostics",
];

const STATE: &[&str] = &[
    "search",
    "get_symbol",
    "register_edit",
    "batch",
    "trace_state_init",
    "trace_state_patch",
    "trace_state_get",
    "trace_state_checkpoint",
    "trace_state_rollback",
    "trace_state_add_dead_end",
    "trace_state_list",
];

const REVIEW: &[&str] = &[
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_call_graph",
    "get_change_impact",
    "get_context_bundle",
    "get_task_context",
    "get_project_map",
    "get_index_health",
    "get_tests_for",
    "check_rename",
    "check_edit_safe",
    "check_quality_gates",
    "assess_change_risk",
    "get_dead_code",
    "get_complexity_report",
    "detect_antipatterns",
    "get_changed_symbols",
    "get_untested_symbols",
    "get_diagnostics",
    "register_edit",
    "batch",
];

const DEV: &[&str] = &[
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_call_graph",
    "get_change_impact",
    "get_project_map",
    "get_index_health",
    "get_feature_context",
    "get_task_context",
    "get_context_bundle",
    "suggest_queries",
    "get_implementations",
    "get_type_hierarchy",
    "get_related_symbols",
    "get_tests_for",
    "get_untested_symbols",
    "get_changed_symbols",
    "apply_rename",
    "remove_dead_code",
    "check_rename",
    "check_edit_safe",
    "apply_codemod",
    "extract_function",
    "apply_move",
    "change_signature",
    "plan_refactoring",
    "check_quality_gates",
    "get_diagnostics",
    "reindex",
    "register_edit",
    "batch",
    "remember_decision",
    "query_decisions",
];

const SECURITY: &[&str] = &[
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_project_map",
    "get_index_health",
    "get_change_impact",
    "get_call_graph",
    "get_context_bundle",
    "get_task_context",
    "scan_security",
    "taint_analysis",
    "export_security_context",
    "generate_sbom",
    "get_package_deps",
    "audit_config",
    "detect_antipatterns",
    "scan_code_smells",
    "get_artifacts",
    "self_audit",
    "get_risk_hotspots",
    "get_env_vars",
    "remember_decision",
    "query_decisions",
    "register_edit",
    "batch",
];

const DESIGN: &[&str] = &[
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_project_map",
    "get_index_health",
    "get_context_bundle",
    "get_feature_context",
    "get_component_tree",
    "get_screen_context",
    "get_navigation_graph",
    "get_state_stores",
    "get_related_symbols",
    "get_model_context",
    "register_edit",
    "batch",
];

const PERF: &[&str] = &[
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_project_map",
    "get_index_health",
    "get_change_impact",
    "get_call_graph",
    "get_context_bundle",
    "get_task_context",
    "analyze_perf",
    "benchmark_project",
    "get_complexity_report",
    "get_complexity_trend",
    "get_symbol_complexity_trend",
    "get_coupling_trend",
    "get_risk_hotspots",
    "get_edge_bottlenecks",
    "predict_bugs",
    "get_tech_debt",
    "get_real_savings",
    "get_session_stats",
    "get_session_analytics",
    "get_startup_context_audit",
    "apply_startup_recommendations",
    "rollback_startup_recommendations",
    "get_usage_trends",
    "register_edit",
    "batch",
];

const ARCHITECTURE: &[&str] = &[
    "search",
    "search_text",
    "get_outline",
    "get_symbol",
    "find_usages",
    "get_project_map",
    "get_index_health",
    "register_edit",
    "batch",
    "get_circular_imports",
    "get_coupling",
    "get_pagerank",
    "check_architecture",
    "get_dead_code",
    "predict_bugs",
    "get_tech_debt",
    "get_risk_hotspots",
    "get_refactor_candidates",
    "detect_antipatterns",
    "get_project_health",
    "self_audit",
    "get_workspace_map",
    "get_cross_workspace_impact",
    "graph_query",
    "get_domain_map",
    "benchmark_project",
    "get_complexity_trend",
    "get_coupling_trend",
    "get_symbol_complexity_trend",
    "get_edge_bottlenecks",
    "generate_insights_report",
    "query_decisions",
    "remember_decision",
];

/// Ordered preset table (matches `TOOL_PRESETS` insertion order in TS).
pub const TOOL_PRESETS: [(&str, PresetDef); 11] = [
    ("router", PresetDef::List(&[])),
    ("minimal", PresetDef::List(MINIMAL)),
    ("standard", PresetDef::List(STANDARD)),
    ("state", PresetDef::List(STATE)),
    ("full", PresetDef::All),
    ("review", PresetDef::List(REVIEW)),
    ("dev", PresetDef::List(DEV)),
    ("security", PresetDef::List(SECURITY)),
    ("design", PresetDef::List(DESIGN)),
    ("perf", PresetDef::List(PERF)),
    ("architecture", PresetDef::List(ARCHITECTURE)),
];

/// Resolved membership of a preset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedPreset {
    All,
    Tools(HashSet<String>),
}

impl ResolvedPreset {
    pub fn contains(&self, name: &str) -> bool {
        match self {
            ResolvedPreset::All => true,
            ResolvedPreset::Tools(set) => set.contains(name),
        }
    }
}

/// Canonical member list of a preset (None for `full` / unknown).
pub fn preset_members(name: &str) -> Option<&'static [&'static str]> {
    TOOL_PRESETS
        .iter()
        .find(|(preset, _)| *preset == name)
        .and_then(|(_, def)| match def {
            PresetDef::All => None,
            PresetDef::List(list) => Some(*list),
        })
}

/// Resolve a preset by name, mirroring TS `resolvePreset`:
/// `Some(All)` for `full`, `Some(Tools(set))` for known lists, `None` for unknown.
pub fn resolve_preset(name: &str) -> Option<ResolvedPreset> {
    let (_, def) = TOOL_PRESETS.iter().find(|(preset, _)| *preset == name)?;
    match def {
        PresetDef::All => Some(ResolvedPreset::All),
        PresetDef::List(list) => Some(ResolvedPreset::Tools(
            list.iter().map(|name| (*name).to_string()).collect(),
        )),
    }
}

/// Resolve the session preset. Unknown names fall back to `minimal`, matching
/// TS `resolveSessionPreset` (TRA-648): fail toward the cheap surface.
pub fn resolve_session_preset(requested: Option<&str>) -> (String, ResolvedPreset, Option<String>) {
    let requested = requested.unwrap_or(DEFAULT_PRESET);
    match resolve_preset(requested) {
        Some(resolved) => (requested.to_string(), resolved, None),
        None => (
            DEFAULT_PRESET.to_string(),
            resolve_preset(DEFAULT_PRESET).expect("default preset exists"),
            Some(requested.to_string()),
        ),
    }
}

/// `listPresets()` equivalent: `(name, Some(len))` or `(name, None)` for `all`.
pub fn list_presets() -> Vec<(&'static str, Option<usize>)> {
    TOOL_PRESETS
        .iter()
        .map(|(name, def)| match def {
            PresetDef::All => (*name, None),
            PresetDef::List(list) => (*name, Some(list.len())),
        })
        .collect()
}

/// Union of all tool names explicitly listed across all defined presets.
pub fn all_preset_tools() -> HashSet<String> {
    let mut set = HashSet::new();
    for (_, def) in TOOL_PRESETS {
        if let PresetDef::List(list) = def {
            for name in list {
                set.insert((*name).to_string());
            }
        }
    }
    set
}

pub fn is_ungated_meta_tool(name: &str) -> bool {
    UNGATED_META_TOOLS.contains(&name)
}

pub fn is_always_load_tool(name: &str) -> bool {
    ALWAYS_LOAD_TOOLS.contains(&name)
}

/// Per-session predicate from `createToolFilter`: exclude hard-denies;
/// include hard-allows; otherwise preset membership plus the ungated meta set.
pub fn tool_allowed(
    name: &str,
    preset: &ResolvedPreset,
    include: &[String],
    exclude: &[String],
) -> bool {
    if exclude.iter().any(|tool| tool == name) {
        return false;
    }
    if include.iter().any(|tool| tool == name) {
        return true;
    }
    if preset == &ResolvedPreset::All {
        return true;
    }
    preset.contains(name) || is_ungated_meta_tool(name)
}

/// Expand a `load_tools` request (`preset` and/or `tools`) into concrete names.
/// An unknown preset is surfaced as `preset:<name>` so it lands in `unknown`.
pub fn expand_load_request(
    preset: Option<&str>,
    tools: &[String],
    deferred: &[String],
) -> Vec<String> {
    expand_load_request_impl(preset, tools, deferred)
}

fn push_borrowed_name<'s>(
    name: &'s str,
    seen: &mut HashSet<&'s str, FastBuildHasher>,
    names: &mut Vec<String>,
) {
    if seen.insert(name) {
        names.push(name.to_owned());
    }
}

/// Borrowed expansion used by the server: returns deduplicated borrowed name
/// slices in the exact order of `expand_load_request` without allocating
/// `String`s. `None` when `preset` names an unknown preset (the caller appends
/// its `preset:<name>` marker).
pub(crate) fn expand_load_request_refs<'s, T: AsRef<str>, U: AsRef<str>>(
    preset: Option<&str>,
    tools: &'s [T],
    deferred: &'s [U],
) -> Option<Vec<&'s str>> {
    let mut names: Vec<&'s str> = Vec::new();
    let mut seen: HashSet<&'s str, FastBuildHasher> = HashSet::default();
    for tool in tools {
        let name = tool.as_ref();
        if seen.insert(name) {
            names.push(name);
        }
    }
    if let Some(preset) = preset {
        match resolve_preset(preset) {
            Some(ResolvedPreset::All) => {
                for name in deferred {
                    let name = name.as_ref();
                    if seen.insert(name) {
                        names.push(name);
                    }
                }
            }
            Some(ResolvedPreset::Tools(set)) => {
                if let Some(list) = preset_members(preset) {
                    for name in list {
                        if set.contains(*name) && seen.insert(*name) {
                            names.push(*name);
                        }
                    }
                }
            }
            None => return None,
        }
    }
    Some(names)
}

/// Shared `expand_load_request` core borrowing string slices for dedup instead
/// of cloning every candidate name into a temporary `HashSet<String>`.
pub(crate) fn expand_load_request_impl<'s, T: AsRef<str>, U: AsRef<str>>(
    preset: Option<&str>,
    tools: &'s [T],
    deferred: &'s [U],
) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut seen: HashSet<&'s str, FastBuildHasher> = HashSet::default();
    for tool in tools {
        push_borrowed_name(tool.as_ref(), &mut seen, &mut names);
    }
    if let Some(preset) = preset {
        match resolve_preset(preset) {
            Some(ResolvedPreset::All) => {
                for name in deferred {
                    push_borrowed_name(name.as_ref(), &mut seen, &mut names);
                }
            }
            Some(ResolvedPreset::Tools(set)) => {
                // Preserve TOOL_PRESETS list order rather than HashSet order.
                if let Some(list) = preset_members(preset) {
                    for name in list {
                        if set.contains(*name) {
                            push_borrowed_name(name, &mut seen, &mut names);
                        }
                    }
                } else {
                    let mut ordered: Vec<String> = set.into_iter().collect();
                    ordered.sort();
                    for name in ordered {
                        if !names.iter().any(|existing| existing == &name) {
                            names.push(name);
                        }
                    }
                }
            }
            None => {
                let formatted = format!("preset:{preset}");
                if !names.iter().any(|existing| existing == &formatted) {
                    names.push(formatted);
                }
            }
        }
    }
    names
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolLoadPlan {
    pub load: Vec<String>,
    pub already_loaded: Vec<String>,
    pub unknown: Vec<String>,
    pub blocked: Vec<String>,
}

/// Sort requested names into the four buckets `load_tools` reports back.
pub fn plan_tool_load(
    requested: &[String],
    is_loaded: impl Fn(&str) -> bool,
    is_deferred: impl Fn(&str) -> bool,
    is_excluded: impl Fn(&str) -> bool,
) -> ToolLoadPlan {
    let mut plan = ToolLoadPlan::default();
    for name in requested {
        if is_excluded(name) {
            plan.blocked.push(name.clone());
        } else if is_loaded(name) {
            plan.already_loaded.push(name.clone());
        } else if is_deferred(name) {
            plan.load.push(name.clone());
        } else {
            plan.unknown.push(name.clone());
        }
    }
    plan
}

pub const DISCOVERY_HINT: &str = "Names only — the schemas are what this session is not paying for. Call load_tools again with `tools` or `preset` to pull any of them in.";

pub const LOAD_TOOLS_HINT: &str = "Tools loaded. If your client re-reads tools/list on notifications/tools/list_changed they are now callable directly; otherwise call them through `batch` ({ calls: [{ tool, args }] }) using the schemas returned above.";

// ── load_tools tool descriptor ───────────────────────────────────────────

pub const LOAD_TOOLS_DESCRIPTION: &str = "Load tools this session's preset deferred, by preset name and/or explicit tool names. Call with no arguments to list what is deferred. Emits notifications/tools/list_changed and returns the loaded tools' schemas, so they are usable even if your client ignores that notification (call them through `batch`). Returns JSON: { loaded, already_loaded, unknown, blocked, tools, hint }.";

pub struct LoadToolsTool;

impl Tool for LoadToolsTool {
    fn name(&self) -> &'static str {
        "load_tools"
    }

    fn description(&self) -> &'static str {
        LOAD_TOOLS_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "preset": {
                    "description": "Preset whose members to load (minimal, standard, review, architecture, full). \"full\" loads everything deferred.",
                    "type": "string",
                    "maxLength": 64
                },
                "tools": {
                    "description": "Explicit tool names to load. Unions with `preset` when both are given.",
                    "maxItems": 200,
                    "type": "array",
                    "items": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 128
                    }
                }
            }
        })
    }

    fn call(&self, _ctx: &ToolContext, _args: &Value) -> Result<Value> {
        Err(TraceError::Unsupported(
            "load_tools is handled by the server session".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_counts_match_ts_source() {
        let counts: Vec<(&str, Option<usize>)> = list_presets();
        let minimal = counts.iter().find(|(n, _)| *n == "minimal").unwrap();
        assert_eq!(minimal.1, Some(20));
        let standard = counts.iter().find(|(n, _)| *n == "standard").unwrap();
        assert_eq!(standard.1, Some(52));
        let state = counts.iter().find(|(n, _)| *n == "state").unwrap();
        assert_eq!(state.1, Some(11));
        let full = counts.iter().find(|(n, _)| *n == "full").unwrap();
        assert_eq!(full.1, None);
        assert_eq!(resolve_preset("full"), Some(ResolvedPreset::All));
        assert_eq!(resolve_preset("nope"), None);
    }

    #[test]
    fn unknown_preset_falls_back_to_minimal() {
        let (name, resolved, unknown) = resolve_session_preset(Some("bogus"));
        assert_eq!(name, "minimal");
        assert_eq!(unknown.as_deref(), Some("bogus"));
        assert!(resolved.contains("search"));
        assert!(!resolved.contains("get_pagerank"));
    }

    #[test]
    fn router_surface_is_ungated_meta_only() {
        let resolved = resolve_preset("router").unwrap();
        assert!(!tool_allowed("search", &resolved, &[], &[]));
        assert!(tool_allowed("load_tools", &resolved, &[], &[]));
        assert!(tool_allowed("batch", &resolved, &[], &[]));
    }

    #[test]
    fn expand_and_plan_load_request() {
        let deferred = vec!["get_outline".to_string(), "search".to_string()];
        let expanded = expand_load_request(
            None,
            &["get_outline".to_string(), "get_outline".to_string()],
            &deferred,
        );
        assert_eq!(expanded, vec!["get_outline"]);
        let via_full = expand_load_request(Some("full"), &[], &deferred);
        assert_eq!(via_full, deferred);
        let unknown = expand_load_request(Some("bogus"), &[], &deferred);
        assert_eq!(unknown, vec!["preset:bogus"]);

        let deferred_set: HashSet<String> = deferred.iter().cloned().collect();
        let loaded_set: HashSet<String> = ["search".to_string()].into_iter().collect();
        let requested = vec![
            "get_outline".to_string(),
            "search".to_string(),
            "missing".to_string(),
            "banned".to_string(),
        ];
        let plan = plan_tool_load(
            &requested,
            |n| loaded_set.contains(n),
            |n| deferred_set.contains(n),
            |n| n == "banned",
        );
        assert_eq!(plan.load, vec!["get_outline"]);
        assert_eq!(plan.already_loaded, vec!["search"]);
        assert_eq!(plan.unknown, vec!["missing"]);
        assert_eq!(plan.blocked, vec!["banned"]);
    }

    #[test]
    fn expand_load_request_refs_matches_public_expansion() {
        let deferred: Vec<String> = vec![
            "trace_state_init".to_string(),
            "get_pagerank".to_string(),
            "search_text".to_string(),
        ];
        let deferred_refs: Vec<&str> = deferred.iter().map(String::as_str).collect();
        for preset in [
            None,
            Some("minimal"),
            Some("standard"),
            Some("full"),
            Some("router"),
            Some("unknown-preset"),
        ] {
            let tools = vec![
                "get_pagerank".to_string(),
                "get_pagerank".to_string(),
                "custom_tool".to_string(),
            ];
            let tool_refs: Vec<&str> = tools.iter().map(String::as_str).collect();
            let public = expand_load_request(preset, &tools, &deferred);
            let borrowed = expand_load_request_refs(preset, &tool_refs, &deferred_refs);
            match borrowed {
                Some(refs) => assert_eq!(refs, public, "preset={preset:?}"),
                None => {
                    assert_eq!(preset, Some("unknown-preset"));
                    // Public expansion appends `preset:<name>` after deduped tools.
                    assert_eq!(&public[..2], &["get_pagerank", "custom_tool"]);
                    assert_eq!(
                        public.last().map(String::as_str),
                        Some("preset:unknown-preset")
                    );
                }
            }
        }
    }
}
