// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Small helpers shared by the schema bootstrap, repositories and repair code.

use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use trace_core::{Result, TraceError};

/// Execute a parameterless SQL statement through the prepared-statement cache
/// (used for `BEGIN`/`COMMIT`/`ROLLBACK`/`SAVEPOINT` so transaction control does
/// not re-parse SQL on every call).
pub(crate) fn exec_cached(conn: &Connection, sql: &str) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare_cached(sql)?;
    stmt.execute([])
}

/// `BEGIN IMMEDIATE` … `COMMIT` guard that rolls back on drop (error or unwind)
/// using cached control statements.
struct ImmediateTx<'c> {
    conn: &'c Connection,
    finished: bool,
}

impl ImmediateTx<'_> {
    fn commit(mut self) -> Result<()> {
        exec_cached(self.conn, "COMMIT").map_err(TraceError::db)?;
        self.finished = true;
        Ok(())
    }
}

impl Drop for ImmediateTx<'_> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = exec_cached(self.conn, "ROLLBACK");
        }
    }
}

/// Run `f` inside one `BEGIN IMMEDIATE` transaction when `conn` is in
/// autocommit mode (rolling back on error or unwind), or directly inside the
/// caller's active transaction otherwise (nested callers isolate their own
/// work with savepoints).
pub(crate) fn run_write_tx<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    if !conn.is_autocommit() {
        return f(conn);
    }
    exec_cached(conn, "BEGIN IMMEDIATE").map_err(TraceError::db)?;
    let tx = ImmediateTx {
        conn,
        finished: false,
    };
    // Catch unwind only to guarantee rollback happens before any outer
    // catch_unwind finalizer observes the connection (same order as before).
    match catch_unwind(AssertUnwindSafe(|| f(tx.conn))) {
        Ok(Ok(value)) => {
            tx.commit()?;
            Ok(value)
        }
        Ok(Err(err)) => {
            drop(tx);
            Err(err)
        }
        Err(payload) => {
            drop(tx);
            resume_unwind(payload);
        }
    }
}

/// Current UTC time as an ISO-8601 string with millisecond precision, matching
/// JavaScript's `new Date().toISOString()` (`YYYY-MM-DDTHH:mm:ss.sssZ`).
pub fn now_iso8601() -> String {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = since_epoch.as_secs() as i64;
    let millis = since_epoch.subsec_millis();
    format_iso8601_millis(secs, millis)
}

/// Format Unix seconds + milliseconds as `YYYY-MM-DDTHH:mm:ss.sssZ`.
pub fn format_iso8601_millis(secs: i64, millis: u32) -> String {
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = day_secs / 3600;
    let minute = (day_secs % 3600) / 60;
    let second = day_secs % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Howard Hinnant's `civil_from_days` algorithm (days since 1970-01-01).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// True when a regular table (or virtual table) exists in `sqlite_master`.
pub fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master \
             WHERE type IN ('table','view') AND name = ?1)",
        )
        .map_err(TraceError::db)?;
    let exists: i64 = stmt
        .query_row([name], |row| row.get(0))
        .map_err(TraceError::db)?;
    Ok(exists != 0)
}

/// True when `table` has a column called `column` (SQLite has no
/// `ADD COLUMN IF NOT EXISTS`; migrations probe `PRAGMA table_info`).
pub fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    if !is_identifier(table) {
        return Err(TraceError::InvalidInput(format!(
            "invalid table identifier: {table}"
        )));
    }
    let mut stmt = conn
        .prepare_cached(&format!("PRAGMA table_info({table})"))
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(TraceError::db)?;
    for name in rows {
        if name.map_err(TraceError::db)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_identifier(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_iso8601_like_javascript() {
        assert_eq!(format_iso8601_millis(0, 0), "1970-01-01T00:00:00.000Z");
        // 2026-12-22T17:56:00.123Z
        assert_eq!(
            format_iso8601_millis(1_797_962_160, 123),
            "2026-12-22T17:56:00.123Z"
        );
        let now = now_iso8601();
        assert_eq!(now.len(), 24);
        assert!(now.ends_with('Z'));
    }

    #[test]
    fn table_and_column_probes() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (a INTEGER, b TEXT)")
            .unwrap();
        assert!(table_exists(&conn, "t").unwrap());
        assert!(!table_exists(&conn, "missing").unwrap());
        assert!(column_exists(&conn, "t", "b").unwrap());
        assert!(!column_exists(&conn, "t", "c").unwrap());
    }

    #[test]
    fn run_write_tx_rolls_back_on_error_and_panic_and_nests() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (x INTEGER NOT NULL)")
            .unwrap();

        run_write_tx(&conn, |conn| {
            conn.execute("INSERT INTO t (x) VALUES (1)", []).unwrap();
            // Nested call participates in the ambient transaction.
            run_write_tx(conn, |conn| {
                conn.execute("INSERT INTO t (x) VALUES (2)", []).unwrap();
                Ok(())
            })?;
            Ok(())
        })
        .unwrap();

        let err: Result<()> = run_write_tx(&conn, |conn| {
            conn.execute("INSERT INTO t (x) VALUES (3)", []).unwrap();
            Err(TraceError::InvalidInput("rollback".into()))
        });
        assert!(err.is_err());

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<()> = run_write_tx(&conn, |conn| {
                conn.execute("INSERT INTO t (x) VALUES (4)", []).unwrap();
                panic!("boom")
            });
        }));
        assert!(panicked.is_err());

        let values: Vec<i64> = conn
            .prepare("SELECT x FROM t ORDER BY x")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(values, vec![1, 2]);
        assert!(conn.is_autocommit());
    }
}
