// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Schema bootstrap, upgrades and FTS trigger maintenance for trace-mcp
//! schema v38.
//!
//! The DDL in `schema_ddl.rs` is copied verbatim from the TypeScript
//! `src/db/schema.ts` `DDL` template (41 tables, 2 FTS5 virtual tables +
//! triggers) so a database created by Rust has the same shape as one created
//! by TS. Fresh databases are stamped with `schema_meta.schema_version = 38`
//! and record migrations 2–38 in `schema_migrations`, matching TS
//! `seedDatabase()` / `initializeDatabase()`. Older databases are upgraded by
//! reproducing TS `MIGRATIONS[2..=38]` in version order.

// Generated file kept separate so the huge raw string does not drown the logic.
#[path = "schema_ddl.rs"]
mod schema_ddl;

pub use schema_ddl::{
    SCHEMA_DDL, SCHEMA_VERSION, SEED_EDGE_TYPES, SEED_EXTRA_INDEXES, SEED_NODE_TYPES,
};

use rusqlite::{params, Connection, OptionalExtension};

use trace_core::{Result, TraceError};

use crate::repositories::{execute_cached, symbol_heritage::backfill_symbol_heritage};
use crate::util::{column_exists, now_iso8601, run_write_tx, table_exists};

/// Canonical DDL for the `symbols_fts` bm25 index (kept in sync with the DDL
/// block and TS `createSymbolsFtsTable`).
pub const CREATE_SYMBOLS_FTS_TABLE: &str = "CREATE VIRTUAL TABLE symbols_fts USING fts5(name, fqn, signature, summary, content=symbols, content_rowid=id)";

/// Canonical DDL for the TRA-1541 trigram index (single `name` column).
pub const CREATE_SYMBOLS_NAME_TRI_TABLE: &str = "CREATE VIRTUAL TABLE symbols_name_tri USING fts5(name, content=symbols, content_rowid=id, tokenize='trigram')";

const SYMBOLS_FTS_TRIGGERS: &str = r#"
CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, name, fqn, signature, summary)
    VALUES (new.id, new.name, new.fqn, new.signature, new.summary);
END;
CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, fqn, signature, summary)
    VALUES ('delete', old.id, old.name, old.fqn, old.signature, old.summary);
END;
CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, fqn, signature, summary)
    VALUES ('delete', old.id, old.name, old.fqn, old.signature, old.summary);
    INSERT INTO symbols_fts(rowid, name, fqn, signature, summary)
    VALUES (new.id, new.name, new.fqn, new.signature, new.summary);
END;
"#;

const SYMBOLS_NAME_TRI_TRIGGERS: &str = r#"
CREATE TRIGGER IF NOT EXISTS symbols_tri_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_name_tri(rowid, name)
    VALUES (new.id, new.name);
END;
CREATE TRIGGER IF NOT EXISTS symbols_tri_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_name_tri(symbols_name_tri, rowid, name)
    VALUES ('delete', old.id, old.name);
END;
CREATE TRIGGER IF NOT EXISTS symbols_tri_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_name_tri(symbols_name_tri, rowid, name)
    VALUES ('delete', old.id, old.name);
    INSERT INTO symbols_name_tri(rowid, name)
    VALUES (new.id, new.name);
END;
"#;

/// Create the v38 schema and seed rows on a fresh connection. Idempotent.
///
/// Mirrors TS `initializeDatabase()` on a fresh file: page_size/auto_vacuum
/// pragmas are applied before the first table when the file has none, the DDL
/// is executed, catalog rows are seeded, `schema_meta.schema_version` is
/// stamped and migrations 2–38 are recorded as already applied.
pub fn init_schema(conn: &Connection) -> Result<()> {
    // Only take effect when no table exists yet; harmless no-ops otherwise.
    conn.execute_batch("PRAGMA page_size = 4096; PRAGMA auto_vacuum = INCREMENTAL;")
        .map_err(TraceError::db)?;
    let now = now_iso8601();
    // One transaction for DDL + index creation + seed rows: keeps a fresh
    // database creation in a single journal commit and makes failure atomic.
    let tx = conn.unchecked_transaction().map_err(TraceError::db)?;
    tx.execute_batch(SCHEMA_DDL).map_err(TraceError::db)?;
    tx.execute_batch(SEED_EXTRA_INDEXES)
        .map_err(TraceError::db)?;
    {
        let mut nt = tx
            .prepare_cached("INSERT OR IGNORE INTO node_types (name) VALUES (?1)")
            .map_err(TraceError::db)?;
        for name in SEED_NODE_TYPES {
            nt.execute([name]).map_err(TraceError::db)?;
        }
        drop(nt);
        let mut et = tx
            .prepare_cached(
                "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
                 VALUES (?1, ?2, 1, ?3)",
            )
            .map_err(TraceError::db)?;
        for (name, category, description) in SEED_EDGE_TYPES {
            et.execute(params![name, category, description])
                .map_err(TraceError::db)?;
        }
        drop(et);
        tx.execute_batch(
            "INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('indexing');\
             INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('summarization');\
             INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('embedding');",
        )
        .map_err(TraceError::db)?;
        tx.execute(
            "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', ?1)",
            params![SCHEMA_VERSION.to_string()],
        )
        .map_err(TraceError::db)?;
        // Fresh DBs skip migration bodies: mark every migration applied.
        let mut sm = tx
            .prepare_cached(
                "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            )
            .map_err(TraceError::db)?;
        for version in 2..=SCHEMA_VERSION {
            sm.execute(params![version, &now]).map_err(TraceError::db)?;
        }
        drop(sm);
    }
    tx.commit().map_err(TraceError::db)?;
    Ok(())
}

/// Ensure the database is at schema v38.
///
/// Fresh/empty databases are created; older databases are upgraded by running
/// the pending TS-equivalent migrations in ascending order. A database stamped
/// with a newer version is rejected so Rust never downgrades a DB written by a
/// newer runtime.
pub fn ensure_schema(conn: &Connection) -> Result<()> {
    // Probe `schema_meta` directly so an up-to-date database needs one query;
    // only fall back to `sqlite_master` when the table itself is absent.
    let current: Option<String> = match conn
        .prepare_cached("SELECT value FROM schema_meta WHERE key = 'schema_version'")
        .and_then(|mut stmt| stmt.query_row([], |row| row.get(0)).optional())
    {
        Ok(value) => value,
        Err(err) => {
            if !table_exists(conn, "schema_meta")? {
                return init_schema(conn);
            }
            return Err(TraceError::db(err));
        }
    };

    if let Some(raw) = current {
        let version = raw
            .trim()
            .parse::<i64>()
            .map_err(|e| TraceError::Db(format!("invalid schema_version {raw:?}: {e}")))?;
        if version == SCHEMA_VERSION {
            return Ok(());
        }
        if version < SCHEMA_VERSION {
            run_migrations(conn, version)?;
            return Ok(());
        }
        return Err(TraceError::Unsupported(format!(
            "database schema version {version} is newer than supported {SCHEMA_VERSION} \
             (opened read-only or upgrade the runtime)"
        )));
    }

    init_schema(conn)
}

/// Query the schema version recorded in `schema_meta`.
pub fn schema_version(conn: &Connection) -> Result<i64> {
    let raw: String = {
        let mut stmt = conn
            .prepare_cached("SELECT value FROM schema_meta WHERE key = 'schema_version'")
            .map_err(TraceError::db)?;
        stmt.query_row([], |row| row.get(0))
            .map_err(TraceError::db)?
    };
    raw.trim()
        .parse::<i64>()
        .map_err(|e| TraceError::Db(format!("invalid schema_version {raw:?}: {e}")))
}

/// Run every migration whose version is greater than `from_version`, each in
/// its own transaction, recording `schema_migrations` and advancing
/// `schema_meta.schema_version`. Mirrors TS `runMigrations()`.
pub fn run_migrations(conn: &Connection, from_version: i64) -> Result<usize> {
    const SCHEMA_MIGRATIONS_DDL: &str = "CREATE TABLE IF NOT EXISTS schema_migrations (\
        version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL)";
    conn.execute_batch(SCHEMA_MIGRATIONS_DDL)
        .map_err(TraceError::db)?;

    let mut applied = 0usize;
    for version in 2..=SCHEMA_VERSION {
        if version <= from_version {
            continue;
        }
        run_write_tx(conn, |tx| {
            apply_migration(tx, version)?;
            execute_cached(
                tx,
                "INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
                params![version, now_iso8601()],
            )?;
            execute_cached(
                tx,
                "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', ?1)",
                params![version.to_string()],
            )?;
            Ok(())
        })?;
        applied += 1;
    }
    Ok(applied)
}

fn apply_migration(conn: &Connection, version: i64) -> Result<()> {
    match version {
        2 => exec_batch(
            conn,
            r#"
            INSERT OR IGNORE INTO edge_types (name, category, directed, description)
            VALUES
              ('calls',         'core', 1, 'Direct function/method call'),
              ('references',    'core', 1, 'Symbol reference (read/write)'),
              ('test_covers',   'core', 1, 'Test file covers a symbol or file'),
              ('graphql_resolves', 'graphql', 1, 'Resolver implements a GraphQL field'),
              ('graphql_references_type', 'graphql', 1, 'Resolver/field references a GraphQL type');
            "#,
        ),
        3 => exec_batch(
            conn,
            r#"
            INSERT OR IGNORE INTO edge_types (name, category, directed, description)
            VALUES
              ('ts_extends',    'typescript', 1, 'TypeScript class/interface extends'),
              ('ts_implements', 'typescript', 1, 'TypeScript class implements interface');
            "#,
        ),
        4 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS inference_cache (
              cache_key   TEXT PRIMARY KEY,
              model       TEXT NOT NULL,
              prompt_hash TEXT NOT NULL,
              response    TEXT NOT NULL,
              created_at  TEXT NOT NULL DEFAULT (datetime('now')),
              ttl_days    INTEGER DEFAULT 90
            );
            CREATE INDEX IF NOT EXISTS idx_inference_cache_model ON inference_cache(model);
            "#,
        ),
        5 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS env_vars (
                id              INTEGER PRIMARY KEY,
                file_id         INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                key             TEXT NOT NULL,
                value_type      TEXT NOT NULL,
                value_format    TEXT,
                comment         TEXT,
                quoted          INTEGER NOT NULL DEFAULT 0,
                line            INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_env_vars_file ON env_vars(file_id);
            CREATE INDEX IF NOT EXISTS idx_env_vars_key  ON env_vars(key);
            "#,
        ),
        6 => {
            for column in ["cyclomatic", "max_nesting", "param_count"] {
                if !column_exists(conn, "symbols", column)? {
                    conn.execute_batch(&format!("ALTER TABLE symbols ADD COLUMN {column} INTEGER"))
                        .map_err(TraceError::db)?;
                }
            }
            Ok(())
        }
        7 => {
            if !column_exists(conn, "files", "gitignored")? {
                exec_batch(
                    conn,
                    "ALTER TABLE files ADD COLUMN gitignored INTEGER NOT NULL DEFAULT 0;",
                )
            } else {
                Ok(())
            }
        }
        8 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS pi_snapshots (
                id              INTEGER PRIMARY KEY,
                snapshot_type   TEXT NOT NULL,
                created_at      TEXT NOT NULL DEFAULT (datetime('now')),
                git_head        TEXT,
                config_hash     TEXT,
                file_count      INTEGER,
                duration_ms     INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_pi_snapshots_type ON pi_snapshots(snapshot_type);

            CREATE TABLE IF NOT EXISTS pi_bug_scores (
                id              INTEGER PRIMARY KEY,
                snapshot_id     INTEGER NOT NULL REFERENCES pi_snapshots(id) ON DELETE CASCADE,
                file_id         INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                score           REAL NOT NULL,
                churn_signal    REAL,
                fix_ratio_signal REAL,
                complexity_signal REAL,
                coupling_signal REAL,
                pagerank_signal REAL,
                author_signal   REAL,
                factors         TEXT,
                UNIQUE(snapshot_id, file_id)
            );
            CREATE INDEX IF NOT EXISTS idx_pi_bug_scores_snapshot ON pi_bug_scores(snapshot_id);
            CREATE INDEX IF NOT EXISTS idx_pi_bug_scores_score ON pi_bug_scores(score DESC);

            CREATE TABLE IF NOT EXISTS pi_co_changes (
                id              INTEGER PRIMARY KEY,
                snapshot_id     INTEGER NOT NULL REFERENCES pi_snapshots(id) ON DELETE CASCADE,
                file_a_id       INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                file_b_id       INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                co_change_count INTEGER NOT NULL,
                total_a         INTEGER NOT NULL,
                total_b         INTEGER NOT NULL,
                confidence      REAL NOT NULL,
                same_module     INTEGER NOT NULL,
                UNIQUE(snapshot_id, file_a_id, file_b_id)
            );
            CREATE INDEX IF NOT EXISTS idx_pi_co_changes_snapshot ON pi_co_changes(snapshot_id);

            CREATE TABLE IF NOT EXISTS pi_tech_debt (
                id              INTEGER PRIMARY KEY,
                snapshot_id     INTEGER NOT NULL REFERENCES pi_snapshots(id) ON DELETE CASCADE,
                module_path     TEXT NOT NULL,
                score           REAL NOT NULL,
                complexity_score REAL,
                coupling_score  REAL,
                test_gap_score  REAL,
                churn_score     REAL,
                recommendations TEXT,
                UNIQUE(snapshot_id, module_path)
            );
            CREATE INDEX IF NOT EXISTS idx_pi_tech_debt_snapshot ON pi_tech_debt(snapshot_id);

            CREATE TABLE IF NOT EXISTS pi_health_history (
                id              INTEGER PRIMARY KEY,
                file_path       TEXT NOT NULL,
                recorded_at     TEXT NOT NULL DEFAULT (datetime('now')),
                bug_score       REAL,
                complexity_avg  REAL,
                coupling_ce     REAL,
                churn_per_week  REAL,
                test_coverage   REAL
            );
            CREATE INDEX IF NOT EXISTS idx_pi_health_file ON pi_health_history(file_path);
            CREATE INDEX IF NOT EXISTS idx_pi_health_date ON pi_health_history(recorded_at);
            "#,
        ),
        9 => {
            if !column_exists(conn, "files", "workspace")? {
                exec_batch(conn, "ALTER TABLE files ADD COLUMN workspace TEXT;")?;
            }
            if !column_exists(conn, "edges", "is_cross_ws")? {
                exec_batch(
                    conn,
                    "ALTER TABLE edges ADD COLUMN is_cross_ws INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
            exec_batch(
                conn,
                "CREATE INDEX IF NOT EXISTS idx_files_workspace ON files(workspace);\
                 CREATE INDEX IF NOT EXISTS idx_edges_cross_ws ON edges(is_cross_ws) WHERE is_cross_ws = 1;",
            )
        }
        10 => exec_batch(
            conn,
            r#"
            CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);
            CREATE INDEX IF NOT EXISTS idx_orm_models_name ON orm_models(name);
            CREATE INDEX IF NOT EXISTS idx_edges_src_tgt_type ON edges(source_node_id, target_node_id, edge_type_id);
            "#,
        ),
        11 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS domains (
                id          INTEGER PRIMARY KEY,
                name        TEXT NOT NULL,
                parent_id   INTEGER REFERENCES domains(id) ON DELETE SET NULL,
                description TEXT,
                path_hints  TEXT,
                confidence  REAL NOT NULL DEFAULT 1.0,
                is_manual   INTEGER NOT NULL DEFAULT 0,
                metadata    TEXT,
                created_at  TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at  TEXT NOT NULL DEFAULT (datetime('now')),
                UNIQUE(name, parent_id)
            );
            CREATE INDEX IF NOT EXISTS idx_domains_parent ON domains(parent_id);

            CREATE TABLE IF NOT EXISTS symbol_domains (
                id          INTEGER PRIMARY KEY,
                symbol_id   INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
                domain_id   INTEGER NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
                relevance   REAL NOT NULL DEFAULT 1.0,
                is_manual   INTEGER NOT NULL DEFAULT 0,
                inferred_by TEXT NOT NULL DEFAULT 'heuristic',
                metadata    TEXT,
                UNIQUE(symbol_id, domain_id)
            );
            CREATE INDEX IF NOT EXISTS idx_symbol_domains_symbol ON symbol_domains(symbol_id);
            CREATE INDEX IF NOT EXISTS idx_symbol_domains_domain ON symbol_domains(domain_id);

            CREATE TABLE IF NOT EXISTS file_domains (
                id          INTEGER PRIMARY KEY,
                file_id     INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
                domain_id   INTEGER NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
                relevance   REAL NOT NULL DEFAULT 1.0,
                is_manual   INTEGER NOT NULL DEFAULT 0,
                inferred_by TEXT NOT NULL DEFAULT 'heuristic',
                UNIQUE(file_id, domain_id)
            );
            CREATE INDEX IF NOT EXISTS idx_file_domains_file ON file_domains(file_id);
            CREATE INDEX IF NOT EXISTS idx_file_domains_domain ON file_domains(domain_id);

            CREATE TABLE IF NOT EXISTS domain_embeddings (
                domain_id   INTEGER PRIMARY KEY REFERENCES domains(id) ON DELETE CASCADE,
                embedding   BLOB NOT NULL
            );
            "#,
        ),
        12 => exec_batch(
            conn,
            r#"
            INSERT OR IGNORE INTO node_types (name) VALUES ('service');

            INSERT OR IGNORE INTO edge_types (name, category, directed, description) VALUES
              ('runtime_calls', 'runtime', 1, 'Observed runtime call between symbols'),
              ('runtime_routes_to', 'runtime', 1, 'Observed HTTP request to route handler'),
              ('runtime_queries', 'runtime', 1, 'Runtime DB query from code to database service'),
              ('runtime_calls_service', 'runtime', 1, 'Runtime call to external service'),
              ('runtime_publishes', 'runtime', 1, 'Runtime message publish to queue/topic'),
              ('runtime_consumes', 'runtime', 1, 'Runtime message consumption from queue/topic');

            CREATE TABLE IF NOT EXISTS runtime_traces (
                id              INTEGER PRIMARY KEY,
                trace_id        TEXT NOT NULL UNIQUE,
                root_service    TEXT,
                root_operation  TEXT,
                started_at      TEXT NOT NULL,
                duration_us     INTEGER,
                status          TEXT DEFAULT 'ok',
                ingested_at     TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE INDEX IF NOT EXISTS idx_rt_traces_started ON runtime_traces(started_at);

            CREATE TABLE IF NOT EXISTS runtime_spans (
                id              INTEGER PRIMARY KEY,
                trace_id        INTEGER NOT NULL REFERENCES runtime_traces(id) ON DELETE CASCADE,
                span_id         TEXT NOT NULL,
                parent_span_id  TEXT,
                service_name    TEXT NOT NULL,
                operation       TEXT NOT NULL,
                kind            TEXT NOT NULL,
                started_at      TEXT NOT NULL,
                duration_us     INTEGER NOT NULL,
                status_code     INTEGER DEFAULT 0,
                status_message  TEXT,
                attributes      TEXT,
                mapped_node_id  INTEGER REFERENCES nodes(id),
                mapping_method  TEXT,
                UNIQUE(trace_id, span_id)
            );
            CREATE INDEX IF NOT EXISTS idx_rs_trace ON runtime_spans(trace_id);
            CREATE INDEX IF NOT EXISTS idx_rs_mapped_node ON runtime_spans(mapped_node_id);
            CREATE INDEX IF NOT EXISTS idx_rs_service ON runtime_spans(service_name);
            CREATE INDEX IF NOT EXISTS idx_rs_started ON runtime_spans(started_at);

            CREATE TABLE IF NOT EXISTS runtime_services (
                id              INTEGER PRIMARY KEY,
                name            TEXT NOT NULL UNIQUE,
                kind            TEXT,
                first_seen_at   TEXT NOT NULL,
                last_seen_at    TEXT NOT NULL,
                metadata        TEXT
            );

            CREATE TABLE IF NOT EXISTS runtime_aggregates (
                id              INTEGER PRIMARY KEY,
                node_id         INTEGER NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
                bucket          TEXT NOT NULL,
                call_count      INTEGER NOT NULL DEFAULT 0,
                error_count     INTEGER NOT NULL DEFAULT 0,
                total_duration_us INTEGER NOT NULL DEFAULT 0,
                min_duration_us INTEGER,
                max_duration_us INTEGER,
                percentiles     TEXT,
                UNIQUE(node_id, bucket)
            );
            CREATE INDEX IF NOT EXISTS idx_ra_node ON runtime_aggregates(node_id);
            CREATE INDEX IF NOT EXISTS idx_ra_bucket ON runtime_aggregates(bucket);
            CREATE INDEX IF NOT EXISTS idx_rs_trace_parent ON runtime_spans(trace_id, parent_span_id);
            "#,
        ),
        13 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS graph_snapshots (
                id              INTEGER PRIMARY KEY,
                commit_hash     TEXT,
                created_at      TEXT NOT NULL DEFAULT (datetime('now')),
                snapshot_type   TEXT NOT NULL,
                file_path       TEXT,
                data            TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_gs_type ON graph_snapshots(snapshot_type);
            CREATE INDEX IF NOT EXISTS idx_gs_commit ON graph_snapshots(commit_hash);
            CREATE INDEX IF NOT EXISTS idx_gs_file ON graph_snapshots(file_path);
            CREATE INDEX IF NOT EXISTS idx_gs_created ON graph_snapshots(created_at);
            "#,
        ),
        14 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS symbol_trigrams (
                symbol_id INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
                trigram   TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_trigrams_tri ON symbol_trigrams(trigram);
            CREATE INDEX IF NOT EXISTS idx_trigrams_sym ON symbol_trigrams(symbol_id);

            CREATE TABLE IF NOT EXISTS co_changes (
                file_a TEXT NOT NULL,
                file_b TEXT NOT NULL,
                co_change_count INTEGER NOT NULL,
                total_changes_a INTEGER NOT NULL,
                total_changes_b INTEGER NOT NULL,
                confidence REAL NOT NULL,
                last_co_change TEXT,
                window_days INTEGER NOT NULL DEFAULT 180,
                PRIMARY KEY (file_a, file_b)
            );
            CREATE INDEX IF NOT EXISTS idx_co_changes_a ON co_changes(file_a);
            CREATE INDEX IF NOT EXISTS idx_co_changes_b ON co_changes(file_b);

            CREATE TABLE IF NOT EXISTS communities (
                id INTEGER PRIMARY KEY,
                label TEXT,
                file_count INTEGER,
                cohesion REAL,
                internal_edges INTEGER,
                external_edges INTEGER,
                computed_at TEXT NOT NULL DEFAULT (datetime('now'))
            );

            CREATE TABLE IF NOT EXISTS community_members (
                community_id INTEGER NOT NULL REFERENCES communities(id) ON DELETE CASCADE,
                file_path TEXT NOT NULL,
                PRIMARY KEY (community_id, file_path)
            );
            CREATE INDEX IF NOT EXISTS idx_cm_community ON community_members(community_id);
            "#,
        ),
        15 => {
            if !column_exists(conn, "files", "mtime_ms")? {
                exec_batch(conn, "ALTER TABLE files ADD COLUMN mtime_ms INTEGER;")
            } else {
                Ok(())
            }
        }
        16 => exec_batch(
            conn,
            r#"
            CREATE INDEX IF NOT EXISTS idx_symbols_has_heritage
            ON symbols(file_id)
            WHERE metadata IS NOT NULL
              AND (json_extract(metadata, '$.extends') IS NOT NULL
                OR json_extract(metadata, '$.implements') IS NOT NULL)
            "#,
        ),
        17 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS indexing_progress (
              pipeline TEXT PRIMARY KEY,
              phase TEXT NOT NULL DEFAULT 'idle',
              processed INTEGER NOT NULL DEFAULT 0,
              total INTEGER NOT NULL DEFAULT 0,
              started_at INTEGER NOT NULL DEFAULT 0,
              completed_at INTEGER NOT NULL DEFAULT 0,
              error TEXT,
              updated_at INTEGER NOT NULL DEFAULT 0
            );
            INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('indexing');
            INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('summarization');
            INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('embedding');
            "#,
        ),
        18 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS server_state (
              key TEXT PRIMARY KEY,
              value TEXT NOT NULL
            )
            "#,
        ),
        19 => {
            if !column_exists(conn, "edges", "resolution_tier")? {
                exec_batch(
                    conn,
                    "ALTER TABLE edges ADD COLUMN resolution_tier TEXT NOT NULL DEFAULT 'ast_resolved';",
                )?;
            }
            exec_batch(
                conn,
                "CREATE INDEX IF NOT EXISTS idx_edges_resolution_tier ON edges(resolution_tier);",
            )
        }
        20 => {
            let mut stmt = conn
                .prepare_cached(
                    "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
                     VALUES (?1, ?2, 1, ?3)",
                )
                .map_err(TraceError::db)?;
            for (name, category, description) in SEED_EDGE_TYPES {
                stmt.execute(params![name, category, description])
                    .map_err(TraceError::db)?;
            }
            Ok(())
        }
        21 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS embedding_meta (
              key   TEXT PRIMARY KEY,
              value TEXT NOT NULL
            )
            "#,
        ),
        22 => exec_batch(
            conn,
            "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
             VALUES ('embeds', 'markdown', 1, 'Markdown embed (![[X]]) — note transcludes another note');",
        ),
        23 => exec_batch(
            conn,
            "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
             VALUES ('tagged', 'markdown', 1, 'Note is tagged with a #tag (frontmatter or inline)');",
        ),
        24 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS repo_metadata (
              key   TEXT PRIMARY KEY,
              value TEXT NOT NULL
            );
            "#,
        ),
        25 => {
            if !column_exists(conn, "edges", "confidence")? {
                exec_batch(
                    conn,
                    "ALTER TABLE edges ADD COLUMN confidence REAL NOT NULL DEFAULT 0.95;",
                )?;
            }
            exec_batch(
                conn,
                r#"
                UPDATE edges SET confidence = 1.00 WHERE resolution_tier = 'lsp_resolved';
                UPDATE edges SET confidence = 0.95 WHERE resolution_tier = 'ast_resolved';
                UPDATE edges SET confidence = 0.70 WHERE resolution_tier = 'ast_inferred';
                UPDATE edges SET confidence = 0.40 WHERE resolution_tier = 'text_matched';
                CREATE TRIGGER IF NOT EXISTS edges_confidence_from_tier
                AFTER INSERT ON edges
                WHEN NEW.confidence = 0.95 AND NEW.resolution_tier != 'ast_resolved'
                BEGIN
                  UPDATE edges SET confidence = CASE NEW.resolution_tier
                    WHEN 'lsp_resolved' THEN 1.0
                    WHEN 'ast_inferred' THEN 0.7
                    WHEN 'text_matched' THEN 0.4
                    ELSE 0.95
                  END
                  WHERE id = NEW.id;
                END;
                "#,
            )
        }
        26 => exec_batch(conn, "UPDATE files SET content_hash = NULL;"),
        27 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS ranking_pins (
                scope       TEXT NOT NULL CHECK (scope IN ('symbol', 'file')),
                target_id   TEXT NOT NULL,
                weight      REAL NOT NULL DEFAULT 2.0,
                expires_at  INTEGER,
                created_by  TEXT NOT NULL DEFAULT 'user',
                created_at  INTEGER NOT NULL,
                PRIMARY KEY (scope, target_id)
            );
            CREATE INDEX IF NOT EXISTS idx_ranking_pins_expires ON ranking_pins(expires_at);
            "#,
        ),
        28 => exec_batch(
            conn,
            r#"
            CREATE TABLE IF NOT EXISTS pass_cache (
                task_name   TEXT NOT NULL,
                cache_key   TEXT NOT NULL,
                value_json  TEXT NOT NULL,
                created_at  INTEGER NOT NULL,
                PRIMARY KEY (task_name, cache_key)
            );
            CREATE INDEX IF NOT EXISTS idx_pass_cache_created ON pass_cache(created_at);
            "#,
        ),
        29 => exec_batch(
            conn,
            "CREATE INDEX IF NOT EXISTS idx_symbols_file_line ON symbols(file_id, line_start);",
        ),
        30 => exec_batch(
            conn,
            r#"
            CREATE INDEX IF NOT EXISTS idx_symbols_parent ON symbols(parent_id);
            CREATE INDEX IF NOT EXISTS idx_symbols_exported
              ON symbols(json_extract(metadata, '$.exported'))
              WHERE json_extract(metadata, '$.exported') IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_edges_resolved ON edges(resolved) WHERE resolved = 1;
            "#,
        ),
        31 => {
            exec_batch(conn, "DROP TRIGGER IF EXISTS edges_confidence_from_tier;")?;
            exec_batch(
                conn,
                r#"
                CREATE TRIGGER edges_confidence_from_tier
                AFTER INSERT ON edges
                WHEN NEW.confidence = 0.95 AND NEW.resolution_tier != 'ast_resolved'
                BEGIN
                  UPDATE edges SET confidence = CASE NEW.resolution_tier
                    WHEN 'scip_resolved' THEN 1.0
                    WHEN 'lsp_resolved' THEN 1.0
                    WHEN 'ast_inferred' THEN 0.7
                    WHEN 'text_matched' THEN 0.4
                    ELSE 0.95
                  END
                  WHERE id = NEW.id;
                END;
                UPDATE edges SET confidence = 1.00 WHERE resolution_tier = 'scip_resolved';
                "#,
            )
        }
        32 => exec_batch(
            conn,
            r#"
            CREATE INDEX IF NOT EXISTS idx_symbols_call_sites ON symbols(file_id)
              WHERE json_extract(metadata, '$.callSites') IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_symbols_type_refs ON symbols(file_id)
              WHERE json_extract(metadata, '$.typeRefs') IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_symbols_bases ON symbols(file_id)
              WHERE json_extract(metadata, '$.bases') IS NOT NULL;
            "#,
        ),
        33 => {
            create_symbols_name_tri_table(conn, true)?;
            exec_batch(
                conn,
                "INSERT INTO symbols_name_tri(symbols_name_tri) VALUES('rebuild');",
            )?;
            ensure_name_tri_triggers(conn)?;
            exec_batch(conn, "DROP TABLE IF EXISTS symbol_trigrams;")
        }
        34 => {
            exec_batch(
                conn,
                r#"
                CREATE TABLE IF NOT EXISTS symbol_heritage (
                    symbol_id   INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
                    parent_name TEXT NOT NULL,
                    kind        TEXT NOT NULL CHECK (kind IN ('extends', 'implements')),
                    PRIMARY KEY (symbol_id, parent_name, kind)
                );
                CREATE INDEX IF NOT EXISTS idx_symbol_heritage_parent ON symbol_heritage(parent_name);
                "#,
            )?;
            let _ = backfill_symbol_heritage(conn)?;
            Ok(())
        }
        35 => exec_batch(
            conn,
            "CREATE INDEX IF NOT EXISTS idx_files_language ON files(language);",
        ),
        36 => exec_batch(
            conn,
            "CREATE INDEX IF NOT EXISTS idx_routes_controller_symbol ON routes(controller_symbol_id);",
        ),
        37 => exec_batch(
            conn,
            r#"
            CREATE TEMP TABLE gs_keep AS
              SELECT * FROM graph_snapshots WHERE snapshot_type NOT IN ('coupling', 'coupling_summary');
            DROP TABLE graph_snapshots;
            CREATE TABLE graph_snapshots (
              id              INTEGER PRIMARY KEY,
              commit_hash     TEXT,
              created_at      TEXT NOT NULL DEFAULT (datetime('now')),
              snapshot_type   TEXT NOT NULL,
              file_path       TEXT,
              data            TEXT NOT NULL
            );
            INSERT INTO graph_snapshots SELECT * FROM gs_keep;
            DROP TABLE gs_keep;
            CREATE INDEX IF NOT EXISTS idx_gs_type ON graph_snapshots(snapshot_type);
            CREATE INDEX IF NOT EXISTS idx_gs_commit ON graph_snapshots(commit_hash);
            CREATE INDEX IF NOT EXISTS idx_gs_file ON graph_snapshots(file_path);
            CREATE INDEX IF NOT EXISTS idx_gs_created ON graph_snapshots(created_at);
            "#,
        ),
        38 => exec_batch(
            conn,
            "CREATE INDEX IF NOT EXISTS idx_components_name ON components(name);\
             CREATE INDEX IF NOT EXISTS idx_components_file ON components(file_id);",
        ),
        other => Err(TraceError::Db(format!("unknown migration version {other}"))),
    }
}

fn exec_batch(conn: &Connection, sql: &str) -> Result<()> {
    conn.execute_batch(sql).map_err(TraceError::db)
}

/// Create the `symbols_fts` virtual table. `if_not_exists` mirrors TS
/// `createSymbolsFtsTable(db, { ifNotExists: true })`.
pub fn create_symbols_fts_table(conn: &Connection, if_not_exists: bool) -> Result<()> {
    let sql = if if_not_exists {
        "CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(name, fqn, signature, summary, content=symbols, content_rowid=id)"
    } else {
        CREATE_SYMBOLS_FTS_TABLE
    };
    conn.execute_batch(sql).map_err(TraceError::db)
}

/// Create the `symbols_name_tri` trigram FTS5 virtual table (TRA-1541).
pub fn create_symbols_name_tri_table(conn: &Connection, if_not_exists: bool) -> Result<()> {
    let sql = if if_not_exists {
        "CREATE VIRTUAL TABLE IF NOT EXISTS symbols_name_tri USING fts5(name, content=symbols, content_rowid=id, tokenize='trigram')"
    } else {
        CREATE_SYMBOLS_NAME_TRI_TABLE
    };
    conn.execute_batch(sql).map_err(TraceError::db)
}

/// (Re)create only the trigram sync triggers (idempotent).
pub fn ensure_name_tri_triggers(conn: &Connection) -> Result<()> {
    conn.execute_batch(SYMBOLS_NAME_TRI_TRIGGERS)
        .map_err(TraceError::db)
}

const FTS_TRIGGER_STATE_SQL: &str = "\
    SELECT \
      COALESCE(SUM(CASE WHEN type = 'trigger' AND name IN ('symbols_ai','symbols_ad','symbols_au') THEN 1 ELSE 0 END), 0), \
      COALESCE(SUM(CASE WHEN type = 'trigger' AND name IN ('symbols_tri_ai','symbols_tri_ad','symbols_tri_au') THEN 1 ELSE 0 END), 0), \
      COALESCE(MAX(CASE WHEN type = 'table' AND name = 'symbols_name_tri' THEN 1 ELSE 0 END), 0) \
    FROM sqlite_master";

/// Count the armed FTS trigger families and whether the trigram table exists
/// in a single scan of `sqlite_master`.
fn fts_trigger_state(conn: &Connection) -> Result<(i64, i64, bool)> {
    let mut stmt = conn
        .prepare_cached(FTS_TRIGGER_STATE_SQL)
        .map_err(TraceError::db)?;
    let (fts, tri, has_tri): (i64, i64, i64) = stmt
        .query_row([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(TraceError::db)?;
    Ok((fts, tri, has_tri > 0))
}

fn ensure_fts5_triggers_state(conn: &Connection, fts: i64, tri: i64, has_tri: bool) -> Result<()> {
    if has_tri {
        if fts == 3 && tri == 3 {
            return Ok(());
        }
        if fts != 3 {
            conn.execute_batch(SYMBOLS_FTS_TRIGGERS)
                .map_err(TraceError::db)?;
        }
        if tri != 3 {
            ensure_name_tri_triggers(conn)?;
        }
        Ok(())
    } else {
        if fts == 3 {
            return Ok(());
        }
        conn.execute_batch(SYMBOLS_FTS_TRIGGERS)
            .map_err(TraceError::db)
    }
}

/// (Re)create the 6 FTS sync triggers without touching rows. Idempotent
/// repair for a bulk run that crashed between disable and re-enable.
pub fn ensure_fts5_triggers(conn: &Connection) -> Result<()> {
    let (fts, tri, has_tri) = fts_trigger_state(conn)?;
    ensure_fts5_triggers_state(conn, fts, tri, has_tri)
}

/// Startup check combining the pending bulk-FTS marker and trigger probe into
/// one `SELECT`. Runs pending-repair when needed, otherwise only arms missing
/// triggers.
pub(crate) fn ensure_open_fts_ready(conn: &Connection) -> Result<()> {
    let (pending, fts, tri, has_tri): (Option<String>, i64, i64, i64) = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT \
                   (SELECT value FROM repo_metadata WHERE key = 'fts_rebuild_pending'), \
                   COALESCE(SUM(CASE WHEN type = 'trigger' AND name IN ('symbols_ai','symbols_ad','symbols_au') THEN 1 ELSE 0 END), 0), \
                   COALESCE(SUM(CASE WHEN type = 'trigger' AND name IN ('symbols_tri_ai','symbols_tri_ad','symbols_tri_au') THEN 1 ELSE 0 END), 0), \
                   COALESCE(MAX(CASE WHEN type = 'table' AND name = 'symbols_name_tri' THEN 1 ELSE 0 END), 0) \
                 FROM sqlite_master",
            )
            .map_err(TraceError::db)?;
        stmt.query_row([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .map_err(TraceError::db)?
    };
    if pending.as_deref() == Some("1") {
        run_write_tx(conn, |conn| {
            enable_fts5_triggers(conn)?;
            execute_cached(
                conn,
                "DELETE FROM repo_metadata WHERE key = ?1",
                [crate::store::FTS_REBUILD_PENDING_KEY],
            )?;
            Ok(())
        })?;
        return Ok(());
    }
    ensure_fts5_triggers_state(conn, fts, tri, has_tri != 0)?;
    Ok(())
}

/// Drop both trigger families (`symbols_{ai,ad,au}` and
/// `symbols_tri_{ai,ad,au}`) during bulk inserts. MUST be paired with
/// [`enable_fts5_triggers`] (or [`ensure_fts5_triggers`]) in a finally-style
/// path so a bulk failure cannot leave triggers dropped.
pub fn disable_fts5_triggers(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS symbols_ai;\
         DROP TRIGGER IF EXISTS symbols_ad;\
         DROP TRIGGER IF EXISTS symbols_au;\
         DROP TRIGGER IF EXISTS symbols_tri_ai;\
         DROP TRIGGER IF EXISTS symbols_tri_ad;\
         DROP TRIGGER IF EXISTS symbols_tri_au;",
    )
    .map_err(TraceError::db)
}

/// SQLite `PRAGMA temp_store` values: `0` default, `1` file, `2` memory.
const TEMP_STORE_FILE: i64 = 1;

fn read_temp_store(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA temp_store", [], |row| row.get(0))
        .map_err(TraceError::db)
}

fn set_temp_store(conn: &Connection, mode: i64) -> Result<()> {
    conn.execute_batch(&format!("PRAGMA temp_store = {mode};"))
        .map_err(TraceError::db)
}

/// Temporarily route SQLite temporary tables/sorter spill to disk (`FILE`)
/// for bulk FTS rebuilds and large sorts, restoring the connection's prior
/// mode when dropped or via [`Self::restore`].
///
/// `temp_store = MEMORY` keeps small query sorts off disk, but a bulk FTS
/// rebuild can materialize a multi-hundred-megabyte transient index; this
/// guard bounds that spike without changing normal query behavior. Nested
/// activation is a no-op because the inner guard observes `TEMP_STORE_FILE`.
pub(crate) struct TempStoreFileGuard<'a> {
    conn: &'a Connection,
    previous: i64,
    restored: bool,
}

// Test-only observation of `PRAGMA temp_store` at the exact point an FTS
// rebuild runs (reset by each test that asserts the active mode).
#[cfg(test)]
thread_local! {
    pub(crate) static LAST_FTS_REBUILD_TEMP_STORE: std::cell::Cell<Option<i64>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn record_fts_rebuild_temp_store(conn: &Connection) {
    let mode = conn
        .query_row("PRAGMA temp_store", [], |row| row.get(0))
        .ok();
    LAST_FTS_REBUILD_TEMP_STORE.with(|slot| slot.set(mode));
}

#[cfg(not(test))]
pub(crate) fn record_fts_rebuild_temp_store(_conn: &Connection) {}

impl<'a> TempStoreFileGuard<'a> {
    pub(crate) fn activate(conn: &'a Connection) -> Result<Self> {
        let previous = read_temp_store(conn)?;
        if previous != TEMP_STORE_FILE {
            set_temp_store(conn, TEMP_STORE_FILE)?;
        }
        Ok(Self {
            conn,
            previous,
            restored: false,
        })
    }

    pub(crate) fn restore(mut self) -> Result<()> {
        self.restored = true;
        if self.previous != TEMP_STORE_FILE {
            set_temp_store(self.conn, self.previous)?;
        }
        Ok(())
    }
}

impl Drop for TempStoreFileGuard<'_> {
    fn drop(&mut self) {
        if !self.restored && self.previous != TEMP_STORE_FILE {
            let _ = set_temp_store(self.conn, self.previous);
        }
    }
}

/// Rebuild both FTS5 index families from `symbols`, then re-arm all triggers.
///
/// Runs with `temp_store = FILE` so the FTS5 rebuild's transient sorter does
/// not pin memory, restoring the connection's prior mode afterwards.
pub fn enable_fts5_triggers(conn: &Connection) -> Result<()> {
    let temp_store = TempStoreFileGuard::activate(conn)?;
    record_fts_rebuild_temp_store(conn);
    let outcome = (|| -> Result<()> {
        conn.execute_batch("INSERT INTO symbols_fts(symbols_fts) VALUES('rebuild');")
            .map_err(TraceError::db)?;
        let (fts, tri, has_tri) = fts_trigger_state(conn)?;
        if has_tri {
            conn.execute_batch("INSERT INTO symbols_name_tri(symbols_name_tri) VALUES('rebuild');")
                .map_err(TraceError::db)?;
        }
        ensure_fts5_triggers_state(conn, fts, tri, has_tri)
    })();
    match outcome {
        Ok(()) => temp_store.restore(),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use trace_core::SCHEMA_VERSION as CORE_SCHEMA_VERSION;

    #[test]
    fn schema_constants_match_core() {
        assert_eq!(SCHEMA_VERSION, CORE_SCHEMA_VERSION);
        assert_eq!(SCHEMA_VERSION, 38);
    }

    #[test]
    fn init_schema_is_idempotent_and_seeds_types() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        init_schema(&conn).unwrap();

        assert_eq!(schema_version(&conn).unwrap(), 38);
        let node_types: i64 = conn
            .query_row("SELECT COUNT(*) FROM node_types", [], |r| r.get(0))
            .unwrap();
        assert_eq!(node_types, SEED_NODE_TYPES.len() as i64);
        let edge_types: i64 = conn
            .query_row("SELECT COUNT(*) FROM edge_types", [], |r| r.get(0))
            .unwrap();
        assert_eq!(edge_types, SEED_EDGE_TYPES.len() as i64);
        let calls: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM edge_types WHERE name = 'calls'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(calls, 1);
        let migrations: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
            .unwrap();
        assert_eq!(migrations, 37);
        let min: i64 = conn
            .query_row("SELECT MIN(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .unwrap();
        let max: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!((min, max), (2, 38));
    }

    #[test]
    fn rejects_newer_schema_version() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn.execute(
            "UPDATE schema_meta SET value = '99' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
        let err = ensure_schema(&conn).unwrap_err();
        assert!(
            matches!(err, TraceError::Unsupported(_)),
            "unexpected: {err:?}"
        );
    }

    #[test]
    fn upgrades_v35_database_through_38() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_routes_controller_symbol;\
             DROP INDEX IF EXISTS idx_components_name;\
             DROP INDEX IF EXISTS idx_components_file;\
             UPDATE schema_meta SET value = '35' WHERE key = 'schema_version';\
             DELETE FROM schema_migrations WHERE version > 35;",
        )
        .unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), 38);
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_routes_controller_symbol'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
        for index in ["idx_components_name", "idx_components_file"] {
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                    [index],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "missing index {index}");
        }
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version >= 36",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 3);
    }

    #[test]
    fn migration_38_indexes_existing_components_table() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_components_name;\
             DROP INDEX IF EXISTS idx_components_file;\
             INSERT INTO files (path, indexed_at) VALUES ('src/Card.vue', '2026-01-01T00:00:00Z');\
             INSERT INTO components (file_id, name, kind, framework) VALUES (1, 'UserCard', 'component', 'vue');\
             UPDATE schema_meta SET value = '37' WHERE key = 'schema_version';\
             DELETE FROM schema_migrations WHERE version > 37;",
        )
        .unwrap();
        // Pre-migration: component lookup/delete predicates scan the table.
        let plan = |conn: &Connection, sql: &str| -> String {
            let mut stmt = conn.prepare(sql).unwrap();
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect::<Vec<_>>();
            rows.join("\n")
        };
        assert!(plan(&conn, "EXPLAIN QUERY PLAN SELECT path FROM files WHERE id = (SELECT file_id FROM components WHERE name = 'UserCard') LIMIT 1")
            .contains("SCAN components"));
        ensure_schema(&conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), 38);
        assert!(plan(&conn, "EXPLAIN QUERY PLAN SELECT path FROM files WHERE id = (SELECT file_id FROM components WHERE name = 'UserCard') LIMIT 1")
            .contains("idx_components_name"));
        assert!(plan(
            &conn,
            "EXPLAIN QUERY PLAN DELETE FROM components WHERE file_id = 1"
        )
        .contains("idx_components_file"));
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version = 38",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn ensure_schema_handles_present_but_unstamped_meta_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        ensure_schema(&conn).unwrap();
        assert_eq!(schema_version(&conn).unwrap(), 38);
    }

    #[test]
    fn temp_store_file_guard_activates_nests_and_restores() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA temp_store = MEMORY;").unwrap();
        let mode = |conn: &Connection| -> i64 {
            conn.query_row("PRAGMA temp_store", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(mode(&conn), 2);
        let outer = TempStoreFileGuard::activate(&conn).unwrap();
        assert_eq!(mode(&conn), TEMP_STORE_FILE);
        let inner = TempStoreFileGuard::activate(&conn).unwrap();
        assert_eq!(mode(&conn), TEMP_STORE_FILE);
        inner.restore().unwrap();
        assert_eq!(
            mode(&conn),
            TEMP_STORE_FILE,
            "inner restore must not clear outer FILE mode"
        );
        outer.restore().unwrap();
        assert_eq!(mode(&conn), 2);

        let dropped = TempStoreFileGuard::activate(&conn).unwrap();
        assert_eq!(mode(&conn), TEMP_STORE_FILE);
        drop(dropped);
        assert_eq!(mode(&conn), 2);
    }

    #[test]
    fn enable_fts5_triggers_restores_temp_store() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn.execute_batch("PRAGMA temp_store = MEMORY;").unwrap();
        LAST_FTS_REBUILD_TEMP_STORE.with(|slot| slot.set(None));
        enable_fts5_triggers(&conn).unwrap();
        assert_eq!(
            LAST_FTS_REBUILD_TEMP_STORE.with(|slot| slot.get()),
            Some(TEMP_STORE_FILE),
            "FTS rebuild must run with FILE temp_store"
        );
        let mode: i64 = conn
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 2);
    }

    #[test]
    fn ensure_open_fts_ready_repairs_pending_and_arms_missing() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO files (path, indexed_at) VALUES ('a.ts', 'now');\
             DROP TRIGGER symbols_tri_au;",
        )
        .unwrap();
        ensure_open_fts_ready(&conn).unwrap();
        let (fts, tri, has_tri) = fts_trigger_state(&conn).unwrap();
        assert_eq!((fts, tri, has_tri), (3, 3, true));

        // Simulate crashed bulk run: markers set, triggers gone, new row unindexed.
        conn.execute_batch(
            "PRAGMA temp_store = MEMORY;\
             INSERT INTO symbols (file_id, symbol_id, name, kind, byte_start, byte_end) \
             VALUES (1, 'a.ts::crashed#function', 'crashedfn', 'function', 0, 5);\
             DROP TRIGGER symbols_ai; DROP TRIGGER symbols_ad; DROP TRIGGER symbols_au;\
             DROP TRIGGER symbols_tri_ai; DROP TRIGGER symbols_tri_ad; DROP TRIGGER symbols_tri_au;",
        )
        .unwrap();
        execute_cached(
            &conn,
            "INSERT OR REPLACE INTO repo_metadata (key, value) VALUES ('fts_rebuild_pending', '1')",
            [],
        )
        .unwrap();
        LAST_FTS_REBUILD_TEMP_STORE.with(|slot| slot.set(None));
        ensure_open_fts_ready(&conn).unwrap();
        assert_eq!(
            LAST_FTS_REBUILD_TEMP_STORE.with(|slot| slot.get()),
            Some(TEMP_STORE_FILE),
            "open-time pending repair must rebuild with FILE temp_store"
        );
        let temp_mode: i64 = conn
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(temp_mode, 2, "open repair restores MEMORY after rebuild");
        let (fts, tri, has_tri) = fts_trigger_state(&conn).unwrap();
        assert_eq!((fts, tri, has_tri), (3, 3, true));
        let pending: Option<String> = conn
            .query_row(
                "SELECT value FROM repo_metadata WHERE key = 'fts_rebuild_pending'",
                [],
                |r| r.get(0),
            )
            .optional()
            .unwrap();
        assert_eq!(pending, None);
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'crashedfn'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
        conn.execute_batch(
            "INSERT INTO symbols_fts(symbols_fts) VALUES('integrity-check');\
             INSERT INTO symbols_name_tri(symbols_name_tri) VALUES('integrity-check');",
        )
        .unwrap();
    }
}
