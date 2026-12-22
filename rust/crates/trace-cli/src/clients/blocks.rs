// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! CLAUDE.md / AGENTS.md routing blocks and Cursor/Windsurf IDE rules.
//!
//! Ported from `src/init/md-block.ts` and `src/init/ide-rules.ts`. Marker
//! constants, competing-tool cleanup and whitespace normalization match the
//! TypeScript implementation so re-running init is byte-stable across engines.

use std::path::Path;

use super::paths::ClientEnv;
use super::InitStepResult;
use crate::fsutil::read_if_exists;

pub const START_MARKER: &str = "<!-- trace:start -->";
pub const LEGACY_START_MARKER: &str = "<!-- trace-mcp:start -->";
pub const END_MARKER: &str = "<!-- trace:end -->";
pub const LEGACY_END_MARKER: &str = "<!-- trace-mcp:end -->";

const COMPETING_MARKER_TOOLS: [&str; 10] = [
    "jcodemunch",
    "code-index",
    "repomix",
    "aider",
    "cline",
    "cody",
    "greptile",
    "sourcegraph",
    "code-compass",
    "repo-map",
];

const COMPETING_HEADING_NAMES: [&str; 12] = [
    "jcodemunch",
    "jCodeMunch",
    "code-index",
    "repomix",
    "repopack",
    "aider",
    "cline",
    "cody",
    "greptile",
    "sourcegraph",
    "code-compass",
    "repo-map",
];

const TRACE_ROUTING_TABLE: &str = "IMPORTANT: For ANY code exploration task, ALWAYS use trace tools first. NEVER use Read/Grep/Glob/Bash(ls,find) for navigating source code.

| Task | trace tool | Instead of |
|------|------------|------------|
| Find a function/class/method | `search` | Grep |
| Understand a file before editing | `get_outline` | Read (full file) |
| Read one symbol's source | `get_symbol` | Read (full file) |
| What breaks if I change X | `get_change_impact` | guessing |
| All usages of a symbol | `find_usages` | Grep |
| All implementations of an interface | `get_implementations` | ls/find on directories |
| All classes implementing X | `search` with `implements` filter | Grep |
| Project health / coverage gaps | `self_audit` | manual inspection |
| Dead code / dead exports | `get_dead_code` (`mode: \"exports_only\"`) | Grep for unused |
| Context for a task | `get_feature_context` | reading 15 files |
| Tests for a symbol | `get_tests_for` | Glob + Grep |
| Untested symbols (deep) | `get_untested_symbols` (deferred — load via `load_tools`) | manual audit |
| HTTP request flow | `get_request_flow` (framework-gated) | reading route files |
| DB model relationships | `get_model_context` (framework-gated) | reading model + migrations |
| Component tree | `get_component_tree` (framework-gated) | reading component files |
| Circular dependencies | `get_circular_imports` | manual tracing |
| Task spanning many turns | `trace_state_init` once, then `trace_state_patch` / `trace_state_add_dead_end` per step, `trace_state_get` to re-read (deferred — `load_tools({preset:\"state\"})`) | re-reading the whole transcript every turn |";

const AGENTS_ROUTING_TABLE: &str = "IMPORTANT: For ANY code exploration task, ALWAYS use trace tools first. NEVER use host file-reading, grep, glob, or shell (ls, find) tools for navigating source code.

| Task | trace tool | Instead of |
|------|------------|------------|
| Find a function/class/method | `search` | text grep |
| Understand a file before editing | `get_outline` | full-file read |
| Read one symbol's source | `get_symbol` | full-file read |
| What breaks if I change X | `get_change_impact` | guessing |
| All usages of a symbol | `find_usages` | text grep |
| All implementations of an interface | `get_implementations` | directory search (ls/find) |
| All classes implementing X | `search` with `implements` filter | text grep |
| Project health / coverage gaps | `self_audit` | manual inspection |
| Dead code / dead exports | `get_dead_code` (`mode: \"exports_only\"`) | text grep for unused |
| Context for a task | `get_feature_context` | reading 15 files |
| Tests for a symbol | `get_tests_for` | glob + grep |
| Untested symbols (deep) | `get_untested_symbols` (deferred — load via `load_tools`) | manual audit |
| HTTP request flow | `get_request_flow` (framework-gated) | reading route files |
| DB model relationships | `get_model_context` (framework-gated) | reading model + migrations |
| Component tree | `get_component_tree` (framework-gated) | reading component files |
| Circular dependencies | `get_circular_imports` | manual tracing |
| Task spanning many turns | `trace_state_init` once, then `trace_state_patch` / `trace_state_add_dead_end` per step, `trace_state_get` to re-read (deferred — `load_tools({preset:\"state\"})`) | re-reading the whole transcript every turn |";

pub fn trace_routing_block() -> String {
    format!(
        "{START_MARKER}\n## trace Tool Routing\n\n{TRACE_ROUTING_TABLE}\n\nUse Read/Grep/Glob ONLY for non-code files (.md, .json, .yaml, config) or before Edit.\nStart sessions with `get_project_map` (summary_only=true).\n{END_MARKER}"
    )
}

pub fn agents_routing_block() -> String {
    format!(
        "{START_MARKER}\n## trace Tool Routing\n\n{AGENTS_ROUTING_TABLE}\n\nUse host file-reading and grep tools ONLY for non-code files (.md, .json, .yaml, config) or before edit.\nStart sessions with `get_project_map` (summary_only=true).\n{END_MARKER}"
    )
}

const TOOL_ROUTING_POLICY: &str = "IMPORTANT: For ANY code exploration task, ALWAYS use trace tools first. NEVER use built-in search/grep/file listing for navigating source code.

## Tool Routing

| Task | trace tool | Instead of |
|------|------------|------------|
| Find a function/class/method | `search` | built-in search / grep |
| Understand a file before editing | `get_outline` | reading full file |
| Read one symbol's source | `get_symbol` | reading full file |
| What breaks if I change X | `get_change_impact` | guessing |
| All usages of a symbol | `find_usages` | grep / find references |
| All implementations of an interface | `get_implementations` | listing directories |
| All classes implementing X | `search` with `implements` filter | grep |
| Project health / coverage gaps | `self_audit` | manual inspection |
| Dead code / dead exports | `get_dead_code` (`mode: \"exports_only\"`) | grep for unused |
| Context for a task | `get_feature_context` | reading many files |
| Tests for a symbol | `get_tests_for` | searching test files |
| HTTP request flow | `get_request_flow` (framework-gated) | reading route files |
| DB model relationships | `get_model_context` (framework-gated) | reading model + migration files |
| Component tree | `get_component_tree` (framework-gated) | reading component files |
| Circular dependencies | `get_circular_imports` | manual tracing |
| Task spanning many turns | `trace_state_init` once, then `trace_state_patch` / `trace_state_add_dead_end` per step, `trace_state_get` to re-read (deferred — `load_tools({preset:\"state\"})`) | re-reading the whole transcript every turn |

Start sessions with `get_project_map` (summary_only=true) to get project overview.
Use built-in file reading ONLY for non-code files (.md, .json, .yaml, config) or before editing.";

pub fn cursor_rule() -> String {
    format!(
        "---\ndescription: trace tool routing — prefer trace MCP tools over built-in search for code intelligence\nglobs:\nalwaysApply: true\n---\n\n{TOOL_ROUTING_POLICY}\n"
    )
}

pub fn windsurf_block() -> String {
    format!("{START_MARKER}\n## trace Tool Routing\n\n{TOOL_ROUTING_POLICY}\n{END_MARKER}")
}

// ---------------------------------------------------------------------------
// Markdown block upsert
// ---------------------------------------------------------------------------

fn basename(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string()
}

/// Upsert the trace routing block into a markdown file. `block` defaults to
/// the AGENTS.md variant when the file basename is `AGENTS.md`, otherwise the
/// CLAUDE.md variant.
pub fn upsert_trace_block(file_path: &Path, dry_run: bool, block: Option<&str>) -> InitStepResult {
    let default_block;
    let block = match block {
        Some(b) => b,
        None => {
            default_block = if basename(file_path) == "AGENTS.md" {
                agents_routing_block()
            } else {
                trace_routing_block()
            };
            &default_block
        }
    };
    let target = file_path.to_string_lossy().to_string();
    let existing = read_if_exists(file_path).ok().flatten();
    let has_any_marker = existing
        .as_deref()
        .is_some_and(|text| text.contains(START_MARKER) || text.contains(LEGACY_START_MARKER));

    if dry_run {
        if existing.is_none() {
            return InitStepResult::new(
                target,
                "skipped",
                Some(format!("Would create {}", basename(file_path))),
            );
        }
        if has_any_marker {
            return InitStepResult::new(target, "skipped", Some("Would update trace block".into()));
        }
        return InitStepResult::new(target, "skipped", Some("Would append trace block".into()));
    }

    let Some(existing) = existing else {
        let _ = std::fs::write(file_path, format!("{block}\n"));
        return InitStepResult::new(target, "created", None);
    };

    let original_content = existing.clone();
    let mut content = remove_competing_blocks(&existing);

    if let Some((start, end)) = find_marker_span(&content) {
        content.replace_range(start..end, block);
        content = cleanup_whitespace(&content);
        if content == original_content {
            return InitStepResult::new(target, "already_configured", None);
        }
        let _ = std::fs::write(file_path, &content);
        let cleaned = content != remove_competing_blocks(&original_content);
        return InitStepResult::new(
            target,
            "updated",
            if cleaned {
                Some("Updated trace block and removed competing sections".into())
            } else {
                None
            },
        );
    }

    content = cleanup_whitespace(&content);
    let separator = if content.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let _ = std::fs::write(file_path, format!("{content}{separator}{block}\n"));
    let cleaned = original_content != content;
    InitStepResult::new(
        target,
        "updated",
        Some(if cleaned {
            "Appended trace block and removed competing sections".into()
        } else {
            "Appended trace block".into()
        }),
    )
}

pub fn upsert_claude_md_block(file_path: &Path, dry_run: bool) -> InitStepResult {
    let block = trace_routing_block();
    upsert_trace_block(file_path, dry_run, Some(&block))
}

pub fn upsert_agents_md_block(file_path: &Path, dry_run: bool) -> InitStepResult {
    let block = agents_routing_block();
    upsert_trace_block(file_path, dry_run, Some(&block))
}

/// Find the span from the earliest start marker to the earliest end marker
/// following it (mirrors the non-greedy marker regex in md-block.ts).
fn find_marker_span(content: &str) -> Option<(usize, usize)> {
    let starts: Vec<(usize, usize)> = [START_MARKER, LEGACY_START_MARKER]
        .into_iter()
        .filter_map(|m| content.find(m).map(|idx| (idx, m.len())))
        .collect();
    let start = starts.into_iter().min_by_key(|(idx, _)| *idx)?;
    let mut ends: Vec<(usize, usize)> = [END_MARKER, LEGACY_END_MARKER]
        .into_iter()
        .filter_map(|m| {
            let from = start.0 + start.1;
            content[from..].find(m).map(|rel| (from + rel, m.len()))
        })
        .collect();
    ends.sort_by_key(|(idx, _)| *idx);
    let end = ends.into_iter().next()?;
    Some((start.0, end.0 + end.1))
}

// ---------------------------------------------------------------------------
// Competing block/section cleanup (md-block.ts)
// ---------------------------------------------------------------------------

fn remove_competing_blocks(content: &str) -> String {
    let mut result = remove_competing_marker_blocks(content);
    result = remove_competing_heading_sections(&result);
    result = remove_orphaned_end_markers(&result);
    result = remove_orphaned_trace_mcp_content(&result);
    result
}

fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let lower_hay = haystack.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    lower_hay.find(&lower_needle)
}

fn remove_competing_marker_blocks(content: &str) -> String {
    let mut result = content.to_string();
    loop {
        let mut earliest: Option<(usize, usize, String)> = None;
        for tool in COMPETING_MARKER_TOOLS {
            // `<!-- ?<tool>:start ?-->`
            let mut search_from = 0;
            while let Some(rel) = find_ci(&result[search_from..], "<!--") {
                let abs = search_from + rel;
                let rest = &result[abs + 4..];
                let trimmed = rest.trim_start_matches(' ');
                if let Some(after_tool) = trimmed
                    .to_ascii_lowercase()
                    .strip_prefix(&format!("{tool}:start"))
                {
                    let consumed_ws = rest.len() - trimmed.len();
                    if after_tool.starts_with(" -->") || after_tool.starts_with("-->") {
                        let marker_body_len = 4 + consumed_ws + tool.len() + ":start".len();
                        let extra = if after_tool.starts_with(" -->") { 4 } else { 3 };
                        let start_end = abs + marker_body_len + extra;
                        // Find matching `<!-- ?<tool>:end ?-->` after start.
                        let end_prefix = "<!--";
                        let end_marker = format!("{tool}:end");
                        let mut search_end = start_end;
                        while let Some(erel) = find_ci(&result[search_end..], end_prefix) {
                            let eabs = search_end + erel;
                            let erest = &result[eabs + 4..];
                            let etrimmed = erest.trim_start_matches(' ');
                            let ews = erest.len() - etrimmed.len();
                            if etrimmed
                                .to_ascii_lowercase()
                                .starts_with(&end_marker.to_ascii_lowercase())
                            {
                                let after = &etrimmed[end_marker.len()..];
                                if after.starts_with(" -->") || after.starts_with("-->") {
                                    let eextra = if after.starts_with(" -->") { 4 } else { 3 };
                                    let end_end = eabs + 4 + ews + end_marker.len() + eextra;
                                    // Include one trailing newline if present.
                                    let final_end = if result[end_end..].starts_with('\n') {
                                        end_end + 1
                                    } else {
                                        end_end
                                    };
                                    if earliest.as_ref().map(|(s, _, _)| abs < *s).unwrap_or(true) {
                                        earliest = Some((abs, final_end, tool.to_string()));
                                    }
                                    break;
                                }
                            }
                            search_end = eabs + 4;
                        }
                        break;
                    }
                }
                if abs + 4 >= result.len() {
                    break;
                }
                search_from = abs + 4;
            }
        }
        let Some((start, end, _tool)) = earliest else {
            break;
        };
        if end <= start || end > result.len() {
            break;
        }
        result.replace_range(start..end, "");
    }
    result
}

fn remove_orphaned_end_markers(content: &str) -> String {
    let mut result = content.to_string();
    for end_marker in [END_MARKER, LEGACY_END_MARKER] {
        while let Some(end_idx) = result.find(end_marker) {
            let start_idx = [START_MARKER, LEGACY_START_MARKER]
                .into_iter()
                .filter_map(|m| result.find(m))
                .min();
            let orphaned = match start_idx {
                None => true,
                Some(start) => end_idx < start,
            };
            if !orphaned {
                break;
            }
            result.replace_range(end_idx..end_idx + end_marker.len(), "");
        }
    }
    result
}

fn remove_orphaned_trace_mcp_content(content: &str) -> String {
    let start = [START_MARKER, LEGACY_START_MARKER]
        .into_iter()
        .filter_map(|m| content.find(m).map(|idx| (idx, m)))
        .min_by_key(|(idx, _)| *idx);
    let end = [END_MARKER, LEGACY_END_MARKER]
        .into_iter()
        .filter_map(|m| content.find(m).map(|idx| (idx, m)))
        .min_by_key(|(idx, _)| *idx);
    let (Some((start_idx, _)), Some((end_idx, end_marker))) = (start, end) else {
        return content.to_string();
    };
    if end_idx < start_idx {
        return content.to_string();
    }
    let before = &content[..start_idx];
    let marker_block = &content[start_idx..end_idx + end_marker.len()];
    let after = &content[end_idx + end_marker.len()..];
    let clean_before = filter_sections(&before.split('\n').collect::<Vec<_>>(), |heading, _, _| {
        is_trace_heading(heading)
    })
    .join("\n");
    let clean_after = filter_sections(&after.split('\n').collect::<Vec<_>>(), |heading, _, _| {
        is_trace_heading(heading)
    })
    .join("\n");
    format!("{clean_before}{marker_block}{clean_after}")
}

fn heading_level(line: &str) -> Option<usize> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && line.as_bytes().get(hashes) == Some(&b' ') {
        Some(hashes)
    } else {
        None
    }
}

fn is_trace_heading(line: &str) -> bool {
    // /^#{1,6}\s+trace(?:-mcp)?\s+Tool Routing\b/i
    let Some(level) = heading_level(line) else {
        return false;
    };
    let rest = line[level..].trim_start();
    let lower = rest.to_ascii_lowercase();
    lower.starts_with("trace tool routing") || lower.starts_with("trace-mcp tool routing")
}

fn is_competing_heading(line: &str) -> bool {
    let Some(level) = heading_level(line) else {
        return false;
    };
    let rest = line[level..].trim_start();
    COMPETING_HEADING_NAMES.iter().any(|name| {
        rest.len() >= name.len()
            && rest[..name.len()].eq_ignore_ascii_case(name)
            && rest[name.len()..]
                .chars()
                .next()
                .map(|c| !c.is_alphanumeric() && c != '_')
                .unwrap_or(true)
    })
}

fn body_has_competitor(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    COMPETING_HEADING_NAMES.iter().any(|name| {
        let needle = name.to_ascii_lowercase();
        let mut from = 0;
        while let Some(idx) = lower[from..].find(&needle) {
            let abs = from + idx;
            let before_ok = abs == 0
                || !lower[..abs]
                    .chars()
                    .last()
                    .map(|c| c.is_alphanumeric() || c == '_')
                    .unwrap_or(false);
            let after_idx = abs + needle.len();
            let after_ok = after_idx >= lower.len()
                || !lower[after_idx..]
                    .chars()
                    .next()
                    .map(|c| c.is_alphanumeric() || c == '_')
                    .unwrap_or(false);
            if before_ok && after_ok {
                return true;
            }
            from = abs + needle.len();
        }
        false
    })
}

fn lookahead_section(lines: &[&str], start: usize, level: usize) -> String {
    let mut buf: Vec<&str> = Vec::new();
    for line in lines.iter().skip(start) {
        if let Some(next_level) = heading_level(line) {
            if next_level <= level {
                break;
            }
        }
        buf.push(line);
    }
    buf.join("\n")
}

fn filter_sections<F>(lines: &[&str], should_remove: F) -> Vec<String>
where
    F: Fn(&str, usize, &str) -> bool,
{
    let mut output: Vec<String> = Vec::new();
    let mut skipping = false;
    let mut skip_level = 0usize;
    for (i, line) in lines.iter().enumerate() {
        if skipping {
            match heading_level(line) {
                Some(level) if level <= skip_level => skipping = false,
                _ => continue,
            }
        }
        if let Some(level) = heading_level(line) {
            let body = lookahead_section(lines, i + 1, level);
            if should_remove(line, level, &body) {
                skipping = true;
                skip_level = level;
                continue;
            }
        }
        output.push((*line).to_string());
    }
    output
}

fn remove_empty_parent_sections(lines: &[&str]) -> Vec<String> {
    let mut output: Vec<String> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(level) = heading_level(line) {
            let body = lookahead_section(lines, i + 1, level);
            if body.trim().is_empty() {
                continue;
            }
        }
        output.push((*line).to_string());
    }
    output
}

fn remove_competing_heading_sections(content: &str) -> String {
    let mut lines: Vec<&str> = content.split('\n').collect();
    let filtered = filter_sections(&lines, |heading, _, _| is_competing_heading(heading));
    let owned: Vec<String> = filtered;
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    let filtered = filter_sections(&refs, |heading, _, body| {
        if is_trace_heading(heading) {
            return false;
        }
        body_has_competitor(body)
    });
    let owned: Vec<String> = filtered;
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    let filtered = remove_empty_parent_sections(&refs);
    let final_lines: Vec<String> = filtered
        .into_iter()
        .filter(|line| {
            if heading_level(line).is_some() {
                return true;
            }
            !line
                .trim()
                .to_ascii_lowercase()
                .starts_with("two mcp tool sets are available")
        })
        .collect();
    lines.clear();
    final_lines.join("\n")
}

fn cleanup_whitespace(content: &str) -> String {
    let mut out = String::with_capacity(content.len());
    let mut newline_run = 0;
    for ch in content.chars() {
        if ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push(ch);
            }
        } else {
            newline_run = 0;
            out.push(ch);
        }
    }
    format!("{}\n", out.trim())
}

// ---------------------------------------------------------------------------
// IDE rules (ide-rules.ts)
// ---------------------------------------------------------------------------

pub fn install_cursor_rules(
    env: &ClientEnv,
    project_root: &Path,
    global: bool,
    dry_run: bool,
) -> InitStepResult {
    let base = if global {
        env.home().join(".cursor")
    } else {
        project_root.join(".cursor")
    };
    let rules_dir = base.join("rules");
    let file_path = rules_dir.join("trace.mdc");
    let legacy_file_path = rules_dir.join("trace-mcp.mdc");
    let existing = read_if_exists(&file_path)
        .ok()
        .flatten()
        .or_else(|| read_if_exists(&legacy_file_path).ok().flatten());
    let target_path = if legacy_file_path.exists() && !file_path.exists() {
        legacy_file_path.clone()
    } else {
        file_path.clone()
    };
    let rule = cursor_rule();
    let target = target_path.to_string_lossy().to_string();

    if dry_run {
        if let Some(existing) = existing {
            if existing == rule {
                return InitStepResult::new(target, "skipped", Some("Already up to date".into()));
            }
            return InitStepResult::new(
                target,
                "skipped",
                Some(format!("Would update {}", basename(&target_path))),
            );
        }
        return InitStepResult::new(
            file_path.to_string_lossy().to_string(),
            "skipped",
            Some("Would create trace.mdc".into()),
        );
    }

    if let Some(existing) = existing {
        if existing == rule {
            return InitStepResult::new(target, "already_configured", None);
        }
        let _ = std::fs::write(&target_path, &rule);
        return InitStepResult::new(target, "updated", None);
    }

    let _ = std::fs::create_dir_all(&rules_dir);
    let _ = std::fs::write(&file_path, &rule);
    InitStepResult::new(file_path.to_string_lossy().to_string(), "created", None)
}

pub fn install_windsurf_rules(
    env: &ClientEnv,
    project_root: &Path,
    global: bool,
    dry_run: bool,
) -> InitStepResult {
    let file_path = if global {
        env.home().join(".windsurfrules")
    } else {
        project_root.join(".windsurfrules")
    };
    let target = file_path.to_string_lossy().to_string();
    let existing = read_if_exists(&file_path).ok().flatten();
    let block = windsurf_block();
    let has_any_marker = existing
        .as_deref()
        .is_some_and(|text| text.contains(START_MARKER) || text.contains(LEGACY_START_MARKER));

    if dry_run {
        if existing.is_none() {
            return InitStepResult::new(
                target,
                "skipped",
                Some("Would create .windsurfrules".into()),
            );
        }
        if has_any_marker {
            return InitStepResult::new(target, "skipped", Some("Would update trace block".into()));
        }
        return InitStepResult::new(target, "skipped", Some("Would append trace block".into()));
    }

    let Some(existing) = existing else {
        let _ = std::fs::write(&file_path, format!("{block}\n"));
        return InitStepResult::new(target, "created", None);
    };

    if let Some((start, end)) = find_marker_span(&existing) {
        let mut updated = existing.clone();
        updated.replace_range(start..end, &block);
        if updated == existing {
            return InitStepResult::new(target, "already_configured", None);
        }
        let _ = std::fs::write(&file_path, &updated);
        return InitStepResult::new(target, "updated", None);
    }

    let separator = if existing.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let _ = std::fs::write(&file_path, format!("{existing}{separator}{block}\n"));
    InitStepResult::new(target, "updated", Some("Appended trace block".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clients::paths::Platform;
    use crate::clients::ClientEnv;

    fn env_for(root: &Path) -> ClientEnv {
        ClientEnv::new(root, root, Platform::Linux)
    }

    #[test]
    fn upserts_claude_md_block_idempotently() {
        let tmp = trace_testkit::TempDir::new("blocks-claude");
        let file = tmp.path().join("CLAUDE.md");
        let step = upsert_claude_md_block(&file, false);
        assert_eq!(step.action, "created");
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.starts_with("<!-- trace:start -->"));
        assert!(content.contains("## trace Tool Routing"));
        assert!(content.ends_with("<!-- trace:end -->\n"));
        // Second run is a no-op.
        let step = upsert_claude_md_block(&file, false);
        assert_eq!(step.action, "already_configured");
    }

    #[test]
    fn updates_existing_block_and_removes_competitor_sections() {
        let tmp = trace_testkit::TempDir::new("blocks-cleanup");
        let file = tmp.path().join("CLAUDE.md");
        std::fs::write(
            &file,
            "# Project\n\n## jcodemunch Tool Routing\n\nold stuff\n\n## Build\n\nkeep me\n\n<!-- trace-mcp:start -->\nold trace block\n<!-- trace-mcp:end -->\n",
        )
        .unwrap();
        let step = upsert_claude_md_block(&file, false);
        assert_eq!(step.action, "updated", "{step:?}");
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("# Project"));
        assert!(content.contains("keep me"));
        assert!(!content.contains("jcodemunch"));
        assert!(!content.contains("old trace block"));
        assert!(content.contains("<!-- trace:start -->"));
    }

    #[test]
    fn agents_md_uses_neutral_wording() {
        let tmp = trace_testkit::TempDir::new("blocks-agents");
        let file = tmp.path().join("AGENTS.md");
        let step = upsert_agents_md_block(&file, false);
        assert_eq!(step.action, "created");
        let content = std::fs::read_to_string(&file).unwrap();
        assert!(content.contains("host file-reading"));
        assert!(!content.contains("Read/Grep/Glob/Bash"));
    }

    #[test]
    fn dry_run_reports_without_writing() {
        let tmp = trace_testkit::TempDir::new("blocks-dry");
        let file = tmp.path().join("CLAUDE.md");
        let step = upsert_claude_md_block(&file, true);
        assert_eq!(step.action, "skipped");
        assert_eq!(step.detail.as_deref(), Some("Would create CLAUDE.md"));
        assert!(!file.exists());
    }

    #[test]
    fn cursor_rules_reuse_legacy_file_and_are_idempotent() {
        let tmp = trace_testkit::TempDir::new("rules-cursor");
        let rules = tmp.path().join(".cursor").join("rules");
        std::fs::create_dir_all(&rules).unwrap();
        let legacy = rules.join("trace-mcp.mdc");
        std::fs::write(&legacy, "old rule").unwrap();
        let env = env_for(tmp.path());
        let step = install_cursor_rules(&env, tmp.path(), false, false);
        assert_eq!(step.action, "updated");
        assert_eq!(step.target, legacy.to_string_lossy());
        assert!(std::fs::read_to_string(&legacy).unwrap().starts_with("---"));
        let step = install_cursor_rules(&env, tmp.path(), false, false);
        assert_eq!(step.action, "already_configured");
    }

    #[test]
    fn windsurf_rules_created_and_updated() {
        let tmp = trace_testkit::TempDir::new("rules-windsurf");
        let env = env_for(tmp.path());
        let step = install_windsurf_rules(&env, tmp.path(), false, false);
        assert_eq!(step.action, "created");
        let content = std::fs::read_to_string(tmp.path().join(".windsurfrules")).unwrap();
        assert!(content.contains("<!-- trace:start -->"));
        assert!(content.contains("## trace Tool Routing"));
        let step = install_windsurf_rules(&env, tmp.path(), false, false);
        assert_eq!(step.action, "already_configured");
    }
}
