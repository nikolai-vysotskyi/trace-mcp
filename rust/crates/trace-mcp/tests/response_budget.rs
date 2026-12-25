// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Response-budget and natural-language recall regressions against the
//! reference app (Nokia 3310 Lite: 8 source files + README/package.json).
//!
//! The 5-call batch set below is the one used by the benchmark run. Its
//! production (Rust engine, pre-compaction) baseline was 39,391 characters
//! (~9,848 estimated tokens at 4 chars/token). The compact batch projection
//! keeps everything needed to edit a symbol — identity, name, outline
//! signature, line range, and source — and drops duplicated advisory metadata;
//! on the 5-call set that measures 21,670 chars (~45% smaller). Outline
//! signatures are not derivable from `symbolId` and are what an outline
//! ("signatures only, no bodies") exists to deliver, so they stay even though
//! the metadata-only projection was 19,354 chars (50.9% smaller).

use serde_json::{json, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;
use trace_testkit::TempDir;

/// Production baseline for the 5 `trace_batch` calls in the benchmark r1 run
/// (character count, `len(text)`), captured on the pre-compaction engine.
const BENCHMARK_BATCH_BASELINE_CHARS: usize = 39_391;

fn reference_server(tag: &str) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture(tag, "reference-app");
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    let server = Server::new(tmp.path(), tmp.db_path()).unwrap();
    (tmp, server)
}

fn call_tool_text(server: &Server, name: &str, args: Value) -> (bool, String) {
    let response = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }))
        .expect("tool response");
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tools/call text content")
        .to_string();
    (is_error, text)
}

fn call_tool_json(server: &Server, name: &str, args: Value) -> (bool, Value) {
    let (is_error, text) = call_tool_text(server, name, args);
    let payload: Value = serde_json::from_str(&text).expect("tool payload is JSON");
    (is_error, payload)
}

fn est_tokens(chars: usize) -> usize {
    chars.div_ceil(4)
}

/// The 5 top-level `batch` calls from the benchmark's reference run.
fn benchmark_batch_calls() -> Vec<Value> {
    vec![
        json!({"calls": [
            {"tool": "get_project_map", "args": {}},
            {"tool": "get_outline", "args": {"path": "index.html", "detail_level": "minimal"}}
        ]}),
        json!({"calls": [
            {"tool": "get_outline", "args": {"path": "src/main.js"}},
            {"tool": "get_outline", "args": {"path": "src/audio.js"}},
            {"tool": "get_outline", "args": {"path": "src/lcd.js"}},
            {"tool": "get_outline", "args": {"path": "src/input.js"}},
            {"tool": "get_outline", "args": {"path": "src/sms.js"}}
        ]}),
        json!({"calls": [
            {"tool": "get_symbol", "args": {"fqn": "drawSnake"}},
            {"tool": "get_symbol", "args": {"fqn": "drawSms"}},
            {"tool": "get_symbol", "args": {"fqn": "drawRingtone"}},
            {"tool": "get_symbol", "args": {"fqn": "renderPanel"}},
            {"tool": "get_symbol", "args": {"fqn": "setMode"}},
            {"tool": "get_symbol", "args": {"fqn": "handleAction"}},
            {"tool": "get_symbol", "args": {"fqn": "handleKey"}},
            {"tool": "get_symbol", "args": {"fqn": "frame"}},
            {"tool": "get_symbol", "args": {"fqn": "ensureSnakeLoop"}},
            {"tool": "get_symbol", "args": {"fqn": "stopSnakeLoop"}}
        ]}),
        json!({"calls": [
            {"tool": "get_symbol", "args": {"fqn": "src/audio.js::RINGTONES#variable"}},
            {"tool": "get_symbol", "args": {"fqn": "src/audio.js::RingtonePlayer::constructor#method"}},
            {"tool": "get_symbol", "args": {"fqn": "src/audio.js::RingtonePlayer::play#method"}},
            {"tool": "get_symbol", "args": {"fqn": "src/audio.js::RingtonePlayer::stop#method"}},
            {"tool": "get_symbol", "args": {"fqn": "src/audio.js::RingtonePlayer::#tone#method"}},
            {"tool": "get_symbol", "args": {"fqn": "src/audio.js::RingtonePlayer::#finish#method"}},
            {"tool": "get_symbol", "args": {"fqn": "describeRingtone"}},
            {"tool": "get_symbol", "args": {"fqn": "src/audio.js::RingtonePlayer::getRingtones#method"}}
        ]}),
        json!({"calls": [
            {"tool": "get_symbol", "args": {"fqn": "normalizeKey"}},
            {"tool": "get_symbol", "args": {"fqn": "bindInput"}}
        ]}),
    ]
}

#[test]
fn batch_navigation_payloads_preserve_edits_and_stay_under_budget() {
    let (tmp, server) = reference_server("budget-batch");
    let batch_calls = benchmark_batch_calls();
    assert_eq!(batch_calls.len(), 5);

    let mut per_call_chars = Vec::new();
    let mut total_chars = 0usize;

    for (call_idx, args) in batch_calls.iter().enumerate() {
        let (is_error, text) = call_tool_text(&server, "batch", args.clone());
        assert!(!is_error, "batch #{call_idx} failed: {text}");
        let chars = text.chars().count();
        per_call_chars.push(chars);
        total_chars += chars;

        let payload: Value = serde_json::from_str(&text).expect("batch payload is JSON");
        let results = payload["batch_results"].as_array().unwrap();
        assert_eq!(results.len(), args["calls"].as_array().unwrap().len());
        for entry in results {
            let tool = entry["tool"].as_str().unwrap();
            let result = entry
                .get("result")
                .unwrap_or_else(|| panic!("batch #{call_idx} {tool} returned error: {entry}"));
            match tool {
                "get_outline" => assert_compact_outline(&tmp, result),
                "get_symbol" => assert_compact_symbol(&tmp, result),
                // get_project_map is not part of the compacted navigation set.
                _ => {}
            }
        }
    }

    // Ceiling with headroom: outline signatures are retained (reviewer P2),
    // which puts the 5-call set at ~45% smaller than the pre-compaction
    // baseline. The metadata-only projection measured 19,354 chars (50.9%).
    assert!(
        total_chars <= 22_000,
        "batch set is {total_chars} chars ({} est tokens, per call {per_call_chars:?}); baseline is \
         {BENCHMARK_BATCH_BASELINE_CHARS} chars, need <= 22,000",
        est_tokens(total_chars),
    );
    assert!(
        est_tokens(total_chars) <= 5_500,
        "batch set estimate {} tokens should stay under 5,500",
        est_tokens(total_chars)
    );
    // Individual-call regression ceilings (measured with headroom).
    let caps = [900usize, 9_000, 7_800, 4_600, 1_100];
    for (idx, (chars, cap)) in per_call_chars.iter().zip(caps.iter()).enumerate() {
        assert!(
            chars <= cap,
            "batch #{idx} grew to {chars} chars (cap {cap})"
        );
    }
}

fn assert_compact_outline(tmp: &TempDir, payload: &Value) {
    assert!(payload.get("_meta").is_none(), "outline _meta: {payload}");
    assert!(
        payload.get("_freshness").is_none(),
        "outline _freshness: {payload}"
    );
    assert!(payload.get("_hints").is_none(), "outline _hints: {payload}");
    let path = payload["path"].as_str().expect("outline path");
    let lines = std::fs::read_to_string(tmp.join(path)).expect("outline file readable");
    let line_count = lines.lines().count();
    for row in payload["symbols"].as_array().expect("outline symbols") {
        // `detail_level: "minimal"` rows are `{ name, kind, line }` and pass
        // through the batch projection untouched.
        if row.get("symbolId").is_none() {
            assert!(row["name"].is_string(), "minimal row name: {row}");
            assert!(row["kind"].is_string(), "minimal row kind: {row}");
            assert!(row["line"].as_u64().is_some(), "minimal row line: {row}");
            assert!(row.get("fqn").is_none(), "minimal row fqn: {row}");
            continue;
        }
        let name = row["name"].as_str().expect("outline row name");
        assert!(!name.is_empty(), "row name: {row}");
        let start = row["lineStart"].as_u64().expect("lineStart") as usize;
        let end = row["lineEnd"].as_u64().expect("lineEnd") as usize;
        assert!(
            start >= 1 && start <= end && end <= line_count,
            "outline row {start}..={end} out of bounds for {path} ({line_count} lines): {row}"
        );
        // Drop fields are deliberately absent; `signature` is kept because it
        // is not encoded in `symbolId` and is what an outline is for.
        assert!(row.get("kind").is_none(), "row kind: {row}");
        assert!(row.get("fqn").is_none(), "row fqn: {row}");
        assert!(
            row["signature"].is_string(),
            "batch outline row lost signature: {row}"
        );
    }
}

fn assert_compact_symbol(tmp: &TempDir, payload: &Value) {
    assert!(payload.get("_meta").is_none(), "symbol _meta: {payload}");
    assert!(
        payload.get("_freshness").is_none(),
        "symbol _freshness: {payload}"
    );
    assert!(payload.get("_hints").is_none(), "symbol _hints: {payload}");
    assert!(!payload["name"].as_str().unwrap_or("").is_empty());
    assert!(
        payload.get("file").is_none(),
        "batch symbol file: {payload}"
    );
    let symbol_id = payload["symbol_id"].as_str().expect("symbol_id");
    let file = symbol_id
        .split("::")
        .next()
        .expect("file prefix in symbol_id");
    let start = payload["line_start"].as_u64().expect("line_start") as usize;
    let end = payload["line_end"].as_u64().expect("line_end") as usize;
    let source = payload["source"].as_str().expect("source");
    assert!(!source.is_empty(), "empty source for {symbol_id}");
    let content = std::fs::read_to_string(tmp.join(file)).expect("symbol file readable");
    let lines: Vec<&str> = content.lines().collect();
    assert!(
        start >= 1 && start <= end && end <= lines.len(),
        "line range {start}..={end} out of bounds for {file} ({} lines)",
        lines.len()
    );
    let expected = lines[start - 1..end].join("\n");
    assert_eq!(
        source.trim(),
        expected.trim(),
        "source slice must match file lines for {symbol_id}"
    );
    // Compact projection keeps only identity/name/range/source (+ flags);
    // `file` is the prefix of `symbol_id`.
    for key in payload.as_object().unwrap().keys() {
        assert!(
            matches!(
                key.as_str(),
                "symbol_id"
                    | "name"
                    | "line_start"
                    | "line_end"
                    | "source"
                    | "truncated"
                    | "git_mismatch"
                    | "_warnings"
                    | "stale_on_branch"
            ),
            "unexpected key {key} in batch get_symbol: {payload}"
        );
    }
}

#[test]
fn single_navigation_payloads_drop_advisory_metadata() {
    let (_tmp, server) = reference_server("budget-single");

    let (is_error, symbol) = call_tool_json(&server, "get_symbol", json!({"fqn": "Lcd"}));
    assert!(!is_error, "{symbol}");
    assert!(symbol["source"].as_str().is_some());
    assert!(symbol["line_start"].is_number());
    assert!(symbol["line_end"].is_number());
    assert_eq!(symbol["_meta"]["verdict"], "found");
    assert_eq!(symbol["_meta"]["reasons"], json!([]));
    assert!(symbol["_meta"]["coverage"].is_object());
    assert!(symbol.get("_hints").is_none(), "single get_symbol _hints");
    assert_eq!(symbol["_freshness"], "fresh");
    let symbol_chars = symbol.to_string().chars().count();
    assert!(
        symbol_chars <= 1_500,
        "single get_symbol payload grew to {symbol_chars} chars"
    );

    let (is_error, outline) =
        call_tool_json(&server, "get_outline", json!({"path": "src/main.js"}));
    assert!(!is_error, "{outline}");
    assert_eq!(outline["_meta"]["verdict"], "found");
    assert_eq!(outline["_meta"]["reasons"], json!([]));
    assert_eq!(outline["_freshness"], "fresh");
    for row in outline["symbols"].as_array().unwrap() {
        assert!(row["symbolId"].is_string());
        assert!(row["signature"].is_string());
        assert!(row.get("fqn").is_none(), "outline fqn: {row}");
    }
    let outline_chars = outline.to_string().chars().count();
    assert!(
        outline_chars <= 4_300,
        "single get_outline payload grew to {outline_chars} chars"
    );
}

#[test]
fn task_context_natural_language_pack_is_non_empty_and_budgeted() {
    let (tmp, server) = reference_server("task-ctx-budget");
    let prompt = "add difficulty levels to Snake game and save high score in localStorage";

    // JSON pack: the old exact-FTS seeding returned zero symbols for this
    // prompt (the FTS tokenizer keeps `SnakeGame` as one token, so quoted
    // `snake`/`game` never matched). It must now return a budgeted pack whose
    // primary section contains the task-relevant class.
    let (is_error, payload) = call_tool_json(
        &server,
        "get_task_context",
        json!({ "task": prompt, "token_budget": 8000 }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["intent"], "new_feature", "{payload}");
    assert_eq!(payload["truncated"], false, "{payload}");
    let total_tokens = payload["totalTokens"].as_i64().unwrap();
    assert!(
        total_tokens > 0 && total_tokens <= 8000,
        "totalTokens {total_tokens} out of budget: {payload}"
    );
    assert!(
        payload["seedCount"].as_i64().unwrap() >= 2,
        "expected FTS hit + overview supplement: {payload}"
    );
    let sections = payload["sections"].as_object().expect("sections");
    let primary = sections["primary"].as_array().expect("primary");
    let mentions_snake = |item: &Value| -> bool {
        item["name"]
            .as_str()
            .is_some_and(|n| n.to_ascii_lowercase().contains("snake"))
            || item["symbolId"]
                .as_str()
                .is_some_and(|id| id.contains("SnakeGame"))
    };
    assert!(
        primary.iter().any(mentions_snake),
        "no SnakeGame symbols in primary: {primary:?}"
    );
    let mut token_sum = 0;
    for (section_name, section) in sections {
        for item in section.as_array().unwrap() {
            let name = item["name"].as_str().unwrap();
            assert!(!name.is_empty(), "empty name in {section_name}");
            let file = item["filePath"].as_str().unwrap();
            assert!(
                tmp.join(file).exists(),
                "task context cites missing file {file}"
            );
            let content = item["content"].as_str().unwrap();
            assert!(!content.is_empty(), "empty content for {name}");
            let tokens = item["tokens"].as_u64().unwrap();
            assert!(tokens > 0, "zero token estimate for {name}");
            token_sum += tokens as i64;
        }
    }
    assert_eq!(
        total_tokens, token_sum,
        "totalTokens must match section sums"
    );
    assert!(
        !sections["dependencies"].as_array().unwrap().is_empty(),
        "expected graph-expanded dependencies: {payload}"
    );

    // Markdown pack: previously the markdown branch discarded `output` and
    // returned only the `# Task context: ...` header.
    let (is_error, md) = call_tool_json(
        &server,
        "get_task_context",
        json!({
            "task": prompt,
            "token_budget": 8000,
            "output_format": "markdown"
        }),
    );
    assert!(!is_error, "{md}");
    assert_eq!(md["format"], "markdown", "{md}");
    let content = md["content"].as_str().expect("markdown content");
    assert!(content.starts_with(&format!("# Task context: {prompt}")));
    assert!(content.contains("_Intent: new_feature_"), "{content}");
    assert!(content.contains("## Primary Symbols"), "{content}");
    assert!(content.contains("SnakeGame"), "{content}");
    assert!(content.contains("src/snake.js"), "{content}");
    assert!(content.contains("```javascript"), "{content}");
    assert!(
        content.len() > 2_000 && content.len() < 20_000,
        "markdown pack length unexpected: {}",
        content.len()
    );

    // Batch dispatch (the benchmark path) keeps the markdown pack intact.
    let (is_error, batch) = call_tool_json(
        &server,
        "batch",
        json!({ "calls": [{
            "tool": "get_task_context",
            "args": { "task": prompt, "output_format": "markdown", "token_budget": 8000 }
        }] }),
    );
    assert!(!is_error, "{batch}");
    let batched = &batch["batch_results"][0]["result"];
    assert_eq!(batched["format"], "markdown", "{batched}");
    let batched_content = batched["content"].as_str().expect("batched markdown");
    assert!(batched_content.contains("SnakeGame"), "{batched_content}");

    // Russian task text has no English symbol-name hits: the overview fallback
    // must still return a non-empty, budgeted pack.
    let (is_error, ru) = call_tool_json(
        &server,
        "get_task_context",
        json!({
            "task": "Добавь уровни сложности в Змейку и сохрани рекорд в localStorage",
            "token_budget": 4000
        }),
    );
    assert!(!is_error, "{ru}");
    let ru_tokens = ru["totalTokens"].as_i64().unwrap();
    assert!(
        ru_tokens > 0 && ru_tokens <= 4000,
        "Russian fallback tokens {ru_tokens}: {ru}"
    );
    let ru_primary = ru["sections"]["primary"].as_array().unwrap();
    assert!(!ru_primary.is_empty(), "empty Russian fallback: {ru}");
    assert!(
        ru_primary.iter().any(mentions_snake),
        "overview fallback missing SnakeGame: {ru_primary:?}"
    );

    // camelCase / snake_case query tokens match via prefix FTS.
    let (is_error, sym) = call_tool_json(
        &server,
        "get_task_context",
        json!({ "task": "SnakeGame handle_key save_score", "token_budget": 4000 }),
    );
    assert!(!is_error, "{sym}");
    let sym_items: Vec<&Value> = sym["sections"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(Value::as_array)
        .flatten()
        .collect();
    assert!(
        sym_items.iter().any(|item| mentions_snake(item)),
        "no SnakeGame symbols: {sym_items:?}"
    );
    assert!(
        sym_items.iter().any(|item| item["name"]
            .as_str()
            .is_some_and(|n| n.to_ascii_lowercase().starts_with("handle"))),
        "handle* not matched: {sym_items:?}"
    );
}

#[test]
fn natural_language_search_relaxes_to_or_prefix_and_reports_evidence() {
    let (_tmp, server) = reference_server("recall-fallback");

    // Regression: this query returned 0 symbols because the exact FTS path
    // AND-joins terms and the raw-text fallback matches the whole phrase.
    let (is_error, payload) = call_tool_json(
        &server,
        "search",
        json!({"query": "snake ringtone sound", "limit": 40}),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["search_mode"], "fts_relaxed", "{payload}");
    let items = payload["items"].as_array().expect("items");
    assert!(items.len() >= 3, "expected relaxed hits: {payload}");
    let names: Vec<&str> = items.iter().filter_map(|it| it["name"].as_str()).collect();
    for expected in ["SnakeGame", "RingtonePlayer", "RINGTONES"] {
        assert!(
            names.contains(&expected),
            "missing {expected} in relaxed hits: {names:?}"
        );
    }
    assert_eq!(payload["_meta"]["relaxed"]["strategy"], "or_prefix");
    assert_eq!(
        payload["_meta"]["relaxed"]["query"],
        "\"snake\"* OR \"ringtone\"* OR \"sound\"*"
    );

    // Exact single-term queries keep the precise FTS path and ranking.
    let (is_error, exact) = call_tool_json(&server, "search", json!({"query": "SnakeGame"}));
    assert!(!is_error, "{exact}");
    assert_eq!(exact["search_mode"], "fts", "{exact}");
    assert!(exact["_meta"].get("relaxed").is_none(), "{exact}");
    assert_eq!(exact["items"][0]["name"], "SnakeGame");

    // A query with no matching term still returns structured negative evidence
    // and tells the caller the relaxed pass was attempted.
    let (is_error, miss) =
        call_tool_json(&server, "search", json!({"query": "zzz_nonexistent_zzz"}));
    assert!(!is_error, "{miss}");
    assert!(miss["items"].as_array().unwrap().is_empty(), "{miss}");
    assert_eq!(miss["evidence"]["verdict"], "not_found");
    let suggestion = miss["evidence"]["suggestion"].as_str().unwrap();
    assert!(
        suggestion.contains("relaxed OR/prefix"),
        "suggestion: {suggestion}"
    );
    assert!(
        suggestion.contains("fuzzy=true"),
        "suggestion: {suggestion}"
    );
    assert!(
        suggestion.contains("search_text"),
        "suggestion: {suggestion}"
    );
}
