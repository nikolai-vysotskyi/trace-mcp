// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-F1 — remaining MCP tools family 1: core + projects + git.
//!
//! Tools ported from `src/tools/register/{core,projects,git}.ts`:
//! - core: `get_index_health`, `reindex`, `embed_repo` (deferred), `verify_index`,
//!   `repair_index`, `register_edit`, `get_minimal_context`, `get_project_map`,
//!   `get_env_vars`
//! - projects: `list_projects`, `call_project_tool`
//! - git: `get_git_churn`, `get_risk_hotspots`, `get_dead_code`, `scan_security`
//!   (deferred), `detect_antipatterns`, `scan_code_smells`, `detect_ast_clones`
//!   (deferred), `taint_analysis` (deferred), `generate_sbom`, `get_artifacts`,
//!   `plan_batch_change`, `get_complexity_report`, `check_rename`

mod core_tools;
pub(crate) mod dead_code;
mod git_tools;
pub(crate) mod helpers;
mod project_info;
mod projects_tools;
pub mod quality_tools;
mod sbom;
mod schemas;

use crate::tools::ToolRegistry;

use core_tools::{
    EmbedRepoTool, GetEnvVarsTool, GetIndexHealthTool, GetMinimalContextTool, GetProjectMapTool,
    RegisterEditTool, ReindexTool, RepairIndexTool, VerifyIndexTool,
};
use dead_code::GetDeadCodeTool;
use git_tools::{
    CheckRenameTool, GetArtifactsTool, GetComplexityReportTool, GetGitChurnTool,
    GetRiskHotspotsTool, PlanBatchChangeTool,
};
use projects_tools::{CallProjectTool, ListProjectsTool};
use quality_tools::{
    DetectAntipatternsTool, DetectAstClonesTool, ScanCodeSmellsTool, ScanSecurityTool,
    TaintAnalysisTool,
};
use sbom::GenerateSbomTool;

/// Tool names in registration order.
pub const TOOL_NAMES: [&str; 24] = [
    "get_index_health",
    "reindex",
    "embed_repo",
    "verify_index",
    "repair_index",
    "register_edit",
    "get_minimal_context",
    "get_project_map",
    "get_env_vars",
    "list_projects",
    "call_project_tool",
    "get_git_churn",
    "get_risk_hotspots",
    "get_dead_code",
    "scan_security",
    "detect_antipatterns",
    "scan_code_smells",
    "detect_ast_clones",
    "taint_analysis",
    "generate_sbom",
    "get_artifacts",
    "plan_batch_change",
    "get_complexity_report",
    "check_rename",
];

/// Append the whole core/projects/git family to the registry.
pub fn register(registry: &mut ToolRegistry) {
    // core.ts
    registry.register(Box::new(GetIndexHealthTool));
    registry.register(Box::new(ReindexTool));
    registry.register(Box::new(EmbedRepoTool));
    registry.register(Box::new(VerifyIndexTool));
    registry.register(Box::new(RepairIndexTool));
    registry.register(Box::new(RegisterEditTool));
    registry.register(Box::new(GetMinimalContextTool));
    registry.register(Box::new(GetProjectMapTool));
    registry.register(Box::new(GetEnvVarsTool));
    // projects.ts
    registry.register(Box::new(ListProjectsTool));
    registry.register(Box::new(CallProjectTool));
    // git.ts
    registry.register(Box::new(GetGitChurnTool));
    registry.register(Box::new(GetRiskHotspotsTool));
    registry.register(Box::new(GetDeadCodeTool));
    registry.register(Box::new(ScanSecurityTool));
    registry.register(Box::new(DetectAntipatternsTool));
    registry.register(Box::new(ScanCodeSmellsTool));
    registry.register(Box::new(DetectAstClonesTool));
    registry.register(Box::new(TaintAnalysisTool));
    registry.register(Box::new(GenerateSbomTool));
    registry.register(Box::new(GetArtifactsTool));
    registry.register(Box::new(PlanBatchChangeTool));
    registry.register(Box::new(GetComplexityReportTool));
    registry.register(Box::new(CheckRenameTool));
}
