// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Port of `FlaskPlugin.extractNodes` from
//! `src/indexer/plugins/integration/framework/flask/index.ts`.
//!
//! The TS plugin uses tree-sitter-python; without a Python parser in the
//! scaffold this is a text scanner over the same decorator shapes:
//! `@app.route(...)`, `@bp.route(..., methods=[...])`, blueprint registration,
//! `before_request` hooks and `errorhandler` decorators. Routes become
//! `routes` rows (`framework_role = "flask_routes"`); the metadata-only
//! `flask_*` edges are dropped at persistence in TS, so none are emitted here.

use super::{line_at, IntegrationOutput, RawRoute};
use crate::regex_base::static_regex;

/// Extract Flask routes and the `flask_routes` role from Python source.
pub fn extract(source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("flask");

    // Same early exit as TS (avoid scanning unrelated Python files).
    if !(source.contains("@app.")
        || source.contains("@bp.")
        || source.contains("Blueprint")
        || source.contains(".route("))
    {
        return out;
    }

    let route_re = static_regex(r"@\s*([A-Za-z_][\w.]*)\s*\.\s*route\s*\(").expect("route regex");
    let methods_re = static_regex(r"methods\s*=\s*\[([^\]]*)\]").expect("methods regex");
    let string_re = static_regex(r#"['"]([^'"]+)['"]"#).expect("string regex");

    let mut positions = Vec::new();
    for m in route_re.captures_iter(source) {
        let whole = m.get(0).unwrap();
        positions.push((whole.start(), whole.end()));
    }
    for (start, args_start) in positions {
        let Some(args) = balanced_parens(source, args_start) else {
            continue;
        };
        let Some((uri, _)) = first_quoted_string(args) else {
            continue;
        };
        let methods: Vec<String> = match methods_re.captures(args) {
            Some(m) => {
                let found: Vec<String> = string_re
                    .captures_iter(&m[1])
                    .map(|c| c[1].to_ascii_uppercase())
                    .collect();
                if found.is_empty() {
                    vec!["GET".to_string()]
                } else {
                    found
                }
            }
            None => vec!["GET".to_string()],
        };
        let (handler, def_pos) = find_decorated_def(source, args_start + args.len() + 1);
        let handler = handler.unwrap_or_else(|| "unknown".to_string());
        let line = line_at(source, def_pos.unwrap_or(start));
        for method in methods {
            out.routes.push(RawRoute {
                method,
                uri: uri.clone(),
                name: None,
                controller_ref: Some(handler.clone()),
                middleware: Vec::new(),
                line: Some(line),
                metadata: None,
            });
        }
    }

    // The remaining constructs only contribute to the role in TS (their edges
    // are metadata-only and dropped at persistence).
    let mount_re = static_regex(r"\w+\.register_blueprint\s*\(").expect("blueprint mount regex");
    let mut has_mounts = false;
    for m in mount_re.find_iter(source) {
        if let Some(args) = balanced_parens(source, m.end()) {
            if first_arg_text(args).is_some() {
                has_mounts = true;
            }
        }
    }
    let hook_re = static_regex(r"@\s*[\w.]+\s*\.\s*(?:before_request|before_app_request)\b")
        .expect("before_request regex");
    let has_hooks = hook_re.is_match(source);
    let error_re =
        static_regex(r"@\s*[\w.]+\s*\.\s*errorhandler\s*\(").expect("errorhandler regex");
    let has_errors = error_re.is_match(source);

    if !out.routes.is_empty() || has_mounts || has_hooks || has_errors {
        out.framework_role = Some("flask_routes".to_string());
    }

    out
}

/// Find the matching `)` argument text for a call whose args start at
/// `args_start` (the byte just after `(`). Returns the slice between parens.
fn balanced_parens(source: &str, args_start: usize) -> Option<&str> {
    let bytes = source.as_bytes();
    let mut depth = 1i32;
    let mut i = args_start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' => quote = Some(b),
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&source[args_start..i]);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn first_quoted_string(input: &str) -> Option<(String, usize)> {
    super::first_quoted_string(input)
}

fn first_arg_text(args: &str) -> Option<String> {
    for segment in args.split(',') {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains('=') {
            return None;
        }
        return Some(trimmed.to_string());
    }
    None
}

/// Starting just after a decorator's closing `)`, skip further decorators and
/// return `(def name, def byte offset)`.
fn find_decorated_def(source: &str, mut pos: usize) -> (Option<String>, Option<usize>) {
    let bytes = source.as_bytes();
    let def_re = static_regex(r"^\s*(?:async\s+)?def\s+(\w+)").expect("def regex");
    while pos < bytes.len() {
        // Skip whitespace/newlines.
        while pos < bytes.len() && (bytes[pos] as char).is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        if bytes[pos] == b'@' {
            // Skip decorator: advance to end of line (balanced parens if any).
            let mut depth = 0i32;
            let mut i = pos + 1;
            let mut quote: Option<u8> = None;
            while i < bytes.len() {
                let b = bytes[i];
                if let Some(q) = quote {
                    if b == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if b == q {
                        quote = None;
                    }
                } else {
                    match b {
                        b'\'' | b'"' => quote = Some(b),
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        b'\n' if depth <= 0 => {
                            i += 1;
                            break;
                        }
                        _ => {}
                    }
                }
                i += 1;
            }
            pos = i;
            continue;
        }
        let rest = &source[pos..];
        if let Some(m) = def_re.captures(rest) {
            let name = m[1].to_string();
            let whole = m.get(0).expect("full def regex match");
            let keyword = whole
                .as_str()
                .find("async")
                .or_else(|| whole.as_str().find("def"))
                .unwrap_or(0);
            let offset = pos + whole.start() + keyword;
            return (Some(name), Some(offset));
        }
        break;
    }
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_routes_with_methods_and_default_get() {
        let src = r#"
from flask import Flask
app = Flask(__name__)

@app.route('/')
def index():
    return 'ok'

@app.route('/users/<int:user_id>', methods=['GET', 'POST'])
def users(user_id):
    return str(user_id)

@app.before_request
def before():
    pass

@app.errorhandler(404)
def not_found(e):
    return 'missing', 404
"#;
        let out = extract(src);
        assert_eq!(out.framework_role.as_deref(), Some("flask_routes"));
        assert_eq!(out.routes.len(), 3);
        let index = out.routes.iter().find(|r| r.uri == "/").unwrap();
        assert_eq!(index.method, "GET");
        assert_eq!(index.controller_ref.as_deref(), Some("index"));
        assert_eq!(index.line, Some(6));
        let users: Vec<&RawRoute> = out
            .routes
            .iter()
            .filter(|r| r.uri == "/users/<int:user_id>")
            .collect();
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].method, "GET");
        assert_eq!(users[1].method, "POST");
        assert_eq!(users[0].controller_ref.as_deref(), Some("users"));
        assert!(out.edges.is_empty());
    }

    #[test]
    fn detects_blueprint_routes_and_mounts() {
        let src = r#"
from flask import Blueprint
bp = Blueprint('api', __name__)

@bp.route('/items', methods=["POST"])
def create_item():
    return ''

app.register_blueprint(bp, url_prefix='/api')
"#;
        let out = extract(src);
        assert_eq!(out.framework_role.as_deref(), Some("flask_routes"));
        assert_eq!(out.routes.len(), 1);
        assert_eq!(out.routes[0].method, "POST");
        assert_eq!(out.routes[0].uri, "/items");
    }

    #[test]
    fn ignores_unrelated_python_files() {
        let out = extract("def add(a, b):\n    return a + b\n");
        assert!(out.framework_role.is_none());
        assert!(out.routes.is_empty());
    }

    #[test]
    fn extracts_async_route_handlers() {
        let src = r#"
@app.route('/async')
async def handler():
    return 'ok'
"#;
        let out = extract(src);
        let route = out
            .routes
            .iter()
            .find(|r| r.uri == "/async")
            .expect("async route");
        assert_eq!(route.controller_ref.as_deref(), Some("handler"));
        assert_eq!(route.line, Some(3));
    }
}
