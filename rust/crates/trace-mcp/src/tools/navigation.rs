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
mod common;
mod context_bundle;
mod hierarchy;
mod impact;
mod outline;
mod related;
mod resolve;
mod store;
mod symbol;
mod task_context;

pub use changed_symbols::GetChangedSymbolsTool;
pub use context_bundle::GetContextBundleTool;
pub use hierarchy::{GetImplementationsTool, GetTypeHierarchyTool};
pub use impact::GetChangeImpactTool;
pub use outline::GetOutlineTool;
pub use related::GetRelatedSymbolsTool;
pub use symbol::GetSymbolTool;
pub use task_context::GetTaskContextTool;

use serde_json::Value;

/// Batch sub-result output shaping shared with the MCP batch dispatcher.
pub(crate) fn compact_batch_result(tool: &str, payload: Value) -> Value {
    common::compact_batch_result(tool, payload)
}
