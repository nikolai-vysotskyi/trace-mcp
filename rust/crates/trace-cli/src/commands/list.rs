// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace list` — list registered projects (human table or JSON).

use std::path::Path;

use trace_core::{Result, TraceError};

use super::paths::Paths;
use super::registry::list_projects;

pub fn run(paths: &Paths, json_output: bool) -> Result<i32> {
    let projects = list_projects(paths);
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&projects)
                .map_err(|e| TraceError::Parse(e.to_string()))?
        );
        return Ok(0);
    }
    if projects.is_empty() {
        println!("No projects registered. Run `trace-mcp add` in a project directory.");
        return Ok(0);
    }
    println!("Registered projects:\n");
    let mut stale_count = 0;
    let mut auto_count = 0;
    for project in &projects {
        let last_indexed = project.last_indexed.as_deref().unwrap_or("never");
        let root_exists = Path::new(&project.root).exists();
        let db_exists = if Path::new(&project.db_path).exists() {
            "ok"
        } else {
            "missing"
        };
        let auto = if project.is_explicit() {
            ""
        } else {
            "  [auto-added on MCP connect]"
        };
        if !project.is_explicit() {
            auto_count += 1;
        }
        let stale = if root_exists {
            ""
        } else {
            "  [STALE — folder deleted]"
        };
        println!("  {}{}{}", project.name, stale, auto);
        println!("    Root: {}", project.root);
        println!("    DB: {db_exists}");
        println!("    Last indexed: {last_indexed}");
        println!();
        if !root_exists {
            stale_count += 1;
        }
    }
    if stale_count > 0 {
        println!(
            "{stale_count} stale entr{} (folder deleted). Clean up with `trace-mcp doctor --fix` or `trace-mcp prune --apply`.",
            if stale_count == 1 { "y" } else { "ies" }
        );
    }
    if auto_count > 0 {
        println!(
            "{auto_count} entr{} added automatically when an MCP client connected from that directory. Drop one with `trace-mcp remove <path>`.",
            if auto_count == 1 { "y was" } else { "ies were" }
        );
    }
    Ok(0)
}
