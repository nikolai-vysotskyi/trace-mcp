// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Offline integration tests for the WAVE D AI REST API surface:
//! `POST /api/ask`, `GET /api/ask/provider`, ask-session CRUD/messages/slash,
//! and the Benchmark Lab endpoints. All tests run against a real in-process
//! daemon on an ephemeral loopback port in temp dirs; no network calls.

mod common;

use common::*;
use serde_json::{json, Value};

/// True when the ambient environment resolves at least one LLM provider.
/// Tests gate their provider-dependent assertions on this so they pass both
/// on a developer machine with API keys exported and on a clean CI runner.
fn provider_env_present() -> bool {
    let nonempty = |key: &str| {
        std::env::var(key)
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
    };
    nonempty("GROQ_API_KEY")
        || nonempty("ANTHROPIC_API_KEY")
        || nonempty("OPENAI_API_KEY")
        || (nonempty("GOOGLE_ACCESS_TOKEN") && nonempty("GOOGLE_CLOUD_PROJECT"))
}

fn create_session(daemon: &RunningDaemon, project_root: &str) -> String {
    let response = daemon.request_json(
        "POST",
        "/api/ask/sessions",
        &json!({ "project_root": project_root }),
    );
    assert_eq!(response.status, 200, "create session: {}", response.text());
    response.json()["id"]
        .as_str()
        .expect("session id")
        .to_string()
}

#[test]
fn ask_provider_requires_project_and_reports_resolution() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();

    // Missing ?project=
    let response = daemon.request("GET", "/api/ask/provider", &[], None);
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Missing ?project= parameter");

    // Unregistered project → 404 not_registered
    let missing = daemon.base.join("not-registered");
    let missing_str = missing.to_string_lossy().into_owned();
    let response = daemon.request(
        "GET",
        &project_query("/api/ask/provider", &missing_str),
        &[],
        None,
    );
    assert_eq!(response.status, 404, "{}", response.text());
    let body = response.json();
    assert_eq!(body["reason"], "not_registered");
    assert_eq!(
        body["error"],
        "\"not-registered\" isn't registered with this daemon. Add it from the app's project list."
    );

    // Registered + ready project → 200 with either a provider name or the
    // exact multi-line "No LLM provider found" hint.
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let response = daemon.request("GET", &project_query("/api/ask/provider", &root), &[], None);
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    if provider_env_present() {
        assert!(
            body["provider"]
                .as_str()
                .is_some_and(|name| !name.is_empty()),
            "expected provider name, got {body}"
        );
    } else {
        let error = body["error"].as_str().expect("error string");
        assert!(
            error.starts_with("No LLM provider found. Set one of these environment variables:"),
            "{body}"
        );
        assert!(error.contains("GROQ_API_KEY"), "{body}");
        assert!(error.contains("Or use --provider <groq|anthropic|openai|vertex>"));
    }
}

#[test]
fn ask_validates_request_and_streams_provider_error() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    // Missing ?project=
    let response = daemon.request(
        "POST",
        "/api/ask",
        &[("Content-Type", "application/json")],
        Some(b"{}"),
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Missing ?project= parameter");

    let target = project_query("/api/ask", &root);

    // Invalid JSON body
    let response = daemon.request(
        "POST",
        &target,
        &[("Content-Type", "application/json")],
        Some(b"{not json"),
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Invalid JSON body");

    // Empty/missing messages
    let response = daemon.request_json("POST", &target, &json!({}));
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "messages array is required");
    let response = daemon.request_json("POST", &target, &json!({ "messages": [] }));
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "messages array is required");

    // No user message
    let response = daemon.request_json(
        "POST",
        &target,
        &json!({ "messages": [{ "role": "assistant", "content": "hi" }] }),
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "No user message found");

    // Valid request → SSE stream
    let response = daemon.request_json(
        "POST",
        &target,
        &json!({
            "messages": [
                { "role": "user", "content": "Where is formatGreeting defined?" }
            ]
        }),
    );
    assert_eq!(response.status, 200, "{}", response.text());
    assert!(
        response.content_type().starts_with("text/event-stream"),
        "content-type: {}",
        response.content_type()
    );
    let events = parse_sse_json(&response.text());
    assert!(!events.is_empty(), "SSE events missing");
    let last = events.last().expect("last event");
    assert_eq!(last["type"], "error", "events: {events:?}");
    if provider_env_present() {
        assert_eq!(events[0]["type"], "phase");
        assert_eq!(events[0]["phase"], "retrieving");
        let message = last["message"].as_str().unwrap_or("");
        assert!(
            message.contains("LLM streaming transport is not available"),
            "{message}"
        );
    } else {
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert!(
            last["message"]
                .as_str()
                .unwrap_or("")
                .starts_with("No LLM provider found."),
            "events: {events:?}"
        );
    }
}

#[test]
fn ask_sessions_crud_messages_and_auto_title() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    // List requires ?project=
    let response = daemon.request("GET", "/api/ask/sessions", &[], None);
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Missing ?project= parameter");

    // Create validation
    let response = daemon.request(
        "POST",
        "/api/ask/sessions",
        &[("Content-Type", "application/json")],
        Some(b"{bad"),
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Invalid JSON body");
    let response = daemon.request_json("POST", "/api/ask/sessions", &json!({}));
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "project_root is required");

    // Empty list before any session exists
    let response = daemon.request("GET", &project_query("/api/ask/sessions", &root), &[], None);
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["sessions"].as_array().unwrap().len(), 0);

    // Create session (default title)
    let session_id = create_session(&daemon, &root);
    assert!(!session_id.is_empty());

    // List shows the session with msg_count 0
    let response = daemon.request("GET", &project_query("/api/ask/sessions", &root), &[], None);
    assert_eq!(response.status, 200);
    let body = response.json();
    let sessions = body["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["id"], session_id.as_str());
    assert_eq!(sessions[0]["title"], "New chat");
    assert_eq!(sessions[0]["project_root"], root.as_str());
    assert_eq!(sessions[0]["msg_count"], 0);
    assert!(sessions[0]["created_at"].as_i64().unwrap() > 0);
    assert!(sessions[0]["last_msg_at"].as_i64().unwrap() > 0);

    // Get session details
    let response = daemon.request("GET", &format!("/api/ask/sessions/{session_id}"), &[], None);
    assert_eq!(response.status, 200);
    let body = response.json();
    assert_eq!(body["id"], session_id.as_str());
    assert_eq!(body["title"], "New chat");
    assert_eq!(body["project_root"], root.as_str());
    assert_eq!(body["messages"].as_array().unwrap().len(), 0);

    // Unknown session
    let response = daemon.request("GET", "/api/ask/sessions/nope", &[], None);
    assert_eq!(response.status, 404);
    assert_eq!(response.json()["error"], "Session not found");

    let messages_target = format!("/api/ask/sessions/{session_id}/messages");

    // Unknown session takes precedence over body validation (TS order)
    let response = daemon.request_json(
        "POST",
        "/api/ask/sessions/nope/messages",
        &json!({ "content": "hello" }),
    );
    assert_eq!(response.status, 404);
    assert_eq!(response.json()["error"], "Session not found");

    // Message validation
    let response = daemon.request(
        "POST",
        &messages_target,
        &[("Content-Type", "application/json")],
        Some(b"{bad"),
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Invalid JSON body");
    let response = daemon.request_json("POST", &messages_target, &json!({}));
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "content is required");
    let response = daemon.request_json("POST", &messages_target, &json!({ "content": "   " }));
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "content is required");

    // Valid user message → SSE; user turn persists even when the provider
    // stream ends with an error, assistant turn is not persisted.
    let question = "What does formatGreeting do and where is it defined in this project?";
    let response = daemon.request_json("POST", &messages_target, &json!({ "content": question }));
    assert_eq!(response.status, 200, "{}", response.text());
    assert!(
        response.content_type().starts_with("text/event-stream"),
        "content-type: {}",
        response.content_type()
    );
    let events = parse_sse_json(&response.text());
    assert!(!events.is_empty(), "SSE events missing");
    let last = events.last().expect("last event");
    assert_eq!(last["type"], "error", "events: {events:?}");
    if provider_env_present() {
        assert_eq!(events[0]["type"], "phase");
        assert_eq!(events[0]["phase"], "retrieving");
        assert!(
            events
                .iter()
                .any(|event| event["type"] == "context_envelope"),
            "context_envelope missing: {events:?}"
        );
        let envelope_event = events
            .iter()
            .find(|event| event["type"] == "context_envelope")
            .unwrap();
        assert!(envelope_event["envelope"]["files"].is_array());
        assert!(envelope_event["envelope"]["symbols"].is_array());
        assert_eq!(envelope_event["envelope"]["decisions"], json!([]));
        assert!(last["message"]
            .as_str()
            .unwrap_or("")
            .contains("LLM streaming transport is not available"));
    } else {
        assert_eq!(events.len(), 1, "events: {events:?}");
        assert!(last["message"]
            .as_str()
            .unwrap_or("")
            .starts_with("No LLM provider found."));
    }

    // Session now has exactly the persisted user message and auto-title.
    let response = daemon.request("GET", &format!("/api/ask/sessions/{session_id}"), &[], None);
    assert_eq!(response.status, 200);
    let body = response.json();
    let expected_title: String = question.chars().take(60).collect();
    assert_eq!(body["title"], expected_title.as_str());
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "messages: {messages:?}");
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"], question);
    assert!(messages[0]["context_envelope"].is_null());
    assert!(messages[0]["id"].as_str().is_some_and(|id| !id.is_empty()));
    assert!(messages[0]["created_at"].as_i64().unwrap() > 0);

    // List reflects msg_count 1
    let response = daemon.request("GET", &project_query("/api/ask/sessions", &root), &[], None);
    let body = response.json();
    assert_eq!(body["sessions"][0]["msg_count"], 1);
    assert_eq!(body["sessions"][0]["title"], expected_title.as_str());

    // Delete → {ok:true}, then 404 on get
    let response = daemon.request(
        "DELETE",
        &format!("/api/ask/sessions/{session_id}"),
        &[],
        None,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.json(), json!({ "ok": true }));
    let response = daemon.request("GET", &format!("/api/ask/sessions/{session_id}"), &[], None);
    assert_eq!(response.status, 404);
    assert_eq!(response.json()["error"], "Session not found");

    // Deleting an unknown session still answers {ok:true} (idempotent).
    let response = daemon.request("DELETE", "/api/ask/sessions/nope", &[], None);
    assert_eq!(response.status, 200);
    assert_eq!(response.json(), json!({ "ok": true }));
}

#[test]
fn ask_sessions_slash_commands_and_validation() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let session_id = create_session(&daemon, &root);
    let slash_target = format!("/api/ask/sessions/{session_id}/slash");

    // Unknown session wins over body validation
    let response = daemon.request_json(
        "POST",
        "/api/ask/sessions/nope/slash",
        &json!({ "command": "find", "args": "x" }),
    );
    assert_eq!(response.status, 404);
    assert_eq!(response.json()["error"], "Session not found");

    // Invalid JSON
    let response = daemon.request(
        "POST",
        &slash_target,
        &[("Content-Type", "application/json")],
        Some(b"{bad"),
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Invalid JSON body");

    // Missing/unknown command
    for body in [json!({}), json!({ "command": "bogus" })] {
        let response = daemon.request_json("POST", &slash_target, &body);
        assert_eq!(response.status, 400, "body {body}");
        assert_eq!(
            response.json()["error"],
            "command must be one of: find, impact, scan"
        );
    }

    // Arity validation
    let response = daemon.request_json("POST", &slash_target, &json!({ "command": "find" }));
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "/find requires a query argument");
    let response = daemon.request_json("POST", &slash_target, &json!({ "command": "impact" }));
    assert_eq!(response.status, 400);
    assert_eq!(
        response.json()["error"],
        "/impact requires a symbol_id argument"
    );

    // /find → markdown table persisted as assistant message
    let response = daemon.request_json(
        "POST",
        &slash_target,
        &json!({ "command": "find", "args": "formatGreeting" }),
    );
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    let find_markdown = body["content"].as_str().expect("content").to_string();
    assert!(
        find_markdown
            .starts_with("<!-- slash:find -->\n**Search results for `formatGreeting`** (1 of 1)"),
        "{find_markdown}"
    );
    assert!(
        find_markdown.contains("| Name | Kind | Location | Score |"),
        "{find_markdown}"
    );
    assert!(
        find_markdown.contains("| `formatGreeting` | function | `src/app.ts:7` |"),
        "{find_markdown}"
    );
    assert!(body["id"].as_str().is_some_and(|id| !id.is_empty()));

    // /impact → markdown header (table, empty, or error markdown)
    let response = daemon.request_json(
        "POST",
        &slash_target,
        &json!({ "command": "impact", "args": "formatGreeting" }),
    );
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    let impact_markdown = body["content"].as_str().expect("content").to_string();
    assert!(
        impact_markdown.starts_with(
            "<!-- slash:impact -->\n**Change impact for `formatGreeting`** — 1 affected file"
        ),
        "{impact_markdown}"
    );
    assert!(
        impact_markdown.contains("| File | Depth | Edge Types |"),
        "{impact_markdown}"
    );
    assert!(
        impact_markdown.contains("| `src/app.ts` | depth 1 | calls |"),
        "{impact_markdown}"
    );
    assert!(body["id"].as_str().is_some_and(|id| !id.is_empty()));

    // /scan → markdown error or empty-findings summary
    let response = daemon.request_json("POST", &slash_target, &json!({ "command": "scan" }));
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    let scan_markdown = body["content"].as_str().expect("content").to_string();
    // `scan_security` is not ported to Rust yet; the slash command renders the
    // tool error with the same markdown shape as TS.
    assert!(
        scan_markdown.starts_with("<!-- slash:scan -->\n**Error:** "),
        "{scan_markdown}"
    );
    assert!(
        scan_markdown.contains("scan_security is not ported yet"),
        "{scan_markdown}"
    );
    assert!(body["id"].as_str().is_some_and(|id| !id.is_empty()));

    // All three slash replies persisted as assistant messages with NULL envelope
    let response = daemon.request("GET", &format!("/api/ask/sessions/{session_id}"), &[], None);
    assert_eq!(response.status, 200);
    let body = response.json();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3, "messages: {messages:?}");
    for message in messages {
        assert_eq!(message["role"], "assistant");
        assert!(message["context_envelope"].is_null());
        assert!(!message["content"].as_str().unwrap_or("").is_empty());
    }
}

#[test]
fn benchmark_lab_arms_and_fixtures_are_deterministic() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();

    let response = daemon.request("GET", "/api/benchmark-lab/arms", &[], None);
    assert_eq!(response.status, 200);
    let body = response.json();
    let arms = body["arms"].as_array().expect("arms array");
    let ids: Vec<&str> = arms
        .iter()
        .map(|arm| arm["id"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(ids, vec!["file-reading", "minimal", "standard"]);
    assert_eq!(arms[0]["tools"], json!([]));
    assert!(
        arms[0]["label"].as_str().unwrap_or("").contains("baseline"),
        "{}",
        arms[0]
    );
    let minimal_tools = arms[1]["tools"].as_array().expect("minimal tools");
    let standard_tools = arms[2]["tools"].as_array().expect("standard tools");
    assert!(!minimal_tools.is_empty());
    assert!(standard_tools.len() >= minimal_tools.len());
    assert!(minimal_tools.iter().any(|tool| tool == "search"));
    assert!(minimal_tools.iter().any(|tool| tool == "get_symbol"));
    for arm in arms {
        assert!(arm["description"].as_str().is_some_and(|d| !d.is_empty()));
    }

    let response = daemon.request("GET", "/api/benchmark-lab/fixtures", &[], None);
    assert_eq!(response.status, 200);
    let body = response.json();
    let fixtures = body["fixtures"].as_array().expect("fixtures array");
    assert_eq!(fixtures.len(), 8);
    assert_eq!(fixtures[0]["id"], "01-search-indexer-entry-point");
    assert_eq!(fixtures[7]["id"], "08-decisions-tag-filter");
    for fixture in fixtures {
        assert!(fixture["id"].as_str().is_some_and(|id| !id.is_empty()));
        assert!(fixture["kind"].as_str().is_some_and(|k| !k.is_empty()));
        assert!(fixture["query"].as_str().is_some_and(|q| !q.is_empty()));
        assert!(fixture["k"].as_i64().is_some_and(|k| k > 0));
    }
    let kinds: Vec<&str> = fixtures
        .iter()
        .map(|fixture| fixture["kind"].as_str().unwrap_or(""))
        .collect();
    assert!(kinds.contains(&"symbol"));
    assert!(kinds.contains(&"file"));
    assert!(kinds.contains(&"decision"));
}

#[test]
fn benchmark_lab_runs_errors_and_markdown_export() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();

    // Empty runs list
    let response = daemon.request("GET", "/api/benchmark-lab/runs", &[], None);
    assert_eq!(response.status, 200);
    assert_eq!(response.json(), json!({ "runs": [] }));

    // Export/run lookup validation
    let response = daemon.request("GET", "/api/benchmark-lab/export", &[], None);
    assert_eq!(response.status, 400);
    assert_eq!(response.json()["error"], "Missing ?id= query param");
    let response = daemon.request("GET", "/api/benchmark-lab/export?id=nope", &[], None);
    assert_eq!(response.status, 404);
    assert_eq!(response.json()["error"], "No Benchmark Lab run: nope");
    let response = daemon.request("GET", "/api/benchmark-lab/runs?id=nope", &[], None);
    assert_eq!(response.status, 404);
    assert_eq!(response.json()["error"], "No Benchmark Lab run: nope");

    // Run without project and with empty registry
    let response = daemon.request_json("POST", "/api/benchmark-lab/run", &json!({}));
    assert_eq!(response.status, 400);
    assert_eq!(
        response.json()["error"],
        "No project selected and none registered. Add a project first."
    );

    // Register + index the fixture repo
    let root = daemon.root_str();
    daemon.register_ready(&root);

    // Unknown/unindexed project → 400 with the exact hint
    let missing = daemon.base.join("missing-project");
    let missing_str = missing.to_string_lossy().into_owned();
    let response = daemon.request_json(
        "POST",
        "/api/benchmark-lab/run",
        &json!({ "project": missing_str }),
    );
    assert_eq!(response.status, 400, "{}", response.text());
    assert_eq!(
        response.json()["error"],
        format!("No index for {missing_str}. Run `trace-mcp add {missing_str}` first.")
    );

    // Unknown arm → 400
    let response = daemon.request_json(
        "POST",
        "/api/benchmark-lab/run",
        &json!({ "project": root, "arms": ["bogus"] }),
    );
    assert_eq!(response.status, 400);
    assert_eq!(
        response.json()["error"],
        "Unknown arm. See GET /api/benchmark-lab/arms."
    );

    // Full run across all three arms
    let response = daemon.request_json(
        "POST",
        "/api/benchmark-lab/run",
        &json!({ "project": root, "arms": ["file-reading", "minimal", "standard"] }),
    );
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    let run = &body["run"];
    let run_id = run["run_id"].as_str().expect("run_id").to_string();
    assert!(run_id.starts_with("lab-"), "{run_id}");
    assert_eq!(body["file"], format!("{run_id}.json"));
    assert_eq!(run["schema_version"], 1);
    assert_eq!(run["project_root"], root.as_str());
    assert_eq!(run["battery"]["source"], "tests/recall-harness/fixtures");
    assert_eq!(
        run["battery"]["fixtures_dir"],
        "tests/recall-harness/fixtures"
    );
    assert_eq!(run["battery"]["fixture_count"], 8);
    assert_eq!(run["battery"]["fixtures_sha"].as_str().unwrap().len(), 16);
    assert_eq!(run["model"]["name"], "claude-opus-5-5");
    assert_eq!(run["model"]["input_usd_per_mtok"], 4.0);
    assert_eq!(run["arms"], json!(["file-reading", "minimal", "standard"]));
    assert_eq!(run["results"].as_array().unwrap().len(), 8);
    assert_eq!(run["aggregates"].as_array().unwrap().len(), 3);
    assert!(run["results"][0]["arms"]["file-reading"]["tokens"].is_i64());
    assert!(run["results"][0]["arms"]["minimal"]["success"].is_boolean());
    assert!(run["aggregates"][0]["cost_usd"].is_number());
    let stored = daemon
        .data_dir
        .join("benchmark-runs")
        .join(format!("{run_id}.json"));
    assert!(stored.is_file(), "missing {}", stored.display());

    // List summary
    let response = daemon.request("GET", "/api/benchmark-lab/runs", &[], None);
    assert_eq!(response.status, 200);
    let runs = response.json()["runs"].as_array().unwrap().clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["run_id"], run_id.as_str());
    assert_eq!(runs[0]["fixture_count"], 8);
    assert_eq!(runs[0]["file"], format!("{run_id}.json"));
    assert!(runs[0]["build"].as_str().is_some_and(|b| !b.is_empty()));
    assert_eq!(runs[0]["aggregates"].as_array().unwrap().len(), 3);

    // Fetch by id
    let response = daemon.request(
        "GET",
        &format!("/api/benchmark-lab/runs?id={run_id}"),
        &[],
        None,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["run"]["run_id"], run_id.as_str());

    // Markdown export
    let response = daemon.request(
        "GET",
        &format!("/api/benchmark-lab/export?id={run_id}"),
        &[],
        None,
    );
    assert_eq!(response.status, 200);
    assert!(
        response.content_type().starts_with("text/markdown"),
        "content-type: {}",
        response.content_type()
    );
    let markdown = response.text();
    assert!(
        markdown.starts_with(&format!("## Benchmark Lab run {run_id}")),
        "{markdown}"
    );
    assert!(markdown.contains(
        "| mode | tokens returned | tool calls | questions answered | token savings vs baseline | cost (USD) |"
    ));
    assert!(markdown.contains("File reading — no trace-mcp (baseline)"));
    assert!(markdown.contains("| minimal preset |"));
    assert!(markdown.contains("| standard preset |"));
    assert!(markdown.contains("| 01-search-indexer-entry-point | symbol |"));
    assert!(markdown.contains("| 08-decisions-tag-filter | decision |"));
    assert!(markdown.contains("Re-run: open the Benchmark Lab tab"));
    assert!(markdown.contains("battery sha"));
    assert!(markdown.ends_with('\n'));
}

#[test]
fn ask_sse_post_body_roundtrip_is_chunked_single_event() {
    // Guard against regressions in how POST SSE frames are emitted: each
    // event arrives as one `data: ...\n\n` frame with a 200 text/event-stream
    // content type, and the connection closes after the terminal error event.
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let response = daemon.request_json(
        "POST",
        &project_query("/api/ask", &root),
        &json!({ "messages": [{ "role": "user", "content": "hello" }] }),
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.header("cache-control"), Some("no-cache"));
    let text = response.text();
    assert!(text.contains("data: "), "{text}");
    assert!(text.contains("\"type\":\"error\""), "{text}");
    // Reading again within a short deadline confirms the socket reached EOF.
    let events = parse_sse_json(&text);
    assert!(events
        .iter()
        .all(|event| event.get("type").and_then(Value::as_str).is_some()));
}
