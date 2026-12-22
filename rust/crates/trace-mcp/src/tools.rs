// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP tool implementations for the vertical slice.
//!
//! Every tool mirrors the name, description, input schema and JSON payload
//! shape of its TypeScript counterpart in `src/tools/register/`:
//! - `get_outline` → `getFileOutline` (`src/tools/navigation/navigation.ts`)
//! - `get_symbol`  → `getSymbol`
//! - `search`      → lexical FTS branch of the `search` tool
//!
//! Tools are registered through the `Tool` trait so parallel workers can add
//! one file per tool family without touching the dispatcher.

pub mod family_framework;
pub mod family_memory;

use std::path::PathBuf;

use serde_json::{json, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

pub mod family_analysis;
pub mod family_core;
pub mod navigation;
pub mod search;
pub use search::SearchTool;

pub use navigation::{
    GetChangeImpactTool, GetChangedSymbolsTool, GetContextBundleTool, GetImplementationsTool,
    GetOutlineTool, GetRelatedSymbolsTool, GetSymbolTool, GetTaskContextTool, GetTypeHierarchyTool,
};

/// Shared per-project context passed to tool handlers.
pub struct ToolContext {
    pub project_root: PathBuf,
    pub store: Store,
}

impl ToolContext {
    pub fn new(project_root: impl Into<PathBuf>, store: Store) -> Self {
        Self {
            project_root: trace_core::normalize_abs(&project_root.into()),
            store,
        }
    }
}

/// One MCP tool: metadata + synchronous handler.
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    /// JSON Schema for `tools/call` arguments (`inputSchema` on the wire).
    fn input_schema(&self) -> Value;
    /// Optional MCP `annotations` object emitted in `tools/list` (WP-G owns
    /// global annotation defaults; family workers may supply their own).
    fn annotations(&self) -> Option<Value> {
        None
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value>;
}

/// Ordered registry of available tools. `tools/list` preserves this order.
pub struct ToolRegistry {
    tools: Vec<Box<dyn Tool>>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::with_builtin()
    }
}

impl ToolRegistry {
    /// Registry with the tools ported so far. Order is append-only and
    /// preserved by `tools/list`.
    pub fn with_builtin() -> Self {
        let mut registry = Self {
            tools: vec![
                Box::new(GetOutlineTool),
                Box::new(GetSymbolTool),
                Box::new(SearchTool),
                Box::new(GetRelatedSymbolsTool),
                Box::new(GetChangeImpactTool),
                Box::new(GetContextBundleTool),
                Box::new(GetTaskContextTool),
                Box::new(GetChangedSymbolsTool),
                Box::new(GetTypeHierarchyTool),
                Box::new(GetImplementationsTool),
            ],
        };
        registry.tools.extend(family_memory::builtin_tools());
        crate::tools::family_framework::register(&mut registry);
        family_core::register(&mut registry);
        family_analysis::register(&mut registry);
        registry
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.tools.push(tool);
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .map(|t| t.as_ref())
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.tools.iter().map(|t| t.name()).collect()
    }

    /// `tools/list` result payload.
    pub fn tools_list(&self) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|tool| {
                let mut entry = json!({
                    "name": tool.name(),
                    "description": tool.description(),
                    "inputSchema": tool.input_schema(),
                });
                if let Some(annotations) = tool.annotations() {
                    entry["annotations"] = annotations;
                }
                entry
            })
            .collect();
        json!({ "tools": tools })
    }

    /// Dispatch a `tools/call` invocation to the named tool.
    pub fn call(&self, ctx: &ToolContext, name: &str, args: &Value) -> Result<Value> {
        let tool = self
            .get(name)
            .ok_or_else(|| TraceError::InvalidInput(format!("unknown tool: {name}")))?;
        if !args.is_object() && !args.is_null() {
            return Err(TraceError::InvalidInput(
                "tool arguments must be a JSON object".to_string(),
            ));
        }
        tool.call(ctx, args)
    }
}
