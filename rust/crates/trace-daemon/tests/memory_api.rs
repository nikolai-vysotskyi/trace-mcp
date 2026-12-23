// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! HTTP integration tests for the Memory Explorer REST routes
//! (`src/api/memory-routes.ts` + `memory-routes-handlers.ts`).

mod common;

use std::fs;
use std::path::Path;

use serde_json::{json, Value};

use common::*;

/// Start a daemon whose `data_dir` and `home_dir` are both isolated under the
/// test's temp base (`<base>/data`, `<base>/home`). `init_db` writes an empty
/// `decisions.db` so write routes can open it.
fn start_memory_daemon(init_db: bool) -> RunningDaemon {
    RunningDaemon::start_with(
        |cfg| {
            let base = cfg
                .data_dir
                .parent()
                .expect("data dir parent")
                .to_path_buf();
            let home = base.join("home");
            fs::create_dir_all(&home).expect("create temp home");
            cfg.home_dir = home;
        },
        move |data_dir, _root, _base| {
            fs::create_dir_all(data_dir).expect("create data dir");
            if init_db {
                fs::write(data_dir.join("decisions.db"), b"").expect("touch decisions.db");
            }
        },
    )
}

fn create_decision(d: &RunningDaemon, body: Value) -> u64 {
    let response = d.request_json("POST", "/api/projects/decisions", &body);
    assert_eq!(response.status, 201, "create decision: {}", response.text());
    response.json()["id"]
        .as_u64()
        .unwrap_or_else(|| panic!("missing id in {}", response.text()))
}

/// Same lossy encoding as `encodeDirName` in `src/analytics/log-parser.ts`.
fn encode_dir_name(project_path: &str) -> String {
    let mut out = String::with_capacity(project_path.len());
    let mut in_sep = false;
    for ch in project_path.chars() {
        if matches!(ch, '/' | '\\' | ':') {
            if !in_sep {
                out.push('-');
                in_sep = true;
            }
        } else {
            out.push(ch);
            in_sep = false;
        }
    }
    out
}

fn write_lines(path: &Path, lines: &[Value]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create session dir");
    }
    let mut text = lines
        .iter()
        .map(|line| serde_json::to_string(line).expect("serialize line"))
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    fs::write(path, text).expect("write jsonl");
}

fn append_line(path: &Path, line: &Value) {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open session for append");
    writeln!(file, "{}", serde_json::to_string(line).unwrap()).expect("append session line");
}

fn insert_mined_session(db_path: &Path, session_path: &str, mined_at: &str, decisions_found: i64) {
    let conn = rusqlite::Connection::open(db_path).expect("open decisions.db");
    conn.execute(
        "INSERT OR REPLACE INTO mined_sessions \
         (session_path, mined_at, decisions_found, cursor_offset, last_size, last_modified_ms) \
         VALUES (?1, ?2, ?3, 0, 0, 0)",
        rusqlite::params![session_path, mined_at, decisions_found],
    )
    .expect("insert mined_sessions row");
}

// ── Missing DB / validation / error envelopes ────────────────────────────

#[test]
fn memory_routes_missing_db_and_validation() {
    let d = start_memory_daemon(false);
    let root = d.root_str();

    // Missing ?project=
    for path in [
        "/api/projects/decisions",
        "/api/projects/decisions/timeline",
        "/api/projects/decisions/stats",
        "/api/projects/corpora",
        "/api/projects/sessions",
        "/api/projects/memory/status",
    ] {
        let response = d.request("GET", path, &[], None);
        assert_eq!(response.status, 400, "GET {path}: {}", response.text());
        assert_eq!(
            response.json(),
            json!({ "error": "Missing ?project= query param" })
        );
    }

    // Missing DB reads as empty, never an error.
    let list = d
        .request(
            "GET",
            &project_query("/api/projects/decisions", &root),
            &[],
            None,
        )
        .json();
    assert_eq!(
        list,
        json!({ "decisions": [], "total": 0, "limit": 50, "offset": 0 })
    );
    let timeline = d
        .request(
            "GET",
            &project_query("/api/projects/decisions/timeline", &root),
            &[],
            None,
        )
        .json();
    assert_eq!(timeline, json!({ "entries": [] }));
    let stats = d
        .request(
            "GET",
            &project_query("/api/projects/decisions/stats", &root),
            &[],
            None,
        )
        .json();
    assert_eq!(
        stats,
        json!({
            "total": 0,
            "active": 0,
            "by_type": {},
            "by_source": {},
            "pending_reviews": 0,
        })
    );
    let sessions = d
        .request(
            "GET",
            &project_query("/api/projects/sessions", &root),
            &[],
            None,
        )
        .json();
    assert_eq!(sessions, json!({ "sessions": [] }));
    let corpora = d
        .request(
            "GET",
            &project_query("/api/projects/corpora", &root),
            &[],
            None,
        )
        .json();
    assert_eq!(corpora, json!({ "corpora": [] }));
    let status = d.request(
        "GET",
        &project_query("/api/projects/memory/status", &root),
        &[],
        None,
    );
    assert_eq!(status.status, 200);
    assert_eq!(status.json(), json!({ "backgroundEnabled": false }));

    // POST create validation order: required fields → type → db existence.
    let missing = d.request_json(
        "POST",
        "/api/projects/decisions",
        &json!({ "project_root": root }),
    );
    assert_eq!(missing.status, 400);
    assert_eq!(
        missing.json(),
        json!({ "error": "project_root, title, and content are required" })
    );
    let bad_type = d.request_json(
        "POST",
        "/api/projects/decisions",
        &json!({
            "project_root": root,
            "title": "Some decision",
            "content": "Some decision content",
            "type": "bogus",
        }),
    );
    assert_eq!(bad_type.status, 400);
    assert_eq!(bad_type.json(), json!({ "error": "Invalid type: bogus" }));
    let uninit = d.request_json(
        "POST",
        "/api/projects/decisions",
        &json!({
            "project_root": root,
            "title": "Some decision",
            "content": "Some decision content",
        }),
    );
    assert_eq!(uninit.status, 503);
    assert_eq!(
        uninit.json(),
        json!({ "error": "decisions.db not initialised — run trace-mcp serve first" })
    );

    // PATCH: body/type validation happens before the db check.
    let bad_json = d.request(
        "PATCH",
        "/api/projects/decisions/1",
        &[("Content-Type", "application/json")],
        Some(b"null"),
    );
    assert_eq!(bad_json.status, 400);
    assert_eq!(bad_json.json(), json!({ "error": "Invalid JSON body" }));
    let patch_bad_type = d.request_json(
        "PATCH",
        "/api/projects/decisions/1",
        &json!({ "type": "bogus" }),
    );
    assert_eq!(patch_bad_type.status, 400);
    assert_eq!(
        patch_bad_type.json(),
        json!({ "error": "Invalid type: bogus" })
    );
    let patch_no_db = d.request_json(
        "PATCH",
        "/api/projects/decisions/1",
        &json!({ "title": "Updated" }),
    );
    assert_eq!(patch_no_db.status, 404);
    assert_eq!(
        patch_no_db.json(),
        json!({ "error": "decisions.db not found" })
    );

    // Invalidate / review.
    let invalidate_no_db =
        d.request_json("POST", "/api/projects/decisions/1/invalidate", &json!({}));
    assert_eq!(invalidate_no_db.status, 404);
    assert_eq!(
        invalidate_no_db.json(),
        json!({ "error": "decisions.db not found" })
    );
    let review_bad = d.request_json(
        "POST",
        "/api/projects/decisions/1/review",
        &json!({ "status": "maybe" }),
    );
    assert_eq!(review_bad.status, 400);
    assert_eq!(
        review_bad.json(),
        json!({ "error": "status must be one of: \"pending\", \"approved\", \"rejected\"" })
    );
    let review_no_db = d.request_json(
        "POST",
        "/api/projects/decisions/1/review",
        &json!({ "status": "approved" }),
    );
    assert_eq!(review_no_db.status, 404);
    assert_eq!(
        review_no_db.json(),
        json!({ "error": "decisions.db not found" })
    );

    // Corpora query validation.
    let query_missing = d.request_json(
        "POST",
        "/api/projects/corpora/demo/query",
        &json!({ "project_root": root }),
    );
    assert_eq!(query_missing.status, 400);
    assert_eq!(
        query_missing.json(),
        json!({ "error": "project_root and query are required" })
    );
    let query_bad_name = d.request_json(
        "POST",
        "/api/projects/corpora/-bad/query",
        &json!({ "project_root": root, "query": "cache" }),
    );
    assert_eq!(query_bad_name.status, 400);
    assert_eq!(
        query_bad_name.json()["error"],
        json!("Invalid corpus name \"-bad\": must match /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/")
    );
    let query_missing_corpus = d.request_json(
        "POST",
        "/api/projects/corpora/nope/query",
        &json!({ "project_root": root, "query": "cache" }),
    );
    assert_eq!(query_missing_corpus.status, 404);
    assert_eq!(
        query_missing_corpus.json(),
        json!({ "error": "Corpus \"nope\" not found" })
    );

    // Corpora delete validation.
    let delete_missing_param = d.request(
        "DELETE",
        &format!("/api/projects/corpora/nope?project={}", urlencode(&root)),
        &[],
        None,
    );
    assert_eq!(delete_missing_param.status, 400);
    assert_eq!(
        delete_missing_param.json(),
        json!({ "error": "Missing ?project_root= query param" })
    );
    let delete_bad_name = d.request(
        "DELETE",
        &format!(
            "/api/projects/corpora/a.b?project_root={}",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(delete_bad_name.status, 400);
    assert_eq!(
        delete_bad_name.json()["error"],
        json!("Invalid corpus name \"a.b\": must match /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/")
    );
    let delete_missing = d.request(
        "DELETE",
        &format!(
            "/api/projects/corpora/nope?project_root={}",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(delete_missing.status, 404);
    assert_eq!(
        delete_missing.json(),
        json!({ "error": "Corpus \"nope\" not found" })
    );

    // Mine without project_root.
    let mine_missing = d.request_json("POST", "/api/projects/memory/mine", &json!({}));
    assert_eq!(mine_missing.status, 400);
    assert_eq!(
        mine_missing.json(),
        json!({ "error": "Missing project_root in request body" })
    );
    let mine_bad_body = d.request(
        "POST",
        "/api/projects/memory/mine",
        &[("Content-Type", "application/json")],
        Some(b"not json"),
    );
    assert_eq!(mine_bad_body.status, 400);
    assert_eq!(
        mine_bad_body.json(),
        json!({ "error": "Missing project_root in request body" })
    );

    // Unmatched memory paths stay 404.
    let unknown = d.request("GET", "/api/projects/decisions/1", &[], None);
    assert_eq!(unknown.status, 404);
    let unknown_verb = d.request("POST", "/api/projects/decisions/1/frobnicate", &[], None);
    assert_eq!(unknown_verb.status, 404);
}

// ── Decisions: CRUD, filters, review, invalidation, stats, timeline ───────

#[test]
fn decisions_crud_query_review_invalidate_and_stats() {
    let d = start_memory_daemon(true);
    let root = d.root_str();
    let second = d.second_str();

    let a = create_decision(
        &d,
        json!({
            "project_root": root,
            "title": "Use SQLite for the local cache",
            "content": "Use SQLite for the local cache because it stays embedded in the process.",
            "type": "architecture_decision",
            "tags": "database, cache",
            "symbol_id": "CacheStore",
            "file_path": "src/cache.rs",
            "git_branch": "feature",
        }),
    );
    let b = create_decision(
        &d,
        json!({
            "project_root": root,
            "title": "Prefer explicit error handling",
            "content": "Prefer explicit error handling in all new modules and tests.",
            "type": "preference",
            "tags": ["style"],
            "symbol_id": "ErrorPolicy",
            "file_path": "src/errors.rs",
            "source": "auto",
            "git_branch": null,
        }),
    );
    let c = create_decision(
        &d,
        json!({
            "project_root": root,
            "title": "Fix the cache race condition",
            "content": "The cache race condition was caused by unsynchronized writes.",
            "type": "bug_root_cause",
            "tags": "bug",
            "git_branch": "main",
        }),
    );
    let d_id = create_decision(
        &d,
        json!({
            "project_root": root,
            "title": "Temporary feature flag",
            "content": "Temporary feature flag for rollout testing only.",
            "type": "tech_choice",
            "tags": "rollout",
            "git_branch": null,
        }),
    );
    // A decision in another project must never leak into root queries.
    let _other = create_decision(
        &d,
        json!({
            "project_root": second,
            "title": "Second project decision",
            "content": "Second project decision content for isolation checks.",
            "type": "preference",
        }),
    );

    let list_url = |query: &str| {
        format!(
            "/api/projects/decisions?project={}&{query}",
            urlencode(&root)
        )
    };

    // Unfiltered list (default review filter keeps NULL rows).
    let all = d.request("GET", &list_url(""), &[], None).json();
    assert_eq!(all["total"], 4, "{all}");
    assert_eq!(all["limit"], 50);
    assert_eq!(all["offset"], 0);
    assert_eq!(all["decisions"].as_array().unwrap().len(), 4);
    assert!(all["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["project_root"] == root));

    // Branch filters: NULL git_branch is always included.
    let ids = |response: &Value| -> Vec<u64> {
        let mut out: Vec<u64> = response["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_u64().unwrap())
            .collect();
        out.sort_unstable();
        out
    };
    let branch_feature = d
        .request("GET", &list_url("branch=feature"), &[], None)
        .json();
    let mut expected = vec![a, b, d_id];
    expected.sort_unstable();
    assert_eq!(ids(&branch_feature), expected);
    let branch_main = d.request("GET", &list_url("branch=main"), &[], None).json();
    assert_eq!(ids(&branch_main), vec![b, c, d_id]);
    assert_eq!(
        ids(&d.request("GET", &list_url("branch=all"), &[], None).json()).len(),
        4
    );
    // Fixture repo is not a git repo → current resolves to null → no filter.
    assert_eq!(
        ids(&d
            .request("GET", &list_url("branch=current"), &[], None)
            .json())
        .len(),
        4
    );

    // Field filters.
    assert_eq!(
        ids(&d
            .request("GET", &list_url("type=preference"), &[], None)
            .json()),
        vec![b]
    );
    assert_eq!(
        ids(&d
            .request("GET", &list_url("type=tech_choice"), &[], None)
            .json()),
        vec![d_id]
    );
    assert_eq!(
        ids(&d
            .request("GET", &list_url("symbol_id=CacheStore"), &[], None)
            .json()),
        vec![a]
    );
    assert_eq!(
        ids(&d
            .request("GET", &list_url("file_path=src%2Ferrors.rs"), &[], None)
            .json()),
        vec![b]
    );
    assert_eq!(
        d.request("GET", &list_url("symbol_id=CacheStore"), &[], None)
            .json()["total"],
        1
    );
    // FTS query (escaped plain text).
    let fts = d.request("GET", &list_url("q=explicit"), &[], None).json();
    assert_eq!(fts["total"], 1, "{fts}");
    assert_eq!(ids(&fts), vec![b]);
    let fts_hyphen = d.request("GET", &list_url("q=trace-mcp"), &[], None);
    assert_eq!(fts_hyphen.status, 200, "{}", fts_hyphen.text());
    assert_eq!(fts_hyphen.json()["total"], 0);

    // Pagination / clamping.
    let page = d
        .request("GET", &list_url("limit=1&offset=1"), &[], None)
        .json();
    assert_eq!(page["total"], 4);
    assert_eq!(page["limit"], 1);
    assert_eq!(page["offset"], 1);
    assert_eq!(page["decisions"].as_array().unwrap().len(), 1);
    let clamped = d
        .request("GET", &list_url("limit=999&offset=-3"), &[], None)
        .json();
    assert_eq!(clamped["limit"], 200);
    assert_eq!(clamped["offset"], 0);

    // Review status default / pending / rejected / approved transitions.
    let review_url = |id: u64| format!("/api/projects/decisions/{id}/review");
    let bad_review = d.request_json("POST", &review_url(c), &json!({ "status": "bogus" }));
    assert_eq!(bad_review.status, 400);
    assert_eq!(
        bad_review.json(),
        json!({ "error": "status must be one of: \"pending\", \"approved\", \"rejected\"" })
    );
    let pending = d.request_json("POST", &review_url(c), &json!({ "status": "pending" }));
    assert_eq!(pending.status, 200);
    assert_eq!(
        pending.json(),
        json!({ "ok": true, "id": c, "review_status": "pending" })
    );
    assert_eq!(
        d.request("GET", &list_url(""), &[], None).json()["total"],
        3
    );
    assert_eq!(
        d.request("GET", &list_url("include_pending=1"), &[], None)
            .json()["total"],
        4
    );
    assert_eq!(
        d.request("GET", &list_url("review_status=pending"), &[], None)
            .json()["total"],
        1
    );
    let stats_pending = d
        .request(
            "GET",
            &project_query("/api/projects/decisions/stats", &root),
            &[],
            None,
        )
        .json();
    assert_eq!(stats_pending["total"], 4);
    assert_eq!(stats_pending["active"], 4);
    assert_eq!(stats_pending["pending_reviews"], 1);
    assert_eq!(stats_pending["by_type"]["architecture_decision"], 1);
    assert_eq!(stats_pending["by_type"]["preference"], 1);
    assert_eq!(stats_pending["by_type"]["bug_root_cause"], 1);
    assert_eq!(stats_pending["by_type"]["tech_choice"], 1);
    assert_eq!(stats_pending["by_source"]["manual"], 3);
    assert_eq!(stats_pending["by_source"]["auto"], 1);

    let rejected = d.request_json("POST", &review_url(c), &json!({ "status": "rejected" }));
    assert_eq!(rejected.status, 200);
    assert_eq!(
        rejected.json(),
        json!({ "ok": true, "id": c, "review_status": "rejected" })
    );
    assert_eq!(
        d.request("GET", &list_url("review_status=rejected"), &[], None)
            .json()["total"],
        1
    );
    assert_eq!(
        d.request("GET", &list_url("review_status=approved"), &[], None)
            .json()["total"],
        0
    );
    let approved = d.request_json("POST", &review_url(c), &json!({ "status": "approved" }));
    assert_eq!(approved.status, 200);
    assert_eq!(
        approved.json(),
        json!({ "ok": true, "id": c, "review_status": "approved" })
    );
    assert_eq!(
        d.request("GET", &list_url(""), &[], None).json()["total"],
        4
    );
    let missing_review =
        d.request_json("POST", &review_url(99999), &json!({ "status": "approved" }));
    assert_eq!(missing_review.status, 404);
    assert_eq!(
        missing_review.json(),
        json!({ "error": "Decision 99999 not found" })
    );

    // PATCH update: tags string is split and JSON-encoded; confidence kept.
    let patch = d.request_json(
        "PATCH",
        &format!("/api/projects/decisions/{b}"),
        &json!({
            "title": "Updated explicit error handling",
            "tags": "alpha, beta",
            "confidence": 0.6,
        }),
    );
    assert_eq!(patch.status, 200, "{}", patch.text());
    assert_eq!(patch.json(), json!({ "ok": true }));
    let patched = d.request("GET", &list_url("q=alpha"), &[], None).json();
    assert_eq!(patched["total"], 1, "{patched}");
    assert_eq!(patched["decisions"][0]["id"], b);
    assert_eq!(
        patched["decisions"][0]["title"],
        "Updated explicit error handling"
    );
    assert_eq!(patched["decisions"][0]["tags"], "[\"alpha\",\"beta\"]");
    assert_eq!(patched["decisions"][0]["confidence"], 0.6);

    let patch_bad_type = d.request_json(
        "PATCH",
        &format!("/api/projects/decisions/{b}"),
        &json!({ "type": "bogus" }),
    );
    assert_eq!(patch_bad_type.status, 400);
    assert_eq!(
        patch_bad_type.json(),
        json!({ "error": "Invalid type: bogus" })
    );
    let patch_missing = d.request_json(
        "PATCH",
        "/api/projects/decisions/99999",
        &json!({ "title": "Nope" }),
    );
    assert_eq!(patch_missing.status, 404);
    assert_eq!(
        patch_missing.json(),
        json!({ "error": "Decision 99999 not found" })
    );
    let patch_empty = d.request_json("PATCH", &format!("/api/projects/decisions/{b}"), &json!({}));
    assert_eq!(patch_empty.status, 200);
    assert_eq!(patch_empty.json(), json!({ "ok": true }));
    let patch_false = d.request(
        "PATCH",
        &format!("/api/projects/decisions/{b}"),
        &[("Content-Type", "application/json")],
        Some(b"false"),
    );
    assert_eq!(patch_false.status, 400);
    assert_eq!(patch_false.json(), json!({ "error": "Invalid JSON body" }));

    // Invalidate with an explicit epoch-ms timestamp.
    let invalidated = d.request_json(
        "POST",
        &format!("/api/projects/decisions/{d_id}/invalidate"),
        &json!({ "valid_until": 1_700_000_000_000i64 }),
    );
    assert_eq!(invalidated.status, 200);
    assert_eq!(invalidated.json(), json!({ "ok": true }));
    let again = d.request_json(
        "POST",
        &format!("/api/projects/decisions/{d_id}/invalidate"),
        &json!({ "valid_until": 1_700_000_000_000i64 }),
    );
    assert_eq!(again.status, 404);
    assert_eq!(
        again.json(),
        json!({ "error": format!("Decision {d_id} not found or already invalidated") })
    );
    let rows = d.request("GET", &list_url("branch=all"), &[], None).json();
    let row_d = rows["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == d_id)
        .expect("invalidated row still listed");
    assert_eq!(row_d["valid_until"], "2023-11-14T22:13:20.000Z");
    let stats_after = d
        .request(
            "GET",
            &project_query("/api/projects/decisions/stats", &root),
            &[],
            None,
        )
        .json();
    assert_eq!(stats_after["total"], 4);
    assert_eq!(stats_after["active"], 3);
    assert_eq!(stats_after["pending_reviews"], 0);

    // Invalidate without a body uses "now".
    let invalidated_now = d.request(
        "POST",
        &format!("/api/projects/decisions/{a}/invalidate"),
        &[],
        None,
    );
    assert_eq!(invalidated_now.status, 200, "{}", invalidated_now.text());
    assert_eq!(invalidated_now.json(), json!({ "ok": true }));
    let rows = d.request("GET", &list_url("branch=all"), &[], None).json();
    let row_a = rows["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == a)
        .unwrap();
    assert!(row_a["valid_until"]
        .as_str()
        .is_some_and(|s| s.ends_with('Z')));
    let missing_invalidate = d.request(
        "POST",
        "/api/projects/decisions/99999/invalidate",
        &[],
        None,
    );
    assert_eq!(missing_invalidate.status, 404);
    assert_eq!(
        missing_invalidate.json(),
        json!({ "error": "Decision 99999 not found or already invalidated" })
    );

    // Timeline: filtered by symbol_id, active flags, ascending valid_from.
    let timeline = d
        .request(
            "GET",
            &format!(
                "/api/projects/decisions/timeline?project={}&symbol_id=CacheStore",
                urlencode(&root)
            ),
            &[],
            None,
        )
        .json();
    let entries = timeline["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{timeline}");
    assert_eq!(entries[0]["id"], a);
    assert_eq!(entries[0]["title"], "Use SQLite for the local cache");
    assert_eq!(entries[0]["type"], "architecture_decision");
    assert_eq!(entries[0]["is_active"], 0);
    assert_eq!(entries[0]["valid_until"], row_a["valid_until"]);

    let all_timeline = d
        .request(
            "GET",
            &project_query("/api/projects/decisions/timeline", &root),
            &[],
            None,
        )
        .json();
    let all_entries = all_timeline["entries"].as_array().unwrap();
    assert_eq!(all_entries.len(), 4);
    let entry_d = all_entries.iter().find(|e| e["id"] == d_id).unwrap();
    assert_eq!(entry_d["is_active"], 0);
    assert_eq!(entry_d["valid_until"], "2023-11-14T22:13:20.000Z");
    let entry_c = all_entries.iter().find(|e| e["id"] == c).unwrap();
    assert_eq!(entry_c["is_active"], 1);
    assert_eq!(entry_c["valid_until"], Value::Null);
    let valid_from: Vec<&str> = all_entries
        .iter()
        .map(|e| e["valid_from"].as_str().unwrap())
        .collect();
    let mut sorted = valid_from.clone();
    sorted.sort_unstable();
    assert_eq!(valid_from, sorted);
}

// ── Corpora: list, query, delete ─────────────────────────────────────────

#[test]
fn corpora_list_query_and_delete() {
    let demo_pack = "Demo intro line.\n\n## Cache\nUses SQLite for the local cache because it is embedded and avoids a server.\n\n## Storage\nWrites go through the CacheStore abstraction at the repository boundary.";
    let other_pack = "Other corpus body.";
    let demo_manifest = |root: &str| {
        json!({
            "name": "demo",
            "projectRoot": root,
            "scope": "module",
            "modulePath": "src/cache",
            "featureQuery": "cache",
            "tokenBudget": 1000,
            "symbolCount": 2,
            "fileCount": 1,
            "estimatedTokens": 500,
            "packStrategy": "module",
            "createdAt": "2026-01-01T00:00:00.000Z",
            "updatedAt": "2026-01-02T00:00:00.000Z",
            "description": "Demo corpus",
        })
    };

    let d = RunningDaemon::start_with(
        |cfg| {
            let base = cfg.data_dir.parent().expect("base").to_path_buf();
            cfg.home_dir = base.join("home");
        },
        |data_dir, root, base| {
            let corpora = data_dir.join("corpora");
            fs::create_dir_all(&corpora).expect("create corpora dir");
            let root_str = root.to_string_lossy();
            let second_str = base.join("second").to_string_lossy().into_owned();
            fs::write(
                corpora.join("demo.json"),
                serde_json::to_string_pretty(&demo_manifest(&root_str)).unwrap(),
            )
            .unwrap();
            fs::write(corpora.join("demo.pack.md"), demo_pack).unwrap();
            fs::write(
                corpora.join("other.json"),
                serde_json::to_string_pretty(&json!({
                    "name": "other",
                    "projectRoot": second_str,
                    "scope": "module",
                    "tokenBudget": 500,
                    "createdAt": "2026-01-01T00:00:00.000Z",
                    "updatedAt": "2026-01-01T00:00:00.000Z",
                    "symbolCount": 1,
                    "fileCount": 1,
                    "estimatedTokens": 10,
                    "packStrategy": "module",
                }))
                .unwrap(),
            )
            .unwrap();
            fs::write(corpora.join("other.pack.md"), other_pack).unwrap();
            fs::write(
                corpora.join("nopack.json"),
                serde_json::to_string_pretty(&json!({
                    "name": "nopack",
                    "projectRoot": root_str,
                    "scope": "file",
                    "tokenBudget": 100,
                    "createdAt": "2026-01-01T00:00:00.000Z",
                    "updatedAt": "2026-01-01T00:00:00.000Z",
                    "symbolCount": 0,
                    "fileCount": 0,
                    "estimatedTokens": 0,
                    "packStrategy": "file",
                }))
                .unwrap(),
            )
            .unwrap();
            // Ignored entries: invalid JSON, invalid name.
            fs::write(corpora.join("broken.json"), "{ not json").unwrap();
            fs::write(
                corpora.join("-hidden.json"),
                serde_json::to_string(&json!({ "name": "-hidden", "projectRoot": root_str }))
                    .unwrap(),
            )
            .unwrap();
        },
    );
    let root = d.root_str();
    let second = d.second_str();

    // List is scoped to the project and sorted by name.
    let listed = d.request(
        "GET",
        &project_query("/api/projects/corpora", &root),
        &[],
        None,
    );
    assert_eq!(listed.status, 200);
    let body = listed.json();
    let corpora = body["corpora"].as_array().unwrap();
    assert_eq!(corpora.len(), 2, "{body}");
    let names: Vec<&str> = corpora
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["demo", "nopack"]);

    let demo = &corpora[0];
    assert_eq!(demo["scope"], "module");
    assert_eq!(demo["modulePath"], "src/cache");
    assert_eq!(demo["featureQuery"], "cache");
    assert_eq!(demo["tokenBudget"], 1000);
    assert_eq!(demo["createdAt"], "2026-01-01T00:00:00.000Z");
    assert_eq!(demo["updatedAt"], "2026-01-02T00:00:00.000Z");
    assert_eq!(demo["description"], "Demo corpus");
    assert_eq!(demo["symbolCount"], 2);
    assert_eq!(demo["fileCount"], 1);
    assert_eq!(demo["estimatedTokens"], 500);
    let raw_kb = demo_pack.len() as f64 / 1024.0;
    let expected_kb = (raw_kb * 10.0).round() / 10.0;
    assert_eq!(demo["sizeKB"].as_f64().unwrap(), expected_kb);
    assert_eq!(corpora[1]["name"], "nopack");
    assert_eq!(corpora[1]["sizeKB"], Value::Null);
    // Fields absent from the manifest stay absent (undefined is dropped in TS).
    assert!(corpora[1].get("modulePath").is_none());

    let second_list = d
        .request(
            "GET",
            &project_query("/api/projects/corpora", &second),
            &[],
            None,
        )
        .json();
    let second_corpora = second_list["corpora"].as_array().unwrap();
    assert_eq!(second_corpora.len(), 1);
    assert_eq!(second_corpora[0]["name"], "other");

    // Query: relevance-filtered section.
    let query = d.request_json(
        "POST",
        "/api/projects/corpora/demo/query",
        &json!({ "project_root": root, "query": "sqlite" }),
    );
    assert_eq!(query.status, 200, "{}", query.text());
    let query_json = query.json();
    let excerpt = query_json["excerpt"].as_str().unwrap();
    assert!(
        excerpt.contains("Uses SQLite for the local cache"),
        "{excerpt}"
    );
    assert!(!excerpt.contains("Demo intro line."), "{excerpt}");
    assert_eq!(query_json["corpus_name"], "demo");
    let expected_tokens = excerpt.encode_utf16().count().div_ceil(4);
    assert_eq!(query_json["tokens_used"], expected_tokens);

    // No match → fall back to the whole pack joined with blank lines.
    let fallback = d
        .request_json(
            "POST",
            "/api/projects/corpora/demo/query",
            &json!({ "project_root": root, "query": "zzzznotfound" }),
        )
        .json();
    let fallback_excerpt = fallback["excerpt"].as_str().unwrap();
    assert!(fallback_excerpt.contains("Demo intro line."));
    assert!(fallback_excerpt.contains("Uses SQLite for the local cache"));
    assert!(fallback_excerpt.contains("Writes go through the CacheStore"));
    assert_eq!(
        fallback["tokens_used"],
        fallback_excerpt.encode_utf16().count().div_ceil(4)
    );

    // max_tokens caps the excerpt at max_tokens * 4 UTF-16 units.
    let capped = d
        .request_json(
            "POST",
            "/api/projects/corpora/demo/query",
            &json!({ "project_root": root, "query": "sqlite", "max_tokens": 5 }),
        )
        .json();
    let capped_excerpt = capped["excerpt"].as_str().unwrap();
    assert!(capped_excerpt.encode_utf16().count() <= 20, "{capped:?}");
    assert_eq!(capped["tokens_used"].as_u64().unwrap(), 5);
    let zero = d
        .request_json(
            "POST",
            "/api/projects/corpora/demo/query",
            &json!({ "project_root": root, "query": "sqlite", "max_tokens": 0 }),
        )
        .json();
    assert_eq!(zero["excerpt"], "");
    assert_eq!(zero["tokens_used"], 0);
    let full_matched = d
        .request_json(
            "POST",
            "/api/projects/corpora/demo/query",
            &json!({ "project_root": root, "query": "sqlite", "max_tokens": 16000 }),
        )
        .json();
    let full_text = full_matched["excerpt"].as_str().unwrap();
    let negative = d
        .request_json(
            "POST",
            "/api/projects/corpora/demo/query",
            &json!({ "project_root": root, "query": "sqlite", "max_tokens": -1 }),
        )
        .json();
    let negative_text = negative["excerpt"].as_str().unwrap();
    assert_eq!(
        negative_text.encode_utf16().count() + 4,
        full_text.encode_utf16().count(),
        "negative max_tokens slices from the end like JS slice"
    );

    // Ownership + pack presence.
    let wrong_project = d.request_json(
        "POST",
        "/api/projects/corpora/demo/query",
        &json!({ "project_root": second, "query": "sqlite" }),
    );
    assert_eq!(wrong_project.status, 403);
    assert_eq!(
        wrong_project.json(),
        json!({ "error": "Corpus does not belong to the specified project" })
    );
    let no_pack = d.request_json(
        "POST",
        "/api/projects/corpora/nopack/query",
        &json!({ "project_root": root, "query": "sqlite" }),
    );
    assert_eq!(no_pack.status, 404);
    assert_eq!(
        no_pack.json(),
        json!({ "error": "Corpus pack file for \"nopack\" not found" })
    );

    // Delete: wrong param name → 400; wrong project → 403; invalid name → 400.
    let wrong_param = d.request(
        "DELETE",
        &format!("/api/projects/corpora/demo?project={}", urlencode(&root)),
        &[],
        None,
    );
    assert_eq!(wrong_param.status, 400);
    assert_eq!(
        wrong_param.json(),
        json!({ "error": "Missing ?project_root= query param" })
    );
    let delete_wrong_project = d.request(
        "DELETE",
        &format!(
            "/api/projects/corpora/demo?project_root={}",
            urlencode(&second)
        ),
        &[],
        None,
    );
    assert_eq!(delete_wrong_project.status, 403);
    assert_eq!(
        delete_wrong_project.json(),
        json!({ "error": "Corpus does not belong to the specified project" })
    );

    let delete_nopack = d.request(
        "DELETE",
        &format!(
            "/api/projects/corpora/nopack?project_root={}",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(delete_nopack.status, 200);
    assert_eq!(delete_nopack.json(), json!({ "ok": true }));
    assert!(!d.data_dir.join("corpora/nopack.json").exists());

    let delete_demo = d.request(
        "DELETE",
        &format!(
            "/api/projects/corpora/demo?project_root={}",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(delete_demo.status, 200);
    assert_eq!(delete_demo.json(), json!({ "ok": true }));
    assert!(!d.data_dir.join("corpora/demo.json").exists());
    assert!(!d.data_dir.join("corpora/demo.pack.md").exists());

    let delete_again = d.request(
        "DELETE",
        &format!(
            "/api/projects/corpora/demo?project_root={}",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(delete_again.status, 404);
    assert_eq!(
        delete_again.json(),
        json!({ "error": "Corpus \"demo\" not found" })
    );

    let after = d
        .request(
            "GET",
            &project_query("/api/projects/corpora", &root),
            &[],
            None,
        )
        .json();
    assert_eq!(after, json!({ "corpora": [] }));
}

// ── Memory status config + one-shot mining + sessions ────────────────────

#[test]
fn memory_status_config_merge() {
    let d = start_memory_daemon(false);
    let root = d.root_str();
    let status_url = project_query("/api/projects/memory/status", &root);
    let status = || d.request("GET", &status_url, &[], None).json()["backgroundEnabled"].clone();

    assert_eq!(status(), json!(false));

    // Global enabled=true (with JSONC comments + trailing comma).
    fs::write(
        d.data_dir.join(".config.json"),
        "{\n  // global default\n  \"memory\": { \"background\": { \"enabled\": true, }, },\n}\n",
    )
    .unwrap();
    assert_eq!(status(), json!(true));

    // Per-project section disables it for this root only.
    fs::write(
        d.data_dir.join(".config.json"),
        serde_json::to_string(&json!({
            "memory": { "background": { "enabled": true } },
            "projects": {
                root.clone(): { "memory": { "background": { "enabled": false } } }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(status(), json!(false));

    // Local project override wins over both.
    fs::write(
        d.root.join(".trace-mcp.json"),
        r#"{"memory":{"background":{"enabled":true}}}"#,
    )
    .unwrap();
    assert_eq!(status(), json!(true));
    fs::remove_file(d.root.join(".trace-mcp.json")).unwrap();
    assert_eq!(status(), json!(false));

    // Package.json `trace-mcp` section is also honored.
    fs::write(
        d.root.join("package.json"),
        serde_json::to_string(&json!({
            "name": "fixture",
            "trace-mcp": { "memory": { "background": { "enabled": true } } }
        }))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(status(), json!(true));
    fs::remove_file(d.root.join("package.json")).unwrap();

    // Invalid JSON or wrong type reads as disabled.
    fs::write(d.data_dir.join(".config.json"), "{ broken").unwrap();
    assert_eq!(status(), json!(false));
    fs::write(
        d.data_dir.join(".config.json"),
        r#"{"memory":{"background":{"enabled":"yes"}}}"#,
    )
    .unwrap();
    assert_eq!(status(), json!(false));
}

#[test]
fn memory_mine_extracts_incrementally_and_lists_sessions() {
    let d = start_memory_daemon(false);
    let root = d.root_str();
    let second = d.second_str();
    let home = d.base.join("home");

    let session_id = "aaaaaaaa-1111-2222-3333-444444444444";
    let root_session = home
        .join(".claude/projects")
        .join(encode_dir_name(&root))
        .join(format!("{session_id}.jsonl"));
    write_lines(
        &root_session,
        &[
            json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": "Which local database should the cache use?",
                },
                "timestamp": "2026-08-01T12:00:00.000Z",
                "cwd": root,
            }),
            json!({
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "content": [
                        {
                            "type": "text",
                            "text": "We decided to use SQLite for the local cache because it runs in-process.",
                        },
                        {
                            "type": "tool_use",
                            "name": "get_symbol",
                            "input": {
                                "file_path": "src/cache.rs",
                                "symbol_id": "CacheStore",
                            },
                        },
                    ],
                },
                "timestamp": "2026-08-01T12:00:05.000Z",
            }),
        ],
    );

    let foreign_id = "bbbbbbbb-1111-2222-3333-444444444444";
    let foreign_session = home
        .join(".claude/projects")
        .join(encode_dir_name(&second))
        .join(format!("{foreign_id}.jsonl"));
    write_lines(
        &foreign_session,
        &[
            json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": "Please inspect the configuration files for this project.",
                },
                "timestamp": "2026-08-01T12:10:00.000Z",
                "cwd": second,
            }),
            json!({
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "content": "I checked the configuration files and everything looks consistent today.",
                },
                "timestamp": "2026-08-01T12:10:05.000Z",
            }),
        ],
    );

    // First mine: one new decision.
    let mine_url = "/api/projects/memory/mine";
    let first = d.request_json("POST", mine_url, &json!({ "project_root": root }));
    assert_eq!(first.status, 200, "{}", first.text());
    let first_json = first.json();
    assert_eq!(first_json["scanned"], 1);
    assert_eq!(first_json["mined"], 1);
    assert_eq!(first_json["added"], 1);
    assert!(first_json["durationMs"].as_u64().is_some());

    // Re-running with an unchanged file skips it.
    let unchanged = d
        .request_json("POST", mine_url, &json!({ "project_root": root }))
        .json();
    assert_eq!(unchanged["scanned"], 1);
    assert_eq!(unchanged["mined"], 0);
    assert_eq!(unchanged["added"], 0);

    // Append a second assistant turn → incremental read mines only the tail.
    append_line(
        &root_session,
        &json!({
            "type": "assistant",
            "message": {
                "role": "assistant",
                "content": "We decided to enable a write-ahead log for the local database because it improves concurrency.",
            },
            "timestamp": "2026-08-01T12:01:00.000Z",
        }),
    );
    let appended = d
        .request_json("POST", mine_url, &json!({ "project_root": root }))
        .json();
    assert_eq!(appended["scanned"], 1);
    assert_eq!(appended["mined"], 1);
    assert_eq!(appended["added"], 1);

    // Mining the foreign project records its own cursor row without decisions.
    let foreign = d
        .request_json("POST", mine_url, &json!({ "project_root": second }))
        .json();
    assert_eq!(foreign["scanned"], 1);
    assert_eq!(foreign["mined"], 1);
    assert_eq!(foreign["added"], 0);

    // Decisions created by mining carry session attribution + auto review.
    let decisions = d
        .request(
            "GET",
            &format!(
                "/api/projects/decisions?project={}&branch=all",
                urlencode(&root)
            ),
            &[],
            None,
        )
        .json();
    assert_eq!(decisions["total"], 2, "{decisions}");
    let rows = decisions["decisions"].as_array().unwrap();
    for row in rows {
        assert_eq!(row["session_id"], session_id);
        assert_eq!(row["source"], "mined");
        assert_eq!(row["type"], "architecture_decision");
        assert_eq!(row["review_status"], Value::Null);
        assert_eq!(row["project_root"], root);
        assert!(row["confidence"].as_f64().unwrap() >= 0.75);
    }
    let first_row = rows
        .iter()
        .find(|row| row["file_path"] == "src/cache.rs")
        .unwrap_or_else(|| panic!("missing anchored mined decision: {decisions}"));
    assert_eq!(first_row["symbol_id"], "CacheStore");
    assert_eq!(first_row["valid_from"], "2026-08-01T12:00:05.000Z");
    let first_tags = first_row["tags"].as_str().unwrap();
    assert!(first_tags.contains("database"), "{first_tags}");
    assert!(first_tags.contains("performance"), "{first_tags}");
    let second_row = rows
        .iter()
        .find(|row| row["valid_from"] == "2026-08-01T12:01:00.000Z")
        .unwrap_or_else(|| panic!("missing appended mined decision: {decisions}"));
    assert_eq!(second_row["file_path"], Value::Null);
    assert_eq!(second_row["symbol_id"], Value::Null);
    assert!(second_row["tags"].as_str().unwrap().contains("database"));

    // Sessions endpoint lists the root session only (foreign row is filtered).
    let sessions = d
        .request(
            "GET",
            &project_query("/api/projects/sessions", &root),
            &[],
            None,
        )
        .json();
    let list = sessions["sessions"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{sessions}");
    assert_eq!(
        list[0]["session_path"],
        root_session.to_string_lossy().into_owned()
    );
    assert_eq!(list[0]["session_id"], session_id);
    assert_eq!(list[0]["decisions_found"], 2);
    assert!(list[0]["session_mtime_ms"].as_f64().unwrap() > 0.0);
    assert!(list[0]["mined_at"].as_str().unwrap().ends_with('Z'));

    // The foreign project lists its own mined session.
    let foreign_sessions = d
        .request(
            "GET",
            &project_query("/api/projects/sessions", &second),
            &[],
            None,
        )
        .json();
    let foreign_list = foreign_sessions["sessions"].as_array().unwrap();
    assert_eq!(foreign_list.len(), 1, "{foreign_sessions}");
    assert_eq!(foreign_list[0]["session_id"], foreign_id);
    assert_eq!(foreign_list[0]["decisions_found"], 0);

    // Ownership fallbacks: live orphan Claude file with matching cwd,
    // Claude file with foreign cwd, deleted Claw path, unrelated path.
    let db_path = d.data_dir.join("decisions.db");
    let orphan = home
        .join(".claude/projects")
        .join(encode_dir_name(&root))
        .join("orphan.jsonl");
    write_lines(
        &orphan,
        &[json!({
            "type": "user",
            "message": { "role": "user", "content": "orphan session" },
            "timestamp": "2026-08-02T00:00:00.000Z",
            "cwd": root,
        })],
    );
    insert_mined_session(
        &db_path,
        &orphan.to_string_lossy(),
        "2026-02-01T00:00:00.000Z",
        0,
    );
    let foreign_cwd = home
        .join(".claude/projects")
        .join(encode_dir_name(&root))
        .join("foreign-cwd.jsonl");
    write_lines(
        &foreign_cwd,
        &[json!({
            "type": "user",
            "message": { "role": "user", "content": "foreign cwd session" },
            "timestamp": "2026-08-02T00:00:00.000Z",
            "cwd": second,
        })],
    );
    insert_mined_session(
        &db_path,
        &foreign_cwd.to_string_lossy(),
        "2026-02-02T00:00:00.000Z",
        0,
    );
    let deleted_claw = d.root.join(".claw/sessions/gone.jsonl");
    insert_mined_session(
        &db_path,
        &deleted_claw.to_string_lossy(),
        "2026-01-01T00:00:00.000Z",
        3,
    );
    insert_mined_session(
        &db_path,
        "/tmp/unrelated-session.jsonl",
        "2026-03-01T00:00:00.000Z",
        0,
    );

    let sessions = d
        .request(
            "GET",
            &project_query("/api/projects/sessions", &root),
            &[],
            None,
        )
        .json();
    let ids: Vec<&str> = sessions["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&session_id), "{ids:?}");
    assert!(ids.contains(&"orphan"), "{ids:?}");
    assert!(ids.contains(&"gone"), "{ids:?}");
    assert!(!ids.contains(&"foreign-cwd"), "{ids:?}");
    assert!(!ids.contains(&foreign_id), "{ids:?}");
    assert!(!ids.contains(&"unrelated-session"), "{ids:?}");
    assert_eq!(ids.len(), 3, "{ids:?}");

    let gone = sessions["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "gone")
        .unwrap();
    assert_eq!(gone["session_mtime_ms"], 0);
    assert_eq!(gone["decisions_found"], 3);
    let orphan_row = sessions["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session_id"] == "orphan")
        .unwrap();
    assert!(orphan_row["session_mtime_ms"].as_f64().unwrap() > 0.0);

    // Limit is applied after filtering.
    let limited = d
        .request(
            "GET",
            &format!(
                "/api/projects/sessions?project={}&limit=1",
                urlencode(&root)
            ),
            &[],
            None,
        )
        .json();
    assert_eq!(limited["sessions"].as_array().unwrap().len(), 1);
}
