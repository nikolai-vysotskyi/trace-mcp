// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Cross-project tools (`src/tools/register/projects.ts`).

use std::path::PathBuf;

use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

use crate::tools::{Tool, ToolContext, ToolRegistry};

use super::helpers::*;
use super::schemas;

#[derive(Debug, Clone)]
struct RegistryEntry {
    root: String,
    name: String,
    db_path: Option<String>,
    entry_type: String,
    last_indexed: Option<Value>,
}

fn registry_path() -> PathBuf {
    trace_core::data_dir().join("registry.json")
}

fn read_registry() -> Vec<RegistryEntry> {
    let Ok(raw) = std::fs::read_to_string(registry_path()) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(projects) = parsed.get("projects").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut entries: Vec<RegistryEntry> = projects
        .iter()
        .map(|(key, value)| {
            let root = value
                .get("root")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| key.clone());
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .map(String::from)
                .unwrap_or_else(|| {
                    std::path::Path::new(&root)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| root.clone())
                });
            let db_path = value
                .get("dbPath")
                .and_then(Value::as_str)
                .map(String::from)
                .filter(|s| !s.is_empty());
            let entry_type = value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("single")
                .to_string();
            let last_indexed = value.get("lastIndexed").cloned();
            RegistryEntry {
                root,
                name,
                db_path,
                entry_type,
                last_indexed,
            }
        })
        .collect();
    entries.sort_by(|a, b| a.root.cmp(&b.root));
    entries
}

// ── list_projects ──────────────────────────────────────────────────────────

pub struct ListProjectsTool;

fn call_list_projects(_ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let _include_subprojects = optional_bool(args, "include_subprojects")?.unwrap_or(false);
    let projects: Vec<Value> = read_registry()
        .into_iter()
        .map(|p| {
            let mut row = Map::new();
            row.insert("root".into(), json!(p.root));
            row.insert("name".into(), json!(p.name));
            row.insert("type".into(), json!(p.entry_type));
            if let Some(last) = p.last_indexed {
                row.insert("lastIndexed".into(), last);
            }
            Value::Object(row)
        })
        .collect();
    let total = projects.len();
    // Note: subproject topology is not indexed yet (no topo store in the Rust
    // slice), so `subprojects` is only emitted when data exists — currently
    // never.
    Ok(json!({ "projects": projects, "total": total }))
}

impl Tool for ListProjectsTool {
    fn name(&self) -> &'static str {
        "list_projects"
    }
    fn description(&self) -> &'static str {
        schemas::list_projects_description()
    }
    fn input_schema(&self) -> Value {
        schemas::list_projects_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::list_projects_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_list_projects(ctx, args)
    }
}

// ── call_project_tool ──────────────────────────────────────────────────────

pub struct CallProjectTool;

fn call_call_project_tool(_ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let project = require_str(args, "project")?;
    check_max_len(project, "project", 1024)?;
    let tool = require_str(args, "tool")?;
    check_max_len(tool, "tool", 128)?;
    let target_args = match args.get("args") {
        None | Some(Value::Null) => json!({}),
        Some(Value::Object(map)) => Value::Object(map.clone()),
        Some(_) => {
            return Err(TraceError::InvalidInput(
                "args must be a JSON object".into(),
            ))
        }
    };

    let entries = read_registry();
    let registered_roots: Vec<String> = entries
        .iter()
        .map(|e| {
            trace_core::normalize_abs(std::path::Path::new(&e.root))
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let resolved_root = trace_core::normalize_abs(std::path::Path::new(project));
    let resolved_str = resolved_root.to_string_lossy().into_owned();

    let Some(entry) = entries
        .iter()
        .find(|e| trace_core::normalize_abs(std::path::Path::new(&e.root)) == resolved_root)
    else {
        let list = if registered_roots.is_empty() {
            "(none)".to_string()
        } else {
            registered_roots.join(", ")
        };
        return Err(TraceError::NotFound(format!(
            "Project not registered with trace-mcp: {project}. Registered roots: {list}"
        )));
    };

    let db_path = entry
        .db_path
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| trace_core::default_db_path(&resolved_root));
    if !db_path.is_file() {
        return Err(TraceError::NotFound(format!(
            "Project is registered but could not be opened (never indexed?): {resolved_str}"
        )));
    }
    let store = Store::open(&db_path).map_err(|_| {
        TraceError::NotFound(format!(
            "Project is registered but could not be opened (never indexed?): {resolved_str}"
        ))
    })?;
    let registry = ToolRegistry::with_builtin();
    if registry.get(tool).is_none() {
        return Err(TraceError::NotFound(format!(
            "Tool \"{tool}\" is not registered on project {resolved_str}."
        )));
    }
    let target_ctx = ToolContext::new(resolved_root, store);
    registry.call(&target_ctx, tool, &target_args)
}

impl Tool for CallProjectTool {
    fn name(&self) -> &'static str {
        "call_project_tool"
    }
    fn description(&self) -> &'static str {
        schemas::call_project_tool_description()
    }
    fn input_schema(&self) -> Value {
        schemas::call_project_tool_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::call_project_tool_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_call_project_tool(ctx, args)
    }
}
