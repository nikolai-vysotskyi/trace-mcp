// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared helpers for trace-daemon integration tests: a real TCP HTTP client
//! and chunked SSE reader (std-only), temp-dir daemon launcher, registry
//! seed helper and polling utilities.

#![allow(dead_code)]

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use trace_daemon::{Daemon, DaemonConfig};
use trace_testkit::TempDir;

/// Copy `rust/fixtures/<name>` into `dest`.
pub fn copy_fixture(name: &str, dest: &Path) {
    let src = trace_testkit::fixture_path(name);
    assert!(src.is_dir(), "missing fixture {}", src.display());
    trace_testkit::copy_dir_recursive(&src, dest).expect("copy fixture");
}

/// Percent-encode a path for query usage.
pub fn urlencode(input: &str) -> String {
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

/// URL-encoded `?project=` clause.
pub fn project_query(path: &str, project: &str) -> String {
    format!("{path}?project={}", urlencode(project))
}

/// Parsed HTTP response.
#[derive(Debug, Clone)]
pub struct TestResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl TestResponse {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|err| {
            panic!(
                "invalid JSON response body (status {}): {:?} ({err})",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn content_type(&self) -> &str {
        self.header("content-type").unwrap_or("")
    }
}

/// Parse a raw HTTP/1.1 response (headers + body read to EOF).
pub fn parse_response(raw: &[u8]) -> TestResponse {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or_else(|| {
            panic!(
                "no HTTP header terminator in response: {:?}",
                String::from_utf8_lossy(raw)
            )
        });
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("invalid HTTP status line: {status_line:?}"));
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    TestResponse {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

/// Send one HTTP/1.1 request with `Connection: close` and read the response.
pub fn request(
    addr: SocketAddr,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> TestResponse {
    request_with_host(addr, &addr.to_string(), method, target, headers, body)
}

/// Like [`request`], with an explicit `Host` header value (so tests can send
/// non-loopback Host values for DNS-rebinding checks).
pub fn request_with_host(
    addr: SocketAddr,
    host: &str,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> TestResponse {
    let mut stream = TcpStream::connect(addr).expect("connect to daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut head = format!("{method} {target} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    if let Some(body) = body {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    for (key, value) in headers {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .expect("write request head");
    if let Some(body) = body {
        stream.write_all(body).expect("write request body");
    }
    stream.flush().expect("flush request");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read response");
    parse_response(&raw)
}

/// Extract JSON-RPC messages from an SSE response body (`data:` lines).
pub fn parse_sse_json(body: &str) -> Vec<Value> {
    body.lines()
        .filter_map(|line| line.trim().strip_prefix("data:"))
        .map(|data| serde_json::from_str(data.trim()).expect("SSE data JSON"))
        .collect()
}

/// Poll `cond` every 20 ms until it returns true or `timeout` elapses.
pub fn wait_until<F: FnMut() -> bool>(timeout: Duration, mut cond: F) {
    let deadline = Instant::now() + timeout;
    loop {
        if cond() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "condition not satisfied within {timeout:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Seed `<data_dir>/registry.json` with entries for `roots` (matching the TS
/// entry schema; DB files need not exist yet).
pub fn write_registry(data_dir: &Path, roots: &[&Path]) {
    fs::create_dir_all(data_dir).expect("create data dir");
    let mut projects = serde_json::Map::new();
    for root in roots {
        let root_str = root.to_string_lossy().into_owned();
        let db_path = trace_daemon::registry::db_path_for(data_dir, &root_str);
        projects.insert(
            root_str.clone(),
            json!({
                "name": trace_core::project_name(&root_str),
                "root": root_str,
                "dbPath": db_path.to_string_lossy(),
                "lastIndexed": null,
                "addedAt": "2026-01-01T00:00:00.000Z",
            }),
        );
    }
    let rendered = serde_json::to_string_pretty(&json!({
        "version": 1,
        "projects": projects,
    }))
    .expect("serialize registry");
    fs::write(data_dir.join("registry.json"), rendered).expect("write registry");
}

/// Read the daemon token written by `Daemon::start` in `data_dir`.
pub fn daemon_token(data_dir: &Path) -> String {
    fs::read_to_string(data_dir.join("daemon-token"))
        .expect("daemon token file")
        .trim()
        .to_string()
}

/// A daemon running on an ephemeral loopback port inside an isolated temp dir.
pub struct RunningDaemon {
    daemon: Daemon,
    pub addr: SocketAddr,
    #[allow(dead_code)]
    tmp: TempDir,
    pub data_dir: PathBuf,
    pub token: String,
    pub root: PathBuf,
    pub second: PathBuf,
    pub base: PathBuf,
}

impl RunningDaemon {
    /// Start with the fixture repo at `root` and a second fixture at `second`,
    /// both copied into a fresh temp directory (`add_cwd_project=false`).
    pub fn start() -> Self {
        Self::start_with(|_| {}, |_, _, _| {})
    }

    /// Start with config tweaks and optional pre-start setup (`prepare` gets
    /// `data_dir`, `root`, `base`).
    pub fn start_with(
        tweak: impl FnOnce(&mut DaemonConfig),
        prepare: impl FnOnce(&Path, &Path, &Path),
    ) -> Self {
        let tmp = TempDir::from_fixture("daemon-it", "daemon/repo");
        let base = tmp.db_path().parent().expect("temp base").to_path_buf();
        let root = tmp.path().to_path_buf();
        let second = base.join("second");
        copy_fixture("daemon/second", &second);
        let data_dir = base.join("data");
        prepare(&data_dir, &root, &base);
        let mut config = DaemonConfig::new(&data_dir);
        config.allow_test_roots = true;
        config.port = 0;
        config.add_cwd_project = false;
        config.sse_ping_interval = Duration::from_millis(40);
        config.session_idle_ttl = Duration::from_secs(60);
        config.session_sweep_interval = Duration::from_secs(5);
        tweak(&mut config);
        let daemon = Daemon::start(config).expect("start daemon");
        let addr = daemon.local_addr();
        let token = daemon_token(&data_dir);
        Self {
            daemon,
            addr,
            tmp,
            data_dir,
            token,
            root,
            second,
            base,
        }
    }

    pub fn root_str(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    pub fn second_str(&self) -> String {
        self.second.to_string_lossy().into_owned()
    }

    pub fn request(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> TestResponse {
        let mut all: Vec<(&str, &str)> = headers.to_vec();
        let is_api = target == "/api" || target.starts_with("/api/") || target.starts_with("/api?");
        let mutating = !matches!(
            method.to_ascii_uppercase().as_str(),
            "GET" | "HEAD" | "OPTIONS"
        );
        let has_token = headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case("x-trace-token"));
        if is_api && mutating && !has_token {
            all.push(("X-Trace-Token", self.token.as_str()));
        }
        request(self.addr, method, target, &all, body)
    }

    pub fn request_json(&self, method: &str, target: &str, body: &Value) -> TestResponse {
        self.request_json_with_headers(method, target, &[], body)
    }

    pub fn request_json_with_headers(
        &self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &Value,
    ) -> TestResponse {
        let raw = serde_json::to_vec(body).expect("serialize request body");
        let mut all: Vec<(&str, &str)> = headers.to_vec();
        all.push(("Content-Type", "application/json"));
        self.request(method, target, &all, Some(&raw))
    }

    pub fn wait_startup(&self) {
        wait_until(Duration::from_secs(5), || {
            self.request("GET", "/health", &[], None).json()["status"] == "ok"
        });
    }

    pub fn wait_project_ready(&self, root: &str) {
        wait_until(Duration::from_secs(8), || {
            let health = self.request("GET", "/health", &[], None).json();
            health["projects"]
                .as_array()
                .map(|projects| {
                    projects.iter().any(|project| {
                        project["root"] == root
                            && project["status"] == "ready"
                            && project["resident"] == true
                    })
                })
                .unwrap_or(false)
        });
    }

    pub fn wait_project_in_api(&self, root: &str) {
        wait_until(Duration::from_secs(8), || {
            let projects = self.request("GET", "/api/projects", &[], None).json();
            projects["projects"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .any(|project| project["root"] == root && project["resident"] == true)
                })
                .unwrap_or(false)
        });
    }

    pub fn register(&self, root: &str) -> TestResponse {
        self.request_json("POST", "/api/projects", &json!({ "root": root }))
    }

    /// Register and wait until the project is resident/ready.
    pub fn register_ready(&self, root: &str) {
        let response = self.register(root);
        assert_eq!(response.status, 201, "add project: {}", response.text());
        self.wait_project_ready(root);
    }

    pub fn health(&self) -> Value {
        self.request("GET", "/health", &[], None).json()
    }

    pub fn clients(&self) -> Vec<Value> {
        let body = self.request("GET", "/api/clients", &[], None).json();
        body["clients"].as_array().cloned().unwrap_or_default()
    }

    /// Send an MCP initialize request and return `(response, session_id)`.
    pub fn mcp_initialize(
        &self,
        target: &str,
        headers: &[(&str, &str)],
        client_name: &str,
        protocol_version: &str,
    ) -> (TestResponse, Option<String>) {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": protocol_version,
                "capabilities": {},
                "clientInfo": { "name": client_name, "version": "0.1.0" },
            }
        });
        let response = self.request_json_with_headers("POST", target, headers, &body);
        let session_id = response.header("mcp-session-id").map(str::to_string);
        (response, session_id)
    }

    pub fn shutdown(&self, reason: &str) {
        self.daemon.shutdown(reason);
    }
}

impl Drop for RunningDaemon {
    fn drop(&mut self) {
        self.daemon.shutdown("test-drop");
    }
}

/// One decoded item from a chunked SSE stream.
#[derive(Debug, Clone, PartialEq)]
pub enum SseItem {
    Data(Value),
    Comment(String),
    Eof,
}

/// Chunked SSE client over a raw socket.
pub struct SseClient {
    reader: BufReader<TcpStream>,
    buffer: Vec<u8>,
}

impl SseClient {
    /// Open `GET <target>` with `Accept: text/event-stream` and assert a
    /// chunked `200 text/event-stream` response.
    pub fn connect(addr: SocketAddr, target: &str, headers: &[(&str, &str)]) -> Self {
        let stream = TcpStream::connect(addr).expect("connect SSE");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut writer = stream.try_clone().expect("clone stream");
        let mut request = format!(
            "GET {target} HTTP/1.1\r\nHost: {addr}\r\nAccept: text/event-stream\r\nConnection: keep-alive\r\n"
        );
        for (key, value) in headers {
            request.push_str(&format!("{key}: {value}\r\n"));
        }
        request.push_str("\r\n");
        writer.write_all(request.as_bytes()).expect("write SSE req");
        writer.flush().expect("flush SSE req");
        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).expect("SSE status");
        assert!(
            status_line.starts_with("HTTP/1.1 200"),
            "unexpected SSE status: {status_line:?}"
        );
        let mut response_headers = HashMap::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("SSE header");
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some((key, value)) = trimmed.split_once(':') {
                response_headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
        assert_eq!(
            response_headers.get("content-type").map(String::as_str),
            Some("text/event-stream")
        );
        assert_eq!(
            response_headers
                .get("transfer-encoding")
                .map(String::as_str),
            Some("chunked"),
            "SSE must be chunked: {response_headers:?}"
        );
        Self {
            reader,
            buffer: Vec::new(),
        }
    }

    /// Read the next SSE frame, waiting up to `timeout` for network data.
    /// Returns `None` when no complete frame arrived within the timeout.
    pub fn next_item(&mut self, timeout: Duration) -> Option<SseItem> {
        if let Some(item) = self.take_buffered() {
            return Some(item);
        }
        self.reader.get_ref().set_read_timeout(Some(timeout)).ok();
        loop {
            let mut size_line = String::new();
            match self.reader.read_line(&mut size_line) {
                Ok(0) => return Some(SseItem::Eof),
                Ok(_) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return None
                }
                Err(_) => return Some(SseItem::Eof),
            }
            let trimmed = size_line.trim().trim_end_matches('\r');
            let size = match usize::from_str_radix(trimmed, 16) {
                Ok(size) => size,
                Err(_) => return Some(SseItem::Eof),
            };
            if size == 0 {
                return Some(SseItem::Eof);
            }
            let mut chunk = vec![0u8; size + 2];
            if self.reader.read_exact(&mut chunk).is_err() {
                return Some(SseItem::Eof);
            }
            self.buffer.extend_from_slice(&chunk[..size]);
            if let Some(item) = self.take_buffered() {
                return Some(item);
            }
        }
    }

    fn take_buffered(&mut self) -> Option<SseItem> {
        let pos = self
            .buffer
            .windows(2)
            .position(|window| window == b"\n\n")?;
        let frame = String::from_utf8_lossy(&self.buffer[..pos]).into_owned();
        let rest = self.buffer[pos + 2..].to_vec();
        self.buffer = rest;
        if let Some(data) = frame.lines().find_map(|line| line.strip_prefix("data:")) {
            let value: Value = serde_json::from_str(data.trim())
                .unwrap_or_else(|err| panic!("invalid SSE data frame {data:?}: {err}"));
            Some(SseItem::Data(value))
        } else if let Some(comment) = frame.lines().find_map(|line| line.strip_prefix(':')) {
            Some(SseItem::Comment(comment.trim().to_string()))
        } else {
            Some(SseItem::Comment(frame))
        }
    }

    /// Wait for the next `data:` event matching `predicate`, skipping comments.
    pub fn wait_event(
        &mut self,
        timeout: Duration,
        mut predicate: impl FnMut(&Value) -> bool,
    ) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                panic!("timed out waiting for SSE event");
            }
            match self.next_item(remaining) {
                Some(SseItem::Data(value)) if predicate(&value) => return value,
                Some(SseItem::Data(_)) | Some(SseItem::Comment(_)) => {}
                Some(SseItem::Eof) => panic!("SSE stream closed before expected event"),
                None => panic!("timed out waiting for SSE event"),
            }
        }
    }

    /// Wait for an SSE comment containing `needle`.
    pub fn wait_comment(&mut self, timeout: Duration, needle: &str) {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                panic!("timed out waiting for SSE comment {needle:?}");
            }
            match self.next_item(remaining) {
                Some(SseItem::Comment(comment)) if comment.contains(needle) => return,
                Some(SseItem::Comment(_)) => {}
                Some(SseItem::Data(_)) => {}
                Some(SseItem::Eof) => panic!("SSE stream closed before comment {needle:?}"),
                None => panic!("timed out waiting for SSE comment {needle:?}"),
            }
        }
    }
}
