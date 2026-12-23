// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Loopback HTTP client + daemon readiness probes used by the stdio session
//! proxy (`serve_session`). Extends `commands::http` with response headers
//! (needed for `mcp-session-id`) and timeout classification.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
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
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => {
                out.push('%');
                out.push_str(&format!("{byte:02X}"));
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

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| map_io(&e))?;
    parse_response(&raw)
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

fn parse_response(raw: &[u8]) -> Result<Response, HttpError> {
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
    let raw_body = &raw[header_end + 4..];
    let chunked = headers
        .get("transfer-encoding")
        .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
    let body = if chunked {
        decode_chunked(raw_body).unwrap_or_else(|| raw_body.to_vec())
    } else {
        raw_body.to_vec()
    };
    Ok(Response {
        status,
        headers,
        body,
    })
}

fn decode_chunked(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data.windows(2).position(|w| w == b"\r\n")?;
        let line = std::str::from_utf8(&data[..line_end]).ok()?;
        let size_text = line.split(';').next()?.trim();
        let size = usize::from_str_radix(size_text, 16).ok()?;
        data = &data[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        if data.len() < size + 2 {
            return None;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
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
                })
            } else {
                None
            }
        }
    }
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
