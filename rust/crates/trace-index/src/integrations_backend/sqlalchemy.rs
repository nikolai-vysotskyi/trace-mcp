// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQLAlchemy integration (ORM plugin `sqlalchemy`, priority 10).
//!
//! Ports `src/indexer/plugins/integration/orm/sqlalchemy/index.ts`:
//! declarative models, fields, relationship() associations, ForeignKey edges
//! and Alembic migration operations.
//!
//! Documented decision (spec finding F11): annotated class attributes
//! (`user_id: Mapped[int] = mapped_column(ForeignKey('users.id'))`) are parsed
//! in addition to plain assignments, fixing the TS extraction gap. `sqla_*`
//! edges remain metadata-only in extraction and are dropped by parity
//! persistence; models/associations/migrations persist.

use serde_json::{json, Value};

use super::common::static_regex;
use super::common::{
    find_matching_delimiter, first_positional_arg, first_string_positional_arg, keyword_value,
    line_of_index, unquote_python,
};
use super::model::{IntegrationResult, RawEdge, RawMigration, RawOrmAssociation, RawOrmModel};

const MODEL_BASES: &[&str] = &[
    "Base",
    "DeclarativeBase",
    "DeclarativeBaseNoMeta",
    "MappedAsDataclass",
    "db.Model",
];

pub fn extract_sqlalchemy_file(rel_path: &str, source: &str) -> IntegrationResult {
    let mut result = IntegrationResult::default();

    let is_alembic =
        rel_path.contains("alembic/versions/") || rel_path.contains("migrations/versions/");
    if is_alembic {
        if source.contains("op.create_table")
            || source.contains("op.add_column")
            || source.contains("op.drop_table")
        {
            extract_alembic_migrations(source, rel_path, &mut result);
            result.framework_role = Some("alembic_migration".to_string());
        }
        return result;
    }

    if !source.contains("Column")
        && !source.contains("mapped_column")
        && !source.contains("relationship")
        && !source.contains("ForeignKey")
        && !source.contains("__tablename__")
        && !source.contains("DeclarativeBase")
        && !source.contains("declarative_base")
    {
        return result;
    }

    extract_models(source, rel_path, &mut result);
    result
}

fn extract_alembic_migrations(source: &str, rel_path: &str, result: &mut IntegrationResult) {
    let base_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let timestamp = static_regex(r"^(\d+)_")
        .ok()
        .and_then(|re| re.captures(base_name))
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    let re =
        static_regex(r"\bop\.(create_table|add_column|alter_column|drop_column|drop_table)\s*\(")
            .expect("alembic regex");
    for cap in re.captures_iter(source) {
        let method = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let open_idx = cap.get(0).map(|m| m.end()).unwrap_or(0).saturating_sub(1);
        let Some(close_idx) = find_matching_delimiter(source, open_idx, '(', ')') else {
            continue;
        };
        let args = &source[open_idx + 1..close_idx];
        let Some(table_name) = first_string_positional_arg(args) else {
            continue;
        };
        let operation = match method {
            "create_table" => "create",
            "add_column" | "alter_column" | "drop_column" => "alter",
            "drop_table" => "drop",
            _ => continue,
        };
        result.migrations.push(RawMigration {
            table_name: table_name.clone(),
            operation: operation.to_string(),
            columns: None,
            indices: None,
            timestamp: timestamp.clone(),
        });
        result.edges.push(RawEdge::metadata_only(
            "sqla_migrates",
            Some(json!({
                "operation": operation,
                "tableName": table_name,
                "method": method,
                "filePath": rel_path,
                "line": line_of_index(source, cap.get(0).map(|m| m.start()).unwrap_or(0)),
            })),
        ));
    }
}

#[derive(Debug, Clone)]
struct ClassLine {
    indent: usize,
    text: String,
    abs_line: i64,
}

fn class_body_lines(source: &str, start_index: usize) -> Vec<ClassLine> {
    let Some(sub) = source.get(start_index..) else {
        return Vec::new();
    };
    let base_line = line_of_index(source, start_index);
    let mut out = Vec::new();
    let mut base_indent: Option<usize> = None;
    for (i, raw) in sub.split('\n').enumerate() {
        let trimmed_end = raw.trim_end();
        if trimmed_end.is_empty() {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        match base_indent {
            None => {
                if indent == 0 && i > 0 {
                    // Same-line suite or unexpected zero-indent line.
                    if i == 0 {
                        base_indent = Some(0);
                    } else {
                        break;
                    }
                } else {
                    base_indent = Some(indent);
                }
            }
            Some(base) => {
                if indent < base {
                    break;
                }
            }
        }
        let base = base_indent.unwrap_or(0);
        let dedented = if raw.len() >= base {
            raw[base..].trim_end().to_string()
        } else {
            trimmed_end.to_string()
        };
        out.push(ClassLine {
            indent: indent.saturating_sub(base),
            text: dedented,
            abs_line: base_line + i as i64,
        });
    }
    out
}

fn split_class_statements(lines: &[ClassLine]) -> Vec<(String, i64)> {
    let mut statements: Vec<(String, i64)> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = &lines[i];
        if line.indent > 0 {
            i += 1;
            continue;
        }
        let mut text = line.text.clone();
        let start_line = line.abs_line;
        let mut balance = paren_balance(&text);
        let mut j = i + 1;
        while balance > 0 && j < lines.len() {
            text.push('\n');
            text.push_str(&lines[j].text);
            balance += paren_balance(&lines[j].text);
            j += 1;
        }
        statements.push((text, start_line));
        i = j;
    }
    statements
}

fn paren_balance(text: &str) -> i32 {
    let mut balance = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for &byte in text.as_bytes() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == q {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'(' | b'[' | b'{' => balance += 1,
            b')' | b']' | b'}' => balance -= 1,
            _ => {}
        }
    }
    balance
}

fn find_assignment_eq(stmt: &str) -> Option<usize> {
    let bytes = stmt.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for (i, &byte) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == q {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'=' if depth == 0 => {
                let prev = if i > 0 { bytes[i - 1] } else { 0 };
                let next = bytes.get(i + 1).copied().unwrap_or(0);
                if next != b'=' && next != b'>' && !matches!(prev, b'!' | b'<' | b'>' | b'=' | b':')
                {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_models(source: &str, rel_path: &str, result: &mut IntegrationResult) {
    let class_re = static_regex(r"(?m)^class\s+(\w+)\s*(?:\(([^)]*)\))?\s*:").expect("class regex");
    let tablename_re = static_regex(r#"^__tablename__\s*=\s*['"]([^'"]+)['"]"#).unwrap();
    let func_re = static_regex(r"^([\w.]+)\s*\(").unwrap();
    let fk_re = static_regex(r"\bForeignKey\s*\(").expect("ForeignKey regex");
    for cap in class_re.captures_iter(source) {
        let class_name = cap
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let Some(bases_raw) = cap.get(2).map(|m| m.as_str()) else {
            continue;
        };
        let bases: Vec<String> = bases_raw
            .split(',')
            .map(|b| b.trim().to_string())
            .filter(|b| !b.is_empty())
            .collect();
        if !bases.iter().any(|b| MODEL_BASES.contains(&b.as_str())) {
            continue;
        }
        let class_line = line_of_index(source, cap.get(0).map(|m| m.start()).unwrap_or(0));
        let body_start = cap.get(0).map(|m| m.end()).unwrap_or(0);
        let lines = class_body_lines(source, body_start);
        if lines.is_empty() {
            continue;
        }
        let statements = split_class_statements(&lines);

        // __tablename__
        let table_name = statements.iter().find_map(|(stmt, _)| {
            tablename_re
                .captures(stmt)
                .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
        });
        let Some(table_name) = table_name else {
            continue;
        };

        let mut fields: Vec<Value> = Vec::new();
        let mut associations: Vec<RawOrmAssociation> = Vec::new();
        let mut edges: Vec<RawEdge> = Vec::new();
        for (stmt, abs_line) in &statements {
            let Some(eq) = find_assignment_eq(stmt) else {
                continue;
            };
            let left = stmt[..eq].trim();
            let right = stmt[eq + 1..].trim();
            let field_name = match left.find(':') {
                Some(colon) => left[..colon].trim(),
                None => left,
            };
            if field_name.is_empty()
                || !field_name.chars().all(|c| c.is_alphanumeric() || c == '_')
                || field_name
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false)
            {
                continue;
            }
            let func = func_re
                .captures(right)
                .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
                .unwrap_or_default();

            if func == "Column" || func == "mapped_column" {
                if !field_name.starts_with('_') {
                    fields.push(json!({
                        "name": field_name,
                        "definition": right,
                        "line": abs_line,
                    }));
                }
                // ForeignKey(...) references inside the column definition.
                if let Some(open) = right.find('(') {
                    if let Some(close) = find_matching_delimiter(right, open, '(', ')') {
                        let _ = close;
                    }
                }
                for fk in fk_re.find_iter(right) {
                    let open = fk.end() - 1;
                    let Some(close) = find_matching_delimiter(right, open, '(', ')') else {
                        continue;
                    };
                    let args = &right[open + 1..close];
                    let Some(target) = first_string_positional_arg(args) else {
                        continue;
                    };
                    let parts: Vec<&str> = target.split('.').collect();
                    if parts.len() != 2 {
                        continue;
                    }
                    edges.push(RawEdge::metadata_only(
                        "sqla_fk",
                        Some(json!({
                            "sourceModel": class_name,
                            "sourceTable": table_name,
                            "targetTable": parts[0],
                            "targetColumn": parts[1],
                            "columnName": field_name,
                            "filePath": rel_path,
                        })),
                    ));
                }
            } else if func == "relationship" {
                let Some(open) = right.find('(') else {
                    continue;
                };
                let Some(close) = find_matching_delimiter(right, open, '(', ')') else {
                    continue;
                };
                let args = &right[open + 1..close];
                let target_model = first_string_positional_arg(args)
                    .or_else(|| first_positional_arg(args))
                    .unwrap_or_else(|| "Unknown".to_string());
                let clean_target = target_model.replace(['\'', '"'], "");
                let back_populates = keyword_value(args, "back_populates").map(|v| {
                    if v.starts_with('"') || v.starts_with('\'') {
                        unquote_python(&v)
                    } else {
                        v
                    }
                });
                let back_ref = keyword_value(args, "backref").map(|v| {
                    if v.starts_with('"') || v.starts_with('\'') {
                        unquote_python(&v)
                    } else {
                        v
                    }
                });
                let uselist_raw = keyword_value(args, "uselist");
                let uselist = match uselist_raw.as_deref() {
                    Some("False") => Some(false),
                    Some("True") => Some(true),
                    _ => None,
                };
                edges.push(RawEdge::metadata_only(
                    "sqla_relationship",
                    Some(json!({
                        "sourceModel": class_name,
                        "targetModel": clean_target,
                        "attributeName": field_name,
                        "backPopulates": back_populates,
                        "backRef": back_ref,
                        "uselist": uselist,
                        "filePath": rel_path,
                    })),
                ));
                associations.push(RawOrmAssociation {
                    source_model_name: class_name.clone(),
                    target_model_name: clean_target,
                    kind: if uselist == Some(false) {
                        "one_to_one".to_string()
                    } else {
                        "one_to_many".to_string()
                    },
                    options: Some(json!({
                        "backPopulates": back_populates,
                        "backRef": back_ref,
                    })),
                    line: Some(*abs_line),
                });
            }
        }

        let model = RawOrmModel {
            name: class_name.clone(),
            orm: "sqlalchemy".to_string(),
            collection_or_table: Some(table_name.clone()),
            fields: Some(Value::Array(fields)),
            options: None,
            metadata: Some(json!({
                "filePath": rel_path,
                "bases": bases.join(", "),
                "line": class_line,
            })),
        };
        result.orm_models.push(model);
        result.orm_associations.extend(associations);
        result.edges.extend(edges);
        result.framework_role = Some("sqlalchemy_model".to_string());
    }
}
