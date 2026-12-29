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
            {"path": "app.js", "status": "new", "content": "", "optional": true},
            {"path": "index.html", "status": "new", "content": "", "optional": true},
            {"path": "style.css", "status": "new", "content": "", "optional": true}
        ])
    );
    assert_eq!(
        pack["allowedPaths"],
        json!(["*", "app.js", "index.html", "style.css"])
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
    assert_eq!(explicit["allowedPaths"], json!(["*", "lib/main.js"]));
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
fn pack_mode_greenfield_docs_only_and_english_build_prompts() {
    let _home = IsolatedHome::new("task-pack-it-home-docs");
    let docs = TempDir::new("task-pack-it-docs");
    write_file(docs.path(), "AGENTS.md", "# instructions\n");
    write_file(docs.path(), "README.md", "# project\n");
    write_file(docs.path(), "LICENSE", "MIT\n");
    write_file(docs.path(), ".gitignore", "node_modules\n");
    write_file(docs.path(), "composer.json", "{\"name\":\"demo/demo\"}\n");
    write_file(docs.path(), "config/app.yaml", "name: demo\n");
    let report = index_repository(&IndexOptions::new(docs.path(), docs.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let docs_server = full_server(&docs);
    let nokia_task = "Build a polished responsive interactive retro Nokia 3310 web app with pixel LCD, original snake-style game, SMS composer with phone keypad, classic-style ringtone visualizer, Russian UI. Inspect entry points and available files.";
    let docs_pack = docs_server
        .call_tool(
            "get_task_context",
            json!({ "task": nokia_task, "token_budget": 4000, "mode": "pack" }),
        )
        .unwrap();
    assert_eq!(docs_pack["mode"], "create");
    assert!(docs_pack["allowedPaths"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "*"));
    assert!(docs_pack["files"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["status"] == "new"));

    let explanation = docs_server
        .call_tool(
            "get_task_context",
            json!({ "task": "Explain the project documentation", "mode": "pack" }),
        )
        .unwrap();
    assert_eq!(explanation["mode"], "understand");
    assert!(!explanation["allowedPaths"]
        .as_array()
        .unwrap()
        .contains(&json!("*")));
    assert!(file_paths(&explanation).contains(&"README.md".to_string()));

    let code = TempDir::new("task-pack-it-code");
    write_file(code.path(), "src/app.js", "export const app = 1;\n");
    let report = index_repository(&IndexOptions::new(code.path(), code.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let code_server = full_server(&code);
    let build_app = code_server
        .call_tool(
            "get_task_context",
            json!({ "task": nokia_task.replacen("Build a", "Build a new", 1), "mode": "pack" }),
        )
        .unwrap();
    assert_eq!(build_app["mode"], "create");
    assert!(build_app["allowedPaths"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "*"));
    for task in [
        "Build the existing web app and run tests",
        nokia_task,
        "build and run tests for src/app.js",
        "build and test the todo app/parser flow in src/app.js",
    ] {
        let pack = code_server
            .call_tool("get_task_context", json!({ "task": task, "mode": "pack" }))
            .unwrap();
        assert_eq!(pack["mode"], "edit", "task: {task}");
    }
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
        json!(["*", "app.js", "brand-new.js", "src/server.js"])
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

#[test]
fn pack_scenario_c_benchmark_fixture_resolves_handlers_and_keeps_bodies() {
    let _home = IsolatedHome::new("task-pack-helpdesk-pack-home");
    let tmp = TempDir::from_fixture("task-pack-helpdesk-pack", "helpdesk-pack");
    let controller_rel = "app/Http/Controllers/Support/TicketController.php";
    let gate_test_rel = "tests/Feature/TicketContactGateTest.php";
    let routes_rel = "routes/api.php";
    let controller_source = std::fs::read_to_string(tmp.path().join(controller_rel)).unwrap();
    let ticket_model_rel = "app/Models/Support/Ticket.php";
    let ticket_model_source = std::fs::read_to_string(tmp.path().join(ticket_model_rel)).unwrap();
    let gate_test_source = std::fs::read_to_string(tmp.path().join(gate_test_rel)).unwrap();
    let routes_source = std::fs::read_to_string(tmp.path().join(routes_rel)).unwrap();

    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    let server = full_server(&tmp);

    let p1 = "В Laravel-бэкенде очереди поддержки собирают обращения, но доступ агента к контактам \
              заявителя ограничен. Объясни, где и как реализован этот гейт доступа: укажи конкретные \
              файлы, классы и методы, условия, при которых доступ открывается, и какие именно поля \
              ответа API маскируются без доступа. Отметь, в каких методах контроллера и на каких \
              маршрутах применяется эта проверка. Ничего не меняй в коде.";
    let p2 = "Расширь гейт доступа к контактам в обращениях: доступ должен открываться также \
              администраторам (role=admin), а в ответе GET /api/my/tickets добавь поле access_source \
              со значениями plan, addon, admin или none. Обнови или добавь feature-тест в \
              tests/Feature/TicketContactGateTest.php на администратора. Проверь синтаксис изменённых \
              PHP-файлов через php -l (не запускай phpunit и не трогай БД).";

    let find = |pack: &Value, path: &str| -> Value {
        pack["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == path)
            .unwrap_or_else(|| panic!("{path} missing from pack"))
            .clone()
    };

    // Cell p2@16000 (edit): the route hint resolves to its handler
    // (TicketController::index), which gets the full-content slot; the large
    // route-definition file stays a lower-ranked summary snippet.
    let p2_wide = server
        .call_tool(
            "get_task_context",
            json!({ "task": p2, "mode": "pack", "token_budget": 16_000 }),
        )
        .unwrap();
    assert_eq!(p2_wide["mode"], "edit");
    assert!(p2_wide["estimatedTokens"].as_i64().unwrap() <= 16_000);
    let p2_wide_controller = find(&p2_wide, controller_rel);
    assert_eq!(p2_wide_controller["content"], controller_source);
    assert!(p2_wide_controller.get("truncated").is_none());
    let p2_wide_test = find(&p2_wide, gate_test_rel);
    assert_eq!(p2_wide_test["content"], gate_test_source);
    assert!(p2_wide_test.get("truncated").is_none());
    let p2_wide_routes = find(&p2_wide, routes_rel);
    assert_eq!(p2_wide_routes["truncated"], true);
    assert!(!p2_wide_routes["content"].as_str().unwrap().is_empty());
    assert_ne!(p2_wide_routes["content"], routes_source);

    // Cell p2@8000 (edit): the truncated controller summary carries verbatim
    // index() body lines (including the response tail) before the outline
    // rest, instead of ending at signatures / the capped context snippet.
    let p2_tight = server
        .call_tool(
            "get_task_context",
            json!({ "task": p2, "mode": "pack", "token_budget": 8_000 }),
        )
        .unwrap();
    assert_eq!(p2_tight["mode"], "edit");
    assert!(p2_tight["estimatedTokens"].as_i64().unwrap() <= 8_000);
    let p2_tight_controller = find(&p2_tight, controller_rel);
    assert_eq!(p2_tight_controller["truncated"], true);
    let p2_tight_content = p2_tight_controller["content"].as_str().unwrap();
    for needle in [
        "$user = auth()->user();",
        "$tickets = Ticket::whereIn('queue_id', $allQueueIds)",
        "$response = $tickets->toArray();",
        "$response['requires_plan'] = !$hasAccess;",
        "lines omitted]",
    ] {
        assert!(
            p2_tight_content.contains(needle),
            "p2@8k controller summary missing {needle:?}: {p2_tight_content}"
        );
    }
    let body_at = p2_tight_content.find("$tickets = Ticket::whereIn").unwrap();
    let outline_at = p2_tight_content
        .find("class TicketController extends Controller")
        .expect("outline rest in p2@8k summary");
    assert!(body_at < outline_at, "body lines must precede outline rest");

    // Cell p1@8000 (understand): the behavior question keeps the gate test
    // (linked to task-relevant files by calls edges) full, and the truncated
    // controller summary exposes verbatim method bodies.
    let p1_tight = server
        .call_tool(
            "get_task_context",
            json!({ "task": p1, "mode": "pack", "token_budget": 8_000 }),
        )
        .unwrap();
    assert_eq!(p1_tight["mode"], "understand");
    assert!(p1_tight["estimatedTokens"].as_i64().unwrap() <= 8_000);
    let p1_tight_test = find(&p1_tight, gate_test_rel);
    assert_eq!(p1_tight_test["content"], gate_test_source);
    assert!(p1_tight_test.get("truncated").is_none());
    let p1_tight_controller = find(&p1_tight, controller_rel);
    assert_eq!(p1_tight_controller["truncated"], true);
    let p1_tight_content = p1_tight_controller["content"].as_str().unwrap();
    for needle in [
        "$user->loadCount('addons');",
        "$user->loadMissing([",
        "return $user->computeHasPlan();",
        "lines omitted]",
    ] {
        assert!(
            p1_tight_content.contains(needle),
            "p1@8k controller summary missing {needle:?}: {p1_tight_content}"
        );
    }

    // Understand-mode overview priority must not cost the handler its full
    // slot at a 16k budget while keeping the linked behavior test present.
    let p1_wide = server
        .call_tool("get_task_context", json!({ "task": p1, "mode": "pack" }))
        .unwrap();
    assert_eq!(p1_wide["mode"], "understand");
    let p1_wide_controller = find(&p1_wide, controller_rel);
    assert_eq!(p1_wide_controller["content"], controller_source);
    assert!(p1_wide_controller.get("truncated").is_none());
    assert_eq!(find(&p1_wide, gate_test_rel)["content"], gate_test_source);

    // Cyrillic-only behavior cue ("Как") still triggers behavior-test linking
    // in understand mode (JavaScript \b is ASCII-only; Rust \b is Unicode).
    let cyr_task = "Как реализован Ticket в контактах заявителей?";
    let cyr_tight = server
        .call_tool(
            "get_task_context",
            json!({ "task": cyr_task, "mode": "pack", "token_budget": 8_000 }),
        )
        .unwrap();
    assert_eq!(cyr_tight["mode"], "understand");
    assert_eq!(find(&cyr_tight, gate_test_rel)["content"], gate_test_source);

    // Trailing sentence punctuation on a route hint captured from prose
    // (`GET /api/my/tickets.`) must still resolve to the handler and route file.
    let p2_dotted = p2.replace("GET /api/my/tickets ", "GET /api/my/tickets. ");
    let dotted = server
        .call_tool(
            "get_task_context",
            json!({ "task": p2_dotted, "mode": "pack", "token_budget": 4_000 }),
        )
        .unwrap();
    assert_eq!(dotted["mode"], "edit");
    let dotted_controller = find(&dotted, controller_rel);
    assert!(dotted_controller["content"]
        .as_str()
        .unwrap()
        .contains("$user = auth()->user();"));
    let dotted_routes = find(&dotted, routes_rel);
    let dotted_routes_content = dotted_routes["content"].as_str().unwrap();
    let preferred_route = "GET /my/tickets -> TicketController::index";
    let next_route = "GET /my/tickets/unread-count -> TicketController::unreadCount";
    let preferred_at = dotted_routes_content
        .find(preferred_route)
        .unwrap_or_else(|| panic!("preferred route line missing: {dotted_routes_content}"));
    let next_at = dotted_routes_content
        .find(next_route)
        .unwrap_or_else(|| panic!("next route line missing: {dotted_routes_content}"));
    assert!(preferred_at < next_at);

    // Phase 3 promotes a file skipped by phase 1 to its full content even
    // when its phase-2 structural summary is longer than the file itself
    // (5k understand: Ticket is full rather than a longer truncated summary).
    let phase3_tight = server
        .call_tool(
            "get_task_context",
            json!({ "task": cyr_task, "mode": "pack", "token_budget": 5_000 }),
        )
        .unwrap();
    assert_eq!(phase3_tight["mode"], "understand");
    assert!(phase3_tight["estimatedTokens"].as_i64().unwrap() <= 5_000);
    let phase3_ticket_model = find(&phase3_tight, ticket_model_rel);
    assert_eq!(phase3_ticket_model["content"], ticket_model_source);
    assert!(phase3_ticket_model.get("truncated").is_none());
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

#[test]
fn pack_markdown_is_plain_text_model_view_and_json_stays_default() {
    let _home = IsolatedHome::new("task-pack-md-home");
    let tmp = TempDir::new("task-pack-md");
    let source = "export function isPaid(user) {\n  return Boolean(user.plan);\n}\n";
    write_file(tmp.path(), "src/access.ts", source);
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    let server = full_server(&tmp);

    let (is_error, md) = call_tool_text(
        &server,
        "get_task_context",
        json!({
            "task": "fix the bug in src/access.ts",
            "mode": "pack",
            "output_format": "markdown",
            "token_budget": 800
        }),
    );
    assert!(!is_error, "markdown call failed: {md}");
    assert!(
        serde_json::from_str::<Value>(&md).is_err(),
        "expected plain text: {md}"
    );
    assert!(md.starts_with("# Task"), "{md}");
    assert!(md.contains("## src/access.ts (existing)"), "{md}");
    assert!(md.contains(source.trim_end()), "{md}");
    assert!(!md.contains("packId"), "{md}");
    assert!(!md.contains("sha256"), "{md}");
    assert!(!md.contains("allowedPaths"), "{md}");

    let (is_error, json_text) = call_tool_text(
        &server,
        "get_task_context",
        json!({
            "task": "fix the bug in src/access.ts",
            "mode": "pack",
            "token_budget": 800
        }),
    );
    assert!(!is_error, "json call failed: {json_text}");
    let parsed: Value = serde_json::from_str(&json_text).expect("json pack");
    let pack_id = parsed["packId"].as_str().unwrap();
    assert!(is_lower_hex(pack_id, 16), "packId: {pack_id}");
    assert_eq!(parsed["tokenBudget"], 800);
    assert_eq!(parsed["allowedPaths"], json!(["src/access.ts"]));

    // Direct tool invocation exposes the plain text as a string value.
    let direct = server
        .call_tool(
            "get_task_context",
            json!({
                "task": "fix the bug in src/access.ts",
                "mode": "pack",
                "output_format": "markdown",
                "token_budget": 800
            }),
        )
        .unwrap();
    assert_eq!(direct.as_str(), Some(md.as_str()));
}

#[test]
fn pack_markdown_and_json_sanitize_identically() {
    let _home = IsolatedHome::new("task-pack-sanitize-home");
    let tmp = TempDir::new("task-pack-sanitize");
    let closing = format!("</{}>", "tool_use");
    let poisoned = format!(
        "export const poison = \"a\u{0007}b\u{2028}c\u{2029}d\";\nconst frame = \"{closing}\";\nexport const ok = 1;\n"
    );
    write_file(tmp.path(), "src/poison.ts", &poisoned);
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    let server = full_server(&tmp);

    let (is_error, md) = call_tool_text(
        &server,
        "get_task_context",
        json!({
            "task": "fix the bug in src/poison.ts",
            "mode": "pack",
            "output_format": "markdown",
            "token_budget": 800
        }),
    );
    assert!(!is_error, "{md}");
    let (is_error, json_text) = call_tool_text(
        &server,
        "get_task_context",
        json!({
            "task": "fix the bug in src/poison.ts",
            "mode": "pack",
            "token_budget": 800
        }),
    );
    assert!(!is_error, "{json_text}");
    let parsed: Value = serde_json::from_str(&json_text).unwrap();
    let expected = parsed["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == "src/poison.ts")
        .and_then(|f| f["content"].as_str())
        .expect("poison file content")
        .to_string();
    assert!(!expected.contains('\u{0007}'), "{expected:?}");
    assert!(!expected.contains('\u{2028}'), "{expected:?}");
    assert!(!expected.contains('\u{2029}'), "{expected:?}");
    assert!(!expected.contains(&closing), "{expected:?}");
    assert!(expected.contains("</to\u{200B}ol_use>"), "{expected:?}");
    assert!(md.contains(expected.trim_end()), "{md:?}");
    assert!(!md.contains('\u{0007}'), "{md:?}");
    assert!(!md.contains('\u{2028}'), "{md:?}");
    assert!(!md.contains('\u{2029}'), "{md:?}");
    assert!(!md.contains(&closing), "{md:?}");
}

#[test]
fn pack_scenario_c_metrics_fixture() {
    let _home = IsolatedHome::new("task-pack-metrics-home");
    let tmp = TempDir::from_fixture("task-pack-metrics", "ticket-gate");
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
    for i in 0..24 {
        let comment = (0..26)
            .map(|n| format!("    // subscription access_source admin vip note ticket contact {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let rel = format!("app/Services/NoiseService{i}.php");
        let content = format!(
            "<?php\n\nnamespace App\\Services;\n\nclass NoiseService{i}\n{{\n{comment}\n    public function handleSubscription{i}($ticket)\n    {{\n        return $ticket->access_source ?? 'none';\n    }}\n}}\n"
        );
        write_file(tmp.path(), &rel, &content);
    }
    for i in 0..8 {
        let body = (0..8)
            .map(|n| format!("    public function testSubscriptionAccess{i}_{n}(): void\n    {{\n        $this->getJson('/api/my/tickets')->assertOk();\n    }}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let rel = format!("tests/Feature/Noise{i}Test.php");
        let content = format!(
            "<?php\n\nnamespace Tests\\Feature;\n\nuse Tests\\TestCase;\n\nclass Noise{i}Test extends TestCase\n{{\n{body}\n}}\n"
        );
        write_file(tmp.path(), &rel, &content);
    }
    for i in 0..4 {
        let rel = format!("database/migrations/2026_01_0{i}_add_access_columns.php");
        let content = format!(
            "<?php\n\nuse Illuminate\\Database\\Migrations\\Migration;\n\nreturn new class extends Migration\n{{\n    public function up(): void\n    {{\n        // subscription access_source admin vip ticket contact {i}\n    }}\n}};\n"
        );
        write_file(tmp.path(), &rel, &content);
    }
    write_file(
        tmp.path(),
        "config/ticket_gate.php",
        "<?php\n\nreturn [\n    'subscription' => true,\n    'access_source' => 'admin',\n];\n",
    );
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    let server = full_server(&tmp);
    let p1 = "В Laravel-бэкенде мероприятия собирают тикеты, но доступ организатора к контактам тикета ограничен. Объясни, где и как реализован этот гейт доступа: укажи конкретные файлы, классы и методы, условия, при которых доступ открывается, и какие именно поля ответа API маскируются без доступа. Отметь, в каких методах контроллера и на каких маршрутах применяется эта проверка. Ничего не меняй в коде.";
    let p2 = "Расширь гейт доступа к контактам тикетов в бэкенде: доступ должен открываться также администраторам (role=admin), а в ответе GET /api/my/tickets добавь поле access_source со значениями subscription, vip, admin или none. Обнови или добавь feature-тест в tests/Feature/TicketContactGateTest.php на администратора. Проверь синтаксис изменённых PHP-файлов через php -l (не запускай phpunit и не трогай БД).";
    let gate_test_rel = "tests/Feature/TicketContactGateTest.php";
    for (label, task, budget) in [
        ("p1_16k", p1, 16_000),
        ("p1_8k", p1, 8_000),
        ("p2_16k", p2, 16_000),
        ("p2_8k", p2, 8_000),
    ] {
        let pack = server
            .call_tool(
                "get_task_context",
                json!({ "task": task, "mode": "pack", "token_budget": budget }),
            )
            .unwrap();
        let serialized = serde_json::to_string(&pack).unwrap();
        let est = pack["estimatedTokens"].as_i64().unwrap();
        let acc = trace_mcp::tools::navigation::estimate_tokens_calibrated_accurate(&serialized);
        let files = pack["files"].as_array().unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
        assert!(est <= budget, "{label} est {est} > {budget}");
        assert_eq!(
            est,
            trace_mcp::tools::navigation::estimate_tokens_calibrated_conservative(&serialized),
            "{label} est mismatch"
        );
        assert!(est >= acc, "{label} est {est} < acc {acc}");
        assert!(
            (est as f64) / (acc as f64) <= 1.3,
            "{label} ratio {}",
            est as f64 / acc as f64
        );
        // Model-facing plain-text view avoids JSON escaping and verifier fields.
        let model_text = trace_mcp::tools::navigation::format_pack_for_model(&pack);
        let json_tokens =
            trace_mcp::tools::navigation::estimate_tokens_calibrated_conservative(&serialized);
        let model_tokens =
            trace_mcp::tools::navigation::estimate_tokens_calibrated_conservative(&model_text);
        assert!(
            model_tokens < json_tokens,
            "{label} model view is not cheaper"
        );
        let saving_pct = ((json_tokens - model_tokens) as f64 / json_tokens.max(1) as f64) * 100.0;
        assert!(saving_pct >= 5.0, "{label} model saving {saving_pct:.1}%");
        if label == "p2_16k" {
            assert!(saving_pct >= 10.0, "{label} model saving {saving_pct:.1}%");
            assert!(acc <= 7521, "{label} accurate {acc} > baseline cut");
            assert!(est <= 8495, "{label} estimated {est} > baseline cut");
        }
        if label == "p1_16k" {
            assert!(acc <= 5827, "{label} accurate {acc} > baseline cut");
            let controller = files.iter().find(|f| f["path"] == controller_rel).unwrap();
            assert!(
                controller.get("truncated").is_none(),
                "{label}: {controller}"
            );
            assert!(controller["content"]
                .as_str()
                .unwrap()
                .contains("public function userHasTicketAccess"));
        }
        if label.starts_with("p2") {
            let controller = files.iter().find(|f| f["path"] == controller_rel).unwrap();
            assert!(
                controller.get("truncated").is_none(),
                "{label}: {controller}"
            );
            assert!(controller["content"]
                .as_str()
                .unwrap()
                .contains("public function accessSource"));
            let gate_test = files.iter().find(|f| f["path"] == gate_test_rel).unwrap();
            assert!(gate_test.get("truncated").is_none(), "{label}: {gate_test}");
            assert!(gate_test["content"]
                .as_str()
                .unwrap()
                .contains("TicketContactGateTest"));
            assert!(
                paths.contains(&"routes/api.php"),
                "{label} paths: {paths:?}"
            );
            assert!(
                !paths
                    .iter()
                    .any(|p| p.contains("PaymentNotificationServiceTest")),
                "{paths:?}"
            );
            assert!(
                !paths.iter().any(|p| p.contains("migrations/")),
                "{paths:?}"
            );
            assert!(!paths.iter().any(|p| p.starts_with("config/")), "{paths:?}");
            for file in files.iter().filter(|f| f["truncated"] == true) {
                let content = file["content"].as_str().unwrap();
                assert!(!content.is_empty(), "{label} empty truncated content");
                assert!(
                    !content.contains("subscription access_source admin vip note"),
                    "{content}"
                );
            }
        }
    }
}

#[test]
fn pack_keeps_check_test_and_config_files_out_of_allowed_paths() {
    let _home = IsolatedHome::new("task-pack-protected-home");
    let tmp = TempDir::new("task-pack-protected");
    let app = "const value = 1;\n";
    let test = "test(\"x\", () => {});\n";
    let helper = "process.exit(0);\n";
    let pkg = r#"{"scripts":{"test":"node tools/verify.js"}}"#;
    write_file(tmp.path(), "app.js", app);
    write_file(tmp.path(), "tests/foo.test.ts", test);
    write_file(tmp.path(), "tools/verify.js", helper);
    write_file(tmp.path(), "fixtures/input.txt", "x\n");
    write_file(tmp.path(), "package.json", pkg);
    write_file(
        tmp.path(),
        ".trace-mcp.json",
        r#"{"verify":{"run_detected":false,"checks":[{"name":"tests","command":"npm test"}],"protected_paths":["fixtures/"]}}"#,
    );
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let server = full_server(&tmp);
    let pack = server
        .call_tool(
            "get_task_context",
            json!({
                "task": "fix the bug in app.js",
                "mode": "pack",
                "files": ["tests/foo.test.ts", "tools/verify.js", "package.json", "app.js", "fixtures/input.txt"]
            }),
        )
        .unwrap();
    let paths = file_paths(&pack);
    assert!(paths.contains(&"app.js".to_string()), "{paths:?}");
    assert!(
        paths.contains(&"tests/foo.test.ts".to_string()),
        "{paths:?}"
    );
    // verify.protected_paths are hidden from the pack entirely.
    assert!(
        !paths.contains(&"fixtures/input.txt".to_string()),
        "{paths:?}"
    );
    assert_eq!(pack["allowedPaths"], json!(["app.js"]));
    let sources = pack["checkSources"].as_object().expect("checkSources");
    assert!(sources.contains_key("package.json"), "{sources:?}");
    assert!(sources.contains_key("tests/foo.test.ts"), "{sources:?}");
    assert!(sources.contains_key("tools/verify.js"), "{sources:?}");
    assert!(!sources.contains_key("app.js"), "{sources:?}");
}
