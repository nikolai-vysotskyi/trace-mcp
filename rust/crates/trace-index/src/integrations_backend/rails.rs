// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Rails integration (framework plugin `rails`, priority 50).
//!
//! Ports `src/indexer/plugins/integration/framework/rails/index.ts`: routes,
//! ActiveRecord associations/validations, controller callbacks, migrations.
//!
//! Detection is deliberately fixed relative to TS (spec finding F1): instead of
//! checking `ctx.configFiles` (which never contains Gemfile/routes.rb in a real
//! `buildProjectContext`), [`detect_rails`] checks the actual files plus the
//! Gemfile's `rails` dependency.

use std::path::Path;

use serde_json::{json, Value};

use super::common::{cached_regex, static_regex};
use super::model::{metadata, IntegrationResult, RawEdge, RawMigration, RawRoute};

/// Fixed Rails detection: Gemfile depends on `rails`, OR the standard Rails
/// markers exist on disk (`Gemfile`, `config/routes.rb`, `config/application.rb`).
pub fn detect_rails(root: &Path) -> bool {
    let gemfile = root.join("Gemfile");
    if let Ok(content) = std::fs::read_to_string(&gemfile) {
        if static_regex(r#"(?m)^\s*gem\s+['"]rails['"]"#)
            .map(|re| re.is_match(&content))
            .unwrap_or(false)
        {
            return true;
        }
        // Fix F1 also treats file existence as a marker (mirrors the TS
        // intended contract where any of the three paths triggers detection).
        return true;
    }
    root.join("config/routes.rb").is_file() || root.join("config/application.rb").is_file()
}

pub fn extract_rails_file(rel_path: &str, source: &str) -> IntegrationResult {
    let mut result = IntegrationResult::default();

    if static_regex(r"config/routes")
        .map(|re| re.is_match(rel_path))
        .unwrap_or(false)
    {
        extract_routes(source, &mut result);
    } else if static_regex(r"< ApplicationRecord\b|< ActiveRecord::Base\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        result.framework_role = Some("model".to_string());
        extract_model_associations(source, &mut result);
        extract_validations(source, &mut result);
    } else if static_regex(r"< ApplicationController\b|< ActionController::Base\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        result.framework_role = Some("controller".to_string());
        extract_callbacks(source, &mut result);
    } else if static_regex(r"< ActiveRecord::Migration\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        result.framework_role = Some("migration".to_string());
        extract_migrations(source, rel_path, &mut result);
    }
    result
}

fn extract_routes(source: &str, result: &mut IntegrationResult) {
    let mut prefix_stack: Vec<String> = Vec::new();
    let ns_re = static_regex(r"namespace\s+:(\w+)").expect("namespace regex");
    let scope_re = static_regex(r#"scope\s+['"]([^'"]+)['"]"#).expect("scope regex");
    let end_re = static_regex(r"^\s*end\s*$").expect("end regex");
    let resources_re = static_regex(r"resources?\s+:(\w+)").expect("resources regex");
    let verb_re =
        static_regex(r#"(?:get|post|put|patch|delete)\s+['"]([^'"]+)['"]"#).expect("verb regex");
    let method_re = static_regex(r"(?i)^(get|post|put|patch|delete)").expect("method regex");
    let to_re = static_regex(r#"to:\s*['"](\w+)#(\w+)['"]"#).expect("to regex");
    let root_re = static_regex(r#"root\s+(?:to:\s*)?['"](\w+)#(\w+)['"]"#).expect("root regex");

    for (i, raw_line) in source.split('\n').enumerate() {
        let line = raw_line.trim();
        let line_no = (i + 1) as i64;

        if let Some(cap) = ns_re.captures(line) {
            if let Some(name) = cap.get(1) {
                prefix_stack.push(name.as_str().to_string());
                continue;
            }
        }
        if let Some(cap) = scope_re.captures(line) {
            if let Some(scope) = cap.get(1) {
                prefix_stack.push(
                    scope
                        .as_str()
                        .strip_prefix('/')
                        .unwrap_or(scope.as_str())
                        .to_string(),
                );
                continue;
            }
        }
        if end_re.is_match(raw_line) && !prefix_stack.is_empty() {
            prefix_stack.pop();
            continue;
        }
        let prefix = if prefix_stack.is_empty() {
            String::new()
        } else {
            format!("/{}", prefix_stack.join("/"))
        };

        if let Some(cap) = resources_re.captures(line) {
            let matched = cap.get(0).map(|m| m.as_str()).unwrap_or("");
            let name = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let is_plural = matched.starts_with("resources");
            let base = format!("{prefix}/{name}");
            if is_plural {
                for (method, uri) in [
                    ("GET", base.clone()),
                    ("GET", format!("{base}/:id")),
                    ("POST", base.clone()),
                    ("PUT", format!("{base}/:id")),
                    ("PATCH", format!("{base}/:id")),
                    ("DELETE", format!("{base}/:id")),
                ] {
                    result.routes.push(RawRoute {
                        method: method.to_string(),
                        uri,
                        line: Some(line_no),
                        ..Default::default()
                    });
                }
            } else {
                for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
                    result.routes.push(RawRoute {
                        method: method.to_string(),
                        uri: base.clone(),
                        line: Some(line_no),
                        ..Default::default()
                    });
                }
            }
            continue;
        }

        if let Some(cap) = verb_re.captures(line) {
            let path = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let method = method_re
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_uppercase())
                .unwrap_or_else(|| "GET".to_string());
            let name = to_re
                .captures(line)
                .and_then(|c| Some(format!("{}#{}", c.get(1)?.as_str(), c.get(2)?.as_str())));
            result.routes.push(RawRoute {
                method,
                uri: format!("{prefix}{path}"),
                name,
                line: Some(line_no),
                ..Default::default()
            });
            continue;
        }

        if let Some(cap) = root_re.captures(line) {
            result.routes.push(RawRoute {
                method: "GET".to_string(),
                uri: "/".to_string(),
                name: Some(format!(
                    "{}#{}",
                    cap.get(1).map(|m| m.as_str()).unwrap_or(""),
                    cap.get(2).map(|m| m.as_str()).unwrap_or("")
                )),
                line: Some(line_no),
                ..Default::default()
            });
        }
    }
}

fn extract_model_associations(source: &str, result: &mut IntegrationResult) {
    let assoc_types = [
        ("has_many", "rails_has_many"),
        ("belongs_to", "rails_belongs_to"),
        ("has_one", "rails_has_one"),
        ("has_and_belongs_to_many", "rails_habtm"),
    ];
    for (pattern, edge_type) in assoc_types {
        let re = cached_regex(&format!(r"{pattern}\s+:(\w+)")).expect("assoc regex");
        for cap in re.captures_iter(source) {
            let target = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            result.edges.push(RawEdge::metadata_only(
                edge_type,
                Some(json!({"target": target})),
            ));
        }
    }
}

fn extract_validations(source: &str, result: &mut IntegrationResult) {
    let re = static_regex(r"(?m)validates?\s+:(\w+)(?:\s*,\s*(.+?))?$").expect("validates regex");
    for cap in re.captures_iter(source) {
        let field = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let rules = cap
            .get(2)
            .map(|m| Value::String(m.as_str().trim().to_string()));
        result.edges.push(RawEdge::metadata_only(
            "rails_validates",
            Some(metadata(vec![
                ("field", Value::String(field.to_string())),
                ("rules", rules.unwrap_or(Value::Null)),
            ])),
        ));
    }
}

fn extract_callbacks(source: &str, result: &mut IntegrationResult) {
    for callback in [
        "before_action",
        "after_action",
        "around_action",
        "skip_before_action",
    ] {
        let re = cached_regex(&format!(r"{callback}\s+:(\w+)")).expect("callback regex");
        for cap in re.captures_iter(source) {
            let method = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            result.edges.push(RawEdge::metadata_only(
                "rails_before_action",
                Some(json!({"callback": callback, "method": method})),
            ));
        }
    }
}

fn extract_migrations(source: &str, file_path: &str, result: &mut IntegrationResult) {
    let timestamp = static_regex(r"(\d{14})_")
        .ok()
        .and_then(|re| re.captures(file_path))
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));

    let create_re = static_regex(r#"create_table\s+:(\w+)|create_table\s+['"](\w+)['"]"#)
        .expect("create_table regex");
    let col_re = static_regex(r"t\.(\w+)\s+:(\w+)").expect("columns regex");
    for cap in create_re.captures_iter(source) {
        let table_name = cap
            .get(1)
            .or_else(|| cap.get(2))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let after_table = &source[cap.get(0).map(|m| m.start()).unwrap_or(0)..];
        let mut columns = Vec::new();
        for cm in col_re.captures_iter(after_table) {
            let kind = cm.get(1).map(|m| m.as_str()).unwrap_or("");
            if kind == "end" {
                break;
            }
            columns.push(json!({
                "name": cm.get(2).map(|m| m.as_str()).unwrap_or(""),
                "type": kind,
            }));
        }
        result.migrations.push(RawMigration {
            table_name,
            operation: "create".to_string(),
            columns: Some(Value::Array(columns)),
            indices: None,
            timestamp: timestamp.clone(),
        });
    }

    let add_re =
        static_regex(r"add_column\s+:(\w+)\s*,\s*:(\w+)\s*,\s*:(\w+)").expect("add_column regex");
    for cap in add_re.captures_iter(source) {
        result.migrations.push(RawMigration {
            table_name: cap
                .get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
            operation: "alter".to_string(),
            columns: Some(Value::Array(vec![json!({
                "name": cap.get(2).map(|m| m.as_str()).unwrap_or(""),
                "type": cap.get(3).map(|m| m.as_str()).unwrap_or(""),
            })])),
            indices: None,
            timestamp: timestamp.clone(),
        });
    }

    let drop_re = static_regex(r#"drop_table\s+[:"'](\w+)"#).expect("drop_table regex");
    for cap in drop_re.captures_iter(source) {
        result.migrations.push(RawMigration {
            table_name: cap
                .get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
            operation: "drop".to_string(),
            columns: None,
            indices: None,
            timestamp: timestamp.clone(),
        });
    }
}
