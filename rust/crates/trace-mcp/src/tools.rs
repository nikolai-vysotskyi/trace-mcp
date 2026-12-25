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

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// Fast non-cryptographic string hasher (multiply-xor over 8-byte chunks with
/// an avalanche finalizer) for in-process tool-name lookup tables. Hash tables
/// using it never iterate in hash order for protocol output.
#[derive(Default)]
pub(crate) struct FastHasher(u64);

pub(crate) type FastBuildHasher = BuildHasherDefault<FastHasher>;

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        const K: u64 = 0x517cc1b727220a95;
        let mut hash = self.0 ^ K;
        let (chunks, rem) = bytes.as_chunks::<8>();
        for chunk in chunks {
            hash = (hash ^ u64::from_le_bytes(*chunk)).wrapping_mul(K);
        }
        if !rem.is_empty() {
            let mut tail = [0u8; 8];
            tail[..rem.len()].copy_from_slice(rem);
            hash = (hash ^ u64::from_le_bytes(tail)).wrapping_mul(K);
        }
        self.0 = hash ^ (bytes.len() as u64).wrapping_mul(K);
    }

    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51afd7ed558ccd);
        h ^= h >> 29;
        h
    }
}

use serde_json::{Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

pub mod family_analysis;
pub mod family_core;
pub mod navigation;
pub mod search;
pub(crate) mod verdict;
pub use search::SearchTool;
pub mod verify_patch;

pub use navigation::{
    GetChangeImpactTool, GetChangedSymbolsTool, GetContextBundleTool, GetFeatureContextTool,
    GetImplementationsTool, GetOutlineTool, GetRelatedSymbolsTool, GetSymbolTool,
    GetTaskContextTool, GetTypeHierarchyTool, SuggestQueriesTool,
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
    /// Optional error payload for a failed `call`. Tools that publish a
    /// retrieval verdict return the same `{"error":{"code","message"}}` body
    /// plus `_meta` here; returning `None` keeps the default error text path.
    fn error_payload(&self, _ctx: &ToolContext, _args: &Value, _err: &TraceError) -> Option<Value> {
        None
    }
    /// Optional plain-text payload: when `Some`, the MCP server writes the
    /// string directly into `content[0].text` instead of JSON-encoding the
    /// returned `Value` (used by `get_task_context` pack model view).
    fn text_payload(&self, _payload: &Value) -> Option<String> {
        None
    }
    /// Whether `output_format: "toon"` is encoded by the server for this tool.
    fn supports_toon(&self) -> bool {
        false
    }
    /// Payload variant encoded for the TOON candidate of `output_format: "auto"`.
    /// Tools whose JSON path adds presentation-only keys that TS's TOON encoder
    /// never sees (e.g. `search` `_hints`) return that hintless variant here;
    /// `None` means the main payload is encoded for both candidates.
    fn auto_toon_payload(&self, _payload: &Value) -> Option<Value> {
        None
    }
}

/// A registered tool plus lazily cached, immutable metadata.
///
/// Registration stays cheap (no schemas are parsed until the session first
/// asks for `tools/list` or `load_tools`), while repeated list requests reuse
/// the same metadata instead of re-running `input_schema()`/`annotations()`.
pub(crate) struct RegisteredTool {
    tool: Box<dyn Tool>,
    name: &'static str,
    description: &'static str,
    supports_toon: bool,
    schema: OnceLock<Value>,
    annotations: OnceLock<Value>,
    entry: OnceLock<Value>,
    /// Serialized `tools/list` entry so sessions can assemble the list payload
    /// directly without cloning the `Value` DOM. Builtin metadata is shared
    /// process-wide, so this is serialized once per process.
    entry_json: OnceLock<Box<[u8]>>,
}

impl RegisteredTool {
    fn new(tool: Box<dyn Tool>) -> Self {
        let name = tool.name();
        let description = tool.description();
        let supports_toon = tool.supports_toon();
        Self {
            tool,
            name,
            description,
            supports_toon,
            schema: OnceLock::new(),
            annotations: OnceLock::new(),
            entry: OnceLock::new(),
            entry_json: OnceLock::new(),
        }
    }

    fn schema(&self) -> &Value {
        self.schema.get_or_init(|| self.tool.input_schema())
    }

    fn annotations(&self) -> &Value {
        self.annotations.get_or_init(|| {
            self.tool
                .annotations()
                .unwrap_or_else(|| crate::annotations::annotations_for(self.name))
        })
    }

    /// One `tools/list` entry: metadata, annotations and the always-load stamp.
    fn entry(&self) -> &Value {
        self.entry.get_or_init(|| {
            let mut entry = Map::new();
            entry.insert("name".into(), Value::String(self.name.to_string()));
            entry.insert(
                "description".into(),
                Value::String(self.description.to_string()),
            );
            entry.insert("inputSchema".into(), self.schema().clone());
            entry.insert("annotations".into(), self.annotations().clone());
            if crate::presets::is_always_load_tool(self.name) {
                let mut meta = Map::with_capacity(1);
                meta.insert("anthropic/alwaysLoad".into(), Value::Bool(true));
                entry.insert("_meta".into(), Value::Object(meta));
            }
            Value::Object(entry)
        })
    }

    /// Serialized `tools/list` entry (same bytes/order as `entry().to_string()`).
    fn entry_json(&self) -> &[u8] {
        self.entry_json
            .get_or_init(|| {
                serde_json::to_vec(self.entry())
                    .expect("serialize tools/list entry")
                    .into_boxed_slice()
            })
            .as_ref()
    }

    /// Whether `output_format: "toon"` is encoded by the server for this tool.
    pub(crate) fn supports_toon_flag(&self) -> bool {
        self.supports_toon
    }

    /// Invoke the underlying tool handler directly (server already validated
    /// `args` shape and looked this entry up).
    pub(crate) fn call_tool(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        self.tool.call(ctx, args)
    }

    /// Optional verdict-bearing error payload for a failed call.
    pub(crate) fn error_payload(
        &self,
        ctx: &ToolContext,
        args: &Value,
        err: &TraceError,
    ) -> Option<Value> {
        self.tool.error_payload(ctx, args, err)
    }

    /// Plain-text wire override for payloads the tool wants emitted raw.
    pub(crate) fn text_payload(&self, payload: &Value) -> Option<String> {
        self.tool.text_payload(payload)
    }

    /// TOON candidate payload for `output_format: "auto"` (defaults to `payload`).
    pub(crate) fn auto_toon_payload(&self, payload: &Value) -> Option<Value> {
        self.tool.auto_toon_payload(payload)
    }

    /// `load_tools` entry in its response `tools` array (`input_schema` is
    /// snake_case there, matching TS `runLoadTools`).
    fn descriptor(&self) -> Value {
        let mut descriptor = Map::with_capacity(3);
        descriptor.insert("name".into(), Value::String(self.name.to_string()));
        descriptor.insert(
            "description".into(),
            Value::String(self.description.to_string()),
        );
        descriptor.insert("input_schema".into(), self.schema().clone());
        Value::Object(descriptor)
    }
}

/// Ordered registry of available tools. `tools/list` preserves this order.
///
/// Builtin tool metadata (schemas, annotations, serialized entries) lives in
/// process-wide `Arc`s so every MCP session shares one parsed copy instead of
/// allocating its own schema tree; only custom registrations are per-session.
pub struct ToolRegistry {
    tools: Vec<Arc<RegisteredTool>>,
    index: HashMap<&'static str, usize, FastBuildHasher>,
    names: Vec<&'static str>,
    tools_list_cache: OnceLock<Value>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::with_builtin()
    }
}

impl ToolRegistry {
    fn empty() -> Self {
        Self {
            tools: Vec::new(),
            index: HashMap::default(),
            names: Vec::new(),
            tools_list_cache: OnceLock::new(),
        }
    }

    /// Registry with the tools ported so far. Order is append-only and
    /// preserved by `tools/list`.
    pub fn with_builtin() -> Self {
        static BUILTINS: OnceLock<Vec<Arc<RegisteredTool>>> = OnceLock::new();
        let builtins = BUILTINS.get_or_init(|| {
            let mut source = ToolRegistry::empty();
            for tool in [
                Box::new(GetOutlineTool) as Box<dyn Tool>,
                Box::new(GetSymbolTool),
                Box::new(SearchTool),
                Box::new(GetRelatedSymbolsTool),
                Box::new(GetChangeImpactTool),
                Box::new(GetContextBundleTool),
                Box::new(GetTaskContextTool),
                Box::new(GetChangedSymbolsTool),
                Box::new(GetTypeHierarchyTool),
                Box::new(GetImplementationsTool),
                Box::new(SuggestQueriesTool),
                Box::new(GetFeatureContextTool),
            ] {
                source.register(tool);
            }
            for tool in family_memory::builtin_tools() {
                source.register(tool);
            }
            crate::tools::family_framework::register(&mut source);
            family_core::register(&mut source);
            family_analysis::register(&mut source);
            source.register(Box::new(verify_patch::VerifyPatchTool));
            source.tools
        });
        let mut registry = Self::empty();
        registry.tools.reserve(builtins.len());
        registry.index.reserve(builtins.len());
        registry.names.reserve(builtins.len());
        for registered in builtins {
            registry.push_shared(Arc::clone(registered));
        }
        registry
    }

    fn push_shared(&mut self, registered: Arc<RegisteredTool>) {
        let index = self.tools.len();
        // Preserve first-registration-wins lookup semantics on duplicate names.
        self.index.entry(registered.name).or_insert(index);
        self.names.push(registered.name);
        self.tools.push(registered);
        // Invalidate the cached full list; it is rebuilt lazily on demand.
        self.tools_list_cache = OnceLock::new();
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.push_shared(Arc::new(RegisteredTool::new(tool)));
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.index
            .get(name)
            .map(|&index| self.tools[index].tool.as_ref())
    }

    /// Full registered entry for one lookup (tool handler + metadata flags).
    pub(crate) fn get_registered(&self, name: &str) -> Option<&RegisteredTool> {
        self.index
            .get(name)
            .map(|&index| self.tools[index].as_ref())
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.names.clone()
    }

    /// Borrowed view of registered names (avoids allocating on hot paths).
    pub fn names_slice(&self) -> &[&'static str] {
        &self.names
    }

    /// Whether the named tool encodes `output_format: "toon"`.
    pub fn supports_toon(&self, name: &str) -> bool {
        self.index
            .get(name)
            .map(|&index| self.tools[index].supports_toon)
            .unwrap_or(false)
    }

    /// One `tools/list` entry: metadata, annotations and the always-load stamp.
    pub fn tool_entry(&self, tool: &dyn Tool) -> Value {
        if let Some(&index) = self.index.get(tool.name()) {
            let registered = &self.tools[index];
            if std::ptr::eq(registered.tool.as_ref(), tool) {
                return registered.entry().clone();
            }
        }
        let schema = tool.input_schema();
        let annotations = tool
            .annotations()
            .unwrap_or_else(|| crate::annotations::annotations_for(tool.name()));
        build_tool_entry(tool.name(), tool.description(), schema, annotations)
    }

    /// `tools/list` result payload (all registered tools).
    pub fn tools_list(&self) -> Value {
        self.tools_list_cache
            .get_or_init(|| {
                let tools: Vec<Value> = self
                    .tools
                    .iter()
                    .map(|registered| registered.entry().clone())
                    .collect();
                tools_payload(tools)
            })
            .clone()
    }

    /// `tools/list` result payload filtered to the session's advertised surface.
    pub fn tools_list_filtered(&self, filter: impl Fn(&str) -> bool) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .filter(|registered| filter(registered.name))
            .map(|registered| registered.entry().clone())
            .collect();
        tools_payload(tools)
    }

    /// Write the `tools/list` result payload as JSON bytes directly from each
    /// tool's cached serialized entry, avoiding a per-session `Value` tree.
    pub(crate) fn write_tools_list_filtered_json(
        &self,
        filter: impl Fn(&str) -> bool,
        out: &mut Vec<u8>,
    ) {
        out.extend_from_slice(b"{\"tools\":[");
        let mut first = true;
        for registered in &self.tools {
            if !filter(registered.name) {
                continue;
            }
            if !first {
                out.push(b',');
            }
            first = false;
            out.extend_from_slice(registered.entry_json());
        }
        out.extend_from_slice(b"]}");
    }

    /// `load_tools` entry in its response `tools` array (`input_schema` is
    /// snake_case there, matching TS `runLoadTools`).
    pub fn load_tools_descriptor(&self, name: &str) -> Option<Value> {
        let index = *self.index.get(name)?;
        Some(self.tools[index].descriptor())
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

fn tools_payload(tools: Vec<Value>) -> Value {
    let mut payload = Map::with_capacity(1);
    payload.insert("tools".into(), Value::Array(tools));
    Value::Object(payload)
}

fn build_tool_entry(name: &str, description: &str, schema: Value, annotations: Value) -> Value {
    let mut entry = Map::new();
    entry.insert("name".into(), Value::String(name.to_string()));
    entry.insert("description".into(), Value::String(description.to_string()));
    entry.insert("inputSchema".into(), schema);
    entry.insert("annotations".into(), annotations);
    if crate::presets::is_always_load_tool(name) {
        let mut meta = Map::with_capacity(1);
        meta.insert("anthropic/alwaysLoad".into(), Value::Bool(true));
        entry.insert("_meta".into(), Value::Object(meta));
    }
    Value::Object(entry)
}
