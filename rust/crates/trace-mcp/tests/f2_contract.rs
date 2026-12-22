// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-F2 contract + behaviour tests for the memory / knowledge / state /
//! session tool family (`trace-mcp/src/tools/family_memory.rs`).

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::tools::family_memory::F2_TOOL_NAMES;
use trace_mcp::{Server, ServerOptions};
use trace_testkit::{assert_contract_matches, read_contract_json, write_file, TempDir};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct TestCtx {
    _guard: MutexGuard<'static, ()>,
    tmp: TempDir,
    server: Server,
    data_dir: PathBuf,
}

fn setup() -> TestCtx {
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::from_fixture("f2", "sample-repo");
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

fn raw_call(server: &Server, name: &str, args: Value) -> (bool, Value) {
    let mut msg = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    if args.is_null() {
        msg["params"]["arguments"] = json!({});
    }
    let response = server
        .handle_message(&msg)
        .unwrap_or_else(|| panic!("expected response for {name}"));
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("missing text for {name}: {response}"));
    let payload: Value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
    (is_error, payload)
}

fn ok(ctx: &TestCtx, name: &str, args: Value) -> Value {
    let (is_error, payload) = raw_call(&ctx.server, name, args);
    assert!(!is_error, "{name} returned error: {payload}");
    payload
}

fn err(ctx: &TestCtx, name: &str, args: Value) -> Value {
    let (is_error, payload) = raw_call(&ctx.server, name, args);
    assert!(is_error, "{name} expected error, got: {payload}");
    payload
}

fn root_string(ctx: &TestCtx) -> String {
    ctx.tmp.path().to_string_lossy().to_string()
}

fn open_decisions(ctx: &TestCtx) -> Connection {
    Connection::open(ctx.data_dir.join("decisions.db")).unwrap()
}

// ── Tools list metadata contract ───────────────────────────────────────────

#[test]
fn tools_list_metadata_matches_ts_contract() {
    let ctx = setup();
    let response = ctx
        .server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list"
        }))
        .unwrap();
    let tools = response["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= F2_TOOL_NAMES.len());
    let filtered: Vec<Value> = tools
        .iter()
        .filter(|t| {
            t.get("name")
                .and_then(Value::as_str)
                .map(|n| F2_TOOL_NAMES.contains(&n))
                .unwrap_or(false)
        })
        .cloned()
        .collect();
    assert_eq!(filtered.len(), F2_TOOL_NAMES.len());
    let names: Vec<&str> = filtered
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, F2_TOOL_NAMES);
    // WP-G adds ToolAnnotations and always-load `_meta` to every tools/list
    // entry; keep the F2 snapshot focused on its own metadata contract.
    let stripped: Vec<Value> = filtered
        .iter()
        .map(|tool| {
            let mut tool = tool.clone();
            if let Some(obj) = tool.as_object_mut() {
                obj.remove("annotations");
                obj.remove("_meta");
            }
            tool
        })
        .collect();
    assert_contract_matches("f2_tools.json", &json!({"tools": stripped}));

    // Spot-check a couple of schema details from the TS contract.
    let state_patch = filtered
        .iter()
        .find(|t| t["name"] == "trace_state_patch")
        .unwrap();
    assert_eq!(
        state_patch["inputSchema"]["required"],
        json!(["task_id", "patch"])
    );
    let wake = filtered
        .iter()
        .find(|t| t["name"] == "get_wake_up")
        .unwrap();
    assert!(wake["inputSchema"]["properties"]["scope"]["enum"]
        .as_array()
        .unwrap()
        .contains(&json!("resume")));
}

// ── Decisions CRUD / query / export / plugins ──────────────────────────────

#[test]
fn add_query_get_export_and_invalidations() {
    let ctx = setup();
    let root = root_string(&ctx);

    let added = ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Use SQLite FTS5 for recall",
            "content": "We index decisions in SQLite FTS5 with porter stemming so recall works without external services.",
            "type": "architecture_decision",
            "service_name": "memory",
            "symbol_id": "src/auth.ts::AuthService::login#method",
            "file_path": ctx.tmp.join("src/auth.ts").to_string_lossy(),
            "tags": ["auth", "security"],
            "git_branch": null
        }),
    );
    let decision = &added["added"];
    let id = decision["id"].as_i64().unwrap();
    // Raw row exposes tags as stored JSON text.
    assert_eq!(decision["tags"], json!("[\"auth\",\"security\"]"));
    assert_eq!(decision["file_path"], json!("src/auth.ts"));
    assert_eq!(decision["source"], json!("manual"));
    assert_eq!(decision["confidence"], json!(1.0));
    assert_eq!(decision["review_status"], Value::Null);
    assert!(added.get("superseded").is_none());

    // Query by FTS + tag + type.
    let queried = ok(
        &ctx,
        "query_decisions",
        json!({"search": "porter stemming", "type": "architecture_decision", "tag": "security"}),
    );
    assert_eq!(queried["total_results"], json!(1));
    let row = &queried["decisions"][0];
    assert_eq!(row["id"], json!(id));
    assert_eq!(row["tags"], json!("[\"auth\",\"security\"]"));
    assert!(queried["store_stats"].is_object());

    // index_only omits content, parses tags into an array.
    let index_only = ok(
        &ctx,
        "query_decisions",
        json!({"search": "porter stemming", "index_only": true}),
    );
    assert_eq!(index_only["index_only"], json!(true));
    let entry = &index_only["decisions"][0];
    assert!(entry.get("content").is_none());
    assert_eq!(entry["tags"], json!(["auth", "security"]));
    assert!(entry["summary"].as_str().unwrap().len() <= 161);

    // get_decision returns the full row; record_hits local symbol verifies.
    let got = ok(&ctx, "get_decision", json!({"id": id}));
    assert_eq!(got["decision"]["id"], json!(id));
    assert!(got["decision"].get("tags").is_some());
    // Symbol exists in the sample index, so no stale flag.
    assert!(got["decision"].get("stale").is_none());

    // Missing decision → not_found.
    let missing = err(&ctx, "get_decision", json!({"id": 9999}));
    assert_eq!(missing["error"]["code"], json!("not_found"));

    // Export jsonl parses tags; markdown groups by type.
    let exported = ok(&ctx, "export_decisions", json!({"format": "jsonl"}));
    assert_eq!(exported["format"], json!("jsonl"));
    assert_eq!(exported["count"], json!(1));
    let line = exported["content"].as_str().unwrap();
    let parsed_line: Value = serde_json::from_str(line).unwrap();
    assert_eq!(parsed_line["tags"], json!(["auth", "security"]));
    assert_eq!(exported["scope"]["project_root"], json!(root));
    assert_eq!(exported["scope"]["git_branch"], json!("all"));
    assert_eq!(exported["scope"]["limit"], json!(500));

    let md = ok(&ctx, "export_decisions", json!({"format": "markdown"}));
    let content = md["content"].as_str().unwrap();
    assert!(content.contains("# architecture_decision"));
    assert!(content.contains("## Use SQLite FTS5 for recall"));
    assert!(content.contains("**Tags:** auth, security  "));
    assert!(content.contains("**File:** `src/auth.ts`  "));

    // Auto-supersession: same type+symbol replaces the prior active row.
    let added2 = ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Use SQLite FTS5 with trigram fallback",
            "content": "FTS5 stays primary, with a trigram fallback for typo tolerance in recall.",
            "type": "architecture_decision",
            "symbol_id": "src/auth.ts::AuthService::login#method",
            "git_branch": null
        }),
    );
    assert_eq!(added2["superseded"], json!([id]));
    let old = ok(
        &ctx,
        "query_decisions",
        json!({"include_invalidated": true, "limit": 10}),
    );
    let old_row = old["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == json!(id))
        .unwrap();
    assert!(old_row["valid_until"].is_string());
    assert_eq!(old_row["is_active"], Value::Null); // not part of DecisionRow

    // Timeline shows active flag; invalidating twice is an error.
    let timeline = ok(&ctx, "get_decision_timeline", json!({"limit": 10}));
    assert_eq!(timeline["count"], json!(2));
    let timeline_old = timeline["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == json!(id))
        .unwrap();
    assert_eq!(timeline_old["is_active"], json!(false));
    let second_id = added2["added"]["id"].as_i64().unwrap();
    let inv = ok(&ctx, "invalidate_decision", json!({"id": second_id}));
    assert_eq!(inv["invalidated"]["id"], json!(second_id));
    assert!(inv["invalidated"]["valid_until"].is_string());
    let again = err(&ctx, "invalidate_decision", json!({"id": second_id}));
    assert_eq!(again["error"]["code"], json!("not_found"));

    // Stats shape.
    let stats = ok(&ctx, "get_decision_stats", json!({}));
    assert_eq!(stats["total"], json!(2));
    assert_eq!(stats["active"], json!(0));
    assert_eq!(stats["sessions_mined"], json!(0));
    assert_eq!(stats["sessions_indexed"], json!(0));
    assert_eq!(stats["content_chunks"], json!(0));
}

#[test]
fn query_decisions_filters_and_pagination() {
    let ctx = setup();
    for i in 0..3 {
        ok(
            &ctx,
            "add_decision",
            json!({
                "title": format!("Decision number {i} about caching"),
                "content": format!("Caching layer detail {i} with enough words to be useful."),
                "type": if i == 0 { "convention" } else { "tech_choice" },
                "service_name": if i == 2 { "edge" } else { "core" },
                "file_path": format!("src/file_{i}.ts"),
                "tags": [format!("tag{i}")],
                "git_branch": "feature/x"
            }),
        );
    }
    let all = ok(
        &ctx,
        "query_decisions",
        json!({"search": "caching", "limit": 10}),
    );
    assert_eq!(all["total_results"], json!(3));
    let lim = ok(
        &ctx,
        "query_decisions",
        json!({"search": "caching", "limit": 1}),
    );
    assert_eq!(lim["decisions"].as_array().unwrap().len(), 1);
    let by_type = ok(
        &ctx,
        "query_decisions",
        json!({"type": "convention", "limit": 10, "verify": false}),
    );
    assert_eq!(by_type["total_results"], json!(1));
    let by_service = ok(
        &ctx,
        "query_decisions",
        json!({"service_name": "edge", "limit": 10, "verify": false}),
    );
    assert_eq!(by_service["total_results"], json!(1));
    let by_tag = ok(
        &ctx,
        "query_decisions",
        json!({"tag": "tag1", "limit": 10, "verify": false}),
    );
    assert_eq!(by_tag["total_results"], json!(1));
    let by_file = ok(
        &ctx,
        "query_decisions",
        json!({"file_path": "src/file_0.ts", "limit": 10, "verify": false}),
    );
    assert_eq!(by_file["total_results"], json!(1));
    // Branch filter: exact branch matches; a different branch does not.
    let on_branch = ok(
        &ctx,
        "query_decisions",
        json!({"git_branch": "feature/x", "limit": 10, "verify": false}),
    );
    assert_eq!(on_branch["total_results"], json!(3));
    let other_branch = ok(
        &ctx,
        "query_decisions",
        json!({"git_branch": "other/branch", "limit": 10, "verify": false}),
    );
    assert_eq!(other_branch["total_results"], json!(0));

    // Validation errors.
    let bad_type = err(&ctx, "query_decisions", json!({"type": "nope"}));
    assert_eq!(bad_type["error"]["code"], json!("invalid_input"));
    let bad_limit = err(&ctx, "query_decisions", json!({"limit": 0}));
    assert_eq!(bad_limit["error"]["code"], json!("invalid_input"));
}

#[test]
fn remember_decision_review_queue_dedup_and_rate_limit() {
    let ctx = setup();
    // Non-English / unparseable gate.
    let rejected = ok(
        &ctx,
        "remember_decision",
        json!({
            "title": "Привет мир и всё такое",
            "content": "This is English content but the title is not English at all.",
            "type": "preference"
        }),
    );
    assert_eq!(rejected["review_status"], json!("rejected"));
    assert_eq!(rejected["reason"], json!("non_english_or_unparseable"));
    assert_eq!(rejected["confidence"], json!(0));

    // Low-confidence with no code anchor → dropped (below reject threshold 0.45).
    let dropped = ok(
        &ctx,
        "remember_decision",
        json!({
            "title": "Retry bounded calls carefully",
            "content": "We retry bounded calls carefully when the transport fails.",
            "type": "preference"
        }),
    );
    assert_eq!(dropped["review_status"], json!("rejected"));
    assert!(dropped["confidence"].as_f64().unwrap() < 0.45);

    // Mid-confidence with file anchor → pending review queue.
    let pending_args = json!({
        "title": "Prefer explicit retries on network calls",
        "content": "We retry network calls with explicit bounded backoff instead of relying on the transport layer.",
        "type": "preference",
        "file_path": "src/net.ts",
        "session_id": "sess-1"
    });
    let pending = ok(&ctx, "remember_decision", pending_args.clone());
    let pending_id = pending["id"].as_i64().unwrap();
    assert_eq!(pending["review_status"], json!("pending"));
    assert!((pending["confidence"].as_f64().unwrap() - 0.6).abs() < 1e-9);

    // Dedup within the session.
    let dedup = ok(&ctx, "remember_decision", pending_args);
    assert_eq!(dedup["id"], json!(pending_id));
    assert_eq!(dedup["deduplicated"], json!(true));
    assert_eq!(dedup["review_status"], json!("pending"));

    // Pending rows excluded by default, included with include_pending.
    let default_q = ok(&ctx, "query_decisions", json!({"verify": false}));
    assert_eq!(default_q["total_results"], json!(0));
    let pending_q = ok(
        &ctx,
        "query_decisions",
        json!({"include_pending": true, "verify": false}),
    );
    assert_eq!(pending_q["total_results"], json!(1));
    let pending_only = ok(
        &ctx,
        "query_decisions",
        json!({"review_status": "pending", "verify": false}),
    );
    assert_eq!(pending_only["total_results"], json!(1));

    // Approve → appears in default queries.
    let approved = ok(&ctx, "approve_decision", json!({"id": pending_id}));
    assert_eq!(approved["approved"]["review_status"], json!("approved"));
    let after_approve = ok(&ctx, "query_decisions", json!({"verify": false}));
    assert_eq!(after_approve["total_results"], json!(1));

    // A second pending decision can be rejected.
    let second = ok(
        &ctx,
        "remember_decision",
        json!({
            "title": "Use standard logging fields everywhere",
            "content": "All log lines include request identifiers and actor identifiers.",
            "type": "preference",
            "file_path": "src/log.ts",
            "session_id": "sess-2"
        }),
    );
    let second_id = second["id"].as_i64().unwrap();
    let rejected_row = ok(&ctx, "reject_decision", json!({"id": second_id}));
    assert_eq!(rejected_row["rejected"]["review_status"], json!("rejected"));
    let rejected_only = ok(
        &ctx,
        "query_decisions",
        json!({"review_status": "rejected", "verify": false}),
    );
    assert_eq!(rejected_only["total_results"], json!(1));

    // Rate limit: 30 writes/hour/session.
    for i in 0..30 {
        let res = ok(
            &ctx,
            "remember_decision",
            json!({
                "title": format!("Automatic decision number {i}"),
                "content": format!("We capture a distinct automatic decision with enough detail to be kept number {i}."),
                "type": "preference",
                "file_path": format!("src/mod_{i}.ts"),
                "session_id": "rate-limit-session"
            }),
        );
        assert_eq!(
            res["review_status"],
            json!("pending"),
            "write {i} failed: {res}"
        );
    }
    let limited = err(
        &ctx,
        "remember_decision",
        json!({
            "title": "One decision too many",
            "content": "This write exceeds the per-session hourly write budget.",
            "type": "preference",
            "file_path": "src/extra.ts",
            "session_id": "rate-limit-session"
        }),
    );
    assert_eq!(limited["error"]["code"], json!("invalid_input"));
    assert!(limited["error"]["message"]
        .as_str()
        .unwrap()
        .contains("writes/hour per session reached"));
}

#[test]
fn clusters_timeline_and_memo_gate() {
    let ctx = setup();
    let added = ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Auth provider uses JWTs",
            "content": "The auth provider issues signed JWTs with rotating refresh tokens.",
            "type": "architecture_decision",
            "git_branch": null
        }),
    );
    let id = added["added"]["id"].as_i64().unwrap();
    {
        let conn = open_decisions(&ctx);
        conn.execute(
            "INSERT INTO decision_clusters (project_root, service_name, title, summary, tags, \
             primary_type, decision_count, created_at, updated_at) VALUES (?, NULL, ?, ?, ?, ?, 1, ?, ?)",
            params![
                root_string(&ctx),
                "Auth Architecture",
                "JWT and refresh token decisions",
                "[\"auth\",\"jwt\"]",
                "architecture_decision",
                "2026-01-01T00:00:00.000Z",
                1_700_000_000_000i64
            ],
        )
        .unwrap();
        let cluster_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO decision_cluster_members (cluster_id, decision_id) VALUES (?, ?)",
            params![cluster_id, id],
        )
        .unwrap();
    }
    // Federation reflects cluster ids on query results and clusters_summary.
    let queried = ok(&ctx, "query_decisions", json!({"verify": false}));
    assert_eq!(queried["decisions"][0]["cluster_ids"], json!([1]));
    assert_eq!(
        queried["clusters_summary"],
        json!([{"id": 1, "title": "Auth Architecture"}])
    );

    let clusters = ok(&ctx, "get_decision_clusters", json!({}));
    assert_eq!(clusters["total"], json!(1));
    let cluster = &clusters["clusters"][0];
    assert_eq!(cluster["tags"], json!(["auth", "jwt"]));
    assert_eq!(
        cluster["decisions_preview"],
        json!(["Auth provider uses JWTs"])
    );
    let filtered = ok(&ctx, "get_decision_clusters", json!({"search": "refresh"}));
    assert_eq!(filtered["total"], json!(1));
    let none = ok(
        &ctx,
        "get_decision_clusters",
        json!({"search": "zzznomatch"}),
    );
    assert_eq!(none["total"], json!(0));

    let members = ok(&ctx, "get_cluster_decisions", json!({"id": 1}));
    assert_eq!(members["cluster"]["title"], json!("Auth Architecture"));
    assert_eq!(members["cluster"]["tags"], json!(["auth", "jwt"]));
    assert_eq!(members["decisions"].as_array().unwrap().len(), 1);
    let missing = ok(&ctx, "get_cluster_decisions", json!({"id": 99}));
    assert_eq!(missing, json!({"decisions": []}));

    // regenerate_project_memo threshold gate (no AI needed below threshold).
    let memo = ok(&ctx, "regenerate_project_memo", json!({}));
    assert_eq!(memo["regenerated"], json!(false));
    assert_eq!(memo["reason"], json!("threshold_not_met"));
    assert_eq!(memo["decisions_since_last"], json!(1));
    assert_eq!(memo["threshold"], json!(50));
    assert!(memo.get("memo").is_none());
    // force=true requires AI → explicit unsupported.
    let forced = err(&ctx, "regenerate_project_memo", json!({"force": true}));
    assert_eq!(forced["error"]["code"], json!("unsupported"));
}

#[test]
fn consolidate_purge_low_quality_and_tune_weights() {
    let ctx = setup();
    // Manual decision: never purged.
    let manual = ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Manual architectural decision",
            "content": "This manually written decision must survive low-quality cleanup.",
            "type": "architecture_decision",
            "git_branch": null
        }),
    );
    let manual_id = manual["added"]["id"].as_i64().unwrap();
    // Insert one bad mined row and one good mined row directly.
    {
        let conn = open_decisions(&ctx);
        conn.execute(
            "INSERT INTO decisions (title, content, type, project_root, valid_from, source, confidence, created_at, updated_at) \
             VALUES ('Short', 'too short', 'discovery', ?, '2026-01-01T00:00:00.000Z', 'mined', 0.5, '2026-01-01T00:00:00.000Z', 1)",
            params![root_string(&ctx)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO decisions (title, content, type, project_root, valid_from, source, confidence, created_at, updated_at) \
             VALUES ('Client retries are bounded carefully', 'The client retries requests with bounded backoff and logs every attempt for diagnosis.', 'discovery', ?, '2026-01-02T00:00:00.000Z', 'mined', 0.5, '2026-01-02T00:00:00.000Z', 1)",
            params![root_string(&ctx)],
        )
        .unwrap();
    }
    let preview = ok(
        &ctx,
        "consolidate_decisions",
        json!({"purge_low_quality": true, "dry_run": true}),
    );
    assert_eq!(preview["mode"], json!("purge_low_quality"));
    assert_eq!(preview["scanned"], json!(3));
    assert_eq!(preview["purged_count"], json!(1));
    assert_eq!(preview["purged"][0]["reason"], json!("title_too_short"));
    assert_eq!(preview["dry_run"], json!(true));

    let applied = ok(
        &ctx,
        "consolidate_decisions",
        json!({"purge_low_quality": true, "dry_run": false}),
    );
    assert_eq!(applied["purged_count"], json!(1));
    let active = ok(
        &ctx,
        "query_decisions",
        json!({"verify": false, "limit": 10}),
    );
    assert_eq!(active["total_results"], json!(2));
    assert!(active["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["id"] == json!(manual_id)));

    let deferred = err(&ctx, "consolidate_decisions", json!({}));
    assert_eq!(deferred["error"]["code"], json!("unsupported"));

    // Tune decision weights from direct review events.
    {
        let conn = open_decisions(&ctx);
        for i in 0..10 {
            let approve = i % 2 == 0;
            let signals = if approve {
                json!({
                    "has_code_ref": true,
                    "content_length": 300,
                    "tag_count": 2,
                    "type": "architecture_decision",
                    "has_service": true
                })
            } else {
                json!({
                    "has_code_ref": false,
                    "content_length": 40,
                    "tag_count": 0,
                    "type": "preference",
                    "has_service": false
                })
            };
            conn.execute(
                "INSERT INTO decision_reviews (decision_id, action, signals_at_decision, \
                 confidence_at_decision, reviewed_at, reviewer) VALUES (?, ?, ?, ?, ?, NULL)",
                params![
                    manual_id,
                    if approve { "approve" } else { "reject" },
                    signals.to_string(),
                    if approve { 0.95 } else { 0.2 },
                    format!("2026-01-0{}T00:00:00.000Z", (i % 9) + 1)
                ],
            )
            .unwrap();
        }
    }
    let dry = ok(
        &ctx,
        "tune_decision_weights",
        json!({"min_events": 10, "dry_run": true}),
    );
    assert_eq!(dry["ok"], json!(true));
    assert_eq!(dry["reason"], json!("fitted"));
    assert_eq!(dry["events_used"], json!(10));
    assert_eq!(dry["applied"], json!(false));
    assert_eq!(dry["dry_run"], json!(true));
    assert!(dry["weights"].is_object());
    assert!(dry["loss_before"].as_f64().is_some());
    assert!(dry["loss_after"].as_f64().is_some());
    assert!(!ctx.data_dir.join("confidence_weights.json").is_file());

    let applied_tune = ok(
        &ctx,
        "tune_decision_weights",
        json!({"min_events": 10, "dry_run": false}),
    );
    assert_eq!(applied_tune["applied"], json!(true));
    assert!(ctx.data_dir.join("confidence_weights.json").is_file());

    // Insufficient events short-circuits before fitting.
    let too_few = ok(
        &ctx,
        "tune_decision_weights",
        json!({"min_events": 100, "dry_run": true}),
    );
    assert_eq!(too_few["ok"], json!(false));
    assert_eq!(too_few["reason"], json!("insufficient_events"));
}

// ── State tools ────────────────────────────────────────────────────────────

#[test]
fn state_init_patch_checkpoint_rollback_and_contract() {
    let ctx = setup();
    let init = ok(
        &ctx,
        "trace_state_init",
        json!({
            "task_id": "TRA-MD",
            "goal": "Keep context small",
            "initial_plan": ["First step", "Second step"],
            "format": "json"
        }),
    );
    assert_contract_matches("f2_state_init.json", &init);
    assert_eq!(init["status"], json!("in_progress"));
    assert_eq!(init["plan"]["active_step_id"], json!("step_1"));
    assert_eq!(init["plan"]["steps"][0]["status"], json!("in_progress"));
    assert_eq!(init["plan"]["steps"][1]["status"], json!("pending"));
    assert_eq!(init["next_action"], json!("First step"));
    assert_eq!(init["metadata"], json!({}));

    // Compact markdown shape.
    let md = ok(
        &ctx,
        "trace_state_init",
        json!({
            "task_id": "TRA-MD2",
            "goal": "Keep context small",
            "initial_plan": ["First step", "Second step"]
        }),
    );
    assert_contract_matches("f2_state_markdown.json", &json!({"markdown": md}));

    // Patch with RFC 7396 null-deletion + nested merge.
    let patched = ok(
        &ctx,
        "trace_state_patch",
        json!({
            "task_id": "TRA-MD",
            "patch": {
                "next_action": null,
                "working_context": {
                    "modified_files": ["src/lib.rs"],
                    "open_questions": ["Should we cache?"]
                },
                "facts": {
                    "key_symbols": ["src/auth.ts::AuthService::login#method"]
                }
            },
            "format": "compact"
        }),
    );
    assert_eq!(patched["success"], json!(true));
    assert_eq!(patched["version"], json!(2));
    assert_eq!(patched["active_step_id"], json!("step_1"));
    assert_eq!(patched["status"], json!("in_progress"));

    let got = ok(
        &ctx,
        "trace_state_get",
        json!({"task_id": "TRA-MD", "format": "json"}),
    );
    assert!(got.get("next_action").is_none());
    assert_eq!(
        got["working_context"]["modified_files"],
        json!(["src/lib.rs"])
    );
    assert_eq!(
        got["facts"]["key_symbols"],
        json!(["src/auth.ts::AuthService::login#method"])
    );

    // Invalid patch → invalid_input.
    let invalid = err(
        &ctx,
        "trace_state_patch",
        json!({"task_id": "TRA-MD", "patch": {"goal": ""}}),
    );
    assert_eq!(invalid["error"]["code"], json!("invalid_input"));

    // Wrong-typed plan/step/status/dead-end values must be rejected, leaving
    // the stored state unchanged (TS Zod schema parity).
    for bad_patch in [
        json!({"plan": "oops"}),
        json!({"plan": {"steps": "oops"}}),
        json!({"plan": {"steps": [{"id": "s", "title": "t", "status": 5}]}}),
        json!({"status": 123}),
        json!({"blockers_and_dead_ends": {"dead_ends": "oops"}}),
        json!({"working_context": {"modified_files": [42]}}),
        json!({"facts": {"key_symbols": [42]}}),
        json!({"facts": {"architecture_notes": ["ok", 5]}}),
        json!({"facts": {"learned_constraints": [true]}}),
        json!({"working_context": {"test_targets": [null]}}),
        json!({"working_context": {"open_questions": [false]}}),
    ] {
        let e = err(
            &ctx,
            "trace_state_patch",
            json!({"task_id": "TRA-MD", "patch": bad_patch}),
        );
        assert_eq!(
            e["error"]["code"],
            json!("invalid_input"),
            "expected invalid_input for {bad_patch}"
        );
    }
    let after_bad = ok(
        &ctx,
        "trace_state_get",
        json!({"task_id": "TRA-MD", "format": "json"}),
    );
    assert_eq!(after_bad["plan"]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(after_bad["status"], json!("in_progress"));

    // Checkpoint + add dead end + rollback by label.
    let cp = ok(
        &ctx,
        "trace_state_checkpoint",
        json!({"task_id": "TRA-MD", "label": "before-refactor"}),
    );
    assert_eq!(cp["success"], json!(true));
    assert_eq!(cp["label"], json!("before-refactor"));
    assert_eq!(cp["version"], json!(2));
    let cp_id = cp["checkpoint_id"].as_i64().unwrap();

    let dead = ok(
        &ctx,
        "trace_state_add_dead_end",
        json!({
            "task_id": "TRA-MD",
            "reason": "The regex approach missed nested calls",
            "approach": "Regex scan"
        }),
    );
    assert_eq!(dead["success"], json!(true));
    assert_eq!(dead["version"], json!(3));
    assert_eq!(dead["dead_ends_count"], json!(1));

    let status = ok(
        &ctx,
        "trace_state_patch",
        json!({"task_id": "TRA-MD", "patch": {"status": "blocked"}}),
    );
    assert_eq!(status["version"], json!(4));
    assert_eq!(status["status"], json!("blocked"));

    let rolled = ok(
        &ctx,
        "trace_state_rollback",
        json!({"task_id": "TRA-MD", "checkpoint": "before-refactor"}),
    );
    assert_eq!(rolled["success"], json!(true));
    assert_eq!(rolled["version"], json!(5));
    assert_eq!(rolled["rolled_back_to"], json!("before-refactor"));
    assert_eq!(rolled["status"], json!("in_progress"));
    let after = ok(
        &ctx,
        "trace_state_get",
        json!({"task_id": "TRA-MD", "format": "json"}),
    );
    assert_eq!(
        after["working_context"]["modified_files"],
        json!(["src/lib.rs"])
    );
    assert_eq!(
        after.pointer("/blockers_and_dead_ends/dead_ends/0/approach"),
        None
    );

    // Rollback by numeric checkpoint id.
    let by_id = ok(
        &ctx,
        "trace_state_rollback",
        json!({"task_id": "TRA-MD", "checkpoint": cp_id.to_string(), "format": "json"}),
    );
    assert_eq!(by_id["status"], json!("in_progress"));

    // List states; not-found errors.
    let list = ok(&ctx, "trace_state_list", json!({"limit": 5}));
    assert_eq!(list["total"], json!(2));
    assert_eq!(list["states"][0]["taskId"].as_str().unwrap().len(), 6);
    let missing = err(&ctx, "trace_state_get", json!({"task_id": "NO-SUCH-TASK"}));
    assert_eq!(missing["error"]["code"], json!("not_found"));
    let missing_cp = err(
        &ctx,
        "trace_state_rollback",
        json!({"task_id": "TRA-MD", "checkpoint": "nope"}),
    );
    assert_eq!(missing_cp["error"]["code"], json!("not_found"));
}

// ── Knowledge / corpora ────────────────────────────────────────────────────

#[test]
fn corpus_lifecycle_and_prompt_only_query() {
    let ctx = setup();
    let empty = ok(&ctx, "list_corpora", json!({}));
    assert_contract_matches("f2_corpora_empty.json", &empty);

    let built = ok(
        &ctx,
        "build_corpus",
        json!({
            "name": "auth-slice",
            "scope": "project",
            "token_budget": 20000,
            "pack_strategy": "compact",
            "description": "Auth overview"
        }),
    );
    let saved = &built["saved"];
    assert_eq!(saved["name"], json!("auth-slice"));
    assert_eq!(saved["projectRoot"], json!(root_string(&ctx)));
    assert_eq!(saved["scope"], json!("project"));
    assert_eq!(saved["tokenBudget"], json!(20000));
    assert_eq!(saved["packStrategy"], json!("compact"));
    assert_eq!(saved["description"], json!("Auth overview"));
    assert!(saved["fileCount"].as_i64().unwrap() >= 1);
    assert!(saved["estimatedTokens"].as_i64().unwrap() > 0);
    assert!(saved["createdAt"].is_string());
    assert!(saved["updatedAt"].is_string());
    let manifest_path = ctx.data_dir.join("corpora/auth-slice.json");
    assert!(manifest_path.is_file());
    assert!(ctx.data_dir.join("corpora/auth-slice.pack.md").is_file());
    let manifest_raw = std::fs::read_to_string(&manifest_path).unwrap();
    assert!(manifest_raw.ends_with('\n'));
    let manifest_json: Value = serde_json::from_str(&manifest_raw).unwrap();
    assert_eq!(manifest_json["name"], json!("auth-slice"));

    // Duplicate without overwrite errors; overwrite succeeds.
    let dup = err(
        &ctx,
        "build_corpus",
        json!({"name": "auth-slice", "scope": "project"}),
    );
    assert_eq!(dup["error"]["code"], json!("invalid_input"));
    let overwritten = ok(
        &ctx,
        "build_corpus",
        json!({"name": "auth-slice", "scope": "module", "module_path": "src", "overwrite": true}),
    );
    assert_eq!(overwritten["saved"]["modulePath"], json!("src"));

    let listed = ok(&ctx, "list_corpora", json!({}));
    assert_eq!(listed["total"], json!(1));
    let item = &listed["corpora"][0];
    assert_eq!(item["name"], json!("auth-slice"));
    assert_eq!(item["scope"], json!("module"));
    assert_eq!(item["modulePath"], json!("src"));

    let prompt_only = ok(
        &ctx,
        "query_corpus",
        json!({
            "name": "auth-slice",
            "question": "How does login work?",
            "mode": "prompt-only"
        }),
    );
    let prompt = prompt_only["prompt"].as_str().unwrap();
    assert!(prompt.starts_with(
        "You are answering questions about a specific code corpus. Use ONLY the provided context"
    ));
    assert!(prompt.contains("--- BEGIN CORPUS auth-slice (project: "));
    assert!(prompt.contains("scope: module) ---"));
    assert!(prompt.ends_with("Question: How does login work?\n\nAnswer:"));
    assert_eq!(prompt_only["corpus"], json!("auth-slice"));
    assert!(prompt_only["approx_tokens"].as_i64().unwrap() > 0);

    let answer = err(
        &ctx,
        "query_corpus",
        json!({"name": "auth-slice", "question": "Why?"}),
    );
    assert_eq!(answer["error"]["code"], json!("unsupported"));

    let missing_query = err(
        &ctx,
        "query_corpus",
        json!({"name": "not-there", "question": "Why?", "mode": "prompt-only"}),
    );
    assert_eq!(missing_query["error"]["code"], json!("not_found"));

    let invalid_name = err(
        &ctx,
        "build_corpus",
        json!({"name": "../escape", "scope": "project"}),
    );
    assert_eq!(invalid_name["error"]["code"], json!("invalid_input"));
    let missing_module = err(
        &ctx,
        "build_corpus",
        json!({"name": "module-no-path", "scope": "module"}),
    );
    assert_eq!(missing_module["error"]["code"], json!("invalid_input"));

    let deleted = ok(&ctx, "delete_corpus", json!({"name": "auth-slice"}));
    assert_eq!(deleted, json!({"deleted": true, "name": "auth-slice"}));
    let deleted_again = ok(&ctx, "delete_corpus", json!({"name": "auth-slice"}));
    assert_eq!(
        deleted_again,
        json!({"deleted": false, "name": "auth-slice"})
    );
    let empty_again = ok(&ctx, "list_corpora", json!({}));
    assert_eq!(empty_again["total"], json!(0));
}

// ── Session indexing / search / wake-up ────────────────────────────────────

#[test]
fn index_sessions_search_sessions_and_session_contracts() {
    let ctx = setup();
    // Empty session search envelope.
    let empty_search = ok(&ctx, "search_sessions", json!({"query": "GraphQL"}));
    assert_contract_matches("f2_search_sessions_empty.json", &empty_search);

    write_file(
        ctx.tmp.path(),
        ".claw/sessions/sess-abc.jsonl",
        concat!(
            "{\"type\":\"message\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"message\":{\"role\":\"user\",\"content\":\"Please explain the GraphQL migration decision and why we moved off REST.\"}}\n",
            "{\"type\":\"message\",\"timestamp\":\"2026-01-01T00:00:01.000Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"We migrated to GraphQL because the schema gave clients typed access and reduced over-fetching across mobile surfaces.\"},{\"type\":\"tool_use\",\"input\":{\"file_path\":\"src/schema.ts\"}}]}}\n",
            "{\"type\":\"message\",\"timestamp\":\"2026-01-01T00:00:02.000Z\",\"message\":{\"role\":\"user\",\"content\":\"ok\"}}\n",
            "not json at all\n"
        ),
    );
    let indexed = ok(&ctx, "index_sessions", json!({}));
    assert_eq!(indexed["sessions_scanned"], json!(1));
    assert_eq!(indexed["sessions_indexed"], json!(1));
    assert_eq!(indexed["sessions_skipped"], json!(0));
    assert_eq!(indexed["chunks_added"], json!(2));
    assert_eq!(indexed["errors"], json!(0));
    assert!(indexed["duration_ms"].as_i64().unwrap() >= 0);

    // Skipped on the second pass unless force=true.
    let second = ok(&ctx, "index_sessions", json!({}));
    assert_eq!(second["sessions_scanned"], json!(1));
    assert_eq!(second["sessions_indexed"], json!(0));
    assert_eq!(second["sessions_skipped"], json!(1));
    let forced = ok(&ctx, "index_sessions", json!({"force": true}));
    assert_eq!(forced["sessions_indexed"], json!(1));
    assert_eq!(forced["chunks_added"], json!(0));

    let found = ok(&ctx, "search_sessions", json!({"query": "GraphQL"}));
    assert_eq!(found["total_results"], json!(2));
    assert_eq!(found["sessions_indexed"], json!(1));
    let result = found["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["role"] == "user")
        .unwrap();
    assert_eq!(result["session_id"], json!("sess-abc"));
    assert!(result["content"].as_str().unwrap().contains("GraphQL"));
    assert_eq!(result["timestamp"], json!("2026-01-01T00:00:00.000Z"));
    let tool_chunk = ok(&ctx, "search_sessions", json!({"query": "over-fetching"}));
    assert_eq!(tool_chunk["total_results"], json!(1));
    assert_eq!(tool_chunk["results"][0]["role"], json!("assistant"));
    assert_eq!(
        tool_chunk["results"][0]["referenced_files"],
        json!("src/schema.ts")
    );
    let none = ok(&ctx, "search_sessions", json!({"query": "zzzznotfound"}));
    assert_eq!(none["total_results"], json!(0));
    assert_eq!(none["sessions_indexed"], json!(1));

    // Decision stats reflects indexed sessions/chunks.
    let stats = ok(&ctx, "get_decision_stats", json!({}));
    assert_eq!(stats["sessions_indexed"], json!(1));
    assert_eq!(stats["content_chunks"], json!(2));

    // get_session_stats marks the unported session counters unavailable instead
    // of fabricating zeros; cumulative/report read real persisted savings.
    let stats_payload = ok(&ctx, "get_session_stats", json!({}));
    assert_eq!(stats_payload["session"]["unavailable"], json!(true));
    assert!(stats_payload["session"].get("total_calls").is_none());
    assert!(stats_payload.get("dedup_saved_tokens").is_none());
    assert!(stats_payload.get("cumulative").is_none());
    assert_eq!(stats_payload["report"]["enough_data"], json!(false));
    assert!(stats_payload["report"]["reason"]
        .as_str()
        .unwrap()
        .contains("Not enough measured calls yet"));
}

#[test]
fn wake_up_split_flat_and_memo_override() {
    let ctx = setup();
    let root = root_string(&ctx);
    let r1 = ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Always isolate database migrations",
            "content": "Schema migrations run in isolated transactions with a backup first.",
            "type": "convention",
            "git_branch": null
        }),
    );
    let r2 = ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Single writer owns the SQLite file",
            "content": "One writer process owns the SQLite database to keep WAL behaviour predictable.",
            "type": "architecture_decision",
            "git_branch": null
        }),
    );
    let r3 = ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Discovered trigram fallback works",
            "content": "Trigram indexing recovered typo-tolerant recall when FTS missed a query.",
            "type": "discovery",
            "git_branch": null
        }),
    );
    assert!(r1["added"]["id"].is_i64());
    assert!(r2["added"]["id"].is_i64());
    assert!(r3["added"]["id"].is_i64());

    let split = ok(&ctx, "get_wake_up", json!({}));
    assert_eq!(split["stable"]["project"]["root"], json!(root));
    assert_eq!(split["stable"]["project"]["name"], json!("repo"));
    assert_eq!(split["stable"]["conventions"].as_array().unwrap().len(), 1);
    assert_eq!(split["stable"]["architecture"].as_array().unwrap().len(), 1);
    assert_eq!(split["stable"]["stats"]["total_active"], json!(3));
    assert_eq!(split["stable"]["stats"]["total_decisions"], json!(3));
    assert_eq!(split["dynamic"]["in_progress"].as_array().unwrap().len(), 1);
    assert_eq!(
        split["dynamic"]["in_progress"][0]["title"],
        json!("Discovered trigram fallback works")
    );
    assert!(split["estimated_tokens"].as_i64().unwrap() > 0);
    assert_eq!(
        split["_cache_hint"]["inject_stable_into"],
        json!("system_prompt")
    );
    // Stable sections are not duplicated into dynamic.
    let dynamic_titles: Vec<&str> = split["dynamic"]["recent_decisions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["title"].as_str())
        .collect();
    assert!(!dynamic_titles.contains(&"Discovered trigram fallback works"));

    let flat = ok(&ctx, "get_wake_up", json!({"cache_split": false}));
    assert_eq!(flat["project"]["root"], json!(root));
    assert_eq!(flat["decisions"]["total_active"], json!(3));
    assert_eq!(flat["decisions"]["recent"].as_array().unwrap().len(), 3);
    assert_eq!(flat["memory"]["total_decisions"], json!(3));
    assert!(flat.get("stable").is_none());

    // Scope=project with no memo returns an empty object (null memo stripped).
    let no_memo = ok(&ctx, "get_wake_up", json!({"scope": "project"}));
    assert_eq!(no_memo, json!({}));

    // Seed a project memo and verify the stable region replaces conventions/architecture.
    {
        let conn = open_decisions(&ctx);
        conn.execute(
            "INSERT INTO project_memos (project_root, service_name, memo_md, version, model, \
             created_at, updated_at, last_decision_id, decisions_at_generation, \
             clusters_at_generation, estimated_tokens) \
             VALUES (?, NULL, '# Memo\nProject synthesis.', 1, 'test-model', \
             '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', 3, 3, 0, 30)",
            params![root],
        )
        .unwrap();
    }
    let with_memo = ok(&ctx, "get_wake_up", json!({}));
    assert_eq!(
        with_memo["stable"]["memo"]["memo_md"],
        json!("# Memo\nProject synthesis.")
    );
    assert_eq!(
        with_memo["stable"]["conventions"].as_array().unwrap().len(),
        0
    );
    assert_eq!(
        with_memo["stable"]["architecture"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let project_scope = ok(
        &ctx,
        "get_wake_up",
        json!({"scope": "project", "include_history": true}),
    );
    assert_eq!(
        project_scope["memo"]["memo_md"],
        json!("# Memo\nProject synthesis.")
    );
    let history = project_scope["history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["version"], json!(1));

    // Scope=resume uses sessions/<projectHash>.json.
    let sessions_dir = ctx.data_dir.join("sessions");
    std::fs::create_dir_all(&sessions_dir).unwrap();
    let hash = trace_core::project_hash(&root);
    let sessions = json!([
        {
            "session_id": "s-old",
            "project_root": root,
            "started_at": "2026-01-01T10:00:00.000Z",
            "ended_at": "2026-01-01T10:15:00.000Z",
            "total_calls": 12,
            "files_touched": ["src/auth.ts", "src/db.ts"],
            "top_tools": {"get_symbol": 5, "search": 4},
            "dead_ends": ["search legacyAuth"],
            "dedup_saved_tokens": 40
        },
        {
            "session_id": "s-new",
            "project_root": root,
            "started_at": "2026-01-02T10:00:00.000Z",
            "ended_at": "2026-01-02T10:30:00.000Z",
            "total_calls": 20,
            "files_touched": ["src/auth.ts", "src/theme.ts"],
            "top_tools": {"search": 10},
            "dead_ends": ["search legacyAuth", "search oldDb"],
            "dedup_saved_tokens": 60,
            "prefetch_boosts": [{"file": "src/db.ts", "frequency": 3}]
        }
    ]);
    std::fs::write(
        sessions_dir.join(format!("{hash}.json")),
        serde_json::to_string_pretty(&sessions).unwrap(),
    )
    .unwrap();
    let resume = ok(&ctx, "get_wake_up", json!({"scope": "resume"}));
    assert_eq!(resume["project"], json!("repo"));
    assert_eq!(resume["sessions_available"], json!(2));
    assert_eq!(resume["recent_sessions"].as_array().unwrap().len(), 2);
    assert_eq!(resume["recent_sessions"][1]["duration_min"], json!(30));
    assert_eq!(
        resume["hot_files"],
        json!([{"file": "src/auth.ts", "sessions": 2}])
    );
    assert_eq!(resume["persistent_dead_ends"], json!(["search legacyAuth"]));
    assert_eq!(
        resume["prefetch_candidates"],
        json!([{"file": "src/db.ts", "total_frequency": 3}])
    );
    assert_eq!(resume["active_decisions"].as_array().unwrap().len(), 3);
}

// ── Session analytics / savings / benchmark ────────────────────────────────

#[test]
fn analytics_savings_and_benchmark_shapes() {
    let ctx = setup();
    let analytics = ok(&ctx, "get_session_analytics", json!({"period": "all"}));
    assert_eq!(analytics["period"], json!("all"));
    assert_eq!(analytics["sessionsCount"], json!(0));
    assert_eq!(analytics["totals"]["inputTokens"], json!(0));
    assert_eq!(analytics["totals"]["toolCalls"], json!(0));
    assert_eq!(analytics["cacheHitRate"]["blended"], json!(0.0));
    assert_eq!(analytics["byToolServer"], json!({}));
    assert_eq!(analytics["topTools"], json!([]));
    assert_eq!(analytics["modelsUsed"], json!({}));
    assert!(analytics["_warnings"][0]
        .as_str()
        .unwrap()
        .contains("No session log files found"));
    assert_eq!(analytics["_ingestion"]["freshness"], json!("unknown"));

    let optimization = ok(&ctx, "get_optimization_report", json!({"period": "week"}));
    assert_eq!(optimization["period"], json!("week"));
    assert_eq!(optimization["currentUsage"]["totalTokens"], json!(0));
    assert_eq!(optimization["optimizations"], json!([]));
    assert_eq!(optimization["totalPotentialSavings"]["tokens"], json!(0));
    assert!(optimization.get("_warnings").is_some());

    let trends = ok(&ctx, "get_usage_trends", json!({"days": 7}));
    assert_eq!(trends["days"], json!(7));
    assert_eq!(trends["daily"], json!([]));
    assert_eq!(
        trends["totals"],
        json!({"sessions": 0, "tokens": 0, "cost_usd": 0.0, "tool_calls": 0})
    );
    assert_eq!(trends["_ingestion"]["stale"], json!(false));

    let savings = ok(&ctx, "get_real_savings", json!({"period": "month"}));
    assert_eq!(savings["period"], json!("month"));
    assert_eq!(savings["sessionsAnalyzed"], json!(0));
    assert_eq!(savings["fileReadsAnalyzed"], json!(0));
    assert_eq!(savings["filesInIndex"], json!(0));
    assert_eq!(savings["filesNotIndexed"], json!(0));
    assert_eq!(savings["byFile"], json!([]));
    assert_eq!(savings["byToolReplaced"], json!({}));
    assert_eq!(savings["summary"]["potentialSavingsTokens"], json!(0));
    assert!(savings.get("_warnings").is_some());

    // Telemetry / drift / tuning are explicit stubs; session journal/latency
    // ring and the bundle store are deferred with unsupported errors.
    let perf_session = err(&ctx, "analyze_perf", json!({}));
    assert_eq!(perf_session["error"]["code"], json!("unsupported"));
    let perf_sink = ok(&ctx, "analyze_perf", json!({"window": "24h"}));
    assert_eq!(perf_sink["source"], json!("persistent"));
    assert!(perf_sink["error"]
        .as_str()
        .unwrap()
        .contains("Persistent telemetry is disabled"));
    let tune = ok(&ctx, "tune_weights", json!({}));
    assert_eq!(tune["applied"], json!(false));
    assert!(tune["reason"]
        .as_str()
        .unwrap()
        .contains("Ranking ledger is disabled"));
    let drift = ok(&ctx, "check_embedding_drift", json!({}));
    assert_eq!(drift["status"], json!("no_provider"));
    let bundles = err(&ctx, "list_bundles", json!({}));
    assert_eq!(bundles["error"]["code"], json!("unsupported"));
    let bundle_search = err(&ctx, "search_bundles", json!({"query": "react"}));
    assert_eq!(bundle_search["error"]["code"], json!("unsupported"));

    // Benchmark JSON + markdown (deterministic seed, normalised project path).
    let mut benchmark = ok(&ctx, "benchmark_project", json!({"queries": 2, "seed": 42}));
    let root = root_string(&ctx);
    if let Some(obj) = benchmark.as_object_mut() {
        obj.insert("project".into(), json!("<ROOT>"));
    }
    assert_contract_matches("f2_benchmark.json", &benchmark);
    assert_eq!(benchmark["index_stats"]["files"], json!(8));
    let names: Vec<&str> = benchmark["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert!(names.contains(&"symbol_lookup"));
    assert!(names.contains(&"file_exploration"));
    assert!(names.contains(&"search"));
    assert!(names.contains(&"impact_analysis"));
    assert_eq!(benchmark["accuracy"]["chars_per_token"], json!(4.0));

    let markdown_value = ok(
        &ctx,
        "benchmark_project",
        json!({"queries": 2, "seed": 42, "format": "markdown"}),
    );
    let markdown = markdown_value
        .as_str()
        .unwrap_or_else(|| markdown_value["text"].as_str().unwrap_or(""))
        .replace(&root, "<ROOT>");
    assert!(markdown.starts_with("## trace-mcp Token Efficiency Benchmark"));
    assert!(markdown.contains("| symbol_lookup |"));
    assert!(markdown.contains("| **Total** |"));
    assert_contract_matches("f2_benchmark_markdown.json", &json!({"markdown": markdown}));
}

// ── Explicit deferrals ─────────────────────────────────────────────────────

#[test]
fn deferred_tools_return_explicit_unsupported() {
    let ctx = setup();
    let cases: Vec<(&str, Value)> = vec![
        ("mine_sessions", json!({})),
        ("build_decision_clusters", json!({})),
        ("get_startup_context_audit", json!({})),
        (
            "apply_startup_recommendations",
            json!({"requests": [{"kind": "unusedSkill", "target": "x"}]}),
        ),
        ("rollback_startup_recommendations", json!({})),
        ("get_coverage_report", json!({})),
        // load_tools is implemented by the WP-G session surface now.
        ("get_preset_info", json!({})),
        ("plan_turn", json!({"task": "add webhook"})),
        ("get_session_journal", json!({})),
        ("get_session_snapshot", json!({})),
        ("list_bundles", json!({})),
        ("search_bundles", json!({"query": "react"})),
    ];
    for (name, args) in cases {
        let payload = err(&ctx, name, args);
        assert_eq!(
            payload["error"]["code"],
            json!("unsupported"),
            "{name} should be explicitly unsupported: {payload}"
        );
    }
    // Validate input arguments are checked before the deferral where present.
    let bad_state = err(&ctx, "trace_state_init", json!({"task_id": "T"}));
    assert_eq!(bad_state["error"]["code"], json!("invalid_input"));
    let bad_bool = err(&ctx, "check_embedding_drift", json!({"capture": "yes"}));
    assert_eq!(bad_bool["error"]["code"], json!("invalid_input"));
    let bad_days = err(&ctx, "get_usage_trends", json!({"days": 0}));
    assert_eq!(bad_days["error"]["code"], json!("invalid_input"));
}

#[test]
fn legacy_decisions_db_is_migrated_on_open() {
    let ctx = setup();
    let data_dir = ctx.data_dir.clone();
    std::fs::create_dir_all(&data_dir).unwrap();
    {
        let conn = Connection::open(data_dir.join("decisions.db")).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE decisions (\
               id INTEGER PRIMARY KEY, title TEXT NOT NULL, content TEXT NOT NULL,\
               type TEXT NOT NULL, project_root TEXT NOT NULL, symbol_id TEXT,\
               file_path TEXT, tags TEXT, valid_from TEXT NOT NULL, valid_until TEXT,\
               session_id TEXT, source TEXT NOT NULL DEFAULT 'manual',\
               confidence REAL NOT NULL DEFAULT 1.0, created_at TEXT NOT NULL);\
             CREATE TABLE mined_sessions (\
               session_path TEXT PRIMARY KEY, mined_at TEXT NOT NULL,\
               decisions_found INTEGER NOT NULL DEFAULT 0);\
             INSERT INTO decisions (title, content, type, project_root, valid_from, source, confidence, created_at) \
             VALUES ('Legacy decision from older schema', 'Legacy content kept across migration', \
               'architecture_decision', '{}', '2025-01-01T00:00:00.000Z', 'manual', 1.0, \
               '2025-01-01T00:00:00.000Z');",
            root_string(&ctx)
        ))
        .unwrap();
    }
    let added = ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Fresh decision after migration",
            "content": "This row exercises the upgraded columns on the old database.",
            "type": "tech_choice",
            "git_branch": null
        }),
    );
    assert_eq!(
        added["added"]["title"],
        json!("Fresh decision after migration")
    );
    let queried = ok(
        &ctx,
        "query_decisions",
        json!({"verify": false, "limit": 10}),
    );
    assert_eq!(queried["total_results"], json!(2));
    let legacy = ok(&ctx, "get_decision", json!({"id": 1}));
    assert_eq!(
        legacy["decision"]["title"],
        json!("Legacy decision from older schema")
    );
    let conn = Connection::open(data_dir.join("decisions.db")).unwrap();
    let cols: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(decisions)").unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(1)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    for required in [
        "service_name",
        "git_branch",
        "review_status",
        "hit_count",
        "last_hit_at",
        "updated_at",
    ] {
        assert!(
            cols.iter().any(|c| c == required),
            "missing column {required}"
        );
    }
    let mined_cols: Vec<String> = {
        let mut stmt = conn.prepare("PRAGMA table_info(mined_sessions)").unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(1)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    for required in ["cursor_offset", "last_size", "last_modified_ms"] {
        assert!(
            mined_cols.iter().any(|c| c == required),
            "missing column {required}"
        );
    }
}

#[test]
fn wake_up_recent_pool_accounts_for_stable_rows() {
    let ctx = setup();
    ok(
        &ctx,
        "add_decision",
        json!({
            "title": "Older technology choice stays visible",
            "content": "This older non-convention decision must still surface in dynamic recent.",
            "type": "tech_choice",
            "git_branch": null
        }),
    );
    std::thread::sleep(std::time::Duration::from_millis(3));
    for i in 0..5 {
        ok(
            &ctx,
            "add_decision",
            json!({
                "title": format!("Convention {i} keeps modules small"),
                "content": "Keep modules small and focused with explicit interfaces.",
                "type": "convention",
                "git_branch": null
            }),
        );
        std::thread::sleep(std::time::Duration::from_millis(3));
        ok(
            &ctx,
            "add_decision",
            json!({
                "title": format!("Architecture {i} isolates writes"),
                "content": "A single component owns writes and exposes an internal API.",
                "type": "architecture_decision",
                "git_branch": null
            }),
        );
        std::thread::sleep(std::time::Duration::from_millis(3));
    }
    let split = ok(&ctx, "get_wake_up", json!({}));
    assert_eq!(split["stable"]["architecture"].as_array().unwrap().len(), 5);
    let recent = split["dynamic"]["recent_decisions"].as_array().unwrap();
    assert!(
        recent
            .iter()
            .any(|d| d["title"] == "Older technology choice stays visible"),
        "older non-stable decision should survive the larger wake-up pool: {recent:?}"
    );
}

#[test]
fn savings_report_prices_detected_model_and_falls_back() {
    let ctx = setup();
    std::fs::create_dir_all(&ctx.data_dir).unwrap();
    let savings = json!({
        "version": 1,
        "total_tokens_saved": 1_000_000,
        "total_raw_tokens": 2_000_000,
        "total_calls": 10,
        "sessions": 1,
        "first_session": "2026-01-01T00:00:00.000Z",
        "last_session": "2026-01-01T00:00:00.000Z",
        "measured": {
            "calls": 25,
            "tokens_saved": 1_000_000,
            "raw_tokens": 2_000_000,
            "actual_tokens": 1_000_000
        },
        "measured_daily": {},
        "per_project": {},
        "per_tool": {}
    });
    std::fs::write(
        ctx.data_dir.join("savings.json"),
        serde_json::to_string_pretty(&savings).unwrap(),
    )
    .unwrap();

    std::env::set_var("TRACE_SAVINGS_MODEL", "claude-haiku-4-5");
    let haiku = ok(&ctx, "get_session_stats", json!({}));
    let report = &haiku["report"];
    assert_eq!(report["price_model"], json!("claude-haiku-4-5"));
    assert_eq!(report["price_per_mtok_usd"], json!(1.0));
    assert_eq!(report["model_source"], json!("detected"));
    assert_eq!(report["usd_saved"], json!(1.0));

    std::env::set_var("TRACE_SAVINGS_MODEL", "gpt-4o-mini");
    let mini = ok(&ctx, "get_session_stats", json!({}));
    assert_eq!(mini["report"]["price_model"], json!("gpt-4o-mini"));
    assert_eq!(mini["report"]["price_per_mtok_usd"], json!(0.15));
    assert_eq!(mini["report"]["model_source"], json!("detected"));
    assert_eq!(mini["report"]["usd_saved"], json!(0.15));

    std::env::set_var("TRACE_SAVINGS_MODEL", "  mystery-model  ");
    let unknown = ok(&ctx, "get_session_stats", json!({}));
    let unknown_report = &unknown["report"];
    assert_eq!(unknown_report["price_model"], json!("claude-opus-5-5"));
    assert_eq!(unknown_report["price_per_mtok_usd"], json!(4.0));
    assert_eq!(unknown_report["model_source"], json!("reference"));
    assert_eq!(unknown_report["usd_saved"], json!(4.0));
    std::env::remove_var("TRACE_SAVINGS_MODEL");
}

// Reference contract files that are regenerated by UPDATE_CONTRACTS=1; keep a
// sanity assertion so a missing snapshot fails fast without hidden magic.
#[test]
fn f2_contract_files_exist() {
    for name in [
        "f2_tools.json",
        "f2_state_init.json",
        "f2_state_markdown.json",
        "f2_search_sessions_empty.json",
        "f2_corpora_empty.json",
        "f2_benchmark.json",
        "f2_benchmark_markdown.json",
    ] {
        let value = read_contract_json(name);
        assert!(value.is_object() || value.is_array() || value.is_string());
    }
}
