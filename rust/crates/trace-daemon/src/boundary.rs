// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Request boundary for the daemon's HTTP listener.
//!
//! Loopback is not an authentication boundary: any web page the user visits
//! can make the browser send requests to `http://127.0.0.1:3741`, and DNS
//! rebinding lets an attacker page address the daemon by its own hostname
//! while the Host header looks like the attacker's domain. Mirrors
//! `src/daemon/http-boundary.ts`:
//!
//! 1. Host must name loopback (`127.0.0.1` / `localhost` / `[::1]`) unless the
//!    daemon was started with the explicit remote override.
//! 2. A browser Origin is rejected unless it is the desktop app's own origin.
//!    Requests with no Origin (CLI, stdio proxy, curl, MCP HTTP clients) are
//!    allowed when Host is loopback.
//! 3. Browser cross-site/same-site metadata is refused unless the Origin is the
//!    app origin; this catches browser requests that omit Origin.
//! 4. State-changing REST routes under `/api/` require the per-install token.
//!    The token is delivered to the Electron renderer via preload and to Node
//!    callers via `<data-dir>/daemon-token` (mode 0600).

use crate::http::{HttpRequest, HttpResponse};

/// Origin of the Electron renderer, served from a registered custom scheme.
pub const APP_RENDERER_ORIGIN: &str = "trace-app://app";
/// Request header carrying the per-install bearer token.
pub const DAEMON_TOKEN_HEADER: &str = "x-trace-token";
const DAEMON_TOKEN_MAX_LENGTH: usize = 512;

const ALLOWED_PREFLIGHT_METHODS: [&str; 6] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];
const ALLOWED_PREFLIGHT_HEADERS: [&str; 9] = [
    "accept",
    "authorization",
    "cache-control",
    "content-type",
    "if-none-match",
    "mcp-protocol-version",
    "mcp-session-id",
    "x-trace-project",
    "x-trace-token",
];

fn is_valid_port(port: &str) -> bool {
    !port.is_empty() && port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit())
}

fn is_loopback_hostname(hostname: &str) -> bool {
    let h = hostname.to_ascii_lowercase();
    if h == "127.0.0.1" || h == "localhost" || h == "::1" || h == "::ffff:127.0.0.1" {
        return true;
    }
    let Some(rest) = h.strip_prefix("127.") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.parse::<u8>().is_ok())
}

/// Parse and validate a Host header value. Accepts `host`, `host:port`,
/// `[::1]`, `[::1]:port`, `127.0.0.1:port`, `localhost:port`. Rejects
/// userinfo, suffix tricks, whitespace, and anything outside loopback.
pub fn is_loopback_host_header(value: &str) -> bool {
    let raw = value.trim();
    if raw.is_empty()
        || raw.chars().any(char::is_whitespace)
        || raw.contains('@')
        || raw.contains('/')
    {
        return false;
    }
    let hostname: &str;
    if let Some(rest) = raw.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return false;
        };
        hostname = &rest[..end];
        let after = &rest[end + 1..];
        if !after.is_empty() {
            let Some(port) = after.strip_prefix(':') else {
                return false;
            };
            if !is_valid_port(port) {
                return false;
            }
        }
    } else {
        let colon_count = raw.bytes().filter(|&b| b == b':').count();
        match colon_count {
            0 => hostname = raw,
            1 => {
                let (host, port) = raw.split_once(':').unwrap_or((raw, ""));
                if !is_valid_port(port) {
                    return false;
                }
                hostname = host;
            }
            _ => return false,
        }
    }
    is_loopback_hostname(hostname)
}

/// True when `origin` is exactly the desktop app's renderer origin. Never
/// accepts `null` or a missing header.
pub fn is_allowed_origin(origin: Option<&str>) -> bool {
    origin == Some(APP_RENDERER_ORIGIN)
}

/// Extract the token from `X-Trace-Token` or `Authorization: Bearer <token>`.
pub fn extract_request_token(request: &HttpRequest) -> Option<String> {
    if let Some(direct) = request.header(DAEMON_TOKEN_HEADER) {
        let trimmed = direct.trim();
        if !trimmed.is_empty() {
            return (trimmed.len() <= DAEMON_TOKEN_MAX_LENGTH).then(|| trimmed.to_string());
        }
    }
    let auth = request.header("authorization")?.trim();
    let prefix_len = "bearer ".len();
    if auth.len() <= prefix_len || !auth[..prefix_len].eq_ignore_ascii_case("bearer ") {
        return None;
    }
    let token = auth[prefix_len..].trim();
    if token.is_empty() || token.len() > DAEMON_TOKEN_MAX_LENGTH {
        None
    } else {
        Some(token.to_string())
    }
}

fn tokens_equal(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_state_changing_method(method: &str) -> bool {
    !matches!(
        method.to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS"
    )
}

/// Boundary decision for one request.
pub struct Allow {
    /// True only when the request carried the desktop app's renderer Origin.
    pub app_origin: bool,
}

/// Evaluate the listener-level boundary before any route runs.
/// `Err((status, message))` is a complete refusal.
pub fn evaluate(
    request: &HttpRequest,
    allow_remote: bool,
    token: &str,
) -> Result<Allow, (u16, &'static str)> {
    if !allow_remote {
        let host_ok = request
            .header("host")
            .map(is_loopback_host_header)
            .unwrap_or(false);
        if !host_ok {
            return Err((403, "Invalid Host header"));
        }
    }

    let origin = request.header("origin");
    let app_origin = is_allowed_origin(origin);
    if origin.is_some() && !app_origin {
        return Err((403, "Origin not allowed"));
    }

    if let Some(site) = request.header("sec-fetch-site") {
        let site = site.trim().to_ascii_lowercase();
        if (site == "cross-site" || site == "same-site") && !app_origin {
            return Err((403, "Cross-site request rejected"));
        }
    }

    let is_api = request.path == "/api" || request.path.starts_with("/api/");
    if is_api && is_state_changing_method(&request.method) {
        let supplied = extract_request_token(request);
        let authorized = match supplied {
            Some(supplied) => !token.is_empty() && tokens_equal(&supplied, token),
            None => false,
        };
        if !authorized {
            return Err((403, "Missing or invalid daemon token"));
        }
    }

    Ok(Allow { app_origin })
}

/// Validate an OPTIONS preflight. Only the app origin is allowed; it may ask
/// for the methods/headers the desktop UI actually uses, echoed individually
/// rather than as a blanket allow-list.
pub fn preflight_response(request: &HttpRequest, app_origin: bool) -> HttpResponse {
    let origin = request.header("origin");
    if origin.is_none() {
        return HttpResponse::empty(204);
    }
    let forbid = || HttpResponse::json(403, &serde_json::json!({"error": "Preflight not allowed"}));
    if !app_origin || !is_allowed_origin(origin) {
        return forbid();
    }

    let requested_method = request
        .header("access-control-request-method")
        .map(|m| m.trim().to_ascii_uppercase())
        .filter(|m| !m.is_empty());
    if let Some(method) = requested_method.as_deref() {
        if !ALLOWED_PREFLIGHT_METHODS.contains(&method) {
            return forbid();
        }
    }

    let requested_headers: Vec<String> = request
        .header("access-control-request-headers")
        .unwrap_or("")
        .split(',')
        .map(|item| item.trim().to_ascii_lowercase())
        .filter(|item| !item.is_empty())
        .collect();
    if requested_headers
        .iter()
        .any(|name| !ALLOWED_PREFLIGHT_HEADERS.contains(&name.as_str()))
    {
        return forbid();
    }

    let allow_headers = if requested_headers.is_empty() {
        "content-type, x-trace-token".to_string()
    } else {
        requested_headers.join(", ")
    };
    let mut response = HttpResponse::empty(204)
        .header("Access-Control-Allow-Origin", APP_RENDERER_ORIGIN)
        .header("Access-Control-Allow-Headers", allow_headers)
        .header("Vary", "Origin");
    if let Some(method) = requested_method {
        response.set_header("Access-Control-Allow-Methods", method);
    }
    if request
        .header("access-control-request-private-network")
        .map(|v| v.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        response.set_header("Access-Control-Allow-Private-Network", "true");
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_host_header_accepts_only_loopback_forms() {
        for ok in [
            "127.0.0.1",
            "127.0.0.1:3741",
            "127.4.5.6:1",
            "localhost",
            "localhost:3741",
            "[::1]",
            "[::1]:3741",
        ] {
            assert!(is_loopback_host_header(ok), "{ok}");
        }
        for bad in [
            "",
            "example.com",
            "evil.example:3741",
            "127.0.0.1.evil.com",
            "127.0.0.1:3741.evil.com",
            "127.0.0.1:",
            "user@127.0.0.1",
            "[::1]x",
            "::1",
            "127.0.0.256",
        ] {
            assert!(!is_loopback_host_header(bad), "{bad}");
        }
    }

    #[test]
    fn origin_allowed_is_exact_app_origin_only() {
        assert!(is_allowed_origin(Some(APP_RENDERER_ORIGIN)));
        assert!(!is_allowed_origin(Some("null")));
        assert!(!is_allowed_origin(Some("http://localhost:3741")));
        assert!(!is_allowed_origin(Some("https://evil.example")));
        assert!(!is_allowed_origin(None));
    }

    fn req(method: &str, path: &str, headers: &[(&str, &str)]) -> HttpRequest {
        let mut map = std::collections::HashMap::new();
        for (key, value) in headers {
            map.insert(key.to_ascii_lowercase(), (*value).to_string());
        }
        HttpRequest {
            method: method.to_string(),
            target: path.to_string(),
            path: path.to_string(),
            query: Vec::new(),
            headers: map,
            body: Vec::new(),
        }
    }

    const TOKEN: &str = "test-token-0123456789abcdefghijklmnopqrstuvwxyz";

    #[test]
    fn evaluate_rejects_foreign_host_and_origin() {
        let foreign_host = req("GET", "/api/projects", &[("host", "evil.example:3741")]);
        assert_eq!(
            evaluate(&foreign_host, false, TOKEN).err(),
            Some((403, "Invalid Host header"))
        );
        // allow_remote opts out of the loopback Host check.
        assert!(evaluate(&foreign_host, true, TOKEN).is_ok());

        for origin in ["http://evil.example", "null", "http://localhost:3741"] {
            let request = req(
                "GET",
                "/api/projects",
                &[("host", "127.0.0.1:3741"), ("origin", origin)],
            );
            assert_eq!(
                evaluate(&request, false, TOKEN).err(),
                Some((403, "Origin not allowed")),
                "{origin}"
            );
        }

        let app = req(
            "GET",
            "/api/projects",
            &[("host", "127.0.0.1:3741"), ("origin", APP_RENDERER_ORIGIN)],
        );
        let allow = evaluate(&app, false, TOKEN).expect("app origin allowed");
        assert!(allow.app_origin);

        for site in ["cross-site", "same-site"] {
            let request = req(
                "GET",
                "/health",
                &[("host", "127.0.0.1:3741"), ("sec-fetch-site", site)],
            );
            assert_eq!(
                evaluate(&request, false, TOKEN).err(),
                Some((403, "Cross-site request rejected")),
                "{site}"
            );
        }
    }

    #[test]
    fn evaluate_requires_the_token_on_state_changing_api_routes_only() {
        let no_token = req("POST", "/api/projects", &[("host", "127.0.0.1:3741")]);
        assert_eq!(
            evaluate(&no_token, false, TOKEN).err(),
            Some((403, "Missing or invalid daemon token"))
        );

        let wrong = req(
            "POST",
            "/api/projects",
            &[("host", "127.0.0.1:3741"), ("x-trace-token", "nope")],
        );
        assert!(evaluate(&wrong, false, TOKEN).is_err());

        let direct = req(
            "POST",
            "/api/projects",
            &[("host", "127.0.0.1:3741"), ("x-trace-token", TOKEN)],
        );
        assert!(evaluate(&direct, false, TOKEN).is_ok());

        let bearer = req(
            "DELETE",
            "/api/projects",
            &[
                ("host", "127.0.0.1:3741"),
                ("authorization", &format!("Bearer {TOKEN}")),
            ],
        );
        assert!(evaluate(&bearer, false, TOKEN).is_ok());

        let read = req("GET", "/api/projects", &[("host", "127.0.0.1:3741")]);
        assert!(evaluate(&read, false, TOKEN).is_ok());

        // /mcp is guarded by Host/Origin checks, not the token.
        let mcp = req("POST", "/mcp", &[("host", "127.0.0.1:3741")]);
        assert!(evaluate(&mcp, false, TOKEN).is_ok());

        // No configured token fails closed.
        assert!(evaluate(&direct, false, "").is_err());
    }

    #[test]
    fn preflight_answers_only_the_app_origin_with_echoed_headers() {
        let bare = req("OPTIONS", "/api/settings", &[("host", "127.0.0.1:3741")]);
        let resp = preflight_response(&bare, false);
        assert_eq!(resp.status, 204);
        assert!(resp.get_header("access-control-allow-origin").is_none());
        assert!(resp.get_header("access-control-allow-methods").is_none());

        let foreign = req(
            "OPTIONS",
            "/api/settings",
            &[
                ("host", "127.0.0.1:3741"),
                ("origin", "http://evil.example"),
                ("access-control-request-method", "PUT"),
            ],
        );
        assert_eq!(preflight_response(&foreign, false).status, 403);

        let app = req(
            "OPTIONS",
            "/api/settings",
            &[
                ("host", "127.0.0.1:3741"),
                ("origin", APP_RENDERER_ORIGIN),
                ("access-control-request-method", "PUT"),
                (
                    "access-control-request-headers",
                    "content-type, x-trace-token",
                ),
                ("access-control-request-private-network", "true"),
            ],
        );
        let resp = preflight_response(&app, true);
        assert_eq!(resp.status, 204);
        assert_eq!(
            resp.get_header("access-control-allow-origin"),
            Some(APP_RENDERER_ORIGIN)
        );
        assert_eq!(resp.get_header("access-control-allow-methods"), Some("PUT"));
        assert_eq!(
            resp.get_header("access-control-allow-headers"),
            Some("content-type, x-trace-token")
        );
        assert_eq!(
            resp.get_header("access-control-allow-private-network"),
            Some("true")
        );
        assert_eq!(resp.get_header("vary"), Some("Origin"));

        let bad_method = req(
            "OPTIONS",
            "/api/settings",
            &[
                ("host", "127.0.0.1:3741"),
                ("origin", APP_RENDERER_ORIGIN),
                ("access-control-request-method", "TRACE"),
            ],
        );
        assert_eq!(preflight_response(&bad_method, true).status, 403);

        let bad_header = req(
            "OPTIONS",
            "/api/settings",
            &[
                ("host", "127.0.0.1:3741"),
                ("origin", APP_RENDERER_ORIGIN),
                ("access-control-request-headers", "x-evil"),
            ],
        );
        assert_eq!(preflight_response(&bad_header, true).status, 403);
    }

    #[test]
    fn extract_request_token_reads_direct_header_or_bearer() {
        let direct = req("POST", "/api/projects", &[("x-trace-token", TOKEN)]);
        assert_eq!(extract_request_token(&direct).as_deref(), Some(TOKEN));
        let bearer = req(
            "POST",
            "/api/projects",
            &[("authorization", &format!("Bearer {TOKEN}"))],
        );
        assert_eq!(extract_request_token(&bearer).as_deref(), Some(TOKEN));
        let basic = req("POST", "/api/projects", &[("authorization", "Basic abc")]);
        assert!(extract_request_token(&basic).is_none());
        let empty = req("POST", "/api/projects", &[]);
        assert!(extract_request_token(&empty).is_none());
    }
}
