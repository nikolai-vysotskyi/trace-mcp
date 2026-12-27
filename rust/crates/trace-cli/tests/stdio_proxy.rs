// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end tests for the Rust stdio serve daemon proxy: the real `trace`
//! binary proxies to a spawned `trace serve-http` daemon, applies the session
//! preset at the proxy boundary, and keeps answering from its in-process local
//! backend when the daemon dies or restarts mid-session.

#![cfg(unix)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use trace_testkit::TempDir;

fn trace_bin() -> &'static str {
    env!("CARGO_BIN_EXE_trace")
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

// ── tiny HTTP client (daemon /health + /api/clients) ─────────────────────

struct HttpResponse {
    status: u16,
    headers: HashMap<String, String>,
    body: String,
}

fn http_request(
    port: u16,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> Result<HttpResponse, String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream =
        TcpStream::connect_timeout(&addr, Duration::from_millis(500)).map_err(|e| e.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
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
        .map_err(|e| e.to_string())?;
    if let Some(body) = body {
        stream.write_all(body).map_err(|e| e.to_string())?;
    }
    stream.flush().map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| format!("no header terminator: {:?}", String::from_utf8_lossy(&raw)))?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("bad status line in {head:?}"))?;
    let mut response_headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            response_headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    Ok(HttpResponse {
        status,
        headers: response_headers,
        body: String::from_utf8_lossy(&raw[split + 4..]).into_owned(),
    })
}

fn get_json(port: u16, target: &str) -> Value {
    let response = http_request(port, "GET", target, &[], None)
        .unwrap_or_else(|err| panic!("GET {target} failed: {err}"));
    assert_eq!(response.status, 200, "GET {target}: {}", response.body);
    let _ = response.headers;
    serde_json::from_str(&response.body)
        .unwrap_or_else(|err| panic!("GET {target} invalid JSON {:?}: {err}", response.body))
}

fn server_pid(port: u16) -> u32 {
    get_json(port, "/health")["pid"].as_u64().expect("pid") as u32
}

fn wait_for_health(port: u16, child: &mut Child) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("daemon exited before becoming healthy: {status}");
        }
        if let Ok(response) = http_request(port, "GET", "/health", &[], None) {
            if response.status == 200 {
                if let Ok(value) = serde_json::from_str::<Value>(&response.body) {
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

fn wait_for_port_down(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let down = match http_request(port, "GET", "/health", &[], None) {
            Ok(response) => response.status != 200,
            Err(_) => true,
        };
        if down {
            return;
        }
        assert!(Instant::now() < deadline, "daemon port stayed up");
        thread::sleep(Duration::from_millis(25));
    }
}

// ── daemon guard ─────────────────────────────────────────────────────────

struct DaemonGuard {
    child: Child,
}

impl DaemonGuard {
    fn spawn(port: u16, repo: &Path, data_dir: &Path) -> Self {
        let child = Command::new(trace_bin())
            .args([
                "serve-http",
                "--port",
                &port.to_string(),
                "--host",
                "127.0.0.1",
            ])
            .current_dir(repo)
            .env("TRACE_MCP_DATA_DIR", data_dir)
            .env("TRACE_MCP_ALLOW_TEST_ROOTS", "1")
            .env_remove("TRACE_MCP_DAEMON_PORT")
            .env_remove("TRACE_MCP_PRESET")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn trace serve-http");
        Self { child }
    }

    fn kill_hard(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for DaemonGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ── stdio MCP session probe ──────────────────────────────────────────────

struct StdioProbe {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: mpsc::Receiver<Value>,
    stderr: Option<JoinHandle<String>>,
}

impl StdioProbe {
    fn spawn(root: &str, db: &str, data_dir: &Path, port: u16) -> Self {
        Self::spawn_with_env(root, db, data_dir, port, &[])
    }

    fn spawn_with_env(
        root: &str,
        db: &str,
        data_dir: &Path,
        port: u16,
        extra_env: &[(&str, &str)],
    ) -> Self {
        let mut cmd = Command::new(trace_bin());
        cmd.args([
            "serve", "--stdio", "--root", root, "--db", db, "--preset", "minimal",
        ])
        .env("TRACE_MCP_DATA_DIR", data_dir)
        .env("TRACE_MCP_ALLOW_TEST_ROOTS", "1")
        .env("TRACE_MCP_DAEMON_PORT", port.to_string())
        // The 1s production budget times out on loaded CI runners and silently
        // drops the session to local mode; stay under the probe's 10s read.
        .env("TRACE_MCP_PROXY_INITIALIZE_TIMEOUT", "8000")
        .env_remove("TRACE_MCP_NO_DAEMON")
        .env_remove("TRACE_MCP_PRESET")
        .env_remove("TRACE_MCP_CLIENT_PROFILE");
        for (key, value) in extra_env {
            cmd.env(key, value);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn trace serve --stdio");
        let stdin = child.stdin.take().expect("stdin");
        let stdout = child.stdout.take().expect("stdout");
        let stderr = child.stderr.take().expect("stderr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let value: Value = serde_json::from_str(&line)
                    .unwrap_or_else(|err| panic!("invalid JSON from stdio server {line:?}: {err}"));
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let stderr_handle = thread::spawn(move || {
            let mut reader = BufReader::new(stderr);
            let mut text = String::new();
            let _ = reader.read_to_string(&mut text);
            text
        });
        Self {
            child,
            stdin: Some(stdin),
            rx,
            stderr: Some(stderr_handle),
        }
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{message}").expect("write request");
        stdin.flush().expect("flush request");
    }

    fn read(&self, timeout: Duration) -> Value {
        self.rx
            .recv_timeout(timeout)
            .unwrap_or_else(|err| panic!("waiting for stdio frame failed: {err}"))
    }

    /// Read frames until the response for `id`, ignoring notifications.
    fn read_id(&self, id: i64, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "no response for request id {id}");
            let frame = self.read(remaining);
            if frame.get("id").and_then(Value::as_i64) == Some(id) {
                return frame;
            }
        }
    }

    fn initialize(&mut self) -> Value {
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "stdio-proxy-test", "version": "1.0" }
            }
        }));
        let init = self.read_id(1, Duration::from_secs(10));
        assert_eq!(init["result"]["serverInfo"]["name"], "trace", "{init}");
        self.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        init
    }

    fn finish(mut self) -> (bool, String) {
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            match self.child.try_wait().expect("try_wait") {
                Some(status) => break status,
                None => {
                    assert!(
                        Instant::now() < deadline,
                        "stdio server did not exit after stdin EOF"
                    );
                    thread::sleep(Duration::from_millis(25));
                }
            }
        };
        let stderr = self
            .stderr
            .take()
            .map(|handle| handle.join().unwrap_or_default())
            .unwrap_or_default();
        (status.success(), stderr)
    }
}

impl Drop for StdioProbe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ── helpers ──────────────────────────────────────────────────────────────

fn index_fixture(repo: &str, db: &str, data_dir: &Path) {
    let out = Command::new(trace_bin())
        .args(["index", repo, "--db", db])
        .env("TRACE_MCP_DATA_DIR", data_dir)
        .env("TRACE_MCP_ALLOW_TEST_ROOTS", "1")
        .output()
        .expect("run trace index");
    assert!(
        out.status.success(),
        "index failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn tool_names(response: &Value) -> Vec<String> {
    response["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tools array in {response}"))
        .iter()
        .filter_map(|tool| tool["name"].as_str().map(str::to_string))
        .collect()
}

fn tool_text(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no tool text in {response}"));
    serde_json::from_str(text).unwrap_or_else(|err| panic!("tool text not JSON {text:?}: {err}"))
}

fn setup_fixture(tag: &str) -> (TempDir, String, String, std::path::PathBuf) {
    let tmp = TempDir::from_fixture(tag, "sample-repo");
    let repo = std::fs::canonicalize(tmp.path()).expect("canonicalize repo");
    let repo_str = repo.to_string_lossy().into_owned();
    let db = tmp.db_path();
    let db_str = db.to_string_lossy().into_owned();
    let data_dir = tmp.db_path().parent().expect("temp base").join("data");
    index_fixture(&repo_str, &db_str, &data_dir);
    (tmp, repo_str, db_str, data_dir)
}

// ── counting fake daemon ────────────────────────────────────────────────

struct CountingDaemon {
    port: u16,
    health_hits: Arc<AtomicUsize>,
    mcp_hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl CountingDaemon {
    fn start(data_dir: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake daemon");
        listener
            .set_nonblocking(true)
            .expect("nonblocking fake daemon");
        let port = listener.local_addr().expect("addr").port();
        let health_hits = Arc::new(AtomicUsize::new(0));
        let mcp_hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let health = Arc::clone(&health_hits);
        let mcp = Arc::clone(&mcp_hits);
        let stop_flag = Arc::clone(&stop);
        let data_dir = data_dir.to_string();
        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                        let mut buf = [0u8; 1024];
                        let read = stream.read(&mut buf).unwrap_or(0);
                        let request = String::from_utf8_lossy(&buf[..read]);
                        let is_mcp = request.starts_with("POST /mcp")
                            || request.starts_with("GET /mcp")
                            || request.starts_with("DELETE /mcp");
                        if is_mcp {
                            mcp.fetch_add(1, Ordering::SeqCst);
                        } else {
                            health.fetch_add(1, Ordering::SeqCst);
                        }
                        let body = format!(
                            r#"{{"status":"ok","transport":"http","pid":1,"dataDir":"{}"}}"#,
                            data_dir
                        );
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            health_hits,
            mcp_hits,
            stop,
            handle: Some(handle),
        }
    }

    fn total_hits(&self) -> usize {
        self.health_hits.load(Ordering::SeqCst) + self.mcp_hits.load(Ordering::SeqCst)
    }
}

impl Drop for CountingDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

// ── tests ────────────────────────────────────────────────────────────────

#[test]
fn proxy_serves_daemon_filters_preset_registers_client_and_escalates() {
    let (_tmp, repo, db, data_dir) = setup_fixture("cli-stdio-proxy-dispatch");
    let port = free_port();
    let mut daemon = DaemonGuard::spawn(port, Path::new(&repo), &data_dir);
    wait_for_health(port, &mut daemon.child);

    let mut client = StdioProbe::spawn(&repo, &db, &data_dir, port);
    let init = client.initialize();

    // Instructions follow the client's preset (minimal), not the daemon's
    // widened full registration surface (TRA-951).
    let instructions = init["result"]["instructions"]
        .as_str()
        .unwrap_or_else(|| panic!("missing instructions: {init}"));
    assert!(
        instructions.contains("get_outline"),
        "instructions should describe the minimal surface: {instructions}"
    );
    assert!(
        !instructions.contains("get_tests_for"),
        "instructions must not name tools outside the client preset: {instructions}"
    );

    // Proxy mode with the session preset applied at the boundary (the daemon
    // itself serves the full surface to proxy sessions).
    client.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
    let list = client.read_id(2, Duration::from_secs(10));
    let names = tool_names(&list);
    for expected in ["get_outline", "search", "load_tools", "get_preset_info"] {
        assert!(
            names.contains(&expected.to_string()),
            "missing {expected}: {names:?}"
        );
    }
    assert!(
        !names.contains(&"get_related_symbols".to_string()),
        "minimal preset should defer get_related_symbols: {names:?}"
    );

    // Client registration lifecycle: the stdio proxy announced itself.
    let clients = get_json(port, "/api/clients");
    let entry = clients["clients"]
        .as_array()
        .unwrap_or_else(|| panic!("no clients array in {clients}"))
        .iter()
        .find(|client| client["transport"] == "stdio-proxy")
        .unwrap_or_else(|| panic!("stdio-proxy client not registered: {clients}"));
    assert_eq!(entry["project"], repo, "{entry}");
    let client_id = entry["id"].as_str().expect("client id").to_string();

    // get_preset_info is answered locally from the daemon's advertised surface.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "get_preset_info", "arguments": {} }
    }));
    let info = client.read_id(3, Duration::from_secs(10));
    let payload = tool_text(&info);
    assert_eq!(payload["active_preset"], "minimal");
    let tool_names_info = payload["tool_names"].as_array().expect("tool_names");
    assert_eq!(payload["registered_tools"], tool_names_info.len());
    assert!(tool_names_info.iter().any(|name| name == "get_outline"));
    assert!(!tool_names_info
        .iter()
        .any(|name| name == "get_related_symbols"));
    assert!(payload["deferred_tools"]
        .as_array()
        .expect("deferred_tools")
        .iter()
        .any(|name| name == "get_related_symbols"));
    let presets = payload["available_presets"].as_array().expect("presets");
    let full = presets
        .iter()
        .find(|preset| preset["name"] == "full")
        .expect("full preset listed");
    assert_eq!(full["toolCount"], "all");
    assert!(presets
        .iter()
        .any(|preset| preset["name"] == "minimal" && preset["toolCount"].is_number()));

    // load_tools escalates against the daemon's full surface, replies locally,
    // and pushes tools/list_changed before the response.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/call",
        "params": { "name": "load_tools", "arguments": { "tools": ["get_related_symbols"] } }
    }));
    let notification = client.read(Duration::from_secs(10));
    assert_eq!(
        notification["method"], "notifications/tools/list_changed",
        "{notification}"
    );
    let loaded = client.read_id(4, Duration::from_secs(10));
    let payload = tool_text(&loaded);
    assert!(payload["loaded"]
        .as_array()
        .expect("loaded")
        .iter()
        .any(|name| name == "get_related_symbols"));
    let loaded_schema = payload["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .find(|tool| tool["name"] == "get_related_symbols")
        .expect("loaded tool schema");
    assert!(
        loaded_schema.get("input_schema").is_some(),
        "schema echoed back: {loaded_schema}"
    );

    client.send(&json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" }));
    let list = client.read_id(5, Duration::from_secs(10));
    assert!(
        tool_names(&list).contains(&"get_related_symbols".to_string()),
        "escalated tool now listed"
    );

    let (ok, stderr) = client.finish();
    assert!(ok, "stdio server failed: {stderr}");
    assert!(stderr.contains("serving MCP over stdio"), "{stderr}");
    assert!(stderr.contains("using proxy mode"), "{stderr}");

    // ProxyBackend.stop unregisters the stdio-proxy client and deletes its
    // daemon MCP session so daemon-side per-session state is reclaimed now.
    let clients_after = get_json(port, "/api/clients");
    assert!(
        !clients_after["clients"]
            .as_array()
            .expect("clients")
            .iter()
            .any(|client| client["id"] == client_id.as_str()),
        "client should be unregistered on exit: {clients_after}"
    );
    assert!(
        clients_after["clients"]
            .as_array()
            .expect("clients")
            .is_empty(),
        "daemon MCP session client should be removed on proxy exit: {clients_after}"
    );
    let debug = get_json(port, "/debug/memory");
    assert_eq!(
        debug["caches"]["sessionTransports"], 0,
        "daemon MCP session should be deleted on proxy exit: {debug}"
    );
}

#[cfg(unix)]
#[test]
fn proxy_releases_daemon_session_when_signalled() {
    let (_tmp, repo, db, data_dir) = setup_fixture("cli-stdio-proxy-signal");
    let port = free_port();
    let mut daemon = DaemonGuard::spawn(port, Path::new(&repo), &data_dir);
    wait_for_health(port, &mut daemon.child);

    for signal in ["TERM", "INT", "HUP"] {
        let mut client = StdioProbe::spawn(&repo, &db, &data_dir, port);
        client.initialize();
        client.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
        client.read_id(2, Duration::from_secs(10));

        // stdin stays open: only the signal can end the session.
        let killed = Command::new("kill")
            .args([format!("-{signal}"), client.child.id().to_string()])
            .status()
            .expect("kill");
        assert!(killed.success(), "kill -{signal} failed");
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = client.child.try_wait().expect("try_wait") {
                break status;
            }
            assert!(Instant::now() < deadline, "no exit after SIG{signal}");
            thread::sleep(Duration::from_millis(25));
        };
        assert!(status.success(), "SIG{signal} exit: {status}");

        let debug = get_json(port, "/debug/memory");
        assert_eq!(
            debug["caches"]["sessionTransports"], 0,
            "daemon MCP session should be deleted on SIG{signal}: {debug}"
        );
    }
}

#[test]
fn session_survives_daemon_death_with_local_fallback() {
    let (_tmp, repo, db, data_dir) = setup_fixture("cli-stdio-proxy-death");
    let port = free_port();
    let mut daemon = DaemonGuard::spawn(port, Path::new(&repo), &data_dir);
    wait_for_health(port, &mut daemon.child);
    assert_eq!(server_pid(port), daemon.child.id());

    let mut client = StdioProbe::spawn(&repo, &db, &data_dir, port);
    client.initialize();

    // Baseline call served by the daemon.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "get_outline", "arguments": { "path": "src/auth.ts" } }
    }));
    let before = client.read_id(2, Duration::from_secs(15));
    assert!(
        before.get("error").is_none(),
        "pre-kill call failed: {before}"
    );
    assert!(
        before["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("AuthService"),
        "unexpected outline payload: {before}"
    );

    // Kill the daemon mid-session (SIGKILL, like a crash).
    daemon.kill_hard();
    wait_for_port_down(port);

    // The very next request must be rescued into local mode and answered.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "get_outline", "arguments": { "path": "src/auth.ts" } }
    }));
    let after = client.read_id(3, Duration::from_secs(20));
    assert!(
        after.get("error").is_none(),
        "post-kill call should be served locally: {after}"
    );
    assert!(
        after["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("AuthService"),
        "post-kill outline payload: {after}"
    );

    // Subsequent requests keep working with no session drop.
    client.send(&json!({ "jsonrpc": "2.0", "id": 4, "method": "ping" }));
    let pong = client.read_id(4, Duration::from_secs(10));
    assert_eq!(pong["result"], json!({}));

    client.send(&json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" }));
    let list = client.read_id(5, Duration::from_secs(10));
    let names = tool_names(&list);
    assert!(names.contains(&"get_outline".to_string()));
    assert!(!names.contains(&"get_related_symbols".to_string()));

    // get_preset_info is implemented by the local Rust server too.
    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 6,
        "method": "tools/call",
        "params": { "name": "get_preset_info", "arguments": {} }
    }));
    let info = client.read_id(6, Duration::from_secs(10));
    let payload = tool_text(&info);
    assert_eq!(payload["active_preset"], "minimal");
    assert_eq!(
        payload["registered_tools"],
        payload["tool_names"].as_array().expect("tool_names").len()
    );
    assert!(payload["deferred_tools"]
        .as_array()
        .expect("deferred_tools")
        .iter()
        .any(|name| name == "get_related_symbols"));

    let (ok, stderr) = client.finish();
    assert!(ok, "stdio server failed: {stderr}");
    assert!(stderr.contains("promoting to local mode"), "{stderr}");
}

#[test]
fn proxy_reinitializes_session_after_daemon_restart() {
    let (_tmp, repo, db, data_dir) = setup_fixture("cli-stdio-proxy-restart");
    let port = free_port();
    let mut daemon = DaemonGuard::spawn(port, Path::new(&repo), &data_dir);
    wait_for_health(port, &mut daemon.child);

    let mut client = StdioProbe::spawn(&repo, &db, &data_dir, port);
    client.initialize();

    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "get_outline", "arguments": { "path": "src/auth.ts" } }
    }));
    let before = client.read_id(2, Duration::from_secs(15));
    assert!(
        before.get("error").is_none(),
        "pre-restart call failed: {before}"
    );

    // Crash and replace the daemon on the same port before the next request:
    // the proxy's session id is now stale and the daemon answers 404.
    daemon.kill_hard();
    wait_for_port_down(port);
    let mut replacement = DaemonGuard::spawn(port, Path::new(&repo), &data_dir);
    wait_for_health(port, &mut replacement.child);

    client.send(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": { "name": "get_outline", "arguments": { "path": "src/auth.ts" } }
    }));
    let after = client.read_id(3, Duration::from_secs(20));
    assert!(
        after.get("error").is_none(),
        "request after daemon restart should be retried on a fresh session: {after}"
    );
    assert!(
        after["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("AuthService"),
        "unexpected outline payload after restart: {after}"
    );

    let (ok, stderr) = client.finish();
    assert!(ok, "stdio server failed: {stderr}");
    assert!(
        stderr.contains("session reestablished after daemon restart"),
        "{stderr}"
    );
}

#[test]
fn no_daemon_env_runs_local_only_without_probing_or_proxying() {
    let (_tmp, repo, db, data_dir) = setup_fixture("cli-stdio-no-daemon");
    let fake = CountingDaemon::start("/some/other/data/dir");
    let mut client = StdioProbe::spawn_with_env(
        &repo,
        &db,
        &data_dir,
        fake.port,
        &[("TRACE_MCP_NO_DAEMON", "1")],
    );
    client.initialize();
    client.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
    let list = client.read_id(2, Duration::from_secs(10));
    assert!(
        tool_names(&list).contains(&"get_outline".to_string()),
        "local tools/list should answer: {list}"
    );
    let (ok, stderr) = client.finish();
    assert!(ok, "stdio server failed: {stderr}");
    assert!(
        stderr.contains("running local-only"),
        "expected local-only log, got: {stderr}"
    );
    assert!(
        !stderr.contains("using proxy mode"),
        "must not proxy with TRACE_MCP_NO_DAEMON=1: {stderr}"
    );
    assert_eq!(
        fake.total_hits(),
        0,
        "TRACE_MCP_NO_DAEMON=1 must not probe or proxy the fake daemon"
    );
}

#[test]
fn auto_spawn_false_config_runs_local_only_without_probing_or_proxying() {
    let (_tmp, repo, db, data_dir) = setup_fixture("cli-stdio-auto-spawn-off");
    std::fs::create_dir_all(&data_dir).expect("create data dir");
    std::fs::write(
        data_dir.join(".config.json"),
        r#"{"auto_spawn_daemon": false}"#,
    )
    .expect("write config");
    let fake = CountingDaemon::start(&data_dir.to_string_lossy());
    let mut client = StdioProbe::spawn(&repo, &db, &data_dir, fake.port);
    client.initialize();
    client.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
    let list = client.read_id(2, Duration::from_secs(10));
    assert!(
        tool_names(&list).contains(&"get_outline".to_string()),
        "local tools/list should answer: {list}"
    );
    let (ok, stderr) = client.finish();
    assert!(ok, "stdio server failed: {stderr}");
    assert!(
        stderr.contains("running local-only"),
        "expected local-only log, got: {stderr}"
    );
    assert_eq!(
        fake.total_hits(),
        0,
        "auto_spawn_daemon=false must not probe or proxy the fake daemon"
    );
}

#[test]
fn different_data_dir_daemon_is_not_proxied_to() {
    let (_tmp, repo, db, data_dir) = setup_fixture("cli-stdio-data-dir-mismatch");
    let foreign = TempDir::new("cli-stdio-foreign-home");
    let fake = CountingDaemon::start(&data_dir.to_string_lossy());
    let mut client = StdioProbe::spawn(&repo, &db, foreign.path(), fake.port);
    client.initialize();
    client.send(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }));
    let list = client.read_id(2, Duration::from_secs(10));
    assert!(
        tool_names(&list).contains(&"get_outline".to_string()),
        "local tools/list should answer: {list}"
    );
    let (ok, stderr) = client.finish();
    assert!(ok, "stdio server failed: {stderr}");
    assert!(
        stderr.contains("mode: local"),
        "expected local mode: {stderr}"
    );
    assert!(
        !stderr.contains("using proxy mode"),
        "must not proxy to a daemon from another data dir: {stderr}"
    );
    assert_eq!(
        fake.mcp_hits.load(Ordering::SeqCst),
        0,
        "daemon from a different data dir must never receive /mcp"
    );
}
