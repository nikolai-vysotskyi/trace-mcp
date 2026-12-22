// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Minimal HTTP/1.1 transport for the daemon (std-only, thread-per-connection).
//!
//! Scope: one request per connection on a blocking socket, `Content-Length`
//! bodies (cap 5 MiB like TS `MAX_BODY_SIZE`), `Connection: close` JSON
//! responses, and chunked `text/event-stream` responses for SSE. No TLS, no
//! HTTP/2, no request keep-alive, no chunked request bodies.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::Value;

/// Request body cap mirroring `MAX_BODY_SIZE` in `src/cli.ts`.
pub const MAX_BODY_SIZE: usize = 5 * 1024 * 1024;
/// Maximum request line length.
const MAX_LINE_BYTES: usize = 16 * 1024;
/// Maximum total header bytes.
const MAX_HEADER_BYTES: usize = 64 * 1024;

/// CORS headers attached to every response (mirrors TS `src/cli.ts:1552`).
pub const CORS_HEADERS: [(&str, &str); 2] = [
    ("Access-Control-Allow-Origin", "*"),
    (
        "Access-Control-Expose-Headers",
        "X-Graph-Nodes, X-Graph-Edges, X-Graph-Communities",
    ),
];

/// Parsed HTTP request.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: String,
    /// Raw request target (origin-form usually).
    pub target: String,
    /// Path portion without query string.
    pub path: String,
    /// Decoded query parameters in order (repeated keys preserved).
    pub query: Vec<(String, String)>,
    /// Request headers with lower-case names.
    pub headers: HashMap<String, String>,
    /// Request body decoded from `Content-Length`.
    pub body: Vec<u8>,
}

impl HttpRequest {
    /// Header value by case-insensitive name.
    pub fn header(&self, name: &str) -> Option<&str> {
        // Stored names are already lower-case; avoid allocating a lowercased
        // probe string on the hot path and only scan for mixed-case callers.
        if let Some(value) = self.headers.get(name) {
            return Some(value.as_str());
        }
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// First query parameter with `name`.
    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Lower-cased `Accept` header, or empty string when missing.
    pub fn accept(&self) -> String {
        self.header("accept")
            .unwrap_or_default()
            .to_ascii_lowercase()
    }

    /// True when the client asked for `text/event-stream` (or `*/*`).
    pub fn accepts_event_stream(&self) -> bool {
        let Some(accept) = self.header("accept") else {
            return false;
        };
        contains_ascii_case_insensitive(accept, "text/event-stream")
            || contains_ascii_case_insensitive(accept, "*/*")
    }
}

fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    let (haystack, needle) = (haystack.as_bytes(), needle.as_bytes());
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

/// Failure modes while reading a request.
#[derive(Debug)]
pub enum ReadRequestError {
    /// Transport/read failure (connection dropped, timeout).
    Io(io::Error),
    /// Malformed request or unsupported framing (reply 400).
    Invalid(String),
    /// Declared body exceeds [`MAX_BODY_SIZE`] (reply 413).
    TooLarge,
}

impl From<io::Error> for ReadRequestError {
    fn from(err: io::Error) -> Self {
        ReadRequestError::Io(err)
    }
}

fn read_line_limited_into<R: BufRead>(
    reader: &mut R,
    max: usize,
    out: &mut Vec<u8>,
) -> io::Result<bool> {
    out.clear();
    loop {
        let buf = reader.fill_buf()?;
        if buf.is_empty() {
            return Ok(!out.is_empty());
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            if out.len() + pos + 1 > max {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "header line too long",
                ));
            }
            out.extend_from_slice(&buf[..=pos]);
            reader.consume(pos + 1);
            return Ok(true);
        }
        let len = buf.len();
        if out.len() + len > max {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "header line too long",
            ));
        }
        out.extend_from_slice(buf);
        reader.consume(len);
    }
}

/// Read one HTTP request from `reader`. Returns `Ok(None)` on clean EOF
/// before any bytes of a request line.
pub fn read_request<R: BufRead>(reader: &mut R) -> Result<Option<HttpRequest>, ReadRequestError> {
    read_request_with_continue(reader, &mut || {})
}

/// Same as [`read_request`], invoking `on_continue` before reading the body
/// when the client sent `Expect: 100-continue`.
pub fn read_request_with_continue<R: BufRead>(
    reader: &mut R,
    on_continue: &mut dyn FnMut(),
) -> Result<Option<HttpRequest>, ReadRequestError> {
    let mut line_buf = Vec::with_capacity(256);
    let has_first = match read_line_limited_into(reader, MAX_LINE_BYTES, &mut line_buf) {
        Ok(has_first) => has_first,
        Err(err) if err.kind() == io::ErrorKind::InvalidData => {
            return Err(ReadRequestError::Invalid(err.to_string()))
        }
        Err(err) => return Err(ReadRequestError::Io(err)),
    };
    if !has_first {
        return Ok(None);
    }
    let (method, target) = {
        let first_line = String::from_utf8_lossy(&line_buf);
        let first_line = first_line.trim_end_matches(['\r', '\n']);
        let mut parts = first_line.split_whitespace();
        let (Some(method), Some(target), Some(version)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err(ReadRequestError::Invalid(
                "malformed request line".to_string(),
            ));
        };
        if parts.next().is_some() {
            return Err(ReadRequestError::Invalid(
                "malformed request line".to_string(),
            ));
        }
        if !version.starts_with("HTTP/1.") {
            return Err(ReadRequestError::Invalid(format!(
                "unsupported HTTP version: {version}"
            )));
        }
        (method.to_ascii_uppercase(), target.to_string())
    };

    let mut headers: HashMap<String, String> = HashMap::with_capacity(16);
    let mut header_bytes = 0usize;
    let mut last_header: Option<String> = None;
    loop {
        let has_line = match read_line_limited_into(reader, MAX_LINE_BYTES, &mut line_buf) {
            Ok(has_line) => has_line,
            Err(err) if err.kind() == io::ErrorKind::InvalidData => {
                return Err(ReadRequestError::Invalid(err.to_string()))
            }
            Err(err) => return Err(ReadRequestError::Io(err)),
        };
        if !has_line {
            return Err(ReadRequestError::Invalid(
                "unexpected EOF in headers".to_string(),
            ));
        }
        header_bytes += line_buf.len();
        if header_bytes > MAX_HEADER_BYTES {
            return Err(ReadRequestError::Invalid(
                "request headers too large".to_string(),
            ));
        }
        let text = String::from_utf8_lossy(&line_buf);
        let trimmed = text.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if trimmed.starts_with(' ') || trimmed.starts_with('\t') {
            // Obsolete line folding: append to the previous header value.
            if let Some(key) = &last_header {
                if let Some(value) = headers.get_mut(key) {
                    value.push(' ');
                    value.push_str(trimmed.trim());
                }
            }
            continue;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err(ReadRequestError::Invalid(
                "malformed header line".to_string(),
            ));
        };
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() {
            return Err(ReadRequestError::Invalid(
                "malformed header line".to_string(),
            ));
        }
        let value = value.trim().to_string();
        headers
            .entry(name.clone())
            .and_modify(|existing| {
                existing.push_str(", ");
                existing.push_str(&value);
            })
            .or_insert(value);
        last_header = Some(name);
    }

    if let Some(encoding) = headers.get("transfer-encoding") {
        if !encoding.eq_ignore_ascii_case("identity") {
            return Err(ReadRequestError::Invalid(
                "Transfer-Encoding other than identity is not supported (use Content-Length)"
                    .to_string(),
            ));
        }
    }

    let content_length = match headers.get("content-length") {
        Some(raw) => match raw.trim().parse::<usize>() {
            Ok(len) => len,
            Err(_) => {
                return Err(ReadRequestError::Invalid(
                    "invalid Content-Length".to_string(),
                ))
            }
        },
        None => 0,
    };
    if content_length > MAX_BODY_SIZE {
        return Err(ReadRequestError::TooLarge);
    }

    if content_length > 0
        && headers
            .get("expect")
            .map(|v| v.to_ascii_lowercase().contains("100-continue"))
            .unwrap_or(false)
    {
        on_continue();
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).map_err(|err| {
            if err.kind() == io::ErrorKind::UnexpectedEof {
                ReadRequestError::Invalid("incomplete request body".to_string())
            } else {
                ReadRequestError::Io(err)
            }
        })?;
    }

    let (path, query) = parse_target(&target);
    Ok(Some(HttpRequest {
        method,
        target,
        path,
        query,
        headers,
        body,
    }))
}

fn parse_target(target: &str) -> (String, Vec<(String, String)>) {
    let mut rest = target;
    if let Some(after_scheme) = rest
        .strip_prefix("http://")
        .or_else(|| rest.strip_prefix("https://"))
    {
        rest = match after_scheme.find('/') {
            Some(idx) => &after_scheme[idx..],
            None => "/",
        };
    }
    let (path, raw_query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let path = if path.is_empty() { "/" } else { path };
    let query = raw_query.map(parse_query).unwrap_or_default();
    (path.to_string(), query)
}

/// Parse an `application/x-www-form-urlencoded` query string.
pub fn parse_query(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::with_capacity(raw.bytes().filter(|&b| b == b'&').count() + 1);
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = match pair.split_once('=') {
            Some((key, value)) => (key, value),
            None => (pair, ""),
        };
        out.push((percent_decode(key, true), percent_decode(value, true)));
    }
    out
}

/// Percent-decode a URL component (with `+` as space for query values).
pub fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    if !bytes
        .iter()
        .any(|&b| b == b'%' || (plus_as_space && b == b'+'))
    {
        return input.to_string();
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hi = hex_value(bytes[i + 1]);
                let lo = hex_value(bytes[i + 2]);
                if let (Some(hi), Some(lo)) = (hi, lo) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
                out.push(b'%');
                i += 1;
            }
            b'+' if plus_as_space => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// HTTP response produced by route handlers.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// JSON response (`Content-Type: application/json`).
    pub fn json(status: u16, value: &Value) -> Self {
        let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body,
        }
    }

    /// JSON response built from an already-serialised string.
    pub fn json_text(status: u16, body: String) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.into_bytes(),
        }
    }

    /// Response with an explicit content type.
    pub fn text(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".into(), content_type.into())],
            body: body.into(),
        }
    }

    /// Empty-body response.
    pub fn empty(status: u16) -> Self {
        Self::new(status)
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_string(), value.into()));
        self
    }

    pub fn set_header(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        if let Some((_, existing)) = self
            .headers
            .iter_mut()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            *existing = value;
        } else {
            self.headers.push((name.to_string(), value));
        }
    }

    pub fn has_header(&self, name: &str) -> bool {
        self.headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case(name))
    }
}

/// Status reason phrases used by the daemon.
pub fn reason_phrase(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

/// Serialise and write a complete response on `stream` (closes nothing; the
/// caller drops the socket). CORS headers and `Connection: close` are always
/// present unless already supplied.
pub fn write_response(stream: &mut TcpStream, resp: &HttpResponse) -> io::Result<()> {
    let mut head = String::with_capacity(160 + resp.headers.len() * 48);
    let _ = write!(
        head,
        "HTTP/1.1 {} {}\r\n",
        resp.status,
        reason_phrase(resp.status)
    );
    for (name, value) in &resp.headers {
        let _ = write!(head, "{name}: {value}\r\n");
    }
    let has_header = |name: &str| {
        resp.headers
            .iter()
            .any(|(key, _)| key.eq_ignore_ascii_case(name))
    };
    for (name, value) in CORS_HEADERS {
        if !has_header(name) {
            let _ = write!(head, "{name}: {value}\r\n");
        }
    }
    if !has_header("connection") {
        head.push_str("Connection: close\r\n");
    }
    let no_body_status = resp.status == 204 || resp.status == 304;
    if !no_body_status && !has_header("content-length") {
        let _ = write!(head, "Content-Length: {}\r\n", resp.body.len());
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if !no_body_status && !resp.body.is_empty() {
        stream.write_all(&resp.body)?;
    }
    stream.flush()
}

/// Response for an HTTP `OPTIONS` preflight (matches TS preflight headers:
/// PATCH/PUT deliberately absent from allow-methods, exactly like TS).
pub fn preflight_response() -> HttpResponse {
    HttpResponse::empty(204)
        .header("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS")
        .header("Access-Control-Allow-Headers", "Content-Type")
}

/// Chunked `text/event-stream` writer for long-lived SSE responses.
pub struct SseStream {
    stream: TcpStream,
    frame_buf: Vec<u8>,
    json_buf: Vec<u8>,
}

fn push_chunk_len(out: &mut Vec<u8>, mut len: usize) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut digits = [0u8; 16];
    let mut count = 0;
    if len == 0 {
        digits[0] = b'0';
        count = 1;
    } else {
        while len > 0 {
            digits[count] = HEX[len & 0xf];
            len >>= 4;
            count += 1;
        }
    }
    for i in (0..count).rev() {
        out.push(digits[i]);
    }
    out.extend_from_slice(b"\r\n");
}

impl SseStream {
    /// Write `200 OK` SSE headers and switch the socket into 1 ms read
    /// timeouts so [`SseStream::peer_closed`] can poll for disconnect.
    pub fn start(mut stream: TcpStream, extra_headers: &[(&str, &str)]) -> io::Result<Self> {
        let mut head = String::with_capacity(192 + extra_headers.len() * 32);
        head.push_str(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: text/event-stream\r\n\
             Cache-Control: no-cache\r\n\
             Connection: keep-alive\r\n\
             Transfer-Encoding: chunked\r\n",
        );
        for (name, value) in CORS_HEADERS {
            let _ = write!(head, "{name}: {value}\r\n");
        }
        for (name, value) in extra_headers {
            let _ = write!(head, "{name}: {value}\r\n");
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.flush()?;
        stream.set_read_timeout(Some(Duration::from_millis(1)))?;
        Ok(Self {
            stream,
            frame_buf: Vec::with_capacity(512),
            json_buf: Vec::with_capacity(512),
        })
    }

    fn write_frame(&mut self) -> io::Result<()> {
        self.stream.write_all(&self.frame_buf)?;
        self.stream.flush()
    }

    /// Write one HTTP chunk and flush.
    pub fn send_chunk(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.frame_buf.clear();
        push_chunk_len(&mut self.frame_buf, bytes.len());
        self.frame_buf.extend_from_slice(bytes);
        self.frame_buf.extend_from_slice(b"\r\n");
        self.write_frame()
    }

    /// Send one `data: <JSON>\n\n` SSE frame.
    pub fn send_event(&mut self, event: &Value) -> io::Result<()> {
        self.json_buf.clear();
        if serde_json::to_writer(&mut self.json_buf, event).is_err() {
            self.json_buf.clear();
            self.json_buf.extend_from_slice(b"{}");
        }
        let payload_len = 6 + self.json_buf.len() + 2;
        self.frame_buf.clear();
        push_chunk_len(&mut self.frame_buf, payload_len);
        self.frame_buf.extend_from_slice(b"data: ");
        self.frame_buf.extend_from_slice(&self.json_buf);
        self.frame_buf.extend_from_slice(b"\n\n\r\n");
        self.write_frame()
    }

    /// Send an SSE comment line (`: ping\n\n`).
    pub fn send_comment(&mut self, comment: &str) -> io::Result<()> {
        self.json_buf.clear();
        self.json_buf.extend_from_slice(b": ");
        for c in comment.chars() {
            if c == '\r' || c == '\n' {
                self.json_buf.push(b' ');
            } else {
                let mut buf = [0u8; 4];
                self.json_buf
                    .extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        self.json_buf.extend_from_slice(b"\n\n");
        let payload_len = self.json_buf.len();
        self.frame_buf.clear();
        push_chunk_len(&mut self.frame_buf, payload_len);
        self.frame_buf.extend_from_slice(&self.json_buf);
        self.frame_buf.extend_from_slice(b"\r\n");
        self.write_frame()
    }

    /// Terminate the chunked body cleanly.
    pub fn finish(mut self) {
        let _ = self.stream.write_all(b"0\r\n\r\n");
        let _ = self.stream.flush();
    }

    /// Non-destructive poll: true when the peer has closed its side.
    pub fn peer_closed(&mut self) -> bool {
        let mut buf = [0u8; 1];
        match self.stream.peek(&mut buf) {
            Ok(0) => true,
            Ok(_) => false,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                false
            }
            Err(_) => true,
        }
    }
}

/// Render JSON-RPC messages as SSE `event: message` frames for a
/// `Content-Length`-framed `text/event-stream` POST response.
pub fn sse_message_body(messages: &[Value]) -> String {
    let mut out = String::new();
    for message in messages {
        let rendered = serde_json::to_string(message).unwrap_or_else(|_| "{}".to_string());
        out.push_str("event: message\ndata: ");
        out.push_str(&rendered);
        out.push_str("\n\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read};
    use std::net::{SocketAddr, TcpListener};
    use std::thread;

    fn read_one(raw: &[u8]) -> Result<Option<HttpRequest>, ReadRequestError> {
        let mut reader = BufReader::new(raw);
        read_request(&mut reader)
    }

    #[test]
    fn parses_query_and_url_decoding() {
        let req = read_one(
            b"GET /mcp?project=%2Ftmp%2Fmy+app&preset=full&x=1 HTTP/1.1\r\n\
              Host: localhost\r\nAccept: application/json, text/event-stream\r\n\r\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/mcp");
        assert_eq!(req.query_param("project"), Some("/tmp/my app"));
        assert_eq!(req.query_param("preset"), Some("full"));
        assert_eq!(req.query_param("missing"), None);
        assert_eq!(req.accept(), "application/json, text/event-stream");
        assert!(req.accepts_event_stream());
        assert_eq!(req.header("HOST"), Some("localhost"));
        assert_eq!(percent_decode("%zz%41+", true), "%zzA ");
        assert_eq!(percent_decode("a+b", false), "a+b");
        assert_eq!(
            parse_query("a=1&a=2&flag&empty="),
            vec![
                ("a".into(), "1".into()),
                ("a".into(), "2".into()),
                ("flag".into(), "".into()),
                ("empty".into(), "".into())
            ]
        );
    }

    #[test]
    fn header_and_accept_checks_are_case_insensitive() {
        let req = read_one(
            b"GET /mcp HTTP/1.1\r\nAccept: TEXT/EVENT-STREAM\r\nMCp-Session-Id: abc\r\n\r\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(req.header("MCP-SESSION-ID"), Some("abc"));
        assert_eq!(req.header("mcp-session-id"), Some("abc"));
        assert!(req.accepts_event_stream());
    }

    #[test]
    fn parses_post_body_headers_and_absolute_form() {
        let req = read_one(
            b"POST http://127.0.0.1:3741/mcp?project=%2Fp HTTP/1.1\r\n\
              Content-Type: application/json\r\nContent-Length: 11\r\n\
              X-Trace-Project: /other\r\n\r\n{\"id\":1234}",
        )
        .unwrap()
        .unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.path, "/mcp");
        assert_eq!(req.query_param("project"), Some("/p"));
        assert_eq!(req.header("x-trace-project"), Some("/other"));
        assert_eq!(req.body, b"{\"id\":1234}");
        assert!(!req.accepts_event_stream());
    }

    #[test]
    fn rejects_malformed_and_oversize_requests() {
        assert!(matches!(
            read_one(b"GARBAGE\r\n\r\n"),
            Err(ReadRequestError::Invalid(_))
        ));
        assert!(matches!(
            read_one(b"GET / HTTP/9.9\r\n\r\n"),
            Err(ReadRequestError::Invalid(_))
        ));
        assert!(matches!(
            read_one(b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"),
            Err(ReadRequestError::Invalid(_))
        ));
        let oversized = format!(
            "POST /mcp HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY_SIZE + 1
        );
        assert!(matches!(
            read_one(oversized.as_bytes()),
            Err(ReadRequestError::TooLarge)
        ));
        let truncated = b"POST /mcp HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc" as &[u8];
        assert!(matches!(
            read_one(truncated),
            Err(ReadRequestError::Invalid(_))
        ));
        assert!(read_one(b"").unwrap().is_none());
    }

    #[test]
    fn expect_continue_invokes_callback() {
        let raw = b"POST /mcp HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n{}";
        let mut reader = BufReader::new(raw.as_slice());
        let mut called = false;
        let req = read_request_with_continue(&mut reader, &mut || called = true)
            .unwrap()
            .unwrap();
        assert!(called);
        assert_eq!(req.body, b"{}");
    }

    fn loopback_pair() -> (TcpListener, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        (listener, client)
    }

    fn read_raw_response(stream: &mut TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).unwrap();
        String::from_utf8_lossy(&raw).into_owned()
    }

    #[test]
    fn writes_json_response_with_cors_and_length() {
        let (listener, mut client) = loopback_pair();
        let handle = thread::spawn(move || {
            let (mut server, _) = listener.accept().unwrap();
            let resp = HttpResponse::json(200, &serde_json::json!({"ok": true}));
            write_response(&mut server, &resp).unwrap();
        });
        let raw = read_raw_response(&mut client);
        handle.join().unwrap();
        assert!(raw.starts_with("HTTP/1.1 200 OK\r\n"), "{raw}");
        assert!(raw.contains("Content-Type: application/json\r\n"));
        assert!(raw.contains("Access-Control-Allow-Origin: *\r\n"));
        assert!(raw.contains("Connection: close\r\n"));
        assert!(raw.contains(&format!("Content-Length: {}\r\n", 11)));
        assert!(raw.ends_with("{\"ok\":true}"));
        // Preflight shape.
        let preflight = preflight_response();
        assert_eq!(preflight.status, 204);
        assert!(preflight.has_header("Access-Control-Allow-Methods"));
    }

    #[test]
    fn streams_chunked_sse_frames() {
        let (listener, mut client) = loopback_pair();
        let handle = thread::spawn(move || {
            let (server, _) = listener.accept().unwrap();
            let mut sse = SseStream::start(server, &[("X-Test", "1")]).unwrap();
            sse.send_comment("hello").unwrap();
            sse.send_event(&serde_json::json!({"type": "project_status", "status": "ready"}))
                .unwrap();
            // Give the client a moment so we don't finish before it begins reading.
            thread::sleep(Duration::from_millis(20));
            sse.finish();
        });
        let raw = read_raw_response(&mut client);
        handle.join().unwrap();
        assert!(raw.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(raw.contains("Content-Type: text/event-stream\r\n"));
        assert!(raw.contains("Transfer-Encoding: chunked\r\n"));
        assert!(raw.contains("X-Test: 1\r\n"));
        assert!(raw.contains(": hello\n\n"));
        assert!(raw.contains("data: {"));
        assert!(raw.contains("\"type\":\"project_status\""));
        assert!(raw.contains("\"status\":\"ready\""));
        assert!(raw.contains("\n\n"));
        assert!(raw.ends_with("0\r\n\r\n"));
    }

    #[test]
    fn sse_message_body_frames_jsonrpc() {
        let body = sse_message_body(&[serde_json::json!({"jsonrpc": "2.0", "id": 1})]);
        assert!(body.starts_with("event: message\ndata: "));
        assert!(body.ends_with("\n\n"));
        let data = body
            .trim_end()
            .strip_prefix("event: message\ndata: ")
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_str(data).unwrap();
        assert_eq!(parsed["jsonrpc"], "2.0");
        assert_eq!(parsed["id"], 1);
    }
}
