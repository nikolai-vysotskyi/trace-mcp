// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-G contract tests: MCP surface details (resources, prompts, instructions,
//! client profiles, presets/`load_tools`, TOON, annotations).

use std::collections::HashSet;

use serde_json::{json, Map, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::instructions::{
    self, build_instructions, detect_client_profile, get_client_profile, retarget_instructions,
    suppression_notice, AgentBehavior, Verbosity,
};
use trace_mcp::presets::{
    self, all_preset_tools, list_presets, preset_members, resolve_preset, ALWAYS_LOAD_TOOLS,
    NAVIGATION_PRIMITIVES, TOOL_PRESETS, UNGATED_META_TOOLS,
};
use trace_mcp::tools::family_analysis::tool_names as analysis_tool_names;
use trace_mcp::tools::family_core::TOOL_NAMES as CORE_TOOL_NAMES;
use trace_mcp::tools::family_framework::tool_names as framework_tool_names;
use trace_mcp::tools::family_memory::F2_TOOL_NAMES;
use trace_mcp::{annotations, prompts, resources, toon, Server, ServerOptions};
use trace_testkit::{assert_contract_matches, read_contract_json, TempDir};

fn base_options() -> ServerOptions {
    ServerOptions {
        preset: Some("minimal".to_string()),
        serve_full_surface: false,
        instructions_verbosity: Verbosity::Full,
        agent_behavior: AgentBehavior::Off,
        client_profile: None,
        include: Vec::new(),
        exclude: Vec::new(),
        detected_frameworks: "none".to_string(),
    }
}

fn has_null_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.iter().any(has_null_value),
        Value::Object(map) => map.values().any(has_null_value),
        _ => false,
    }
}

const NAV_TOOL_NAMES: [&str; 12] = [
    "get_outline",
    "get_symbol",
    "search",
    "get_related_symbols",
    "get_change_impact",
    "get_context_bundle",
    "get_task_context",
    "get_changed_symbols",
    "get_type_hierarchy",
    "get_implementations",
    "suggest_queries",
    "get_feature_context",
];

fn registered_names() -> Vec<&'static str> {
    let mut names = NAV_TOOL_NAMES.to_vec();
    names.extend(F2_TOOL_NAMES.iter().copied());
    names.extend(framework_tool_names());
    names.extend(CORE_TOOL_NAMES.iter().copied());
    for name in analysis_tool_names() {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.push("verify_patch");
    names
}

fn ungated_meta_names() -> Vec<&'static str> {
    F2_TOOL_NAMES
        .iter()
        .copied()
        .filter(|name| UNGATED_META_TOOLS.contains(name))
        .collect()
}

fn router_deferred_names() -> Vec<&'static str> {
    let router = resolve_preset("router").unwrap();
    registered_names()
        .into_iter()
        .filter(|name| !presets::tool_allowed(name, &router, &[], &[]))
        .collect()
}

fn indexed_fixture(tag: &str) -> TempDir {
    let tmp = TempDir::from_fixture(tag, "sample-repo");
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_indexed, 8);
    tmp
}

fn request(server: &Server, id: i64, method: &str, params: Value) -> Value {
    let mut msg = json!({ "jsonrpc": "2.0", "id": id, "method": method });
    if !params.is_null() {
        msg["params"] = params;
    }
    server
        .handle_message(&msg)
        .unwrap_or_else(|| panic!("expected a response for {method}"))
}

fn call_tool_raw(server: &Server, id: i64, name: &str, args: Value) -> (bool, String) {
    let response = request(
        server,
        id,
        "tools/call",
        json!({ "name": name, "arguments": args }),
    );
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tools/call text content")
        .to_string();
    (is_error, text)
}

fn call_tool_json(server: &Server, id: i64, name: &str, args: Value) -> (bool, Value) {
    let (is_error, text) = call_tool_raw(server, id, name, args);
    let payload: Value = if is_error && !text.starts_with('{') {
        json!({ "raw": text })
    } else {
        serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("tool payload not JSON ({e}): {text}"))
    };
    (is_error, payload)
}

fn replace_in_value(value: &mut Value, from: &str, to: &str) {
    match value {
        Value::String(s) => {
            if s.contains(from) {
                *s = s.replace(from, to);
            }
        }
        Value::Array(items) => {
            for item in items {
                replace_in_value(item, from, to);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                replace_in_value(item, from, to);
            }
        }
        _ => {}
    }
}

// ── Instructions / client profiles ───────────────────────────────────────

#[test]
fn instructions_match_golden_fixtures() {
    let fixture = read_contract_json("g_instructions.json");
    let chars = &fixture["chars"];
    let all = &fixture["all_surface"];

    let full_generic = build_instructions("none", Verbosity::Full, AgentBehavior::Off, &|_| true);
    assert_eq!(full_generic, all["full_generic"].as_str().unwrap());
    assert_eq!(
        full_generic.chars().count() as i64,
        chars["full_generic"].as_i64().unwrap()
    );
    assert_eq!(
        build_instructions("none", Verbosity::Full, AgentBehavior::Off, &|_| true),
        all["full_surface_full_verbosity"].as_str().unwrap()
    );

    let minimal_generic =
        build_instructions("none", Verbosity::Minimal, AgentBehavior::Off, &|_| true);
    assert_eq!(minimal_generic, all["minimal_generic"].as_str().unwrap());
    assert_eq!(
        minimal_generic.chars().count() as i64,
        chars["minimal_generic"].as_i64().unwrap()
    );

    assert_eq!(
        build_instructions("none", Verbosity::None, AgentBehavior::Off, &|_| true),
        all["none_generic"].as_str().unwrap()
    );
    assert_eq!(all["none_generic"].as_str().unwrap(), "");

    let full_strict = build_instructions("none", Verbosity::Full, AgentBehavior::Strict, &|_| true);
    assert_eq!(full_strict, all["full_strict"].as_str().unwrap());
    assert_eq!(
        full_strict.chars().count() as i64,
        chars["full_strict"].as_i64().unwrap()
    );

    let expected_minimal_behavior = "Agent Behavior:\n- Never fabricate file paths, symbols, APIs, signatures, or test output. Call `search` / `get_symbol` / run the command. \"I don't know, let me check\" beats a plausible guess.";
    let full_minimal_behavior =
        build_instructions("none", Verbosity::Full, AgentBehavior::Minimal, &|_| true);
    assert_eq!(
        full_minimal_behavior,
        format!("{full_generic}\n\n{expected_minimal_behavior}")
    );

    // Preset-surface-filtered instructions (golden-mcp-schemas.json).
    for preset in ["standard", "minimal", "router"] {
        let resolved = resolve_preset(preset).unwrap();
        let on_surface = |name: &str| presets::tool_allowed(name, &resolved, &[], &[]);
        let text = build_instructions("none", Verbosity::Full, AgentBehavior::Off, &on_surface);
        let expected = fixture["preset_surface"][preset].as_str().unwrap();
        assert_eq!(text, expected, "instructions mismatch for preset {preset}");
        assert_eq!(
            text.chars().count() as i64,
            chars[format!("preset_{preset}")].as_i64().unwrap()
        );
    }
    assert_eq!(
        all["minimal_surface_full_verbosity"],
        fixture["preset_surface"]["minimal"]
    );
}

#[test]
fn client_profiles_match_golden_and_retarget() {
    let profiles_fixture = read_contract_json("g_profiles.json");
    let expected_profiles = profiles_fixture["client_profiles"].as_object().unwrap();
    let ours: Vec<&str> = instructions::CLIENT_PROFILE_NAMES.to_vec();
    let expected_names: Vec<&str> = expected_profiles
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .into_iter()
        .collect();
    let mut expected_set: HashSet<&str> = expected_names.iter().copied().collect();
    assert_eq!(ours.len(), expected_set.len());
    for name in &ours {
        assert!(expected_set.remove(name), "missing expected profile {name}");
        let profile = get_client_profile(name).unwrap();
        let expected = &expected_profiles[*name];
        assert_eq!(profile.name, *name);
        let expected_suppress: Vec<String> = expected["suppress"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        let ours_suppress: Vec<String> =
            profile.suppress.iter().map(|v| (*v).to_string()).collect();
        assert_eq!(ours_suppress, expected_suppress, "suppress for {name}");
        let host = &expected["hostTools"];
        assert_eq!(profile.host_tools.rubric, host["rubric"].as_str().unwrap());
        assert_eq!(profile.host_tools.read, host["read"].as_str().unwrap());
        assert_eq!(profile.host_tools.grep, host["grep"].as_str().unwrap());
        assert_eq!(profile.host_tools.glob, host["glob"].as_str().unwrap());
        assert_eq!(profile.host_tools.edit, host["edit"].as_str().unwrap());
    }
    assert!(expected_set.is_empty());

    // Detection rules from the artifact.
    let cases = [
        (Some("claude-code"), "claude-code"),
        (Some("Claude Code"), "claude-code"),
        (Some("claude-ai"), "generic"),
        (Some("codex"), "codex"),
        (Some("cursor"), "cursor"),
        (Some("visual-studio-code"), "vscode"),
        (Some("vscode"), "vscode"),
        (Some("copilot"), "vscode"),
        (Some("opencode"), "opencode"),
        (Some("open-code"), "opencode"),
        (Some("antigravity"), "antigravity"),
        (Some("golden-wire-capture"), "generic"),
        (None, "generic"),
    ];
    for (client, expected) in cases {
        assert_eq!(detect_client_profile(client), expected, "client {client:?}");
    }

    let retarget_fixture = read_contract_json("g_profile_retarget.json");
    let instr = read_contract_json("g_instructions.json");
    let full_generic = instr["all_surface"]["full_generic"].as_str().unwrap();
    let minimal_generic = instr["all_surface"]["minimal_generic"].as_str().unwrap();
    for name in &instructions::CLIENT_PROFILE_NAMES {
        let profile = get_client_profile(name).unwrap();
        assert_eq!(
            retarget_instructions(full_generic, &profile),
            retarget_fixture["full_generic"][*name].as_str().unwrap(),
            "full retarget {name}"
        );
        assert_eq!(
            retarget_instructions(minimal_generic, &profile),
            retarget_fixture["minimal_generic"][*name].as_str().unwrap(),
            "minimal retarget {name}"
        );
        let hidden: Vec<&str> = profile.suppress.clone();
        assert_eq!(
            suppression_notice(&profile, &hidden),
            retarget_fixture["notices"][*name].as_str().unwrap(),
            "notice {name}"
        );
    }
}

#[test]
fn preset_registry_matches_golden_fixture() {
    let fixture = read_contract_json("g_presets.json");
    let expected_names: Vec<&str> = fixture["preset_names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let ours_names: Vec<&str> = TOOL_PRESETS.iter().map(|(name, _)| *name).collect();
    assert_eq!(ours_names, expected_names);

    let counts = list_presets();
    for (name, expected) in fixture["presets"].as_object().unwrap() {
        if expected["resolved_members"] == "all" {
            assert_eq!(resolve_preset(name), Some(presets::ResolvedPreset::All));
            assert!(preset_members(name).is_none());
            let entry = counts.iter().find(|(n, _)| *n == name).unwrap();
            assert_eq!(entry.1, None);
        } else {
            let expected_members: Vec<&str> = expected["resolved_members"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let ours = preset_members(name).unwrap_or_else(|| panic!("missing preset {name}"));
            assert_eq!(ours, expected_members.as_slice(), "members for {name}");
            assert_eq!(
                ours.len() as i64,
                expected["resolved_count"].as_i64().unwrap()
            );
            assert_eq!(
                ours.len() as i64,
                expected["raw_tool_count"].as_i64().unwrap()
            );
            let resolved = resolve_preset(name).unwrap();
            for member in &expected_members {
                assert!(resolved.contains(member), "{name} missing {member}");
            }
        }
    }

    let expected_always: Vec<&str> = fixture["always_load_tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(ALWAYS_LOAD_TOOLS.to_vec(), expected_always);
    let expected_ungated: Vec<&str> = fixture["ungated_meta_tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(UNGATED_META_TOOLS.to_vec(), expected_ungated);
    let expected_floor: Vec<&str> = fixture["navigation_lookup_floor"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(NAVIGATION_PRIMITIVES.to_vec(), expected_floor);
    assert_eq!(
        presets::DEFAULT_PRESET,
        fixture["default_preset"].as_str().unwrap()
    );
    assert_eq!(
        presets::resolve_session_preset(Some("definitely-not-a-preset")).1,
        resolve_preset("minimal").unwrap()
    );
    assert!(all_preset_tools().contains("get_task_context"));
}

#[test]
fn project_map_filters_detected_versions_and_counts_peer_dependencies() {
    let tmp = TempDir::new("wp-g-package-json");
    std::fs::write(
        tmp.path().join("package.json"),
        r#"{
          "engines": { "node": ">=22", "npm": ">=10", "deno": "2" },
          "dependencies": { "react": "18.2.0", "left-pad": "1.3.0" },
          "devDependencies": { "typescript": "5.5.0", "vitest": "2.0.0" },
          "peerDependencies": { "react": "18.2.0", "react-dom": "18.2.0" }
        }"#,
    )
    .unwrap();
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();
    let map = resources::project_map(&server.context().store, tmp.path()).unwrap();
    let detected = map["detectedVersions"].as_array().unwrap();
    let runtimes: Vec<&str> = detected
        .iter()
        .map(|v| v["runtime"].as_str().unwrap())
        .collect();
    assert_eq!(
        runtimes,
        vec!["node", "npm", "typescript", "vitest", "react", "react"]
    );
    let sources: Vec<&str> = detected
        .iter()
        .map(|v| v["source"].as_str().unwrap())
        .collect();
    assert_eq!(
        sources,
        vec![
            "package.json#engines.node",
            "package.json#engines.npm",
            "package.json#typescript",
            "package.json#vitest",
            "package.json#react",
            "package.json#react-dom",
        ]
    );
    // Non-notable deps and unlisted engines are not advertised as runtimes.
    let text = map.to_string();
    assert!(!text.contains("left-pad"));
    assert!(!text.contains("deno"));
    assert_eq!(
        map["dependencySummary"],
        json!({ "total": 5, "dev": 2, "byEcosystem": { "npm": 5 } })
    );
}

#[test]
fn project_health_counts_symbol_embeddings() {
    let tmp = indexed_fixture("wp-g-health-embeddings");
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();
    let store = &server.context().store;
    store
        .connection()
        .execute(
            "INSERT INTO symbol_embeddings (symbol_id, embedding) SELECT id, X'00' FROM symbols LIMIT 10",
            [],
        )
        .unwrap();
    let db_path = tmp.db_path().to_string_lossy().to_string();
    let result = resources::read_resource(
        store,
        &server.context().project_root,
        &db_path,
        "project://health",
        "2026-12-22T13:53:58.000Z",
    )
    .unwrap();
    let health: Value =
        serde_json::from_str(result["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(health["embedding"]["totalSymbols"], 42);
    assert_eq!(health["embedding"]["embedded"], 10);
    assert_eq!(health["embedding"]["queued"], 32);
    assert_eq!(health["embedding"]["coveragePct"], 24);
    assert_eq!(health["embedding"]["enabled"], false);
    assert!(health["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("10/42 symbols have vectors")));
}

#[test]
fn pre_merge_does_not_warn_from_unrelated_project_hotspots() {
    let tmp = indexed_fixture("wp-g-pre-merge");
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();
    server
        .context()
        .store
        .connection()
        .execute("UPDATE symbols SET cyclomatic = 50", [])
        .unwrap();
    let result = prompts::get_prompt(
        "pre-merge",
        &json!({ "branch": "feature/x", "base": "main" }),
        &server.context().store,
        &server.context().project_root,
    )
    .unwrap();
    let text = result["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(!text.contains("High Blast Radius"), "{text}");
    assert!(text.contains("## Checklist"));
}

#[test]
fn annotations_match_golden_fixture_for_every_tool() {
    let fixture = read_contract_json("g_annotations.json");
    let annotations = fixture["annotations"].as_object().unwrap();
    assert_eq!(
        annotations.len() as i64,
        fixture["tool_count"].as_i64().unwrap()
    );
    for (name, expected) in annotations {
        assert_eq!(
            annotations::annotations_for(name),
            *expected,
            "annotations mismatch for {name}"
        );
    }
    let mut ours_always: Vec<String> = ALWAYS_LOAD_TOOLS.iter().map(|v| (*v).to_string()).collect();
    ours_always.sort();
    let expected_always: Vec<String> = fixture["always_load"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(ours_always, expected_always);
}

// ── Resources / prompts ──────────────────────────────────────────────────

#[test]
fn resource_and_prompt_registrations_match_contracts() {
    assert_eq!(
        resources::list_resources(),
        read_contract_json("g_resources_list.json")
    );
    assert_eq!(
        resources::list_resource_templates(),
        read_contract_json("g_resource_templates_list.json")
    );
    assert_eq!(
        prompts::list_prompts(),
        read_contract_json("g_prompts_list.json")
    );
}

#[test]
fn resources_read_contract_on_fixture() {
    let tmp = indexed_fixture("wp-g-resources");
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();
    let store = &server.context().store;
    let root = &server.context().project_root;
    let db_path = tmp.db_path().to_string_lossy().to_string();
    let now = "2026-12-22T13:53:58.000Z";

    let mut reads = Map::new();
    for descriptor in &resources::STATIC_RESOURCES {
        let result = resources::read_resource(store, root, &db_path, descriptor.uri, now).unwrap();
        reads.insert(descriptor.uri.to_string(), result);
    }
    let template =
        resources::read_resource(store, root, &db_path, "trace://state/demo-task", now).unwrap();
    reads.insert("trace://state/demo-task".to_string(), template);
    let mut snapshot = Value::Object(reads.clone());
    replace_in_value(&mut snapshot, &root.to_string_lossy(), "<PROJECT_ROOT>");
    replace_in_value(&mut snapshot, &db_path, "<DB_PATH>");
    assert_contract_matches("g_resource_reads.json", &snapshot);

    // Spot-check payload semantics on the indexed fixture.
    let map: Value = serde_json::from_str(
        reads["project://map"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(map["stats"]["totalFiles"], 8);
    assert_eq!(map["stats"]["totalSymbols"], 42);
    assert_eq!(map["stats"]["totalEdges"], 19);
    assert_eq!(map["frameworks"], json!([]));
    assert!(!map["languages"].as_array().unwrap().is_empty());

    let health: Value = serde_json::from_str(
        reads["project://health"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(health["status"], "ok");
    assert_eq!(health["schemaVersion"], 38);
    assert_eq!(health["embedding"]["enabled"], false);
    assert!(health["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("Semantic search is disabled")));

    let insights: Value = serde_json::from_str(
        reads["project://insights"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(insights["generated_at"], now);
    assert_eq!(
        insights["totals"],
        json!({"files": 8, "symbols": 42, "edges": 19})
    );
    assert!(insights["markdown"]
        .as_str()
        .unwrap()
        .starts_with("# Project insights — 2026-12-22T13:53:58.000Z"));

    let communities: Value = serde_json::from_str(
        reads["project://communities"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(communities["communities"], json!([]));
    assert_eq!(communities["resolution"], 1);

    let dead: Value = serde_json::from_str(
        reads["project://dead-code"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        dead["_methodology"]["algorithm"],
        "multi_signal_export_analysis"
    );
    assert!(!dead.to_string().contains("Symbols flagged dead"));
    // The resource is wired to the real multi-signal analysis: the fixture
    // repo has exported symbols and dead candidates above threshold 0.5.
    assert_eq!(dead["threshold"], 0.5);
    assert_eq!(dead["total_exports"], 18);
    assert!(dead["total_dead"].as_i64().unwrap() > 0);
    assert!(!dead["dead_symbols"].as_array().unwrap().is_empty());
    // TS `j()` drops nulls and the resource skips the tool-only fields.
    for key in ["file_pattern", "hint", "evidence", "truncated"] {
        assert!(
            dead.get(key).is_none(),
            "project://dead-code must not emit {key}: {dead}"
        );
    }
    assert!(
        !has_null_value(&dead),
        "null key leaked into dead-code: {dead}"
    );

    let untested: Value = serde_json::from_str(
        reads["project://untested"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(untested["exports"]["total_exports"], 18);
    assert!(untested["exports"]["total_dead"].as_i64().unwrap() > 0);
    assert_eq!(untested["untested"]["total_exports"], 18);
    assert!(untested["untested"]["total_untested"].as_i64().unwrap() > 0);
    assert!(untested["untested"]["untested"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item.get("line").is_some() && item.get("signature").is_some()));
    assert!(untested["exports"].get("file_pattern").is_none());
    assert!(untested["exports"].get("evidence").is_none());
    assert!(untested["untested"].get("file_pattern").is_none());
    assert!(
        !has_null_value(&untested),
        "null key leaked into untested: {untested}"
    );

    let surprises: Value = serde_json::from_str(
        reads["project://surprises"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        surprises["unavailable"],
        "detect_communities has not been run. Run it first to populate the community index."
    );

    assert_eq!(
        reads["trace://state/demo-task"]["contents"][0]["mimeType"],
        "text/markdown"
    );
    assert_eq!(
        reads["trace://state/demo-task"]["contents"][0]["text"],
        "# State: demo-task (not initialized)\nUse `trace_state_init` to start tracking state."
    );

    let err =
        resources::read_resource(store, root, &db_path, "project://missing", now).unwrap_err();
    assert!(err
        .to_string()
        .contains("Resource project://missing not found"));
}

#[test]
fn dead_code_resources_strip_tool_only_and_null_keys_on_zero_dead() {
    let tmp = TempDir::new("wp-g-zero-dead");
    let store = trace_store::Store::open_in_memory().unwrap();

    let dead = resources::project_dead_code(&store, tmp.path()).unwrap();
    assert_eq!(dead["total_dead"], 0);
    assert_eq!(dead["total_exports"], 0);
    assert_eq!(dead["dead_symbols"], json!([]));
    for key in ["file_pattern", "truncated", "hint", "evidence"] {
        assert!(
            dead.get(key).is_none(),
            "zero-dead project://dead-code must not emit {key}: {dead}"
        );
    }
    assert!(!has_null_value(&dead), "null key leaked: {dead}");

    let exports = resources::project_untested(&store).unwrap();
    assert_eq!(exports["exports"]["total_dead"], 0);
    assert_eq!(exports["untested"]["total_untested"], 0);
    for key in ["file_pattern", "evidence"] {
        assert!(exports["exports"].get(key).is_none());
    }
    assert!(exports["untested"].get("file_pattern").is_none());
    assert!(!has_null_value(&exports), "null key leaked: {exports}");
}

#[test]
fn prompts_get_contract_on_fixture() {
    let tmp = indexed_fixture("wp-g-prompts");
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();
    let store = &server.context().store;
    let root = &server.context().project_root;

    let cases: Vec<(&str, Value)> = vec![
        (
            "review",
            json!({ "branch": "feature/discounts", "base": "main" }),
        ),
        ("onboard", json!({})),
        (
            "debug",
            json!({ "description": "login authentication", "endpoint": "/login" }),
        ),
        ("architecture", json!({})),
        ("pre-merge", json!({ "branch": "feature/x" })),
        (
            "state",
            json!({ "goal": "Fix the flaky indexer test", "steps": "reproduce, isolate, fix" }),
        ),
        (
            "state",
            json!({ "goal": "handle \"quoted\" input", "task_id": "t1" }),
        ),
    ];
    let mut results = Map::new();
    for (name, args) in &cases {
        let result = prompts::get_prompt(name, args, store, root).unwrap();
        results.insert(format!("{name}:{args}"), result);
    }
    assert_contract_matches("g_prompts_get.json", &Value::Object(results.clone()));

    let review = &results[&format!("review:{}", cases[0].1)];
    let review_text = review["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(review_text.contains("# PR Review: feature/discounts vs main"));
    assert!(review_text.contains("Could not determine changed files via git diff."));
    assert_eq!(review["messages"][0]["role"], "user");
    assert_eq!(review["messages"][0]["content"]["type"], "text");

    let state = &results[&format!("state:{}", cases[5].1)];
    let state_text = state["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(state_text.contains("# SKILL.state Execution Protocol"));
    assert!(state_text.contains("tool: \"trace_state_init\""));
    assert!(state_text.contains("initial_plan: [\"reproduce\",\"isolate\",\"fix\"]"));
    assert!(state_text.contains("task_id: \"fix-the-flaky-indexer-test-"));
    assert!(state_text.contains("trace_state_rollback"));

    let quoted = &results[&format!("state:{}", cases[6].1)];
    let quoted_text = quoted["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(quoted_text.contains("goal: \"handle \\\"quoted\\\" input\""));
    assert!(quoted_text.contains("task_id: \"t1\""));

    let onboard = &results[&format!("onboard:{}", cases[1].1)];
    let onboard_text = onboard["messages"][0]["content"]["text"].as_str().unwrap();
    assert!(onboard_text.starts_with("# Project Onboarding\n"));
    assert!(onboard_text.contains("## Project Map"));
    assert!(onboard_text.contains("Files in graph: 8"));
}

// ── TOON ─────────────────────────────────────────────────────────────────

#[test]
fn toon_encoder_matches_golden_cases() {
    let fixture = read_contract_json("g_toon.json");
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let input = &case["input"];
        let expected = case["toon"].as_str().unwrap();
        assert_eq!(
            toon::encode(input),
            expected,
            "TOON mismatch for case {name}"
        );
    }
}

#[test]
fn server_toon_output_matches_golden_and_markdown_falls_back() {
    let fixture = read_contract_json("g_toon.json");
    let tmp = indexed_fixture("wp-g-toon");
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();

    // get_outline output_format=toon returns the raw TOON text.
    let (is_error, outline_toon) = call_tool_raw(
        &server,
        1,
        "get_outline",
        json!({ "path": "src/auth.ts", "output_format": "toon" }),
    );
    assert!(!is_error);
    let expected = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "get_outline_auth")
        .unwrap()["toon"]
        .as_str()
        .unwrap();
    assert_eq!(outline_toon, expected);
    assert!(serde_json::from_str::<Value>(&outline_toon).is_err());

    // search output_format=toon.
    let (is_error, search_toon) = call_tool_raw(
        &server,
        2,
        "search",
        json!({ "query": "login", "output_format": "toon" }),
    );
    assert!(!is_error);
    let expected = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "search_login")
        .unwrap()["toon"]
        .as_str()
        .unwrap();
    assert_eq!(search_toon, expected);

    // markdown behaves as JSON in the slice; json output remains parseable.
    let (is_error, markdown_text) = call_tool_raw(
        &server,
        3,
        "get_outline",
        json!({ "path": "src/auth.ts", "output_format": "markdown" }),
    );
    assert!(!is_error);
    let parsed_markdown: Value = serde_json::from_str(&markdown_text).unwrap();
    let (_, json_text) = call_tool_raw(
        &server,
        4,
        "get_outline",
        json!({ "path": "src/auth.ts", "output_format": "json" }),
    );
    assert_eq!(
        parsed_markdown,
        serde_json::from_str::<Value>(&json_text).unwrap()
    );

    // get_symbol does not declare output_format; server leaves it as JSON.
    let (is_error, symbol_text) = call_tool_raw(
        &server,
        5,
        "get_symbol",
        json!({ "symbol_id": "src/auth.ts::AuthService::login#method", "output_format": "toon" }),
    );
    assert!(!is_error);
    let parsed_symbol: Value = serde_json::from_str(&symbol_text).unwrap();
    assert_eq!(parsed_symbol["name"], "login");
}

// ── Server: presets, load_tools, notifications, profiles ─────────────────

#[test]
fn server_tools_list_annotations_and_always_load_meta() {
    let tmp = indexed_fixture("wp-g-annotations");
    let server = Server::with_options(
        tmp.path(),
        tmp.db_path(),
        base_options().with_preset("full"),
    )
    .unwrap();
    let list = request(&server, 1, "tools/list", Value::Null);
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), registered_names().len());
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, registered_names());
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(
            tool["annotations"],
            annotations::annotations_for(name),
            "annotations for {name}"
        );
        if NAV_TOOL_NAMES.contains(&name) {
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
            assert_eq!(tool["annotations"]["destructiveHint"], false);
            assert_eq!(tool["annotations"]["idempotentHint"], true);
            assert_eq!(tool["annotations"]["openWorldHint"], false);
        }
    }
    let remember = tools
        .iter()
        .find(|t| t["name"] == "remember_decision")
        .unwrap();
    assert_eq!(remember["annotations"]["readOnlyHint"], false);
    assert_eq!(remember["annotations"]["idempotentHint"], false);
    for always in ["get_outline", "get_symbol", "search"] {
        let tool = tools.iter().find(|t| t["name"] == always).unwrap();
        assert_eq!(tool["_meta"]["anthropic/alwaysLoad"], true);
    }
    let related = tools
        .iter()
        .find(|t| t["name"] == "get_related_symbols")
        .unwrap();
    assert!(related.get("_meta").is_none());
    let load_tools = tools.iter().find(|t| t["name"] == "load_tools").unwrap();
    assert!(load_tools.get("_meta").is_none());
    assert_eq!(
        load_tools["inputSchema"]["properties"]["tools"]["maxItems"],
        200
    );
}

#[test]
fn router_preset_defers_tools_and_load_tools_escalates() {
    let golden = read_contract_json("g_load_tools.json");
    let tmp = indexed_fixture("wp-g-router");
    let options = base_options().with_preset("router");
    let server = Server::with_options(tmp.path(), tmp.db_path(), options).unwrap();

    let list = request(&server, 1, "tools/list", Value::Null);
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    // Router serves exactly the ten ungated meta-tools (TS router surface).
    let meta_names = ungated_meta_names();
    assert_eq!(names, meta_names);

    // Calling a deferred tool returns the TS-style disabled text.
    let (is_error, text) = call_tool_raw(&server, 2, "search", json!({ "query": "login" }));
    assert!(is_error);
    assert_eq!(text, golden["gated_call_text"].as_str().unwrap());

    // Discovery call lists deferred tool names and the golden hint.
    let (is_error, discovery) = call_tool_json(&server, 3, "load_tools", json!({}));
    assert!(!is_error);
    assert_eq!(discovery["loaded"], json!([]));
    let initial_deferred = router_deferred_names();
    assert_eq!(discovery["deferred_tools"], json!(initial_deferred));
    // Deferred covers both WP-C navigation and WP-F2 family tools; the ten
    // ungated meta-tools (including batch/load_tools) are never deferred.
    assert!(discovery["deferred_tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "mine_sessions"));
    assert!(!discovery["deferred_tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "batch"));
    assert_eq!(
        discovery["hint"],
        golden["discovery_hint"].as_str().unwrap()
    );
    assert!(server.take_notifications().is_empty());

    // Loading one deferred tool returns its schema and one list_changed notification.
    let (is_error, loaded) =
        call_tool_json(&server, 4, "load_tools", json!({ "tools": ["search"] }));
    assert!(!is_error);
    assert_eq!(loaded["loaded"], json!(["search"]));
    assert_eq!(loaded["already_loaded"], json!([]));
    assert_eq!(loaded["unknown"], json!([]));
    assert_eq!(loaded["blocked"], json!([]));
    assert_eq!(loaded["tools"][0]["name"], "search");
    assert!(loaded["tools"][0]["description"]
        .as_str()
        .unwrap()
        .contains("Search symbols"));
    assert_eq!(
        loaded["tools"][0]["input_schema"]["required"],
        json!(["query"])
    );
    assert_eq!(loaded["still_deferred"], initial_deferred.len() - 1);
    assert_eq!(loaded["hint"], golden["load_hint"].as_str().unwrap());
    let notifications = server.take_notifications();
    assert_eq!(notifications.len(), 1);
    assert_eq!(notifications[0]["jsonrpc"], "2.0");
    assert_eq!(
        notifications[0]["method"],
        "notifications/tools/list_changed"
    );
    assert!(notifications[0].get("id").is_none());

    // Loaded tool now appears in tools/list and is callable.
    let list = request(&server, 5, "tools/list", Value::Null);
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    let mut expected_after_search = vec!["search"];
    expected_after_search.extend(meta_names.iter().copied());
    assert_eq!(names, expected_after_search);
    let (is_error, search) = call_tool_json(&server, 6, "search", json!({ "query": "login" }));
    assert!(!is_error);
    assert_eq!(search["total"], 1);

    // Loading an already-loaded tool reports it and does not notify again.
    let (_, repeat) = call_tool_json(&server, 7, "load_tools", json!({ "tools": ["search"] }));
    assert_eq!(repeat["loaded"], json!([]));
    assert_eq!(repeat["already_loaded"], json!(["search"]));
    assert!(repeat.get("hint").is_none());
    assert!(server.take_notifications().is_empty());

    // Loading by preset pulls in the remaining registered members; unported
    // preset members land in `unknown` (documented slice gap).
    let (_, by_preset) = call_tool_json(
        &server,
        8,
        "load_tools",
        json!({ "preset": "standard", "tools": ["nope"] }),
    );
    let deferred_before_preset: Vec<&str> = initial_deferred
        .iter()
        .copied()
        .filter(|name| *name != "search")
        .collect();
    let standard_members = preset_members("standard").unwrap();
    let expected_loaded: Vec<&str> = standard_members
        .iter()
        .copied()
        .filter(|name| deferred_before_preset.contains(name))
        .collect();
    assert!(!expected_loaded.is_empty());
    assert_eq!(by_preset["loaded"], json!(expected_loaded));
    assert!(expected_loaded.contains(&"get_outline"));
    assert!(expected_loaded.contains(&"get_symbol"));
    assert!(expected_loaded.contains(&"get_feature_context"));
    assert!(expected_loaded.contains(&"suggest_queries"));
    assert_eq!(by_preset["unknown"], json!(["nope"]));
    assert_eq!(
        by_preset["still_deferred"],
        deferred_before_preset.len() - expected_loaded.len()
    );
    assert_eq!(server.take_notifications().len(), 1);

    // Unknown preset names surface as `preset:<name>`.
    let tmp2 = indexed_fixture("wp-g-router-unknown");
    let server2 = Server::with_options(
        tmp2.path(),
        tmp2.db_path(),
        base_options().with_preset("router"),
    )
    .unwrap();
    let (_, bogus) = call_tool_json(&server2, 1, "load_tools", json!({ "preset": "bogus" }));
    assert_eq!(bogus["loaded"], json!([]));
    assert_eq!(bogus["unknown"], json!(["preset:bogus"]));
    assert!(server2.take_notifications().is_empty());
}

#[test]
fn server_batch_dispatches_deferred_tools_and_respects_exclude() {
    let tmp = indexed_fixture("wp-g-batch");
    let server = Server::with_options(
        tmp.path(),
        tmp.db_path(),
        base_options().with_preset("router"),
    )
    .unwrap();
    // Router defers search, but batch dispatch bypasses the preset gate.
    let (is_error, batch) = call_tool_json(
        &server,
        1,
        "batch",
        json!({
            "calls": [
                { "tool": "search", "args": { "query": "login" } },
                { "tool": "nope", "args": {} },
            ]
        }),
    );
    assert!(!is_error);
    assert_eq!(batch["total"], 2);
    assert_eq!(batch["batch_results"][0]["tool"], "search");
    assert_eq!(batch["batch_results"][0]["result"]["total"], 1);
    assert_eq!(batch["batch_results"][1]["tool"], "nope");
    assert!(batch["batch_results"][1]["error"]
        .as_str()
        .unwrap()
        .contains("Unknown tool"));

    // Empty / oversized call lists are validation errors.
    let eleven: Vec<Value> = (0..11)
        .map(|_| json!({ "tool": "search", "args": {} }))
        .collect();
    for calls in [json!([]), Value::Array(eleven)] {
        let (is_error, invalid) = call_tool_json(&server, 2, "batch", json!({ "calls": calls }));
        assert!(is_error);
        assert_eq!(invalid["error"]["code"], "invalid_input");
    }

    // tools.exclude stays a hard restriction inside batch too.
    let tmp2 = indexed_fixture("wp-g-batch-exclude");
    let server2 = Server::with_options(
        tmp2.path(),
        tmp2.db_path(),
        base_options()
            .with_preset("router")
            .with_excluded_tools(vec!["search".to_string()]),
    )
    .unwrap();
    let (is_error, blocked) = call_tool_json(
        &server2,
        1,
        "batch",
        json!({ "calls": [{ "tool": "search", "args": { "query": "login" } }] }),
    );
    assert!(!is_error);
    assert_eq!(blocked["total"], 1);
    assert!(blocked["batch_results"][0]["error"]
        .as_str()
        .unwrap()
        .contains("excluded by config"));
    assert!(blocked["batch_results"][0].get("result").is_none());
}

#[test]
fn state_preset_and_tools_exclude() {
    let tmp = indexed_fixture("wp-g-state");
    let server = Server::with_options(
        tmp.path(),
        tmp.db_path(),
        base_options().with_preset("state"),
    )
    .unwrap();
    let list = request(&server, 1, "tools/list", Value::Null);
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in [
        "get_symbol",
        "search",
        "trace_state_init",
        "trace_state_patch",
        "trace_state_get",
        "trace_state_checkpoint",
        "trace_state_rollback",
        "trace_state_add_dead_end",
        "trace_state_list",
        "load_tools",
        "batch",
        "get_preset_info",
    ] {
        assert!(
            names.contains(&expected),
            "state surface missing {expected}"
        );
    }
    for deferred in [
        "get_outline",
        "get_related_symbols",
        "mine_sessions",
        "query_decisions",
    ] {
        assert!(
            !names.contains(&deferred),
            "state surface should defer {deferred}"
        );
    }
    let (is_error, text) =
        call_tool_raw(&server, 2, "get_outline", json!({ "path": "src/auth.ts" }));
    assert!(is_error);
    assert_eq!(text, "MCP error -32602: Tool get_outline disabled");

    let (_, loaded) = call_tool_json(
        &server,
        3,
        "load_tools",
        json!({ "tools": ["get_outline"] }),
    );
    assert_eq!(loaded["loaded"], json!(["get_outline"]));
    assert_eq!(server.take_notifications().len(), 1);
    let list = request(&server, 4, "tools/list", Value::Null);
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.first().copied(), Some("get_outline"));
    assert!(names.contains(&"search"));
    assert!(names.contains(&"load_tools"));

    // tools.exclude is a hard block: load_tools reports it in `blocked`.
    let tmp2 = indexed_fixture("wp-g-exclude");
    let server2 = Server::with_options(
        tmp2.path(),
        tmp2.db_path(),
        base_options()
            .with_preset("router")
            .with_excluded_tools(vec!["search".to_string()]),
    )
    .unwrap();
    let list = request(&server2, 1, "tools/list", Value::Null);
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"load_tools"));
    assert!(names.contains(&"get_preset_info"));
    assert!(!names.contains(&"search"));
    let (_, blocked) = call_tool_json(&server2, 2, "load_tools", json!({ "tools": ["search"] }));
    assert_eq!(blocked["loaded"], json!([]));
    assert_eq!(blocked["blocked"], json!(["search"]));
    assert!(server2.take_notifications().is_empty());
}

#[test]
fn client_profile_retargets_instructions_and_suppresses_tools() {
    let retarget = read_contract_json("g_profile_retarget.json");
    let instr = read_contract_json("g_instructions.json");
    let tmp = indexed_fixture("wp-g-profile");
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();

    // Claude Code: retargeted host tools + suppression notice.
    let init = request(
        &server,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "claude-code", "version": "1.0" }
        }),
    );
    let instructions = init["result"]["instructions"].as_str().unwrap();
    let expected_base = retarget["minimal_surface_full_verbosity"]["claude-code"]
        .as_str()
        .unwrap();
    let expected_notice = retarget["notices"]["claude-code"].as_str().unwrap();
    assert_eq!(
        instructions,
        format!("{expected_base}\n\n{expected_notice}")
    );
    assert!(!instructions.contains("load_tools("));
    assert!(instructions
        .contains("THE RULE (your host's own tools are `Read`, `Grep`, `Glob`, `Edit`):"));
    assert!(instructions.contains("Client profile \"claude-code\": 2 tool(s)"));

    // search_text is hidden from tools/list but still callable.
    let list = request(&server, 2, "tools/list", Value::Null);
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(!names.contains(&"search_text"));
    let (is_error, payload) =
        call_tool_json(&server, 3, "search_text", json!({ "query": "login" }));
    assert!(!is_error);
    assert!(payload["total_matches"].as_u64().unwrap() >= 1);

    // load_tools reinstates it (already_loaded) and fires one list_changed.
    let (is_error, loaded) = call_tool_json(
        &server,
        4,
        "load_tools",
        json!({ "tools": ["search_text"] }),
    );
    assert!(!is_error);
    assert_eq!(loaded["loaded"], json!([]));
    assert_eq!(loaded["already_loaded"], json!(["search_text"]));
    assert_eq!(server.take_notifications().len(), 1);
    let list = request(&server, 5, "tools/list", Value::Null);
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"search_text"));

    // Generic client: base instructions untouched, no suppression.
    let tmp2 = indexed_fixture("wp-g-profile-generic");
    let server2 = Server::with_options(tmp2.path(), tmp2.db_path(), base_options()).unwrap();
    let init = request(
        &server2,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "golden-wire-capture", "version": "1.0" }
        }),
    );
    assert_eq!(
        init["result"]["instructions"].as_str().unwrap(),
        instr["all_surface"]["minimal_surface_full_verbosity"]
            .as_str()
            .unwrap()
    );
    let list = request(&server2, 2, "tools/list", Value::Null);
    assert!(list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "search_text"));

    // Explicit override `off` disables the profile layer even for claude-code.
    let tmp3 = indexed_fixture("wp-g-profile-off");
    let server3 = Server::with_options(
        tmp3.path(),
        tmp3.db_path(),
        base_options().with_client_profile("off"),
    )
    .unwrap();
    let init = request(
        &server3,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "claude-code", "version": "1.0" }
        }),
    );
    assert_eq!(
        init["result"]["instructions"].as_str().unwrap(),
        instr["all_surface"]["minimal_surface_full_verbosity"]
            .as_str()
            .unwrap()
    );
    let list = request(&server3, 2, "tools/list", Value::Null);
    assert!(list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "search_text"));

    // Explicit override profile name applies regardless of clientInfo.
    let tmp4 = indexed_fixture("wp-g-profile-cursor");
    let server4 = Server::with_options(
        tmp4.path(),
        tmp4.db_path(),
        base_options().with_client_profile("cursor"),
    )
    .unwrap();
    let init = request(
        &server4,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "probe-client", "version": "1.0" }
        }),
    );
    let instructions = init["result"]["instructions"].as_str().unwrap();
    assert_eq!(
        instructions,
        format!(
            "{}\n\n{}",
            retarget["minimal_surface_full_verbosity"]["cursor"]
                .as_str()
                .unwrap(),
            retarget["notices"]["cursor"].as_str().unwrap()
        )
    );
    assert!(instructions.contains("`read_file`"));
}

#[test]
fn server_instructions_verbosity_and_agent_behavior_options() {
    let fixture = read_contract_json("g_instructions.json");
    let tmp = indexed_fixture("wp-g-verbosity");
    let server = Server::with_options(
        tmp.path(),
        tmp.db_path(),
        base_options().with_instructions_verbosity(Verbosity::Minimal),
    )
    .unwrap();
    let init = request(
        &server,
        1,
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "probe-client" } }),
    );
    assert_eq!(
        init["result"]["instructions"].as_str().unwrap(),
        fixture["all_surface"]["minimal_generic"].as_str().unwrap()
    );

    let tmp2 = indexed_fixture("wp-g-verbosity-none");
    let server2 = Server::with_options(
        tmp2.path(),
        tmp2.db_path(),
        base_options().with_instructions_verbosity(Verbosity::None),
    )
    .unwrap();
    let init = request(
        &server2,
        1,
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "probe-client" } }),
    );
    assert_eq!(init["result"]["instructions"].as_str().unwrap(), "");

    let tmp3 = indexed_fixture("wp-g-behavior-strict");
    let server3 = Server::with_options(
        tmp3.path(),
        tmp3.db_path(),
        base_options()
            .with_instructions_verbosity(Verbosity::None)
            .with_agent_behavior(AgentBehavior::Strict),
    )
    .unwrap();
    let init = request(
        &server3,
        1,
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "probe-client" } }),
    );
    let strict_only = init["result"]["instructions"].as_str().unwrap();
    assert!(strict_only
        .starts_with("Agent Behavior (applies to all tasks, not just code exploration):"));
    assert!(strict_only.contains("No flattery, no filler."));
}

#[test]
fn server_resources_and_prompts_roundtrip() {
    let tmp = indexed_fixture("wp-g-server-rp");
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();

    let resources = request(&server, 1, "resources/list", Value::Null);
    assert_eq!(
        resources["result"],
        read_contract_json("g_resources_list.json")
    );
    let templates = request(&server, 2, "resources/templates/list", Value::Null);
    assert_eq!(
        templates["result"],
        read_contract_json("g_resource_templates_list.json")
    );
    let map_read = request(
        &server,
        3,
        "resources/read",
        json!({ "uri": "project://map" }),
    );
    let map_payload: Value =
        serde_json::from_str(map_read["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(map_payload["stats"]["totalFiles"], 8);
    let health_read = request(
        &server,
        4,
        "resources/read",
        json!({ "uri": "project://health" }),
    );
    let health_payload: Value = serde_json::from_str(
        health_read["result"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(health_payload["status"], "ok");
    let state_read = request(
        &server,
        5,
        "resources/read",
        json!({ "uri": "trace://state/task-42" }),
    );
    assert_eq!(
        state_read["result"]["contents"][0]["mimeType"],
        "text/markdown"
    );
    assert_eq!(
        state_read["result"]["contents"][0]["text"],
        "# State: task-42 (not initialized)\nUse `trace_state_init` to start tracking state."
    );
    let missing = request(
        &server,
        6,
        "resources/read",
        json!({ "uri": "project://missing" }),
    );
    assert_eq!(missing["error"]["code"], -32602);
    assert_eq!(
        missing["error"]["message"],
        "MCP error -32602: Resource project://missing not found"
    );
    let missing_uri = request(&server, 7, "resources/read", json!({}));
    assert_eq!(missing_uri["error"]["code"], -32602);

    let prompts = request(&server, 8, "prompts/list", Value::Null);
    assert_eq!(prompts["result"], read_contract_json("g_prompts_list.json"));
    let review = request(
        &server,
        9,
        "prompts/get",
        json!({ "name": "review", "arguments": { "branch": "feature/x" } }),
    );
    let review_text = review["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(review_text.contains("# PR Review: feature/x vs HEAD~1"));
    let state = request(
        &server,
        10,
        "prompts/get",
        json!({ "name": "state", "arguments": { "goal": "Fix the build", "steps": "a,b" } }),
    );
    let state_text = state["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap();
    assert!(state_text.starts_with("\n# SKILL.state Execution Protocol"));
    assert!(state_text.contains("tool: \"trace_state_init\""));

    let unknown = request(
        &server,
        11,
        "prompts/get",
        json!({ "name": "nope", "arguments": {} }),
    );
    assert_eq!(unknown["error"]["code"], -32602);
    assert_eq!(
        unknown["error"]["message"],
        "MCP error -32602: Prompt nope not found"
    );

    let invalid = request(
        &server,
        12,
        "prompts/get",
        json!({ "name": "review", "arguments": {} }),
    );
    assert_eq!(invalid["error"]["code"], -32602);
    assert!(invalid["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("MCP error -32602: Invalid arguments for prompt review:"));

    let blank_goal = request(
        &server,
        13,
        "prompts/get",
        json!({ "name": "state", "arguments": { "goal": "   " } }),
    );
    assert_eq!(blank_goal["error"]["code"], -32602);
    assert!(blank_goal["error"]["message"]
        .as_str()
        .unwrap()
        .contains("goal must not be empty"));
}

#[test]
fn initialize_capabilities_include_prompts_and_list_changed() {
    let tmp = indexed_fixture("wp-g-init");
    let server = Server::with_options(tmp.path(), tmp.db_path(), base_options()).unwrap();
    let init = request(
        &server,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "probe-client", "version": "1.0" }
        }),
    );
    let caps = &init["result"]["capabilities"];
    assert_eq!(caps["tools"]["listChanged"], true);
    assert_eq!(caps["resources"]["listChanged"], true);
    assert_eq!(caps["prompts"]["listChanged"], true);
    assert_eq!(init["result"]["serverInfo"]["name"], "trace");
}

#[test]
fn server_auto_toon_applies_85_percent_byte_threshold() {
    let fixture = read_contract_json("g_toon.json");
    let tmp = indexed_fixture("wp-g-auto-toon");
    let server = Server::with_options(
        tmp.path(),
        tmp.db_path(),
        base_options().with_preset("standard"),
    )
    .unwrap();

    let cases: Vec<(&str, Value)> = vec![
        ("get_outline", json!({ "path": "src/auth.ts" })),
        ("get_outline", json!({ "path": "src/utils/format.ts" })),
        ("search", json!({ "query": "login" })),
        (
            "get_feature_context",
            json!({ "description": "login password" }),
        ),
        (
            "get_feature_context",
            json!({ "description": "zzzznonexistentqqq" }),
        ),
        ("query_decisions", json!({})),
    ];

    let mut chosen_toon = 0usize;
    let mut chosen_json = 0usize;
    for (idx, (tool, base_args)) in cases.iter().enumerate() {
        let mut json_args = base_args.clone();
        json_args["output_format"] = json!("json");
        let mut toon_args = base_args.clone();
        toon_args["output_format"] = json!("toon");
        let mut auto_args = base_args.clone();
        auto_args["output_format"] = json!("auto");

        let id = (idx as i64 + 1) * 10;
        let (is_error, json_text) = call_tool_raw(&server, id, tool, json_args);
        assert!(!is_error, "{tool} json: {json_text}");
        let (is_error, toon_text) = call_tool_raw(&server, id + 1, tool, toon_args);
        assert!(!is_error, "{tool} toon: {toon_text}");
        let (is_error, auto_text) = call_tool_raw(&server, id + 2, tool, auto_args);
        assert!(!is_error, "{tool} auto: {auto_text}");

        if let Some(expected) = fixture["cases"].as_array().unwrap().iter().find(|c| {
            c["name"] == "get_outline_auth"
                && tool == &"get_outline"
                && base_args["path"] == "src/auth.ts"
        }) {
            assert_ne!(toon_text, json_text, "{tool} must emit TOON for toon");
            assert_eq!(toon_text, expected["toon"].as_str().unwrap());
        }

        let mut candidate_payload: Value = serde_json::from_str(&json_text).unwrap();
        if *tool == "search" {
            // TS encodes the auto TOON candidate from the hintless payload.
            if let Value::Object(map) = &mut candidate_payload {
                map.remove("_hints");
            }
        }
        let toon_candidate = trace_mcp::toon::encode(&candidate_payload);
        let use_toon = toon_candidate.len() * 100 <= json_text.len() * 85;
        let emitted_toon = serde_json::from_str::<Value>(&auto_text).is_err();
        assert_eq!(
            emitted_toon,
            use_toon,
            "{tool} auto format must follow the 85% byte rule (json={} toon={}): {auto_text}",
            json_text.len(),
            toon_candidate.len()
        );
        if *tool == "get_feature_context" {
            // Recency scores depend on wall-clock time, so the auto call's
            // payload differs in float digits from the earlier json call.
            if use_toon {
                assert!(auto_text.starts_with("description: "), "{auto_text}");
            }
        } else if use_toon {
            assert_eq!(auto_text, toon_candidate, "{tool} auto should pick TOON");
        } else {
            assert_eq!(auto_text, json_text, "{tool} auto should fall back to JSON");
        }
        if use_toon {
            chosen_toon += 1;
        } else {
            chosen_json += 1;
        }
    }
    assert!(chosen_toon > 0, "expected at least one TOON selection");
    assert!(chosen_json > 0, "expected at least one JSON fallback");
}

#[test]
fn toon_capable_surface_matches_ts_allowlist() {
    let tmp = indexed_fixture("wp-g-toon-surface");
    let server = Server::with_options(
        tmp.path(),
        tmp.db_path(),
        base_options().with_preset("full"),
    )
    .unwrap();
    let list = request(&server, 1, "tools/list", Value::Null);
    let mut names: Vec<&str> = Vec::new();
    for tool in list["result"]["tools"].as_array().unwrap() {
        let accepts_toon = tool["inputSchema"]["properties"]["output_format"]["enum"]
            .as_array()
            .is_some_and(|values| values.iter().any(|v| v == "toon"));
        if accepts_toon {
            names.push(tool["name"].as_str().unwrap());
        }
    }
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "analyze_perf",
            "get_changed_symbols",
            "get_complexity_report",
            "get_coupling",
            "get_feature_context",
            "get_git_churn",
            "get_outline",
            "get_pagerank",
            "get_refactor_candidates",
            "get_risk_hotspots",
            "get_untested_symbols",
            "query_decisions",
            "search",
        ]
    );
}
