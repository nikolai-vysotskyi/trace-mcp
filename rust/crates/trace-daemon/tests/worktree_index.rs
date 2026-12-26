// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Worktree branch index + worktree REST API integration tests.
//! Uses real temporary git repositories and isolated daemon state dirs.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

use common::{project_query, urlencode, RunningDaemon};

fn git(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Init + commit the fixture checkout, add a linked worktree on branch
/// `feature`, and make two edits there: `src/app.ts` modified + `src/extra.ts`
/// untracked (so the delta has 2 files).
fn prepare_git_worktree(root: &Path, base: &Path) -> PathBuf {
    let wt = base.join("wt");
    git(root, &["init", "-q"]);
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "init"]);
    git(
        root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature",
            wt.to_string_lossy().as_ref(),
        ],
    );
    let app = wt.join("src/app.ts");
    let mut text = fs::read_to_string(&app).expect("read app.ts");
    text.push_str("\nexport function branchOnly(): number {\n  return 42;\n}\n");
    fs::write(&app, text).expect("write app.ts");
    fs::write(wt.join("src/extra.ts"), "export const extra = 1;\n").expect("write extra.ts");
    wt
}

fn tool_call(daemon: &RunningDaemon, session_id: &str, name: &str, args: Value) -> Value {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    let response =
        daemon.request_json_with_headers("POST", "/mcp", &[("mcp-session-id", session_id)], &body);
    assert_eq!(response.status, 200, "mcp call: {}", response.text());
    let value = response.json();
    let text = value["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("missing tool text: {value}"));
    serde_json::from_str(text).unwrap_or_else(|err| panic!("tool payload not JSON: {text} ({err})"))
}

fn init_worktree_session(daemon: &RunningDaemon, canonical: &str, wt: &str) -> String {
    let target = format!(
        "/mcp?project={}&worktree={}",
        urlencode(canonical),
        urlencode(wt)
    );
    let (response, session_id) = daemon.mcp_initialize(&target, &[], "worktree-test", "2025-03-26");
    assert_eq!(response.status, 200, "initialize: {}", response.text());
    session_id.expect("session id")
}

#[test]
fn worktree_api_and_branch_index_serving() {
    let mut worktree = PathBuf::new();
    let daemon = RunningDaemon::start_with(
        |config| {
            config.worktree_index.enabled = true;
            config.add_cwd_project = false;
        },
        |_data_dir, root, base| {
            worktree = prepare_git_worktree(root, base);
        },
    );
    let canonical = daemon.root_str();
    let wt = worktree.to_string_lossy().into_owned();
    daemon.register_ready(&canonical);

    // REST validation + non-worktree answer.
    let missing = daemon.request("GET", "/api/projects/worktree", &[], None);
    assert_eq!(missing.status, 400);
    assert_eq!(missing.json()["error"], "Missing ?project= query param");
    let main = daemon.request(
        "GET",
        &project_query("/api/projects/worktree", &canonical),
        &[],
        None,
    );
    assert_eq!(main.status, 200);
    assert_eq!(main.json()["is_linked_worktree"], false);

    // Delta before any branch copy exists: served from canonical.
    let before = daemon.request(
        "GET",
        &project_query("/api/projects/worktree", &wt),
        &[],
        None,
    );
    assert_eq!(before.status, 200, "{}", before.text());
    let before = before.json();
    assert_eq!(before["is_linked_worktree"], true);
    assert_eq!(before["served_from"], "canonical_index");
    assert_eq!(before["total"], 2);
    assert!(before["modified"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "src/app.ts"));
    assert!(before["untracked"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "src/extra.ts"));

    // Session serves index-scope tools from the branch copy; the edited file's
    // new symbol is visible and not flagged stale.
    let session = init_worktree_session(&daemon, &canonical, &wt);
    // `get_index_health` and `register_edit` are deferred by the default
    // (minimal) preset; load them explicitly so the branch route is exercised.
    let loaded = tool_call(
        &daemon,
        &session,
        "load_tools",
        json!({"tools": ["get_index_health", "register_edit"]}),
    );
    assert!(
        loaded.to_string().contains("get_index_health")
            && loaded.to_string().contains("register_edit"),
        "load_tools should load deferred branch-scope tools: {loaded}"
    );
    let outline = tool_call(
        &daemon,
        &session,
        "get_outline",
        json!({"path": "src/app.ts"}),
    );
    let outline_text = outline.to_string();
    assert!(
        outline_text.contains("branchOnly"),
        "branch index should contain the worktree edit: {outline_text}"
    );
    assert!(
        outline.get("stale_on_branch").is_none(),
        "up-to-date branch copy is not stale: {outline}"
    );

    let text_hits = tool_call(
        &daemon,
        &session,
        "search_text",
        json!({"query": "branchOnly"}),
    );
    let text_hits_text = text_hits.to_string();
    assert!(
        text_hits_text.contains("src/app.ts"),
        "search_text should be served from the branch copy: {text_hits_text}"
    );
    assert!(
        text_hits.get("stale_on_branch").is_none(),
        "up-to-date branch copy search is not stale: {text_hits}"
    );

    let health = tool_call(&daemon, &session, "get_index_health", json!({}));
    assert_eq!(
        health["worktree"]["served_from"], "branch_index",
        "{health}"
    );
    assert_eq!(
        health["worktree"]["branch_index"]["state"], "ready",
        "{health}"
    );

    // Batch calls index-scope tools on the branch copy, with per-subcall
    // worktree enrichment.
    let batch = tool_call(
        &daemon,
        &session,
        "batch",
        json!({"calls": [
            {"tool": "get_outline", "args": {"path": "src/app.ts"}},
            {"tool": "get_index_health", "args": {}}
        ]}),
    );
    let batch_outline = batch["batch_results"][0]["result"].to_string();
    assert!(
        batch_outline.contains("branchOnly"),
        "batch should serve the branch copy: {batch}"
    );
    assert_eq!(
        batch["batch_results"][1]["result"]["worktree"]["served_from"], "branch_index",
        "{batch}"
    );

    // Preset-deferred tools stay gated on the branch route (canonical
    // `tools/call` gating semantics), so the branch copy cannot bypass it.
    let disabled = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("mcp-session-id", &session)],
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {"name": "get_implementations", "arguments": {"name": "x"}}
        }),
    );
    assert_eq!(disabled.status, 200, "{}", disabled.text());
    let disabled = disabled.json();
    assert_eq!(disabled["result"]["isError"], true, "{disabled}");
    let disabled_text = disabled["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(
        disabled_text.contains("get_implementations") && disabled_text.contains("disabled"),
        "deferred tool must stay disabled: {disabled}"
    );

    // Routed write tools run only against the branch copy: the canonical DB's
    // last-index timestamp must not move.
    let canonical_db = trace_daemon::registry::db_path_for(&daemon.data_dir, &canonical);
    let canonical_indexed_at = |db: &Path| -> String {
        let conn =
            rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .expect("open canonical db");
        conn.query_row(
            "SELECT value FROM repo_metadata WHERE key = 'indexed_at_ms'",
            [],
            |row| row.get(0),
        )
        .unwrap_or_default()
    };
    let before_write = canonical_indexed_at(&canonical_db);
    std::thread::sleep(std::time::Duration::from_millis(5));
    let mut app_text = fs::read_to_string(worktree.join("src/app.ts")).expect("read app.ts");
    app_text.push_str("\nexport function routedWrite(): number {\n  return 9;\n}\n");
    fs::write(worktree.join("src/app.ts"), app_text).expect("write app.ts");
    let edited = tool_call(
        &daemon,
        &session,
        "register_edit",
        json!({"file_path": "src/app.ts"}),
    );
    assert_eq!(edited["status"], "reindexed", "{edited}");
    assert_eq!(
        canonical_indexed_at(&canonical_db),
        before_write,
        "register_edit must not index the canonical project"
    );
    let routed_outline = tool_call(
        &daemon,
        &session,
        "get_outline",
        json!({"path": "src/app.ts"}),
    );
    assert!(
        routed_outline.to_string().contains("routedWrite"),
        "branch copy should see the routed edit: {routed_outline}"
    );

    // Deferred write tools such as `reindex` are gated on direct tools/call
    // but remain dispatchable from batch, where they must also hit only the
    // branch copy.
    let reindex_disabled = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("mcp-session-id", &session)],
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {"name": "reindex", "arguments": {}}
        }),
    );
    assert_eq!(reindex_disabled.status, 200, "{}", reindex_disabled.text());
    let reindex_disabled = reindex_disabled.json();
    assert_eq!(
        reindex_disabled["result"]["isError"], true,
        "{reindex_disabled}"
    );
    let batch_reindex = tool_call(
        &daemon,
        &session,
        "batch",
        json!({"calls": [{"tool": "reindex", "args": {}}]}),
    );
    assert_eq!(
        batch_reindex["batch_results"][0]["result"]["status"], "completed",
        "{batch_reindex}"
    );
    assert_eq!(
        canonical_indexed_at(&canonical_db),
        before_write,
        "batch reindex must not index the canonical project"
    );

    // REST GET now reports the branch index summary.
    let ready = daemon
        .request(
            "GET",
            &project_query("/api/projects/worktree", &wt),
            &[],
            None,
        )
        .json();
    assert_eq!(ready["served_from"], "branch_index", "{ready}");
    assert_eq!(ready["branch_index"]["state"], "ready", "{ready}");

    // Snapshot files live under <data_dir>/index/worktrees.
    let snap_dir = daemon.data_dir.join("index").join("worktrees");
    let json_count = fs::read_dir(&snap_dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
                .count()
        })
        .unwrap_or(0);
    assert!(
        json_count >= 1,
        "expected snapshot sidecar in {}",
        snap_dir.display()
    );

    // An edit in the linked worktree routes into the branch index (204), not
    // the canonical project (which is not registered under the worktree path).
    let reindex = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"project": wt, "path": "src/app.ts"}),
    );
    assert_eq!(reindex.status, 204, "reindex-file: {}", reindex.text());

    // Canonical DB never gains the worktree-only file.
    let conn = rusqlite::Connection::open_with_flags(
        &canonical_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open canonical db");
    let extra: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM files WHERE path = 'src/extra.ts'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    assert_eq!(
        extra, 0,
        "canonical index must not contain worktree untracked file"
    );
    drop(conn);

    // DELETE drops copies for this worktree; relative/missing paths are 400.
    let del_rel = daemon.request(
        "DELETE",
        "/api/projects/worktree?project=relative/wt",
        &[],
        None,
    );
    assert_eq!(del_rel.status, 400);
    assert_eq!(
        del_rel.json()["error"],
        "Missing or relative ?project= query param"
    );
    let del = daemon.request(
        "DELETE",
        &project_query("/api/projects/worktree", &wt),
        &[],
        None,
    );
    assert_eq!(del.status, 200, "{}", del.text());
    assert!(
        del.json()["dropped"].as_u64().unwrap_or(0) >= 1,
        "{}",
        del.text()
    );
    let gone = daemon
        .request(
            "GET",
            &project_query("/api/projects/worktree", &wt),
            &[],
            None,
        )
        .json();
    assert_eq!(gone["served_from"], "canonical_index", "{gone}");
}

#[test]
fn worktree_canonical_fallback_marks_stale_when_delta_too_large() {
    let mut worktree = PathBuf::new();
    let daemon = RunningDaemon::start_with(
        |config| {
            config.worktree_index.enabled = true;
            config.worktree_index.max_delta_files = 1;
            config.add_cwd_project = false;
        },
        |_data_dir, root, base| {
            worktree = prepare_git_worktree(root, base);
        },
    );
    let canonical = daemon.root_str();
    let wt = worktree.to_string_lossy().into_owned();
    daemon.register_ready(&canonical);

    let session = init_worktree_session(&daemon, &canonical, &wt);
    // `get_index_health` is deferred by the default (minimal) preset; load it
    // explicitly so the branch route is exercised for it.
    let loaded = tool_call(
        &daemon,
        &session,
        "load_tools",
        json!({"tools": ["get_index_health"]}),
    );
    assert!(
        loaded.to_string().contains("get_index_health"),
        "load_tools should load get_index_health: {loaded}"
    );
    let outline = tool_call(
        &daemon,
        &session,
        "get_outline",
        json!({"path": "src/app.ts"}),
    );
    let text = outline.to_string();
    assert!(
        !text.contains("branchOnly"),
        "refused copy must serve the canonical version: {text}"
    );
    assert_eq!(
        outline["stale_on_branch"], true,
        "delta file must be flagged: {outline}"
    );
    let warnings = outline["_warnings"].as_array().cloned().unwrap_or_default();
    assert!(
        warnings.iter().any(|w| w
            .as_str()
            .is_some_and(|s| s.contains("changed on this branch"))),
        "expected stale warning: {outline}"
    );

    // Canonical fallback enrichment covers every index-scope tool (search_text
    // is not in the original 34-tool subset).
    let search = tool_call(
        &daemon,
        &session,
        "search_text",
        json!({"query": "Greeter"}),
    );
    let search_text = search.to_string();
    assert!(
        search_text.contains("stale_on_branch"),
        "fallback search_text must be flagged stale: {search}"
    );
    assert!(
        search_text.contains("changed on this branch"),
        "fallback search_text must carry the stale warning: {search}"
    );

    // No branch copy was built; REST reports canonical serving.
    let summary = daemon
        .request(
            "GET",
            &project_query("/api/projects/worktree", &wt),
            &[],
            None,
        )
        .json();
    assert_eq!(summary["served_from"], "canonical_index", "{summary}");
    assert_ne!(summary["branch_index"]["state"], "ready", "{summary}");

    // reindex-file routes to the manager and reports no_copy, not canonical.
    let reindex = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"project": wt, "path": "src/app.ts"}),
    );
    assert_eq!(reindex.status, 202, "reindex-file: {}", reindex.text());
    let body = reindex.json();
    assert_eq!(body["status"], "no_copy");
    assert_eq!(body["path"], "src/app.ts");
    assert!(body["reason"].as_str().is_some(), "{body}");

    // get_project_map surfaces the refusal instead of silently masquerading as fresh.
    let project_map = tool_call(
        &daemon,
        &session,
        "get_project_map",
        json!({"summary_only": true}),
    );
    assert_eq!(
        project_map["worktree"]["served_from"], "canonical_index",
        "project_map should expose canonical fallback: {project_map}"
    );
    assert_eq!(
        project_map["worktree"]["branch_index"]["last_error"], "delta_too_large",
        "project_map should expose delta_too_large reason: {project_map}"
    );
    let map_warnings = project_map["_warnings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        map_warnings
            .iter()
            .any(|w| w.as_str().is_some_and(|s| s.contains("delta_too_large"))),
        "project_map should warn on delta_too_large: {project_map}"
    );
}
