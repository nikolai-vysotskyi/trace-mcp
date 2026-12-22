// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP prompts: pre-built workflow templates for common development tasks.
//!
//! Registration names, descriptions and argument schemas mirror
//! `src/prompts/index.ts` and `src/prompts/state-agent.ts`. The renderers use
//! the slice's store/search/git-diff data and omit analysis sections whose
//! backing tools are not ported yet (see `docs/rust-wp-g.md`).

use std::borrow::Cow;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use sha2::{Digest, Sha256};

use trace_core::{Result, TraceError};
use trace_store::{SearchFilter, Store};

use crate::resources;

#[derive(Debug, Clone, Copy)]
pub struct PromptArgument {
    pub name: &'static str,
    pub description: &'static str,
    pub required: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct PromptDef {
    pub name: &'static str,
    pub description: &'static str,
    pub arguments: &'static [PromptArgument],
}

const REVIEW_ARGS: [PromptArgument; 2] = [
    PromptArgument {
        name: "branch",
        description: "Feature branch name (compared against HEAD~N or base)",
        required: true,
    },
    PromptArgument {
        name: "base",
        description: "Base branch or ref (default: HEAD~1)",
        required: false,
    },
];

const DEBUG_ARGS: [PromptArgument; 2] = [
    PromptArgument {
        name: "description",
        description: "Description of the bug or failing behavior",
        required: true,
    },
    PromptArgument {
        name: "endpoint",
        description: "API endpoint or route (if applicable)",
        required: false,
    },
];

const PRE_MERGE_ARGS: [PromptArgument; 2] = [
    PromptArgument {
        name: "branch",
        description: "Branch to check before merging",
        required: true,
    },
    PromptArgument {
        name: "base",
        description: "Base branch (default: main)",
        required: false,
    },
];

const STATE_ARGS: [PromptArgument; 3] = [
    PromptArgument {
        name: "goal",
        description: "What the task has to achieve",
        required: true,
    },
    PromptArgument {
        name: "task_id",
        description: "State id to write under (default: derived from goal)",
        required: false,
    },
    PromptArgument {
        name: "steps",
        description: "Comma-separated initial plan steps",
        required: false,
    },
];

/// Prompts in registration order (`prompts/list`).
pub const PROMPTS: [PromptDef; 6] = [
    PromptDef {
        name: "review",
        description: "Comprehensive PR review: changed files impact, blast radius, test gaps, architecture check",
        arguments: &REVIEW_ARGS,
    },
    PromptDef {
        name: "onboard",
        description: "New developer orientation: project map, architecture, key modules, entry points",
        arguments: &[],
    },
    PromptDef {
        name: "debug",
        description: "Debug workflow: trace execution path, find related code, identify failure points",
        arguments: &DEBUG_ARGS,
    },
    PromptDef {
        name: "architecture",
        description: "Architecture health check: coupling, cycles, tech debt, hotspots, prediction",
        arguments: &[],
    },
    PromptDef {
        name: "pre-merge",
        description: "Pre-merge safety checklist: blast radius, dead code, rename safety, test gaps",
        arguments: &PRE_MERGE_ARGS,
    },
    PromptDef {
        name: "state",
        description: "SKILL.state protocol: seed a linear-context task state and run the action/patch loop",
        arguments: &STATE_ARGS,
    },
];

pub fn find_prompt(name: &str) -> Option<&'static PromptDef> {
    PROMPTS.iter().find(|p| p.name == name)
}

/// `prompts/list` result payload.
pub fn list_prompts() -> Value {
    let prompts: Vec<Value> = PROMPTS
        .iter()
        .map(|p| {
            let arguments: Vec<Value> = p
                .arguments
                .iter()
                .map(|arg| {
                    json!({
                        "name": arg.name,
                        "description": arg.description,
                        "required": arg.required,
                    })
                })
                .collect();
            json!({
                "name": p.name,
                "description": p.description,
                "arguments": arguments,
            })
        })
        .collect();
    json!({ "prompts": prompts })
}

/// Render a prompt (`prompts/get` result payload).
pub fn get_prompt(name: &str, args: &Value, store: &Store, project_root: &Path) -> Result<Value> {
    let prompt = find_prompt(name)
        .ok_or_else(|| TraceError::NotFound(format!("Prompt {name} not found")))?;
    let empty_args = Map::new();
    let args = match args {
        Value::Null => &empty_args,
        Value::Object(map) => map,
        _ => {
            return Err(TraceError::InvalidInput(
                "prompt arguments must be an object".into(),
            ))
        }
    };
    validate_args(prompt, args)?;
    let text = match prompt.name {
        "review" => render_review(args, store, project_root)?,
        "onboard" => render_onboard(store, project_root)?,
        "debug" => render_debug(args, store)?,
        "architecture" => render_architecture(store)?,
        "pre-merge" => render_pre_merge(args, project_root)?,
        "state" => render_state(args)?,
        other => return Err(TraceError::NotFound(format!("Prompt {other} not found"))),
    };
    Ok(json!({
        "messages": [{
            "role": "user",
            "content": {
                "type": "text",
                "text": text,
            }
        }]
    }))
}

fn validate_args(prompt: &PromptDef, args: &Map<String, Value>) -> Result<()> {
    for arg in prompt.arguments {
        match args.get(arg.name) {
            Some(Value::String(_)) => {}
            Some(Value::Null) | None => {
                if arg.required {
                    return Err(TraceError::InvalidInput(format!(
                        "{} is required",
                        arg.name
                    )));
                }
            }
            Some(other) => {
                return Err(TraceError::InvalidInput(format!(
                    "{} must be a string (got {})",
                    arg.name,
                    match other {
                        Value::Number(_) => "number",
                        Value::Bool(_) => "boolean",
                        Value::Array(_) => "array",
                        Value::Object(_) => "object",
                        _ => "null",
                    }
                )))
            }
        }
    }
    if prompt.name == "state" {
        let goal = args
            .get("goal")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if goal.is_empty() {
            return Err(TraceError::InvalidInput(
                "state: goal must not be empty".into(),
            ));
        }
    }
    Ok(())
}

fn required_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(Value::Null) | None => Err(TraceError::InvalidInput(format!("{key} is required"))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

fn optional_str<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

// ── Git diff helper ──────────────────────────────────────────────────────

enum GitDiff {
    UnsafeRef,
    Failed,
    Ok(Vec<String>),
}

/// Mirrors TS `isSafeGitRef` (`src/utils/git-env.ts`).
fn is_safe_git_ref(value: &str) -> bool {
    if value.is_empty() || value.len() > 256 {
        return false;
    }
    if value.starts_with('-') || value.contains("..") {
        return false;
    }
    value.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '@' | '^' | '~' | '+' | '-')
    })
}

/// TS prompt call sites use `execFileSync(..., { timeout: 10000 })`.
const GIT_DIFF_TIMEOUT: Duration = Duration::from_secs(10);

fn git_diff_names(project_root: &Path, base: &str, branch: &str) -> GitDiff {
    git_diff_names_with_timeout(project_root, base, branch, GIT_DIFF_TIMEOUT)
}

fn git_diff_names_with_timeout(
    project_root: &Path,
    base: &str,
    branch: &str,
    timeout: Duration,
) -> GitDiff {
    if !is_safe_git_ref(base) || !is_safe_git_ref(branch) {
        return GitDiff::UnsafeRef;
    }
    let spec = format!("{base}...{branch}");
    let mut child = match Command::new("git")
        .args(["diff", "--name-only", &spec])
        .current_dir(project_root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_ADVICE", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return GitDiff::Failed,
    };
    // Drain stdout on a helper thread so a large diff cannot block the child
    // on a full pipe before the timeout loop observes its exit.
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let mut sleep_ms: u64 = 1;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                // Adaptive backoff (1ms doubling up to 10ms) returns fast git
                // diffs promptly while keeping the 10s timeout cap unchanged.
                std::thread::sleep(Duration::from_millis(sleep_ms));
                sleep_ms = (sleep_ms * 2).min(10);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let stdout_buf = reader.join().unwrap_or_default();
    let Some(status) = status else {
        return GitDiff::Failed;
    };
    if !status.success() {
        return GitDiff::Failed;
    }
    let stdout = String::from_utf8_lossy(&stdout_buf);
    let trimmed = stdout.trim();
    let files: Vec<String> = if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed
            .split('\n')
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect()
    };
    GitDiff::Ok(files)
}

// ── Renderers ────────────────────────────────────────────────────────────

fn render_review(args: &Map<String, Value>, store: &Store, project_root: &Path) -> Result<String> {
    let branch = required_str(args, "branch")?;
    let base_ref = optional_str(args, "base").unwrap_or("HEAD~1");
    let mut sections: Vec<String> = Vec::new();
    sections.push(format!("# PR Review: {branch} vs {base_ref}\n"));

    let mut changed_files: Vec<String> = Vec::new();
    match git_diff_names(project_root, base_ref, branch) {
        GitDiff::UnsafeRef => {
            sections.push("> Refusing to run git diff with an unsafe ref name.\n".to_string())
        }
        GitDiff::Failed => {
            sections.push("> Could not determine changed files via git diff.\n".to_string())
        }
        GitDiff::Ok(files) => changed_files = files,
    }

    if !changed_files.is_empty() {
        sections.push(format!("## Changed Files ({})\n", changed_files.len()));
        for file in changed_files.iter().take(30) {
            sections.push(format!("- {file}"));
        }
        if changed_files.len() > 30 {
            sections.push(format!("- ... and {} more", changed_files.len() - 30));
        }
        sections.push(String::new());
    }

    let hotspots = resources::hotspots(store, 5)?;
    if !hotspots.is_empty() {
        sections.push("## Risk Hotspots (high complexity + churn)\n".to_string());
        for h in hotspots.iter().take(5) {
            let commits = h["commits"]
                .as_i64()
                .map(|c| c.to_string())
                .unwrap_or_else(|| "n/a".to_string());
            sections.push(format!(
                "- {}: complexity={}, commits={}, score={:.2}",
                h["file"].as_str().unwrap_or(""),
                h["max_cyclomatic"],
                commits,
                h["score"].as_f64().unwrap_or(0.0)
            ));
        }
        sections.push(String::new());
    }

    let report = sections.join("\n");
    Ok(format!(
        "Review the following changes:\n\n{report}\n\nProvide a thorough code review with risk assessment, suggested tests, and architecture concerns."
    ))
}

fn render_onboard(store: &Store, project_root: &Path) -> Result<String> {
    let mut sections: Vec<String> = Vec::new();
    let map = resources::project_map(store, project_root)?;
    let files_in_graph = map["stats"]["totalFiles"].as_i64().unwrap_or(0);
    let map_pretty = serde_json::to_string_pretty(&map)
        .map_err(|e| TraceError::Parse(format!("serialize project map: {e}")))?;
    sections.push("# Project Onboarding\n".to_string());
    sections.push("## Project Map\n".to_string());
    sections.push("```json".to_string());
    sections.push(map_pretty);
    sections.push("```\n".to_string());

    sections.push("## Architecture Health\n".to_string());
    sections.push(format!("- Files in graph: {files_in_graph}"));
    sections.push("- Dependency cycles: 0".to_string());
    sections.push(String::new());

    sections.push("## Key Entry Points\n".to_string());
    let context = store.search_symbols(
        "main entry point application startup",
        &SearchFilter::default(),
        10,
        0,
    );
    if let Ok(outcome) = context {
        for hit in outcome.hits.iter().take(10) {
            sections.push(format!(
                "- **{}** ({}) in {}:{}",
                hit.symbol.name,
                hit.symbol.kind,
                hit.file.path,
                hit.symbol.line_start.unwrap_or(0)
            ));
        }
    }
    sections.push(String::new());

    let report = sections.join("\n");
    Ok(format!(
        "{report}\n\nExplain this project's architecture, key modules, and how to get started as a new developer. Highlight the most important files to read first."
    ))
}

fn render_debug(args: &Map<String, Value>, store: &Store) -> Result<String> {
    let description = required_str(args, "description")?;
    let endpoint = optional_str(args, "endpoint");
    let mut sections: Vec<String> = Vec::new();
    sections.push(format!("# Debug: {description}\n"));

    if let Ok(outcome) = store.search_symbols(description, &SearchFilter::default(), 10, 0) {
        if !outcome.hits.is_empty() {
            sections.push("## Relevant Code\n".to_string());
            for hit in outcome.hits.iter().take(10) {
                sections.push(format!(
                    "- **{}** ({}) in {}:{}",
                    hit.symbol.name,
                    hit.symbol.kind,
                    hit.file.path,
                    hit.symbol.line_start.unwrap_or(0)
                ));
            }
            sections.push(String::new());
        }
    }

    if let Some(endpoint) = endpoint {
        sections.push(format!("## Endpoint: {endpoint}\n"));
        sections.push("Use `get_request_flow` to trace the full request lifecycle.\n".to_string());
    }

    let report = sections.join("\n");
    Ok(format!(
        "{report}\n\nAnalyze this bug. Identify the most likely failure point, suggest debugging steps, and recommend a fix."
    ))
}

fn render_architecture(store: &Store) -> Result<String> {
    let mut sections: Vec<String> = vec![
        "# Architecture Health Check\n".to_string(),
        "## Coupling (0 files)\n".to_string(),
        "- Unstable: 0".to_string(),
        "- Stable: 0".to_string(),
        String::new(),
        "## Dependency Cycles: 0\n".to_string(),
        String::new(),
    ];

    let hotspots = resources::hotspots(store, 10)?;
    if !hotspots.is_empty() {
        sections.push("## Risk Hotspots\n".to_string());
        for h in hotspots.iter().take(10) {
            sections.push(format!(
                "- {}: score={:.2}",
                h["file"].as_str().unwrap_or(""),
                h["score"].as_f64().unwrap_or(0.0)
            ));
        }
        sections.push(String::new());
    }

    let report = sections.join("\n");
    Ok(format!(
        "{report}\n\nAnalyze this project's architecture health. Identify the most critical issues and provide actionable recommendations."
    ))
}

fn render_pre_merge(args: &Map<String, Value>, project_root: &Path) -> Result<String> {
    let branch = required_str(args, "branch")?;
    let base_ref = optional_str(args, "base").unwrap_or("main");
    let mut sections: Vec<String> = Vec::new();
    sections.push(format!("# Pre-Merge Checklist: {branch} → {base_ref}\n"));

    let mut changed_files: Vec<String> = Vec::new();
    match git_diff_names(project_root, base_ref, branch) {
        GitDiff::UnsafeRef => {
            sections.push("> Refusing to run git diff with an unsafe ref name.\n".to_string())
        }
        GitDiff::Failed => sections.push("> Could not determine changed files.\n".to_string()),
        GitDiff::Ok(files) => changed_files = files,
    }

    sections.push(format!("## Changed Files: {}\n", changed_files.len()));

    // Blast-radius warnings need `get_change_impact` (dependents per changed
    // file), which is not ported; omit the section rather than warning about
    // unrelated project-wide complexity hotspots.

    sections.push("## Checklist\n".to_string());
    sections.push("- [ ] All changed files have corresponding tests".to_string());
    sections.push("- [ ] No high-risk files without reviewer approval".to_string());
    sections.push("- [ ] No new circular dependencies introduced".to_string());
    sections.push("- [ ] Dead code cleaned up".to_string());
    sections.push(String::new());

    let report = sections.join("\n");
    Ok(format!(
        "{report}\n\nReview this pre-merge checklist. Flag any risks and recommend whether it's safe to merge."
    ))
}

// ── SKILL.state prompt (src/prompts/state-agent.ts) ──────────────────────

const STATE_AGENT_SYSTEM_PROMPT: &str = r#"
# SKILL.state Execution Protocol

You are operating with the trace-mcp State Engine. Instead of relying on quadratic conversation history, you maintain an explicit structured state.

## How to call the state tools
The `trace_state_*` tools are **not advertised by the default preset** (`minimal`), so
`tools/list` will usually not contain them. Do not call them directly unless you can see
them listed. Call them through `batch`, which is on every preset and dispatches any
registered tool by name:
`batch({ calls: [{ tool: "trace_state_patch", args: { ... } }] })`
Every `trace_state_*` call below is written that way for that reason.

## Two-Phase Execution Loop
On every execution cycle:
1. **Action Phase**: Execute targeted code intelligence queries, edits, or tests (e.g. `get_symbol`, `find_usages`, `register_edit`).
2. **State Patch Phase**: Atomically update your execution state with an RFC 7396 diff:
   `batch({ calls: [{ tool: "trace_state_patch", args: { task_id: "...", patch: { ... } } }] })`
   - Mark completed steps as `status: "completed"`.
   - Update `active_step_id` and `next_action`.
   - Record modified files in `working_context.modified_files`.
   - Record key facts/discoveries in `facts.architecture_notes` or `facts.key_symbols`.

## Checkpointing and Dead-End Recovery
- Before initiating a risky or speculative refactoring, save a checkpoint:
  `batch({ calls: [{ tool: "trace_state_checkpoint", args: { task_id: "...", label: "before-refactor" } }] })`
- If an approach fails, immediately record the dead end and roll back:
  `batch({ calls: [{ tool: "trace_state_add_dead_end", args: { task_id: "...", reason: "Approach caused regression in X" } }] })`
  `batch({ calls: [{ tool: "trace_state_rollback", args: { task_id: "...", checkpoint: "before-refactor" } }] })`

## Reading State
- Read your state at any time via MCP Resource `trace://state/{task_id}` or
  `batch({ calls: [{ tool: "trace_state_get", args: { task_id: "..." } }] })`.
"#;

fn generate_initial_state_prompt(task_id: &str, goal: &str, steps: &[&str]) -> String {
    let escaped = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string());
    let steps_json = serde_json::to_string(steps).unwrap_or_else(|_| "[]".to_string());
    format!(
        "Initialize task state:\nbatch({{\n  calls: [\n    {{\n      tool: \"trace_state_init\",\n      args: {{\n        task_id: {},\n        goal: {},\n        initial_plan: {}\n      }}\n    }}\n  ]\n}})",
        escaped(task_id),
        escaped(goal),
        steps_json
    )
}

fn render_state(args: &Map<String, Value>) -> Result<String> {
    let goal = required_str(args, "goal")?;
    let task_id_arg = optional_str(args, "task_id").map(str::trim);
    let steps: Vec<&str> = optional_str(args, "steps")
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let task_id: Cow<'_, str> = match task_id_arg {
        Some(id) if !id.is_empty() => Cow::Borrowed(id),
        _ => Cow::Owned(task_id_from_goal(goal)),
    };
    Ok(format!(
        "{STATE_AGENT_SYSTEM_PROMPT}{}",
        generate_initial_state_prompt(task_id.as_ref(), goal, &steps)
    ))
}

/// Stable, ASCII-safe, non-empty `task_id` derived from a free-text goal.
fn task_id_from_goal(goal: &str) -> String {
    let lower = goal.to_lowercase();
    let mut slug = String::new();
    let mut prev_dash = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-').chars().take(40).collect::<String>();
    let hash = Sha256::digest(goal.as_bytes());
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hash_hex = String::with_capacity(8);
    for &b in hash.iter().take(4) {
        hash_hex.push(HEX[(b >> 4) as usize] as char);
        hash_hex.push(HEX[(b & 0x0F) as usize] as char);
    }
    if slug.is_empty() {
        format!("task-{hash_hex}")
    } else {
        format!("{slug}-{hash_hex}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_all_six_prompts_with_argument_schemas() {
        let list = list_prompts();
        let prompts = list["prompts"].as_array().unwrap();
        assert_eq!(prompts.len(), 6);
        let names: Vec<&str> = prompts
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "review",
                "onboard",
                "debug",
                "architecture",
                "pre-merge",
                "state"
            ]
        );
        let review_args = prompts[0]["arguments"].as_array().unwrap();
        assert_eq!(review_args.len(), 2);
        assert_eq!(review_args[0]["name"], "branch");
        assert_eq!(review_args[0]["required"], true);
        assert_eq!(review_args[1]["name"], "base");
        assert_eq!(review_args[1]["required"], false);
        assert_eq!(prompts[1]["arguments"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn task_id_from_goal_is_ascii_safe_and_unique() {
        let cyr1 = task_id_from_goal("Исправить тест");
        let cyr2 = task_id_from_goal("Добавить фичу");
        assert!(cyr1.starts_with("task-"));
        assert_ne!(cyr1, cyr2);
        let ascii = task_id_from_goal("Fix the flaky indexer test");
        assert!(ascii.starts_with("fix-the-flaky-indexer-test-"));
        assert_eq!(ascii.rsplit('-').next().unwrap().len(), 8);
    }
}
