// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQLite-backed execution state engine for the `trace_state_*` tools
//! (mirrors `src/state/state-engine.ts`, `schema.ts`, `serializer.ts`).

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};

use super::db::{data_path, now_iso, now_ms, open_sqlite};

const STATE_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS agent_states (
    task_id         TEXT PRIMARY KEY,
    goal            TEXT NOT NULL,
    status          TEXT NOT NULL,
    state_json      TEXT NOT NULL,
    version         INTEGER NOT NULL DEFAULT 1,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_state_revisions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id         TEXT NOT NULL,
    version         INTEGER NOT NULL,
    patch_json      TEXT NOT NULL,
    created_at      TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_state_checkpoints (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id         TEXT NOT NULL,
    label           TEXT NOT NULL,
    state_json      TEXT NOT NULL,
    created_at      TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_state_revisions_task_ver
    ON agent_state_revisions(task_id, version);

CREATE INDEX IF NOT EXISTS idx_state_checkpoints_task
    ON agent_state_checkpoints(task_id);
"#;

const REVISION_HISTORY_LIMIT: i64 = 200;
const FINISHED_STATE_RETENTION_DAYS: i64 = 30;

pub struct StateDb {
    conn: Connection,
}

fn is_plain_object(v: &Value) -> bool {
    v.is_object()
}

/// RFC 7396 JSON Merge Patch.
pub fn apply_json_merge_patch(target: &Value, patch: &Value) -> Value {
    if !is_plain_object(patch) {
        return patch.clone();
    }
    let mut result = match target {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
    };
    if let Value::Object(patch_map) = patch {
        for (key, patch_val) in patch_map {
            if patch_val.is_null() {
                result.remove(key);
            } else {
                let existing = result.get(key).cloned().unwrap_or(Value::Null);
                result.insert(key.clone(), apply_json_merge_patch(&existing, patch_val));
            }
        }
    }
    Value::Object(result)
}

fn valid_status(s: &str) -> bool {
    matches!(
        s,
        "in_progress" | "completed" | "failed" | "blocked" | "paused"
    )
}

fn valid_step_status(s: &str) -> bool {
    matches!(
        s,
        "pending" | "in_progress" | "completed" | "failed" | "skipped"
    )
}

/// Validate + default-normalise an `AgentExecutionState` like the TS Zod
/// schema (`src/state/schema.ts`). Unknown top-level fields are stripped;
/// facts/working_context pass through.
fn normalise_state(value: &Value) -> Result<Value> {
    let obj = value
        .as_object()
        .ok_or_else(|| TraceError::InvalidInput("state must be an object".into()))?;
    let task_id = obj
        .get("task_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| TraceError::InvalidInput("task_id: Required".into()))?;
    let goal = obj
        .get("goal")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| TraceError::InvalidInput("goal: Required".into()))?;
    let status = match obj.get("status") {
        None => "in_progress",
        Some(Value::String(s)) => s.as_str(),
        Some(_) => return Err(TraceError::InvalidInput("status: Expected string".into())),
    };
    if !valid_status(status) {
        return Err(TraceError::InvalidInput(format!(
            "status: Invalid enum value \"{status}\""
        )));
    }
    let plan_obj = match obj.get("plan") {
        None => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(TraceError::InvalidInput("plan: Expected object".into())),
    };
    let steps = match plan_obj.get("steps") {
        None => &[][..],
        Some(Value::Array(items)) => items.as_slice(),
        Some(_) => {
            return Err(TraceError::InvalidInput(
                "plan.steps: Expected array".into(),
            ))
        }
    };
    let mut steps_out = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        let s = step.as_object().ok_or_else(|| {
            TraceError::InvalidInput(format!("plan.steps.{idx}: Expected object"))
        })?;
        let id = s
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| TraceError::InvalidInput(format!("plan.steps.{idx}.id: Required")))?;
        let title = s
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| TraceError::InvalidInput(format!("plan.steps.{idx}.title: Required")))?;
        let step_status = match s.get("status") {
            None => "pending",
            Some(Value::String(v)) => v.as_str(),
            Some(_) => {
                return Err(TraceError::InvalidInput(format!(
                    "plan.steps.{idx}.status: Expected string"
                )))
            }
        };
        if !valid_step_status(step_status) {
            return Err(TraceError::InvalidInput(format!(
                "plan.steps.{idx}.status: Invalid enum value \"{step_status}\""
            )));
        }
        let mut m = Map::new();
        m.insert("id".into(), json!(id));
        m.insert("title".into(), json!(title));
        m.insert("status".into(), json!(step_status));
        if let Some(notes) = s.get("notes") {
            match notes {
                Value::String(n) => {
                    m.insert("notes".into(), json!(n));
                }
                _ => {
                    return Err(TraceError::InvalidInput(format!(
                        "plan.steps.{idx}.notes: Expected string"
                    )))
                }
            }
        }
        steps_out.push(Value::Object(m));
    }
    let mut plan_out = Map::new();
    plan_out.insert("steps".into(), Value::Array(steps_out));
    if let Some(active) = plan_obj.get("active_step_id") {
        if active.is_null() {
            // j() strips nulls; retain explicit null internally then strip at output.
            plan_out.insert("active_step_id".into(), Value::Null);
        } else if let Some(s) = active.as_str() {
            plan_out.insert("active_step_id".into(), json!(s));
        } else {
            return Err(TraceError::InvalidInput(
                "plan.active_step_id: Expected string".into(),
            ));
        }
    }

    let mut facts_out = match obj.get("facts") {
        None => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(TraceError::InvalidInput("facts: Expected object".into())),
    };
    for key in ["architecture_notes", "key_symbols", "learned_constraints"] {
        if !facts_out.contains_key(key) {
            facts_out.insert(key.into(), json!([]));
        }
    }
    for key in ["architecture_notes", "key_symbols", "learned_constraints"] {
        if let Some(v) = facts_out.get(key) {
            let items = v
                .as_array()
                .ok_or_else(|| TraceError::InvalidInput(format!("facts.{key}: Expected array")))?;
            if items.iter().any(|item| !item.is_string()) {
                return Err(TraceError::InvalidInput(format!(
                    "facts.{key}: Expected array of strings"
                )));
            }
        }
    }

    let mut wc_out = match obj.get("working_context") {
        None => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => {
            return Err(TraceError::InvalidInput(
                "working_context: Expected object".into(),
            ))
        }
    };
    for key in ["modified_files", "test_targets", "open_questions"] {
        if !wc_out.contains_key(key) {
            wc_out.insert(key.into(), json!([]));
        }
        let items = wc_out.get(key).and_then(Value::as_array).ok_or_else(|| {
            TraceError::InvalidInput(format!("working_context.{key}: Expected array"))
        })?;
        if items.iter().any(|item| !item.is_string()) {
            return Err(TraceError::InvalidInput(format!(
                "working_context.{key}: Expected array of strings"
            )));
        }
    }
    if let Some(diff) = wc_out.get("diff_summary") {
        if !diff.is_string() {
            return Err(TraceError::InvalidInput(
                "working_context.diff_summary: Expected string".into(),
            ));
        }
    }

    let blockers_obj = match obj.get("blockers_and_dead_ends") {
        None => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => {
            return Err(TraceError::InvalidInput(
                "blockers_and_dead_ends: Expected object".into(),
            ))
        }
    };
    let dead_ends = match blockers_obj.get("dead_ends") {
        None => &[][..],
        Some(Value::Array(items)) => items.as_slice(),
        Some(_) => {
            return Err(TraceError::InvalidInput(
                "blockers_and_dead_ends.dead_ends: Expected array".into(),
            ))
        }
    };
    let mut dead_ends_out = Vec::new();
    for (idx, de) in dead_ends.iter().enumerate() {
        let d = de.as_object().ok_or_else(|| {
            TraceError::InvalidInput(format!(
                "blockers_and_dead_ends.dead_ends.{idx}: Expected object"
            ))
        })?;
        let approach = d
            .get("approach")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                TraceError::InvalidInput(format!(
                    "blockers_and_dead_ends.dead_ends.{idx}.approach: Required"
                ))
            })?;
        let reason = d
            .get("reason")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                TraceError::InvalidInput(format!(
                    "blockers_and_dead_ends.dead_ends.{idx}.reason: Required"
                ))
            })?;
        let mut m = Map::new();
        m.insert("approach".into(), json!(approach));
        m.insert("reason".into(), json!(reason));
        if let Some(ts) = d.get("timestamp") {
            match ts {
                Value::String(s) => {
                    m.insert("timestamp".into(), json!(s));
                }
                _ => {
                    return Err(TraceError::InvalidInput(format!(
                        "blockers_and_dead_ends.dead_ends.{idx}.timestamp: Expected string"
                    )))
                }
            }
        }
        dead_ends_out.push(Value::Object(m));
    }
    let mut blockers_out = Map::new();
    if let Some(last_error) = blockers_obj.get("last_error") {
        if last_error.is_null() || last_error.is_string() {
            blockers_out.insert("last_error".into(), last_error.clone());
        } else {
            return Err(TraceError::InvalidInput(
                "blockers_and_dead_ends.last_error: Expected string".into(),
            ));
        }
    }
    blockers_out.insert("dead_ends".into(), Value::Array(dead_ends_out));

    let mut out = Map::new();
    out.insert("task_id".into(), json!(task_id));
    out.insert("goal".into(), json!(goal));
    out.insert("status".into(), json!(status));
    out.insert("plan".into(), Value::Object(plan_out));
    out.insert("facts".into(), Value::Object(facts_out));
    out.insert("working_context".into(), Value::Object(wc_out));
    out.insert("blockers_and_dead_ends".into(), Value::Object(blockers_out));
    if let Some(next) = obj.get("next_action") {
        if next.is_null() || next.is_string() {
            out.insert("next_action".into(), next.clone());
        } else {
            return Err(TraceError::InvalidInput(
                "next_action: Expected string".into(),
            ));
        }
    }
    if let Some(metadata) = obj.get("metadata") {
        if let Value::Object(m) = metadata {
            out.insert("metadata".into(), Value::Object(m.clone()));
        } else if !metadata.is_null() {
            return Err(TraceError::InvalidInput("metadata: Expected object".into()));
        }
    }
    Ok(Value::Object(out))
}

pub struct StateEntry {
    pub state: Value,
    pub version: i64,
}

pub struct CheckpointInfo {
    pub id: i64,
    pub label: String,
    pub version: i64,
}

pub struct RollbackInfo {
    pub version: i64,
    pub rolled_back_to: String,
    pub state: Value,
}

impl StateDb {
    pub fn open() -> Result<Self> {
        let path = data_path("state.db");
        let conn = open_sqlite(&path, true)?;
        conn.execute_batch(STATE_DDL).map_err(TraceError::db)?;
        let db = Self { conn };
        db.prune_finished_states();
        Ok(db)
    }

    fn prune_finished_states(&self) {
        let cutoff = super::db::iso_from_ms(now_ms() - FINISHED_STATE_RETENTION_DAYS * 86_400_000);
        let stale: rusqlite::Result<Vec<String>> = (|| {
            let mut stmt = self.conn.prepare(
                "SELECT task_id FROM agent_states WHERE status IN ('completed','failed') AND updated_at < ?",
            )?;
            let rows = stmt.query_map([&cutoff], |r| r.get::<_, String>(0))?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })();
        let Ok(stale) = stale else { return };
        for task_id in stale {
            let _ = self.conn.execute(
                "DELETE FROM agent_state_checkpoints WHERE task_id = ?",
                [&task_id],
            );
            let _ = self.conn.execute(
                "DELETE FROM agent_state_revisions WHERE task_id = ?",
                [&task_id],
            );
            let _ = self
                .conn
                .execute("DELETE FROM agent_states WHERE task_id = ?", [&task_id]);
        }
    }

    fn trim_revisions(&self, task_id: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM agent_state_revisions WHERE task_id = ?1 AND id NOT IN (\
               SELECT id FROM agent_state_revisions WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2)",
            params![task_id, REVISION_HISTORY_LIMIT],
        )?;
        Ok(())
    }

    pub fn init_state(
        &self,
        task_id: &str,
        goal: &str,
        initial_plan: Option<&[String]>,
    ) -> Result<Value> {
        let now = now_iso();
        let mut steps = Vec::new();
        let mut active_step_id: Option<String> = None;
        if let Some(plan) = initial_plan {
            if !plan.is_empty() {
                for (idx, title) in plan.iter().enumerate() {
                    let id = format!("step_{}", idx + 1);
                    let status = if idx == 0 { "in_progress" } else { "pending" };
                    steps.push(json!({
                        "id": id,
                        "title": title.trim(),
                        "status": status,
                    }));
                }
                active_step_id = Some("step_1".to_string());
            }
        }
        let next_action = steps
            .first()
            .and_then(|s| s.get("title"))
            .cloned()
            .unwrap_or(Value::Null);
        let raw_state = json!({
            "task_id": task_id,
            "goal": goal,
            "status": "in_progress",
            "plan": {
                "steps": steps,
                "active_step_id": active_step_id,
            },
            "facts": {
                "architecture_notes": [],
                "key_symbols": [],
                "learned_constraints": [],
            },
            "working_context": {
                "modified_files": [],
                "test_targets": [],
                "open_questions": [],
            },
            "blockers_and_dead_ends": {
                "last_error": Value::Null,
                "dead_ends": [],
            },
            "next_action": next_action,
            "metadata": {},
        });
        let validated = normalise_state(&raw_state)?;
        let state_json = validated.to_string();
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        tx.execute(
            "INSERT INTO agent_states (task_id, goal, status, state_json, version, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5) \
             ON CONFLICT(task_id) DO UPDATE SET \
               goal = excluded.goal, status = excluded.status, \
               state_json = excluded.state_json, \
               version = agent_states.version + 1, updated_at = excluded.updated_at",
            params![task_id, goal, validated["status"].as_str().unwrap_or("in_progress"), state_json, now],
        )
        .map_err(TraceError::db)?;
        tx.execute(
            "INSERT INTO agent_state_revisions (task_id, version, patch_json, created_at) \
             VALUES (?1, 1, ?2, ?3)",
            params![
                task_id,
                json!({"init": true, "state": validated}).to_string(),
                now
            ],
        )
        .map_err(TraceError::db)?;
        self.trim_revisions(task_id).map_err(TraceError::db)?;
        tx.commit().map_err(TraceError::db)?;
        Ok(validated)
    }

    pub fn get_state(&self, task_id: &str) -> Result<Option<StateEntry>> {
        let row: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT state_json, version FROM agent_states WHERE task_id = ?1",
                [task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(TraceError::db)?;
        let Some((state_json, version)) = row else {
            return Ok(None);
        };
        let parsed: Value = serde_json::from_str(&state_json).map_err(|e| {
            TraceError::Parse(format!("Corrupt state JSON for task {task_id}: {e}"))
        })?;
        let state = normalise_state(&parsed)?;
        Ok(Some(StateEntry { state, version }))
    }

    fn save_patch(
        &self,
        task_id: &str,
        next_state: &Value,
        next_version: i64,
        patch_json: &str,
    ) -> Result<()> {
        let now = now_iso();
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        tx.execute(
            "UPDATE agent_states SET goal = ?1, status = ?2, state_json = ?3, version = ?4, \
             updated_at = ?5 WHERE task_id = ?6",
            params![
                next_state["goal"].as_str().unwrap_or(""),
                next_state["status"].as_str().unwrap_or("in_progress"),
                next_state.to_string(),
                next_version,
                now,
                task_id
            ],
        )
        .map_err(TraceError::db)?;
        tx.execute(
            "INSERT INTO agent_state_revisions (task_id, version, patch_json, created_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![task_id, next_version, patch_json, now],
        )
        .map_err(TraceError::db)?;
        self.trim_revisions(task_id).map_err(TraceError::db)?;
        tx.commit().map_err(TraceError::db)?;
        Ok(())
    }

    pub fn patch_state(&self, task_id: &str, patch: &Value) -> Result<(i64, Value)> {
        let current = self.get_state(task_id)?.ok_or_else(|| {
            TraceError::NotFound(format!(
                "Task state not found for task_id: \"{task_id}\". Call trace_state_init first."
            ))
        })?;
        let merged = apply_json_merge_patch(&current.state, patch);
        let next_state = normalise_state(&merged).map_err(|e| {
            TraceError::InvalidInput(format!("Invalid state after applying patch: {e}"))
        })?;
        let next_version = current.version + 1;
        let patch_json = patch.to_string();
        self.save_patch(task_id, &next_state, next_version, &patch_json)?;
        Ok((next_version, next_state))
    }

    pub fn create_checkpoint(&self, task_id: &str, label: &str) -> Result<CheckpointInfo> {
        let current = self.get_state(task_id)?.ok_or_else(|| {
            TraceError::NotFound(format!("Task state not found for task_id: \"{task_id}\"."))
        })?;
        let now = now_iso();
        let trimmed = label.trim();
        self.conn
            .execute(
                "INSERT INTO agent_state_checkpoints (task_id, label, state_json, created_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![task_id, trimmed, current.state.to_string(), now],
            )
            .map_err(TraceError::db)?;
        Ok(CheckpointInfo {
            id: self.conn.last_insert_rowid(),
            label: trimmed.to_string(),
            version: current.version,
        })
    }

    pub fn rollback_to_checkpoint(&self, task_id: &str, checkpoint: &str) -> Result<RollbackInfo> {
        let mut row: Option<(i64, String, String)> = None;
        if checkpoint.chars().all(|c| c.is_ascii_digit()) && !checkpoint.is_empty() {
            if let Ok(id) = checkpoint.parse::<i64>() {
                row = self
                    .conn
                    .query_row(
                        "SELECT id, label, state_json FROM agent_state_checkpoints \
                         WHERE task_id = ?1 AND id = ?2",
                        params![task_id, id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()
                    .map_err(TraceError::db)?;
            }
        }
        if row.is_none() {
            row = self
                .conn
                .query_row(
                    "SELECT id, label, state_json FROM agent_state_checkpoints \
                     WHERE task_id = ?1 AND label = ?2 ORDER BY id DESC LIMIT 1",
                    params![task_id, checkpoint.trim()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(TraceError::db)?;
        }
        let Some((cp_id, label, state_json)) = row else {
            return Err(TraceError::NotFound(format!(
                "Checkpoint \"{checkpoint}\" not found for task_id: \"{task_id}\"."
            )));
        };
        let parsed: Value = serde_json::from_str(&state_json)
            .map_err(|e| TraceError::Parse(format!("Corrupt checkpoint state: {e}")))?;
        let restored = normalise_state(&parsed)?;
        let current = self.get_state(task_id)?;
        let next_version = current.map(|c| c.version + 1).unwrap_or(1);
        let patch_json =
            json!({"rollback_to_checkpoint": label, "checkpoint_id": cp_id}).to_string();
        self.save_patch(task_id, &restored, next_version, &patch_json)?;
        Ok(RollbackInfo {
            version: next_version,
            rolled_back_to: label,
            state: restored,
        })
    }

    pub fn add_dead_end(
        &self,
        task_id: &str,
        reason: &str,
        approach: Option<&str>,
    ) -> Result<(i64, Value)> {
        let current = self.get_state(task_id)?.ok_or_else(|| {
            TraceError::NotFound(format!("Task state not found for task_id: \"{task_id}\"."))
        })?;
        let next_action = current
            .state
            .get("next_action")
            .and_then(Value::as_str)
            .unwrap_or("");
        let approach = approach
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(if next_action.is_empty() {
                None
            } else {
                Some(next_action)
            })
            .unwrap_or("Current approach");
        let dead_end = json!({
            "approach": approach,
            "reason": reason.trim(),
            "timestamp": now_iso(),
        });
        let mut dead_ends = current
            .state
            .pointer("/blockers_and_dead_ends/dead_ends")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        dead_ends.push(dead_end);
        let patch = json!({
            "blockers_and_dead_ends": {
                "dead_ends": dead_ends,
                "last_error": reason.trim(),
            }
        });
        self.patch_state(task_id, &patch)
    }

    pub fn list_states(&self, limit: i64) -> Result<Vec<Value>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT task_id, goal, status, state_json, version, updated_at \
                 FROM agent_states ORDER BY updated_at DESC LIMIT ?1",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([limit], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            let (task_id, goal, status, state_json, version, updated_at) =
                r.map_err(TraceError::db)?;
            let active_step_id = serde_json::from_str::<Value>(&state_json)
                .ok()
                .and_then(|v| v.pointer("/plan/active_step_id").cloned())
                .unwrap_or(Value::Null);
            out.push(json!({
                "taskId": task_id,
                "goal": goal,
                "status": status,
                "version": version,
                "activeStepId": active_step_id,
                "updatedAt": updated_at,
            }));
        }
        Ok(out)
    }
}

// ── Markdown serializer (`src/state/serializer.ts`) ────────────────────────

fn format_step(step: &Value, active_step_id: Option<&str>) -> String {
    let id = step.get("id").and_then(Value::as_str).unwrap_or("");
    let title = step.get("title").and_then(Value::as_str).unwrap_or("");
    let status = step
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("pending");
    let mut mark = " ";
    let mut suffix = "";
    if status == "completed" {
        mark = "x";
    } else if status == "in_progress" || active_step_id == Some(id) {
        mark = ">";
        suffix = " *(active)*";
    } else if status == "failed" {
        mark = "!";
        suffix = " *(failed)*";
    } else if status == "skipped" {
        mark = "-";
        suffix = " *(skipped)*";
    }
    let note = step
        .get("notes")
        .and_then(Value::as_str)
        .map(|n| format!(" — *{n}*"))
        .unwrap_or_default();
    format!("- [{mark}] {title}{suffix}{note}")
}

pub fn serialize_plan(plan: &Value) -> String {
    let steps = plan
        .get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if steps.is_empty() {
        return String::new();
    }
    let completed = steps
        .iter()
        .filter(|s| s.get("status").and_then(Value::as_str) == Some("completed"))
        .count();
    let total = steps.len();
    let active = plan.get("active_step_id").and_then(Value::as_str);
    let mut lines = vec![format!("## Plan ({completed}/{total})")];
    for step in &steps {
        lines.push(format_step(step, active));
    }
    lines.join("\n")
}

pub fn serialize_state_to_markdown(state: &Value, version: i64) -> String {
    let mut parts: Vec<String> = Vec::new();
    let task_id = state.get("task_id").and_then(Value::as_str).unwrap_or("");
    let status = state.get("status").and_then(Value::as_str).unwrap_or("");
    let goal = state.get("goal").and_then(Value::as_str).unwrap_or("");
    parts.push(format!("# State: {task_id} (v{version} • {status})"));
    parts.push(format!("**Goal:** {goal}"));
    if let Some(next) = state.get("next_action").and_then(Value::as_str) {
        if !next.is_empty() {
            parts.push(format!("**Next Action:** {next}"));
        }
    }
    if let Some(plan) = state.get("plan") {
        let plan_md = serialize_plan(plan);
        if !plan_md.is_empty() {
            parts.push(plan_md);
        }
    }
    let mut wc_lines: Vec<String> = Vec::new();
    if let Some(wc) = state.get("working_context").and_then(Value::as_object) {
        if let Some(files) = wc.get("modified_files").and_then(Value::as_array) {
            if !files.is_empty() {
                let joined = files
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|f| format!("`{f}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                wc_lines.push(format!("- **Modified:** {joined}"));
            }
        }
        if let Some(diff) = wc.get("diff_summary").and_then(Value::as_str) {
            if !diff.is_empty() {
                wc_lines.push(format!("- **Diff:** {diff}"));
            }
        }
        if let Some(targets) = wc.get("test_targets").and_then(Value::as_array) {
            if !targets.is_empty() {
                let joined = targets
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|t| format!("`{t}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                wc_lines.push(format!("- **Tests:** {joined}"));
            }
        }
        if let Some(questions) = wc.get("open_questions").and_then(Value::as_array) {
            if !questions.is_empty() {
                let joined = questions
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ");
                wc_lines.push(format!("- **Open Questions:** {joined}"));
            }
        }
    }
    if !wc_lines.is_empty() {
        parts.push(format!("## Working Context\n{}", wc_lines.join("\n")));
    }
    let mut fact_lines: Vec<String> = Vec::new();
    if let Some(facts) = state.get("facts").and_then(Value::as_object) {
        if let Some(notes) = facts.get("architecture_notes").and_then(Value::as_array) {
            for note in notes.iter().filter_map(Value::as_str) {
                fact_lines.push(format!("- {note}"));
            }
        }
        if let Some(symbols) = facts.get("key_symbols").and_then(Value::as_array) {
            if !symbols.is_empty() {
                let joined = symbols
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                fact_lines.push(format!("- **Key Symbols:** {joined}"));
            }
        }
        if let Some(constraints) = facts.get("learned_constraints").and_then(Value::as_array) {
            for c in constraints.iter().filter_map(Value::as_str) {
                fact_lines.push(format!("- **Constraint:** {c}"));
            }
        }
    }
    if !fact_lines.is_empty() {
        parts.push(format!("## Facts\n{}", fact_lines.join("\n")));
    }
    let mut b_lines: Vec<String> = Vec::new();
    if let Some(b) = state
        .get("blockers_and_dead_ends")
        .and_then(Value::as_object)
    {
        if let Some(err) = b.get("last_error").and_then(Value::as_str) {
            if !err.is_empty() {
                b_lines.push(format!("- **Last Error:** {err}"));
            }
        }
        if let Some(dead_ends) = b.get("dead_ends").and_then(Value::as_array) {
            for de in dead_ends {
                let approach = de.get("approach").and_then(Value::as_str).unwrap_or("");
                let reason = de.get("reason").and_then(Value::as_str).unwrap_or("");
                b_lines.push(format!(
                    "- **Avoid approach:** \"{approach}\" — *Reason: {reason}*"
                ));
            }
        }
    }
    if !b_lines.is_empty() {
        parts.push(format!("## Dead Ends & Blockers\n{}", b_lines.join("\n")));
    }
    parts.join("\n\n")
}
