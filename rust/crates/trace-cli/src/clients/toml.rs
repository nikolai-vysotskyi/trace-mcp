// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Codex `config.toml` writer/remover.
//!
//! TS appends/removes a `[mcp_servers.<key>]` section with a line filter
//! (`stripCodexTomlSection`/`writeCodexTomlEntry`), which preserves unrelated
//! TOML verbatim but can leave odd spacing around appended tables. The Rust
//! port uses `toml_edit` so existing comments/formatting are preserved while
//! the `mcp_servers.trace` table is created/updated structurally; on malformed
//! TOML it falls back to the exact line-filter behavior so we never destroy an
//! unparseable user file.

use toml_edit::{Array, DocumentMut, Item, Table, Value};

use super::entry::{parse_codex_toml_section, McpServerEntry};
use super::paths::{codex_content_has_key, codex_header_matches};
use super::{LEGACY_MCP_KEY, MCP_KEY};

/// Strip `[mcp_servers.<key>]` (and any `.subtable`) from raw TOML, line-based
/// — the exact narrow filter TS uses. Kept as the fallback for malformed TOML
/// and used by tests.
pub fn strip_codex_toml_section(content: &str, key: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut skipping = false;
    for line in content.split('\n') {
        let trimmed = line.trim();
        if codex_header_matches(trimmed, key) {
            skipping = true;
            continue;
        }
        if skipping && trimmed.starts_with('[') {
            skipping = false;
        }
        if !skipping {
            out.push(line);
        }
    }
    out.join("\n")
}

fn build_codex_section_text(entry: &McpServerEntry) -> String {
    let args = entry
        .args
        .iter()
        .map(|a| format!("\"{}\"", escape_toml_basic(a)))
        .collect::<Vec<_>>()
        .join(", ");
    let mut section: Vec<String> = vec![
        String::new(),
        format!("[mcp_servers.{MCP_KEY}]"),
        format!("command = \"{}\"", escape_toml_basic(&entry.command)),
        format!("args = [{args}]"),
    ];
    if let Some(cwd) = &entry.cwd {
        section.push(format!("cwd = \"{}\"", escape_toml_basic(cwd)));
    }
    if let Some(env) = &entry.env {
        section.push(format!("[mcp_servers.{MCP_KEY}.env]"));
        for (k, v) in env {
            section.push(format!("{k} = \"{}\"", escape_toml_basic(v)));
        }
    }
    format!("{}\n", section.join("\n"))
}

fn escape_toml_basic(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn line_based_write(existing: Option<&str>, entry: &McpServerEntry) -> String {
    let block = build_codex_section_text(entry);
    match existing {
        None => block.trim_start().to_string(),
        Some(existing) => {
            let without = strip_codex_toml_section(
                &strip_codex_toml_section(existing, LEGACY_MCP_KEY),
                MCP_KEY,
            );
            let trimmed = without.trim_end();
            if trimmed.is_empty() {
                block.trim_start().to_string()
            } else {
                format!("{trimmed}\n{block}")
            }
        }
    }
}

/// Render the Codex TOML config with the expected `[mcp_servers.trace]`
/// table, deleting any `trace-mcp` legacy table. Preserves comments and
/// unrelated sections.
pub fn render_codex_toml(existing: Option<&str>, entry: &McpServerEntry) -> String {
    let Some(existing) = existing else {
        return line_based_write(None, entry);
    };
    let Ok(mut doc) = existing.parse::<DocumentMut>() else {
        // Malformed TOML: use the same narrowly-scoped line filter the TS
        // implementation always uses, so the file stays as untouched as
        // possible outside our section.
        return line_based_write(Some(existing), entry);
    };
    // Ensure `mcp_servers` is a table.
    if !doc.get("mcp_servers").is_some_and(|item| item.is_table()) {
        doc["mcp_servers"] = Item::Table(Table::new());
    }
    let Some(servers) = doc.get_mut("mcp_servers").and_then(Item::as_table_mut) else {
        return line_based_write(Some(existing), entry);
    };
    // Remove the legacy key and our existing key (re-inserted below) so the
    // output never has duplicate tables.
    servers.remove(LEGACY_MCP_KEY);
    servers.remove(MCP_KEY);

    let mut table = Table::new();
    table["command"] = toml_edit::value(entry.command.clone());
    let mut args = Array::new();
    for arg in &entry.args {
        args.push(arg.clone());
    }
    table["args"] = toml_edit::value(args);
    if let Some(cwd) = &entry.cwd {
        table["cwd"] = toml_edit::value(cwd.clone());
    }
    if let Some(env) = &entry.env {
        let mut env_table = Table::new();
        for (k, v) in env {
            env_table[k.as_str()] = toml_edit::value(v.clone());
        }
        table["env"] = Item::Table(env_table);
    }
    // `Item::Table(table)` with `table.set_implicit(false)` renders the header.
    let mut item = Item::Table(table);
    if let Some(t) = item.as_table_mut() {
        t.set_implicit(false);
    }
    servers.insert(MCP_KEY, item);
    let rendered = doc.to_string();
    if rendered.ends_with('\n') {
        rendered
    } else {
        format!("{rendered}\n")
    }
}

/// Outcome of removing trace tables from Codex config.
pub struct CodexRemoval {
    pub content: String,
    pub removed: bool,
}

/// Remove `[mcp_servers.trace]` and `[mcp_servers.trace-mcp]` (with any
/// `.env` sub-tables) from existing TOML text.
pub fn remove_codex_toml_entries(existing: &str) -> CodexRemoval {
    let present =
        codex_content_has_key(existing, MCP_KEY) || codex_content_has_key(existing, LEGACY_MCP_KEY);
    if !present {
        return CodexRemoval {
            content: existing.to_string(),
            removed: false,
        };
    }
    if let Ok(mut doc) = existing.parse::<DocumentMut>() {
        let mut removed = false;
        if let Some(servers) = doc.get_mut("mcp_servers").and_then(Item::as_table_mut) {
            for key in [MCP_KEY, LEGACY_MCP_KEY] {
                if servers.remove(key).is_some() {
                    removed = true;
                }
            }
        }
        if removed {
            let mut rendered = doc.to_string();
            if !rendered.ends_with('\n') && !rendered.is_empty() {
                rendered.push('\n');
            }
            return CodexRemoval {
                content: rendered,
                removed: true,
            };
        }
    }
    // Fallback: line filter, matching TS `removeCodexTomlEntries`.
    let stripped =
        strip_codex_toml_section(&strip_codex_toml_section(existing, LEGACY_MCP_KEY), MCP_KEY);
    CodexRemoval {
        content: stripped,
        removed: true,
    }
}

/// Validate that a `[mcp_servers.<key>]` section we rendered parses back.
pub fn rendered_entry_matches(content: &str, entry: &McpServerEntry) -> bool {
    parse_codex_toml_section(content, MCP_KEY)
        .map(|parsed| {
            parsed.command.as_deref() == Some(entry.command.as_str())
                && parsed.args.as_deref().unwrap_or(&[]) == entry.args.as_slice()
                && parsed.cwd.as_deref() == entry.cwd.as_deref()
        })
        .unwrap_or(false)
}

#[allow(dead_code)]
fn _value_type_check(_: &Value) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> McpServerEntry {
        McpServerEntry {
            kind: None,
            command: "/Users/tester/.trace/bin/trace".into(),
            args: vec!["serve".into()],
            cwd: Some("/work/project".into()),
            env: None,
            always_load: None,
        }
    }

    #[test]
    fn creates_comment_preserving_codex_section() {
        let existing =
            "# my codex config\nmodel = \"gpt-5\"\n\n[profiles.dev]\napproval = \"never\"\n";
        let rendered = render_codex_toml(Some(existing), &entry());
        assert!(rendered.contains("# my codex config"), "{rendered}");
        assert!(rendered.contains("model = \"gpt-5\""), "{rendered}");
        assert!(rendered.contains("[profiles.dev]"), "{rendered}");
        assert!(rendered.contains("[mcp_servers.trace]"), "{rendered}");
        assert!(
            rendered.contains("command = \"/Users/tester/.trace/bin/trace\""),
            "{rendered}"
        );
        assert!(rendered.contains("args = [\"serve\"]"), "{rendered}");
        assert!(rendered.contains("cwd = \"/work/project\""), "{rendered}");
        assert!(rendered_entry_matches(&rendered, &entry()));
    }

    #[test]
    fn replaces_legacy_and_existing_sections_without_duplicates() {
        let existing = "[mcp_servers.trace-mcp]\ncommand = \"old\"\n\n[mcp_servers.trace]\ncommand = \"older\"\nargs = []\n\n[other]\nx = 1\n";
        let rendered = render_codex_toml(Some(existing), &entry());
        assert_eq!(
            rendered.matches("[mcp_servers.trace]").count(),
            1,
            "{rendered}"
        );
        assert!(!rendered.contains("trace-mcp"), "{rendered}");
        assert!(rendered.contains("[other]"), "{rendered}");
        assert!(rendered.contains("x = 1"), "{rendered}");
    }

    #[test]
    fn renders_env_subtable() {
        let mut e = entry();
        e.env = Some(
            [("TRACE_MCP_HOME".to_string(), "/tmp/home".to_string())]
                .into_iter()
                .collect(),
        );
        let rendered = render_codex_toml(None, &e);
        assert!(rendered.contains("[mcp_servers.trace.env]"), "{rendered}");
        assert!(
            rendered.contains("TRACE_MCP_HOME = \"/tmp/home\""),
            "{rendered}"
        );
    }

    #[test]
    fn removes_both_sections_preserving_other_content() {
        let existing = "model = \"x\"\n\n[mcp_servers.trace]\ncommand = \"a\"\n\n[mcp_servers.trace.env]\nA = \"b\"\n\n[mcp_servers.trace-mcp]\ncommand = \"c\"\n\n[other]\nkeep = true\n";
        let out = remove_codex_toml_entries(existing);
        assert!(out.removed);
        assert!(
            !out.content.contains("mcp_servers.trace"),
            "{}",
            out.content
        );
        assert!(out.content.contains("model = \"x\""));
        assert!(out.content.contains("[other]"));
        assert!(out.content.contains("keep = true"));
    }

    #[test]
    fn removal_reports_absent() {
        let out = remove_codex_toml_entries("model = \"x\"\n");
        assert!(!out.removed);
        assert_eq!(out.content, "model = \"x\"\n");
    }

    #[test]
    fn malformed_toml_falls_back_to_line_filter() {
        let existing = "not valid = = toml\n[mcp_servers.trace-mcp]\ncommand = \"x\"\n";
        let rendered = render_codex_toml(Some(existing), &entry());
        assert!(rendered.contains("not valid = = toml"));
        assert!(rendered.contains("[mcp_servers.trace]"));
        assert!(!rendered.contains("[mcp_servers.trace-mcp]"));
    }
}
