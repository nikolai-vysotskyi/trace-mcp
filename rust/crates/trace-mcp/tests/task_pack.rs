// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for `get_task_context(mode: "pack")` through the MCP
//! server: tool schema, deterministic pack shape, persistence under
//! `<data_dir>/task_packs/<packId>.json`, greenfield defaults, explicit file
//! overrides, understand mode and input validation.
//!
//! Mirrors `tests/tools/task-pack.test.ts` on the TypeScript side.

use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

use serde_json::{json, Value};
use trace_index::{index_repository, IndexOptions};
use trace_mcp::{Server, ServerOptions};
use trace_testkit::{write_file, TempDir};

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Serializes tests that mutate `TRACE_MCP_DATA_DIR` and cleans up on drop.
struct IsolatedHome {
    _guard: MutexGuard<'static, ()>,
    dir: TempDir,
    previous: Option<OsString>,
}

impl IsolatedHome {
    fn new(tag: &str) -> Self {
        let guard = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = TempDir::new(tag);
        let previous = std::env::var_os("TRACE_MCP_DATA_DIR");
        std::env::set_var("TRACE_MCP_DATA_DIR", dir.path());
        Self {
            _guard: guard,
            dir,
            previous,
        }
    }

    fn pack_file(&self, pack_id: &str) -> std::path::PathBuf {
        self.dir
            .path()
            .join("task_packs")
            .join(format!("{pack_id}.json"))
    }
}

impl Drop for IsolatedHome {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("TRACE_MCP_DATA_DIR", value),
            None => std::env::remove_var("TRACE_MCP_DATA_DIR"),
        }
    }
}

fn full_server(tmp: &TempDir) -> Server {
    let mut options = ServerOptions::from_env();
    options.preset = Some("full".to_string());
    Server::with_options(tmp.path(), tmp.db_path(), options).unwrap()
}

fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn file_paths(pack: &Value) -> Vec<String> {
    pack["files"]
        .as_array()
        .expect("files array")
        .iter()
        .map(|f| f["path"].as_str().expect("file path").to_string())
        .collect()
}

#[test]
fn pack_mode_returns_deterministic_persisted_pack() {
    let home = IsolatedHome::new("task-pack-it-home");
    let tmp = TempDir::new("task-pack-it-edit");
    let app_source = "const answer = 41;\nconsole.log(answer);\n";
    write_file(tmp.path(), "app.js", app_source);
    write_file(
        tmp.path(),
        "src/util.js",
        "export const add = (a, b) => a + b;\n",
    );
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let server = full_server(&tmp);

    let task = "fix the bug in app.js where the answer is wrong";
    let pack = server
        .call_tool("get_task_context", json!({ "task": task, "mode": "pack" }))
        .unwrap();

    let pack_id = pack["packId"].as_str().expect("packId");
    assert!(is_lower_hex(pack_id, 16), "packId: {pack_id}");
    assert_eq!(pack["task"], task);
    assert_eq!(pack["mode"], "edit");
    assert_eq!(
        pack["root"].as_str().unwrap(),
        trace_core::normalize_abs(tmp.path()).to_string_lossy()
    );
    assert!(
        pack.get("base").is_some(),
        "base key must be present: {pack}"
    );
    let base_ok = pack["base"].is_null()
        || pack["base"]
            .as_str()
            .map(|s| is_lower_hex(s, 40))
            .unwrap_or(false);
    assert!(base_ok, "unexpected base: {}", pack["base"]);
    assert_eq!(pack["maxAttempts"], 3);
    assert_eq!(pack["attempts"], 0);
    assert_eq!(pack["tokenBudget"], 16_000);
    assert_eq!(
        pack["patchContract"]["files"],
        "map path -> full new content (new file or full rewrite)"
    );
    assert_eq!(
        pack["patchContract"]["edits"],
        "array of {file, old, new} exact unique string replacements"
    );
    assert!(pack["estimatedTokens"].as_i64().unwrap() > 0);
    assert!(pack.get("_hints").is_none());
    assert!(pack.get("_budget_adaptive").is_none());

    let files = pack["files"].as_array().unwrap();
    let paths = file_paths(&pack);
    assert!(paths.contains(&"app.js".to_string()), "paths: {paths:?}");
    let mut sorted = paths.clone();
    sorted.sort();
    assert_eq!(paths, sorted, "files must be sorted by path");
    assert_eq!(pack["allowedPaths"], json!(paths));
    let app = files
        .iter()
        .find(|f| f["path"] == "app.js")
        .expect("app.js entry");
    assert_eq!(app["status"], "existing");
    assert!(is_lower_hex(app["sha256"].as_str().unwrap(), 64));
    assert_eq!(app["content"], app_source);
    assert!(app.get("truncated").is_none());

    let check_names: Vec<&str> = pack["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    let mut sorted_checks = check_names.clone();
    sorted_checks.sort();
    assert_eq!(check_names, sorted_checks, "checks must be sorted by name");
    // Per-file syntax checks are NOT baked into the pack: verify_patch
    // auto-detects them for changed files only.
    assert_eq!(pack["checks"], json!([]));

    // Persisted under <data_dir>/task_packs/<packId>.json and identical.
    let persisted: Value =
        serde_json::from_str(&std::fs::read_to_string(home.pack_file(pack_id)).unwrap()).unwrap();
    assert_eq!(persisted, pack);

    // Deterministic: the same call returns the same pack.
    let again = server
        .call_tool("get_task_context", json!({ "task": task, "mode": "pack" }))
        .unwrap();
    assert_eq!(again, pack);

    // Default context mode is unchanged (still returns the context payload).
    let context = server
        .call_tool("get_task_context", json!({ "task": task }))
        .unwrap();
    assert!(context["sections"].is_object(), "context mode: {context}");
    assert!(context.get("packId").is_none());
}

#[test]
fn pack_mode_greenfield_explicit_understand_clamps_and_validation() {
    let _home = IsolatedHome::new("task-pack-it-home-2");

    // Greenfield on an empty project.
    let empty = TempDir::new("task-pack-it-empty");
    let server = full_server(&empty);
    let pack = server
        .call_tool(
            "get_task_context",
            json!({ "task": "create a landing page for a todo app", "mode": "pack" }),
        )
        .unwrap();
    assert_eq!(pack["mode"], "create");
    assert!(pack["base"].is_null());
    assert_eq!(
        pack["files"],
        json!([
            {"path": "app.js", "status": "new", "content": ""},
            {"path": "index.html", "status": "new", "content": ""},
            {"path": "style.css", "status": "new", "content": ""}
        ])
    );
    assert_eq!(
        pack["allowedPaths"],
        json!(["app.js", "index.html", "style.css"])
    );
    assert_eq!(pack["checks"], json!([]));
    assert!(pack["estimatedTokens"].as_i64().unwrap() > 0);
    assert_eq!(pack["tokenBudget"], 3000);

    // Explicit files override task-derived names.
    let explicit = server
        .call_tool(
            "get_task_context",
            json!({
                "task": "create a page",
                "mode": "pack",
                "files": ["lib/main.js"]
            }),
        )
        .unwrap();
    assert_eq!(
        explicit["files"],
        json!([{"path": "lib/main.js", "status": "new", "content": ""}])
    );
    assert_eq!(explicit["allowedPaths"], json!(["lib/main.js"]));
    assert_eq!(explicit["checks"], json!([]));

    // Token budget is clamped to the pack range [100, 30000] (server schema
    // allows up to 100000); below the schema minimum is rejected.
    let clamped = server
        .call_tool(
            "get_task_context",
            json!({ "task": "create a page", "mode": "pack", "token_budget": 100000 }),
        )
        .unwrap();
    assert_eq!(clamped["tokenBudget"], 30000);
    let err = server
        .call_tool(
            "get_task_context",
            json!({ "task": "create a page", "mode": "pack", "token_budget": 50 }),
        )
        .unwrap_err();
    assert!(err.to_string().contains("token_budget"), "{err}");

    // Unsafe / over-long files entries and bad modes are rejected.
    let err = server
        .call_tool(
            "get_task_context",
            json!({ "task": "create a page", "mode": "pack", "files": ["../evil.js"] }),
        )
        .unwrap_err();
    assert!(err.to_string().contains("invalid files entry"), "{err}");
    let long_name = "a".repeat(513);
    let err = server
        .call_tool(
            "get_task_context",
            json!({ "task": "create a page", "mode": "pack", "files": [long_name] }),
        )
        .unwrap_err();
    assert!(err.to_string().contains("at most 512"), "{err}");
    let err = server
        .call_tool(
            "get_task_context",
            json!({ "task": "create a page", "mode": "bogus" }),
        )
        .unwrap_err();
    assert!(err.to_string().contains("invalid mode"), "{err}");

    // Understand mode: relevant snippets and no checks.
    let project = TempDir::new("task-pack-it-understand");
    write_file(
        project.path(),
        "src/login.ts",
        "export function login(user: string): boolean {\n  return user.length > 0;\n}\n",
    );
    let report = index_repository(&IndexOptions::new(project.path(), project.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let understand_server = full_server(&project);
    let understand = understand_server
        .call_tool(
            "get_task_context",
            json!({ "task": "how does the login flow work", "mode": "pack" }),
        )
        .unwrap();
    assert_eq!(understand["mode"], "understand");
    assert_eq!(understand["checks"], json!([]));
    let login = understand["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "src/login.ts")
        .expect("login file in understand pack");
    assert_eq!(login["status"], "existing");
    assert!(is_lower_hex(login["sha256"].as_str().unwrap(), 64));
    assert!(!login["content"].as_str().unwrap().is_empty());

    // Tool schema advertises mode/files and the pack description.
    let response = understand_server
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list" }))
        .expect("tools/list response");
    let tools = response["result"]["tools"].as_array().unwrap();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "get_task_context")
        .expect("get_task_context in tools/list");
    let props = &tool["inputSchema"]["properties"];
    assert_eq!(props["mode"]["enum"], json!(["context", "pack"]));
    assert_eq!(props["files"]["type"], "array");
    assert_eq!(props["files"]["maxItems"], 64);
    assert_eq!(props["files"]["items"]["maxLength"], 512);
    assert!(
        tool["description"]
            .as_str()
            .unwrap()
            .contains("mode:\"pack\""),
        "{}",
        tool["description"]
    );
}

#[test]
fn pack_mode_excludes_sensitive_env_and_existing_new_collisions_end_to_end() {
    let home = IsolatedHome::new("task-pack-it-home-4");
    let outside = TempDir::new("task-pack-it-outside");
    write_file(
        outside.path(),
        "outside.js",
        "const leaked = 'outside-secret';\n",
    );
    let tmp = TempDir::new("task-pack-it-safe");
    write_file(tmp.path(), "app.js", "console.log(1);\n");
    write_file(tmp.path(), ".env", "API_TOKEN=super-secret-env\n");
    write_file(
        tmp.path(),
        "credentials.json",
        "{\"password\":\"super-secret-cred\"}\n",
    );
    write_file(
        tmp.path(),
        "secrets/db.yaml",
        "password: super-secret-yaml\n",
    );
    write_file(
        tmp.path(),
        "src/server.js",
        "function route() { return 1; }\n",
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside.path().join("outside.js"),
        tmp.path().join("link.js"),
    )
    .unwrap();
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let server = full_server(&tmp);

    let pack = server
        .call_tool(
            "get_task_context",
            json!({
                "task": "create a new route in src/server.js and update .env credentials.json secrets/db.yaml link.js",
                "mode": "pack",
                "files": [
                    "src/server.js",
                    "app.js",
                    "credentials.json",
                    "secrets/db.yaml",
                    ".env",
                    "link.js",
                    "brand-new.js"
                ]
            }),
        )
        .unwrap();
    assert_eq!(pack["mode"], "create");
    assert_eq!(
        file_paths(&pack),
        vec!["app.js", "brand-new.js", "src/server.js"]
    );
    assert_eq!(
        pack["allowedPaths"],
        json!(["app.js", "brand-new.js", "src/server.js"])
    );
    let files = pack["files"].as_array().unwrap();
    let server_file = files
        .iter()
        .find(|f| f["path"] == "src/server.js")
        .expect("existing server file");
    assert_eq!(server_file["status"], "existing");
    assert_eq!(server_file["content"], "function route() { return 1; }\n");
    assert_eq!(
        files.iter().find(|f| f["path"] == "brand-new.js").unwrap(),
        &json!({"path": "brand-new.js", "status": "new", "content": ""})
    );
    let rendered = pack.to_string();
    let persisted = std::fs::read_to_string(home.pack_file(pack["packId"].as_str().unwrap()))
        .map(|_| ())
        .is_ok();
    assert!(persisted, "pack must be persisted");
    for secret in [
        "super-secret-env",
        "super-secret-cred",
        "super-secret-yaml",
        "outside-secret",
    ] {
        assert!(!rendered.contains(secret), "leaked {secret}: {rendered}");
    }

    let result = server
        .call_tool(
            "verify_patch",
            json!({
                "pack_id": pack["packId"],
                "patch": { "files": { "brand-new.js": "console.log(2);\n" } },
                "apply_on_pass": true
            }),
        )
        .unwrap();
    assert_eq!(result["ok"], true, "verify_patch result: {result}");
    assert_eq!(result["applied"], true, "verify_patch result: {result}");
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("brand-new.js")).unwrap(),
        "console.log(2);\n"
    );
}

#[test]
fn pack_round_trips_with_verify_patch() {
    let home = IsolatedHome::new("task-pack-it-home-3");
    let tmp = TempDir::new("task-pack-it-roundtrip");
    let app_source = "const answer = 41;\nconsole.log(answer);\n";
    write_file(tmp.path(), "app.js", app_source);
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let server = full_server(&tmp);

    let pack = server
        .call_tool(
            "get_task_context",
            json!({ "task": "fix the bug in app.js", "mode": "pack" }),
        )
        .unwrap();
    assert_eq!(pack["mode"], "edit");
    // Pack carries only configured/package-script checks; verify_patch
    // auto-detects the syntax check for the changed app.js file.
    assert_eq!(pack["checks"], json!([]));
    let pack_id = pack["packId"].as_str().unwrap();

    let result = server
        .call_tool(
            "verify_patch",
            json!({
                "pack_id": pack_id,
                "patch": {
                    "edits": [{
                        "file": "app.js",
                        "old": "const answer = 41;",
                        "new": "const answer = 42;"
                    }]
                },
                "apply_on_pass": true
            }),
        )
        .unwrap();
    assert_eq!(result["ok"], true, "verify_patch result: {result}");
    assert_eq!(result["applied"], true, "verify_patch result: {result}");
    assert_eq!(result["next"], "done", "verify_patch result: {result}");
    assert_eq!(result["attempt"], 1, "verify_patch result: {result}");
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("app.js")).unwrap(),
        "const answer = 42;\nconsole.log(answer);\n"
    );
    // Persisted attempt counter moves off zero in the producer's pack file.
    let persisted: Value =
        serde_json::from_str(&std::fs::read_to_string(home.pack_file(pack_id)).unwrap()).unwrap();
    assert_eq!(persisted["attempts"], 1);
}

#[test]
fn pack_does_not_mark_a_complete_deferred_file_as_truncated() {
    let _home = IsolatedHome::new("task-pack-it-home-7");
    let tmp = TempDir::new("task-pack-it-deferred");
    let a_source = "export const alpha = 1;\n".repeat(200);
    let b_source = "export const beta = 2;\n".repeat(60);
    write_file(tmp.path(), "a.js", &a_source);
    write_file(tmp.path(), "b.js", &b_source);
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let server = full_server(&tmp);

    let pack = server
        .call_tool(
            "get_task_context",
            json!({
                "task": "fix the bug in a.js and b.js",
                "mode": "pack",
                "token_budget": 3000
            }),
        )
        .unwrap();
    let a = pack["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "a.js")
        .expect("a.js in pack");
    assert_eq!(a["content"], a_source);
    assert!(a.get("truncated").is_none());
    let b = pack["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "b.js")
        .expect("b.js in pack");
    assert_eq!(b["content"], b_source);
    assert!(b.get("truncated").is_none());
}

#[test]
fn pack_scenario_c_keeps_key_laravel_files_full_and_snippets_non_empty() {
    let _home = IsolatedHome::new("task-pack-it-home-5");
    let tmp = TempDir::from_fixture("task-pack-ticket-gate", "ticket-gate");

    let controller_rel = "app/Http/Controllers/TicketController.php";
    let controller_path = tmp.path().join(controller_rel);
    let original = std::fs::read_to_string(&controller_path).unwrap();
    let padding = (0..260)
        .map(|i| {
            format!("    // legacy padding note {i}: keep this handler readable for maintainers")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let trimmed = original.trim_end();
    let insert_at = trimmed.rfind('}').expect("class closing brace");
    let controller_source = format!("{}{}\n}}\n", &trimmed[..insert_at], padding);
    write_file(tmp.path(), controller_rel, &controller_source);

    let gate_test_rel = "tests/Feature/TicketContactGateTest.php";
    let gate_test_source = std::fs::read_to_string(tmp.path().join(gate_test_rel)).unwrap();

    for i in 0..10 {
        let lines = (0..45)
            .map(|n| format!("        // maintainer note {n}: neutral padding for the model class"))
            .collect::<Vec<_>>()
            .join("\n");
        let rel = format!("app/Models/PaddingModel{i}.php");
        let content = format!(
            "<?php\n\nnamespace App\\Models;\n\n// subscription access_source vip admin note\nclass PaddingModel{i}\n{{\n{lines}\n}}\n"
        );
        write_file(tmp.path(), &rel, &content);
    }

    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    let server = full_server(&tmp);

    let p1 = "В Laravel-бэкенде мероприятия собирают тикеты, но доступ организатора к контактам \
              тикета ограничен. Объясни, где и как реализован этот гейт доступа: укажи конкретные \
              файлы, классы и методы, условия, при которых доступ открывается, и какие именно \
              поля ответа API маскируются без доступа. Отметь, в каких методах контроллера и на \
              каких маршрутах применяется эта проверка. Ничего не меняй в коде.";
    let p1_pack = server
        .call_tool("get_task_context", json!({ "task": p1, "mode": "pack" }))
        .unwrap();
    assert_eq!(p1_pack["mode"], "understand");
    assert_eq!(p1_pack["tokenBudget"], 16_000);
    assert!(p1_pack["estimatedTokens"].as_i64().unwrap() <= 16_000);
    assert!(p1_pack["allowedPaths"].as_array().unwrap().len() <= 20);
    let p1_files = p1_pack["files"].as_array().unwrap();
    let p1_controller = p1_files
        .iter()
        .find(|f| f["path"] == controller_rel)
        .expect("TicketController in p1 pack");
    assert_eq!(p1_controller["content"], controller_source);
    assert!(p1_controller.get("truncated").is_none());

    let p2 = "Расширь гейт доступа к контактам тикетов в бэкенде: доступ должен открываться также \
              администраторам (role=admin), а в ответе GET /api/my/tickets добавь поле \
              access_source со значениями subscription, vip, admin или none. Обнови или \
              добавь feature-тест в tests/Feature/TicketContactGateTest.php на администратора. \
              Проверь синтаксис изменённых PHP-файлов через php -l (не запускай phpunit и не \
              трогай БД).";
    let p2_pack = server
        .call_tool("get_task_context", json!({ "task": p2, "mode": "pack" }))
        .unwrap();
    assert_eq!(p2_pack["mode"], "edit");
    assert_eq!(p2_pack["tokenBudget"], 16_000);
    assert!(p2_pack["estimatedTokens"].as_i64().unwrap() <= 16_000);
    assert_eq!(p2_pack["checks"], json!([]));
    let p2_files = p2_pack["files"].as_array().unwrap();
    let p2_controller = p2_files
        .iter()
        .find(|f| f["path"] == controller_rel)
        .expect("TicketController in p2 pack");
    assert_eq!(p2_controller["content"], controller_source);
    assert!(p2_controller.get("truncated").is_none());
    let p2_test = p2_files
        .iter()
        .find(|f| f["path"] == gate_test_rel)
        .expect("TicketContactGateTest in p2 pack");
    assert_eq!(p2_test["content"], gate_test_source);
    assert!(p2_test.get("truncated").is_none());
    let truncated: Vec<&Value> = p2_files
        .iter()
        .filter(|f| f["status"] == "existing" && f["truncated"] == true)
        .collect();
    assert!(
        !truncated.is_empty(),
        "expected compact snippets for lower-ranked files: {p2_pack}"
    );
    for file in truncated {
        assert!(
            !file["content"].as_str().unwrap().is_empty(),
            "truncated entry must carry a snippet: {file}"
        );
    }
}
