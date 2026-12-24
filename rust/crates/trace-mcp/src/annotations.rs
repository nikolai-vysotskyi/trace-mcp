// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Centralized MCP `ToolAnnotations` for all trace-mcp tools.
//!
//! Ported from `src/server/tool-annotations.ts`. Tools without an override get
//! `DEFAULT_ANNOTATIONS` (read-only, idempotent, closed world).

use serde_json::{json, Value};

/// Pure read from local index / git. No side effects.
pub fn read_only() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

/// Mutates the local index/store but is idempotent.
pub fn index_mutating() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

/// Mutates source files, non-destructive (additive transformations).
pub fn file_writing() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": false,
        "openWorldHint": false,
    })
}

/// Mutates source files, potentially destructive.
pub fn file_destructive() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": true,
        "idempotentHint": false,
        "openWorldHint": false,
    })
}

/// Reads from external runtime data (OTLP traces).
pub fn runtime_read() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": true,
    })
}

/// Destructive index repair (deletes data).
pub fn repair_index() -> Value {
    json!({
        "readOnlyHint": false,
        "destructiveHint": true,
        "idempotentHint": true,
        "openWorldHint": false,
    })
}

/// Default annotations applied to any tool without an override.
pub fn default_annotations() -> Value {
    read_only()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnnotationKind {
    IndexMutating,
    FileWriting,
    FileDestructive,
    OutputWriting,
    RuntimeRead,
    RepairIndex,
    StoreNonIdempotent,
}

fn override_kind(tool_name: &str) -> Option<AnnotationKind> {
    use AnnotationKind::*;
    Some(match tool_name {
        // Refactoring: file-destructive
        "apply_codemod" | "remove_dead_code" => FileDestructive,
        // Refactoring: file-writing (non-destructive)
        "apply_rename" | "apply_move" | "change_signature" | "extract_function"
        | "verify_patch" => FileWriting,
        // Output generation (writes files but doesn't modify source)
        "generate_docs" | "generate_sbom" | "visualize_graph" | "visualize_subproject_topology" => {
            OutputWriting
        }
        // Index / store mutation (idempotent)
        "reindex"
        | "register_edit"
        | "embed_repo"
        | "subproject_add_repo"
        | "subproject_sync"
        | "invalidate_decision"
        | "approve_decision"
        | "reject_decision"
        | "index_sessions"
        | "mine_sessions"
        | "refresh_co_changes"
        | "detect_communities"
        | "snapshot_graph"
        | "pin"
        | "unpin"
        | "consolidate_decisions"
        | "build_decision_clusters"
        | "tune_decision_weights"
        | "regenerate_project_memo" => IndexMutating,
        // Destructive index repair
        "repair_index" => RepairIndex,
        // Store mutation (not idempotent — creates new records)
        "add_decision" | "remember_decision" => StoreNonIdempotent,
        // Runtime intelligence (reads external OTLP data)
        "get_runtime_profile"
        | "get_runtime_call_graph"
        | "get_endpoint_analytics"
        | "get_runtime_deps" => RuntimeRead,
        _ => return None,
    })
}

/// Look up annotations for a given tool name.
pub fn annotations_for(tool_name: &str) -> Value {
    match override_kind(tool_name) {
        None => default_annotations(),
        Some(AnnotationKind::IndexMutating) | Some(AnnotationKind::OutputWriting) => {
            index_mutating()
        }
        Some(AnnotationKind::FileWriting) | Some(AnnotationKind::StoreNonIdempotent) => {
            file_writing()
        }
        Some(AnnotationKind::FileDestructive) => file_destructive(),
        Some(AnnotationKind::RuntimeRead) => runtime_read(),
        Some(AnnotationKind::RepairIndex) => repair_index(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_tools_use_overrides() {
        assert_eq!(annotations_for("apply_codemod")["destructiveHint"], true);
        assert_eq!(annotations_for("apply_codemod")["idempotentHint"], false);
        assert_eq!(annotations_for("reindex")["readOnlyHint"], false);
        assert_eq!(annotations_for("reindex")["idempotentHint"], true);
        assert_eq!(annotations_for("repair_index")["destructiveHint"], true);
        assert_eq!(
            annotations_for("get_runtime_profile")["openWorldHint"],
            true
        );
        assert_eq!(annotations_for("search")["readOnlyHint"], true);
        assert_eq!(annotations_for("get_outline"), default_annotations());
    }
}
