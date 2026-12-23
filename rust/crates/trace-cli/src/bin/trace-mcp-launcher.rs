// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Native `trace-mcp-launcher`: a stable executable that routes MCP-client
//! invocations to the Rust engine or the TypeScript CLI according to
//! `launcher.env` and environment overrides. Replaces the shell/PowerShell
//! shim when a native build is available, without changing the canonical
//! `$TRACE_MCP_HOME/bin/trace` path.

fn main() {
    std::process::exit(trace_cli::launcher_route::run_from_process());
}
