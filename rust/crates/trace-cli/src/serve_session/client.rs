// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Loopback HTTP client + daemon readiness probes used by the stdio session
//! proxy (`serve_session`). Extends `commands::http` with response headers
//! (needed for `mcp-session-id`) and timeout classification.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

#[derive(Debug, Clone)]
pub enum HttpError {
    Timeout,
    Io(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Timeout => write!(f, "request timed out"),
            HttpError::Io(message) => write!(f, "{message}"),
        }
    }
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    /// Lower-cased header names.
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        if let Some(value) = self.headers.get(name) {
            return Some(value);
        }
        if name.bytes().all(|byte| !byte.is_ascii_uppercase()) {
            return None;
        }
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Percent-encode a query-string value (RFC 3986 unreserved set kept).
pub fn url_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
    }
    out
}

/// Perform one HTTP/1.1 request against `127.0.0.1:<port>`.
pub fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<Response, HttpError> {
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|e: std::net::AddrParseError| HttpError::Io(e.to_string()))?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| map_io(&e))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut head =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    let mut has_content_type = false;
    for (key, value) in headers {
        if key.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    if let Some(payload) = body {
        if !has_content_type {
            head.push_str("Content-Type: application/json\r\n");
        }
        head.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    head.push_str("\r\n");

    stream.write_all(head.as_bytes()).map_err(|e| map_io(&e))?;
    if let Some(payload) = body {
        stream.write_all(payload).map_err(|e| map_io(&e))?;
    }
    let _ = stream.flush();

    let mut raw = Vec::with_capacity(512);
    let mut buf = [0u8; READ_CHUNK_BYTES];
    let mut header_end = None;
    let mut expected_total = None;
    loop {
        if expected_total.is_some_and(|total| raw.len() >= total) {
            break;
        }
        let read = stream.read(&mut buf).map_err(|e| map_io(&e))?;
        if read == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..read]);
        if header_end.is_none() {
            if let Some(end) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                header_end = Some(end);
                let (content_length, chunked) = body_framing(&raw[..end]);
                if !chunked {
                    if let Some(length) = content_length {
                        let total = end + 4 + length;
                        expected_total = Some(total);
                        if raw.len() < total {
                            raw.reserve(total - raw.len());
                        }
                    }
                }
            }
        }
    }
    parse_response(raw)
}

const READ_CHUNK_BYTES: usize = 4 * 1024;

/// Extract `Content-Length` and chunked-transfer framing from response headers.
fn body_framing(head: &[u8]) -> (Option<usize>, bool) {
    let head = String::from_utf8_lossy(head);
    let mut content_length = None;
    let mut chunked = false;
    for line in head.split("\r\n").skip(1) {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.eq_ignore_ascii_case("content-length") {
            content_length = value.trim().parse::<usize>().ok();
        } else if key.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    (content_length, chunked)
}

fn map_io(err: &std::io::Error) -> HttpError {
    if matches!(
        err.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) {
        HttpError::Timeout
    } else {
        HttpError::Io(err.to_string())
    }
}

fn parse_response(mut raw: Vec<u8>) -> Result<Response, HttpError> {
    let header_end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| {
            HttpError::Io(format!(
                "malformed HTTP response: {:?}",
                String::from_utf8_lossy(&raw[..raw.len().min(120)])
            ))
        })?;
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| HttpError::Io(format!("bad HTTP status line: {head:?}")))?;
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let body_start = header_end + 4;
    let chunked = headers
        .get("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        let raw_body = &raw[body_start..];
        decode_chunked(raw_body).unwrap_or_else(|| raw_body.to_vec())
    } else {
        // Compact the body in place instead of duplicating the response buffer.
        let body_len = raw.len().saturating_sub(body_start);
        raw.copy_within(body_start.., 0);
        raw.truncate(body_len);
        raw
    };
    Ok(Response {
        status,
        headers,
        body,
    })
}

fn decode_chunked(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    loop {
        let line_end = data.windows(2).position(|w| w == b"\r\n")?;
        let line = std::str::from_utf8(&data[..line_end]).ok()?;
        let size_text = line.split(';').next()?.trim();
        let size = usize::from_str_radix(size_text, 16).ok()?;
        data = &data[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        let end = size.checked_add(2)?;
        if data.len() < end {
            return None;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[end..];
    }
}

/// One `/health` probe. Mirrors TS `probeProxyReadiness`: health RTT is the
/// load signal; a bound port with a silent/timed-out health route is reported
/// as `busy` (alive but its event loop is stalled).
#[derive(Debug, Clone)]
pub struct Readiness {
    pub starting: bool,
    pub busy: bool,
    pub pid: Option<i64>,
    pub progress: Option<(i64, i64)>,
    pub rtt_ms: u64,
    pub data_dir: Option<String>,
}

/// State-home ownership check mirroring TS `daemonHealthOwnsDataDir`.
///
/// Prefers the daemon's `/health` `dataDir`; daemons predating that field fall
/// back to the `daemon.pid` recorded in the expected home matching `/health.pid`.
#[derive(Debug, Clone)]
pub struct DataDirOwnership {
    expected_data_dir: PathBuf,
    pid_file: PathBuf,
}

impl DataDirOwnership {
    pub fn new(expected_data_dir: impl Into<PathBuf>, pid_file: impl Into<PathBuf>) -> Self {
        Self {
            expected_data_dir: expected_data_dir.into(),
            pid_file: pid_file.into(),
        }
    }

    pub fn matches(&self, readiness: &Readiness) -> bool {
        if let Some(advertised) = readiness
            .data_dir
            .as_deref()
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
        {
            return canonical_data_dir(Path::new(advertised))
                == canonical_data_dir(&self.expected_data_dir);
        }
        let Some(pid) = readiness.pid else {
            return false;
        };
        let Ok(raw) = fs::read_to_string(&self.pid_file) else {
            return false;
        };
        raw.lines()
            .next()
            .and_then(|line| line.trim().parse::<i64>().ok())
            == Some(pid)
    }

    /// Readiness gate for a session that is *already* proxying to an owned
    /// daemon: a port-bound `busy` probe (health stalled) must not promote the
    /// session to local mode just because ownership cannot be re-proven while
    /// `/health` is silent. Adoption paths use strict [`Self::matches`].
    pub fn allows_proxy_readiness(&self, readiness: &Readiness) -> bool {
        readiness.busy || self.matches(readiness)
    }
}

fn canonical_data_dir(dir: &Path) -> PathBuf {
    let resolved = trace_core::normalize_abs(dir);
    fs::canonicalize(&resolved).unwrap_or(resolved)
}

pub const HEALTH_TIMEOUT_MS: u64 = 500;
const TCP_PROBE_TIMEOUT_MS: u64 = 500;

fn parse_health_response(started: Instant, res: Response) -> Option<Readiness> {
    if !res.is_success() {
        return None;
    }
    let value: Value = serde_json::from_slice(&res.body).ok()?;
    let status = value.get("status").and_then(Value::as_str).unwrap_or("ok");
    let pid = value.get("pid").and_then(Value::as_i64);
    let data_dir = value
        .get("dataDir")
        .and_then(Value::as_str)
        .map(str::to_string);
    let progress = value.get("progress").and_then(|progress| {
        let ready = progress.get("projectsReady")?.as_i64()?;
        let total = progress.get("projectsTotal")?.as_i64()?;
        if ready < 0 || total < 0 {
            None
        } else {
            Some((ready, total))
        }
    });
    Some(Readiness {
        starting: status == "starting",
        busy: false,
        pid,
        progress,
        rtt_ms: started.elapsed().as_millis() as u64,
        data_dir,
    })
}

/// Full readiness probe mirroring TS `probeProxyReadiness`: a 200 `/health`
/// body carries status/progress; a transport failure on `/health` falls back
/// to a TCP connect to tell a bound-but-busy daemon from a dead one; a non-200
/// or malformed body is an unhealthy daemon (the dead-fast path).
pub fn probe_readiness(port: u16) -> Option<Readiness> {
    let started = Instant::now();
    match request(
        port,
        "GET",
        "/health",
        &[],
        None,
        Duration::from_millis(HEALTH_TIMEOUT_MS),
    ) {
        Ok(res) => parse_health_response(started, res),
        Err(_) => {
            if port_bound(port) {
                Some(Readiness {
                    starting: false,
                    busy: true,
                    pid: None,
                    progress: None,
                    rtt_ms: started.elapsed().as_millis() as u64,
                    data_dir: None,
                })
            } else {
                None
            }
        }
    }
}

/// Ownership-filtered readiness probe: a daemon that answers `/health` from a
/// different state home is treated as absent, so a session with isolated
/// `TRACE_MCP_DATA_DIR` never proxies to the live default-home daemon.
pub fn probe_owned_readiness(port: u16, ownership: &DataDirOwnership) -> Option<Readiness> {
    probe_readiness(port).filter(|readiness| ownership.matches(readiness))
}

/// Ownership-filtered readiness for an already-proxying session: preserves
/// port-bound `busy` probes so a stalled own daemon keeps its proxy behavior
/// (TRA-1997 / GH#1448), while rejecting a daemon from another state home.
pub fn probe_proxy_readiness(port: u16, ownership: &DataDirOwnership) -> Option<Readiness> {
    probe_readiness(port).filter(|readiness| ownership.allows_proxy_readiness(readiness))
}

pub fn port_bound(port: u16) -> bool {
    let Ok(addr) = format!("127.0.0.1:{port}").parse::<SocketAddr>() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, Duration::from_millis(TCP_PROBE_TIMEOUT_MS)).is_ok()
}

/// Parse a daemon `/mcp` response body. We request `Accept: application/json`,
/// so the daemon answers a JSON body; an SSE-framed body is also decoded as a
/// fallback in case a proxy/daemon chooses `text/event-stream`.
pub fn parse_mcp_body(body: &[u8]) -> Option<Value> {
    if body.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_slice::<Value>(body) {
        return Some(value);
    }
    let text = String::from_utf8_lossy(body);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(data) = trimmed.strip_prefix("data:") {
            let data = data.trim();
            if !data.is_empty() {
                if let Ok(value) = serde_json::from_str::<Value>(data) {
                    return Some(value);
                }
            }
        }
    }
    None
}

/// Read a non-negative integer millisecond env override (`TRACE_MCP_*`).
pub fn env_ms(name: &str, default_ms: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|raw| {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return None;
            }
            trimmed.parse::<u64>().ok()
        })
        .unwrap_or(default_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encode_keeps_unreserved_and_escapes_rest() {
        assert_eq!(
            url_encode("/tmp/a b+c~_.-AZ09"),
            "%2Ftmp%2Fa%20b%2Bc~_.-AZ09"
        );
    }

    #[test]
    fn parse_response_compacts_non_chunked_body_in_place() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Trace: yes\r\n\r\nhello".to_vec();
        let response = parse_response(raw).expect("valid response");
        assert_eq!(response.status, 200);
        assert_eq!(response.header("content-length"), Some("5"));
        assert_eq!(response.header("Content-Length"), Some("5"));
        assert_eq!(response.body, b"hello");
    }

    #[test]
    fn parse_response_decodes_chunked_body() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n".to_vec();
        let response = parse_response(raw).expect("valid chunked response");
        assert_eq!(response.body, b"hello world");
    }

    #[test]
    fn parse_response_rejects_malformed_head() {
        assert!(matches!(
            parse_response(b"not http".to_vec()),
            Err(HttpError::Io(_))
        ));
        assert!(matches!(
            parse_response(b"HTTP/1.1 nope\r\n\r\n".to_vec()),
            Err(HttpError::Io(_))
        ));
    }

    fn readiness(data_dir: Option<&str>, pid: Option<i64>) -> Readiness {
        Readiness {
            starting: false,
            busy: false,
            pid,
            progress: None,
            rtt_ms: 0,
            data_dir: data_dir.map(str::to_string),
        }
    }

    #[test]
    fn readiness_ownership_prefers_health_data_dir() {
        let tmp = trace_testkit::TempDir::new("ownership-data-dir");
        let expected = tmp.path().join("home");
        fs::create_dir_all(&expected).unwrap();
        let ownership = DataDirOwnership::new(expected.clone(), expected.join("daemon.pid"));

        assert!(ownership.matches(&readiness(Some(&expected.to_string_lossy()), None)));
        let other = tmp.path().join("other-home");
        assert!(!ownership.matches(&readiness(Some(&other.to_string_lossy()), None)));
        // dataDir wins over a coincidentally matching pid.
        fs::write(expected.join("daemon.pid"), "42\n").unwrap();
        assert!(!ownership.matches(&readiness(Some(&other.to_string_lossy()), Some(42))));
    }

    #[test]
    fn busy_readiness_is_unowned_but_allowed_for_proxy_rescue() {
        let tmp = trace_testkit::TempDir::new("ownership-busy");
        let expected = tmp.path().join("home");
        fs::create_dir_all(&expected).unwrap();
        let ownership = DataDirOwnership::new(expected.clone(), expected.join("daemon.pid"));
        let busy = Readiness {
            starting: false,
            busy: true,
            pid: None,
            progress: None,
            rtt_ms: 1,
            data_dir: None,
        };
        // Unproven ownership: never adopt on bootstrap/readopt...
        assert!(!ownership.matches(&busy));
        // ...but an already-proxying session keeps serving on proxy.
        assert!(ownership.allows_proxy_readiness(&busy));
        let foreign = readiness(Some("/some/other/home"), None);
        assert!(!ownership.allows_proxy_readiness(&foreign));
    }

    #[test]
    fn readiness_ownership_falls_back_to_pid_file() {
        let tmp = trace_testkit::TempDir::new("ownership-pid-file");
        let expected = tmp.path().join("home");
        fs::create_dir_all(&expected).unwrap();
        let pid_file = expected.join("daemon.pid");
        let ownership = DataDirOwnership::new(expected, pid_file.clone());

        assert!(!ownership.matches(&readiness(None, Some(42))));
        fs::write(&pid_file, "42\nstart-token\n").unwrap();
        assert!(ownership.matches(&readiness(None, Some(42))));
        assert!(!ownership.matches(&readiness(None, Some(43))));
        assert!(!ownership.matches(&readiness(None, None)));
    }
}
