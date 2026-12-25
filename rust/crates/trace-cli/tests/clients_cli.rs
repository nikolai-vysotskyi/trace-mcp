// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end CLI contract tests for `trace clients ...` and `trace launcher ...`
//! (WP-K): status shapes/stale reasons, update/disconnect exit codes and
//! idempotence, project/global cwd rules, hook/level detection, legacy
//! tool-prefix migration, Orchestrator connector commands, and launcher.env
//! engine selection.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{json, Value};
use trace_testkit::{contract_path, TempDir};

fn trace_bin() -> &'static str {
    env!("CARGO_BIN_EXE_trace")
}

const ALL_IDS: [&str; 21] = [
    "claude-code",
    "claw-code",
    "claude-desktop",
    "cursor",
    "windsurf",
    "continue",
    "junie",
    "jetbrains-ai",
    "codex",
    "hermes",
    "amp",
    "warp",
    "factory-droid",
    "cline",
    "kilocode",
    "antigravity",
    "minimax-code",
    "zed",
    "kimi",
    "opencode",
    "orchestrator",
];

struct Sandbox {
    tmp: TempDir,
    home: PathBuf,
    project: PathBuf,
    empty_path: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        let tmp = TempDir::new(tag);
        let home = tmp.path().join("home");
        let project = tmp.path().join("project");
        let empty_path = tmp.path().join("empty-bin");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&empty_path).unwrap();
        Self {
            tmp,
            home,
            project,
            empty_path,
        }
    }

    fn home_file(&self, rel: &str) -> PathBuf {
        let path = self.home.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    fn project_file(&self, rel: &str) -> PathBuf {
        let path = self.project.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    fn base_command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(trace_bin());
        cmd.args(args)
            .env("HOME", &self.home)
            .env("TRACE_MCP_HOME", self.home.join(".trace"))
            .env("PATH", &self.empty_path)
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
            .env_remove("USERPROFILE");
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        self.base_command(args).output().expect("spawn trace")
    }

    fn run_env(&self, args: &[&str], envs: &[(&str, &str)], real_path: bool) -> Output {
        let mut cmd = self.base_command(args);
        for (key, value) in envs {
            cmd.env(key, value);
        }
        if real_path {
            if let Ok(path) = std::env::var("PATH") {
                cmd.env("PATH", path);
            }
        }
        cmd.output().expect("spawn trace")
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

    fn json(&self, args: &[&str]) -> Value {
        let out = self.run_ok(args);
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "invalid JSON from trace {args:?}: {e}\n{}",
                String::from_utf8_lossy(&out.stdout)
            )
        })
    }

    fn launcher(&self) -> String {
        self.home
            .join(".trace")
            .join("bin")
            .join(if cfg!(windows) { "trace.cmd" } else { "trace" })
            .to_string_lossy()
            .to_string()
    }
}

fn status_row<'a>(statuses: &'a Value, client: &str) -> &'a Value {
    statuses["statuses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["client"] == client)
        .unwrap_or_else(|| panic!("missing status row for {client}"))
}

fn trace_entry(cmd: &str, extra: Value) -> Value {
    let mut entry = json!({ "command": cmd, "args": ["serve"] });
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            entry[k] = v;
        }
    }
    entry
}

#[test]
fn status_lists_21_clients_in_order_and_matches_compatibility_matrix() {
    let sb = Sandbox::new("cli-status-all");
    let project = sb.project.to_string_lossy().to_string();
    let out = sb.json(&["clients", "status", "--json", "--project", &project]);
    assert_eq!(out["scope"], "global");
    assert_eq!(out["projectRoot"], project.as_str());
    let statuses = out["statuses"].as_array().unwrap();
    assert_eq!(statuses.len(), 21);
    let ids: Vec<&str> = statuses
        .iter()
        .map(|row| row["client"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ALL_IDS);

    // Matrix contract must cover exactly the same 21 identifiers and pickup codes.
    let matrix: Value = serde_json::from_str(
        &fs::read_to_string(contract_path("wp-k-client-config-matrix.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(matrix["clientCount"], 21);
    let matrix_clients = matrix["clients"].as_array().unwrap();
    assert_eq!(matrix_clients.len(), 21);
    for (idx, row) in statuses.iter().enumerate() {
        let mc = &matrix_clients[idx];
        assert_eq!(mc["id"], row["client"], "matrix order mismatch at {idx}");
        assert_eq!(
            mc["pickup"], row["pickup"],
            "pickup mismatch for {}",
            row["client"]
        );
        assert_eq!(mc["writes"], row["configPath"].is_string());
    }
    // Scope class accounting: 11 project-capable + 8 always-global + 2 manual.
    assert_eq!(
        matrix["scopeClasses"]["projectCapable"]
            .as_array()
            .unwrap()
            .len(),
        11
    );
    assert_eq!(
        matrix["scopeClasses"]["alwaysGlobal"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    assert_eq!(
        matrix["scopeClasses"]["manualOnly"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Manual-only clients are unmanageable with no config path and no pickup.
    for manual in ["jetbrains-ai", "warp"] {
        let row = status_row(&out, manual);
        assert_eq!(row["status"], "unmanageable");
        assert!(row["configPath"].is_null());
        assert!(row["pickup"].is_null());
        assert_eq!(row["configExists"], false);
    }
    // All rows carry the status contract fields; unconfigured rows have no level.
    for row in statuses {
        for key in [
            "client",
            "configPath",
            "status",
            "hook",
            "pickup",
            "level",
            "configExists",
        ] {
            assert!(row.get(key).is_some(), "row missing {key}: {row}");
        }
        assert!(
            row.get("staleReason").is_none(),
            "no stale reason expected: {row}"
        );
        assert!(row["level"].is_null());
        if row["client"] == "jetbrains-ai" || row["client"] == "warp" {
            assert_eq!(row["status"], "unmanageable");
        } else {
            assert_eq!(row["status"], "missing");
            assert!(row["configPath"].is_string());
        }
        assert_eq!(row["configExists"], false);
    }
    assert_eq!(status_row(&out, "claude-code")["hook"], "missing");
    assert_eq!(status_row(&out, "cursor")["hook"], "na");
    assert_eq!(status_row(&out, "claude-code")["pickup"], "restart-session");
    assert_eq!(status_row(&out, "cline")["pickup"], "hot-reload");
    assert_eq!(status_row(&out, "windsurf")["pickup"], "reload-window");
    assert_eq!(status_row(&out, "cursor")["pickup"], "restart-app");
}

#[test]
fn status_reports_stale_reasons_across_formats() {
    let sb = Sandbox::new("cli-status-stale");
    let launcher = sb.launcher();

    // cursor: wrong command -> command
    fs::write(
        sb.home_file(".cursor/mcp.json"),
        serde_json::to_string(
            &json!({"mcpServers": {"trace": trace_entry("/old/trace", json!({}))}}),
        )
        .unwrap(),
    )
    .unwrap();
    // windsurf: correct trace + lingering legacy -> legacy-key
    fs::write(
        sb.home_file(".windsurf/mcp.json"),
        serde_json::to_string(&json!({"mcpServers": {
            "trace": trace_entry(&launcher, json!({})),
            "trace-mcp": {"command": "/old/trace", "args": ["serve"]}
        }}))
        .unwrap(),
    )
    .unwrap();
    // continue: stale alwaysLoad: true -> alwaysLoad
    fs::write(
        sb.home_file(".continue/mcpServers/mcp.json"),
        serde_json::to_string(
            &json!({"mcpServers": {"trace": trace_entry(&launcher, json!({"alwaysLoad": true}))}}),
        )
        .unwrap(),
    )
    .unwrap();
    // junie: global entry with cwd -> cwd
    fs::write(
        sb.home_file(".junie/mcp/mcp.json"),
        serde_json::to_string(
            &json!({"mcpServers": {"trace": trace_entry(&launcher, json!({"cwd": "/wrong"}))}}),
        )
        .unwrap(),
    )
    .unwrap();
    // kimi: env drift -> env
    fs::write(
        sb.home_file(".kimi/mcp.json"),
        serde_json::to_string(
            &json!({"mcpServers": {"trace": trace_entry(&launcher, json!({"env": {"A": "B"}}))}}),
        )
        .unwrap(),
    )
    .unwrap();
    // claude-code: malformed JSON -> missing (present parse fails)
    fs::write(sb.home_file(".claude.json"), "{ invalid").unwrap();
    // amp: legacy only -> stale fields (TS amp pinpoint is coarse)
    fs::write(
        sb.home_file(".config/amp/settings.jsonc"),
        "{\n  // keep\n  \"amp.mcpServers\": { \"trace-mcp\": { \"command\": \"/old/trace\", \"args\": [\"serve\"] } }\n}\n",
    )
    .unwrap();
    // zed: correct entry without source -> up_to_date
    fs::write(
        sb.home_file(".config/zed/settings.json"),
        serde_json::to_string(
            &json!({"context_servers": {"trace": {"command": launcher, "args": ["serve"]}}}),
        )
        .unwrap(),
    )
    .unwrap();
    // factory-droid: missing type -> stale fields
    fs::write(
        sb.home_file(".factory/mcp.json"),
        serde_json::to_string(
            &json!({"mcpServers": {"trace": {"command": launcher, "args": ["serve"]}}}),
        )
        .unwrap(),
    )
    .unwrap();
    // hermes: wrong command -> stale fields
    fs::write(
        sb.home_file(".hermes/config.yaml"),
        "mcp_servers:\n  trace:\n    command: /old/trace\n    args:\n    - serve\n",
    )
    .unwrap();
    // codex: correct section but wrong args -> args
    fs::write(
        sb.home_file(".codex/config.toml"),
        format!("[mcp_servers.trace]\ncommand = \"{launcher}\"\nargs = [\"wrong\"]\n"),
    )
    .unwrap();
    // opencode: correct shape but enabled=false -> enabled
    fs::write(
        sb.home_file(".config/opencode/opencode.json"),
        serde_json::to_string(&json!({"mcp": {"trace": {"type": "local", "command": [launcher, "serve"], "enabled": false}}})).unwrap(),
    )
    .unwrap();
    // antigravity: trace: null falls back to a truthy legacy entry -> stale
    // legacy-key (not missing); report shows the migration chance.
    fs::write(
        sb.home_file(".gemini/config/mcp_config.json"),
        serde_json::to_string(&json!({"mcpServers": {
            "trace": null,
            "trace-mcp": {"command": "/old/trace", "args": ["serve"]}
        }}))
        .unwrap(),
    )
    .unwrap();

    let out = sb.json(&["clients", "status", "--json"]);
    let reason = |client: &str| {
        status_row(&out, client)["staleReason"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let status = |client: &str| {
        status_row(&out, client)["status"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(status("cursor"), "stale");
    assert_eq!(reason("cursor"), "command");
    assert_eq!(reason("windsurf"), "legacy-key");
    assert_eq!(reason("continue"), "alwaysLoad");
    assert_eq!(reason("junie"), "cwd");
    assert_eq!(reason("kimi"), "env");
    assert_eq!(status("claude-code"), "missing");
    assert!(status_row(&out, "claude-code").get("staleReason").is_none());
    assert_eq!(status("amp"), "stale");
    assert_eq!(reason("amp"), "fields");
    assert_eq!(status("zed"), "up_to_date");
    assert_eq!(status("factory-droid"), "stale");
    assert_eq!(reason("factory-droid"), "fields");
    assert_eq!(status("hermes"), "stale");
    assert_eq!(reason("hermes"), "fields");
    assert_eq!(status("codex"), "stale");
    assert_eq!(reason("codex"), "args");
    assert_eq!(status("opencode"), "stale");
    assert_eq!(reason("opencode"), "enabled");
    assert_eq!(status("antigravity"), "stale");
    assert_eq!(reason("antigravity"), "legacy-key");

    // Now update codex/opencode/zed programmatically via CLI and confirm healed.
    sb.run_ok(&["clients", "update", "codex", "opencode", "--json"]);
    let out = sb.json(&["clients", "status", "--json", "--client", "codex,opencode"]);
    assert_eq!(status_row(&out, "codex")["status"], "up_to_date");
    assert_eq!(status_row(&out, "opencode")["status"], "up_to_date");
}

#[test]
fn opencode_and_zed_more_drift_reasons() {
    let sb = Sandbox::new("cli-status-drift2");
    let launcher = sb.launcher();
    // opencode wrong type -> type
    fs::write(
        sb.home_file(".config/opencode/opencode.jsonc"),
        serde_json::to_string(
            &json!({"mcp": {"trace": {"type": "remote", "command": [launcher, "serve"]}}}),
        )
        .unwrap(),
    )
    .unwrap();
    let out = sb.json(&["clients", "status", "--json", "--client", "opencode"]);
    assert_eq!(status_row(&out, "opencode")["staleReason"], "type");
    // opencode wrong command -> command; missing enabled defaults true (valid)
    fs::write(
        sb.home_file(".config/opencode/opencode.jsonc"),
        serde_json::to_string(
            &json!({"mcp": {"trace": {"type": "local", "command": [launcher, "wrong"]}}}),
        )
        .unwrap(),
    )
    .unwrap();
    let out = sb.json(&["clients", "status", "--json", "--client", "opencode"]);
    assert_eq!(status_row(&out, "opencode")["staleReason"], "command");
    // opencode cwd present -> cwd
    fs::write(
        sb.home_file(".config/opencode/opencode.jsonc"),
        serde_json::to_string(&json!({"mcp": {"trace": {"type": "local", "command": [launcher, "serve"], "cwd": "/x"}}})).unwrap(),
    )
    .unwrap();
    let out = sb.json(&["clients", "status", "--json", "--client", "opencode"]);
    assert_eq!(status_row(&out, "opencode")["staleReason"], "cwd");
    // opencode legacy alongside correct -> legacy-key
    fs::write(
        sb.home_file(".config/opencode/opencode.jsonc"),
        serde_json::to_string(&json!({"mcp": {
            "trace": {"type": "local", "command": [launcher, "serve"], "enabled": true},
            "trace-mcp": {"type": "local", "command": ["/old", "serve"]}
        }}))
        .unwrap(),
    )
    .unwrap();
    let out = sb.json(&["clients", "status", "--json", "--client", "opencode"]);
    assert_eq!(status_row(&out, "opencode")["staleReason"], "legacy-key");

    // opencode enabled:null uses the default (true) and matches.
    fs::write(
        sb.home_file(".config/opencode/opencode.jsonc"),
        serde_json::to_string(&json!({"mcp": {"trace": {"type": "local", "command": [launcher, "serve"], "enabled": null}}})).unwrap(),
    )
    .unwrap();
    let out = sb.json(&["clients", "status", "--json", "--client", "opencode"]);
    assert_eq!(status_row(&out, "opencode")["status"], "up_to_date");

    // zed wrong args -> args; wrong command -> command; env drift -> env
    for (entry, expected) in [
        (json!({"command": launcher, "args": ["wrong"]}), "args"),
        (json!({"command": "/old", "args": ["serve"]}), "command"),
        (
            json!({"command": launcher, "args": ["serve"], "env": {"A": "B"}}),
            "env",
        ),
    ] {
        fs::write(
            sb.home_file(".config/zed/settings.json"),
            serde_json::to_string(&json!({"context_servers": {"trace": entry}})).unwrap(),
        )
        .unwrap();
        let out = sb.json(&["clients", "status", "--json", "--client", "zed"]);
        assert_eq!(status_row(&out, "zed")["staleReason"], expected);
    }
}

#[test]
fn dry_run_update_manual_clients_unknown_clients_and_absent_disconnect() {
    let sb = Sandbox::new("cli-dry-run");
    // Dry-run writes nothing and reports Would configure.
    let out = sb.run_ok(&["clients", "update", "cursor", "--json", "--dry-run"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "skipped");
    assert_eq!(
        json["steps"][0]["detail"],
        "Would configure cursor (global)"
    );
    assert!(!sb.home.join(".cursor/mcp.json").exists());

    // Manual-only clients report actionable skips (Warp snippet order matches TS).
    let out = sb.run_ok(&["clients", "update", "jetbrains-ai", "warp", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let steps = json["steps"].as_array().unwrap();
    assert_eq!(steps[0]["target"], "JetBrains AI Assistant");
    assert_eq!(steps[0]["action"], "skipped");
    assert!(steps[0]["detail"]
        .as_str()
        .unwrap()
        .contains("Settings → Tools → AI Assistant → MCP"));
    assert_eq!(steps[1]["target"], "Warp");
    let warp_detail = steps[1]["detail"].as_str().unwrap();
    assert!(warp_detail.contains("\"command\""), "{warp_detail}");
    assert!(
        warp_detail.contains("\"args\":[\"serve\"]"),
        "{warp_detail}"
    );
    // Command appears before args in the pasted snippet (matching TS JSON.stringify order).
    assert!(
        warp_detail.find("\"command\"").unwrap() < warp_detail.find("\"args\"").unwrap(),
        "{warp_detail}"
    );

    // Unknown client -> skipped Unknown client, exit 0.
    let out = sb.run_ok(&["clients", "update", "bogus", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["clients"][0], "bogus");
    assert_eq!(json["steps"][0]["action"], "skipped");
    assert_eq!(json["steps"][0]["detail"], "Unknown client");

    // Disconnect of an absent client is already_absent, not an error.
    let out = sb.run_ok(&["clients", "disconnect", "cursor", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "already_absent");
    assert_eq!(json["steps"][0]["detail"], "cursor (global)");

    // Manual clients skip disconnect with manual wording.
    let out = sb.run_ok(&["clients", "disconnect", "warp", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "skipped");
    assert!(json["steps"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("Settings UI"));
}

#[test]
fn update_is_idempotent_disconnect_preserves_other_servers_and_dry_run() {
    let sb = Sandbox::new("cli-update-remove");
    let path = sb.home_file(".cursor/mcp.json");
    fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "theme": "dark",
            "mcpServers": {"other": {"command": "other", "args": []}}
        }))
        .unwrap(),
    )
    .unwrap();

    // Update then idempotent second update.
    let out = sb.run_ok(&["clients", "update", "cursor", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "updated");
    assert_eq!(json["steps"][0]["detail"], "cursor (global)");
    let out = sb.run_ok(&["clients", "update", "cursor", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "already_configured");
    let written: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(written["theme"], "dark");
    assert_eq!(written["mcpServers"]["other"]["command"], "other");
    assert_eq!(written["mcpServers"]["trace"]["args"][0], "serve");

    // Dry-run disconnect of a configured client reports Would disconnect.
    let out = sb.run_ok(&["clients", "disconnect", "cursor", "--json", "--dry-run"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "skipped");
    assert_eq!(
        json["steps"][0]["detail"],
        "Would disconnect cursor (global)"
    );
    assert!(fs::read_to_string(&path).unwrap().contains("\"other\""));
    assert!(fs::read_to_string(&path).unwrap().contains("\"trace\""));

    // Disconnect removes only trace keys, keeps theme/other; second run absent.
    let out = sb.run_ok(&["clients", "disconnect", "cursor", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "removed");
    let remaining: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(remaining["theme"], "dark");
    assert_eq!(remaining["mcpServers"]["other"]["command"], "other");
    assert!(remaining["mcpServers"].get("trace").is_none());
    let out = sb.run_ok(&["clients", "disconnect", "cursor", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "already_absent");

    // Human output hints mention restart for written client.
    let out = sb.run_ok(&["clients", "update", "cursor"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("cursor (global)"), "{text}");
    assert!(
        text.contains("Restart Cursor to apply the update."),
        "{text}"
    );
}

#[test]
fn project_scope_paths_and_cwd_rules() {
    let sb = Sandbox::new("cli-project-scope");
    let project = sb.project.to_string_lossy().to_string();
    let out = sb.json(&[
        "clients",
        "status",
        "--json",
        "--scope",
        "project",
        "--project",
        &project,
    ]);
    let path_of = |client: &str| {
        status_row(&out, client)["configPath"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        path_of("cursor"),
        sb.project.join(".cursor/mcp.json").to_string_lossy()
    );
    assert_eq!(
        path_of("claude-code"),
        sb.project.join(".mcp.json").to_string_lossy()
    );
    assert_eq!(
        path_of("claw-code"),
        sb.project.join(".claw.json").to_string_lossy()
    );
    assert_eq!(
        path_of("codex"),
        sb.project.join(".codex/config.toml").to_string_lossy()
    );
    assert_eq!(
        path_of("opencode"),
        sb.project.join("opencode.json").to_string_lossy()
    );
    assert_eq!(
        path_of("zed"),
        sb.project.join(".zed/settings.json").to_string_lossy()
    );
    // Always-global clients ignore project scope.
    assert_eq!(
        path_of("hermes"),
        sb.home.join(".hermes/config.yaml").to_string_lossy()
    );
    assert_eq!(
        path_of("kimi"),
        sb.home.join(".kimi/mcp.json").to_string_lossy()
    );
    assert!(path_of("claude-desktop").contains("Claude"));

    // Update cursor/codex/amp in project scope -> cwd = project root.
    sb.run_ok(&[
        "clients",
        "update",
        "cursor",
        "codex",
        "amp",
        "claude-code",
        "opencode",
        "--scope",
        "project",
        "--project",
        &project,
        "--json",
    ]);
    let cursor: Value =
        serde_json::from_str(&fs::read_to_string(sb.project.join(".cursor/mcp.json")).unwrap())
            .unwrap();
    assert_eq!(cursor["mcpServers"]["trace"]["cwd"], project.as_str());
    let codex = fs::read_to_string(sb.project.join(".codex/config.toml")).unwrap();
    assert!(codex.contains(&format!("cwd = \"{project}\"")), "{codex}");
    let amp_snapshot = fs::read_to_string(sb.project.join(".amp/settings.json")).unwrap();
    let amp: Value = serde_json::from_str(&amp_snapshot).unwrap();
    assert_eq!(amp["amp.mcpServers"]["trace"]["cwd"], project.as_str());
    // claude-code / opencode entries carry no cwd even in project scope.
    let claude: Value =
        serde_json::from_str(&fs::read_to_string(sb.project.join(".mcp.json")).unwrap()).unwrap();
    assert!(claude["mcpServers"]["trace"].get("cwd").is_none());
    let oc: Value =
        serde_json::from_str(&fs::read_to_string(sb.project.join("opencode.json")).unwrap())
            .unwrap();
    assert!(oc["mcp"]["trace"].get("cwd").is_none());
}

#[test]
fn hook_level_and_tweakcc_detection() {
    let sb = Sandbox::new("cli-hooks");
    let launcher = sb.launcher();
    // Configure claude-code globally so level is reported.
    fs::write(
        sb.home_file(".claude.json"),
        serde_json::to_string(&json!({"mcpServers": {"trace": trace_entry(&launcher, json!({}))}}))
            .unwrap(),
    )
    .unwrap();
    let out = sb.json(&[
        "clients",
        "status",
        "--json",
        "--client",
        "claude-code,claw-code",
    ]);
    assert_eq!(status_row(&out, "claude-code")["status"], "up_to_date");
    assert_eq!(status_row(&out, "claude-code")["hook"], "missing");
    assert_eq!(status_row(&out, "claude-code")["level"], "base");
    assert_eq!(status_row(&out, "claw-code")["level"], Value::Null);

    // Guard hook wired into global settings.json -> active + standard; claw dir too.
    let hook_settings = json!({
        "hooks": {
            "PreToolUse": [{
                "matcher": "Read|Grep",
                "hooks": [{"type": "command", "command": "/x/trace-mcp-guard.sh"}]
            }]
        }
    });
    fs::write(
        sb.home_file(".claude/settings.json"),
        serde_json::to_string_pretty(&hook_settings).unwrap(),
    )
    .unwrap();
    fs::write(
        sb.home_file(".claw/settings.json"),
        serde_json::to_string(&json!({"mcpServers": {"trace": trace_entry(&launcher, json!({}))}}))
            .unwrap(),
    )
    .unwrap();
    fs::write(
        sb.home_file(".claw/settings.json"),
        // combine mcp entry + hook while keeping valid JSON
        serde_json::to_string(&json!({
            "mcpServers": {"trace": trace_entry(&launcher, json!({}))},
            "hooks": hook_settings["hooks"]
        }))
        .unwrap(),
    )
    .unwrap();
    let out = sb.json(&[
        "clients",
        "status",
        "--json",
        "--client",
        "claude-code,claw-code",
    ]);
    assert_eq!(status_row(&out, "claude-code")["hook"], "active");
    assert_eq!(status_row(&out, "claude-code")["level"], "standard");
    assert_eq!(status_row(&out, "claw-code")["hook"], "active");
    assert_eq!(status_row(&out, "claw-code")["level"], "standard"); // tweakcc prompts are added below

    // Tweakcc prompt file -> max level.
    fs::write(
        sb.home_file(".tweakcc/system-prompts/tool-description-readfile.md"),
        "prompt",
    )
    .unwrap();
    let out = sb.json(&["clients", "status", "--json", "--client", "claude-code"]);
    assert_eq!(status_row(&out, "claude-code")["level"], "max");

    // Unconfigured client gets no level even with hook files present.
    let out = sb.json(&["clients", "status", "--json", "--client", "claude-desktop"]);
    assert_eq!(status_row(&out, "claude-desktop")["status"], "missing");
    assert!(status_row(&out, "claude-desktop")["level"].is_null());

    // `clients prompts` reads project state only.
    fs::write(
        sb.project.join("CLAUDE.md"),
        "<!-- trace:start -->\nblock\n<!-- trace:end -->\n",
    )
    .unwrap();
    fs::write(sb.project.join("AGENTS.md"), "# plain\n").unwrap();
    let prompts = sb.json(&[
        "clients",
        "prompts",
        "--json",
        "--project",
        &sb.project.to_string_lossy(),
    ]);
    assert_eq!(prompts["claudeMdExists"], true);
    assert_eq!(prompts["claudeMdHasTraceBlock"], true);
    assert_eq!(prompts["agentsMdExists"], true);
    assert_eq!(prompts["agentsMdHasTraceBlock"], false);
    assert_eq!(prompts["projectHook"], "missing");
    assert!(prompts["tweakccPrompts"].as_bool().unwrap());
    fs::write(
        sb.project_file(".claude/settings.local.json"),
        serde_json::to_string(&json!({"hooks": hook_settings["hooks"]})).unwrap(),
    )
    .unwrap();
    let prompts = sb.json(&[
        "clients",
        "prompts",
        "--json",
        "--project",
        &sb.project.to_string_lossy(),
    ]);
    assert_eq!(prompts["projectHook"], "active");
    assert_eq!(
        prompts["projectHookPath"],
        sb.project
            .join(".claude/settings.local.json")
            .to_string_lossy()
            .as_ref()
    );
}

#[test]
fn tool_prefix_migration_global_and_project() {
    let sb = Sandbox::new("cli-prefix");
    let global_settings = sb.home_file(".claude/settings.json");
    // Trailing newline intentionally absent: prefix migration must be byte-surgical.
    fs::write(
        &global_settings,
        "{\n  \"permissions\": { \"allow\": [\"mcp__trace-mcp__get_outline\"] },\n  \"hooks\": { \"PreToolUse\": [{ \"matcher\": \"mcp__trace-mcp__search\" }] }\n}",
    )
    .unwrap();
    let out = sb.run_ok(&["clients", "update", "claude-code", "--json"]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let step = json["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| {
            s["detail"]
                .as_str()
                .is_some_and(|d| d.contains("legacy tool-prefix"))
        })
        .expect("migration step");
    assert_eq!(step["action"], "updated");
    assert!(step["detail"]
        .as_str()
        .unwrap()
        .starts_with("Rewrote 2 legacy tool-prefix references"));
    let updated = fs::read_to_string(&global_settings).unwrap();
    assert!(!updated.contains("mcp__trace-mcp__"), "{updated}");
    assert_eq!(updated.matches("mcp__trace__").count(), 2);
    assert!(
        !updated.ends_with('\n'),
        "must preserve absence of trailing newline"
    );

    // Dry-run reports Would rewrite and leaves file unchanged.
    let project_settings = sb.project_file(".claude/settings.local.json");
    fs::write(
        &project_settings,
        "{\"permissions\":{\"allow\":[\"mcp__trace-mcp__search\"]}}\n",
    )
    .unwrap();
    let project = sb.project.to_string_lossy().to_string();
    let out = sb.run_ok(&[
        "clients",
        "update",
        "claude-code",
        "--scope",
        "project",
        "--project",
        &project,
        "--dry-run",
        "--json",
    ]);
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let step = json["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| {
            s["detail"]
                .as_str()
                .is_some_and(|d| d.contains("legacy tool-prefix"))
        })
        .expect("project dry-run migration step");
    assert_eq!(step["action"], "updated");
    assert!(step["detail"]
        .as_str()
        .unwrap()
        .starts_with("Would rewrite 1 legacy tool-prefix reference"));
    assert!(fs::read_to_string(&project_settings)
        .unwrap()
        .contains("mcp__trace-mcp__"));
    // Real project run migrates it.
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
    assert!(fs::read_to_string(&project_settings)
        .unwrap()
        .contains("mcp__trace__"));
}

#[cfg(unix)]
#[test]
fn orchestrator_connector_lifecycle_with_fake_ao() {
    use std::os::unix::fs::PermissionsExt;

    let sb = Sandbox::new("cli-orchestrator");
    let state_file = sb.tmp.path().join("ao-state.json");
    let log_file = sb.tmp.path().join("ao-calls.log");
    fs::write(&state_file, "[]").unwrap();
    let fake_ao = sb.home_file(".local/bin/ao");
    let script = r#"#!/usr/bin/env node
const fs = require('fs');
const state = process.env.AO_STATE_FILE;
const log = process.env.AO_LOG_FILE;
const argv = process.argv.slice(2);
if (log) fs.appendFileSync(log, JSON.stringify(argv) + '\n');
function load() { try { return JSON.parse(fs.readFileSync(state, 'utf8')); } catch { return []; } }
function save(c) { fs.writeFileSync(state, JSON.stringify(c)); }
if (argv[0] === 'connector' && argv[1] === 'list') {
  process.stdout.write(JSON.stringify({ connectors: load() }));
  process.exit(0);
}
if (argv[0] === 'connector' && argv[1] === 'add') {
  const key = argv[2];
  const idx = argv.indexOf('--');
  const command = argv[idx + 1];
  const args = argv.slice(idx + 2);
  const next = load().filter((c) => c.key !== key);
  next.push({ key, transport: 'stdio', command, args });
  save(next);
  process.exit(0);
}
if (argv[0] === 'connector' && argv[1] === 'remove') {
  const key = argv[2];
  save(load().filter((c) => c.key !== key));
  process.exit(0);
}
process.exit(2);
"#;
    fs::write(&fake_ao, script).unwrap();
    fs::set_permissions(&fake_ao, fs::Permissions::from_mode(0o755)).unwrap();
    let state_str = state_file.to_string_lossy().to_string();
    let log_str = log_file.to_string_lossy().to_string();
    let ao_str = fake_ao.to_string_lossy().to_string();
    let envs: Vec<(&str, &str)> = vec![
        ("TRACE_MCP_AO_BIN", ao_str.as_str()),
        ("AO_STATE_FILE", state_str.as_str()),
        ("AO_LOG_FILE", log_str.as_str()),
    ];

    // Status with no connectors -> missing, configPath is resolved ao path.
    let out = sb.run_env(
        &["clients", "status", "--json", "--client", "orchestrator"],
        &envs,
        true,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["statuses"][0]["status"], "missing");
    assert_eq!(
        status["statuses"][0]["configPath"],
        fake_ao.to_string_lossy().as_ref()
    );

    // Dry-run does not invoke ao add.
    let out = sb.run_env(
        &["clients", "update", "orchestrator", "--dry-run", "--json"],
        &envs,
        true,
    );
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "skipped");
    assert_eq!(
        json["steps"][0]["detail"],
        "Would configure orchestrator (global)"
    );
    assert_eq!(fs::read_to_string(&state_file).unwrap().trim(), "[]");

    // Real update adds `trace` connector with launcher + serve.
    let out = sb.run_env(
        &["clients", "update", "orchestrator", "--json"],
        &envs,
        true,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "created");
    let connectors: Value =
        serde_json::from_str(&fs::read_to_string(&state_file).unwrap()).unwrap();
    assert_eq!(connectors.as_array().unwrap().len(), 1);
    assert_eq!(connectors[0]["key"], "trace");
    assert_eq!(connectors[0]["command"], sb.launcher());
    assert_eq!(connectors[0]["args"], json!(["serve"]));
    let calls = fs::read_to_string(&log_file).unwrap();
    assert!(calls.contains("\"add\",\"trace\",\"--\""), "{calls}");

    // Status up_to_date; legacy connector forces stale legacy-key.
    let out = sb.run_env(
        &["clients", "status", "--json", "--client", "orchestrator"],
        &envs,
        true,
    );
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["statuses"][0]["status"], "up_to_date");

    let mut with_legacy = connectors.clone();
    with_legacy.as_array_mut().unwrap().push(json!({
        "key": "trace-mcp", "transport": "stdio", "command": "/old", "args": ["serve"]
    }));
    fs::write(&state_file, serde_json::to_string(&with_legacy).unwrap()).unwrap();
    let out = sb.run_env(
        &["clients", "status", "--json", "--client", "orchestrator"],
        &envs,
        true,
    );
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["statuses"][0]["status"], "stale");
    assert_eq!(status["statuses"][0]["staleReason"], "legacy-key");
    let out = sb.run_env(
        &["clients", "update", "orchestrator", "--json"],
        &envs,
        true,
    );
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "updated");
    let connectors: Value =
        serde_json::from_str(&fs::read_to_string(&state_file).unwrap()).unwrap();
    assert_eq!(connectors.as_array().unwrap().len(), 1);
    assert_eq!(connectors[0]["key"], "trace");

    // Drifted command -> stale command; update replaces it.
    let mut drifted = connectors.clone();
    drifted[0]["command"] = json!("/drifted");
    fs::write(&state_file, serde_json::to_string(&drifted).unwrap()).unwrap();
    let out = sb.run_env(
        &["clients", "status", "--json", "--client", "orchestrator"],
        &envs,
        true,
    );
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["statuses"][0]["staleReason"], "command");
    let out = sb.run_env(
        &["clients", "update", "orchestrator", "--json"],
        &envs,
        true,
    );
    assert!(out.status.success());
    let connectors: Value =
        serde_json::from_str(&fs::read_to_string(&state_file).unwrap()).unwrap();
    assert_eq!(connectors[0]["command"], sb.launcher());

    // Disconnect removes the connector; a second disconnect is already_absent.
    let out = sb.run_env(
        &["clients", "disconnect", "orchestrator", "--json"],
        &envs,
        true,
    );
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "removed");
    assert_eq!(fs::read_to_string(&state_file).unwrap().trim(), "[]");
    let out = sb.run_env(
        &["clients", "disconnect", "orchestrator", "--json"],
        &envs,
        true,
    );
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "already_absent");

    // Missing ao CLI (fresh sandbox): status missing; update reports Error: and exits 1.
    let sb2 = Sandbox::new("cli-orchestrator-missing");
    let out = sb2.run(&["clients", "status", "--json", "--client", "orchestrator"]);
    assert!(out.status.success());
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["statuses"][0]["status"], "missing");
    assert_eq!(
        status["statuses"][0]["configPath"],
        sb2.home.join(".local/bin/ao").to_string_lossy().as_ref()
    );
    let out = sb2.run(&["clients", "update", "orchestrator", "--json"]);
    assert!(!out.status.success(), "missing ao update must exit 1");
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["steps"][0]["action"], "skipped");
    assert!(json["steps"][0]["detail"]
        .as_str()
        .unwrap()
        .starts_with("Error: Orchestrator CLI (ao) not found"));
}

#[test]
fn launcher_cli_reports_paths_engine_and_stamp_state() {
    let sb = Sandbox::new("cli-launcher");
    let path_json = sb.json(&["launcher", "path", "--json"]);
    assert_eq!(
        path_json["launcherDir"],
        sb.home.join(".trace").to_string_lossy().as_ref()
    );
    assert_eq!(path_json["launcherPath"], sb.launcher().as_str());
    assert_eq!(
        path_json["configPath"],
        sb.home
            .join(".trace/launcher.env")
            .to_string_lossy()
            .as_ref()
    );
    let status_json = sb.json(&["launcher", "status", "--json"]);
    assert_eq!(status_json["check"]["status"], "missing");
    assert!(status_json["installedVersion"].is_null());
    assert_eq!(status_json["engine"], "rust");
    assert_eq!(status_json["versionDrift"], false);
    assert_eq!(status_json["legacyExists"], false);
    assert_eq!(
        status_json["legacyPath"],
        sb.home
            .join(".trace-mcp/bin")
            .join(if cfg!(windows) {
                "trace-mcp.cmd"
            } else {
                "trace-mcp"
            })
            .to_string_lossy()
            .as_ref()
    );

    // Env engine override precedence: TRACE_MCP_ENGINE=auto; NO_RUST=1 forces ts.
    let out = sb.run_env(
        &["launcher", "status", "--json"],
        &[("TRACE_MCP_ENGINE", "auto")],
        false,
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["engine"], "auto");
    let out = sb.run_env(
        &["launcher", "status", "--json"],
        &[("TRACE_MCP_ENGINE", "rust"), ("TRACE_MCP_NO_RUST", "1")],
        false,
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["engine"], "ts");
}

#[cfg(unix)]
#[test]
fn clients_status_survives_non_unicode_environment_entries() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let sb = Sandbox::new("cli-non-utf8-env");
    let mut cmd = sb.base_command(&["clients", "status", "--json"]);
    // A single non-UTF-8 variable anywhere in the environment used to panic
    // std::env::vars() before any work happened.
    cmd.env("WPK_NON_UTF8", OsString::from_vec(vec![0xff, 0xfe, b'X']));
    let out = cmd.output().expect("spawn trace");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["statuses"].as_array().unwrap().len(), 21);
}
