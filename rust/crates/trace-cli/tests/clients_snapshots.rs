// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Per-client-format snapshot tests for the 21-client config writers (WP-K).
//!
//! Each scenario seeds a real temp `HOME` / project with an input fixture from
//! `rust/fixtures/wp-k/inputs/`, runs `trace clients update ...` as a real
//! subprocess, normalizes temp paths to `<HOME>` / `<PROJECT>`, and compares
//! the written config byte-for-byte with `rust/fixtures/wp-k/snapshots/`.
//!
//! Refresh snapshots intentionally with:
//!   UPDATE_WPK_SNAPSHOTS=1 cargo test -p trace-cli --test clients_snapshots

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use trace_testkit::{fixture_path, TempDir};

fn trace_bin() -> &'static str {
    env!("CARGO_BIN_EXE_trace")
}

struct Sandbox {
    tmp: TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.path().join("home");
        let project = tmp.path().join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        Self { tmp, home, project }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(trace_bin())
            .args(args)
            .env("HOME", &self.home)
            .env("TRACE_MCP_HOME", self.home.join(".trace"))
            .env("PATH", self.tmp.path().join("empty-bin"))
            .env_remove("TRACE_MCP_ENGINE")
            .env_remove("TRACE_ENGINE")
            .env_remove("TRACE_MCP_NO_RUST")
            .env_remove("TRACE_MCP_RUST_BIN")
            .env_remove("TRACE_MCP_AO_BIN")
            .env_remove("TRACE_MCP_AO_CLI")
            .env_remove("AO_INSTALL_BIN_DIR")
            .env_remove("HERMES_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("APPDATA")
            .env_remove("TWEAKCC_CONFIG_DIR")
            .env_remove("TRACE_MCP_DATA_DIR")
            .env_remove("TRACE_HOME")
            .env_remove("USERPROFILE")
            .output()
            .expect("spawn trace")
    }

    fn run_ok(&self, args: &[&str]) -> Output {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "trace {args:?} failed: status={:?}\nstdout: {}\nstderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }
}

fn normalize(text: &str, home: &Path, project: &Path) -> String {
    let mut out = text.replace("\r\n", "\n");
    // Normalise Windows path separators/JSON escaping for cross-OS snapshots.
    out = out.replace("\\\\", "/").replace('\\', "/");
    let home_f = home.to_string_lossy().replace('\\', "/");
    let project_f = project.to_string_lossy().replace('\\', "/");
    out = out.replace(&project_f, "<PROJECT>");
    out = out.replace(&home_f, "<HOME>");
    // temp root itself can appear in Warp-style snippets only; be safe.
    out
}

fn snapshots_dir() -> PathBuf {
    fixture_path("wp-k/snapshots")
}

fn assert_snapshot(name: &str, actual: &str) {
    let path = snapshots_dir().join(name);
    if std::env::var("UPDATE_WPK_SNAPSHOTS").is_ok() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, actual).unwrap();
        return;
    }
    let expected = fs::read_to_string(&path).unwrap_or_else(|err| {
        panic!(
            "missing snapshot {} ({err}); run UPDATE_WPK_SNAPSHOTS=1 cargo test -p trace-cli --test clients_snapshots",
            path.display()
        )
    });
    assert_eq!(
        actual,
        expected,
        "snapshot mismatch for {} (run UPDATE_WPK_SNAPSHOTS=1 to refresh)",
        path.display()
    );
}

fn seed(sandbox: &Sandbox, home_rel: &str, input_fixture: &str) -> PathBuf {
    let target = sandbox.home.join(home_rel);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::copy(
        fixture_path(&format!("wp-k/inputs/{input_fixture}")),
        &target,
    )
    .unwrap();
    target
}

fn status_json(sandbox: &Sandbox, args: &[&str]) -> Value {
    let out = sandbox.run_ok(args);
    serde_json::from_slice(&out.stdout).expect("valid JSON")
}

#[test]
fn amp_jsonc_snapshot_preserves_comments_and_migrates_legacy() {
    let sb = Sandbox::new("wpk-amp");
    let path = seed(
        &sb,
        ".config/amp/settings.jsonc",
        "amp-settings.jsonc.fixture",
    );
    let out = sb.run_ok(&["clients", "update", "amp", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "updated");
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("amp.settings.jsonc.snapshot", &actual);
    assert!(actual.contains("// AMP user config"), "{actual}");
    assert!(actual.contains("// trailing comment"), "{actual}");
    assert!(!actual.contains("trace-mcp"), "{actual}");

    let status = status_json(&sb, &["clients", "status", "--json", "--client", "amp"]);
    assert_eq!(status["statuses"][0]["status"], "up_to_date");
    assert_eq!(status["statuses"][0]["pickup"], "restart-session");

    // Removal keeps comments around surviving keys.
    let out = sb.run_ok(&["clients", "disconnect", "amp", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "removed");
    let removed = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert!(removed.contains("// AMP user config"), "{removed}");
    assert!(removed.contains("\"theme\": \"dark\""), "{removed}");
    assert!(!removed.contains("\"trace\""), "{removed}");
    // Second disconnect is idempotent absence.
    let out = sb.run_ok(&["clients", "disconnect", "amp", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "already_absent");
}

#[test]
fn zed_jsonc_snapshot_stamps_source_custom() {
    let sb = Sandbox::new("wpk-zed");
    let path = seed(
        &sb,
        ".config/zed/settings.json",
        "zed-settings.json.fixture",
    );
    sb.run_ok(&["clients", "update", "zed", "--json"]);
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("zed.settings.json.snapshot", &actual);
    assert!(actual.contains("// Zed settings"), "{actual}");
    assert!(actual.contains("\"source\": \"custom\""), "{actual}");
    assert!(!actual.contains("trace-mcp"), "{actual}");

    // An entry lacking `source` but otherwise correct still grades up_to_date
    // (source is deliberately not compared; TS parity).
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("\"source\": \"custom\",\n", "");
    fs::write(&path, edited).unwrap();
    let status = status_json(&sb, &["clients", "status", "--json", "--client", "zed"]);
    assert_eq!(status["statuses"][0]["status"], "up_to_date");
}

#[test]
fn opencode_jsonc_snapshot_preserves_comments_deviation() {
    let sb = Sandbox::new("wpk-opencode");
    let path = seed(
        &sb,
        ".config/opencode/opencode.jsonc",
        "opencode.jsonc.fixture",
    );
    sb.run_ok(&["clients", "update", "opencode", "--json"]);
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("opencode.jsonc.snapshot", &actual);
    // Intentional deviation from TS: comments/formatting are preserved on
    // OpenCode writes (TS normalizes via atomicWriteJson and drops comments).
    assert!(actual.contains("// OpenCode settings"), "{actual}");
    assert!(actual.contains("\"$schema\""), "{actual}");
    assert!(actual.contains("\"type\": \"local\""), "{actual}");
    assert!(!actual.contains("trace-mcp"), "{actual}");
    let parsed: Value = jsonc_parse(&actual);
    assert_eq!(parsed["mcp"]["trace"]["command"][1], "serve");
    assert_eq!(parsed["mcp"]["trace"]["enabled"], true);
}

/// Small helper: strip // line comments for asserting against JSONC snapshots.
fn jsonc_parse(text: &str) -> Value {
    let stripped: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    serde_json::from_str(&stripped)
        .unwrap_or_else(|e| panic!("invalid JSONC snapshot: {e}\n{text}"))
}

#[test]
fn codex_toml_snapshot_preserves_comments_and_replaces_legacy() {
    let sb = Sandbox::new("wpk-codex");
    let path = seed(&sb, ".codex/config.toml", "codex-config.toml.fixture");
    let out = sb.run_ok(&["clients", "update", "codex", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "updated");
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("codex.config.toml.snapshot", &actual);
    assert!(actual.contains("# Codex config"), "{actual}");
    assert!(actual.contains("[profiles.dev]"), "{actual}");
    assert!(!actual.contains("trace-mcp"), "{actual}");
    assert!(actual.contains("[mcp_servers.trace]"), "{actual}");
    let status = status_json(&sb, &["clients", "status", "--json", "--client", "codex"]);
    assert_eq!(status["statuses"][0]["status"], "up_to_date");
}

#[test]
fn hermes_yaml_snapshot_preserves_comments_and_defaults() {
    let sb = Sandbox::new("wpk-hermes");
    let path = seed(&sb, ".hermes/config.yaml", "hermes-config.yaml.fixture");
    let out = sb.run_ok(&["clients", "update", "hermes", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "updated");
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("hermes.config.yaml.snapshot", &actual);
    assert!(actual.contains("# Hermes config"), "{actual}");
    assert!(actual.contains("timeout: 180"), "{actual}");
    assert!(actual.contains("connect_timeout: 120"), "{actual}");
    assert!(!actual.contains("trace-mcp"), "{actual}");
    assert!(actual.contains("other:"), "{actual}");
    let status = status_json(&sb, &["clients", "status", "--json", "--client", "hermes"]);
    assert_eq!(status["statuses"][0]["status"], "up_to_date");
}

#[test]
fn claude_standard_json_snapshot_migrates_legacy_key() {
    let sb = Sandbox::new("wpk-claude");
    let path = seed(&sb, ".claude.json", "claude-mcp.json.fixture");
    let out = sb.run_ok(&["clients", "update", "claude-code", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "updated");
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("claude.mcp.json.snapshot", &actual);
    let parsed: Value = serde_json::from_str(&actual.replace("<HOME>", "/home")).unwrap();
    assert_eq!(
        parsed["mcpServers"]["trace"]["command"],
        "/home/.trace/bin/trace"
    );
    assert_eq!(parsed["mcpServers"]["trace"]["args"][0], "serve");
    assert!(parsed["mcpServers"]["trace"].get("cwd").is_none());
    assert!(parsed["mcpServers"].get("trace-mcp").is_none());
    assert_eq!(parsed["mcpServers"]["other"]["command"], "other");
    assert_eq!(parsed["theme"], "dark");

    let status = status_json(
        &sb,
        &["clients", "status", "--json", "--client", "claude-code"],
    );
    assert_eq!(status["statuses"][0]["status"], "up_to_date");
    assert_eq!(status["statuses"][0]["hook"], "missing");
    assert_eq!(status["statuses"][0]["level"], "base");
}

#[test]
fn factory_droid_project_snapshot_has_type_stdio_and_cwd() {
    let sb = Sandbox::new("wpk-factory");
    let path = sb.project.join(".factory/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(
        fixture_path("wp-k/inputs/factory-project.json.fixture"),
        &path,
    )
    .unwrap();
    let project = sb.project.to_string_lossy().to_string();
    sb.run_ok(&[
        "clients",
        "update",
        "factory-droid",
        "--scope",
        "project",
        "--project",
        &project,
        "--json",
    ]);
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("factory-droid.project.json.snapshot", &actual);
    let parsed: Value = serde_json::from_str(
        &actual
            .replace("<HOME>", "/home")
            .replace("<PROJECT>", "/project"),
    )
    .unwrap();
    assert_eq!(parsed["mcpServers"]["trace"]["type"], "stdio");
    assert_eq!(parsed["mcpServers"]["trace"]["cwd"], "/project");
    assert!(parsed["mcpServers"].get("trace-mcp").is_none());
}

#[test]
fn cursor_project_snapshot_adds_cwd() {
    let sb = Sandbox::new("wpk-cursor");
    let path = sb.project.join(".cursor/mcp.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(
        fixture_path("wp-k/inputs/cursor-project.json.fixture"),
        &path,
    )
    .unwrap();
    let project = sb.project.to_string_lossy().to_string();
    sb.run_ok(&[
        "clients",
        "update",
        "cursor",
        "--scope",
        "project",
        "--project",
        &project,
        "--json",
    ]);
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("cursor.project.json.snapshot", &actual);
    let parsed: Value = serde_json::from_str(
        &actual
            .replace("<HOME>", "/home")
            .replace("<PROJECT>", "/project"),
    )
    .unwrap();
    assert_eq!(parsed["mcpServers"]["trace"]["cwd"], "/project");
    assert!(parsed["mcpServers"].get("trace-mcp").is_none());
}

#[test]
fn claude_code_project_snapshot_omits_cwd() {
    let sb = Sandbox::new("wpk-claude-project");
    let path = sb.project.join(".mcp.json");
    fs::copy(
        fixture_path("wp-k/inputs/claude-project.mcp.json.fixture"),
        &path,
    )
    .unwrap();
    let project = sb.project.to_string_lossy().to_string();
    sb.run_ok(&[
        "clients",
        "update",
        "claude-code",
        "--scope",
        "project",
        "--project",
        &project,
        "--json",
    ]);
    let actual = normalize(&fs::read_to_string(&path).unwrap(), &sb.home, &sb.project);
    assert_snapshot("claude-code.project.json.snapshot", &actual);
    let parsed: Value = serde_json::from_str(&actual.replace("<HOME>", "/home")).unwrap();
    assert!(parsed["mcpServers"]["trace"].get("cwd").is_none());
    assert!(parsed["mcpServers"].get("trace-mcp").is_none());
}
