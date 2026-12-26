// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Orphaned stdio-session SQLite DB sweep (`src/daemon/router/session-db.ts`).
//!
//! A session DB is `<anything>-session-<8 lowercase hex>.db` in
//! `<data_dir>/index`. It is orphaned when:
//! 1. its `server_state.pid` row names a dead process,
//! 2. it is 0 bytes and older than `STALE_EMPTY_SESSION_DB_MS` (5 min), or
//! 3. its owner PID cannot be read and it is older than 7 days.
//!
//! Best-effort throughout: every failure skips the file rather than throwing,
//! and live sessions are never touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::{Connection, OpenFlags, OptionalExtension};

use crate::locks::remove_holders_dir;

/// Grace period for empty (0 byte) session DBs.
pub const STALE_EMPTY_SESSION_DB_MS: u64 = 5 * 60 * 1000;
/// Grace period for unreadable/corrupt session DBs without a readable owner.
pub const UNKNOWN_OWNER_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

const DB_FAMILY_SUFFIXES: &[&str] = &["", "-wal", "-shm", "-journal", ".watcher-snapshot"];

/// Matches `<anything>-session-<8 lowercase hex>.db`.
pub fn is_session_db_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".db") else {
        return false;
    };
    let Some(index) = stem.rfind("-session-") else {
        return false;
    };
    let suffix = &stem[index + "-session-".len()..];
    suffix.len() == 8
        && suffix
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `process.kill(pid, 0)` liveness (EPERM counts as alive: exists, not ours).
pub fn process_is_alive(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        // Without a reliable PID probe, retain the DB rather than delete a live session.
        true
    }
}

/// `Number.parseInt(value, 10)` semantics: leading optional sign + digits.
fn parse_int_prefix(raw: &str) -> Option<i64> {
    let text = raw.trim_start();
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut negative = false;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        negative = bytes[index] == b'-';
        index += 1;
    }
    let start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == start {
        return None;
    }
    let digits: i64 = text[start..index].parse().ok()?;
    Some(if negative { -digits } else { digits })
}

fn query_owner_pid(conn: &Connection) -> Option<i64> {
    let value: Option<String> = conn
        .query_row(
            "SELECT value FROM server_state WHERE key = 'pid'",
            [],
            |row| row.get(0),
        )
        .optional()
        .ok()?;
    parse_int_prefix(&value?)
}

/// Read the owning PID a backend stamped into `server_state`, or `None`.
/// Mirrors the TS read-only open with a read-write retry for rollback-needed
/// files; a busy database is never waited on.
fn read_owner_pid(db_path: &Path) -> Option<i64> {
    let flags = OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if let Ok(conn) = Connection::open_with_flags(db_path, flags | OpenFlags::SQLITE_OPEN_READ_ONLY)
    {
        let _ = conn.busy_timeout(Duration::ZERO);
        if let Some(pid) = query_owner_pid(&conn) {
            return Some(pid);
        }
    }
    if let Ok(conn) =
        Connection::open_with_flags(db_path, flags | OpenFlags::SQLITE_OPEN_READ_WRITE)
    {
        let _ = conn.busy_timeout(Duration::ZERO);
        if let Some(pid) = query_owner_pid(&conn) {
            return Some(pid);
        }
    }
    None
}

fn delete_db_family(db_path: &Path) -> bool {
    remove_holders_dir(db_path);
    let base = db_path.to_string_lossy().into_owned();
    let mut removed_any = false;
    for suffix in DB_FAMILY_SUFFIXES {
        let path = PathBuf::from(format!("{base}{suffix}"));
        match fs::remove_file(&path) {
            Ok(()) => removed_any = true,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => eprintln!(
                "trace-daemon: session-db sweep failed to unlink {}: {err}",
                path.display()
            ),
        }
    }
    removed_any
}

/// Sweep orphaned session DBs in `index_dir` with the TS default thresholds.
/// Returns `(scanned, removed)`.
pub fn sweep_orphaned_session_dbs(index_dir: &Path) -> (usize, usize) {
    sweep_orphaned_session_dbs_with(
        index_dir,
        Duration::from_millis(STALE_EMPTY_SESSION_DB_MS),
        Duration::from_millis(UNKNOWN_OWNER_MAX_AGE_MS),
    )
}

/// Sweep with explicit grace periods (tests / callers).
pub fn sweep_orphaned_session_dbs_with(
    index_dir: &Path,
    empty_max_age: Duration,
    unknown_max_age: Duration,
) -> (usize, usize) {
    let Ok(entries) = fs::read_dir(index_dir) else {
        return (0, 0);
    };
    let now = SystemTime::now();
    let mut scanned = 0usize;
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !is_session_db_name(name) {
            continue;
        }
        scanned += 1;
        let db_path = index_dir.join(&file_name);
        let Ok(metadata) = fs::metadata(&db_path) else {
            continue;
        };
        let age = metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .unwrap_or(Duration::ZERO);
        let orphaned = if metadata.len() == 0 {
            age > empty_max_age
        } else {
            match read_owner_pid(&db_path) {
                Some(pid) => !process_is_alive(pid),
                None => age > unknown_max_age,
            }
        };
        if !orphaned {
            continue;
        }
        if delete_db_family(&db_path) {
            removed += 1;
        }
    }
    (scanned, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_db_name_matches_ts_regex() {
        assert!(is_session_db_name("proj-session-deadbeef.db"));
        assert!(is_session_db_name("a-session-01234567.db"));
        assert!(!is_session_db_name("proj-session-DEADBEEF.db"));
        assert!(!is_session_db_name("proj-session-deadbeef.db-wal"));
        assert!(!is_session_db_name("proj-session-deadbee.db"));
        assert!(!is_session_db_name("proj-deadbeef.db"));
    }

    #[test]
    fn parse_int_prefix_matches_parse_int() {
        assert_eq!(parse_int_prefix(" 12345"), Some(12345));
        assert_eq!(parse_int_prefix("123abc"), Some(123));
        assert_eq!(parse_int_prefix("-7"), Some(-7));
        assert_eq!(parse_int_prefix("abc"), None);
        assert_eq!(parse_int_prefix(""), None);
    }

    #[test]
    fn process_is_alive_checks_current_pid() {
        assert!(process_is_alive(i64::from(std::process::id())));
        assert!(!process_is_alive(0));
        assert!(!process_is_alive(-1));
    }

    fn write_state_pid(path: &Path, pid: &str) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE server_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO server_state (key, value) VALUES ('pid', ?1)",
            [pid],
        )
        .unwrap();
    }

    fn set_age(path: &Path, age: Duration) {
        let file = fs::File::options().write(true).open(path).unwrap();
        let when = SystemTime::now()
            .checked_sub(age)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        file.set_times(fs::FileTimes::new().set_modified(when))
            .unwrap();
    }

    #[test]
    fn sweep_removes_only_orphaned_session_dbs() {
        let tmp = trace_testkit::TempDir::new("session-db-sweep");
        let index = tmp.path().join("index");
        fs::create_dir_all(&index).unwrap();

        // 1. Dead owner pid (+ sidecar) → removed.
        let dead = index.join("proj-session-00000001.db");
        write_state_pid(&dead, "999999999");
        fs::write(index.join("proj-session-deadbeef.db"), b"corrupt").unwrap();
        set_age(
            &index.join("proj-session-deadbeef.db"),
            Duration::from_secs(8 * 24 * 60 * 60),
        );
        fs::write(index.join("proj-session-00000001.db-wal"), b"wal").unwrap();

        // 2. Live owner pid → kept.
        let live = index.join("other-session-00000002.db");
        write_state_pid(&live, &std::process::id().to_string());

        // 3. Fresh empty file → kept; old empty file → removed.
        let empty_fresh = index.join("empty-session-00000003.db");
        fs::write(&empty_fresh, b"").unwrap();
        let empty_old = index.join("old-session-00000004.db");
        fs::write(&empty_old, b"").unwrap();
        set_age(&empty_old, Duration::from_secs(10 * 60));

        // 4. Unknown-owner fresh → kept; unknown-owner old → removed.
        let unknown_fresh = index.join("fresh-session-00000005.db");
        fs::write(&unknown_fresh, b"not sqlite").unwrap();
        let unknown_old = index.join("ancient-session-00000006.db");
        fs::write(&unknown_old, b"not sqlite").unwrap();
        set_age(&unknown_old, Duration::from_secs(8 * 24 * 60 * 60));

        // 5. Non-matching names → untouched.
        let project_db = index.join("proj-abcdef12.db");
        fs::write(&project_db, b"").unwrap();
        let upper = index.join("upper-session-DEADBEEF.db");
        fs::write(&upper, b"").unwrap();

        let (scanned, removed) = sweep_orphaned_session_dbs(&index);
        assert_eq!(scanned, 7);
        assert_eq!(removed, 4);
        assert!(!dead.exists());
        assert!(!index.join("proj-session-00000001.db-wal").exists());
        assert!(!index.join("proj-session-deadbeef.db").exists());
        assert!(!empty_old.exists());
        assert!(!unknown_old.exists());
        assert!(live.exists());
        assert!(empty_fresh.exists());
        assert!(unknown_fresh.exists());
        assert!(project_db.exists());
        assert!(upper.exists());
    }
}
