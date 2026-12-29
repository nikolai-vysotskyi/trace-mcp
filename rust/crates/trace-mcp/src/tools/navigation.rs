// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-C navigation tool family: `get_outline`, `get_symbol`,
//! `get_related_symbols`, `get_change_impact`, `get_context_bundle`,
//! `get_task_context`, `get_changed_symbols`, `get_type_hierarchy` and
//! `get_implementations`.
//!
//! Each tool mirrors the TypeScript wire contract (schemas, camelCase vs
//! snake_case fields, null stripping, hints, freshness/confidence metadata and
//! documented quirks) from `src/tools/register/navigation/` and
//! `src/tools/register/analysis.ts`.

mod changed_symbols;
pub(crate) mod common;
mod context_bundle;
mod feature_context;
mod hierarchy;
mod impact;
mod outline;
mod related;
pub(crate) mod resolve;
mod store;
mod suggest;
mod symbol;
mod task_context;
mod task_pack;

pub use changed_symbols::GetChangedSymbolsTool;
pub use common::{estimate_tokens_calibrated_accurate, estimate_tokens_calibrated_conservative};
pub use context_bundle::GetContextBundleTool;
pub use feature_context::GetFeatureContextTool;
pub use hierarchy::{GetImplementationsTool, GetTypeHierarchyTool};
pub use impact::GetChangeImpactTool;
pub use outline::GetOutlineTool;
pub use related::GetRelatedSymbolsTool;
pub use suggest::SuggestQueriesTool;
pub use symbol::GetSymbolTool;
pub use task_context::GetTaskContextTool;
pub use task_pack::format_pack_for_model;
pub(super) use task_pack::pack_is_restricted_path;
pub(super) use task_pack::{
    pack_is_automation_path, pack_protected_check_kind, pack_protected_check_paths,
};

use serde_json::Value;

/// Batch sub-result output shaping shared with the MCP batch dispatcher and
/// the linked-worktree batch path.
pub fn compact_batch_result(tool: &str, payload: Value) -> Value {
    common::compact_batch_result(tool, payload)
}

/// Compact navigation batch sub-results and drop per-call advisory metadata.
/// Shared by `Server::handle_batch` and the daemon's `try_worktree_batch` so a
/// linked worktree returns the same compact batch payload as a normal session.
pub fn compact_batch_payload(tool: &str, payload: Value) -> Value {
    let mut payload = common::compact_batch_result(tool, payload);
    common::strip_batch_advisory_keys(&mut payload);
    payload
}
