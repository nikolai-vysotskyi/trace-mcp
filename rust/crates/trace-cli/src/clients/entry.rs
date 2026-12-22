// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Expected MCP server entry shapes and per-format drift comparison.
//!
//! Mirrors `buildExpectedEntry()`, `buildExpectedOpenCodeEntry()` and the
//! per-client matcher/pinpoint functions in `src/init/mcp-client.ts`.
//! Matchers operate on already-parsed values (or raw TOML for Codex) so the
//! same logic backs both status grading and the write path's
//! `already_configured` checks.

use std::path::Path;

use jsonc_parser::cst::CstInputValue;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::jsonc::ordered_object;
use super::paths::{codex_content_has_key, codex_header_matches, effective_scope, ClientEnv};
use super::{ClientId, McpScope, LEGACY_MCP_KEY, MCP_KEY};

/// Standard `mcpServers.trace` entry (`{command, args, cwd?}`, plus
/// `type: "stdio"` for Factory Droid).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<std::collections::BTreeMap<String, String>>,
    #[serde(rename = "alwaysLoad", skip_serializing_if = "Option::is_none")]
    pub always_load: Option<bool>,
}

impl McpServerEntry {
    /// Serialize to a `serde_json::Value` preserving the field order above.
    pub fn to_value(&self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(kind) = &self.kind {
            map.insert("type".into(), json!(kind));
        }
        map.insert("command".into(), json!(self.command));
        map.insert("args".into(), json!(self.args));
        if let Some(cwd) = &self.cwd {
            map.insert("cwd".into(), json!(cwd));
        }
        if let Some(env) = &self.env {
            map.insert("env".into(), json!(env));
        }
        if let Some(always_load) = self.always_load {
            map.insert("alwaysLoad".into(), json!(always_load));
        }
        Value::Object(map)
    }

    /// Ordered CST input for comment-preserving JSONC writes.
    pub fn to_cst_input(&self) -> CstInputValue {
        let mut fields: Vec<(&str, Value)> = Vec::new();
        if let Some(kind) = &self.kind {
            fields.push(("type", json!(kind)));
        }
        fields.push(("command", json!(self.command)));
        fields.push(("args", json!(self.args)));
        if let Some(cwd) = &self.cwd {
            fields.push(("cwd", json!(cwd)));
        }
        if let Some(env) = &self.env {
            fields.push(("env", json!(env)));
        }
        ordered_object(fields)
    }
}

/// Build the entry `init` would write for `client` at `scope`.
///
/// Global registrations deliberately carry no `cwd` (TRA-501); project scope
/// adds `cwd = projectRoot` except for `claude-code` / `claw-code` (they read
/// project config from the project root and already run there). Always-global
/// clients ignore project scope (`effective_scope`).
pub fn build_expected_entry(
    env: &ClientEnv,
    client: ClientId,
    project_root: &Path,
    scope: McpScope,
) -> McpServerEntry {
    let launcher = env.launcher_path().to_string_lossy().to_string();
    let effective = effective_scope(client, scope);
    let cwd = if effective == McpScope::Project
        && client != ClientId::ClaudeCode
        && client != ClientId::ClawCode
    {
        Some(project_root.to_string_lossy().to_string())
    } else {
        None
    };
    McpServerEntry {
        kind: if client == ClientId::FactoryDroid {
            Some("stdio".to_string())
        } else {
            None
        },
        command: launcher,
        args: vec!["serve".to_string()],
        cwd,
        env: None,
        // `alwaysLoad` is never written anymore (GH #354); a stale `true`
        // left by an older init is flagged as drift and removed on rewrite.
        always_load: None,
    }
}

/// OpenCode's `mcp.trace` entry. `command` is the launcher + "serve";
/// `type` is `"local"` and `enabled` defaults to true. Expected entries carry
/// no `cwd` even in project scope (matches TS).
pub fn build_expected_opencode_entry(env: &ClientEnv) -> Value {
    let launcher = env.launcher_path().to_string_lossy().to_string();
    let mut map = serde_json::Map::new();
    map.insert("type".into(), json!("local"));
    map.insert("command".into(), json!([launcher, "serve"]));
    map.insert("enabled".into(), json!(true));
    Value::Object(map)
}

pub fn build_expected_opencode_cst(env: &ClientEnv) -> CstInputValue {
    let launcher = env.launcher_path().to_string_lossy().to_string();
    ordered_object(vec![
        ("type", json!("local")),
        ("command", json!([launcher, "serve"])),
        ("enabled", json!(true)),
    ])
}

/// Hermes YAML entry (adds Hermes' own boot-time defaults).
pub fn build_hermes_entry(
    env: &ClientEnv,
    client: ClientId,
    project_root: &Path,
    scope: McpScope,
) -> (McpServerEntry, u64, u64) {
    let entry = build_expected_entry(env, client, project_root, scope);
    (entry, 180, 120)
}

// ---------------------------------------------------------------------------
// Shared comparison helpers (JS semantics)
// ---------------------------------------------------------------------------

fn is_object(value: &Value) -> bool {
    value.is_object()
}

fn js_value_equal(a: &Value, b: &Value) -> bool {
    // JSON.stringify equality: key order matters in JS, but our expected
    // objects never carry env; serde_json::Value's map order is sorted, so
    // object equality is fine for our shapes.
    a == b
}

fn args_equal(current: Option<&Value>, expected: &[String]) -> bool {
    match current {
        None | Some(Value::Null) => expected.is_empty(),
        Some(Value::Array(items)) => {
            if items.len() != expected.len() {
                return false;
            }
            items.iter().zip(expected).all(|(item, exp)| match item {
                Value::String(s) => s == exp,
                _ => false,
            })
        }
        _ => false,
    }
}

fn cwd_equal(current: Option<&Value>, expected: Option<&str>) -> bool {
    let current = match current {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return false,
    };
    current == expected
}

fn env_equal(current: Option<&Value>, expected: Option<&Value>) -> bool {
    let cur = current.filter(|v| !v.is_null());
    let exp = expected.filter(|v| !v.is_null());
    if cur.is_none() && exp.is_none() {
        return true;
    }
    match (cur, exp) {
        (None, None) => true,
        (Some(c), Some(e)) => js_value_equal(c, e),
        (Some(c), None) => match c {
            Value::Object(map) => map.is_empty(),
            _ => false,
        },
        (None, Some(e)) => match e {
            Value::Object(map) => map.is_empty(),
            _ => false,
        },
    }
}

fn always_load_equal(current: Option<&Value>) -> bool {
    match current {
        None | Some(Value::Null) | Some(Value::Bool(false)) => true,
        Some(Value::Bool(true)) => false,
        // Any other truthy/falsy value compares `!== false` in TS.
        Some(_) => false,
    }
}

fn has_legacy(server_object: Option<&Value>) -> bool {
    server_object
        .and_then(|s| s.as_object())
        .is_some_and(|obj| obj.contains_key(LEGACY_MCP_KEY))
}

fn server_current(servers: Option<&Value>) -> Option<&Value> {
    servers
        .and_then(|s| s.as_object())
        .and_then(|obj| obj.get(MCP_KEY))
        .filter(|v| v.is_object())
}

// ---------------------------------------------------------------------------
// Standard JSON `mcpServers` (claude-code, claude-desktop, cursor, …)
// ---------------------------------------------------------------------------

pub fn entry_matches(content: &Value, expected: &McpServerEntry) -> bool {
    let servers = content.get("mcpServers");
    if has_legacy(servers) {
        return false;
    }
    let Some(current) = server_current(servers) else {
        return false;
    };
    let obj = current.as_object().expect("object checked");
    if obj.get("command").and_then(Value::as_str) != Some(expected.command.as_str()) {
        return false;
    }
    if !args_equal(obj.get("args"), &expected.args) {
        return false;
    }
    if !cwd_equal(obj.get("cwd"), expected.cwd.as_deref()) {
        return false;
    }
    if !env_equal(
        obj.get("env"),
        expected.env.as_ref().map(|env| json!(env)).as_ref(),
    ) {
        return false;
    }
    if !always_load_equal(obj.get("alwaysLoad")) {
        return false;
    }
    true
}

/// Pinpoint the drifted field (`staleReason`) for standard `mcpServers` JSON.
pub fn pinpoint_entry_drift(content: &Value, expected: &McpServerEntry) -> &'static str {
    let servers = content.get("mcpServers");
    let current = servers
        .and_then(|s| s.as_object())
        .and_then(|obj| obj.get(MCP_KEY));
    let Some(current) = current.filter(|v| v.is_object()) else {
        return if has_legacy(servers) {
            "legacy-key"
        } else {
            "entry-missing"
        };
    };
    if has_legacy(servers) {
        return "legacy-key";
    }
    let obj = current.as_object().expect("object");
    if obj.get("command").and_then(Value::as_str) != Some(expected.command.as_str()) {
        return "command";
    }
    if !args_equal(obj.get("args"), &expected.args) {
        return "args";
    }
    if !cwd_equal(obj.get("cwd"), expected.cwd.as_deref()) {
        return "cwd";
    }
    if !env_equal(
        obj.get("env"),
        expected.env.as_ref().map(|env| json!(env)).as_ref(),
    ) {
        return "env";
    }
    if !always_load_equal(obj.get("alwaysLoad")) {
        return "alwaysLoad";
    }
    "fields"
}

// ---------------------------------------------------------------------------
// Factory Droid (standard JSON + `type: "stdio"`)
// ---------------------------------------------------------------------------

pub fn factory_entry_matches(content: &Value, expected: &McpServerEntry) -> bool {
    let servers = content.get("mcpServers");
    if has_legacy(servers) {
        return false;
    }
    let Some(current) = server_current(servers) else {
        return false;
    };
    let obj = current.as_object().expect("object");
    if obj.get("type").and_then(Value::as_str) != Some("stdio") {
        return false;
    }
    if obj.get("command").and_then(Value::as_str) != Some(expected.command.as_str()) {
        return false;
    }
    if !args_equal(obj.get("args"), &expected.args) {
        return false;
    }
    cwd_equal(obj.get("cwd"), expected.cwd.as_deref())
}

// ---------------------------------------------------------------------------
// AMP (`amp.mcpServers` literal top-level key, JSONC)
// ---------------------------------------------------------------------------

pub fn amp_entry_matches(content: &Value, expected: &McpServerEntry) -> bool {
    let servers = content.get("amp.mcpServers");
    if has_legacy(servers) {
        return false;
    }
    let Some(current) = server_current(servers) else {
        return false;
    };
    let obj = current.as_object().expect("object");
    if obj.get("command").and_then(Value::as_str) != Some(expected.command.as_str()) {
        return false;
    }
    if !args_equal(obj.get("args"), &expected.args) {
        return false;
    }
    cwd_equal(obj.get("cwd"), expected.cwd.as_deref())
}

// ---------------------------------------------------------------------------
// Zed (`context_servers`, JSONC, entry stamped `source: "custom"`)
// ---------------------------------------------------------------------------

pub fn zed_entry_matches(content: &Value, expected: &McpServerEntry) -> bool {
    let servers = content.get("context_servers");
    if has_legacy(servers) {
        return false;
    }
    let Some(current) = server_current(servers) else {
        return false;
    };
    let obj = current.as_object().expect("object");
    // `source` deliberately not compared: UI-added entries may lack it.
    if obj.get("command").and_then(Value::as_str) != Some(expected.command.as_str()) {
        return false;
    }
    if !args_equal(obj.get("args"), &expected.args) {
        return false;
    }
    if !cwd_equal(obj.get("cwd"), expected.cwd.as_deref()) {
        return false;
    }
    if !env_equal(
        obj.get("env"),
        expected.env.as_ref().map(|env| json!(env)).as_ref(),
    ) {
        return false;
    }
    always_load_equal(obj.get("alwaysLoad"))
}

pub fn pinpoint_zed_entry_drift(content: &Value, expected: &McpServerEntry) -> &'static str {
    let servers = content.get("context_servers");
    let current = servers
        .and_then(|s| s.as_object())
        .and_then(|obj| obj.get(MCP_KEY));
    let Some(current) = current.filter(|v| v.is_object()) else {
        return if has_legacy(servers) {
            "legacy-key"
        } else {
            "entry-missing"
        };
    };
    if has_legacy(servers) {
        return "legacy-key";
    }
    let obj = current.as_object().expect("object");
    if obj.get("command").and_then(Value::as_str) != Some(expected.command.as_str()) {
        return "command";
    }
    if !args_equal(obj.get("args"), &expected.args) {
        return "args";
    }
    if !cwd_equal(obj.get("cwd"), expected.cwd.as_deref()) {
        return "cwd";
    }
    if !env_equal(
        obj.get("env"),
        expected.env.as_ref().map(|env| json!(env)).as_ref(),
    ) {
        return "env";
    }
    if !always_load_equal(obj.get("alwaysLoad")) {
        return "alwaysLoad";
    }
    "fields"
}

// ---------------------------------------------------------------------------
// OpenCode (`mcp` key, `type: "local"`, `command: string[]`)
// ---------------------------------------------------------------------------

pub fn opencode_entry_matches(content: &Value, expected: &Value) -> bool {
    let mcp = content.get("mcp");
    if has_legacy(mcp) {
        return false;
    }
    let Some(current) = mcp
        .and_then(|m| m.as_object())
        .and_then(|obj| obj.get(MCP_KEY))
        .filter(|v| v.is_object())
    else {
        return false;
    };
    let obj = current.as_object().expect("object");
    let exp = expected.as_object().expect("expected object");
    if obj.get("type").and_then(Value::as_str) != exp.get("type").and_then(Value::as_str) {
        return false;
    }
    let cur_command = match obj.get("command") {
        None | Some(Value::Null) => Value::Array(vec![]),
        Some(value) => value.clone(),
    };
    if !js_value_equal(&cur_command, exp.get("command").unwrap_or(&Value::Null)) {
        return false;
    }
    let cur_enabled = match obj.get("enabled") {
        None | Some(Value::Null) => json!(true),
        Some(value) => value.clone(),
    };
    if cur_enabled != exp.get("enabled").cloned().unwrap_or(json!(true)) {
        return false;
    }
    // Expected has no cwd (even in project scope).
    match obj.get("cwd") {
        None | Some(Value::Null) => true,
        Some(_) => false,
    }
}

pub fn pinpoint_opencode_entry_drift(content: &Value, expected: &Value) -> &'static str {
    let mcp = content.get("mcp");
    let current = mcp
        .and_then(|m| m.as_object())
        .and_then(|obj| obj.get(MCP_KEY));
    let Some(current) = current.filter(|v| v.is_object()) else {
        return if has_legacy(mcp) {
            "legacy-key"
        } else {
            "entry-missing"
        };
    };
    if has_legacy(mcp) {
        return "legacy-key";
    }
    let obj = current.as_object().expect("object");
    let exp = expected.as_object().expect("expected object");
    if obj.get("type").and_then(Value::as_str) != exp.get("type").and_then(Value::as_str) {
        return "type";
    }
    let cur_command = match obj.get("command") {
        None | Some(Value::Null) => Value::Array(vec![]),
        Some(value) => value.clone(),
    };
    if !js_value_equal(&cur_command, exp.get("command").unwrap_or(&Value::Null)) {
        return "command";
    }
    let cur_enabled = match obj.get("enabled") {
        None | Some(Value::Null) => json!(true),
        Some(value) => value.clone(),
    };
    if cur_enabled != exp.get("enabled").cloned().unwrap_or(json!(true)) {
        return "enabled";
    }
    match obj.get("cwd") {
        None | Some(Value::Null) => {}
        Some(_) => return "cwd",
    }
    "fields"
}

// ---------------------------------------------------------------------------
// Hermes YAML (`mcp_servers.<key>`)
// ---------------------------------------------------------------------------

pub fn hermes_entry_matches(content: &Value, expected: &McpServerEntry) -> bool {
    let servers = content.get("mcp_servers");
    if has_legacy(servers) {
        return false;
    }
    let Some(current) = server_current(servers) else {
        return false;
    };
    let obj = current.as_object().expect("object");
    if obj.get("command").and_then(Value::as_str) != Some(expected.command.as_str()) {
        return false;
    }
    if !args_equal(obj.get("args"), &expected.args) {
        return false;
    }
    cwd_equal(obj.get("cwd"), expected.cwd.as_deref())
}

// ---------------------------------------------------------------------------
// Codex TOML (`[mcp_servers.<key>]` + `.env` sub-table)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedCodexEntry {
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub cwd: Option<String>,
    pub env: Option<std::collections::BTreeMap<String, String>>,
}

fn strip_toml_quoted(raw: &str) -> Option<&str> {
    let s = raw.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        Some(&s[1..s.len() - 1])
    } else {
        None
    }
}

/// Parse one TOML string token (`"..."` basic string with escapes, or `'...'`
/// literal string with no escape processing). Returns the decoded value and the
/// remaining text after the closing quote.
fn parse_toml_string(input: &str) -> Option<(String, &str)> {
    let s = input.trim_start();
    let quote = s.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let mut idx = 1usize;
    let mut out = String::new();
    while idx < s.len() {
        let ch = s[idx..].chars().next()?;
        if ch == quote {
            return Some((out, &s[idx + ch.len_utf8()..]));
        }
        if quote == '\'' {
            // Literal strings: no escapes, raw content until the next quote.
            out.push(ch);
            idx += ch.len_utf8();
            continue;
        }
        if ch == '\\' {
            let after = &s[idx + 1..];
            let esc = after.chars().next()?;
            idx += 1 + esc.len_utf8();
            match esc {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'b' => out.push('\u{8}'),
                't' => out.push('\t'),
                'n' => out.push('\n'),
                'f' => out.push('\u{c}'),
                'r' => out.push('\r'),
                'e' => out.push('\u{1b}'),
                'u' | 'U' => {
                    let n = if esc == 'u' { 4 } else { 8 };
                    let hex = s.get(idx..idx + n)?;
                    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                        return None;
                    }
                    let code = u32::from_str_radix(hex, 16).ok()?;
                    out.push(char::from_u32(code)?);
                    idx += n;
                }
                // Unknown escape: treat the value as unparseable so callers do
                // not mistake a truncated/garbled string for a match.
                _ => return None,
            }
            continue;
        }
        out.push(ch);
        idx += ch.len_utf8();
    }
    None
}

fn parse_toml_key_string(line: &str, key: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix(key)?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let (value, _after) = parse_toml_string(rest)?;
    Some(value)
}

fn parse_toml_args(line: &str) -> Option<Vec<String>> {
    let rest = line.trim_start().strip_prefix("args")?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let rest = rest.strip_prefix('[')?;
    let mut items = Vec::new();
    let mut i = 0usize;
    let mut closed = false;
    while i < rest.len() {
        let slice = &rest[i..];
        let trimmed = slice.trim_start();
        i += slice.len() - trimmed.len();
        if i >= rest.len() {
            break;
        }
        let ch = rest[i..].chars().next()?;
        if ch == ']' {
            closed = true;
            break;
        }
        if ch == '#' {
            // TOML line comment: the rest of the line (including any `]`) is
            // not code. Stop scanning without claiming the array closed so a
            // comment can never spin the tokenizer or fabricate items.
            break;
        }
        if ch == ',' {
            i += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            let (value, after) = parse_toml_string(&rest[i..])?;
            items.push(value);
            i = rest.len() - after.len();
        } else {
            // Bare value (non-string): take up to the next comma/bracket/comment.
            let end = rest[i..]
                .find([',', ']', '#'])
                .map(|rel| i + rel)
                .unwrap_or(rest.len());
            let raw = rest[i..end].trim();
            if !raw.is_empty() {
                items.push(raw.to_string());
            }
            i = end;
            continue;
        }
        // Skip whitespace after a quoted token; next separator must be , or ].
        let slice = &rest[i..];
        let trimmed = slice.trim_start();
        i += slice.len() - trimmed.len();
        if i < rest.len() {
            let next = rest[i..].chars().next()?;
            if next == ',' {
                i += 1;
            } else if next == ']' {
                closed = true;
                break;
            } else if next == '#' {
                break;
            } else {
                return None;
            }
        }
    }
    if !closed {
        return None;
    }
    Some(items)
}

/// Parse one `[mcp_servers.<key>]` section from raw TOML, matching TS
/// `parseCodexTomlSection` (a narrowly-scoped line filter, not full TOML).
pub fn parse_codex_toml_section(content: &str, key: &str) -> Option<ParsedCodexEntry> {
    if !codex_content_has_key(content, key) {
        return None;
    }
    let mut entry = ParsedCodexEntry::default();
    #[derive(PartialEq)]
    enum Section {
        None,
        Main,
        Env,
    }
    let mut current = Section::None;
    for raw_line in content.split('\n') {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            if codex_header_matches(line, key) {
                current = if line.contains(".env]") || line.contains(".env ]") {
                    Section::Env
                } else {
                    Section::Main
                };
            } else {
                current = Section::None;
            }
            continue;
        }
        match current {
            Section::Main => {
                if let Some(command) = parse_toml_key_string(line, "command") {
                    entry.command = Some(command);
                    continue;
                }
                if let Some(cwd) = parse_toml_key_string(line, "cwd") {
                    entry.cwd = Some(cwd);
                    continue;
                }
                if let Some(args) = parse_toml_args(line) {
                    entry.args = Some(args);
                }
            }
            Section::Env => {
                // `key = "value"` or `key = 'value'`
                if let Some(eq) = line.find('=') {
                    let k = line[..eq].trim();
                    if !k.is_empty()
                        && k.chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
                    {
                        if let Some(v) = parse_toml_key_string(line, k) {
                            entry
                                .env
                                .get_or_insert_with(Default::default)
                                .insert(k.to_string(), v);
                        }
                    }
                }
            }
            Section::None => {}
        }
    }
    Some(entry)
}

pub fn codex_entry_matches(content: &str, expected: &McpServerEntry) -> bool {
    if codex_content_has_key(content, LEGACY_MCP_KEY) {
        return false;
    }
    let Some(current) = parse_codex_toml_section(content, MCP_KEY) else {
        return false;
    };
    if current.command.as_deref() != Some(expected.command.as_str()) {
        return false;
    }
    let args_ok = current.args.as_deref().unwrap_or(&[]) == expected.args.as_slice();
    if !args_ok {
        return false;
    }
    let cwd_ok = current.cwd.as_deref() == expected.cwd.as_deref();
    if !cwd_ok {
        return false;
    }
    match (&current.env, &expected.env) {
        (None, None) => true,
        (Some(cur), None) => cur.is_empty(),
        (Some(cur), Some(exp)) => json!(cur) == json!(exp),
        (None, Some(exp)) => exp.is_empty(),
    }
}

pub fn pinpoint_codex_entry_drift(content: &str, expected: &McpServerEntry) -> &'static str {
    let current = parse_codex_toml_section(content, MCP_KEY);
    let has_command = current.as_ref().and_then(|c| c.command.as_ref()).is_some();
    if !has_command {
        return if codex_content_has_key(content, LEGACY_MCP_KEY) {
            "legacy-key"
        } else {
            "entry-missing"
        };
    }
    if codex_content_has_key(content, LEGACY_MCP_KEY) {
        return "legacy-key";
    }
    let current = current.expect("checked");
    if current.command.as_deref() != Some(expected.command.as_str()) {
        return "command";
    }
    if current.args.as_deref().unwrap_or(&[]) != expected.args.as_slice() {
        return "args";
    }
    if current.cwd.as_deref() != expected.cwd.as_deref() {
        return "cwd";
    }
    let env_ok = match (&current.env, &expected.env) {
        (None, None) => true,
        (Some(cur), None) => cur.is_empty(),
        (Some(cur), Some(exp)) => json!(cur) == json!(exp),
        (None, Some(exp)) => exp.is_empty(),
    };
    if !env_ok {
        return "env";
    }
    "fields"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::paths::Platform;

    #[test]
    fn standard_entry_shape_and_cwd_rules() {
        let env = ClientEnv::new("/Users/tester", "/work/project", Platform::Darwin);
        let root = Path::new("/work/project");
        let global = build_expected_entry(&env, ClientId::Cursor, root, McpScope::Global);
        assert_eq!(global.command, "/Users/tester/.trace/bin/trace");
        assert_eq!(global.args, vec!["serve".to_string()]);
        assert_eq!(global.cwd, None);
        assert_eq!(global.kind, None);

        let project = build_expected_entry(&env, ClientId::Cursor, root, McpScope::Project);
        assert_eq!(project.cwd.as_deref(), Some("/work/project"));

        let claude_project =
            build_expected_entry(&env, ClientId::ClaudeCode, root, McpScope::Project);
        assert_eq!(
            claude_project.cwd, None,
            "claude-code reads project config itself"
        );

        let desktop_project =
            build_expected_entry(&env, ClientId::ClaudeDesktop, root, McpScope::Project);
        assert_eq!(desktop_project.cwd, None, "claude-desktop is always global");

        let factory = build_expected_entry(&env, ClientId::FactoryDroid, root, McpScope::Global);
        assert_eq!(factory.kind.as_deref(), Some("stdio"));
    }

    #[test]
    fn opencode_entry_has_no_cwd_even_in_project_scope() {
        let env = ClientEnv::new("/home/t", "/p", Platform::Linux);
        let entry = build_expected_opencode_entry(&env);
        assert_eq!(entry["type"], "local");
        assert_eq!(entry["command"][0], "/home/t/.trace/bin/trace");
        assert_eq!(entry["command"][1], "serve");
        assert_eq!(entry["enabled"], true);
        assert!(entry.get("cwd").is_none());
    }

    #[test]
    fn standard_matcher_detects_drift_reasons() {
        let env = ClientEnv::new("/h", "/p", Platform::Linux);
        let expected =
            build_expected_entry(&env, ClientId::Cursor, Path::new("/p"), McpScope::Global);
        let good = json!({"mcpServers": {"trace": expected.to_value()}});
        assert!(entry_matches(&good, &expected));
        assert_eq!(pinpoint_entry_drift(&good, &expected), "fields");

        let legacy =
            json!({"mcpServers": {"trace": expected.to_value(), "trace-mcp": {"command": "x"}}});
        assert!(!entry_matches(&legacy, &expected));
        assert_eq!(pinpoint_entry_drift(&legacy, &expected), "legacy-key");

        let mut drifted = expected.clone();
        drifted.command = "/old/trace".into();
        let content = json!({"mcpServers": {"trace": drifted.to_value()}});
        assert_eq!(pinpoint_entry_drift(&content, &expected), "command");

        let mut with_load = expected.to_value();
        with_load["alwaysLoad"] = json!(true);
        let content = json!({"mcpServers": {"trace": with_load}});
        assert!(!entry_matches(&content, &expected));
        assert_eq!(pinpoint_entry_drift(&content, &expected), "alwaysLoad");

        let missing = json!({"mcpServers": {}});
        assert_eq!(pinpoint_entry_drift(&missing, &expected), "entry-missing");
    }

    #[test]
    fn codex_section_parser_and_matcher() {
        let env = ClientEnv::new("/h", "/p", Platform::Linux);
        let expected =
            build_expected_entry(&env, ClientId::Codex, Path::new("/p"), McpScope::Project);
        let content = "[mcp_servers.trace]\ncommand = \"/h/.trace/bin/trace\"\nargs = [\"serve\"]\ncwd = \"/p\"\n[mcp_servers.trace.env]\nFOO = \"bar\"\n";
        let parsed = parse_codex_toml_section(content, "trace").unwrap();
        assert_eq!(parsed.command.as_deref(), Some("/h/.trace/bin/trace"));
        assert_eq!(parsed.args, Some(vec!["serve".to_string()]));
        assert_eq!(parsed.cwd.as_deref(), Some("/p"));
        assert_eq!(
            parsed.env.as_ref().unwrap().get("FOO").map(String::as_str),
            Some("bar")
        );
        // expected has no env, so this is drift on env
        assert!(!codex_entry_matches(content, &expected));
        assert_eq!(pinpoint_codex_entry_drift(content, &expected), "env");

        let no_env = "[mcp_servers.trace]\ncommand = \"/h/.trace/bin/trace\"\nargs = [\"serve\"]\ncwd = \"/p\"\n";
        assert!(codex_entry_matches(no_env, &expected));
        let legacy = format!("{no_env}\n[mcp_servers.trace-mcp]\ncommand = \"x\"\n");
        assert_eq!(pinpoint_codex_entry_drift(&legacy, &expected), "legacy-key");
    }
    #[test]
    fn codex_toml_round_trips_escaped_windows_paths_and_quotes() {
        let command = r"C:\Users\Test\trace.exe".to_string();
        let cwd = r"C:\work\project".to_string();
        let entry = McpServerEntry {
            kind: None,
            command: command.clone(),
            args: vec!["serve".into(), "a,b".into(), "say \"hi\"".into()],
            cwd: Some(cwd.clone()),
            env: None,
            always_load: None,
        };
        // New-file fallback writer escapes backslashes/quotes.
        let rendered = crate::clients::toml::render_codex_toml(None, &entry);
        assert!(rendered.contains("\\\\"), "{rendered}");
        // The parser must decode basic-string escapes so matching succeeds and
        // status/update do not loop forever reporting stale/created.
        let parsed = parse_codex_toml_section(&rendered, MCP_KEY).unwrap();
        assert_eq!(parsed.command.as_deref(), Some(command.as_str()));
        assert_eq!(parsed.cwd.as_deref(), Some(cwd.as_str()));
        assert_eq!(
            parsed.args,
            Some(vec![
                "serve".to_string(),
                "a,b".to_string(),
                "say \"hi\"".to_string()
            ])
        );
        assert!(codex_entry_matches(&rendered, &entry));
        assert_eq!(pinpoint_codex_entry_drift(&rendered, &entry), "fields");

        // Literal (single-quoted) strings keep raw backslashes.
        let literal = r#"[mcp_servers.trace]
command = 'C:\raw\trace.exe'
args = ["serve"]
"#;
        let parsed_literal = parse_codex_toml_section(literal, "trace").unwrap();
        assert_eq!(parsed_literal.command.as_deref(), Some(r"C:\raw\trace.exe"));

        // Escaped quotes inside basic strings do not truncate the value.
        let quoted = r#"[mcp_servers.trace]
command = "C:\\path\\\"quoted\\\"\\trace.exe"
args = ["serve"]
"#;
        let parsed_quoted = parse_codex_toml_section(quoted, "trace").unwrap();
        assert_eq!(
            parsed_quoted.command.as_deref(),
            Some(r#"C:\path\"quoted\"\trace.exe"#)
        );
    }

    #[test]
    fn parse_codex_args_handles_comments_without_hanging() {
        // Comment at the very top of the array body: the tokenizer must stop,
        // not re-enter the bare-value branch with an unchanged index.
        let top_comment =
            "[mcp_servers.trace]\ncommand = \"/x\"\nargs = [ # comment before closing bracket ]\n";
        let parsed = parse_codex_toml_section(top_comment, "trace").unwrap();
        assert_eq!(parsed.command.as_deref(), Some("/x"));
        assert!(parsed.args.is_none());

        // Comment after a comma in a multiline array (line-based parser leaves
        // the array unclosed on this line): no hang, args ignored.
        let comma_comment =
            "[mcp_servers.trace]\ncommand = \"/x\"\nargs = [\"serve\", # comment\n]\n";
        let parsed = parse_codex_toml_section(comma_comment, "trace").unwrap();
        assert_eq!(parsed.command.as_deref(), Some("/x"));
        assert!(parsed.args.is_none());

        // Trailing comment after a complete array still parses the args.
        let trailing = "[mcp_servers.trace]\ncommand = \"/x\"\nargs = [\"serve\"] # trailing\n";
        let parsed = parse_codex_toml_section(trailing, "trace").unwrap();
        assert_eq!(parsed.args, Some(vec!["serve".to_string()]));
    }

    #[test]
    fn opencode_enabled_null_defaults_to_true() {
        let env = ClientEnv::new("/h", "/p", Platform::Linux);
        let expected = build_expected_opencode_entry(&env);
        let content = json!({
            "mcp": {"trace": {"type": "local", "command": [env.launcher_path().to_string_lossy(), "serve"], "enabled": null}}
        });
        assert!(opencode_entry_matches(&content, &expected));
        assert_eq!(pinpoint_opencode_entry_drift(&content, &expected), "fields");
        let false_content = json!({
            "mcp": {"trace": {"type": "local", "command": [env.launcher_path().to_string_lossy(), "serve"], "enabled": false}}
        });
        assert!(!opencode_entry_matches(&false_content, &expected));
        assert_eq!(
            pinpoint_opencode_entry_drift(&false_content, &expected),
            "enabled"
        );
    }
}
