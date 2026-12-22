// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Port of `src/indexer/plugins/integration/framework/express/index.ts`.
//!
//! Express registers routes via `app.get(...)` / `router.use(...)` etc. Like
//! the TS plugin, this pass emits `routes` rows plus a `framework_role` and
//! deliberately emits no graph edges (`resolveEdges` returns `[]` in TS).

use super::{IntegrationOutput, RawRoute};
use crate::regex_base::static_regex;

/// Extract Express routes/middleware/error-handler/param-handler facts.
pub fn extract(source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("express");

    let route_re = static_regex(
        r#"(?:app|router)\s*\.\s*(get|post|put|delete|patch|head|options)\s*\(\s*['"`]([^'"`]+)['"`]"#,
    )
    .expect("valid express route regex");
    for caps in route_re.captures_iter(source) {
        out.routes.push(RawRoute {
            method: caps[1].to_ascii_uppercase(),
            uri: caps[2].to_string(),
            ..Default::default()
        });
    }

    let path_middleware_re =
        static_regex(r#"(?:app|router)\s*\.\s*use\s*\(\s*['"`]([^'"`]+)['"`]"#)
            .expect("valid express middleware regex");
    let mut has_middleware = path_middleware_re.is_match(source);

    let global_middleware_re = static_regex(
        r#"(?:app|router)\s*\.\s*use\s*\(\s*([A-Za-z][\w.]*(?:\s*\(\s*[^)]*\))?)\s*[,)]"#,
    )
    .expect("valid express global middleware regex");
    for caps in global_middleware_re.captures_iter(source) {
        let name = caps[1].trim();
        // TS skips matches that look like a path string (captured above).
        if name.starts_with(['\'', '"', '`']) {
            continue;
        }
        if !name.is_empty() {
            has_middleware = true;
        }
    }

    let error_func_re = static_regex(
        r#"(?:app|router)\s*\.\s*use\s*\([^;]*?function\s*\(\s*\w+\s*,\s*\w+\s*,\s*\w+\s*,\s*\w+\s*\)"#,
    )
    .expect("valid express error handler regex");
    let error_arrow_re = static_regex(
        r#"(?:app|router)\s*\.\s*use\s*\([^;]*?\(\s*(?:err|error)\s*,\s*\w+\s*,\s*\w+\s*,\s*\w+\s*\)\s*=>"#,
    )
    .expect("valid express arrow error handler regex");
    let has_error_handler = error_func_re.is_match(source) || error_arrow_re.is_match(source);

    let param_re = static_regex(r#"(?:app|router)\s*\.\s*param\s*\(\s*['"`]([^'"`]+)['"`]"#)
        .expect("valid express param regex");
    let has_param_handler = param_re.is_match(source);

    // Role precedence mirrors TS: router > middleware > error_handler > param_handler.
    out.framework_role = if !out.routes.is_empty() {
        Some("express_router".to_string())
    } else if has_middleware {
        Some("express_middleware".to_string())
    } else if has_error_handler {
        Some("express_error_handler".to_string())
    } else if has_param_handler {
        Some("express_param_handler".to_string())
    } else {
        None
    };

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_routes_and_router_role() {
        let src = r#"
import express from 'express';
const app = express();
const router = express.Router();
app.get('/health', (req, res) => res.send('ok'));
router.post("/users/:id", handler);
app.use('/api', apiRouter);
"#;
        let out = extract(src);
        assert_eq!(out.framework_role.as_deref(), Some("express_router"));
        assert_eq!(out.routes.len(), 2);
        assert_eq!(out.routes[0].method, "GET");
        assert_eq!(out.routes[0].uri, "/health");
        assert_eq!(out.routes[1].method, "POST");
        assert_eq!(out.routes[1].uri, "/users/:id");
        assert!(out.edges.is_empty());
    }

    #[test]
    fn middleware_role_takes_precedence_over_error_and_param() {
        let src = "app.use(logger);\napp.param('id', fn);\n";
        let out = extract(src);
        assert!(out.routes.is_empty());
        assert_eq!(out.framework_role.as_deref(), Some("express_middleware"));
    }

    #[test]
    fn detects_error_and_param_handler_roles() {
        let err = extract("app.use(function (err, req, res, next) { res.status(500); });");
        assert_eq!(err.framework_role.as_deref(), Some("express_error_handler"));
        let param = extract("app.param('id', loadUser);");
        assert_eq!(
            param.framework_role.as_deref(),
            Some("express_param_handler")
        );
    }
}
