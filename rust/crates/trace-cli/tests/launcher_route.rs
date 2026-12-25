// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end routing tests for the native `trace-mcp-launcher` binary.
//! Stub shell scripts stand in for the Rust engine and Node; every test runs
//! in isolated temp homes with no network and no real `~/.trace` writes.

#![cfg(unix)]

use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use sha2::{Digest, Sha256};
use trace_testkit::TempDir;

fn launcher_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_trace-mcp-launcher"))
}

fn write_exec(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

const RUST_STUB: &str = r#"#!/bin/sh
{
  echo "kind=rust"
  echo "argc=$#"
  for a in "$@"; do echo "arg=$a"; done
  echo "TRACE_MCP_HOME=${TRACE_MCP_HOME:-}"
  echo "TRACE_MCP_DATA_DIR=${TRACE_MCP_DATA_DIR:-}"
  echo "TRACE_HOME=${TRACE_HOME:-}"
  echo "CUSTOM_GUARD=${CUSTOM_GUARD:-}"
} > "$STUB_OUT"
exit 0
"#;

const NODE_STUB: &str = r#"#!/bin/sh
{
  echo "kind=node"
  echo "argc=$#"
  for a in "$@"; do echo "arg=$a"; done
  echo "TRACE_MCP_HOME=${TRACE_MCP_HOME:-}"
  echo "TRACE_MCP_DATA_DIR=${TRACE_MCP_DATA_DIR:-}"
  echo "TRACE_HOME=${TRACE_HOME:-}"
  echo "CUSTOM_GUARD=${CUSTOM_GUARD:-}"
} > "$STUB_OUT"
exit 0
"#;

struct Fixture {
    tmp: TempDir,
    home: PathBuf,
    rust_stub: PathBuf,
    node_stub: PathBuf,
    cli_js: PathBuf,
    capture: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let tmp = TempDir::new(name);
        let home = tmp.path().join("home").join(".trace");
        fs::create_dir_all(&home).unwrap();
        let bin = tmp.path().join("stubs");
        let rust_stub = bin.join("trace-mcp");
        write_exec(&rust_stub, RUST_STUB);
        let node_stub = bin.join("node");
        write_exec(&node_stub, NODE_STUB);
        let cli_dir = tmp.path().join("pkg").join("dist");
        fs::create_dir_all(&cli_dir).unwrap();
        let cli_js = cli_dir.join("cli.js");
        fs::write(&cli_js, "// stub cli\n").unwrap();
        let capture = tmp.path().join("capture.txt");
        Self {
            tmp,
            home,
            rust_stub,
            node_stub,
            cli_js,
            capture,
        }
    }

    fn write_env_file(&self, engine: Option<&str>, rust: Option<&str>) {
        let mut lines = vec![
            "# test launcher.env".to_string(),
            format!("TRACE_MCP_NODE=\"{}\"", self.node_stub.to_string_lossy()),
            format!("TRACE_MCP_CLI=\"{}\"", self.cli_js.to_string_lossy()),
            "TRACE_MCP_VERSION=\"3.48.1\"".to_string(),
        ];
        if let Some(engine) = engine {
            lines.push(format!("TRACE_MCP_ENGINE=\"{engine}\""));
        }
        if let Some(rust) = rust {
            lines.push(format!("TRACE_MCP_RUST_CLI=\"{rust}\""));
            lines.push("TRACE_MCP_RUST_VERSION=\"3.48.1\"".to_string());
        }
        fs::write(self.home.join("launcher.env"), lines.join("\n") + "\n").unwrap();
    }

    fn command(&self, args: &[&str], envs: &[(&str, &str)]) -> Command {
        let mut cmd = Command::new(launcher_bin());
        cmd.args(args);
        cmd.env_clear()
            .env("HOME", self.tmp.path().join("home"))
            .env("TRACE_MCP_HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("STUB_OUT", &self.capture);
        for (key, value) in envs {
            cmd.env(key, value);
        }
        cmd
    }

    fn run(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        self.command(args, envs).output().expect("spawn launcher")
    }

    fn capture_map(&self) -> Vec<String> {
        fs::read_to_string(&self.capture)
            .unwrap_or_else(|e| panic!("capture missing: {e}"))
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn capture_has(&self, needle: &str) -> bool {
        self.capture_map().iter().any(|line| line == needle)
    }

    fn log(&self) -> String {
        fs::read_to_string(self.home.join("launcher.log")).unwrap_or_default()
    }

    fn reset_capture(&self) {
        let _ = fs::remove_file(&self.capture);
    }
}

#[test]
fn auto_with_usable_rust_execs_rust_and_preserves_environment() {
    let fx = Fixture::new("route-auto-rust");
    fx.write_env_file(Some("auto"), Some(fx.rust_stub.to_str().unwrap()));
    let out = fx.run(
        &["serve", "--preset", "lean"],
        &[("CUSTOM_GUARD", "keep-me"), ("TRACE_HOME", "/custom/trace")],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        fx.capture_has("kind=rust"),
        "capture: {:?}",
        fx.capture_map()
    );
    assert!(fx.capture_has("arg=serve"));
    assert!(fx.capture_has("arg=--preset"));
    assert!(fx.capture_has("arg=lean"));
    assert!(fx.capture_has("CUSTOM_GUARD=keep-me"));
    assert!(fx.capture_has("TRACE_HOME=/custom/trace"));
    assert!(fx.capture_has(&format!("TRACE_MCP_HOME={}", fx.home.to_string_lossy())));
    assert!(fx.capture_has(&format!("TRACE_MCP_DATA_DIR={}", fx.home.to_string_lossy())));
    let log = fx.log();
    assert!(
        log.contains("route: engine=auto effective=rust"),
        "log: {log}"
    );
    assert!(log.contains("source=launcher.env"), "log: {log}");
    assert!(log.contains("exec(rust)"), "log: {log}");
}

#[test]
fn auto_without_usable_rust_falls_back_to_ts() {
    let fx = Fixture::new("route-auto-missing");
    fx.write_env_file(Some("auto"), Some("/definitely/missing/trace-mcp"));
    let out = fx.run(&["serve"], &[]);
    assert!(out.status.success());
    assert!(
        fx.capture_has("kind=node"),
        "capture: {:?}",
        fx.capture_map()
    );
    assert!(fx.capture_has(&format!("arg={}", fx.cli_js.to_string_lossy())));
    assert!(fx.capture_has("arg=serve"));
    let log = fx.log();
    assert!(log.contains("effective=ts"), "log: {log}");
    assert!(log.contains("no usable Rust binary"), "log: {log}");
}

#[test]
fn rust_requested_without_binary_falls_back_to_ts_with_log_line() {
    let fx = Fixture::new("route-rust-missing");
    fx.write_env_file(None, None);
    let out = fx.run(
        &["serve"],
        &[
            ("TRACE_MCP_ENGINE", "rust"),
            ("TRACE_MCP_RUST_CLI", "/definitely/missing/rust"),
        ],
    );
    assert!(out.status.success());
    assert!(fx.capture_has("kind=node"));
    let log = fx.log();
    assert!(
        log.contains("route: engine=rust effective=ts"),
        "log: {log}"
    );
    assert!(log.contains("falling back to ts"), "log: {log}");
}

#[test]
fn env_precedence_ts_no_rust_invalid_and_non_server_delegate_to_ts() {
    let fx = Fixture::new("route-env-precedence");
    let rust = fx.rust_stub.to_string_lossy().into_owned();
    fx.write_env_file(Some("auto"), Some(&rust));

    // env TRACE_MCP_ENGINE=ts overrides persisted auto.
    fx.reset_capture();
    let out = fx.run(&["serve"], &[("TRACE_MCP_ENGINE", "ts")]);
    assert!(out.status.success());
    assert!(fx.capture_has("kind=node"), "ts env should use node");

    // NO_RUST=1 forces ts even with env rust and a usable binary.
    fx.reset_capture();
    let out = fx.run(
        &["serve"],
        &[("TRACE_MCP_ENGINE", "rust"), ("TRACE_MCP_NO_RUST", "1")],
    );
    assert!(out.status.success());
    assert!(fx.capture_has("kind=node"), "NO_RUST=1 should use node");

    // Invalid env value → ts.
    fx.reset_capture();
    let out = fx.run(&["serve"], &[("TRACE_MCP_ENGINE", "bogus")]);
    assert!(out.status.success());
    assert!(fx.capture_has("kind=node"), "invalid env should use node");

    // Non-server invocations always delegate to the TS CLI.
    for arg in ["init", "clients", "status", "daemon", "upgrade"] {
        fx.reset_capture();
        let out = fx.run(&[arg], &[("TRACE_MCP_ENGINE", "rust")]);
        assert!(out.status.success(), "arg {arg}: {:?}", out.status);
        assert!(
            fx.capture_has("kind=node"),
            "non-server {arg} should delegate to node: {:?}",
            fx.capture_map()
        );
        assert!(fx.capture_has(&format!("arg={arg}")));
    }
}

#[test]
fn invalid_persisted_engine_falls_back_to_ts_even_with_usable_rust() {
    let fx = Fixture::new("route-invalid-persisted");
    let rust = fx.rust_stub.to_string_lossy().into_owned();
    fx.write_env_file(Some("node"), Some(&rust));
    let out = fx.run(&["serve"], &[]);
    assert!(out.status.success());
    assert!(
        fx.capture_has("kind=node"),
        "invalid persisted engine must not arm rust: {:?}",
        fx.capture_map()
    );
    let log = fx.log();
    assert!(
        log.contains("route: engine=ts effective=ts source=launcher.env"),
        "log: {log}"
    );
}

#[test]
fn plain_serve_uses_proxy_fast_path_when_daemon_port_is_open() {
    let fx = Fixture::new("route-proxy");
    fx.write_env_file(Some("ts"), None);
    let proxy = fx.cli_js.parent().unwrap().join("proxy.js");
    fs::write(&proxy, "// stub proxy\n").unwrap();

    // No listener → cli.js.
    let out = fx.run(&["serve"], &[("TRACE_MCP_DAEMON_PORT", "1")]);
    assert!(out.status.success());
    assert!(
        fx.capture_has(&format!("arg={}", fx.cli_js.to_string_lossy())),
        "capture: {:?}",
        fx.capture_map()
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    fx.reset_capture();
    let out = fx.run(&["serve"], &[("TRACE_MCP_DAEMON_PORT", &port)]);
    assert!(out.status.success());
    assert!(
        fx.capture_has(&format!("arg={}", proxy.to_string_lossy())),
        "proxy fast path: {:?}",
        fx.capture_map()
    );

    // Non-plain server invocation (serve-http) keeps cli.js even with port open.
    fx.reset_capture();
    let out = fx.run(&["serve-http"], &[("TRACE_MCP_DAEMON_PORT", &port)]);
    assert!(out.status.success());
    assert!(
        fx.capture_has(&format!("arg={}", fx.cli_js.to_string_lossy())),
        "serve-http should not use proxy: {:?}",
        fx.capture_map()
    );
    drop(listener);
}

#[test]
fn launcher_status_and_path_are_handled_natively_without_node_or_rust() {
    let fx = Fixture::new("route-status");
    fx.write_env_file(None, None);

    let out = fx.run(&["launcher", "status", "--json"], &[]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["engine"], "rust");
    assert_eq!(json["effectiveEngine"], "ts");
    assert_eq!(json["native"], false);
    assert_eq!(json["kind"], "missing");

    // Install a native launcher copy plus matching ownership sidecar.
    let bin_dir = fx.home.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let canonical = bin_dir.join("trace");
    let native_bytes = b"\x7fELF-native-and-owned";
    fs::write(&canonical, native_bytes).unwrap();
    fs::set_permissions(&canonical, fs::Permissions::from_mode(0o755)).unwrap();
    let digest = format!("{:x}", Sha256::digest(native_bytes));
    let sidecar = serde_json::json!({
        "schema": 1,
        "kind": "trace-mcp-launcher",
        "version": "0.7.0",
        "target": "darwin-arm64",
        "sha256": digest,
        "installedAt": "2026-12-22T00:00:00Z",
    });
    fs::write(
        bin_dir.join(".trace-mcp-launcher.json"),
        serde_json::to_string_pretty(&sidecar).unwrap() + "\n",
    )
    .unwrap();
    // Make the engine resolvable to rust so effective routing is observable.
    fx.write_env_file(Some("auto"), Some(fx.rust_stub.to_str().unwrap()));

    let out = fx.run(&["launcher", "status", "--json"], &[]);
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["native"], true);
    assert_eq!(json["kind"], "native");
    assert_eq!(json["installedVersion"], "0.7.0");
    assert_eq!(json["engine"], "auto");
    assert_eq!(json["effectiveEngine"], "rust");

    let out = fx.run(&["launcher", "path", "--json"], &[]);
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["launcherDir"], fx.home.to_string_lossy().as_ref());
    assert_eq!(
        json["launcherPath"],
        fx.home.join("bin").join("trace").to_string_lossy().as_ref()
    );
    assert_eq!(
        json["configPath"],
        fx.home.join("launcher.env").to_string_lossy().as_ref()
    );

    // A native launcher invocation must not have executed either stub.
    assert!(!fx.capture.exists());

    let out = fx.run(&["launcher", "status"], &[]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Kind:     native"), "text: {text}");
    assert!(text.contains("Effective: rust"), "text: {text}");
}

#[test]
fn home_is_derived_from_the_launcher_executable_layout() {
    let fx = Fixture::new("route-exe-home");
    // Copy the built launcher into <home>/bin/trace and run it with no
    // TRACE_MCP_HOME/TRACE_HOME override; the adjacent launcher.env wins.
    let dest = fx.home.join("bin").join("trace");
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::copy(launcher_bin(), &dest).unwrap();
    fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).unwrap();
    fx.write_env_file(Some("ts"), None);

    let mut cmd = Command::new(&dest);
    cmd.arg("serve")
        .env_clear()
        .env("HOME", fx.tmp.path().join("home"))
        .env("PATH", "/usr/bin:/bin")
        .env("STUB_OUT", &fx.capture);
    let out = cmd.output().expect("spawn copied launcher");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        fx.capture_has("kind=node"),
        "capture: {:?}",
        fx.capture_map()
    );
    assert!(fx.capture_has(&format!("TRACE_MCP_HOME={}", fx.home.to_string_lossy())));
    assert!(fx.home.join("launcher.log").exists());
}

#[test]
fn missing_node_or_cli_fails_with_recovery_message_and_log() {
    let fx = Fixture::new("route-missing-ts");
    // launcher.env points at non-existent node/cli and PATH has no node.
    fs::write(
        fx.home.join("launcher.env"),
        "TRACE_MCP_NODE=\"/missing/node\"\nTRACE_MCP_CLI=\"/missing/cli.js\"\nTRACE_MCP_VERSION=\"1.0.0\"\nTRACE_MCP_ENGINE=\"ts\"\n",
    )
    .unwrap();
    let out = fx.run(&["serve"], &[]);
    assert_eq!(out.status.code(), Some(127));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("trace-mcp launcher:"), "stderr: {stderr}");
    assert!(stderr.contains("Recovery:"), "stderr: {stderr}");
    let log = fx.log();
    assert!(log.contains("ERROR:"), "log: {log}");
}

#[test]
fn log_rotates_when_over_cap() {
    let fx = Fixture::new("route-log-rotate");
    fx.write_env_file(Some("ts"), None);
    fs::write(fx.home.join("launcher.log"), vec![b'x'; 64]).unwrap();
    let out = fx.run(&["serve"], &[("TRACE_MCP_LOG_MAX_BYTES", "32")]);
    assert!(out.status.success());
    assert!(fx.home.join("launcher.log.1").exists());
    let _ = fx.tmp.path().join("unused");
}
