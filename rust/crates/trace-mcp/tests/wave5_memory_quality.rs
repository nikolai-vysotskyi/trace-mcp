// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Wave 5 — decision-memory output quality tests for the memory tool family
//! (`trace-mcp/src/tools/family_memory.rs` + `family_memory_db.rs`).
//!
//! Covers: near-duplicate merging in `query_decisions`, staleness /
//! contradiction / low-confidence signals with actionable recommendations,
//! FTS relevance ordering for search, provenance in compact wake-up entries
//! (date-only `when`, conditional `confidence`/`source`), and confidence in
//! markdown export. Also prints before/after payload sizes (bytes and
//! ceil(bytes/4) tokens) for the seeded fixture.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::{Server, ServerOptions};
use trace_testkit::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TestCtx {
    _guard: MutexGuard<'static, ()>,
    tmp: TempDir,
    server: Server,
    data_dir: PathBuf,
}

fn setup() -> TestCtx {
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::from_fixture("wave5-memory", "sample-repo");
    let data_dir = tmp.db_path().parent().unwrap().join("trace-data");
    std::env::set_var("TRACE_MCP_DATA_DIR", &data_dir);
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 8);
    let mut server_options = ServerOptions::from_env();
    server_options.preset = Some("full".to_string());
    let server = Server::with_options(tmp.path(), tmp.db_path(), server_options).unwrap();
    TestCtx {
        _guard: guard,
        tmp,
        server,
        data_dir,
    }
}

fn ok(ctx: &TestCtx, name: &str, args: Value) -> Value {
    let msg = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    let response = ctx
        .server
        .handle_message(&msg)
        .unwrap_or_else(|| panic!("expected response for {name}"));
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("missing text for {name}: {response}"));
    let payload: Value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
    assert!(!is_error, "{name} returned error: {payload}");
    payload
}

fn root_string(ctx: &TestCtx) -> String {
    ctx.tmp.path().to_string_lossy().to_string()
}

fn open_decisions(ctx: &TestCtx) -> Connection {
    Connection::open(ctx.data_dir.join("decisions.db")).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn insert_decision(
    conn: &Connection,
    root: &str,
    title: &str,
    content: &str,
    ty: &str,
    symbol_id: Option<&str>,
    file_path: Option<&str>,
    source: &str,
    confidence: f64,
    valid_from: &str,
) -> i64 {
    conn.execute(
        "INSERT INTO decisions (title, content, type, project_root, service_name, symbol_id, \
         file_path, tags, valid_from, valid_until, session_id, source, confidence, git_branch, \
         review_status, created_at, hit_count, updated_at) \
         VALUES (?, ?, ?, ?, NULL, ?, ?, NULL, ?, NULL, NULL, ?, ?, NULL, NULL, ?, 0, 0)",
        params![
            title, content, ty, root, symbol_id, file_path, valid_from, source, confidence,
            valid_from,
        ],
    )
    .unwrap();
    conn.last_insert_rowid()
}

struct SeedIds {
    trigram: Vec<i64>,
    rotate: i64,
    stale: i64,
    lock_a: i64,
    lock_b: i64,
    low_conf: i64,
}

/// Seeds 8 active decisions: a 3-way near-duplicate family (same normalized
/// title and anchor, varying case/punctuation/source/confidence), one
/// plainly distinct decision, one stale (missing symbol), a contradictory
/// pair sharing type+symbol, and one low-confidence row. Rows are inserted
/// directly because the tool-level supersession path would invalidate the
/// duplicates/contradictions before they could coexist.
fn seed_quality_fixture(ctx: &TestCtx) -> SeedIds {
    // Opening the DB through a tool call creates the schema + FTS triggers.
    let _ = ok(ctx, "get_decision_stats", json!({}));
    let root = root_string(ctx);
    let conn = open_decisions(ctx);
    let t1 = insert_decision(
        &conn,
        &root,
        "Use trigram search for typo tolerance",
        "Trigram search recovers typo tolerant recall when FTS5 misses a query badly.",
        "discovery",
        None,
        Some("src/auth.ts"),
        "manual",
        1.0,
        "2026-01-05T00:00:00.000Z",
    );
    let t2 = insert_decision(
        &conn,
        &root,
        "Use trigram search for typo tolerance!",
        "Trigram search recovers typo tolerant recall when FTS5 misses queries badly.",
        "discovery",
        None,
        Some("src/auth.ts"),
        "auto",
        0.6,
        "2026-01-04T00:00:00.000Z",
    );
    let t3 = insert_decision(
        &conn,
        &root,
        "use trigram search for typo tolerance",
        "Trigram search recovers typo-tolerant recall when FTS5 misses a query badly!",
        "discovery",
        None,
        Some("src/auth.ts"),
        "mined",
        0.5,
        "2026-01-03T00:00:00.000Z",
    );
    let rotate = insert_decision(
        &conn,
        &root,
        "Rotate refresh tokens monthly",
        "Rotation bounds the lifetime of stolen refresh tokens without session state.",
        "convention",
        None,
        Some("src/auth.ts"),
        "manual",
        0.9,
        "2026-01-02T00:00:00.000Z",
    );
    let stale = insert_decision(
        &conn,
        &root,
        "Legacy auth uses server sessions",
        "The legacy auth stack stored session state on the server keyed by cookie.",
        "architecture_decision",
        Some("src/auth.ts::Nope::gone#method"),
        Some("src/legacy.ts"),
        "manual",
        0.8,
        "2026-01-01T00:00:00.000Z",
    );
    let lock_a = insert_decision(
        &conn,
        &root,
        "AuthService login locks after three failures",
        "Lock the account after three failed login attempts to slow credential stuffing.",
        "convention",
        Some("src/auth.ts::AuthService::login#method"),
        Some("src/auth.ts"),
        "manual",
        0.9,
        "2026-01-06T00:00:00.000Z",
    );
    let lock_b = insert_decision(
        &conn,
        &root,
        "AuthService login never locks accounts",
        "Never lock accounts on login failure because lockouts enable account denial attacks.",
        "convention",
        Some("src/auth.ts::AuthService::login#method"),
        Some("src/auth.ts"),
        "manual",
        0.7,
        "2026-01-07T00:00:00.000Z",
    );
    let low_conf = insert_decision(
        &conn,
        &root,
        "Maybe cache theme assets aggressively",
        "Aggressive caching of theme assets might speed first paint on slow networks.",
        "discovery",
        None,
        Some("src/theme.ts"),
        "auto",
        0.4,
        "2026-01-08T00:00:00.000Z",
    );
    SeedIds {
        trigram: vec![t1, t2, t3],
        rotate,
        stale,
        lock_a,
        lock_b,
        low_conf,
    }
}

fn payload_bytes(value: &Value) -> usize {
    serde_json::to_string(value).map(|s| s.len()).unwrap_or(0)
}

fn est_tokens(bytes: usize) -> usize {
    bytes.div_ceil(4)
}

#[test]
fn measure_memory_payload_sizes() {
    let ctx = setup();
    let _ids = seed_quality_fixture(&ctx);

    let index_only = ok(
        &ctx,
        "query_decisions",
        json!({"index_only": true, "limit": 50}),
    );
    let full = ok(&ctx, "query_decisions", json!({"limit": 50}));
    let wake_up = ok(&ctx, "get_wake_up", json!({}));
    let flat = ok(&ctx, "get_wake_up", json!({"cache_split": false}));
    let exported = ok(&ctx, "export_decisions", json!({"format": "markdown"}));

    eprintln!(
        "WAVE5-MEASURE index_only={}B/{}tok full={}B/{}tok wake_up={}B/{}tok \
         wake_up_flat={}B/{}tok export_md={}B/{}tok",
        payload_bytes(&index_only),
        est_tokens(payload_bytes(&index_only)),
        payload_bytes(&full),
        est_tokens(payload_bytes(&full)),
        payload_bytes(&wake_up),
        est_tokens(payload_bytes(&wake_up)),
        payload_bytes(&flat),
        est_tokens(payload_bytes(&flat)),
        payload_bytes(&exported),
        est_tokens(payload_bytes(&exported)),
    );

    assert!(!index_only["decisions"].as_array().unwrap().is_empty());
    assert!(!full["decisions"].as_array().unwrap().is_empty());
    assert!(wake_up["estimated_tokens"].as_i64().unwrap() > 0);
    assert!(exported["content"].as_str().unwrap().contains("## "));
}

#[test]
fn query_merges_near_duplicates_and_emits_signals() {
    let ctx = setup();
    let ids = seed_quality_fixture(&ctx);

    let index_only = ok(
        &ctx,
        "query_decisions",
        json!({"index_only": true, "limit": 50}),
    );
    let decisions = index_only["decisions"].as_array().unwrap();
    // 8 seeded rows - 2 merged near-duplicates = 6 entries.
    assert_eq!(decisions.len(), 6, "decisions: {decisions:?}");
    assert_eq!(index_only["total_results"], json!(6));

    let trigram_entries: Vec<&Value> = decisions
        .iter()
        .filter(|d| {
            d["title"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .contains("trigram search for typo")
        })
        .collect();
    assert_eq!(trigram_entries.len(), 1, "near-duplicates must merge");
    let rep = trigram_entries[0];
    // Manual, confidence-1.0 row is the representative.
    assert_eq!(rep["id"], json!(ids.trigram[0]));
    let mut dup_ids: Vec<i64> = rep["dup_ids"]
        .as_array()
        .unwrap_or_else(|| panic!("representative must carry dup_ids: {rep}"))
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    dup_ids.sort_unstable();
    let mut expected_dups = ids.trigram[1..].to_vec();
    expected_dups.sort_unstable();
    assert_eq!(dup_ids, expected_dups);
    // The distinct decisions survive untouched.
    assert!(decisions.iter().any(|d| d["id"] == json!(ids.rotate)));
    assert!(decisions.iter().any(|d| d["id"] == json!(ids.lock_a)));
    assert!(decisions.iter().any(|d| d["id"] == json!(ids.lock_b)));
    assert!(decisions.iter().any(|d| d["id"] == json!(ids.stale)));
    assert!(decisions.iter().any(|d| d["id"] == json!(ids.low_conf)));

    // Quality signals: only non-zero categories are reported.
    let signals = &index_only["signals"];
    assert_eq!(signals["duplicates_merged"], json!(2), "signals: {signals}");
    assert_eq!(signals["stale"], json!(1), "signals: {signals}");
    assert_eq!(signals["contradictions"], json!(1), "signals: {signals}");
    assert_eq!(signals["low_confidence"], json!(1), "signals: {signals}");

    let recommendations = index_only["recommendations"]
        .as_array()
        .unwrap_or_else(|| panic!("recommendations expected: {index_only}"));
    let rec_text = recommendations
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    assert!(rec_text.contains("near-duplicate"), "recs: {rec_text}");
    assert!(rec_text.contains("conflicting"), "recs: {rec_text}");
    assert!(rec_text.contains("stale"), "recs: {rec_text}");
    assert!(rec_text.contains("low-confidence"), "recs: {rec_text}");

    // Full mode merges too and keeps the full row payload for the survivor.
    let full = ok(&ctx, "query_decisions", json!({"limit": 50}));
    assert_eq!(full["total_results"], json!(6));
    let full_rep = full["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == json!(ids.trigram[0]))
        .unwrap_or_else(|| panic!("full representative missing: {full}"));
    assert_eq!(
        full_rep["dup_ids"].as_array().unwrap().len(),
        2,
        "full rep: {full_rep}"
    );
    assert!(full_rep["content"].as_str().unwrap().contains("Trigram"));
    assert_eq!(full["signals"], *signals);
}

#[test]
fn search_results_order_by_relevance_not_recency() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    // Newer but only mentions the term once.
    let sparse_recent = insert_decision(
        &conn,
        &root,
        "Notes on search plumbing",
        "Mention trigram once in passing while describing the plumbing work.",
        "discovery",
        None,
        Some("src/sparse.ts"),
        "manual",
        1.0,
        "2026-06-01T00:00:00.000Z",
    );
    // Older but saturated with the term in title and content.
    let dense_old = insert_decision(
        &conn,
        &root,
        "Trigram trigram trigram failures",
        "Trigram trigram trigram trigram trigram fallback recovered every typo query.",
        "discovery",
        None,
        Some("src/dense.ts"),
        "manual",
        1.0,
        "2025-01-01T00:00:00.000Z",
    );

    let queried = ok(
        &ctx,
        "query_decisions",
        json!({"search": "trigram", "limit": 10, "verify": false}),
    );
    let result_ids: Vec<i64> = queried["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["id"].as_i64())
        .collect();
    assert_eq!(result_ids.len(), 2, "queried: {queried}");
    assert_eq!(
        result_ids[0], dense_old,
        "most relevant (older) result must rank first: {result_ids:?}"
    );
    assert_eq!(result_ids[1], sparse_recent);
}

#[test]
fn wake_up_compact_entries_carry_date_and_provenance() {
    let ctx = setup();
    let _ids = seed_quality_fixture(&ctx);
    // A future-dated, low-confidence auto decision lands at the head of the
    // recent pool (recency order) and must carry its provenance.
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    let fresh = insert_decision(
        &conn,
        &root,
        "Prefer bounded queues for ingest",
        "Bounded queues shed load explicitly instead of growing memory without limit.",
        "tech_choice",
        None,
        Some("src/ingest.ts"),
        "auto",
        0.6,
        "2999-01-01T00:00:00.000Z",
    );

    let wake_up = ok(&ctx, "get_wake_up", json!({}));
    let conventions = wake_up["stable"]["conventions"].as_array().unwrap();
    assert!(!conventions.is_empty(), "wake_up: {wake_up}");
    for entry in conventions {
        let when = entry["when"].as_str().unwrap_or("");
        assert_eq!(when.len(), 10, "when must be date-only: {entry}");
        assert!(
            when.as_bytes()[4] == b'-' && when.as_bytes()[7] == b'-',
            "{entry}"
        );
    }

    let recent = wake_up["dynamic"]["recent_decisions"]
        .as_array()
        .unwrap()
        .clone();
    let fresh_entry = recent
        .iter()
        .find(|d| d["id"] == json!(fresh))
        .unwrap_or_else(|| panic!("fresh decision missing from recent: {recent:?}"));
    assert_eq!(
        fresh_entry["confidence"],
        json!(0.6),
        "entry: {fresh_entry}"
    );
    assert_eq!(fresh_entry["source"], json!("auto"), "entry: {fresh_entry}");
    assert_eq!(
        fresh_entry["when"].as_str().unwrap().len(),
        10,
        "entry: {fresh_entry}"
    );

    // Seeded rotate row is manual with confidence 0.9 (≥ the 0.75 review
    // threshold): both provenance keys are omitted for trusted rows.
    let rotate_entry = conventions
        .iter()
        .find(|d| d["title"] == json!("Rotate refresh tokens monthly"))
        .unwrap_or_else(|| panic!("convention missing: {conventions:?}"));
    assert!(
        rotate_entry.get("confidence").is_none(),
        "trusted rows omit confidence: {rotate_entry}"
    );
    assert!(
        rotate_entry.get("source").is_none(),
        "manual rows omit source: {rotate_entry}"
    );
}

#[test]
fn export_markdown_carries_confidence_for_low_confidence_rows() {
    let ctx = setup();
    let _ids = seed_quality_fixture(&ctx);

    let exported = ok(&ctx, "export_decisions", json!({"format": "markdown"}));
    let content = exported["content"].as_str().unwrap();
    // Low-confidence row (0.40) is annotated; Created is date-only.
    assert!(
        content.contains("**Confidence:** 0.40"),
        "confidence line missing:\n{content}"
    );
    assert!(
        content.contains("**Created:** 2026-01-08"),
        "date-only Created missing:\n{content}"
    );
    assert!(
        !content.contains("2026-01-08T00:00:00"),
        "full timestamp leaked into markdown:\n{content}"
    );
}

#[test]
fn include_invalidated_never_merges_active_with_invalidated() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    // Manual row superseded by an auto row with the same title/type/file:
    // the invalidated original must not swallow its active successor.
    let manual_id = insert_decision(
        &conn,
        &root,
        "Adopt structured logging fields",
        "Structured log lines carry request and actor identifiers on every line.",
        "tech_choice",
        None,
        Some("src/log.ts"),
        "manual",
        1.0,
        "2026-01-01T00:00:00.000Z",
    );
    let auto_id = insert_decision(
        &conn,
        &root,
        "Adopt structured logging fields",
        "Structured log lines carry request and actor identifiers on every line.",
        "tech_choice",
        None,
        Some("src/log.ts"),
        "auto",
        0.85,
        "2026-01-02T00:00:00.000Z",
    );
    conn.execute(
        "UPDATE decisions SET valid_until = '2026-01-02T00:00:00.000Z' WHERE id = ?1",
        params![manual_id],
    )
    .unwrap();

    let history = ok(
        &ctx,
        "query_decisions",
        json!({"include_invalidated": true, "index_only": true, "limit": 10}),
    );
    let decisions = history["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 2, "history: {decisions:?}");
    assert!(decisions.iter().any(|d| d["id"] == json!(manual_id)));
    assert!(decisions.iter().any(|d| d["id"] == json!(auto_id)));
    for row in decisions {
        assert!(
            row.get("dup_ids").is_none(),
            "invalidated history must stay unmerged: {row}"
        );
    }
    assert!(
        history.get("signals").is_none(),
        "no duplicate signals for unmerged history: {history}"
    );

    // Default query still shows only the active successor.
    let active = ok(
        &ctx,
        "query_decisions",
        json!({"index_only": true, "limit": 10, "verify": false}),
    );
    assert_eq!(active["total_results"], json!(1));
    assert_eq!(active["decisions"][0]["id"], json!(auto_id));
}

#[test]
fn single_char_title_tokens_do_not_collide() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    let cpp = insert_decision(
        &conn,
        &root,
        "Use C++ for systems programming",
        "Use C++ for systems programming where manual memory control keeps latency deterministic.",
        "tech_choice",
        None,
        Some("src/runtime.ts"),
        "manual",
        1.0,
        "2026-01-04T00:00:00.000Z",
    );
    let csharp = insert_decision(
        &conn,
        &root,
        "Use C# for systems programming",
        "Use C# for services programming where managed runtimes simplify delivery for teams.",
        "tech_choice",
        None,
        Some("src/runtime.ts"),
        "manual",
        1.0,
        "2026-01-03T00:00:00.000Z",
    );
    let plan_a = insert_decision(
        &conn,
        &root,
        "Plan A for rollout sequencing",
        "Plan A for rollout sequencing starts with the read path behind a feature flag.",
        "tech_choice",
        None,
        Some("src/runtime.ts"),
        "manual",
        1.0,
        "2026-01-02T00:00:00.000Z",
    );
    let plan_b = insert_decision(
        &conn,
        &root,
        "Plan B for rollout sequencing",
        "Plan B for rollout sequencing starts with the write path and a dual write bridge.",
        "tech_choice",
        None,
        Some("src/runtime.ts"),
        "manual",
        1.0,
        "2026-01-01T00:00:00.000Z",
    );

    let queried = ok(
        &ctx,
        "query_decisions",
        json!({"index_only": true, "limit": 10, "verify": false}),
    );
    let decisions = queried["decisions"].as_array().unwrap();
    assert_eq!(
        decisions.len(),
        4,
        "distinct titles must not merge: {decisions:?}"
    );
    for id in [cpp, csharp, plan_a, plan_b] {
        assert!(
            decisions.iter().any(|d| d["id"] == json!(id)),
            "id {id} missing: {decisions:?}"
        );
    }
    for row in decisions {
        assert!(row.get("dup_ids").is_none(), "no merging expected: {row}");
    }
}

#[test]
fn wake_up_recent_pool_backfills_past_duplicate_pages() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    // Newest three rows are one near-duplicate family; the next distinct
    // rows sit beyond the first pool page of 5.
    for (title, content, source, confidence, valid) in [
        (
            "Bound the workers queue depth",
            "Bound the workers queue depth so ingest sheds load instead of growing memory.",
            "manual",
            1.0,
            "2026-02-07T00:00:00.000Z",
        ),
        (
            "Bound the workers queue depth!",
            "Bound the workers queue depth so ingest sheds load instead of growing memory.",
            "auto",
            0.85,
            "2026-02-06T00:00:00.000Z",
        ),
        (
            "bound the workers queue depth",
            "Bound the workers queue depth so ingest sheds load instead of growing memory.",
            "mined",
            0.7,
            "2026-02-05T00:00:00.000Z",
        ),
        (
            "Queue worker scaling notes",
            "Queue workers scale horizontally when the broker reports sustained lag.",
            "manual",
            0.9,
            "2026-02-04T00:00:00.000Z",
        ),
        (
            "Deploy cache warmup steps",
            "Deploy cache warmup steps run before traffic shifts to the new version.",
            "manual",
            0.9,
            "2026-02-03T00:00:00.000Z",
        ),
        (
            "Audit logging retention policy",
            "Audit logging retention policy keeps security events for one year in cold storage.",
            "manual",
            0.9,
            "2026-02-02T00:00:00.000Z",
        ),
        (
            "Feature flag cleanup cadence",
            "Feature flag cleanup cadence removes stale flags every sprint review.",
            "manual",
            0.9,
            "2026-02-01T00:00:00.000Z",
        ),
    ] {
        insert_decision(
            &conn,
            &root,
            title,
            content,
            "tech_choice",
            None,
            Some("src/ingest.ts"),
            source,
            confidence,
            valid,
        );
    }

    let wake_up = ok(&ctx, "get_wake_up", json!({}));
    let recent = wake_up["dynamic"]["recent_decisions"].as_array().unwrap();
    assert_eq!(
        recent.len(),
        5,
        "recent must backfill to max_decisions distinct rows: {recent:?}"
    );
    let titles: Vec<&str> = recent.iter().filter_map(|d| d["title"].as_str()).collect();
    assert!(
        titles.contains(&"Audit logging retention policy"),
        "titles: {titles:?}"
    );
    assert!(
        titles.contains(&"Feature flag cleanup cadence"),
        "titles: {titles:?}"
    );
}

#[test]
fn wake_up_stale_convention_is_flagged_and_counted() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    insert_decision(
        &conn,
        &root,
        "Legacy session handling stays in AuthService",
        "Legacy session handling stays in AuthService until the cookie migration ships.",
        "convention",
        Some("src/auth.ts::Nope::gone#method"),
        Some("src/legacy.ts"),
        "manual",
        0.9,
        "2026-01-03T00:00:00.000Z",
    );

    let wake_up = ok(&ctx, "get_wake_up", json!({}));
    let conventions = wake_up["stable"]["conventions"].as_array().unwrap();
    assert_eq!(conventions.len(), 1, "wake_up: {wake_up}");
    assert_eq!(
        conventions[0]["stale"],
        json!(true),
        "entry: {conventions:?}"
    );
    assert_eq!(
        conventions[0]["verification"],
        json!("symbol_missing"),
        "entry: {conventions:?}"
    );
    let signals = &wake_up["dynamic"]["signals"];
    assert_eq!(signals["stale"], json!(1), "signals: {signals}");
    let recs = wake_up["dynamic"]["recommendations"]
        .as_array()
        .unwrap_or_else(|| panic!("recommendations expected: {wake_up}"));
    let rec_text = recs
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    assert!(rec_text.contains("stale"), "recs: {rec_text}");
}

#[test]
fn wake_up_memo_suppresses_invisible_duplicate_signal() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    insert_decision(
        &conn,
        &root,
        "Prefer small modules with explicit interfaces",
        "Prefer small modules with explicit interfaces so ownership stays obvious.",
        "convention",
        None,
        Some("src/mod.ts"),
        "manual",
        0.9,
        "2026-01-03T00:00:00.000Z",
    );
    insert_decision(
        &conn,
        &root,
        "Prefer small modules with explicit interfaces!",
        "Prefer small modules with explicit interfaces so ownership stays obvious.",
        "convention",
        None,
        Some("src/mod.ts"),
        "auto",
        0.85,
        "2026-01-02T00:00:00.000Z",
    );
    conn.execute(
        "INSERT INTO project_memos (project_root, service_name, memo_md, version, model, \
         created_at, updated_at, last_decision_id, decisions_at_generation, \
         clusters_at_generation, estimated_tokens) \
         VALUES (?, NULL, '# Memo\nProject synthesis.', 1, 'test-model', \
         '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', 3, 3, 0, 30)",
        params![root],
    )
    .unwrap();

    let wake_up = ok(&ctx, "get_wake_up", json!({}));
    assert!(
        wake_up["stable"]["memo"]["memo_md"].is_string(),
        "memo expected: {wake_up}"
    );
    // The convention duplicate pair is rendered nowhere (memo replaces
    // conventions), so no duplicate signal may be reported for it.
    let dynamic = &wake_up["dynamic"];
    assert!(
        dynamic.get("signals").is_none(),
        "invisible merges must not be signalled: {dynamic}"
    );
    let rendered = serde_json::to_string(&wake_up).unwrap();
    assert!(
        !rendered.contains("merged []"),
        "empty-id recommendation leaked: {rendered}"
    );
}

#[test]
fn file_level_same_type_rows_do_not_emit_contradictions() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    // Two unrelated conventions anchored only by the same file: shared
    // file-level anchors are not conflicts.
    insert_decision(
        &conn,
        &root,
        "Log auth failures at warn level",
        "Auth failures are logged at warn level so alerting pages on spikes.",
        "convention",
        None,
        Some("src/auth.ts"),
        "manual",
        0.9,
        "2026-01-03T00:00:00.000Z",
    );
    insert_decision(
        &conn,
        &root,
        "Retry auth calls with capped backoff",
        "Auth calls retry with capped exponential backoff and jitter.",
        "convention",
        None,
        Some("src/auth.ts"),
        "manual",
        0.95,
        "2026-01-04T00:00:00.000Z",
    );

    let queried = ok(&ctx, "query_decisions", json!({"limit": 50}));
    let decisions = queried["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 2, "queried: {queried}");
    let signals = &queried["signals"];
    assert!(
        signals.get("contradictions").is_none(),
        "file-level same-type rows must not signal contradictions: {queried}"
    );
    let rendered = queried.to_string().to_lowercase();
    assert!(
        !rendered.contains("conflicting"),
        "conflict recommendation leaked: {queried}"
    );
}

#[test]
fn query_limit_backfills_distinct_rows_past_duplicate_pages() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    // Newest rows are a 3-way near-duplicate family; all share the first
    // SQL page with only two distinct rows.
    let dup_ids = [
        insert_decision(
            &conn,
            &root,
            "Use trigram search for typo tolerance",
            "Trigram search recovers typo tolerant recall when FTS5 misses a query badly.",
            "discovery",
            None,
            Some("src/search.ts"),
            "manual",
            1.0,
            "2026-03-03T00:00:00.000Z",
        ),
        insert_decision(
            &conn,
            &root,
            "Use trigram search for typo tolerance!",
            "Trigram search recovers typo tolerant recall when FTS5 misses queries badly.",
            "discovery",
            None,
            Some("src/search.ts"),
            "manual",
            0.8,
            "2026-03-02T00:00:00.000Z",
        ),
        insert_decision(
            &conn,
            &root,
            "use trigram search for typo tolerance",
            "Trigram search recovers typo-tolerant recall when FTS5 misses a query badly!",
            "discovery",
            None,
            Some("src/search.ts"),
            "manual",
            0.7,
            "2026-03-01T00:00:00.000Z",
        ),
    ];
    let distinct_specs = [
        (
            "Cap retry budget at three attempts",
            "Retries stop after three attempts so failures surface early.",
        ),
        (
            "Cache theme tokens in memory",
            "Theme tokens are cached in memory to avoid repeat parsing.",
        ),
        (
            "Stream large exports to disk",
            "Large exports stream to a temp file instead of buffering.",
        ),
        (
            "Document queue backpressure",
            "Queue backpressure is documented for ingest operators.",
        ),
        (
            "Separate read and write pools",
            "Read and write traffic use separate connection pools.",
        ),
    ];
    for (idx, (title, content)) in distinct_specs.iter().enumerate() {
        insert_decision(
            &conn,
            &root,
            title,
            content,
            "discovery",
            None,
            Some(&format!("src/mod{idx}.ts")),
            "manual",
            0.9,
            &format!("2026-02-0{}T00:00:00.000Z", idx + 1),
        );
    }

    let limited = ok(&ctx, "query_decisions", json!({"limit": 5}));
    let decisions = limited["decisions"].as_array().unwrap();
    assert_eq!(
        decisions.len(),
        5,
        "paging must backfill past merged duplicates: {limited}"
    );
    let unique_ids: HashSet<i64> = decisions.iter().filter_map(|d| d["id"].as_i64()).collect();
    assert_eq!(unique_ids.len(), 5, "decisions: {decisions:?}");
    let rep = decisions
        .iter()
        .find(|d| d["id"] == json!(dup_ids[0]))
        .unwrap_or_else(|| panic!("duplicate representative missing: {decisions:?}"));
    assert_eq!(
        rep["dup_ids"]
            .as_array()
            .unwrap_or_else(|| panic!("rep has no dup_ids: {limited}"))
            .len(),
        2
    );
    assert_eq!(limited["signals"]["duplicates_merged"], json!(2));
    assert_eq!(limited["total_results"], json!(5));

    let all = ok(&ctx, "query_decisions", json!({"limit": 10}));
    assert_eq!(
        all["decisions"].as_array().unwrap().len(),
        6,
        "exhausted store returns all distinct representatives: {all}"
    );
    assert_eq!(all["total_results"], json!(6));
    assert_eq!(all["signals"]["duplicates_merged"], json!(2));
}

#[test]
fn wake_up_conventions_backfill_past_duplicate_page() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    // Three duplicate conventions (newest) + five distinct conventions:
    // the first five-row page holds only three representatives.
    insert_decision(
        &conn,
        &root,
        "Prefer explicit config objects",
        "Prefer explicit config objects over ambient globals for testability.",
        "convention",
        None,
        Some("src/config.ts"),
        "manual",
        0.95,
        "2026-03-04T00:00:00.000Z",
    );
    insert_decision(
        &conn,
        &root,
        "Prefer explicit config objects!",
        "Prefer explicit config objects over ambient globals for testability.",
        "convention",
        None,
        Some("src/config.ts"),
        "manual",
        0.85,
        "2026-03-03T00:00:00.000Z",
    );
    insert_decision(
        &conn,
        &root,
        "prefer explicit config objects",
        "Prefer explicit config objects over ambient globals for testability!",
        "convention",
        None,
        Some("src/config.ts"),
        "manual",
        0.75,
        "2026-03-02T00:00:00.000Z",
    );
    let distinct = [
        (
            "Name handlers as verbs",
            "Handler functions are named as verbs describing the action.",
        ),
        (
            "Keep migrations forward-only",
            "Migrations stay forward-only; rollback uses a new migration.",
        ),
        (
            "Bound worker concurrency",
            "Worker pools bound concurrency to the CPU count.",
        ),
        (
            "Trim logs before shipping",
            "Logs are trimmed and redacted before shipping to the collector.",
        ),
        (
            "Fail fast on startup drift",
            "Startup fails fast when the schema version drifts from expected.",
        ),
    ];
    for (idx, (title, content)) in distinct.iter().enumerate() {
        insert_decision(
            &conn,
            &root,
            title,
            content,
            "convention",
            None,
            Some(&format!("src/guide{idx}.ts")),
            "manual",
            0.9,
            &format!("2026-02-0{}T00:00:00.000Z", idx + 1),
        );
    }

    let wake_up = ok(&ctx, "get_wake_up", json!({}));
    let conventions = wake_up["stable"]["conventions"].as_array().unwrap();
    assert!(
        (4..=5).contains(&conventions.len()),
        "wake-up conventions must backfill past merged duplicates (got {}): {wake_up}",
        conventions.len()
    );
    let rep = conventions
        .iter()
        .find(|c| c["dup_ids"].as_array().is_some())
        .unwrap_or_else(|| panic!("duplicate representative missing: {conventions:?}"));
    assert_eq!(rep["dup_ids"].as_array().unwrap().len(), 2);
    assert_eq!(
        wake_up["dynamic"]["signals"]["duplicates_merged"],
        json!(2),
        "wake_up: {wake_up}"
    );
}

fn set_recent(conn: &Connection, ids: &[i64], modifiers: &[String]) {
    assert_eq!(ids.len(), modifiers.len());
    for (id, modifier) in ids.iter().zip(modifiers) {
        conn.execute(
            "UPDATE decisions SET \
             valid_from = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?), \
             created_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?) \
             WHERE id = ?",
            params![modifier, modifier, id],
        )
        .unwrap();
    }
}

#[test]
fn wake_up_in_progress_backfills_past_duplicate_page() {
    let ctx = setup();
    let _ = ok(&ctx, "get_decision_stats", json!({}));
    let root = root_string(&ctx);
    let conn = open_decisions(&ctx);
    // Seven duplicate discovery rows fill most of the ten-row in-progress
    // page; five distinct rows must still survive the merged take(5).
    let mut dup_ids = Vec::new();
    for _ in 0..7 {
        dup_ids.push(insert_decision(
            &conn,
            &root,
            "Recent discovery duplicate",
            "Recent discovery duplicate content kept identical across copies.",
            "discovery",
            None,
            Some("src/recent.ts"),
            "manual",
            0.9,
            "2026-01-01T00:00:00.000Z",
        ));
    }
    let dup_modifiers: Vec<String> = (0..7).map(|i| format!("-{} seconds", i * 10)).collect();
    set_recent(&conn, &dup_ids, &dup_modifiers);
    let mut distinct_ids = Vec::new();
    for idx in 0..5 {
        distinct_ids.push(insert_decision(
            &conn,
            &root,
            &format!("Recent distinct discovery {}", idx),
            &format!("Recent distinct discovery content number {idx} for paging."),
            "discovery",
            None,
            Some(&format!("src/recent-{idx}.ts")),
            "manual",
            0.9,
            "2026-01-01T00:00:00.000Z",
        ));
    }
    let distinct_modifiers: Vec<String> = (0..5).map(|i| format!("-{} minutes", i + 5)).collect();
    set_recent(&conn, &distinct_ids, &distinct_modifiers);

    let wake_up = ok(&ctx, "get_wake_up", json!({}));
    let in_progress = wake_up["dynamic"]["in_progress"].as_array().unwrap();
    assert_eq!(
        in_progress.len(),
        5,
        "in-progress pool must backfill past merged duplicates: {wake_up}"
    );
    let rep = in_progress
        .iter()
        .find(|d| d["id"] == json!(dup_ids[0]))
        .unwrap_or_else(|| panic!("duplicate representative missing: {in_progress:?}"));
    assert_eq!(rep["dup_ids"].as_array().unwrap().len(), 6, "rep: {rep}");
}
