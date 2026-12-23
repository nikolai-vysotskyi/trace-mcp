// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end tests for `trace serve-http` and `trace serve --http` against the
//! real compiled binary: bind-host refusal, EADDRINUSE exit code, cwd
//! auto-registration, `/health`, MCP over HTTP, and SIGTERM graceful shutdown.

#![cfg(unix)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use trace_testkit::TempDir;

fn trace_bin() -> &'static str {
    env!("CARGO_BIN_EXE_trace")
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().unwrap().port()
}

fn urlencode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

struct HttpResponse {
    status: u16,
    headers: HashMap<String, String>,
    body: String,
}

impl HttpResponse {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|err| {
            panic!(
                "invalid JSON body (status {}): {:?} ({err})",
                self.status, self.body
            )
        })
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }
}

fn http_request(
    port: u16,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<HttpResponse, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500))
        .map_err(|err| format!("connect: {err}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|err| err.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|err| err.to_string())?;
    let mut head =
        format!("{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(body) = body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (key, value) in headers {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .map_err(|err| err.to_string())?;
    if let Some(body) = body {
        stream.write_all(body).map_err(|err| err.to_string())?;
    }
    stream.flush().map_err(|err| err.to_string())?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|err| err.to_string())?;
    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> Result<HttpResponse, String> {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| format!("no header terminator: {:?}", String::from_utf8_lossy(raw)))?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("bad status line in {head:?}"))?;
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    Ok(HttpResponse {
        status,
        headers,
        body: String::from_utf8_lossy(&raw[split + 4..]).into_owned(),
    })
}

fn request_json(
    port: u16,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &Value,
) -> Result<HttpResponse, String> {
    let raw = serde_json::to_vec(body).expect("serialize body");
    let mut all: Vec<(&str, &str)> = headers.to_vec();
    all.push(("Content-Type", "application/json"));
    http_request(port, method, target, &all, Some(&raw))
}

fn wait_for_health(port: u16, child: &mut Child) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("daemon exited before becoming healthy: {status}");
        }
        if let Ok(resp) = http_request(port, "GET", "/health", &[], None) {
            if resp.status == 200 {
                if let Ok(value) = serde_json::from_str::<Value>(&resp.body) {
                    if value["status"] == "ok" {
                        return value;
                    }
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "daemon did not become healthy in time"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }

    fn send_sigterm_and_wait(&mut self, timeout: Duration) -> std::process::ExitStatus {
        let pid = self.child.id().to_string();
        let killed = Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .expect("invoke kill -TERM");
        assert!(killed.success(), "kill -TERM failed");
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "daemon did not exit after SIGTERM"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn temp_data_dir(tmp: &TempDir) -> PathBuf {
    tmp.db_path().parent().expect("temp base").join("data")
}

#[test]
fn serve_http_help_lists_options_and_default_port() {
    let help = Command::new(trace_bin())
        .args(["--help"])
        .env_remove("TRACE_MCP_DAEMON_PORT")
        .output()
        .expect("trace --help");
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("serve-http"), "missing serve-http in {text}");

    let http_help = Command::new(trace_bin())
        .args(["serve-http", "--help"])
        .env_remove("TRACE_MCP_DAEMON_PORT")
        .output()
        .expect("trace serve-http --help");
    assert!(http_help.status.success());
    let text = String::from_utf8_lossy(&http_help.stdout);
    for needle in [
        "--port",
        "--host",
        "--allow-remote",
        "--preset",
        "3741",
        "127.0.0.1",
    ] {
        assert!(
            text.contains(needle),
            "serve-http --help missing {needle}: {text}"
        );
    }
}

#[test]
fn refuses_non_loopback_host_without_allow_remote() {
    let tmp = TempDir::new("cli-bind-refusal");
    let data_dir = tmp.path().join("data");
    let cwd = tmp.path().join("empty-cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let out = Command::new(trace_bin())
        .args([
            "serve-http",
            "--host",
            "0.0.0.0",
            "--port",
            &free_port().to_string(),
        ])
        .current_dir(&cwd)
        .env("TRACE_MCP_DATA_DIR", &data_dir)
        .env("TRACE_MCP_ALLOW_TEST_ROOTS", "1")
        .output()
        .expect("run trace serve-http");
    assert_eq!(
        out.status.code(),
        Some(1),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Refusing to bind --host 0.0.0.0"),
        "unexpected stderr: {stderr}"
    );
    assert!(stderr.contains("--allow-remote"));
    assert!(!data_dir.join("daemon.pid").exists());
}

#[test]
fn addr_in_use_exits_with_code_2() {
    let tmp = TempDir::new("cli-eaddrinuse");
    let data_dir = tmp.path().join("data");
    let cwd = tmp.path().join("empty-cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = occupied.local_addr().unwrap().port();
    let out = Command::new(trace_bin())
        .args(["serve-http", "--port", &port.to_string()])
        .current_dir(&cwd)
        .env("TRACE_MCP_DATA_DIR", &data_dir)
        .env("TRACE_MCP_ALLOW_TEST_ROOTS", "1")
        .output()
        .expect("run trace serve-http");
    assert_eq!(
        out.status.code(),
        Some(2),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("address already in use"),
        "unexpected stderr: {stderr}"
    );
    assert!(!data_dir.join("daemon.pid").exists());
    drop(occupied);
}

#[test]
fn serve_http_autoregisters_cwd_serves_mcp_and_exits_zero_on_sigterm() {
    let tmp = TempDir::from_fixture("cli-serve-http", "daemon/repo");
    let data_dir = temp_data_dir(&tmp);
    let repo = tmp.path().to_path_buf();
    // macOS resolves `/var` → `/private/var` for process cwd.
    let repo_str = std::fs::canonicalize(&repo)
        .expect("canonicalize fixture repo")
        .to_string_lossy()
        .into_owned();
    let port = free_port();

    let child = Command::new(trace_bin())
        .args([
            "serve-http",
            "--port",
            &port.to_string(),
            "--host",
            "127.0.0.1",
        ])
        .current_dir(&repo)
        .env("TRACE_MCP_DATA_DIR", &data_dir)
        .env("TRACE_MCP_ALLOW_TEST_ROOTS", "1")
        .env_remove("TRACE_MCP_DAEMON_PORT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn trace serve-http");
    let mut guard = ChildGuard::new(child);
    let pid = guard.child.id();

    // /health flips to ok and lists the auto-registered cwd project.
    let health = wait_for_health(port, &mut guard.child);
    assert_eq!(health["transport"], "http");
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(health["pid"], pid);
    let entry = health["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["root"] == repo_str)
        .unwrap_or_else(|| panic!("cwd project missing from {health}"))
        .clone();
    assert_eq!(entry["status"], "ready");
    assert_eq!(entry["resident"], true);

    // Startup persisted daemon.pid + registry entry.
    let pid_file = std::fs::read_to_string(data_dir.join("daemon.pid")).unwrap();
    assert_eq!(
        pid_file.lines().next().unwrap().parse::<u32>().unwrap(),
        pid
    );
    let registry: Value =
        serde_json::from_str(&std::fs::read_to_string(data_dir.join("registry.json")).unwrap())
            .unwrap();
    let registered = &registry["projects"][&repo_str];
    assert_eq!(registered["name"], "repo");
    let db_path = PathBuf::from(registered["dbPath"].as_str().unwrap());
    assert!(db_path.is_file());

    // MCP JSON-only session over HTTP: initialize + tools/call search.
    let target = format!("/mcp?project={}", urlencode(&repo_str));
    let init = request_json(
        port,
        "POST",
        &target,
        &[("Accept", "application/json")],
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "cli-e2e", "version": "1.0"}
            }
        }),
    )
    .expect("initialize request");
    assert_eq!(init.status, 200, "{}", init.body);
    assert_eq!(init.json()["result"]["serverInfo"]["name"], "trace");
    let session_id = init
        .header("mcp-session-id")
        .expect("session id")
        .to_string();

    let call = request_json(
        port,
        "POST",
        &target,
        &[("mcp-session-id", session_id.as_str())],
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "search",
                "arguments": {"query": "formatGreeting", "limit": 5}
            }
        }),
    )
    .expect("tools/call request");
    assert_eq!(call.status, 200, "{}", call.body);
    let payload = call.json();
    assert_eq!(payload["result"]["isError"], false);
    let text = payload["result"]["content"][0]["text"].as_str().unwrap();
    let tool_payload: Value = serde_json::from_str(text).unwrap();
    assert!(tool_payload["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "formatGreeting"));

    // SIGTERM → graceful exit code 0, pid file removed, registry kept.
    let status = guard.send_sigterm_and_wait(Duration::from_secs(5));
    assert_eq!(status.code(), Some(0), "expected clean exit code 0");
    assert!(!data_dir.join("daemon.pid").exists());
    assert!(data_dir.join("registry.json").is_file());
    // Listener is gone after exit.
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err());
}

#[test]
fn serve_http_uses_daemon_port_env_and_serve_http_alias() {
    let tmp = TempDir::new("cli-env-port");
    let data_dir = tmp.path().join("data");
    let cwd = tmp.path().join("empty-cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let port = free_port();

    let child = Command::new(trace_bin())
        .args(["serve", "--http"])
        .current_dir(&cwd)
        .env("TRACE_MCP_DATA_DIR", &data_dir)
        .env("TRACE_MCP_ALLOW_TEST_ROOTS", "1")
        .env("TRACE_MCP_DAEMON_PORT", port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn trace serve --http");
    let mut guard = ChildGuard::new(child);
    let health = wait_for_health(port, &mut guard.child);
    assert_eq!(health["status"], "ok");
    assert_eq!(health["projects"].as_array().unwrap().len(), 0);

    let status = guard.send_sigterm_and_wait(Duration::from_secs(5));
    assert_eq!(status.code(), Some(0));
    assert!(!data_dir.join("daemon.pid").exists());
}
