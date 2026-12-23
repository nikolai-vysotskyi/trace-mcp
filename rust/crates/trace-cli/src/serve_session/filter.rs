// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Session-level tool surface: preset + `tools.include` + `tools.exclude`
//! (mirrors `src/server/tool-filter.ts`) plus `load_tools` escalation.
//!
//! The daemon serves one full surface to every session; the proxy filters
//! `tools/list` results and rejects filtered-out `tools/call`s here, at the
//! session boundary. Local fallback uses the same filter shape so the
//! advertised surface matches across a backend swap.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use trace_mcp::presets::{self, ResolvedPreset};

use crate::commands::config::Config;

/// Preset/include/exclude filter, before any `load_tools` escalation.
#[derive(Debug, Clone)]
pub struct ToolFilter {
    preset: ResolvedPreset,
    include: Vec<String>,
    exclude: Vec<String>,
    /// Tools this session escalated into via `load_tools` (TRA-402).
    loaded: Arc<Mutex<HashSet<String>>>,
}

impl ToolFilter {
    pub fn new(preset: ResolvedPreset, include: Vec<String>, exclude: Vec<String>) -> Self {
        Self {
            preset,
            include,
            exclude,
            loaded: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn base_allowed(&self, name: &str) -> bool {
        presets::tool_allowed(name, &self.preset, &self.include, &self.exclude)
    }

    /// Session surface: preset/include/exclude OR a tool loaded through
    /// `load_tools`. `tools.exclude` stays a hard restriction because escalation
    /// never puts excluded names in `loaded`.
    pub fn allowed(&self, name: &str) -> bool {
        if self.base_allowed(name) {
            return true;
        }
        self.loaded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(name)
    }

    /// Hard-excluded by `tools.exclude` (blocks `batch` dispatch too).
    pub fn is_excluded(&self, name: &str) -> bool {
        self.exclude.iter().any(|tool| tool == name)
    }

    pub fn load(&self, names: &[String]) {
        let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        for name in names {
            loaded.insert(name.clone());
        }
    }

    pub fn include(&self) -> &[String] {
        &self.include
    }

    pub fn exclude(&self) -> &[String] {
        &self.exclude
    }
}

pub struct SessionSurface {
    /// Preset name this session reports (unknown names fall back to `minimal`).
    pub preset_name: String,
    pub filter: Arc<ToolFilter>,
}

fn tool_list(config: &Config, key: &str) -> Vec<String> {
    config
        .raw
        .get("tools")
        .and_then(Value::as_object)
        .and_then(|tools| tools.get(key))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Resolve the session's preset and tool filter from config (+ CLI override).
pub fn resolve_surface(config: &Config, preset_override: Option<&str>) -> SessionSurface {
    let requested = preset_override
        .map(str::to_string)
        .or_else(|| config.tools_preset.clone());
    let (preset_name, preset, unknown) = presets::resolve_session_preset(requested.as_deref());
    if let Some(unknown) = unknown {
        eprintln!(
            "trace-mcp (rust): unknown tool preset \"{unknown}\" — using \"{preset_name}\" instead"
        );
    }
    let include = tool_list(config, "include");
    let exclude = tool_list(config, "exclude");
    SessionSurface {
        preset_name,
        filter: Arc::new(ToolFilter::new(preset, include, exclude)),
    }
}

/// `listPresets()` wire shape: `[{ name, toolCount }]` (`"all"` for `full`).
pub fn available_presets() -> Vec<Value> {
    presets::list_presets()
        .into_iter()
        .map(|(name, count)| {
            let tool_count = match count {
                Some(count) => Value::from(count),
                None => Value::String("all".to_string()),
            };
            json!({ "name": name, "toolCount": tool_count })
        })
        .collect()
}

/// JSON-RPC error reply for a filtered-out / excluded tool call.
pub fn method_not_found(id: &Value, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": -32601, "message": message },
    })
}

/// `tools/call` text-content reply with a JSON-stringified payload.
pub fn tool_text_response(id: &Value, payload: &Value) -> Value {
    let text = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": { "content": [{ "type": "text", "text": text }] },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_escalates_and_keeps_exclude_hard() {
        let filter = ToolFilter::new(
            presets::resolve_preset("minimal").unwrap(),
            vec![],
            vec!["get_outline".to_string()],
        );
        assert!(!filter.allowed("get_outline"));
        assert!(filter.allowed("load_tools"));
        assert!(!filter.allowed("get_related_symbols"));
        filter.load(&["get_related_symbols".to_string()]);
        assert!(filter.allowed("get_related_symbols"));
        assert!(filter.is_excluded("get_outline"));
    }
}
