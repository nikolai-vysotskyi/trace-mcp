// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Spring Boot integration (framework plugin `spring`, priority 50).
//!
//! Ports the regex-only extraction of
//! `src/indexer/plugins/integration/framework/spring/index.ts`:
//! stereotype role classification, `@*Mapping` routes, `@Autowired` /
//! constructor DI, `@Value`, and JPA entity relationships. Like TS, all edges
//! are metadata-only and are dropped by the persistence layer; only the
//! `framework_role` and `routes` rows persist.

use std::collections::HashSet;

use serde_json::{json, Value};

use super::common::{cached_regex, static_regex};
use super::common::{line_of_index, normalize_path};
use super::model::{IntegrationResult, RawEdge, RawRoute};

/// True when a config file path is one of the file types that trigger Spring
/// detection (`pom.xml`, `build.gradle(.kts)`, `application.(properties|yaml)`).
pub fn is_spring_config_file(path: &str) -> bool {
    static_regex(r"pom\.xml|build\.gradle(?:\.kts)?|application\.(?:properties|ya?ml)")
        .map(|re| re.is_match(path))
        .unwrap_or(false)
}

pub fn extract_spring_file(rel_path: &str, source: &str) -> IntegrationResult {
    let _ = rel_path;
    let mut result = IntegrationResult::default();

    let role = if static_regex(r"@(?:RestController|Controller)\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        Some("controller")
    } else if static_regex(r"@Entity\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        Some("entity")
    } else if static_regex(r"@Service\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        Some("service")
    } else if static_regex(r"@Repository\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        Some("repository")
    } else if static_regex(r"@Component\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        Some("component")
    } else if static_regex(r"@Configuration\b")
        .map(|re| re.is_match(source))
        .unwrap_or(false)
    {
        Some("configuration")
    } else {
        None
    };
    let Some(role) = role else {
        return result;
    };
    result.framework_role = Some(role.to_string());

    match role {
        "controller" => {
            extract_routes(source, &mut result);
            extract_injections(source, &mut result);
        }
        "entity" => extract_entity_relations(source, &mut result),
        _ => extract_injections(source, &mut result),
    }
    result
}

fn extract_routes(source: &str, result: &mut IntegrationResult) {
    let class_prefix = static_regex(r#"@RequestMapping\s*\(\s*(?:value\s*=\s*)?["']([^"']+)["']"#)
        .ok()
        .and_then(|re| re.captures(source))
        .and_then(|cap| cap.get(1).map(|m| m.as_str().to_string()))
        .unwrap_or_default();

    let mappings = [
        ("GetMapping", "GET"),
        ("PostMapping", "POST"),
        ("PutMapping", "PUT"),
        ("DeleteMapping", "DELETE"),
        ("PatchMapping", "PATCH"),
    ];
    for (annotation, method) in mappings {
        let pattern =
            format!(r#"@{annotation}\s*(?:\(\s*(?:value\s*=\s*)?["']([^"']*)["']\s*\))?"#);
        let Ok(re) = cached_regex(&pattern) else {
            continue;
        };
        for cap in re.captures_iter(source) {
            let path = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let uri = normalize_path(&format!("{class_prefix}/{path}"));
            let line = line_of_index(source, cap.get(0).map(|m| m.start()).unwrap_or(0));
            result.routes.push(RawRoute {
                method: method.to_string(),
                uri,
                line: Some(line),
                ..Default::default()
            });
        }
    }

    let rm_re = static_regex(
        r#"@RequestMapping\s*\([^)]*(?:value\s*=\s*)?["']([^"']+)["'][^)]*method\s*=\s*RequestMethod\.(\w+)"#,
    )
    .expect("request mapping regex");
    for cap in rm_re.captures_iter(source) {
        let path = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let method = cap.get(2).map(|m| m.as_str()).unwrap_or("GET");
        let uri = normalize_path(&format!("{class_prefix}/{path}"));
        let line = line_of_index(source, cap.get(0).map(|m| m.start()).unwrap_or(0));
        result.routes.push(RawRoute {
            method: method.to_string(),
            uri,
            line: Some(line),
            ..Default::default()
        });
    }
}

fn extract_injections(source: &str, result: &mut IntegrationResult) {
    let owner_class =
        static_regex(r"(?m)^\s*(?:public\s+|abstract\s+|final\s+|sealed\s+|open\s+)*class\s+(\w+)")
            .ok()
            .and_then(|re| re.captures(source))
            .and_then(|cap| cap.get(1).map(|m| m.as_str().to_string()));

    // @Autowired fields
    let autowired_re =
        static_regex(r"@Autowired\s+(?:private\s+|protected\s+|public\s+)?(\w+)\s+(\w+)")
            .expect("autowired regex");
    for cap in autowired_re.captures_iter(source) {
        let target_type = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let field_name = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let hints = collect_invoked_members(source, field_name);
        result.edges.push(RawEdge::metadata_only(
            "spring_injects",
            Some(json!({
                "targetType": target_type,
                "fieldName": field_name,
                "style": "field",
                "ownerClass": owner_class,
                "methodHints": hints,
            })),
        ));
    }

    // Constructor injection (Kotlin / Java record style)
    let constructor_re =
        static_regex(r"(?:constructor|public\s+\w+)\s*\(([^)]+)\)").expect("constructor regex");
    for cap in constructor_re.captures_iter(source) {
        let params = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        for param in params.split(',') {
            let parts: Vec<&str> = param.split_whitespace().filter(|p| !p.is_empty()).collect();
            if parts.len() < 2 {
                continue;
            }
            let type_name = parts[parts.len() - 2];
            let param_name = parts[parts.len() - 1].trim_matches(|c| matches!(c, ')' | ':' | ','));
            let mut chars = type_name.chars();
            let starts_uppercase = chars.next().map(|c| c.is_uppercase()).unwrap_or(false);
            if starts_uppercase && type_name != "String" && type_name != "Integer" {
                let hints = collect_invoked_members(source, param_name);
                result.edges.push(RawEdge::metadata_only(
                    "spring_injects",
                    Some(json!({
                        "targetType": type_name,
                        "fieldName": param_name,
                        "style": "constructor",
                        "ownerClass": owner_class,
                        "methodHints": hints,
                    })),
                ));
            }
        }
    }

    // @Value
    let value_re = static_regex(r#"@Value\s*\(\s*["']([^"']+)["']\s*\)"#).expect("value regex");
    for cap in value_re.captures_iter(source) {
        let expression = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        result.edges.push(RawEdge::metadata_only(
            "spring_config_value",
            Some(json!({
                "expression": expression,
                "ownerClass": owner_class,
            })),
        ));
    }
}

fn extract_entity_relations(source: &str, result: &mut IntegrationResult) {
    // Rust fix: annotation parentheses are optional (`@ManyToOne` has none,
    // `@OneToMany(mappedBy = "...")` does). The TS regex requires a `)` after
    // every relation annotation, which makes `@ManyToOne` swallow the next
    // annotation and report the wrong fieldName.
    let target_entity_re = static_regex(r"targetEntity\s*=\s*(\w+)").unwrap();
    for rel in ["OneToMany", "ManyToOne", "OneToOne", "ManyToMany"] {
        let pattern = format!(
            r"@{rel}\b(?:\s*\(([^)]*)\))?\s*(?:private\s+|protected\s+)?(?:[\w<>]+\s+)?(\w+)"
        );
        let Ok(re) = cached_regex(&pattern) else {
            continue;
        };
        for cap in re.captures_iter(source) {
            let args = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let target_entity = target_entity_re
                .captures(args)
                .and_then(|c| c.get(1).map(|m| Value::String(m.as_str().to_string())))
                .unwrap_or(Value::Null);
            let field_name = cap.get(2).map(|m| m.as_str()).unwrap_or("");
            result.edges.push(RawEdge::metadata_only(
                "spring_entity_relation",
                Some(json!({
                    "kind": rel,
                    "targetEntity": target_entity,
                    "fieldName": field_name,
                })),
            ));
        }
    }
}

fn collect_invoked_members(source: &str, field_name: &str) -> Vec<String> {
    let pattern = format!(
        r"(?:this\.)?\b{}\s*\.\s*(\w+)\s*\(",
        regex::escape(field_name)
    );
    let Ok(re) = cached_regex(&pattern) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cap in re.captures_iter(source) {
        if let Some(member) = cap.get(1) {
            let name = member.as_str().to_string();
            if seen.insert(name.clone()) {
                out.push(name);
                if out.len() >= 50 {
                    break;
                }
            }
        }
    }
    out
}
