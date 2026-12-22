// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace status` — indexing progress for the current project.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Value};
use trace_core::{normalize_abs, Result, TraceError};

use super::paths::Paths;
use super::project_root::find_project_root;
use super::registry::get_project;

fn open_readonly(db_path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(TraceError::db)?;
    conn.busy_timeout(Duration::from_millis(5000))
        .map_err(TraceError::db)?;
    Ok(conn)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn process_alive(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        let err = std::io::Error::last_os_error();
        matches!(err.raw_os_error(), Some(code) if code == libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn read_server_running(conn: &Connection) -> bool {
    let pid: Option<String> = conn
        .query_row(
            "SELECT value FROM server_state WHERE key = 'pid'",
            [],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let Some(pid) = pid else { return false };
    match pid.trim().parse::<i64>() {
        Ok(n) => process_alive(n),
        Err(_) => false,
    }
}

struct ProgressRow {
    phase: String,
    processed: i64,
    total: i64,
    started_at: i64,
    completed_at: i64,
    error: Option<String>,
}

fn entry_for(row: ProgressRow, now: i64) -> Value {
    let ProgressRow {
        mut phase,
        processed,
        total,
        started_at,
        completed_at,
        error,
    } = row;
    if phase == "completed" && total > 0 && processed == 0 {
        phase = "skipped".to_string();
    }
    let end_time = if completed_at > 0 { completed_at } else { now };
    let percentage = if total > 0 {
        Value::from(((processed as f64 / total as f64) * 100.0).round() as i64)
    } else {
        Value::Null
    };
    let elapsed_ms = if started_at > 0 {
        (end_time - started_at).max(0)
    } else {
        0
    };
    let mut obj = serde_json::Map::new();
    obj.insert("phase".into(), Value::String(phase));
    obj.insert("processed".into(), Value::from(processed));
    obj.insert("total".into(), Value::from(total));
    obj.insert("startedAt".into(), Value::from(started_at));
    obj.insert("completedAt".into(), Value::from(completed_at));
    if let Some(err) = error {
        obj.insert("error".into(), Value::String(err));
    }
    obj.insert("percentage".into(), percentage);
    obj.insert("elapsedMs".into(), Value::from(elapsed_ms));
    Value::Object(obj)
}

fn idle_row() -> ProgressRow {
    ProgressRow {
        phase: "idle".into(),
        processed: 0,
        total: 0,
        started_at: 0,
        completed_at: 0,
        error: None,
    }
}

fn read_progress(conn: &Connection) -> Option<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT pipeline, phase, processed, total, started_at, completed_at, error \
             FROM indexing_progress",
        )
        .ok()?;
    let rows: Vec<(String, ProgressRow)> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                ProgressRow {
                    phase: row.get::<_, String>(1)?,
                    processed: row.get::<_, i64>(2)?,
                    total: row.get::<_, i64>(3)?,
                    started_at: row.get::<_, i64>(4)?,
                    completed_at: row.get::<_, i64>(5)?,
                    error: row.get::<_, Option<String>>(6)?,
                },
            ))
        })
        .ok()?
        .filter_map(std::result::Result::ok)
        .collect();
    if rows.is_empty() {
        return None;
    }
    let now = now_ms();
    let find = |name: &str| {
        rows.iter()
            .find(|(pipeline, _)| pipeline == name)
            .map(|(_, row)| ProgressRow {
                phase: row.phase.clone(),
                processed: row.processed,
                total: row.total,
                started_at: row.started_at,
                completed_at: row.completed_at,
                error: row.error.clone(),
            })
            .unwrap_or_else(idle_row)
    };
    Some(json!({
        "indexing": entry_for(find("indexing"), now),
        "summarization": entry_for(find("summarization"), now),
        "embedding": entry_for(find("embedding"), now),
    }))
}

fn format_duration(ms: i64) -> String {
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let s = (ms as f64 / 1000.0).round() as i64;
    if s < 60 {
        return format!("{s}s");
    }
    let m = s / 60;
    let rem = s % 60;
    if rem > 0 {
        format!("{m}m {rem}s")
    } else {
        format!("{m}m")
    }
}

fn format_pipeline(name: &str, p: &Value) -> String {
    let label = format!("{name:<16}");
    let phase = p["phase"].as_str().unwrap_or("idle");
    let processed = p["processed"].as_i64().unwrap_or(0);
    let total = p["total"].as_i64().unwrap_or(0);
    match phase {
        "idle" => format!("  {label} idle"),
        "running" => {
            let pct = match p["percentage"].as_i64() {
                Some(n) => format!("({n}%)"),
                None => String::new(),
            };
            let count = if total > 0 {
                format!("{processed}/{total}")
            } else {
                format!("{processed}")
            };
            let elapsed_ms = p["elapsedMs"].as_i64().unwrap_or(0);
            let elapsed = if elapsed_ms > 0 {
                format!("  {} elapsed", format_duration(elapsed_ms))
            } else {
                String::new()
            };
            format!("  {label} running    {count} {pct}{elapsed}")
        }
        "completed" => {
            let count = if total > 0 {
                format!("{processed}/{total}")
            } else {
                format!("{processed}")
            };
            let elapsed_ms = p["elapsedMs"].as_i64().unwrap_or(0);
            let elapsed = if elapsed_ms > 0 {
                format!("  {}", format_duration(elapsed_ms))
            } else {
                String::new()
            };
            format!("  {label} completed  {count} (100%){elapsed}")
        }
        "error" => format!(
            "  {label} error      {}",
            p["error"].as_str().unwrap_or("unknown error")
        ),
        other => format!("  {label} {other}"),
    }
}

pub fn run(paths: &Paths, json_output: bool) -> Result<i32> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let project_root = find_project_root(paths, &cwd).unwrap_or_else(|_| normalize_abs(&cwd));
    let root_str = project_root.to_string_lossy().into_owned();
    let db_path = std::env::var_os("TRACE_MCP_DB_PATH")
        .filter(|v| !v.is_empty())
        .map(|p| normalize_abs(Path::new(&p)).to_string_lossy().into_owned())
        .or_else(|| get_project(paths, &project_root).map(|entry| entry.db_path))
        .unwrap_or_else(|| {
            paths
                .db_path_for(&project_root)
                .to_string_lossy()
                .into_owned()
        });

    if !Path::new(&db_path).exists() {
        println!("No index found for {root_str}");
        println!("Run `trace-mcp serve` or `trace-mcp index` first.");
        return Ok(1);
    }

    let conn = open_readonly(Path::new(&db_path))?;
    let (files, symbols, edges): (i64, i64, i64) = conn
        .query_row(
            "SELECT \
               (SELECT COUNT(*) FROM files), \
               (SELECT COUNT(*) FROM symbols), \
               (SELECT COUNT(*) FROM edges)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(TraceError::db)?;
    let progress = read_progress(&conn);
    let server_running = read_server_running(&conn);

    if json_output {
        let payload = json!({
            "projectRoot": root_str,
            "stats": { "files": files, "symbols": symbols, "edges": edges },
            "progress": progress,
            "serverRunning": server_running,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).map_err(|e| TraceError::Parse(e.to_string()))?
        );
        return Ok(0);
    }

    println!("\ntrace-mcp status — {root_str}\n");
    if let Some(progress) = &progress {
        println!("{}", format_pipeline("Indexing:", &progress["indexing"]));
        println!(
            "{}",
            format_pipeline("Summarization:", &progress["summarization"])
        );
        println!("{}", format_pipeline("Embedding:", &progress["embedding"]));
    } else if files > 0 && server_running {
        println!("  Index is up to date (server running, incremental indexing active)");
    } else if files > 0 {
        println!("  Project indexed (server not running, no background indexing)");
    } else if server_running {
        println!("  Server is running, waiting for initial indexing...");
    } else {
        println!(
            "  Index is empty. Run `trace-mcp serve` or `trace-mcp index` to index the project."
        );
    }
    println!("\n  Stats: {files} files · {symbols} symbols · {edges} edges\n");
    Ok(0)
}
