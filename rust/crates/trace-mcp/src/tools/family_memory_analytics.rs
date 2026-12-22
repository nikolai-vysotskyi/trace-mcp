// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Analytics DB reads, corpus file storage, session-log discovery/indexing and
//! savings-report shaping for the WP-F2 tool family.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::types::Value as SqlValue;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use trace_core::{data_dir, normalize_abs, Result, TraceError};

use super::db::{data_path, date_utc, now_iso, now_ms, open_sqlite, SessionChunk};

// ── Analytics DB ───────────────────────────────────────────────────────────

const ANALYTICS_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
  id TEXT PRIMARY KEY,
  project_path TEXT NOT NULL,
  started_at TEXT NOT NULL,
  ended_at TEXT,
  model TEXT,
  input_tokens INTEGER DEFAULT 0,
  output_tokens INTEGER DEFAULT 0,
  cache_read_tokens INTEGER DEFAULT 0,
  cache_create_tokens INTEGER DEFAULT 0,
  tool_call_count INTEGER DEFAULT 0,
  parsed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS tool_calls (
  id TEXT NOT NULL,
  session_id TEXT NOT NULL REFERENCES sessions(id),
  timestamp TEXT NOT NULL,
  tool_name TEXT NOT NULL,
  tool_server TEXT NOT NULL,
  tool_short_name TEXT NOT NULL,
  input_size_chars INTEGER DEFAULT 0,
  output_size_chars INTEGER DEFAULT 0,
  output_tokens_estimate INTEGER DEFAULT 0,
  is_error INTEGER DEFAULT 0,
  target_file TEXT,
  model TEXT,
  input_snippet TEXT,
  semantic_degraded INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_tc_session ON tool_calls(session_id);
CREATE INDEX IF NOT EXISTS idx_tc_server ON tool_calls(tool_server);
CREATE INDEX IF NOT EXISTS idx_tc_name ON tool_calls(tool_name);
CREATE INDEX IF NOT EXISTS idx_tc_file ON tool_calls(target_file);

CREATE TABLE IF NOT EXISTS sync_state (
  file_path TEXT PRIMARY KEY,
  mtime_ms REAL NOT NULL,
  parsed_at TEXT NOT NULL
);
"#;

pub struct AnalyticsDb {
    conn: Connection,
}

#[allow(dead_code)]
pub struct AnalyticsToolCall {
    pub session_id: String,
    pub tool_name: String,
    pub tool_server: String,
    pub tool_short_name: String,
    pub output_size_chars: i64,
    pub output_tokens_estimate: i64,
    pub target_file: Option<String>,
    pub is_error: i64,
    pub input_snippet: Option<String>,
}

pub fn is_trace_tool_server(server: &str) -> bool {
    matches!(server, "trace" | "trace-mcp" | "trace_mcp")
}

pub fn classify_cache_provider_family(model: Option<&str>) -> &'static str {
    let Some(m) = model else { return "other" };
    let lower = m.to_lowercase();
    if ["claude", "opus", "sonnet", "haiku", "anthropic"]
        .iter()
        .any(|k| lower.contains(k))
    {
        "anthropic"
    } else if ["qwen", "mlx", "llama", "ollama", "antigravity", "local"]
        .iter()
        .any(|k| lower.contains(k))
    {
        "local"
    } else {
        "other"
    }
}

fn compute_cache_hit_rate(input: f64, read: f64, create: f64) -> f64 {
    let total = input + read + create;
    if total <= 0.0 {
        return 0.0;
    }
    ((read / total) * 10000.0).round() / 10000.0
}

fn period_since_ms(period: Option<&str>, now: i64) -> Option<i64> {
    match period.unwrap_or("week") {
        "today" => Some(now - (now.rem_euclid(86_400_000))),
        "week" => Some(now - 7 * 86_400_000),
        "month" => Some(now - 30 * 86_400_000),
        _ => None,
    }
}

impl AnalyticsDb {
    pub fn open() -> Result<Self> {
        let path = data_path("analytics.db");
        let conn = open_sqlite(&path, true)?;
        conn.execute_batch("PRAGMA foreign_keys=OFF;")
            .map_err(TraceError::db)?;
        conn.execute_batch(ANALYTICS_DDL).map_err(TraceError::db)?;
        // Idempotent pre-migrate: add semantic_degraded if a legacy table lacks it.
        let has_column: bool = {
            let mut stmt = conn
                .prepare("PRAGMA table_info(tool_calls)")
                .map_err(TraceError::db)?;
            let names = stmt
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(TraceError::db)?;
            let mut found = false;
            for n in names {
                if n.map_err(TraceError::db)? == "semantic_degraded" {
                    found = true;
                }
            }
            found
        };
        if !has_column {
            let _ = conn.execute(
                "ALTER TABLE tool_calls ADD COLUMN semantic_degraded INTEGER NOT NULL DEFAULT 0",
                [],
            );
        }
        Ok(Self { conn })
    }

    pub fn ingestion_watermark(&self) -> Result<Option<String>> {
        let raw: Option<Option<String>> = self
            .conn
            .query_row("SELECT MAX(parsed_at) FROM sync_state", [], |r| {
                r.get::<_, Option<String>>(0)
            })
            .optional()
            .map_err(TraceError::db)?;
        Ok(raw.flatten())
    }

    pub fn files_tracked(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM sync_state", [], |r| r.get(0))
            .map_err(TraceError::db)
    }

    fn session_filter(
        &self,
        project_path: Option<&str>,
        period: Option<&str>,
        session_id: Option<&str>,
    ) -> (String, Vec<SqlValue>) {
        let mut clauses = vec!["1=1".to_string()];
        let mut params_vec: Vec<SqlValue> = Vec::new();
        if let Some(sid) = session_id {
            clauses.push("s.id = ?".into());
            params_vec.push(SqlValue::Text(sid.to_string()));
        } else if let Some(since_ms) = period_since_ms(period, now_ms()) {
            clauses.push("s.started_at >= ?".into());
            params_vec.push(SqlValue::Text(super::db::iso_from_ms(since_ms)));
        }
        if let Some(project) = project_path {
            clauses.push("s.project_path = ?".into());
            params_vec.push(SqlValue::Text(project.to_string()));
        }
        (clauses.join(" AND "), params_vec)
    }

    pub fn session_analytics(
        &self,
        project_path: Option<&str>,
        period: Option<&str>,
        session_id: Option<&str>,
    ) -> Result<Value> {
        let (where_clause, base_params) = self.session_filter(project_path, period, session_id);
        let summary_sql = format!(
            "SELECT COUNT(*), COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), \
             COALESCE(SUM(cache_read_tokens),0), COALESCE(SUM(cache_create_tokens),0), \
             COALESCE(SUM(tool_call_count),0) FROM sessions s WHERE {where_clause}"
        );
        let (sessions_count, input_tokens, output_tokens, cache_read, cache_create, tool_calls): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = self
            .conn
            .query_row(&summary_sql, params_from_iter(base_params.iter()), |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .map_err(TraceError::db)?;
        let input_cost =
            input_tokens as f64 * 3.0 + cache_read as f64 * 0.3 + cache_create as f64 * 3.75;
        let output_cost = output_tokens as f64 * 15.0;
        let estimated_cost = ((input_cost + output_cost) / 1_000_000.0 * 100.0).round() / 100.0;

        let tc_where =
            format!("tc.session_id IN (SELECT s.id FROM sessions s WHERE {where_clause})");
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT tc.tool_server, COUNT(*), COALESCE(SUM(tc.output_tokens_estimate),0) \
                 FROM tool_calls tc WHERE {tc_where} GROUP BY tc.tool_server ORDER BY 2 DESC"
            ))
            .map_err(TraceError::db)?;
        let server_rows = stmt
            .query_map(params_from_iter(base_params.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut servers: Vec<(String, i64, i64)> = Vec::new();
        let mut total_calls = 0i64;
        for row in server_rows {
            let (server, calls, tokens) = row.map_err(TraceError::db)?;
            total_calls += calls;
            servers.push((server, calls, tokens));
        }
        let mut by_server = Map::new();
        for (server, calls, tokens) in &servers {
            let pct = if total_calls > 0 {
                ((*calls as f64 / total_calls as f64) * 100.0).round() as i64
            } else {
                0
            };
            by_server.insert(
                server.clone(),
                json!({"calls": calls, "outputTokensEst": tokens, "pct": pct}),
            );
        }

        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT tc.tool_name, COUNT(*), COALESCE(SUM(tc.output_tokens_estimate),0) \
                 FROM tool_calls tc WHERE {tc_where} GROUP BY tc.tool_name \
                 ORDER BY 3 DESC LIMIT 15"
            ))
            .map_err(TraceError::db)?;
        let top_tools_rows = stmt
            .query_map(params_from_iter(base_params.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut top_tools = Vec::new();
        for row in top_tools_rows {
            let (name, calls, tokens) = row.map_err(TraceError::db)?;
            top_tools.push(json!({"name": name, "calls": calls, "outputTokensEst": tokens}));
        }

        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT tc.target_file, COUNT(*), COALESCE(SUM(tc.output_tokens_estimate),0) \
                 FROM tool_calls tc WHERE {tc_where} AND tc.target_file IS NOT NULL \
                 GROUP BY tc.target_file ORDER BY 3 DESC LIMIT 15"
            ))
            .map_err(TraceError::db)?;
        let top_files_rows = stmt
            .query_map(params_from_iter(base_params.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut top_files = Vec::new();
        for row in top_files_rows {
            let (path, reads, tokens) = row.map_err(TraceError::db)?;
            top_files.push(json!({"path": path, "reads": reads, "tokensEst": tokens}));
        }

        let model_where = format!("{where_clause} AND s.model IS NOT NULL AND s.model != ''");
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT s.model, COUNT(DISTINCT s.id), COALESCE(SUM(s.input_tokens + s.output_tokens),0), \
                 COALESCE(SUM(s.input_tokens),0), COALESCE(SUM(s.cache_read_tokens),0), \
                 COALESCE(SUM(s.cache_create_tokens),0) \
                 FROM sessions s WHERE {model_where} GROUP BY s.model"
            ))
            .map_err(TraceError::db)?;
        let model_rows = stmt
            .query_map(params_from_iter(base_params.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut models_used = Map::new();
        let mut by_model_rate = Map::new();
        let mut provider_totals: std::collections::HashMap<&'static str, (f64, f64, f64)> =
            std::collections::HashMap::new();
        for row in model_rows {
            let (model, sessions, tokens, input, read, create) = row.map_err(TraceError::db)?;
            models_used.insert(
                model.clone(),
                json!({"sessions": sessions, "tokens": tokens}),
            );
            by_model_rate.insert(
                model.clone(),
                json!(compute_cache_hit_rate(
                    input as f64,
                    read as f64,
                    create as f64
                )),
            );
            let family = classify_cache_provider_family(Some(&model));
            let entry = provider_totals.entry(family).or_insert((0.0, 0.0, 0.0));
            entry.0 += input as f64;
            entry.1 += read as f64;
            entry.2 += create as f64;
        }
        let mut by_provider_rate = Map::new();
        for (family, (input, read, create)) in provider_totals {
            by_provider_rate.insert(
                family.to_string(),
                json!(compute_cache_hit_rate(input, read, create)),
            );
        }
        let blended =
            compute_cache_hit_rate(input_tokens as f64, cache_read as f64, cache_create as f64);
        let period_label = match session_id {
            Some(sid) => format!("session:{sid}"),
            None => period.unwrap_or("week").to_string(),
        };
        Ok(json!({
            "period": period_label,
            "sessionsCount": sessions_count,
            "totals": {
                "inputTokens": input_tokens,
                "outputTokens": output_tokens,
                "cacheReadTokens": cache_read,
                "cacheCreateTokens": cache_create,
                "estimatedCostUsd": estimated_cost,
                "toolCalls": tool_calls,
            },
            "cacheHitRate": {
                "blended": blended,
                "byModel": Value::Object(by_model_rate),
                "byProvider": Value::Object(by_provider_rate),
            },
            "byToolServer": Value::Object(by_server),
            "topTools": top_tools,
            "topFiles": top_files,
            "modelsUsed": Value::Object(models_used),
        }))
    }

    pub fn usage_trends(&self, days: i64) -> Result<Vec<Value>> {
        let since = super::db::iso_from_ms(now_ms() - days * 86_400_000);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT DATE(started_at), model, COUNT(*), \
                 COALESCE(SUM(input_tokens + output_tokens),0), \
                 COALESCE(SUM(input_tokens),0), COALESCE(SUM(cache_read_tokens),0), \
                 COALESCE(SUM(cache_create_tokens),0), COALESCE(SUM(output_tokens),0), \
                 COALESCE(SUM(tool_call_count),0) \
                 FROM sessions WHERE started_at >= ? GROUP BY DATE(started_at), model ORDER BY 1",
            )
            .map_err(TraceError::db)?;
        struct DayAcc {
            date: String,
            sessions: i64,
            tokens: i64,
            input: i64,
            output: i64,
            read: i64,
            create: i64,
            tool_calls: i64,
            providers: std::collections::HashMap<&'static str, (f64, f64, f64)>,
        }
        let mut days_map: std::collections::BTreeMap<String, DayAcc> =
            std::collections::BTreeMap::new();
        let rows = stmt
            .query_map([since], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (date, model, sessions, tokens, input, read, create, output, calls) =
                row.map_err(TraceError::db)?;
            let acc = days_map.entry(date.clone()).or_insert_with(|| DayAcc {
                date,
                sessions: 0,
                tokens: 0,
                input: 0,
                output: 0,
                read: 0,
                create: 0,
                tool_calls: 0,
                providers: std::collections::HashMap::new(),
            });
            acc.sessions += sessions;
            acc.tokens += tokens;
            acc.input += input;
            acc.read += read;
            acc.create += create;
            acc.output += output;
            acc.tool_calls += calls;
            let family = classify_cache_provider_family(model.as_deref());
            let entry = acc.providers.entry(family).or_insert((0.0, 0.0, 0.0));
            entry.0 += input as f64;
            entry.1 += read as f64;
            entry.2 += create as f64;
        }
        let mut out = Vec::new();
        for acc in days_map.values() {
            let cost = ((acc.input as f64 * 3.0
                + acc.read as f64 * 0.3
                + acc.create as f64 * 3.75
                + acc.output as f64 * 15.0)
                / 1_000_000.0
                * 100.0)
                .round()
                / 100.0;
            let mut by_provider = Map::new();
            for (family, (input, read, create)) in &acc.providers {
                by_provider.insert(
                    family.to_string(),
                    json!(compute_cache_hit_rate(*input, *read, *create)),
                );
            }
            out.push(json!({
                "date": acc.date,
                "sessions": acc.sessions,
                "tokens": acc.tokens,
                "cost_usd": cost,
                "tool_calls": acc.tool_calls,
                "cache_hit_rate": compute_cache_hit_rate(acc.input as f64, acc.read as f64, acc.create as f64),
                "cache_hit_rate_by_provider": Value::Object(by_provider),
            }));
        }
        Ok(out)
    }

    pub fn tool_calls(
        &self,
        project_path: Option<&str>,
        period: Option<&str>,
        session_id: Option<&str>,
    ) -> Result<Vec<AnalyticsToolCall>> {
        let (where_clause, base_params) = self.session_filter(project_path, period, session_id);
        let sql = format!(
            "SELECT tc.session_id, tc.tool_name, tc.tool_server, tc.tool_short_name, \
             tc.output_size_chars, tc.output_tokens_estimate, tc.target_file, tc.is_error, \
             tc.input_snippet FROM tool_calls tc \
             WHERE tc.session_id IN (SELECT s.id FROM sessions s WHERE {where_clause}) \
             ORDER BY tc.timestamp"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(base_params.iter()), |r| {
                Ok(AnalyticsToolCall {
                    session_id: r.get(0)?,
                    tool_name: r.get(1)?,
                    tool_server: r.get(2)?,
                    tool_short_name: r.get(3)?,
                    output_size_chars: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                    output_tokens_estimate: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                    target_file: r.get(6)?,
                    is_error: r.get::<_, Option<i64>>(7)?.unwrap_or(0),
                    input_snippet: r.get(8)?,
                })
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(TraceError::db)?);
        }
        Ok(out)
    }
}

// ── Corpus store ───────────────────────────────────────────────────────────

pub fn validate_corpus_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(TraceError::InvalidInput(
            "Corpus name must be a non-empty string".into(),
        ));
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap_or(' ');
    if !(first.is_ascii_alphanumeric()) {
        return Err(TraceError::InvalidInput(format!(
            "Invalid corpus name \"{name}\": must match /^[a-zA-Z0-9][a-zA-Z0-9_-]{{0,63}}$/"
        )));
    }
    if name.chars().count() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(TraceError::InvalidInput(format!(
            "Invalid corpus name \"{name}\": must match /^[a-zA-Z0-9][a-zA-Z0-9_-]{{0,63}}$/"
        )));
    }
    Ok(())
}

pub fn corpora_dir() -> PathBuf {
    data_dir().join("corpora")
}

fn manifest_path(name: &str) -> Result<PathBuf> {
    validate_corpus_name(name)?;
    Ok(corpora_dir().join(format!("{name}.json")))
}

fn pack_path(name: &str) -> Result<PathBuf> {
    validate_corpus_name(name)?;
    Ok(corpora_dir().join(format!("{name}.pack.md")))
}

pub fn corpus_exists(name: &str) -> Result<bool> {
    Ok(manifest_path(name)?.is_file())
}

pub fn load_corpus_manifest(name: &str) -> Result<Option<Value>> {
    let path = manifest_path(name)?;
    let Ok(raw) = fs::read_to_string(&path) else {
        return Ok(None);
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return Ok(None);
    };
    if parsed.get("name").and_then(Value::as_str) != Some(name) {
        return Ok(None);
    }
    Ok(Some(parsed))
}

pub fn load_corpus_body(name: &str) -> Result<Option<String>> {
    let path = pack_path(name)?;
    Ok(fs::read_to_string(path).ok())
}

pub fn save_corpus(manifest: &Value, body: &str) -> Result<Value> {
    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| TraceError::InvalidInput("corpus manifest missing name".into()))?;
    validate_corpus_name(name)?;
    let dir = corpora_dir();
    fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    let mut final_manifest = manifest.clone();
    if let Value::Object(ref mut map) = final_manifest {
        map.insert("updatedAt".into(), json!(now_iso()));
    }
    let m_path = manifest_path(name)?;
    let p_path = pack_path(name)?;
    let rendered = serde_json::to_string_pretty(&final_manifest)
        .map_err(|e| TraceError::Parse(e.to_string()))?;
    fs::write(&m_path, format!("{rendered}\n"))?;
    fs::write(&p_path, body)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&m_path, fs::Permissions::from_mode(0o600));
        let _ = fs::set_permissions(&p_path, fs::Permissions::from_mode(0o600));
    }
    Ok(final_manifest)
}

pub fn list_corpora() -> Result<Vec<Value>> {
    let dir = corpora_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().to_string();
        let Some(name) = file_name.strip_suffix(".json") else {
            continue;
        };
        if validate_corpus_name(name).is_err() {
            continue;
        }
        if let Some(manifest) = load_corpus_manifest(name)? {
            items.push(manifest);
        }
    }
    items.sort_by(|a, b| {
        a.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .cmp(b.get("name").and_then(Value::as_str).unwrap_or(""))
    });
    Ok(items)
}

pub fn delete_corpus(name: &str) -> Result<bool> {
    let m_path = manifest_path(name)?;
    let p_path = pack_path(name)?;
    let mut removed = false;
    if fs::remove_file(&m_path).is_ok() {
        removed = true;
    }
    if fs::remove_file(&p_path).is_ok() {
        removed = true;
    }
    Ok(removed)
}

// ── Session-log discovery + indexing ───────────────────────────────────────

#[derive(Debug, Clone)]
pub struct SessionFile {
    pub path: PathBuf,
    pub project_path: String,
    pub mtime_ms: i64,
}

fn encode_dir_name(project_path: &str) -> String {
    project_path
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == ':' {
                '-'
            } else {
                c
            }
        })
        .collect()
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn list_jsonl_in(dir: &Path) -> Vec<(PathBuf, i64)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        out.push((path, mtime_ms(&meta)));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn list_project_sessions(project_root: &str) -> Vec<SessionFile> {
    let root = normalize_abs(Path::new(project_root));
    let root_str = root.to_string_lossy().to_string();
    let mut results = Vec::new();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    // Claude Code: ~/.claude/projects/<encoded-path>/*.jsonl
    let claude_dir = home
        .join(".claude")
        .join("projects")
        .join(encode_dir_name(&root_str));
    for (path, mtime) in list_jsonl_in(&claude_dir) {
        results.push(SessionFile {
            path,
            project_path: root_str.clone(),
            mtime_ms: mtime,
        });
    }
    // Claw Code: <project>/.claw/sessions/*.jsonl
    let claw_dir = root.join(".claw").join("sessions");
    for (path, mtime) in list_jsonl_in(&claw_dir) {
        results.push(SessionFile {
            path,
            project_path: root_str.clone(),
            mtime_ms: mtime,
        });
    }
    results
}

pub struct IndexSessionsResult {
    pub sessions_scanned: i64,
    pub sessions_indexed: i64,
    pub sessions_skipped: i64,
    pub chunks_added: i64,
    pub errors: i64,
    pub duration_ms: i64,
}

fn extract_text_from_message(msg: &Value) -> (String, Vec<String>) {
    let mut text_parts: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();
    match msg.get("content") {
        Some(Value::String(s)) => text_parts.push(s.clone()),
        Some(Value::Array(items)) => {
            for item in items {
                match item {
                    Value::String(s) => text_parts.push(s.clone()),
                    Value::Object(obj) => {
                        if obj.get("type").and_then(Value::as_str) == Some("text") {
                            if let Some(t) = obj.get("text").and_then(Value::as_str) {
                                text_parts.push(t.to_string());
                            }
                        }
                        if obj.get("type").and_then(Value::as_str) == Some("tool_use") {
                            if let Some(input) = obj.get("input").and_then(Value::as_object) {
                                if let Some(p) = input.get("file_path").and_then(Value::as_str) {
                                    files.push(p.to_string());
                                }
                                if let Some(p) = input.get("path").and_then(Value::as_str) {
                                    files.push(p.to_string());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    (text_parts.join("\n").trim().to_string(), files)
}

fn truncate_chunk(text: &str) -> String {
    let max_chars = 2000usize;
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let truncated: String = text.chars().take(max_chars).collect();
    if let Some(idx) = truncated.rfind(". ") {
        if truncated[..idx].chars().count() > max_chars / 2 {
            return format!("{}.", &truncated[..idx]);
        }
    }
    format!("{truncated}...")
}

fn index_session_file(path: &Path, project_path: &str) -> Vec<SessionChunk> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown")
        .to_string();
    let mut chunks = Vec::new();
    let mut chunk_index = 0i64;
    for line in content.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let timestamp = record
            .get("timestamp")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let record_type = record.get("type").and_then(Value::as_str).unwrap_or("");
        let (role, msg_opt) = match record_type {
            "assistant" | "user" => (Some(record_type.to_string()), record.get("message")),
            "message" => {
                let role = record
                    .get("message")
                    .and_then(|m| m.get("role"))
                    .and_then(Value::as_str)
                    .and_then(|r| match r {
                        "assistant" => Some("assistant".to_string()),
                        "user" => Some("user".to_string()),
                        _ => None,
                    });
                (role, record.get("message"))
            }
            _ => (None, None),
        };
        let (Some(role), Some(msg)) = (role, msg_opt) else {
            continue;
        };
        if !msg.is_object() {
            continue;
        }
        let (text, files) = extract_text_from_message(msg);
        if text.chars().count() < 50 {
            continue;
        }
        chunks.push(SessionChunk {
            session_id: session_id.clone(),
            project_root: project_path.to_string(),
            chunk_index,
            role,
            content: truncate_chunk(&text),
            timestamp,
            referenced_files: files,
        });
        chunk_index += 1;
    }
    chunks
}

pub fn index_sessions(
    db: &super::db::DecisionDb,
    project_root: &str,
    force: bool,
) -> Result<IndexSessionsResult> {
    let start = now_ms();
    let sessions = list_project_sessions(project_root);
    let mut scanned = 0i64;
    let mut indexed = 0i64;
    let mut skipped = 0i64;
    let mut chunks_added = 0i64;
    let mut errors = 0i64;
    for session in sessions {
        scanned += 1;
        let session_id = session
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown");
        if !force && db.is_session_indexed(session_id)? {
            skipped += 1;
            continue;
        }
        if !session.path.is_file() {
            errors += 1;
            continue;
        }
        let chunks = index_session_file(&session.path, &session.project_path);
        match db.add_session_chunks(&chunks) {
            Ok(added) => {
                chunks_added += added as i64;
                indexed += 1;
            }
            Err(_) => errors += 1,
        }
    }
    Ok(IndexSessionsResult {
        sessions_scanned: scanned,
        sessions_indexed: indexed,
        sessions_skipped: skipped,
        chunks_added,
        errors,
        duration_ms: now_ms() - start,
    })
}

// ── Real savings / optimization helpers ────────────────────────────────────

pub fn model_pricing() -> [(&'static str, f64); 3] {
    [
        ("claude-opus-5-5", 4.0 / 1_000_000.0),
        ("claude-sonnet-5-5", 2.0 / 1_000_000.0),
        ("claude-haiku-5-5", 0.5 / 1_000_000.0),
    ]
}

pub fn optimize_calls(calls: &[AnalyticsToolCall], period: &str) -> Value {
    let total_tokens: i64 = calls.iter().map(|c| c.output_tokens_estimate).sum();
    let cost =
        |tokens: i64| -> f64 { ((tokens as f64 / 1_000_000.0) * 5.0 * 10000.0).round() / 10000.0 };
    // Rule engine beyond baseline accounting is deferred; the shape stays honest.
    let optimizations: Vec<Value> = Vec::new();
    let savings_tokens: i64 = 0;
    json!({
        "period": period,
        "currentUsage": {
            "totalTokens": total_tokens,
            "estimatedCostUsd": cost(total_tokens),
        },
        "optimizations": optimizations,
        "totalPotentialSavings": {
            "tokens": savings_tokens,
            "costUsd": cost(savings_tokens),
            "pct": 0,
        },
    })
}

pub fn no_session_data_warning(project_path: Option<&str>) -> String {
    let scope = match project_path {
        Some(p) => format!("project path \"{p}\""),
        None => "any registered project".to_string(),
    };
    format!(
        "No session log files found for {scope} under ~/.claude/projects or <project>/.claw/sessions. \
         These analytics tools are scoped to session logs produced on this machine — this is expected \
         when running from a fresh checkout, a remote/cloud sandbox, or CI that never ran a local \
         Claude Code / Claw Code session here, not necessarily \"nothing to report.\""
    )
}

pub fn ingestion_status(db: &AnalyticsDb, newest_log_mtime: Option<i64>) -> Result<Option<Value>> {
    let watermark = db.ingestion_watermark()?;
    let files_tracked = db.files_tracked()?;
    let parsed_ms = watermark.as_deref().and_then(super::db::parse_iso_ms);
    let freshness = match newest_log_mtime {
        None => "unknown",
        Some(newest) => match parsed_ms {
            None => "stale",
            Some(parsed) if newest > parsed => "stale",
            Some(_) => "fresh",
        },
    };
    let stale = freshness == "stale";
    let newest_iso = newest_log_mtime.map(super::db::iso_from_ms);
    let behind_hours = if stale {
        match (newest_log_mtime, parsed_ms) {
            (Some(newest), Some(parsed)) => {
                Some(((newest - parsed) as f64 / 3_600_000.0 * 100.0).round() / 100.0)
            }
            _ => None,
        }
    } else {
        None
    };
    Ok(Some(json!({
        "ingested_through": watermark,
        "files_tracked": files_tracked,
        "newest_session_log_at": newest_iso,
        "stale": stale,
        "freshness": freshness,
        "computed_at": now_iso(),
        "behind_hours": behind_hours,
    })))
}

/// Per-model published input token price (USD per million tokens), mirroring
/// `resolveModelInputPrice` in `src/savings-report.ts`. Returns `None` when the
/// override name cannot be priced so the caller falls back to the Opus
/// reference record rather than labelling Opus dollars as another model.
pub fn resolve_model_input_price(model: &str) -> Option<f64> {
    let m = model.trim().to_lowercase();
    if m.is_empty() {
        return None;
    }
    if m.contains("fable") {
        return Some(if m.contains("fable-5-2") { 8.0 } else { 10.0 });
    }
    if m.contains("opus") {
        if m.contains("opus-5-5") {
            return Some(4.0);
        }
        if m.contains("opus-4-1") || m.contains("opus-4-2025") {
            return Some(15.0);
        }
        return Some(5.0);
    }
    if m.contains("sonnet") {
        return Some(if m.contains("sonnet-5") { 2.0 } else { 3.0 });
    }
    if m.contains("haiku") {
        return Some(if m.contains("haiku-5-5") { 0.5 } else { 1.0 });
    }
    if m.contains("gpt-4o-mini") {
        return Some(0.15);
    }
    if m.contains("gpt-4o") {
        return Some(2.5);
    }
    if m.contains("gpt-4.5") {
        return Some(75.0);
    }
    if m.contains("o3-mini") || m.contains("o1-mini") {
        return Some(1.1);
    }
    if m.contains("o1") || m.contains("o3") {
        return Some(15.0);
    }
    if m.contains("deepseek-r1") || m.contains("deepseek-reasoner") {
        return Some(0.55);
    }
    if m.contains("deepseek") {
        return Some(0.27);
    }
    if m.contains("gemini") && m.contains("flash") {
        return Some(0.075);
    }
    if m.contains("gemini") && m.contains("pro") {
        return Some(1.25);
    }
    if m.contains("glm") && m.contains("flash") {
        return Some(0.1);
    }
    if m.contains("glm") {
        return Some(1.0);
    }
    None
}

pub fn build_savings_report(saved_json: Option<&Value>) -> Value {
    let measured = saved_json
        .and_then(|s| s.get("measured"))
        .cloned()
        .unwrap_or_else(
            || json!({"calls": 0, "tokens_saved": 0, "raw_tokens": 0, "actual_tokens": 0}),
        );
    let calls = measured.get("calls").and_then(Value::as_i64).unwrap_or(0);
    let tokens_saved = measured
        .get("tokens_saved")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let raw_tokens = measured
        .get("raw_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let actual_tokens = measured
        .get("actual_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let total_calls = saved_json
        .and_then(|s| s.get("total_calls"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let since = saved_json
        .and_then(|s| s.get("first_session"))
        .and_then(Value::as_str);
    let env_model = std::env::var("TRACE_SAVINGS_MODEL")
        .ok()
        .or_else(|| std::env::var("TRACE_MODEL").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let (price_model, price_per_mtok, model_source) = match env_model {
        Some(trimmed) => match resolve_model_input_price(&trimmed) {
            Some(price) => (trimmed, price, "detected"),
            None => ("claude-opus-5-5".to_string(), 4.0, "reference"),
        },
        None => ("claude-opus-5-5".to_string(), 4.0, "reference"),
    };
    let usd_saved = ((tokens_saved as f64 / 1_000_000.0) * price_per_mtok * 100.0).round() / 100.0;
    let reduction_pct = if raw_tokens > 0 {
        ((tokens_saved as f64 / raw_tokens as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    };
    let daily_map = saved_json
        .and_then(|s| s.get("measured_daily"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut daily_dates: Vec<&String> = daily_map.keys().collect();
    daily_dates.sort();
    let tracked = !daily_dates.is_empty();
    let daily_since = daily_dates.first().map(|s| s.to_string());
    let sum_window = |days: i64| -> (i64, i64, i64, i64) {
        let start = date_utc(now_ms() - (days - 1) * 86_400_000);
        let mut acc = (0i64, 0i64, 0i64, 0i64);
        for date in &daily_dates {
            if date.as_str() < start.as_str() {
                continue;
            }
            if let Some(rec) = daily_map.get(*date) {
                acc.0 += rec.get("calls").and_then(Value::as_i64).unwrap_or(0);
                acc.1 += rec.get("raw_tokens").and_then(Value::as_i64).unwrap_or(0);
                acc.2 += rec
                    .get("actual_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                acc.3 += rec.get("tokens_saved").and_then(Value::as_i64).unwrap_or(0);
            }
        }
        acc
    };
    let period_entry = |id: &str,
                        days: Option<i64>,
                        m: (i64, i64, i64, i64),
                        tracked_flag: bool,
                        partial: bool| {
        let reduction = if m.1 > 0 {
            ((m.3 as f64 / m.1 as f64) * 1000.0).round() / 10.0
        } else {
            0.0
        };
        let tracked_from = if id == "all" || partial {
            daily_since.clone()
        } else {
            None
        };
        json!({
            "id": id,
            "days": days,
            "enough_data": tracked_flag && m.0 >= 25,
            "tracked": tracked_flag,
            "partial": partial,
            "tracked_from": tracked_from,
            "calls": m.0,
            "baseline_tokens": m.1,
            "response_tokens": m.2,
            "tokens_saved": m.3,
            "reduction_pct": reduction,
            "usd_saved": ((m.3 as f64 / 1_000_000.0) * price_per_mtok * 100.0).round() / 100.0,
        })
    };
    let mut periods = Vec::new();
    for (id, days) in [("7d", 7i64), ("30d", 30), ("90d", 90)] {
        let m = sum_window(days);
        let start = date_utc(now_ms() - (days - 1) * 86_400_000);
        let partial = tracked && daily_since.as_deref().is_some_and(|d| d > start.as_str());
        periods.push(period_entry(id, Some(days), m, tracked, partial));
    }
    periods.push(period_entry(
        "all",
        None,
        (calls, raw_tokens, actual_tokens, tokens_saved),
        true,
        false,
    ));
    let enough_data = calls >= 25;
    let mut base = json!({
        "enough_data": enough_data,
        "calls": calls,
        "unmeasured_calls": (total_calls - calls).max(0),
        "baseline_tokens": raw_tokens,
        "response_tokens": actual_tokens,
        "tokens_saved": tokens_saved,
        "reduction_pct": reduction_pct,
        "usd_saved": usd_saved,
        "usd_saved_floor": usd_saved,
        "price_model": price_model,
        "price_per_mtok_usd": price_per_mtok,
        "model_source": model_source,
        "since": since,
        "methodology_url": "https://trace-mcp.com/perf/response-tokens/",
        "redirect_active": false,
        "periods": periods,
        "daily": [],
        "daily_since": Value::Null,
        "as_of": date_utc(now_ms()),
        "min_measured_calls": 25,
    });
    if !enough_data {
        let reason = if total_calls > calls {
            format!(
                "Not enough measured calls yet ({} of 25). {} earlier calls were recorded before responses were measured and are not counted.",
                calls,
                (total_calls - calls).max(0)
            )
        } else {
            format!(
                "Not enough measured calls yet ({} of 25). Use trace-mcp from your agent for a while and check back.",
                calls
            )
        };
        base["reason"] = json!(reason);
    }
    base
}

pub fn read_savings_json() -> Option<Value> {
    let path = data_dir().join("savings.json");
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}
