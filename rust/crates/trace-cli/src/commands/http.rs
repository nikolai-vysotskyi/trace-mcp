// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Tiny blocking loopback HTTP client for daemon client commands and
//! `index-file` (no external HTTP dependency).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

#[derive(Debug)]
pub enum HttpError {
    Timeout,
    Io(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Timeout => write!(f, "request timed out"),
            HttpError::Io(msg) => write!(f, "{msg}"),
        }
    }
}

pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

impl HttpResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Perform one HTTP/1.1 request against `127.0.0.1:<port>`.
pub fn request(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    timeout: Duration,
) -> Result<HttpResponse, HttpError> {
    request_with_headers(port, method, path, &[], body, timeout)
}

/// Like [`request`], with extra request headers (e.g. the daemon token for
/// state-changing `/api/*` routes).
pub fn request_with_headers(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
    timeout: Duration,
) -> Result<HttpResponse, HttpError> {
    let addr: SocketAddr = format!("127.0.0.1:{port}")
        .parse()
        .map_err(|e: std::net::AddrParseError| HttpError::Io(e.to_string()))?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| {
        if matches!(
            e.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            HttpError::Timeout
        } else {
            HttpError::Io(e.to_string())
        }
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAccept: */*\r\n"
    );
    for (name, value) in headers {
        req.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(payload) = body {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    if let Some(payload) = body {
        req.push_str(payload);
    }

    stream.write_all(req.as_bytes()).map_err(|e| map_io(&e))?;
    let _ = stream.flush();

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| map_io(&e))?;
    let text = String::from_utf8_lossy(&raw);
    let (head, body_part) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .unwrap_or((text.as_ref(), ""));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    Ok(HttpResponse {
        status,
        body: body_part.to_string(),
    })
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

/// GET `path`, returning parsed JSON when 2xx.
pub fn get_json(port: u16, path: &str, timeout_ms: u64) -> Option<serde_json::Value> {
    let res = request(port, "GET", path, None, Duration::from_millis(timeout_ms)).ok()?;
    if !res.is_success() {
        return None;
    }
    serde_json::from_str(&res.body).ok()
}
