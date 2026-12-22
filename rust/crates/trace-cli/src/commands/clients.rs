// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace clients status|update|disconnect|prompts` — MCP client config
//! inspection and repair mirroring `src/cli/clients.ts` / `src/init/mcp-client.ts`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use trace_core::{normalize_abs, Result, TraceError};

use super::jsonc;
use super::paths::{atomic_write_json, atomic_write_string, raw_home_dir, Paths};
use super::project_root::find_project_root;

pub const ALL_CLIENTS: &[&str] = &[
    "claude-code",
    "claw-code",
    "claude-desktop",
    "cursor",
    "windsurf",
    "continue",
    "junie",
    "codex",
    "amp",
    "factory-droid",
    "hermes",
    "jetbrains-ai",
    "warp",
    "cline",
    "kilocode",
    "antigravity",
    "minimax-code",
    "zed",
    "kimi",
    "opencode",
    "orchestrator",
];

const ALWAYS_GLOBAL: &[&str] = &[
    "claude-desktop",
    "hermes",
    "cline",
    "kilocode",
    "antigravity",
    "minimax-code",
    "kimi",
    "orchestrator",
];

fn pickup_for(client: &str) -> Option<&'static str> {
    match client {
        "claude-code" | "claw-code" | "codex" | "hermes" | "amp" | "factory-droid" | "kimi"
        | "opencode" | "orchestrator" => Some("restart-session"),
        "claude-desktop" | "cursor" | "junie" | "zed" | "minimax-code" => Some("restart-app"),
        "windsurf" | "continue" | "kilocode" | "antigravity" => Some("reload-window"),
        "cline" => Some("hot-reload"),
        _ => None,
    }
}

fn vscode_user_dir() -> Option<PathBuf> {
    let home = raw_home_dir();
    if cfg!(target_os = "macos") {
        Some(
            home.join("Library")
                .join("Application Support")
                .join("Code")
                .join("User"),
        )
    } else if cfg!(target_os = "windows") {
        Some(
            std::env::var_os("APPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join("AppData").join("Roaming"))
                .join("Code")
                .join("User"),
        )
    } else {
        Some(home.join(".config").join("Code").join("User"))
    }
}

fn client_config_path(
    paths: &Paths,
    client: &str,
    project_root: &Path,
    scope: &str,
) -> Option<PathBuf> {
    let home = raw_home_dir();
    let project = scope == "project";
    match client {
        "claude-code" => Some(if project {
            project_root.join(".mcp.json")
        } else {
            home.join(".claude.json")
        }),
        "claw-code" => Some(if project {
            project_root.join(".claw.json")
        } else {
            home.join(".claw").join("settings.json")
        }),
        "claude-desktop" => {
            if cfg!(target_os = "macos") {
                Some(
                    home.join("Library")
                        .join("Application Support")
                        .join("Claude")
                        .join("claude_desktop_config.json"),
                )
            } else if cfg!(target_os = "windows") {
                Some(
                    std::env::var_os("APPDATA")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| home.join("AppData").join("Roaming"))
                        .join("Claude")
                        .join("claude_desktop_config.json"),
                )
            } else {
                None
            }
        }
        "cursor" => Some(if project {
            project_root.join(".cursor").join("mcp.json")
        } else {
            home.join(".cursor").join("mcp.json")
        }),
        "windsurf" => Some(if project {
            project_root.join(".windsurf").join("mcp.json")
        } else {
            home.join(".windsurf").join("mcp.json")
        }),
        "continue" => Some(if project {
            project_root
                .join(".continue")
                .join("mcpServers")
                .join("mcp.json")
        } else {
            home.join(".continue").join("mcpServers").join("mcp.json")
        }),
        "junie" => Some(if project {
            project_root.join(".junie").join("mcp").join("mcp.json")
        } else {
            home.join(".junie").join("mcp").join("mcp.json")
        }),
        "codex" => Some(if project {
            project_root.join(".codex").join("config.toml")
        } else {
            home.join(".codex").join("config.toml")
        }),
        "amp" => {
            let base = if project {
                project_root.join(".amp")
            } else {
                home.join(".config").join("amp")
            };
            let jsonc_path = base.join("settings.jsonc");
            let json_path = base.join("settings.json");
            if jsonc_path.exists() {
                Some(jsonc_path)
            } else {
                Some(json_path)
            }
        }
        "factory-droid" => Some(if project {
            project_root.join(".factory").join("mcp.json")
        } else {
            home.join(".factory").join("mcp.json")
        }),
        "hermes" => {
            let base = std::env::var_os("HERMES_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".hermes"));
            Some(base.join("config.yaml"))
        }
        "cline" => vscode_user_dir().map(|dir| {
            dir.join("globalStorage")
                .join("saoudrizwan.claude-dev")
                .join("settings")
                .join("cline_mcp_settings.json")
        }),
        "kilocode" => vscode_user_dir().map(|dir| {
            dir.join("globalStorage")
                .join("kilocode.kilo-code")
                .join("settings")
                .join("mcp_settings.json")
        }),
        "antigravity" => Some(home.join(".gemini").join("config").join("mcp_config.json")),
        "minimax-code" => {
            let candidates = [
                home.join(".minimax").join("mcp.json"),
                home.join(".minimax").join("mcp").join("mcp.json"),
                home.join(".mavis").join("mcp").join("mcp.json"),
                home.join(".mavis").join("mcp.json"),
            ];
            Some(
                candidates
                    .iter()
                    .find(|p| p.exists())
                    .cloned()
                    .unwrap_or_else(|| candidates[0].clone()),
            )
        }
        "zed" => {
            if project {
                Some(project_root.join(".zed").join("settings.json"))
            } else {
                let xdg = std::env::var("XDG_CONFIG_HOME")
                    .ok()
                    .filter(|s| !s.trim().is_empty());
                let base = xdg
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".config"));
                Some(base.join("zed").join("settings.json"))
            }
        }
        "kimi" => Some(home.join(".kimi").join("mcp.json")),
        "opencode" => {
            if project {
                let jsonc = project_root.join("opencode.jsonc");
                Some(if jsonc.exists() {
                    jsonc
                } else {
                    project_root.join("opencode.json")
                })
            } else {
                let dir = home.join(".config").join("opencode");
                let jsonc = dir.join("opencode.jsonc");
                Some(if jsonc.exists() {
                    jsonc
                } else {
                    dir.join("opencode.json")
                })
            }
        }
        "orchestrator" => Some(home.join(".local").join("bin").join("ao")),
        "jetbrains-ai" | "warp" => None,
        _ => {
            let _ = paths;
            None
        }
    }
}

fn launcher_path(paths: &Paths) -> String {
    let home = std::env::var("TRACE_MCP_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| raw_home_dir().join(".trace"));
    let _ = paths;
    home.join("bin")
        .join("trace")
        .to_string_lossy()
        .into_owned()
}

fn expected_entry(paths: &Paths, client: &str, project_root: &Path, scope: &str) -> Value {
    let launcher = launcher_path(paths);
    let effective_scope = if ALWAYS_GLOBAL.contains(&client) {
        "global"
    } else {
        scope
    };
    let mut obj = Map::new();
    if client == "factory-droid" {
        obj.insert("type".into(), Value::String("stdio".into()));
    }
    let _ = project_root;
    obj.insert("command".into(), Value::String(launcher));
    obj.insert("args".into(), json!(["serve"]));
    if effective_scope == "project" && client != "claude-code" && client != "claw-code" {
        obj.insert(
            "cwd".into(),
            Value::String(project_root.to_string_lossy().into_owned()),
        );
    }
    Value::Object(obj)
}

fn json_array_eq(a: Option<&Value>, b: &Value) -> bool {
    a.map(|v| v == b).unwrap_or(false)
}

fn compare_standard_entry(current: &Value, expected: &Value) -> Option<&'static str> {
    let cur = current.as_object()?;
    let exp = expected.as_object()?;
    if client_field(cur, "command") != exp.get("command") {
        return Some("command");
    }
    let expected_args = exp.get("args").cloned().unwrap_or_else(|| json!([]));
    if !json_array_eq(cur.get("args"), &expected_args) {
        return Some("args");
    }
    let cur_cwd = cur.get("cwd").and_then(Value::as_str);
    let exp_cwd = exp.get("cwd").and_then(Value::as_str);
    if cur_cwd != exp_cwd {
        return Some("cwd");
    }
    if (cur.get("env").is_some() || exp.get("env").is_some())
        && cur.get("env").cloned().unwrap_or(json!({}))
            != exp.get("env").cloned().unwrap_or(json!({}))
    {
        return Some("env");
    }
    if cur
        .get("alwaysLoad")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Some("alwaysLoad");
    }
    if exp.get("type").is_some() && cur.get("type") != exp.get("type") {
        return Some("type");
    }
    None
}

fn client_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    obj.get(key)
}

fn read_servers(config_path: &Path, kind: &str) -> Option<Map<String, Value>> {
    let raw = fs::read_to_string(config_path).ok()?;
    match kind {
        "amp" => {
            let Value::Object(obj) = jsonc::parse_value(&raw).ok()? else {
                return None;
            };
            obj.get("amp.mcpServers")
                .and_then(Value::as_object)
                .cloned()
        }
        "zed" => {
            let Value::Object(obj) = jsonc::parse_value(&raw).ok()? else {
                return None;
            };
            obj.get("context_servers")
                .and_then(Value::as_object)
                .cloned()
        }
        "opencode" => {
            let Value::Object(obj) = jsonc::parse_value(&raw).ok()? else {
                return None;
            };
            obj.get("mcp").and_then(Value::as_object).cloned()
        }
        _ => {
            let Value::Object(obj) = jsonc::parse_value(&raw).ok()? else {
                return None;
            };
            obj.get("mcpServers").and_then(Value::as_object).cloned()
        }
    }
}

fn detect_codex(config_path: &Path, expected: &Value) -> (&'static str, Option<&'static str>) {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return ("missing", None);
    };
    let has_trace = raw.contains("[mcp_servers.trace]") || raw.contains("[mcp_servers.\"trace\"]");
    let has_legacy =
        raw.contains("[mcp_servers.trace-mcp]") || raw.contains("[mcp_servers.\"trace-mcp\"]");
    if has_legacy {
        return ("stale", Some("legacy-key"));
    }
    if !has_trace {
        return ("missing", None);
    }
    let exp = expected.as_object().cloned().unwrap_or_default();
    let command = exp.get("command").and_then(Value::as_str).unwrap_or("");
    let cwd = exp.get("cwd").and_then(Value::as_str);
    let mut in_section = false;
    let mut cur_cmd: Option<String> = None;
    let mut cur_args: Option<Vec<String>> = None;
    let mut cur_cwd: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed.starts_with("[mcp_servers.trace]")
                || trimmed.starts_with("[mcp_servers.\"trace\"]");
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("command") {
            if let Some((_, v)) = rest.split_once('=') {
                cur_cmd = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("cwd") {
            if let Some((_, v)) = rest.split_once('=') {
                cur_cwd = Some(v.trim().trim_matches('"').trim_matches('\'').to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("args") {
            if let Some((_, v)) = rest.split_once('=') {
                let inner = v.trim().trim_start_matches('[').trim_end_matches(']');
                cur_args = Some(
                    inner
                        .split(',')
                        .map(|s| s.trim().trim_matches('"').trim_matches('\'').to_string())
                        .filter(|s| !s.is_empty())
                        .collect(),
                );
            }
        }
    }
    if cur_cmd.as_deref() != Some(command) {
        return ("stale", Some("command"));
    }
    if cur_args != Some(vec!["serve".to_string()]) {
        return ("stale", Some("args"));
    }
    if cur_cwd.as_deref() != cwd {
        return ("stale", Some("cwd"));
    }
    ("up_to_date", None)
}

fn leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|b| *b == b' ').count()
}

fn yaml_blank_or_comment(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed.starts_with('#')
}

fn yaml_scalar(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('"') {
        let bytes = raw.as_bytes();
        let mut i = 1;
        let mut escaped = false;
        while i < bytes.len() {
            let b = bytes[i];
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                let slice = &raw[..=i];
                if let Ok(decoded) = serde_json::from_str::<String>(slice) {
                    return Some(decoded);
                }
                break;
            }
            i += 1;
        }
        return Some(raw.trim_matches('"').to_string());
    }
    if let Some(rest) = raw.strip_prefix('\'') {
        let end = rest.find('\'').unwrap_or(rest.len());
        return Some(rest[..end].replace("''", "'"));
    }
    let value = if let Some(idx) = raw.find(" #") {
        &raw[..idx]
    } else {
        raw
    };
    let value = value.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn parse_yaml_inline_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in inner.chars() {
        if let Some(q) = quote {
            cur.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                cur.push(ch);
            }
            ',' => {
                if let Some(v) = yaml_scalar(&cur) {
                    out.push(v);
                }
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if let Some(v) = yaml_scalar(&cur) {
        out.push(v);
    }
    out
}

#[derive(Debug, Clone)]
struct HermesBlock {
    key: String,
    start: usize,
    end: usize,
}

struct HermesScan {
    header: Option<usize>,
    end: usize,
    entry_indent: usize,
    inline_value: bool,
    inline_text: Option<String>,
    blocks: Vec<HermesBlock>,
}

#[derive(Debug, Clone, Default)]
struct HermesEntry {
    command: Option<String>,
    args: Vec<String>,
    cwd: Option<String>,
}

fn scan_hermes(lines: &[String]) -> HermesScan {
    let mut header: Option<usize> = None;
    let mut inline_value = false;
    let mut inline_text: Option<String> = None;
    for (idx, line) in lines.iter().enumerate() {
        if leading_spaces(line) != 0 {
            continue;
        }
        let trimmed = line.trim_end();
        if let Some(rest) = trimmed.strip_prefix("mcp_servers:") {
            header = Some(idx);
            let rest = rest.trim();
            inline_value = !rest.is_empty() && !rest.starts_with('#');
            if inline_value {
                inline_text = Some(rest.to_string());
            }
            break;
        }
    }
    let Some(header_idx) = header else {
        return HermesScan {
            header: None,
            end: lines.len(),
            entry_indent: 2,
            inline_value: false,
            inline_text: None,
            blocks: Vec::new(),
        };
    };
    if inline_value {
        return HermesScan {
            header,
            end: header_idx + 1,
            entry_indent: 2,
            inline_value: true,
            inline_text,
            blocks: Vec::new(),
        };
    }
    let mut end = lines.len();
    for (idx, line) in lines.iter().enumerate().skip(header_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if leading_spaces(line) == 0 {
            end = idx;
            break;
        }
    }
    let mut entry_indent = 2usize;
    for line in lines.iter().take(end).skip(header_idx + 1) {
        if yaml_blank_or_comment(line) {
            continue;
        }
        let ind = leading_spaces(line);
        if ind > 0 {
            entry_indent = ind;
            break;
        }
    }
    let mut blocks: Vec<HermesBlock> = Vec::new();
    for (idx, line) in lines.iter().enumerate().take(end).skip(header_idx + 1) {
        if yaml_blank_or_comment(line) {
            continue;
        }
        let ind = leading_spaces(line);
        if ind != entry_indent {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with('-') {
            continue;
        }
        if let Some((key_raw, _)) = trimmed.split_once(':') {
            let key = yaml_scalar(key_raw).unwrap_or_else(|| key_raw.trim().to_string());
            if let Some(prev) = blocks.last_mut() {
                prev.end = idx;
            }
            blocks.push(HermesBlock {
                key,
                start: idx,
                end,
            });
        }
    }
    if let Some(last) = blocks.last_mut() {
        last.end = end;
    }
    HermesScan {
        header,
        end,
        entry_indent,
        inline_value: false,
        inline_text: None,
        blocks,
    }
}

fn parse_hermes_entry(lines: &[String], block: &HermesBlock) -> HermesEntry {
    let mut entry = HermesEntry::default();
    let mut in_args = false;
    let entry_indent = leading_spaces(&lines[block.start]);
    for line in lines.iter().take(block.end).skip(block.start + 1) {
        if yaml_blank_or_comment(line) {
            continue;
        }
        let ind = leading_spaces(line);
        if ind <= entry_indent {
            break;
        }
        let trimmed = line.trim();
        if let Some(item) = trimmed.strip_prefix('-') {
            if in_args {
                if let Some(v) = yaml_scalar(item) {
                    entry.args.push(v);
                }
            }
            continue;
        }
        let Some((key_raw, value_raw)) = trimmed.split_once(':') else {
            continue;
        };
        let key = yaml_scalar(key_raw).unwrap_or_else(|| key_raw.trim().to_string());
        match key.as_str() {
            "command" => {
                in_args = false;
                entry.command = yaml_scalar(value_raw);
            }
            "cwd" => {
                in_args = false;
                entry.cwd = yaml_scalar(value_raw);
            }
            "args" => {
                let value = value_raw.trim();
                if value.starts_with('[') {
                    entry.args = parse_yaml_inline_list(value);
                    in_args = false;
                } else {
                    in_args = true;
                }
            }
            _ => in_args = false,
        }
    }
    entry
}

#[derive(Debug, Clone)]
struct FlowEntry {
    key: String,
    value: String,
    raw: String,
}

fn strip_yaml_inline_comment(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' && q == b'"' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return text[..i].trim_end();
        }
    }
    text.trim_end()
}

fn split_top_level_commas(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut depth = 0i32;
    for ch in text.chars() {
        if let Some(q) = quote {
            cur.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                cur.push(ch);
            }
            '{' | '[' => {
                depth += 1;
                cur.push(ch);
            }
            '}' | ']' => {
                depth -= 1;
                cur.push(ch);
            }
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn split_flow_key_value(raw: &str) -> Option<(String, String)> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut depth = 0i32;
    for (idx, ch) in raw.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            ':' if depth == 0 => {
                let key_raw = &raw[..idx];
                let value_raw = &raw[idx + 1..];
                let key = yaml_scalar(key_raw)?;
                return Some((key, value_raw.trim().to_string()));
            }
            _ => {}
        }
    }
    None
}

fn parse_flow_mapping(text: &str) -> Option<Vec<FlowEntry>> {
    let text = strip_yaml_inline_comment(text.trim());
    let bytes = text.as_bytes();
    if bytes.first() != Some(&b'{') || bytes.last() != Some(&b'}') {
        return None;
    }
    // Verify brackets are balanced and the outer brace closes at the end.
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut stack: Vec<u8> = Vec::new();
    for (idx, &b) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' && q == b'"' {
                escaped = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => stack.push(b'}'),
            b'[' => stack.push(b']'),
            b'}' | b']' => {
                let expected = stack.pop()?;
                if expected != b {
                    return None;
                }
                if stack.is_empty() && idx != bytes.len() - 1 {
                    return None;
                }
            }
            _ => {}
        }
    }
    if !stack.is_empty() || quote.is_some() {
        return None;
    }
    let inner = &text[1..text.len() - 1];
    let inner = inner.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut entries = Vec::new();
    for segment in split_top_level_commas(inner) {
        if segment.is_empty() {
            continue;
        }
        let (key, value) = split_flow_key_value(&segment)?;
        entries.push(FlowEntry {
            key,
            value,
            raw: segment,
        });
    }
    Some(entries)
}

fn hermes_entry_from_flow(value: &str) -> Option<HermesEntry> {
    let entries = parse_flow_mapping(value)?;
    let mut entry = HermesEntry::default();
    for item in entries {
        match item.key.as_str() {
            "command" => entry.command = yaml_scalar(&item.value),
            "cwd" => entry.cwd = yaml_scalar(&item.value),
            "args" => {
                let v = item.value.trim();
                if v.starts_with('[') {
                    entry.args = parse_yaml_inline_list(v);
                }
            }
            _ => {}
        }
    }
    Some(entry)
}

fn hermes_matches_expected(parsed: &HermesEntry, expected: &Value) -> bool {
    let expected_command = expected["command"].as_str().unwrap_or("");
    let expected_args: Vec<String> = expected["args"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let expected_cwd = expected["cwd"].as_str();
    parsed.command.as_deref() == Some(expected_command)
        && parsed.args == expected_args
        && parsed.cwd.as_deref() == expected_cwd
}

fn hermes_flow_trace_entry(expected: &Value) -> FlowEntry {
    let quote = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""));
    let command = expected["command"].as_str().unwrap_or("");
    let args: Vec<String> = expected["args"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).map(quote).collect())
        .unwrap_or_default();
    let mut fields = vec![
        format!("command: {}", quote(command)),
        format!("args: [{}]", args.join(", ")),
    ];
    if let Some(cwd) = expected["cwd"].as_str() {
        fields.push(format!("cwd: {}", quote(cwd)));
    }
    fields.push("timeout: 180".to_string());
    fields.push("connect_timeout: 120".to_string());
    let value = format!("{{{}}}", fields.join(", "));
    FlowEntry {
        key: "trace".to_string(),
        raw: format!("trace: {value}"),
        value,
    }
}

fn detect_hermes(config_path: &Path, expected: &Value) -> (&'static str, Option<&'static str>) {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return ("missing", None);
    };
    let lines: Vec<String> = raw.split('\n').map(str::to_string).collect();
    let scan = scan_hermes(&lines);
    if scan.inline_value {
        let Some(entries) = parse_flow_mapping(scan.inline_text.as_deref().unwrap_or("")) else {
            return ("missing", None);
        };
        if entries.iter().any(|e| e.key == "trace-mcp") {
            return ("stale", Some("fields"));
        }
        let Some(trace) = entries.iter().find(|e| e.key == "trace") else {
            return ("missing", None);
        };
        return match hermes_entry_from_flow(&trace.value) {
            Some(parsed) if hermes_matches_expected(&parsed, expected) => ("up_to_date", None),
            _ => ("stale", Some("fields")),
        };
    }
    if scan.blocks.iter().any(|b| b.key == "trace-mcp") {
        return ("stale", Some("fields"));
    }
    let Some(trace) = scan.blocks.iter().find(|b| b.key == "trace") else {
        return ("missing", None);
    };
    let parsed = parse_hermes_entry(&lines, trace);
    if hermes_matches_expected(&parsed, expected) {
        ("up_to_date", None)
    } else {
        ("stale", Some("fields"))
    }
}

fn hermes_trace_lines(indent: usize, expected: &Value) -> Vec<String> {
    let key_indent = " ".repeat(indent);
    let field_indent = " ".repeat(indent + 2);
    let item_indent = " ".repeat(indent + 4);
    let quote = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""));
    let command = expected["command"].as_str().unwrap_or("");
    let mut out = vec![format!("{key_indent}trace:")];
    out.push(format!("{field_indent}command: {}", quote(command)));
    let args: Vec<&str> = expected["args"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if args.is_empty() {
        out.push(format!("{field_indent}args: []"));
    } else {
        out.push(format!("{field_indent}args:"));
        for arg in args {
            out.push(format!("{item_indent}- {}", quote(arg)));
        }
    }
    if let Some(cwd) = expected["cwd"].as_str() {
        out.push(format!("{field_indent}cwd: {}", quote(cwd)));
    }
    out.push(format!("{field_indent}timeout: 180"));
    out.push(format!("{field_indent}connect_timeout: 120"));
    out
}

fn hermes_header_has_inline_value(line: &str) -> bool {
    let trimmed = line.trim_end();
    if let Some(rest) = trimmed.strip_prefix("mcp_servers:") {
        let rest = rest.trim();
        return !rest.is_empty() && !rest.starts_with('#');
    }
    false
}

/// Merge the trace entry into an existing `mcp_servers` YAML section,
/// removing any legacy `trace-mcp` block whole (including child lines).
fn write_hermes_entry(config_path: &Path, expected: &Value) -> std::result::Result<(), String> {
    let raw = fs::read_to_string(config_path).unwrap_or_default();
    let lines: Vec<String> = raw.split('\n').map(str::to_string).collect();
    let scan = scan_hermes(&lines);
    if scan.inline_value {
        let header = scan
            .header
            .ok_or_else(|| "missing mcp_servers header".to_string())?;
        let Some(entries) = parse_flow_mapping(scan.inline_text.as_deref().unwrap_or("")) else {
            return Err(
                "mcp_servers uses an inline value that cannot be merged safely; refusing to overwrite"
                    .to_string(),
            );
        };
        if entries.is_empty() {
            let mut out = lines.clone();
            out[header] = "mcp_servers:".to_string();
            let trace_lines = hermes_trace_lines(2, expected);
            out.splice(header + 1..header + 1, trace_lines);
            super::paths::atomic_write_string(config_path, &out.join("\n"), None)
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        let mut kept: Vec<FlowEntry> = entries
            .into_iter()
            .filter(|e| e.key != "trace" && e.key != "trace-mcp")
            .collect();
        kept.push(hermes_flow_trace_entry(expected));
        let joined = kept
            .iter()
            .map(|e| e.raw.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let mut out = lines.clone();
        out[header] = format!("mcp_servers: {{{joined}}}");
        super::paths::atomic_write_string(config_path, &out.join("\n"), None)
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let trace_lines = hermes_trace_lines(scan.entry_indent, expected);

    let updated = if let Some(header) = scan.header {
        let mut prefix: Vec<String> = lines[..=header].to_vec();
        if hermes_header_has_inline_value(&prefix[header]) {
            prefix[header] = "mcp_servers:".to_string();
        }
        let removed: Vec<(usize, usize)> = scan
            .blocks
            .iter()
            .filter(|b| b.key == "trace" || b.key == "trace-mcp")
            .map(|b| (b.start, b.end))
            .collect();
        let mut out = prefix;
        let mut i = header + 1;
        let end = scan.end.min(lines.len());
        while i < end {
            if let Some((_, block_end)) = removed.iter().find(|(start, _)| *start == i) {
                i = *block_end;
                continue;
            }
            out.push(lines[i].clone());
            i += 1;
        }
        out.extend(trace_lines);
        out.extend(lines[end..].iter().cloned());
        out.join("\n")
    } else {
        let mut out = raw;
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("mcp_servers:\n");
        for line in trace_lines {
            out.push_str(&line);
            out.push('\n');
        }
        out
    };

    super::paths::atomic_write_string(config_path, &updated, None).map_err(|e| e.to_string())?;
    Ok(())
}

fn remove_hermes_entries(config_path: &Path) -> std::result::Result<&'static str, String> {
    let raw = fs::read_to_string(config_path).map_err(|e| e.to_string())?;
    let lines: Vec<String> = raw.split('\n').map(str::to_string).collect();
    let scan = scan_hermes(&lines);
    let Some(header) = scan.header else {
        return Ok("already_absent");
    };
    if scan.inline_value {
        let Some(entries) = parse_flow_mapping(scan.inline_text.as_deref().unwrap_or("")) else {
            return Ok("already_absent");
        };
        if !entries
            .iter()
            .any(|e| e.key == "trace" || e.key == "trace-mcp")
        {
            return Ok("already_absent");
        }
        let kept: Vec<FlowEntry> = entries
            .into_iter()
            .filter(|e| e.key != "trace" && e.key != "trace-mcp")
            .collect();
        let mut out = lines.clone();
        if kept.is_empty() {
            out[header] = "mcp_servers: {}".to_string();
        } else {
            let joined = kept
                .iter()
                .map(|e| e.raw.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            out[header] = format!("mcp_servers: {{{joined}}}");
        }
        super::paths::atomic_write_string(config_path, &out.join("\n"), None)
            .map_err(|e| e.to_string())?;
        return Ok("removed");
    }
    let removed: Vec<(usize, usize)> = scan
        .blocks
        .iter()
        .filter(|b| b.key == "trace" || b.key == "trace-mcp")
        .map(|b| (b.start, b.end))
        .collect();
    if removed.is_empty() {
        return Ok("already_absent");
    }
    let end = scan.end.min(lines.len());
    let mut retained: Vec<String> = Vec::new();
    let mut i = header + 1;
    while i < end {
        if let Some((_, block_end)) = removed.iter().find(|(start, _)| *start == i) {
            i = *block_end;
            continue;
        }
        retained.push(lines[i].clone());
        i += 1;
    }
    let has_content = retained.iter().any(|line| !yaml_blank_or_comment(line));
    let mut out: Vec<String> = lines[..=header].to_vec();
    if has_content {
        if hermes_header_has_inline_value(&out[header]) {
            out[header] = "mcp_servers:".to_string();
        }
        out.extend(retained);
    } else {
        out[header] = "mcp_servers: {}".to_string();
    }
    out.extend(lines[end..].iter().cloned());
    super::paths::atomic_write_string(config_path, &out.join("\n"), None)
        .map_err(|e| e.to_string())?;
    Ok("removed")
}

fn detect_amp(config_path: &Path, expected: &Value) -> (&'static str, Option<&'static str>) {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return ("missing", None);
    };
    let Ok(Value::Object(obj)) = jsonc::parse_value(&raw) else {
        return ("missing", None);
    };
    let Some(Value::Object(servers)) = obj.get("amp.mcpServers") else {
        return ("missing", None);
    };
    if servers.contains_key("trace-mcp") {
        return ("stale", Some("legacy-key"));
    }
    match servers.get("trace") {
        Some(cur) => match compare_standard_entry(cur, expected) {
            None => ("up_to_date", None),
            Some(reason) => ("stale", Some(reason)),
        },
        None => ("missing", None),
    }
}

fn detect_zed(config_path: &Path, expected: &Value) -> (&'static str, Option<&'static str>) {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return ("missing", None);
    };
    let Ok(Value::Object(obj)) = jsonc::parse_value(&raw) else {
        return ("missing", None);
    };
    let Some(Value::Object(servers)) = obj.get("context_servers") else {
        return ("missing", None);
    };
    if servers.contains_key("trace-mcp") {
        return ("stale", Some("legacy-key"));
    }
    match servers.get("trace") {
        Some(cur) => match compare_standard_entry(cur, expected) {
            None => ("up_to_date", None),
            Some(reason) => ("stale", Some(reason)),
        },
        None => ("missing", None),
    }
}

fn detect_opencode(
    config_path: &Path,
    expected_args: &[&str],
) -> (&'static str, Option<&'static str>) {
    let Ok(raw) = fs::read_to_string(config_path) else {
        return ("missing", None);
    };
    let Ok(Value::Object(obj)) = jsonc::parse_value(&raw) else {
        return ("missing", None);
    };
    let Some(Value::Object(servers)) = obj.get("mcp") else {
        return ("missing", None);
    };
    if servers.contains_key("trace-mcp") {
        return ("stale", Some("legacy-key"));
    }
    let Some(cur) = servers.get("trace").and_then(Value::as_object) else {
        return ("missing", None);
    };
    if cur.get("type").and_then(Value::as_str) != Some("local") {
        return ("stale", Some("type"));
    }
    let command = cur.get("command").and_then(Value::as_array);
    let expected: Vec<Value> = expected_args.iter().map(|a| json!(a)).collect();
    if command.map(|a| a != &expected).unwrap_or(true) {
        return ("stale", Some("command"));
    }
    if !cur.get("enabled").and_then(Value::as_bool).unwrap_or(true) {
        return ("stale", Some("enabled"));
    }
    ("up_to_date", None)
}

struct ClientStatus {
    client: String,
    config_path: Option<String>,
    status: &'static str,
    stale_reason: Option<&'static str>,
    config_exists: bool,
}

fn detect_client_status(
    paths: &Paths,
    client: &str,
    project_root: &Path,
    scope: &str,
) -> ClientStatus {
    if matches!(client, "jetbrains-ai" | "warp") {
        return ClientStatus {
            client: client.to_string(),
            config_path: None,
            status: "unmanageable",
            stale_reason: None,
            config_exists: false,
        };
    }
    if client == "orchestrator" {
        return ClientStatus {
            client: client.to_string(),
            config_path: None,
            status: "missing",
            stale_reason: None,
            config_exists: false,
        };
    }
    let Some(path) = client_config_path(paths, client, project_root, scope) else {
        return ClientStatus {
            client: client.to_string(),
            config_path: None,
            status: "unmanageable",
            stale_reason: None,
            config_exists: false,
        };
    };
    let path_str = path.to_string_lossy().into_owned();
    let exists = path.exists();
    if !exists {
        return ClientStatus {
            client: client.to_string(),
            config_path: Some(path_str),
            status: "missing",
            stale_reason: None,
            config_exists: false,
        };
    }
    let expected = expected_entry(paths, client, project_root, scope);
    let (status, reason): (&'static str, Option<&'static str>) = match client {
        "codex" => detect_codex(&path, &expected),
        "hermes" => detect_hermes(&path, &expected),
        "amp" => detect_amp(&path, &expected),
        "zed" => detect_zed(&path, &expected),
        "opencode" => {
            let launcher = launcher_path(paths);
            detect_opencode(&path, &[&launcher, "serve"])
        }
        "factory-droid" => {
            let servers = read_servers(&path, "standard");
            match servers {
                Some(servers) => {
                    if servers.contains_key("trace-mcp") {
                        ("stale", Some("legacy-key"))
                    } else if let Some(cur) = servers.get("trace") {
                        match compare_standard_entry(cur, &expected) {
                            None => ("up_to_date", None),
                            Some(r) => ("stale", Some(r)),
                        }
                    } else {
                        ("missing", None)
                    }
                }
                None => ("missing", None),
            }
        }
        _ => match read_servers(&path, "standard") {
            Some(servers) => {
                if servers.contains_key("trace-mcp") {
                    ("stale", Some("legacy-key"))
                } else if let Some(cur) = servers.get("trace") {
                    match compare_standard_entry(cur, &expected) {
                        None => ("up_to_date", None),
                        Some(r) => ("stale", Some(r)),
                    }
                } else {
                    ("missing", None)
                }
            }
            None => ("missing", None),
        },
    };
    ClientStatus {
        client: client.to_string(),
        config_path: Some(path_str),
        status,
        stale_reason: reason,
        config_exists: exists,
    }
}

fn guard_hook_active(paths: &Paths, client: &str) -> bool {
    let dir = match client {
        "claude-code" | "claude-desktop" => ".claude",
        "claw-code" => ".claw",
        _ => return false,
    };
    let settings = raw_home_dir().join(dir).join("settings.json");
    let _ = paths;
    fs::read_to_string(settings)
        .map(|raw| raw.contains("trace-mcp-guard"))
        .unwrap_or(false)
}

fn tweakcc_prompts_present() -> bool {
    raw_home_dir().join(".tweakcc").exists()
}

fn status_json(paths: &Paths, status: &ClientStatus) -> Value {
    let claude_family = matches!(
        status.client.as_str(),
        "claude-code" | "claude-desktop" | "claw-code"
    );
    let hook = if !claude_family {
        "na"
    } else if guard_hook_active(paths, &status.client) {
        "active"
    } else {
        "missing"
    };
    let configured = !matches!(status.status, "missing" | "unmanageable");
    let level = if !claude_family || !configured {
        Value::Null
    } else if !guard_hook_active(paths, &status.client) {
        Value::String("base".into())
    } else if tweakcc_prompts_present() {
        Value::String("max".into())
    } else {
        Value::String("standard".into())
    };
    let mut obj = Map::new();
    obj.insert("client".into(), Value::String(status.client.clone()));
    obj.insert(
        "configPath".into(),
        status
            .config_path
            .as_ref()
            .map(|p| Value::String(p.clone()))
            .unwrap_or(Value::Null),
    );
    obj.insert("status".into(), Value::String(status.status.into()));
    if let Some(reason) = status.stale_reason {
        obj.insert("staleReason".into(), Value::String(reason.into()));
    }
    obj.insert(
        "pickup".into(),
        pickup_for(&status.client)
            .map(|p| Value::String(p.into()))
            .unwrap_or(Value::Null),
    );
    obj.insert("hook".into(), Value::String(hook.into()));
    obj.insert("level".into(), level);
    obj.insert("configExists".into(), Value::Bool(status.config_exists));
    Value::Object(obj)
}

fn parse_scope(scope: &str) -> &'static str {
    if scope == "project" {
        "project"
    } else {
        "global"
    }
}

fn resolve_project_root(project: Option<&str>) -> PathBuf {
    if let Some(p) = project {
        return normalize_abs(Path::new(p));
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let paths = Paths::resolve();
    find_project_root(&paths, &cwd).unwrap_or_else(|_| normalize_abs(&cwd))
}

fn parse_client_list(raw: &[String]) -> Option<Vec<String>> {
    if raw.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for item in raw {
        for part in item.split(',') {
            let p = part.trim();
            if !p.is_empty() {
                out.push(p.to_string());
            }
        }
    }
    Some(out)
}

/// Internal helper used by `init`: configure the selected clients and return
/// `InitStepResult`-shaped JSON objects without printing.
pub fn configure_for_init(
    paths: &Paths,
    clients: &[String],
    project_root: &Path,
    scope: &str,
    dry_run: bool,
) -> Vec<Value> {
    let scope = parse_scope(scope);
    let mut steps = Vec::new();
    for client in clients {
        let Some(path) = client_config_path(paths, client, project_root, scope) else {
            steps.push(json!({
                "target": client,
                "action": "skipped",
                "detail": "Unknown client",
            }));
            continue;
        };
        let target = path.to_string_lossy().into_owned();
        let status = detect_client_status(paths, client, project_root, scope);
        if status.status == "up_to_date" {
            steps.push(json!({
                "target": target,
                "action": "already_configured",
                "detail": client,
            }));
            continue;
        }
        if dry_run {
            steps.push(json!({
                "target": target,
                "action": "skipped",
                "detail": format!("Would configure {client} ({scope})"),
            }));
            continue;
        }
        match write_client_entry(paths, client, &path, project_root, scope) {
            Ok(action) => steps.push(json!({
                "target": target,
                "action": action,
                "detail": format!("{client} ({scope})"),
            })),
            Err(err) => steps.push(json!({
                "target": target,
                "action": "skipped",
                "detail": format!("Error: {err}"),
            })),
        }
    }
    steps
}

pub fn run_status(
    paths: &Paths,
    scope: &str,
    project: Option<&str>,
    client_filter: &[String],
    json_output: bool,
) -> Result<i32> {
    let scope = parse_scope(scope);
    let project_root = resolve_project_root(project);
    let names: Vec<String> = parse_client_list(client_filter)
        .unwrap_or_else(|| ALL_CLIENTS.iter().map(|s| s.to_string()).collect());
    let statuses: Vec<Value> = names
        .iter()
        .map(|name| {
            let status = detect_client_status(paths, name, &project_root, scope);
            status_json(paths, &status)
        })
        .collect();
    if json_output {
        let payload = json!({
            "scope": scope,
            "projectRoot": project_root.to_string_lossy(),
            "statuses": statuses,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?
        );
        return Ok(0);
    }
    println!("MCP client configs (scope: {scope})");
    for status in &statuses {
        let reason = status["staleReason"]
            .as_str()
            .map(|r| format!(" ({r})"))
            .unwrap_or_default();
        println!(
            "  {:<15} {}{}  {}",
            status["client"].as_str().unwrap_or(""),
            status["status"].as_str().unwrap_or(""),
            reason,
            status["configPath"].as_str().unwrap_or("(unmanageable)")
        );
    }
    Ok(0)
}

fn write_client_entry(
    paths: &Paths,
    client: &str,
    path: &Path,
    project_root: &Path,
    scope: &str,
) -> std::result::Result<&'static str, String> {
    let existed = path.exists();
    let expected = expected_entry(paths, client, project_root, scope);
    match client {
        "hermes" => {
            write_hermes_entry(path, &expected)?;
        }
        "codex" => {
            let existing = fs::read_to_string(path).unwrap_or_default();
            let mut kept = Vec::new();
            let mut skipping = false;
            for line in existing.lines() {
                let trimmed = line.trim();
                if trimmed == "[mcp_servers.trace]" || trimmed == "[mcp_servers.trace-mcp]" {
                    skipping = true;
                    continue;
                }
                if skipping && trimmed.starts_with('[') {
                    skipping = false;
                }
                if !skipping {
                    kept.push(line);
                }
            }
            let mut body = kept.join("\n");
            if !body.is_empty() && !body.ends_with('\n') {
                body.push('\n');
            }
            body.push_str("\n[mcp_servers.trace]\n");
            body.push_str(&format!(
                "command = \"{}\"\nargs = [\"serve\"]\n",
                expected["command"].as_str().unwrap_or("")
            ));
            if let Some(cwd) = expected["cwd"].as_str() {
                body.push_str(&format!("cwd = \"{cwd}\"\n"));
            }
            atomic_write_string(path, &body, None).map_err(|e| e.to_string())?;
        }
        "amp" => {
            let mut value = fs::read_to_string(path)
                .ok()
                .and_then(|raw| jsonc::parse_value(&raw).ok())
                .unwrap_or_else(|| json!({}));
            let obj = value
                .as_object_mut()
                .ok_or("config root is not an object")?;
            let servers = obj
                .entry("amp.mcpServers".to_string())
                .or_insert_with(|| json!({}));
            let servers = servers
                .as_object_mut()
                .ok_or("amp.mcpServers is not an object")?;
            servers.remove("trace-mcp");
            servers.insert("trace".into(), expected);
            atomic_write_json(path, &value, None).map_err(|e| e.to_string())?;
        }
        "zed" => {
            let mut value = fs::read_to_string(path)
                .ok()
                .and_then(|raw| jsonc::parse_value(&raw).ok())
                .unwrap_or_else(|| json!({}));
            let obj = value
                .as_object_mut()
                .ok_or("config root is not an object")?;
            let servers = obj
                .entry("context_servers".to_string())
                .or_insert_with(|| json!({}));
            let servers = servers
                .as_object_mut()
                .ok_or("context_servers is not an object")?;
            servers.remove("trace-mcp");
            let mut entry = expected;
            if let Some(map) = entry.as_object_mut() {
                map.insert("source".into(), Value::String("custom".into()));
            }
            servers.insert("trace".into(), entry);
            atomic_write_json(path, &value, None).map_err(|e| e.to_string())?;
        }
        "opencode" => {
            let mut value = fs::read_to_string(path)
                .ok()
                .and_then(|raw| jsonc::parse_value(&raw).ok())
                .unwrap_or_else(|| json!({}));
            let obj = value
                .as_object_mut()
                .ok_or("config root is not an object")?;
            let servers = obj.entry("mcp".to_string()).or_insert_with(|| json!({}));
            let servers = servers.as_object_mut().ok_or("mcp is not an object")?;
            servers.remove("trace-mcp");
            servers.insert(
                "trace".into(),
                json!({
                    "type": "local",
                    "command": [expected["command"].as_str().unwrap_or(""), "serve"],
                    "enabled": true,
                }),
            );
            atomic_write_json(path, &value, None).map_err(|e| e.to_string())?;
        }
        _ => {
            let mut value = fs::read_to_string(path)
                .ok()
                .and_then(|raw| jsonc::parse_value(&raw).ok())
                .unwrap_or_else(|| json!({}));
            let obj = value
                .as_object_mut()
                .ok_or("config root is not an object")?;
            let servers = obj
                .entry("mcpServers".to_string())
                .or_insert_with(|| json!({}));
            let servers = servers
                .as_object_mut()
                .ok_or("mcpServers is not an object")?;
            servers.remove("trace-mcp");
            servers.insert("trace".into(), expected);
            atomic_write_json(path, &value, None).map_err(|e| e.to_string())?;
        }
    }
    Ok(if existed { "updated" } else { "created" })
}

fn remove_client_entry(
    client: &str,
    path: &Path,
    dry_run: bool,
) -> std::result::Result<&'static str, String> {
    if !path.exists() {
        return Ok("already_absent");
    }
    if dry_run {
        return Ok("removed");
    }
    match client {
        "hermes" => {
            return remove_hermes_entries(path);
        }
        "codex" => {
            let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let mut out_lines = Vec::new();
            let mut skipping = false;
            for line in raw.lines() {
                let trimmed = line.trim();
                if trimmed == "[mcp_servers.trace]" || trimmed == "[mcp_servers.trace-mcp]" {
                    skipping = true;
                    continue;
                }
                if skipping && trimmed.starts_with('[') {
                    skipping = false;
                }
                if !skipping {
                    out_lines.push(line);
                }
            }
            atomic_write_string(path, &out_lines.join("\n"), None).map_err(|e| e.to_string())?;
        }
        _ => {
            let Ok(mut value) = fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|raw| jsonc::parse_value(&raw))
            else {
                return Ok("already_absent");
            };
            let mut removed_any = false;
            if let Some(obj) = value.as_object_mut() {
                let key = match client {
                    "amp" => "amp.mcpServers",
                    "zed" => "context_servers",
                    "opencode" => "mcp",
                    _ => "mcpServers",
                };
                if let Some(Value::Object(servers)) = obj.get_mut(key) {
                    removed_any |= servers.remove("trace").is_some();
                    removed_any |= servers.remove("trace-mcp").is_some();
                }
            }
            if !removed_any {
                return Ok("already_absent");
            }
            atomic_write_json(path, &value, None).map_err(|e| e.to_string())?;
        }
    }
    Ok("removed")
}

pub fn run_update_or_disconnect(
    paths: &Paths,
    disconnect: bool,
    clients: &[String],
    scope: &str,
    project: Option<&str>,
    dry_run: bool,
    json_output: bool,
) -> Result<i32> {
    let scope = parse_scope(scope);
    let project_root = resolve_project_root(project);
    let requested = parse_client_list(clients);
    let targets: Vec<String> = match requested {
        Some(list) => list,
        None => {
            let names: Vec<String> = ALL_CLIENTS.iter().map(|s| s.to_string()).collect();
            names
                .into_iter()
                .filter(|name| {
                    let status = detect_client_status(paths, name, &project_root, scope);
                    if disconnect {
                        matches!(status.status, "up_to_date" | "stale")
                    } else {
                        status.status == "stale"
                    }
                })
                .collect()
        }
    };

    let mut steps = Vec::new();
    let mut has_error = false;
    for client in &targets {
        let path = client_config_path(paths, client, &project_root, scope);
        let Some(path) = path else {
            steps.push(json!({
                "target": client,
                "action": "skipped",
                "detail": "Unknown client",
            }));
            continue;
        };
        let target_str = path.to_string_lossy().into_owned();
        if !disconnect {
            // Already configured check.
            let status = detect_client_status(paths, client, &project_root, scope);
            if status.status == "up_to_date" {
                steps.push(json!({
                    "target": target_str,
                    "action": "already_configured",
                    "detail": client,
                }));
                continue;
            }
            if dry_run {
                steps.push(json!({
                    "target": target_str,
                    "action": "skipped",
                    "detail": format!("Would configure {client} ({scope})"),
                }));
                continue;
            }
            match write_client_entry(paths, client, &path, &project_root, scope) {
                Ok(action) => steps.push(json!({
                    "target": target_str,
                    "action": action,
                    "detail": format!("{client} ({scope})"),
                })),
                Err(err) => {
                    has_error = true;
                    steps.push(json!({
                        "target": target_str,
                        "action": "skipped",
                        "detail": format!("Error: {err}"),
                    }));
                }
            }
        } else {
            match remove_client_entry(client, &path, dry_run) {
                Ok(action) => {
                    steps.push(json!({
                        "target": target_str,
                        "action": action,
                        "detail": format!("{client} ({scope})"),
                    }));
                }
                Err(err) => {
                    has_error = true;
                    steps.push(json!({
                        "target": target_str,
                        "action": "skipped",
                        "detail": format!("Error: {err}"),
                    }));
                }
            }
        }
    }

    if json_output {
        let payload = json!({
            "scope": scope,
            "projectRoot": project_root.to_string_lossy(),
            "clients": targets,
            "steps": steps,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?
        );
    } else {
        println!(
            "{} (scope: {scope})",
            if disconnect {
                "Disconnected clients"
            } else {
                "Updated clients"
            }
        );
        for step in &steps {
            println!(
                "  {} [{}] {}",
                step["target"].as_str().unwrap_or(""),
                step["action"].as_str().unwrap_or(""),
                step["detail"].as_str().unwrap_or("")
            );
        }
    }
    Ok(if has_error { 1 } else { 0 })
}

pub fn run_prompts(paths: &Paths, project: Option<&str>, json_output: bool) -> Result<i32> {
    let root = resolve_project_root(project);
    let claude_md = fs::read_to_string(root.join("CLAUDE.md")).ok();
    let agents_md = fs::read_to_string(root.join("AGENTS.md")).ok();
    let markers = ["<!-- trace:start -->", "<!-- trace-mcp:start -->"];
    let has_block = |text: &Option<String>| {
        text.as_ref()
            .is_some_and(|t| markers.iter().any(|m| t.contains(m)))
    };
    let candidates = [
        root.join(".claude").join("settings.local.json"),
        root.join(".claw").join("settings.local.json"),
    ];
    let existing: Vec<PathBuf> = candidates.iter().filter(|p| p.exists()).cloned().collect();
    let hook_active = |path: &Path| -> bool {
        let Ok(raw) = fs::read_to_string(path) else {
            return false;
        };
        let Ok(Value::Object(obj)) = jsonc::parse_value(&raw) else {
            return false;
        };
        let Some(hooks) = obj.get("hooks").and_then(Value::as_object) else {
            return false;
        };
        let Some(entries) = hooks.get("PreToolUse").and_then(Value::as_array) else {
            return false;
        };
        entries.iter().any(|entry| {
            let nested = entry.get("hooks").and_then(Value::as_array);
            nested
                .map(|hooks| {
                    hooks.iter().any(|h| {
                        h.get("command")
                            .and_then(Value::as_str)
                            .is_some_and(|c| c.contains("trace-mcp-guard"))
                    })
                })
                .unwrap_or(false)
        })
    };
    let active_path = existing.iter().find(|p| hook_active(p)).cloned();
    let project_hook = if active_path.is_some() {
        "active"
    } else {
        "missing"
    };
    let hook_path = active_path.clone().or_else(|| existing.first().cloned());
    let _ = paths;
    let tweakcc = tweakcc_prompts_present();
    let payload = json!({
        "projectRoot": root.to_string_lossy(),
        "claudeMdExists": claude_md.is_some(),
        "claudeMdHasTraceBlock": has_block(&claude_md),
        "agentsMdExists": agents_md.is_some(),
        "agentsMdHasTraceBlock": has_block(&agents_md),
        "projectHook": project_hook,
        "projectHookPath": hook_path.map(|p| p.to_string_lossy().into_owned()),
        "tweakccPrompts": tweakcc,
    });
    if json_output {
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?
        );
        return Ok(0);
    }
    println!("Project prompts — {}", root.display());
    println!(
        "  CLAUDE.md: {} (trace block: {})",
        if claude_md.is_some() {
            "present"
        } else {
            "missing"
        },
        if has_block(&claude_md) { "yes" } else { "no" }
    );
    println!(
        "  AGENTS.md: {} (trace block: {})",
        if agents_md.is_some() {
            "present"
        } else {
            "missing"
        },
        if has_block(&agents_md) { "yes" } else { "no" }
    );
    println!("  Project guard hook: {project_hook}");
    Ok(0)
}
