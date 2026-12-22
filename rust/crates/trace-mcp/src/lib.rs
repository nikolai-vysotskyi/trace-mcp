// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP server for trace-mcp (Rust rewrite): JSON-RPC 2.0 over stdio with the
//! `initialize`, `tools/list` and `tools/call` surface.
//!
//! The vertical slice ships three tools (`get_outline`, `get_symbol`,
//! `search`) and exposes extension points for parallel porting:
//! - implement `tools::Tool` and register via `ToolRegistry::register`
//! - add JSON-RPC methods in `server::Server::handle_message`

pub mod annotations;
pub mod instructions;
pub mod presets;
pub mod prompts;
pub mod protocol;
pub mod resources;
pub mod server;
pub mod tools;
pub mod toon;

pub use annotations::annotations_for;
pub use instructions::{
    build_instructions, host_tool_lines, AgentBehavior, ClientProfile, HostToolNames, Verbosity,
};
pub use presets::{
    ResolvedPreset, ALWAYS_LOAD_TOOLS, DEFAULT_PRESET, NAVIGATION_PRIMITIVES, TOOL_PRESETS,
    UNGATED_META_TOOLS,
};
pub use protocol::{
    negotiated_protocol_version, JsonRpcMessage, LATEST_PROTOCOL_VERSION, SERVER_NAME,
    SERVER_TITLE, SERVER_VERSION, SUPPORTED_PROTOCOL_VERSIONS,
};
pub use resources::{list_resource_templates, list_resources, read_resource, STATIC_RESOURCES};
pub use server::{Server, ServerOptions};
pub use tools::{GetOutlineTool, GetSymbolTool, SearchTool, Tool, ToolContext, ToolRegistry};
