// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for the delegated one-shot `verify_patch` tool:
//! isolated-copy verification, compact results, attempt persistence/exhaustion,
//! workspace apply on pass with pre-image sha256 revalidation, config-driven
//! checks and tool-surface metadata.

#[cfg(unix)]
use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use trace_mcp::{annotations, presets, Server, ServerOptions};
use trace_testkit::{write_file, TempDir};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct Ctx {
    _guard: MutexGuard<'static, ()>,
    tmp: TempDir,
    repo: PathBuf,
    data_dir: PathBuf,
    server: Server,
}

fn setup(tag: &str) -> Ctx {
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::new(&format!("verify-patch-{tag}"));
    let repo = tmp.root().join("repo");
    let data_dir = tmp.root().join("trace-data");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&data_dir).unwrap();
    std::env::set_var("TRACE_MCP_DATA_DIR", &data_dir);
    let options = ServerOptions::from_env().with_preset("full");
    let server = Server::with_options(&repo, tmp.root().join("index.db"), options).unwrap();
    Ctx {
        _guard: guard,
        tmp,
        repo,
        data_dir,
        server,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn existing_entry(path: &str, content: &str) -> Value {
    json!({
        "path": path,
        "status": "existing",
        "sha256": sha256_hex(content.as_bytes()),
        "content": content
    })
}

fn new_entry(path: &str) -> Value {
    json!({
        "path": path,
        "status": "new",
        "content": ""
    })
}

fn write_pack(
    ctx: &Ctx,
    id: &str,
    entries: Vec<Value>,
    checks: Value,
    max_attempts: Option<i64>,
) -> PathBuf {
    let mut pack = json!({
        "packId": id,
        "task": "test task",
        "mode": "edit",
        "root": ctx.repo.to_string_lossy(),
        "base": null,
        "files": entries,
        "checks": checks,
        "maxAttempts": 3,
        "patchContract": {
            "files": "map path -> full new content",
            "edits": "array of {file, old, new} exact unique replacements"
        },
        "tokenBudget": 3000,
        "estimatedTokens": 42,
        "attempts": 0
    });
    match max_attempts {
        Some(value) => pack["maxAttempts"] = json!(value),
        None => {
            pack.as_object_mut().unwrap().remove("maxAttempts");
        }
    }
    let dir = ctx.data_dir.join("task_packs");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{id}.json"));
    fs::write(&path, serde_json::to_string_pretty(&pack).unwrap()).unwrap();
    path
}

fn call_verify(ctx: &Ctx, args: Value) -> Value {
    ctx.server
        .call_tool("verify_patch", args)
        .expect("verify_patch returns Ok payload")
}

fn log_path(ctx: &Ctx, id: &str, attempt: i64) -> PathBuf {
    ctx.data_dir
        .join("verify_logs")
        .join(id)
        .join(format!("attempt-{attempt}.log"))
}

fn pack_attempts(ctx: &Ctx, id: &str) -> i64 {
    let text =
        fs::read_to_string(ctx.data_dir.join("task_packs").join(format!("{id}.json"))).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    value["attempts"].as_i64().unwrap()
}

#[test]
fn verify_patch_isolates_patch_and_applies_only_on_pass_with_revalidation() {
    let ctx = setup("apply");
    let original = "module.exports = 1;\n";
    write_file(&ctx.repo, "app.js", original);
    let id = "aaaa000000000001";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", original), new_entry("note.txt")],
        json!([{
            "name": "check-app",
            "command": "grep -q '= 2' app.js",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let patch = json!({
        "files": {
            "app.js": "module.exports = 2;\n",
            "note.txt": "hello\n"
        }
    });

    // First call verifies in an isolated copy and does not touch the workspace.
    let first = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": patch, "apply_on_pass": false }),
    );
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["packId"], id);
    assert_eq!(first["attempt"], 1);
    assert_eq!(first["maxAttempts"], 3);
    assert_eq!(first["applied"], false);
    assert_eq!(first["next"], "apply");
    assert_eq!(first["changedFiles"], json!(["app.js", "note.txt"]));
    assert_eq!(first["checks"][0]["name"], "check-app");
    assert_eq!(first["checks"][0]["ok"], true);
    assert_eq!(first["checks"][0]["exitCode"], 0);
    assert!(first["checks"][0].get("failure").is_none());
    assert!(first.get("exhausted").is_none());
    let log1 = log_path(&ctx, id, 1);
    assert_eq!(first["logRef"], log1.to_string_lossy().as_ref());
    let log_text = fs::read_to_string(&log1).unwrap();
    assert!(log_text.contains("=== check check-app ==="), "{log_text}");
    assert!(log_text.contains("exit_code: 0"), "{log_text}");
    assert_eq!(
        fs::read_to_string(ctx.repo.join("app.js")).unwrap(),
        original
    );
    assert!(!ctx.repo.join("note.txt").exists());
    assert_eq!(pack_attempts(&ctx, id), 1);

    // Second call passes and applies to the real workspace after sha revalidation.
    let second = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": patch, "apply_on_pass": true }),
    );
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["attempt"], 2);
    assert_eq!(second["applied"], true);
    assert_eq!(second["next"], "done");
    assert!(log_path(&ctx, id, 2).is_file());
    assert_eq!(
        fs::read_to_string(ctx.repo.join("app.js")).unwrap(),
        "module.exports = 2;\n"
    );
    assert_eq!(
        fs::read_to_string(ctx.repo.join("note.txt")).unwrap(),
        "hello\n"
    );
    assert_eq!(pack_attempts(&ctx, id), 2);

    // Third call: checks pass on the current workspace copy, but the pack's
    // pre-image sha for app.js no longer matches -> stale, no write.
    let third = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": patch, "apply_on_pass": true }),
    );
    assert_eq!(third["ok"], false, "{third}");
    assert_eq!(third["error"], "stale");
    assert_eq!(third["applied"], false);
    assert_eq!(third["next"], "fix");
    assert_eq!(third["attempt"], 3);
    assert_eq!(
        fs::read_to_string(ctx.repo.join("app.js")).unwrap(),
        "module.exports = 2;\n"
    );
    assert!(log_path(&ctx, id, 3).is_file());
    assert_eq!(pack_attempts(&ctx, id), 3);
}

#[test]
fn verify_patch_edits_are_exact_and_validation_errors_do_not_count_attempts() {
    let ctx = setup("edits");
    let original = "const value = 1;\n// marker marker\n";
    write_file(&ctx.repo, "src/a.js", original);
    let id = "aaaa000000000002";
    write_pack(
        &ctx,
        id,
        vec![
            existing_entry("src/a.js", original),
            new_entry("created.txt"),
        ],
        json!([{
            "name": "check-edit",
            "command": ["sh", "-c", "grep -q 'value = 2' src/a.js && grep -q 'created' created.txt"],
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let valid_patch = json!({
        "files": { "created.txt": "seed" },
        "edits": [
            { "file": "src/a.js", "old": "const value = 1;", "new": "const value = 2;" },
            { "file": "created.txt", "old": "seed", "new": "created" }
        ]
    });
    let first = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": valid_patch, "apply_on_pass": false }),
    );
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["attempt"], 1);
    assert_eq!(first["changedFiles"], json!(["created.txt", "src/a.js"]));
    // Edits were applied in the copy only; the workspace is untouched.
    assert_eq!(
        fs::read_to_string(ctx.repo.join("src/a.js")).unwrap(),
        original
    );
    assert!(!ctx.repo.join("created.txt").exists());
    assert_eq!(pack_attempts(&ctx, id), 1);

    let invalid_cases = [
        (
            json!({ "pack_id": "unknownpack00001", "patch": {} }),
            "unknown pack",
        ),
        (
            json!({ "pack_id": id, "patch": { "files": { "../escape.txt": "x" } } }),
            "invalid path",
        ),
        (
            json!({ "pack_id": id, "patch": { "files": { "/etc/passwd": "x" } } }),
            "invalid path",
        ),
        (
            json!({ "pack_id": id, "patch": { "files": { "other.txt": "x" } } }),
            "path not allowed",
        ),
        (
            json!({ "pack_id": id, "patch": { "edits": [
                { "file": "src/a.js", "old": "not present", "new": "x" }
            ] } }),
            "old string not found",
        ),
        (
            json!({ "pack_id": id, "patch": { "edits": [
                { "file": "src/a.js", "old": "marker", "new": "x" }
            ] } }),
            "occurs 2 times",
        ),
        (
            json!({ "pack_id": id, "patch": { "edits": [
                { "file": "src/a.js", "old": "", "new": "x" }
            ] } }),
            "must not be empty",
        ),
    ];
    for (args, expected) in invalid_cases {
        let response = call_verify(&ctx, args);
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(response["next"], "fix", "{response}");
        assert_eq!(response["applied"], false, "{response}");
        let error = response["error"].as_str().unwrap_or("");
        assert!(
            error.contains(expected),
            "expected {expected:?} in {error:?}"
        );
        assert_eq!(
            pack_attempts(&ctx, id),
            1,
            "validation errors must not increment attempts: {response}"
        );
        assert!(
            !log_path(&ctx, id, 2).exists(),
            "validation errors must not run checks"
        );
    }

    // A valid patch after validation errors is attempt 2 and succeeds.
    let second = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": valid_patch, "apply_on_pass": false }),
    );
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["attempt"], 2);
    assert_eq!(pack_attempts(&ctx, id), 2);
}

#[test]
fn verify_patch_failure_attempts_exhaust_and_return_compact_failure() {
    let ctx = setup("exhaust");
    write_file(&ctx.repo, "app.js", "x\n");
    let id = "aaaa000000000003";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", "x\n")],
        json!([{
            "name": "fails",
            "command": "printf 'Error: boom happened\\n' >&2; exit 1",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let patch = json!({ "files": { "app.js": "y\n" } });

    for attempt in 1..=2 {
        let response = call_verify(
            &ctx,
            json!({ "pack_id": id, "patch": patch, "apply_on_pass": true }),
        );
        assert_eq!(response["ok"], false, "{response}");
        assert_eq!(response["attempt"], attempt);
        assert_eq!(response["next"], "fix");
        assert!(response.get("exhausted").is_none());
        assert_eq!(response["applied"], false);
        let checks = response["checks"].as_array().unwrap();
        assert_eq!(checks.len(), 2, "{response}");
        assert_eq!(checks[0]["name"], "fails");
        assert_eq!(checks[1]["name"], "node-check-app.js");
        let failure = checks[0]["failure"].as_str().unwrap();
        assert!(failure.contains("Error: boom happened"), "{failure}");
        assert!(failure.chars().count() <= 240, "{failure}");
        assert_eq!(checks[0]["exitCode"], 1);
        // Failed checks never write to the real workspace.
        assert_eq!(fs::read_to_string(ctx.repo.join("app.js")).unwrap(), "x\n");
        let log_text = fs::read_to_string(log_path(&ctx, id, attempt)).unwrap();
        assert!(log_text.contains("--- stderr ---"), "{log_text}");
        assert!(log_text.contains("Error: boom happened"), "{log_text}");
    }

    let third = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": patch, "apply_on_pass": true }),
    );
    assert_eq!(third["ok"], false, "{third}");
    assert_eq!(third["attempt"], 3);
    assert_eq!(third["exhausted"], true);
    assert_eq!(third["next"], "exhausted");
    assert_eq!(pack_attempts(&ctx, id), 3);
    assert!(log_path(&ctx, id, 3).is_file());

    // Calls after exhaustion return the last compact summary and run nothing.
    let fourth = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": patch, "apply_on_pass": true }),
    );
    assert_eq!(fourth["ok"], false, "{fourth}");
    assert_eq!(fourth["attempt"], 3);
    assert_eq!(fourth["exhausted"], true);
    assert_eq!(fourth["next"], "exhausted");
    assert_eq!(fourth["checks"].as_array().unwrap().len(), 2);
    assert!(!log_path(&ctx, id, 4).exists());
    assert_eq!(fs::read_to_string(ctx.repo.join("app.js")).unwrap(), "x\n");
    assert_eq!(pack_attempts(&ctx, id), 3);
}

#[test]
fn verify_patch_enforces_timeouts_and_caps_failure_output() {
    let ctx = setup("timeout");
    write_file(&ctx.repo, "app.js", "x\n");
    let id = "aaaa000000000004";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", "x\n")],
        json!([
            { "name": "slow", "command": "sleep 5", "timeoutMs": 100 },
            {
                "name": "noisy",
                "command": "i=0; while [ $i -lt 50 ]; do echo \"Error: noisy line $i aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"; i=$((i+1)); done; exit 2",
                "timeoutMs": 5000
            }
        ]),
        Some(3),
    );
    let started = Instant::now();
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.js": "y\n" } },
            "apply_on_pass": false
        }),
    );
    let elapsed = started.elapsed();
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["attempt"], 1);
    assert_eq!(response["next"], "fix");
    let checks = response["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 3, "{response}");
    assert_eq!(checks[0]["name"], "slow");
    assert_eq!(checks[0]["ok"], false);
    let slow_failure = checks[0]["failure"].as_str().unwrap();
    assert!(
        slow_failure.contains("timeout after 100ms"),
        "{slow_failure}"
    );
    assert_eq!(checks[1]["name"], "noisy");
    assert_eq!(checks[1]["ok"], false);
    let noisy_failure = checks[1]["failure"].as_str().unwrap();
    assert!(
        noisy_failure.contains("Error: noisy line"),
        "{noisy_failure}"
    );
    assert!(noisy_failure.chars().count() <= 240, "{noisy_failure}");
    assert_eq!(checks[2]["name"], "node-check-app.js");
    assert_eq!(checks[2]["ok"], true, "{response}");
    assert!(
        elapsed.as_millis() < 4_000,
        "timeout must kill the check quickly, took {elapsed:?}"
    );
    let log_text = fs::read_to_string(log_path(&ctx, id, 1)).unwrap();
    assert!(log_text.contains("exit_code: timeout"), "{log_text}");
    assert!(log_text.contains("=== check noisy ==="), "{log_text}");
}

#[test]
fn verify_patch_uses_config_checks_and_respects_disabled_and_max_attempts() {
    let ctx = setup("config");
    let original = "original\n";
    write_file(&ctx.repo, "app.js", original);
    write_file(
        &ctx.data_dir,
        ".config.json",
        r#"{"verify":{"checks":[{"name":"cfg-check","command":"grep -q configured app.js"}],"run_detected":false}}"#,
    );
    let id = "aaaa000000000005";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", original)],
        json!([]),
        Some(3),
    );
    let patch = json!({ "files": { "app.js": "configured\n" } });
    let first = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": patch, "apply_on_pass": false }),
    );
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["checks"][0]["name"], "cfg-check");
    assert_eq!(first["checks"][0]["ok"], true);
    assert_eq!(first["attempt"], 1);
    assert_eq!(first["changedFiles"], json!(["app.js"]));
    assert_eq!(
        fs::read_to_string(ctx.repo.join("app.js")).unwrap(),
        original
    );

    // Disabled config returns a compact error without counting an attempt.
    write_file(
        &ctx.data_dir,
        ".config.json",
        r#"{"verify":{"enabled":false}}"#,
    );
    let disabled = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": patch, "apply_on_pass": false }),
    );
    assert_eq!(disabled["ok"], false, "{disabled}");
    assert_eq!(disabled["error"], "verification disabled");
    assert_eq!(disabled["attempt"], 1);
    assert_eq!(disabled["next"], "fix");
    assert_eq!(pack_attempts(&ctx, id), 1);
    assert!(!log_path(&ctx, id, 2).exists());

    // Pack without maxAttempts falls back to config verify.max_attempts.
    write_file(
        &ctx.data_dir,
        ".config.json",
        r#"{"verify":{"max_attempts":2,"run_detected":false,"checks":[{"name":"always-fail","command":"exit 3"}]}}"#,
    );
    let id2 = "aaaa000000000006";
    write_pack(
        &ctx,
        id2,
        vec![existing_entry("app.js", original)],
        json!([]),
        None,
    );
    let second = call_verify(
        &ctx,
        json!({ "pack_id": id2, "patch": patch, "apply_on_pass": false }),
    );
    assert_eq!(second["ok"], false, "{second}");
    assert_eq!(second["maxAttempts"], 2);
    assert_eq!(second["attempt"], 1);
    assert_eq!(second["next"], "fix");
    let third = call_verify(
        &ctx,
        json!({ "pack_id": id2, "patch": patch, "apply_on_pass": false }),
    );
    assert_eq!(third["ok"], false, "{third}");
    assert_eq!(third["attempt"], 2);
    assert_eq!(third["exhausted"], true);
    assert_eq!(third["next"], "exhausted");
    let fourth = call_verify(
        &ctx,
        json!({ "pack_id": id2, "patch": patch, "apply_on_pass": false }),
    );
    assert_eq!(fourth["exhausted"], true);
    assert_eq!(fourth["attempt"], 2);
    assert!(!log_path(&ctx, id2, 3).exists());
}

#[test]
fn verify_patch_isolates_excluded_dirs_and_symlinks_top_level_node_modules() {
    let ctx = setup("copy-excludes");
    write_file(&ctx.repo, "app.js", "v1\n");
    write_file(&ctx.repo, "node_modules/pkg/index.js", "x\n");
    write_file(&ctx.repo, "vendor/lib.js", "x\n");
    write_file(&ctx.repo, "target/out.bin", "x\n");
    write_file(&ctx.repo, "dist/out.js", "x\n");
    write_file(&ctx.repo, ".git/HEAD", "ref: refs/heads/master\n");
    write_file(&ctx.repo, ".next/build.txt", "x\n");
    write_file(&ctx.repo, ".trace-mcp/state.json", "{}\n");
    let id = "aaaa000000000007";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", "v1\n")],
        json!([{
            "name": "copy-layout",
            "command": "[ -d node_modules ] && [ ! -L node_modules ] && [ -f node_modules/pkg/index.js ] && [ -d vendor ] && [ ! -L vendor ] && [ -f vendor/lib.js ] && [ -d target ] && [ ! -L target ] && [ -f target/out.bin ] && [ -d dist ] && [ ! -L dist ] && [ -f dist/out.js ] && [ ! -e .git ] && [ ! -e .next ] && [ ! -e .trace-mcp ] && echo mutated > node_modules/mutated.txt && echo mutated > vendor/mutated.txt && echo mutated > target/mutated.txt && echo mutated > dist/mutated.txt",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.js": "v2\n" } },
            "apply_on_pass": false
        }),
    );
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["checks"][0]["ok"], true);
    assert_eq!(fs::read_to_string(ctx.repo.join("app.js")).unwrap(), "v1\n");
    for dir in ["node_modules", "vendor", "target", "dist"] {
        assert!(
            !ctx.repo.join(dir).join("mutated.txt").exists(),
            "check writes leaked into real {dir}/"
        );
    }
}

#[test]
#[cfg(unix)]
fn verify_patch_copies_symlinked_top_level_dirs_without_leaking() {
    let ctx = setup("top-level-symlink");
    write_file(&ctx.repo, "app.js", "v1\n");
    write_file(&ctx.repo, "real_modules/pkg/index.js", "x\n");
    std::os::unix::fs::symlink("real_modules", ctx.repo.join("node_modules")).unwrap();
    let id = "aaaa000000000013";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", "v1\n")],
        json!([{
            "name": "mutate-deps",
            "command": "[ -d node_modules ] && [ ! -L node_modules ] && [ -f node_modules/pkg/index.js ] && echo mutated > node_modules/mutated.txt",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.js": "v2\n" } },
            "apply_on_pass": false
        }),
    );
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["checks"][0]["ok"], true);
    assert!(!ctx.repo.join("real_modules/mutated.txt").exists());
    assert!(!ctx.repo.join("node_modules/mutated.txt").exists());
}

#[test]
#[cfg(unix)]
fn verify_patch_rewrites_internal_symlinks_for_symlinked_top_level_dir() {
    let ctx = setup("top-level-symlink-internal-link");
    write_file(&ctx.repo, "app.js", "v1\n");
    write_file(&ctx.repo, "deps/node_modules/other/data.txt", "original\n");
    fs::create_dir_all(ctx.repo.join("deps/node_modules/pkg")).unwrap();
    std::os::unix::fs::symlink("../other", ctx.repo.join("deps/node_modules/pkg/link")).unwrap();
    std::os::unix::fs::symlink("deps/node_modules", ctx.repo.join("node_modules")).unwrap();
    let id = "aaaa000000000014";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", "v1\n")],
        json!([{
            "name": "resolve-internal-link",
            "command": "[ -L node_modules/pkg/link ] && [ \"$(readlink node_modules/pkg/link)\" = \"../other\" ] && grep -q original node_modules/pkg/link/data.txt && echo mutated > node_modules/pkg/link/data.txt",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.js": "v2\n" } },
            "apply_on_pass": false
        }),
    );
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["checks"][0]["ok"], true, "{response}");
    assert_eq!(
        fs::read_to_string(ctx.repo.join("deps/node_modules/other/data.txt")).unwrap(),
        "original\n"
    );
    assert!(!ctx
        .repo
        .join("deps/node_modules/other/mutated.txt")
        .exists());
}

#[test]
#[cfg(unix)]
fn verify_patch_preserves_in_repo_relative_symlinks_in_copy() {
    let ctx = setup("relative-symlink");
    write_file(&ctx.repo, "shared/base.json", "base\n");
    write_file(&ctx.repo, "src/app.js", "x\n");
    std::os::unix::fs::symlink("../shared/base.json", ctx.repo.join("src/config.json")).unwrap();
    let id = "aaaa000000000009";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("shared/base.json", "base\n")],
        json!([{
            "name": "relative-link-resolves-in-copy",
            "command": "[ -L src/config.json ] && [ \"$(readlink src/config.json)\" = \"../shared/base.json\" ] && grep -q patched src/config.json",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "shared/base.json": "patched\n" } },
            "apply_on_pass": false
        }),
    );
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["checks"][0]["ok"], true);
    assert_eq!(
        fs::read_to_string(ctx.repo.join("shared/base.json")).unwrap(),
        "base\n"
    );
    assert_eq!(
        fs::read_link(ctx.repo.join("src/config.json")).unwrap(),
        PathBuf::from("../shared/base.json")
    );
}

#[test]
#[cfg(unix)]
fn verify_patch_rejects_patch_paths_escaping_via_symlinks() {
    let ctx = setup("symlink-escape");
    let outside = ctx.tmp.root().join("outside");
    fs::create_dir_all(&outside).unwrap();
    write_file(&outside, "target.txt", "original\n");
    std::os::unix::fs::symlink(&outside, ctx.repo.join("escape")).unwrap();
    std::os::unix::fs::symlink(outside.join("target.txt"), ctx.repo.join("escape-file")).unwrap();
    let id = "aaaa000000000010";
    write_pack(
        &ctx,
        id,
        vec![new_entry("escape/evil.txt"), new_entry("escape-file")],
        json!([{
            "name": "noop",
            "command": "true",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    for (target, patch) in [
        (
            "escape/evil.txt",
            json!({ "files": { "escape/evil.txt": "evil\n" } }),
        ),
        (
            "escape-file",
            json!({ "files": { "escape-file": "evil\n" } }),
        ),
    ] {
        let response = call_verify(
            &ctx,
            json!({ "pack_id": id, "patch": patch, "apply_on_pass": true }),
        );
        assert_eq!(response["ok"], false, "{target}: {response}");
        assert_eq!(response["applied"], false, "{target}: {response}");
        assert_eq!(response["next"], "fix", "{target}: {response}");
        let error = response["error"].as_str().unwrap_or("");
        assert!(
            error.contains("escapes"),
            "{target}: expected escape error, got {error}"
        );
        assert_eq!(pack_attempts(&ctx, id), 0, "{target}");
    }
    assert!(!outside.join("evil.txt").exists());
    assert_eq!(
        fs::read_to_string(outside.join("target.txt")).unwrap(),
        "original\n"
    );
}

#[test]
fn verify_patch_treats_zero_resolved_checks_as_error() {
    let ctx = setup("no-checks");
    write_file(
        &ctx.data_dir,
        ".config.json",
        r#"{"verify":{"checks":[],"run_detected":true}}"#,
    );
    write_file(&ctx.repo, "app.ts", "export const x = 1;\n");
    let id = "aaaa000000000011";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.ts", "export const x = 1;\n")],
        json!([]),
        Some(3),
    );
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.ts": "export const x = 2;\n" } },
            "apply_on_pass": true
        }),
    );
    assert_eq!(response["ok"], false, "{response}");
    assert_eq!(response["error"], "no_checks");
    assert_eq!(response["applied"], false);
    assert_eq!(response["next"], "fix");
    assert_eq!(response["attempt"], 0);
    assert_eq!(pack_attempts(&ctx, id), 0);
    assert!(!log_path(&ctx, id, 1).exists());
    assert_eq!(
        fs::read_to_string(ctx.repo.join("app.ts")).unwrap(),
        "export const x = 1;\n"
    );
}

#[test]
fn verify_patch_filters_unchanged_auto_syntax_checks_by_name_and_argv() {
    let ctx = setup("auto-filter");
    write_file(&ctx.repo, "app.js", "console.log(1);\n");
    write_file(&ctx.repo, "tool.py", "value = 1\n");
    write_file(&ctx.repo, "style.css", "body {}\n");
    let id = "aaaa000000000018";
    write_pack(
        &ctx,
        id,
        vec![
            existing_entry("app.js", "console.log(1);\n"),
            existing_entry("tool.py", "value = 1\n"),
            existing_entry("style.css", "body {}\n"),
        ],
        json!([
            {
                "name": "node-check-app.js",
                "command": ["node", "--check", "app.js"],
                "timeoutMs": 10000
            },
            {
                "name": "python-compile-tool.py",
                "command": ["python3", "-m", "py_compile", "tool.py"],
                "timeoutMs": 10000
            },
            {
                "name": "auto-argv-check",
                "command": ["node", "--check", "--", "app.js"],
                "timeoutMs": 10000
            },
            {
                "name": "configured-check",
                "command": "true",
                "timeoutMs": 10000
            }
        ]),
        Some(3),
    );
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "style.css": "body { margin: 0; }\n" } },
            "apply_on_pass": false
        }),
    );
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["changedFiles"], json!(["style.css"]));
    let names: Vec<&str> = response["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["configured-check"], "{response}");
}

#[test]
fn verify_patch_create_mode_requires_all_new_files_before_checks_and_attempts() {
    let ctx = setup("create-missing");
    let id = "aaaa000000000015";
    let pack_path = write_pack(
        &ctx,
        id,
        vec![
            new_entry("app.js"),
            new_entry("index.html"),
            new_entry("style.css"),
        ],
        json!([{
            "name": "node-check-app.js",
            "command": ["node", "--check", "app.js"],
            "timeoutMs": 30000
        }]),
        Some(3),
    );
    let mut pack: Value = serde_json::from_str(&fs::read_to_string(&pack_path).unwrap()).unwrap();
    pack["mode"] = json!("create");
    fs::write(&pack_path, serde_json::to_string_pretty(&pack).unwrap()).unwrap();

    let partial = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "index.html": "<!doctype html>\n" } }
        }),
    );
    assert_eq!(partial["ok"], false, "{partial}");
    assert_eq!(partial["applied"], false, "{partial}");
    assert_eq!(partial["next"], "fix", "{partial}");
    assert_eq!(partial["error"], "missing new files: app.js, style.css");
    assert_eq!(partial["missingFiles"], json!(["app.js", "style.css"]));
    assert_eq!(partial["attempt"], 0);
    assert!(partial.get("checks").is_none(), "{partial}");
    assert_eq!(pack_attempts(&ctx, id), 0);
    assert!(!log_path(&ctx, id, 1).exists());
    assert!(!ctx.repo.join("index.html").exists());

    let full = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": {
                "files": {
                    "app.js": "console.log(1);\n",
                    "index.html": "<!doctype html>\n",
                    "style.css": "body {}\n"
                }
            },
            "apply_on_pass": true
        }),
    );
    assert_eq!(full["ok"], true, "{full}");
    assert_eq!(full["applied"], true, "{full}");
    assert_eq!(full["next"], "done", "{full}");
    assert_eq!(full["attempt"], 1, "{full}");
    assert_eq!(
        full["changedFiles"],
        json!(["app.js", "index.html", "style.css"])
    );
    let checks = full["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 1, "{full}");
    assert_eq!(checks[0]["name"], "node-check-app.js");
    assert_eq!(
        fs::read_to_string(ctx.repo.join("app.js")).unwrap(),
        "console.log(1);\n"
    );
    assert_eq!(
        fs::read_to_string(ctx.repo.join("style.css")).unwrap(),
        "body {}\n"
    );
}

#[test]
fn verify_patch_create_mode_wildcard_allows_safe_new_files_only() {
    let ctx = setup("create-wildcard");
    write_file(&ctx.repo, ".git/HEAD", "ref: refs/heads/main\n");
    write_file(&ctx.repo, "existing.txt", "keep\n");
    write_file(&ctx.repo, "secret.txt", "private\n");
    let id = "aaaa000000000016";
    let pack_path = write_pack(
        &ctx,
        id,
        vec![
            existing_entry("existing.txt", "keep\n"),
            new_entry("app.js"),
        ],
        json!([]),
        Some(3),
    );
    let mut pack: Value = serde_json::from_str(&fs::read_to_string(&pack_path).unwrap()).unwrap();
    pack["mode"] = json!("create");
    pack["allowedPaths"] = json!(["*", "app.js"]);
    fs::write(&pack_path, serde_json::to_string_pretty(&pack).unwrap()).unwrap();

    let missing = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "src/index.js": "console.log('ok');\n" } },
            "apply_on_pass": true
        }),
    );
    assert_eq!(missing["ok"], false, "{missing}");
    assert_eq!(missing["attempt"], 0);
    assert_eq!(missing["missingFiles"], json!(["app.js"]));
    assert!(!ctx.repo.join("src/index.js").exists());

    pack["files"][1]["optional"] = json!(true);
    fs::write(&pack_path, serde_json::to_string_pretty(&pack).unwrap()).unwrap();
    let created = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "src/index.js": "console.log('ok');\n" } },
            "apply_on_pass": true
        }),
    );
    assert_eq!(created["ok"], true, "{created}");
    assert_eq!(created["applied"], true, "{created}");
    assert_eq!(created["changedFiles"], json!(["src/index.js"]));
    assert_eq!(
        fs::read_to_string(ctx.repo.join("src/index.js")).unwrap(),
        "console.log('ok');\n"
    );

    let unlisted = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "secret.txt": "overwrite\n" } }
        }),
    );
    assert_eq!(unlisted["ok"], false, "{unlisted}");
    assert!(
        unlisted["error"]
            .as_str()
            .unwrap()
            .contains("path not allowed: secret.txt"),
        "{unlisted}"
    );
    assert_eq!(
        fs::read_to_string(ctx.repo.join("secret.txt")).unwrap(),
        "private\n"
    );

    for restricted in [
        "config/.env.local",
        "credentials.json",
        "secrets/config.yaml",
        ".git/blocked.txt",
        "nested/.GIT/blocked.txt",
    ] {
        let blocked = call_verify(
            &ctx,
            json!({
                "pack_id": id,
                "patch": { "files": { (restricted): "placeholder", "other.js": "console.log(1);" } },
                "apply_on_pass": true
            }),
        );
        assert_eq!(blocked["error"], format!("path not allowed: {restricted}"));
        assert!(!ctx.repo.join(restricted).exists());
        assert!(!ctx.repo.join("other.js").exists());
    }

    let escaping = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "../escape.js": "nope\n" } }
        }),
    );
    assert_eq!(escaping["ok"], false, "{escaping}");
    assert!(
        escaping["error"].as_str().unwrap().contains("invalid path"),
        "{escaping}"
    );
}

#[cfg(unix)]
fn write_fake_php(path: &Path, version: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body = format!(
        "#!/bin/sh\nif [ \"$1\" = \"-r\" ]; then printf '%s' '{version}'; exit 0; fi\nif [ \"$1\" = \"-v\" ]; then echo 'PHP {version}'; exit 0; fi\nexit 0\n"
    );
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
#[cfg(unix)]
fn verify_patch_adds_syntax_checks_alongside_non_empty_pack_checks() {
    let ctx = setup("syntax-with-pack-checks");
    write_file(
        &ctx.repo,
        "composer.json",
        "{\"require\":{\"php\":\"^8.0\"}}\n",
    );
    write_file(&ctx.repo, "app.js", "console.log(1);\n");
    write_file(&ctx.repo, "one.php", "<?php echo 1;\n");
    let fake_home = ctx.tmp.root().join("pack-home");
    fs::create_dir_all(&fake_home).unwrap();
    let bin_dir = ctx.tmp.root().join("pack-bin");
    let fake_php = bin_dir.join("php");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::write(
        &fake_php,
        "#!/bin/sh\nif [ \"$1\" = \"-r\" ]; then printf '8.2.0'; exit 0; fi\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&fake_php, fs::Permissions::from_mode(0o755)).unwrap();
    let id = "aaaa000000000020";
    write_pack(
        &ctx,
        id,
        vec![
            existing_entry("app.js", "console.log(1);\n"),
            existing_entry("one.php", "<?php echo 1;\n"),
        ],
        json!([{
            "name": "configured-check",
            "command": "true",
            "timeoutMs": 10000
        }]),
        Some(3),
    );

    let old_path = std::env::var_os("PATH");
    let old_home = std::env::var_os("HOME");
    let mut new_path = OsString::from(bin_dir.as_os_str());
    if let Some(old) = &old_path {
        new_path.push(":");
        new_path.push(old);
    }
    std::env::set_var("PATH", &new_path);
    std::env::set_var("HOME", &fake_home);

    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": {
                "files": {
                    "app.js": "console.log(2);\n",
                    "one.php": "<?php echo 2;\n"
                }
            },
            "apply_on_pass": false
        }),
    );

    match &old_path {
        Some(old) => std::env::set_var("PATH", old),
        None => std::env::remove_var("PATH"),
    }
    match &old_home {
        Some(old) => std::env::set_var("HOME", old),
        None => std::env::remove_var("HOME"),
    }

    assert_eq!(response["ok"], true, "{response}");
    let names: Vec<&str> = response["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["configured-check", "node-check-app.js", "php-lint-one.php"],
        "{response}"
    );
}

#[test]
#[cfg(unix)]
fn verify_patch_caps_hanging_php_probe() {
    let ctx = setup("php-probe-timeout");
    write_file(
        &ctx.repo,
        "composer.json",
        "{\"require\":{\"php\":\"^8.0\"}}\n",
    );
    write_file(&ctx.repo, "a.php", "<?php echo 1;\n");
    let bin_dir = ctx.tmp.root().join("hang-bin");
    let fake_php = bin_dir.join("php");
    fs::create_dir_all(&bin_dir).unwrap();
    fs::write(
        &fake_php,
        "#!/bin/sh\nif [ \"$1\" = \"-r\" ]; then sleep 20; exit 0; fi\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&fake_php, fs::Permissions::from_mode(0o755)).unwrap();
    let fake_home = ctx.tmp.root().join("hang-home");
    fs::create_dir_all(&fake_home).unwrap();
    let id = "aaaa000000000019";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("a.php", "<?php echo 1;\n")],
        json!([{
            "name": "php-lint-a.php",
            "command": ["php", "-l", "a.php"],
            "timeoutMs": 5000
        }]),
        Some(3),
    );

    let old_path = std::env::var_os("PATH");
    let old_home = std::env::var_os("HOME");
    let mut new_path = OsString::from(bin_dir.as_os_str());
    if let Some(old) = &old_path {
        new_path.push(":");
        new_path.push(old);
    }
    std::env::set_var("PATH", &new_path);
    std::env::set_var("HOME", &fake_home);

    let start = Instant::now();
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "a.php": "<?php echo 2;\n" } },
            "apply_on_pass": false
        }),
    );
    let elapsed = start.elapsed();

    match &old_path {
        Some(old) => std::env::set_var("PATH", old),
        None => std::env::remove_var("PATH"),
    }
    match &old_home {
        Some(old) => std::env::set_var("HOME", old),
        None => std::env::remove_var("HOME"),
    }

    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["attempt"], 1, "{response}");
    assert!(
        elapsed >= std::time::Duration::from_secs(2),
        "probe should wait up to its cap: {elapsed:?}"
    );
    assert!(
        elapsed < std::time::Duration::from_secs(10),
        "probe was not bounded: {elapsed:?}"
    );
}

#[test]
#[cfg(unix)]
fn verify_patch_filters_php_lints_to_changed_files_with_fake_php() {
    let ctx = setup("php-filter");
    let files: Vec<String> = (1..=12).map(|i| format!("lint{i}.php")).collect();
    for file in &files {
        write_file(&ctx.repo, file, "<?php echo 1;\n");
    }
    let bin_dir = ctx.tmp.root().join("fake-bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let log_path = ctx.tmp.root().join("php.log");
    let fake_php = bin_dir.join("php");
    fs::write(
        &fake_php,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\nexit 0\n",
            log_path.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake_php, fs::Permissions::from_mode(0o755)).unwrap();

    let mut checks: Vec<Value> = files
        .iter()
        .map(|file| {
            json!({
                "name": format!("php-lint-{file}"),
                "command": ["php", "-l", file],
                "timeoutMs": 10000
            })
        })
        .collect();
    checks.push(json!({
        "name": "configured-check",
        "command": "true",
        "timeoutMs": 10000
    }));
    let entries: Vec<Value> = files
        .iter()
        .map(|file| existing_entry(file, "<?php echo 1;\n"))
        .collect();
    let id = "aaaa000000000016";
    write_pack(&ctx, id, entries, json!(checks), Some(3));

    let old_path = std::env::var_os("PATH");
    let mut new_path = OsString::from(bin_dir.as_os_str());
    if let Some(old) = &old_path {
        new_path.push(":");
        new_path.push(old);
    }
    std::env::set_var("PATH", &new_path);
    let result = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": {
                "files": {
                    "lint1.php": "<?php echo 2;\n",
                    "lint2.php": "<?php echo 3;\n"
                }
            },
            "apply_on_pass": false
        }),
    );
    match &old_path {
        Some(old) => std::env::set_var("PATH", old),
        None => std::env::remove_var("PATH"),
    }

    assert_eq!(result["ok"], true, "{result}");
    assert_eq!(result["attempt"], 1, "{result}");
    let names: Vec<&str> = result["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "php-lint-lint1.php",
            "php-lint-lint2.php",
            "configured-check"
        ]
    );
    let invocations: Vec<String> = fs::read_to_string(&log_path)
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("-l "))
        .map(str::to_string)
        .collect();
    assert_eq!(
        invocations,
        vec!["-l lint1.php".to_string(), "-l lint2.php".to_string()]
    );
}

#[test]
#[cfg(unix)]
fn verify_patch_prefers_newer_herd_php_for_php_projects() {
    let ctx = setup("php-herd");
    write_file(
        &ctx.repo,
        "composer.json",
        "{\"require\":{\"php\":\"^8.0\"}}",
    );
    write_file(&ctx.repo, "a.php", "<?php echo 1;\n");
    let fake_home = ctx.tmp.root().join("fake-home");
    let herd_php = fake_home
        .join("Library")
        .join("Application Support")
        .join("Herd")
        .join("bin")
        .join("php");
    let bin_dir = ctx.tmp.root().join("fake-path");
    let path_php = bin_dir.join("php");
    write_fake_php(&herd_php, "8.2.15");
    write_fake_php(&path_php, "7.4.33");

    let id = "aaaa000000000017";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("a.php", "<?php echo 1;\n")],
        json!([{
            "name": "php-lint-a.php",
            "command": ["php", "-l", "a.php"],
            "timeoutMs": 10000
        }]),
        Some(3),
    );

    let old_path = std::env::var_os("PATH");
    let old_home = std::env::var_os("HOME");
    let mut new_path = OsString::from(bin_dir.as_os_str());
    if let Some(old) = &old_path {
        new_path.push(":");
        new_path.push(old);
    }
    std::env::set_var("PATH", &new_path);
    std::env::set_var("HOME", &fake_home);

    let first = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "a.php": "<?php echo 2;\n" } },
            "apply_on_pass": false
        }),
    );
    let log1 = fs::read_to_string(log_path(&ctx, id, 1)).unwrap();

    write_fake_php(&path_php, "8.4.0");
    let second = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "a.php": "<?php echo 3;\n" } },
            "apply_on_pass": false
        }),
    );
    let log2 = fs::read_to_string(log_path(&ctx, id, 2)).unwrap();

    match &old_path {
        Some(old) => std::env::set_var("PATH", old),
        None => std::env::remove_var("PATH"),
    }
    match &old_home {
        Some(old) => std::env::set_var("HOME", old),
        None => std::env::remove_var("HOME"),
    }

    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(second["ok"], true, "{second}");
    let expected_herd = format!("command: {} -l a.php", herd_php.display());
    assert!(log1.contains(&expected_herd), "{log1}");
    assert!(log2.contains("command: php -l a.php"), "{log2}");
}

#[test]
#[cfg(unix)]
fn verify_patch_preserves_executable_permissions() {
    let ctx = setup("exec-perms");
    let script = "#!/bin/sh\necho old\n";
    write_file(&ctx.repo, "scripts/build.sh", script);
    fs::set_permissions(
        ctx.repo.join("scripts/build.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let id = "aaaa000000000012";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("scripts/build.sh", script)],
        json!([{
            "name": "runs-executable",
            "command": "./scripts/build.sh | grep -q new",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "edits": [{ "file": "scripts/build.sh", "old": "echo old", "new": "echo new" }] },
            "apply_on_pass": true
        }),
    );
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["applied"], true, "{response}");
    assert_eq!(response["next"], "done");
    let applied = ctx.repo.join("scripts/build.sh");
    assert_eq!(
        fs::read_to_string(&applied).unwrap(),
        "#!/bin/sh\necho new\n"
    );
    let mode = fs::metadata(&applied).unwrap().permissions().mode();
    assert_ne!(mode & 0o111, 0, "executable bits lost: {mode:o}");
}

#[test]
fn verify_patch_excludes_worktree_git_pointer_file() {
    let ctx = setup("git-file");
    write_file(&ctx.repo, "app.js", "v1\n");
    // Linked worktrees store `.git` as a file pointing at the main gitdir.
    write_file(&ctx.repo, ".git", "gitdir: /tmp/unused-gitdir\n");
    let id = "aaaa000000000008";
    write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", "v1\n")],
        json!([{
            "name": "no-git-file",
            "command": "[ ! -e .git ]",
            "timeoutMs": 5000
        }]),
        Some(3),
    );
    let response = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.js": "v2\n" } },
            "apply_on_pass": false
        }),
    );
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(response["checks"][0]["ok"], true);
    assert!(ctx.repo.join(".git").is_file());
}

#[test]
fn verify_patch_tool_is_in_minimal_and_standard_as_writing_tool() {
    let ctx = setup("metadata");
    let minimal = presets::preset_members("minimal").unwrap();
    assert_eq!(minimal.len(), 10);
    assert!(minimal.contains(&"verify_patch"));
    assert!(!minimal.contains(&"register_edit"));
    let standard = presets::preset_members("standard").unwrap();
    assert!(standard.contains(&"verify_patch"));
    assert!(presets::all_preset_tools().contains("verify_patch"));
    assert_eq!(
        annotations::annotations_for("verify_patch"),
        annotations::file_writing()
    );
    assert_eq!(
        annotations::annotations_for("verify_patch")["readOnlyHint"],
        false
    );
    assert_eq!(
        annotations::annotations_for("verify_patch")["idempotentHint"],
        false
    );
    assert_eq!(
        ctx.server
            .registry()
            .names()
            .iter()
            .filter(|name| **name == "verify_patch")
            .count(),
        1
    );

    let minimal_server = Server::with_options(
        &ctx.repo,
        ctx.tmp.root().join("index-minimal.db"),
        ServerOptions::from_env().with_preset("minimal"),
    )
    .unwrap();
    let response = minimal_server
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .expect("tools/list response");
    let tools = response["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"verify_patch"), "{names:?}");
    assert!(!names.contains(&"register_edit"), "{names:?}");
    let tool = tools
        .iter()
        .find(|t| t["name"] == "verify_patch")
        .expect("verify_patch listed");
    assert_eq!(tool["annotations"], annotations::file_writing());
    assert_eq!(tool["inputSchema"]["required"], json!(["pack_id", "patch"]));
    assert_eq!(tool["inputSchema"]["type"], "object");
    assert_eq!(
        tool["inputSchema"]["properties"]["patch"]["properties"]["files"]["additionalProperties"]
            ["type"],
        "string"
    );
    assert_eq!(
        tool["inputSchema"]["properties"]["patch"]["properties"]["edits"]["items"]["required"],
        json!(["file", "old", "new"])
    );
}

#[test]
fn verify_patch_validates_arguments_pack_id_and_pack_root() {
    let ctx = setup("arg-validation");
    write_file(&ctx.repo, "app.js", "x\n");
    assert!(ctx
        .server
        .call_tool("verify_patch", json!({ "patch": {} }))
        .is_err());
    assert!(ctx
        .server
        .call_tool("verify_patch", json!({ "pack_id": "abc" }))
        .is_err());
    assert!(ctx
        .server
        .call_tool("verify_patch", json!({ "pack_id": "abc", "patch": "nope" }))
        .is_err());
    assert!(ctx
        .server
        .call_tool(
            "verify_patch",
            json!({ "pack_id": "abc", "patch": {}, "apply_on_pass": "yes" })
        )
        .is_err());

    let bad_id = call_verify(&ctx, json!({ "pack_id": "../evil", "patch": {} }));
    assert_eq!(bad_id["ok"], false, "{bad_id}");
    assert_eq!(bad_id["error"], "invalid pack_id");
    assert_eq!(bad_id["next"], "fix");

    let id = "aaaa000000000008";
    let pack_path = write_pack(
        &ctx,
        id,
        vec![existing_entry("app.js", "x\n")],
        json!([{ "name": "ok", "command": "true" }]),
        Some(3),
    );
    let mut pack: Value = serde_json::from_str(&fs::read_to_string(&pack_path).unwrap()).unwrap();
    pack["root"] = json!("/definitely/elsewhere");
    fs::write(&pack_path, serde_json::to_string_pretty(&pack).unwrap()).unwrap();
    let mismatch = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": { "files": { "app.js": "y\n" } } }),
    );
    assert_eq!(mismatch["ok"], false, "{mismatch}");
    assert_eq!(mismatch["error"], "pack root mismatch");
    assert_eq!(mismatch["attempt"], 0);
    assert_eq!(pack_attempts(&ctx, id), 0);

    let invalid_path = ctx.data_dir.join("task_packs").join("badpack.json");
    fs::write(&invalid_path, "{not json").unwrap();
    let invalid = call_verify(&ctx, json!({ "pack_id": "badpack", "patch": {} }));
    assert_eq!(invalid["ok"], false, "{invalid}");
    assert_eq!(invalid["error"], "invalid pack");
}

/// Patch `src/a.php` with a `php` on PATH that reports the files in its cwd.
fn verify_with_listing_php(ctx: &Ctx, id: &str) -> String {
    let bin_dir = ctx.tmp.root().join("listing-bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_php = bin_dir.join("php");
    let script = "#!/bin/sh\nfind . -type f | sort | tr '\\n' ' ' >&2\nexit 1\n";
    fs::write(&fake_php, script).unwrap();
    fs::set_permissions(&fake_php, fs::Permissions::from_mode(0o755)).unwrap();
    let old_path = std::env::var_os("PATH");
    let mut new_path = OsString::from(bin_dir.as_os_str());
    if let Some(old) = &old_path {
        new_path.push(":");
        new_path.push(old);
    }
    std::env::set_var("PATH", &new_path);
    let result = call_verify(
        ctx,
        json!({ "pack_id": id, "patch": { "files": { "src/a.php": "<?php echo 2;\n" } } }),
    );
    match &old_path {
        Some(old) => std::env::set_var("PATH", old),
        None => std::env::remove_var("PATH"),
    }
    result["checks"].to_string()
}

#[test]
fn verify_patch_copies_only_edited_files_for_php_lint_plans() {
    let ctx = setup("php-sparse");
    write_file(&ctx.repo, "composer.lock", "{}");
    write_file(&ctx.repo, "src/a.php", "<?php echo 1;\n");
    write_file(&ctx.repo, "src/other.php", "<?php echo 1;\n");
    let run = |id: &str, checks: Value| {
        let entries = vec![existing_entry("src/a.php", "<?php echo 1;\n")];
        write_pack(&ctx, id, entries, checks, Some(3));
        verify_with_listing_php(&ctx, id)
    };

    let seen = run("aaaa000000000030", json!([]));
    assert!(seen.contains("./src/a.php"), "{seen}");
    assert!(seen.contains("./composer.lock"), "{seen}");
    assert!(!seen.contains("other.php"), "{seen}");

    // A custom check or a toolchain directory keeps the full copy.
    let custom = json!([
        { "name": "php-lint-src/a.php", "command": ["php", "-l", "src/a.php"] },
        { "name": "custom", "command": "true" }
    ]);
    let seen = run("aaaa000000000031", custom);
    assert!(seen.contains("./src/other.php"), "{seen}");

    write_file(&ctx.repo, ".config/x", "");
    let seen = run("aaaa000000000032", json!([]));
    assert!(seen.contains("./src/other.php"), "{seen}");
}

#[test]
fn verify_patch_rejects_edits_to_check_test_and_config_files() {
    let ctx = setup("protected-check-paths");
    let app = "console.log(1);\n";
    let helper = "process.exit(0);\n";
    let test = "check(true);\n";
    let pkg = r#"{"scripts":{"test":"node tools/verify.js"}}"#;
    write_file(&ctx.repo, "app.js", app);
    write_file(&ctx.repo, "tools/verify.js", helper);
    write_file(&ctx.repo, "tests/foo.test.ts", test);
    write_file(&ctx.repo, "package.json", pkg);
    let entries = vec![
        existing_entry("app.js", app),
        existing_entry("tools/verify.js", helper),
        existing_entry("tests/foo.test.ts", test),
        existing_entry("package.json", pkg),
    ];
    let id = "aaaa000000000040";
    write_pack(
        &ctx,
        id,
        entries,
        json!([{ "name": "npm test", "command": "npm test" }]),
        Some(3),
    );
    for (file, old, new) in [
        ("tests/foo.test.ts", "check(true)", "check(false)"),
        ("tools/verify.js", "exit(0)", "exit(1)"),
        (
            "package.json",
            "node tools/verify.js",
            "node -e \"process.exit(1)\"",
        ),
    ] {
        let result = call_verify(
            &ctx,
            json!({
                "pack_id": id,
                "patch": { "edits": [{ "file": file, "old": old, "new": new }] },
                "apply_on_pass": true
            }),
        );
        assert_eq!(result["ok"], false, "{result}");
        assert_eq!(result["applied"], false, "{result}");
        let error = result["error"].as_str().unwrap_or("");
        assert!(error.contains("defines the"), "{file}: {error}");
    }
    let ok = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "edits": [{ "file": "app.js", "old": "console.log(1)", "new": "console.log(2)" }] },
            "apply_on_pass": true
        }),
    );
    assert_eq!(ok["ok"], true, "{ok}");
    assert_eq!(ok["applied"], true, "{ok}");
}

#[test]
fn verify_patch_blocks_dot_paths_in_create_mode_and_honors_protected_paths() {
    let ctx = setup("protected-config");
    write_file(&ctx.repo, "README.md", "mine\n");
    write_file(&ctx.repo, "fixtures/input.txt", "x\n");
    write_file(
        &ctx.repo,
        ".trace-mcp.json",
        r#"{"verify":{"protected_paths":["fixtures/"]}}"#,
    );
    let id = "aaaa000000000041";
    let entries = vec![
        new_entry("app.js"),
        existing_entry("fixtures/input.txt", "x\n"),
    ];
    write_pack(
        &ctx,
        id,
        entries,
        json!([{ "name": "ok", "command": "true" }]),
        Some(3),
    );
    // Force mode=create with a wildcard for the dot-path check.
    let pack_path = ctx.data_dir.join("task_packs").join(format!("{id}.json"));
    let mut pack: Value = serde_json::from_str(&fs::read_to_string(&pack_path).unwrap()).unwrap();
    pack["mode"] = json!("create");
    pack["allowedPaths"] = json!(["*", "app.js", "fixtures/input.txt"]);
    fs::write(&pack_path, serde_json::to_string_pretty(&pack).unwrap()).unwrap();

    let dot = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.js": "console.log(1);\n", ".claude/settings.json": "{}" } },
            "apply_on_pass": true
        }),
    );
    assert_eq!(dot["ok"], false, "{dot}");
    assert_eq!(dot["applied"], false, "{dot}");
    assert!(
        dot["error"]
            .as_str()
            .unwrap_or("")
            .contains("automation dot-path"),
        "{dot}"
    );

    let protected = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.js": "console.log(1);\n", "fixtures/input.txt": "y\n" } },
            "apply_on_pass": true
        }),
    );
    assert_eq!(protected["ok"], false, "{protected}");
    assert!(
        protected["error"]
            .as_str()
            .unwrap_or("")
            .contains("defines the checks and is read-only"),
        "{protected}"
    );

    // First-time manifest scaffold in create mode is still allowed.
    let scaffold = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "files": { "app.js": "console.log(1);\n", "package.json": "{\"scripts\":{}}\n" } },
            "apply_on_pass": true
        }),
    );
    assert_eq!(scaffold["ok"], true, "{scaffold}");
    assert_eq!(scaffold["applied"], true, "{scaffold}");
}

#[test]
fn verify_patch_refuses_check_source_changed_after_pack() {
    let ctx = setup("check-sources");
    let app = "const a = 1;\n";
    let pkg = r#"{"scripts":{"test":"node -e \"process.exit(0)\""}}"#;
    write_file(&ctx.repo, "app.js", app);
    write_file(&ctx.repo, "package.json", pkg);
    let id = "aaaa000000000042";
    let pack_path = write_pack(
        &ctx,
        id,
        vec![
            existing_entry("app.js", app),
            existing_entry("package.json", pkg),
        ],
        json!([{ "name": "npm test", "command": "npm test" }]),
        Some(3),
    );
    let mut pack: Value = serde_json::from_str(&fs::read_to_string(&pack_path).unwrap()).unwrap();
    pack["checkSources"] = json!({ "package.json": sha256_hex(pkg.as_bytes()) });
    fs::write(&pack_path, serde_json::to_string_pretty(&pack).unwrap()).unwrap();
    // Change the manifest between pack build and verify.
    write_file(
        &ctx.repo,
        "package.json",
        r#"{"scripts":{"test":"node -e \"process.exit(1)\""}}"#,
    );
    let result = call_verify(
        &ctx,
        json!({
            "pack_id": id,
            "patch": { "edits": [{ "file": "app.js", "old": "a = 1", "new": "a = 2" }] },
            "apply_on_pass": true
        }),
    );
    assert_eq!(result["ok"], false, "{result}");
    assert_eq!(result["applied"], false, "{result}");
    assert_eq!(result["next"], "agent", "{result}");
    assert!(
        result["error"]
            .as_str()
            .unwrap_or("")
            .contains("check source changed since pack was built: package.json"),
        "{result}"
    );
}

#[test]
fn verify_patch_check_sources_compare_against_workspace_for_sparse_php_plan() {
    let ctx = setup("php-sparse-check-sources");
    let source = "<?php echo 1;\n";
    let linked = "<?php echo 0;\n";
    write_file(&ctx.repo, "composer.lock", "{}");
    write_file(&ctx.repo, "src/a.php", source);
    write_file(&ctx.repo, "tests/Feature/FooTest.php", linked);
    let id = "aaaa000000000033";
    let pack_path = write_pack(
        &ctx,
        id,
        vec![existing_entry("src/a.php", source)],
        json!([{ "name": "php-lint-src/a.php", "command": ["php", "-l", "src/a.php"] }]),
        Some(3),
    );
    let mut pack: Value = serde_json::from_str(&fs::read_to_string(&pack_path).unwrap()).unwrap();
    pack["checkSources"] = json!({ "tests/Feature/FooTest.php": sha256_hex(linked.as_bytes()) });
    fs::write(&pack_path, serde_json::to_string_pretty(&pack).unwrap()).unwrap();

    // The sparse PHP-lint copy does not contain tests/, but the snapshot is
    // compared against the real workspace where it exists and is unchanged.
    let seen = verify_with_listing_php(&ctx, id);
    assert!(seen.contains("./src/a.php"), "{seen}");
    assert!(!seen.contains("check source changed"), "{seen}");

    // A genuine change in the workspace is still caught.
    write_file(&ctx.repo, "tests/Feature/FooTest.php", "<?php echo 1;\n");
    let changed = call_verify(
        &ctx,
        json!({ "pack_id": id, "patch": { "files": { "src/a.php": "<?php echo 2;\n" } } }),
    );
    assert_eq!(changed["ok"], false, "{changed}");
    assert_eq!(changed["next"], "agent", "{changed}");
    assert!(
        changed["error"]
            .as_str()
            .unwrap_or("")
            .contains("check source changed since pack was built: tests/Feature/FooTest.php"),
        "{changed}"
    );
}
