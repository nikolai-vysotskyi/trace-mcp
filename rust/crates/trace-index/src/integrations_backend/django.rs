// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Django integration (framework plugin `django`, priority 10).
//!
//! Ports `src/indexer/plugins/integration/framework/django/{index,models,urls,admin,signals}.ts`.
//! Pass-1 edges are metadata-only (dropped by persistence, as in TS); Pass-2
//! resolves anchored symbol/file edges for models, admin, signals, forms and
//! views.
//!
//! Documented decisions (spec findings F5/F13):
//! - F5 fixed: the four dynamic `django_{foreign_key,many_to_many,one_to_one,
//!   generic_foreign_key}` edge types are registered so Pass-2 relation edges
//!   persist instead of being dropped as unknown types.
//! - F13 fixed: the `django_includes_urls` edge no longer embeds the entire
//!   source file in `metadata.sourceFile`.

use serde_json::{json, Map, Value};

use super::common::{cached_regex, static_regex};
use super::common::{extract_indented_body, keyword_value, unquote_python};
use super::model::{
    metadata, IntegrationResult, RawEdge, RawOrmAssociation, RawOrmModel, RawRoute,
};
use super::resolve::{ResolvedEdge, SourceFile, SymbolIndex};
use trace_core::NodeRef;

const RELATIONSHIP_FIELDS: &[(&str, &str)] = &[
    ("ForeignKey", "foreign_key"),
    ("ManyToManyField", "many_to_many"),
    ("OneToOneField", "one_to_one"),
    ("GenericForeignKey", "generic_foreign_key"),
];

const RELATION_FIELDS: &[&str] = &[
    "ForeignKey",
    "ManyToManyField",
    "OneToOneField",
    "GenericForeignKey",
];

const CBV_BASES_ALL: &[&str] = &[
    "ListView",
    "DetailView",
    "CreateView",
    "UpdateView",
    "DeleteView",
    "FormView",
    "TemplateView",
    "RedirectView",
    "GenericAPIView",
    "ModelViewSet",
    "ReadOnlyModelViewSet",
    "ListAPIView",
    "RetrieveAPIView",
    "CreateAPIView",
    "UpdateAPIView",
    "DestroyAPIView",
    "ListCreateAPIView",
    "RetrieveUpdateAPIView",
    "RetrieveDestroyAPIView",
    "RetrieveUpdateDestroyAPIView",
];

const CBV_BASES_PASS2: &[&str] = &[
    "ListView",
    "DetailView",
    "CreateView",
    "UpdateView",
    "DeleteView",
    "FormView",
    "TemplateView",
    "ModelViewSet",
    "ReadOnlyModelViewSet",
];

fn is_url_file(path: &str) -> bool {
    static_regex(r"urls\.py$")
        .map(|re| re.is_match(path))
        .unwrap_or(false)
}

fn is_admin_file(path: &str) -> bool {
    static_regex(r"admin\.py$")
        .map(|re| re.is_match(path))
        .unwrap_or(false)
        || path.contains("/admin/")
}

// ── Models (`models.ts`) ─────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct DjangoModelResult {
    pub model: RawOrmModel,
    pub associations: Vec<RawOrmAssociation>,
}

/// Dedented class body used by model field/association extraction. Unlike a
/// raw `extract_indented_body` (which only trims the first line), this strips
/// the common base indent from every top-level line so the `^field = ...`
/// regexes see all fields (Rust fix for the limited TS extraction noted in F11).
fn extract_dedented_class_body(source: &str, start_index: usize) -> Option<String> {
    let sub = source.get(start_index..)?;
    let mut base_indent: Option<usize> = None;
    let mut lines: Vec<String> = Vec::new();
    for (i, raw) in sub.split('\n').enumerate() {
        let trimmed_end = raw.trim_end();
        if trimmed_end.is_empty() {
            lines.push(String::new());
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        match base_indent {
            None => {
                if indent == 0 && i > 0 {
                    break;
                }
                base_indent = Some(indent);
            }
            Some(base) => {
                if indent < base {
                    break;
                }
            }
        }
        let base = base_indent.unwrap_or(0);
        let dedented = if raw.len() >= base {
            raw[base..].trim_end()
        } else {
            trimmed_end
        };
        lines.push(dedented.to_string());
    }
    let joined = lines.join("\n");
    let trimmed = joined.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn extract_django_models(source: &str, file_path: &str) -> Vec<DjangoModelResult> {
    let class_re = static_regex(r"(?m)^class\s+(\w+)\s*\(\s*([\w.,\s]+)\s*\)\s*:")
        .expect("django class regex");
    let mut results = Vec::new();
    for cap in class_re.captures_iter(source) {
        let class_name = cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let bases = cap.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
        if !is_django_model(&bases) {
            continue;
        }
        let body_start = cap.get(0).map(|m| m.end()).unwrap_or(0);
        let Some(class_body) = extract_dedented_class_body(source, body_start) else {
            continue;
        };
        let fields = extract_django_fields(&class_body);
        let associations = extract_django_associations(&class_body, &class_name);
        let meta = extract_django_meta(&class_body);

        let mut meta_obj = Map::new();
        meta_obj.insert("framework".into(), Value::String("django".into()));
        meta_obj.insert("bases".into(), Value::String(bases));
        if let Some(abstract_flag) = meta.abstract_flag {
            meta_obj.insert("abstract".into(), Value::Bool(abstract_flag));
        }
        if let Some(ordering) = meta.ordering {
            meta_obj.insert(
                "ordering".into(),
                Value::Array(ordering.into_iter().map(Value::String).collect()),
            );
        }
        meta_obj.insert("filePath".into(), Value::String(file_path.to_string()));

        let model = RawOrmModel {
            name: class_name,
            orm: "django".to_string(),
            collection_or_table: meta.db_table,
            fields: Some(Value::Array(fields)),
            options: None,
            metadata: Some(Value::Object(meta_obj)),
        };
        results.push(DjangoModelResult {
            model,
            associations,
        });
    }
    results
}

fn is_django_model(bases: &str) -> bool {
    bases.split(',').map(|b| b.trim()).any(|b| {
        b == "models.Model"
            || b == "Model"
            || b.ends_with("Model")
            || b.ends_with("Mixin")
            || b == "AbstractUser"
            || b == "AbstractBaseUser"
            || b == "PermissionsMixin"
            || b.contains("models.")
            || b == "TimeStampedModel"
            || b == "SoftDeletableModel"
    })
}

fn extract_django_fields(class_body: &str) -> Vec<Value> {
    let field_re =
        static_regex(r"(?m)^(\w+)\s*=\s*(?:models\.)?(\w+Field)\s*\(([^)]*(?:\([^)]*\)[^)]*)*)\)")
            .expect("django field regex");
    let max_len_re = static_regex(r"max_length\s*=\s*(\d+)").expect("max_length regex");
    let default_re = static_regex(r"default\s*=\s*([^,)]+)").expect("default regex");
    let related_name_re =
        static_regex(r#"related_name\s*=\s*['"]([^'"]+)['"]"#).expect("related_name regex");
    let on_delete_re =
        static_regex(r"on_delete\s*=\s*(?:models\.)?(\w+)").expect("on_delete regex");
    let null_re = static_regex(r"null\s*=\s*True").unwrap();
    let blank_re = static_regex(r"blank\s*=\s*True").unwrap();
    let unique_re = static_regex(r"unique\s*=\s*True").unwrap();
    let primary_key_re = static_regex(r"primary_key\s*=\s*True").unwrap();
    let index_re = static_regex(r"db_index\s*=\s*True").unwrap();

    let mut fields = Vec::new();
    for cap in field_re.captures_iter(class_body) {
        let field_name = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let field_type = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let args = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let mut field = Map::new();
        field.insert("name".into(), Value::String(field_name.to_string()));
        field.insert("type".into(), Value::String(field_type.to_string()));

        if let Some(cap) = max_len_re.captures(args) {
            if let Ok(n) = cap.get(1).map(|m| m.as_str()).unwrap_or("0").parse::<i64>() {
                field.insert("maxLength".into(), Value::from(n));
            }
        }
        if null_re.is_match(args) {
            field.insert("nullable".into(), Value::Bool(true));
        }
        if blank_re.is_match(args) {
            field.insert("blank".into(), Value::Bool(true));
        }
        if unique_re.is_match(args) {
            field.insert("unique".into(), Value::Bool(true));
        }
        if primary_key_re.is_match(args) {
            field.insert("primaryKey".into(), Value::Bool(true));
        }
        if index_re.is_match(args) {
            field.insert("index".into(), Value::Bool(true));
        }
        if let Some(cap) = default_re.captures(args) {
            field.insert(
                "default".into(),
                Value::String(
                    cap.get(1)
                        .map(|m| m.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string(),
                ),
            );
        }
        if RELATION_FIELDS.contains(&field_type) {
            if let Some(target) = extract_relationship_target(args) {
                field.insert("relatedModel".into(), Value::String(target));
            }
            if let Some(cap) = related_name_re.captures(args) {
                field.insert(
                    "relatedName".into(),
                    Value::String(cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string()),
                );
            }
            if let Some(cap) = on_delete_re.captures(args) {
                field.insert(
                    "onDelete".into(),
                    Value::String(cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string()),
                );
            }
        }
        fields.push(Value::Object(field));
    }
    fields
}

fn extract_relationship_target(args: &str) -> Option<String> {
    if let Some(cap) = static_regex(r#"^\s*['"]([^'"]+)['"]"#).ok()?.captures(args) {
        return Some(cap.get(1)?.as_str().to_string());
    }
    if let Some(cap) = static_regex(r"^\s*(\w+)").ok()?.captures(args) {
        let word = cap.get(1)?.as_str();
        if word != "to" && word != "self" {
            return Some(word.to_string());
        }
    }
    if let Some(cap) = static_regex(r#"to\s*=\s*['"]([^'"]+)['"]"#)
        .ok()?
        .captures(args)
    {
        return Some(cap.get(1)?.as_str().to_string());
    }
    if let Some(cap) = static_regex(r"to\s*=\s*(\w+)").ok()?.captures(args) {
        return Some(cap.get(1)?.as_str().to_string());
    }
    if static_regex(r#"^\s*['"]self['"]"#).ok()?.is_match(args)
        || static_regex(r"^\s*self\b").ok()?.is_match(args)
    {
        return Some("self".to_string());
    }
    None
}

fn extract_django_associations(
    class_body: &str,
    source_model_name: &str,
) -> Vec<RawOrmAssociation> {
    let mut associations = Vec::new();
    for (line_idx, line) in class_body.split('\n').enumerate() {
        let line = line.trim();
        for (field_type, kind) in RELATIONSHIP_FIELDS {
            let pattern = format!(r"^(\w+)\s*=\s*(?:models\.)?{field_type}\s*\((.*)\)");
            let Ok(re) = cached_regex(&pattern) else {
                continue;
            };
            let Some(cap) = re.captures(line) else {
                continue;
            };
            let field_name = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let args = cap.get(2).map(|m| m.as_str()).unwrap_or("");
            let Some(target) = extract_relationship_target(args) else {
                continue;
            };
            if target == "self" {
                continue;
            }
            let target_model = target.rsplit('.').next().unwrap_or(&target).to_string();
            associations.push(RawOrmAssociation {
                source_model_name: source_model_name.to_string(),
                target_model_name: target_model,
                kind: (*kind).to_string(),
                options: Some(json!({ "fieldName": field_name })),
                line: Some((line_idx + 1) as i64),
            });
        }
    }
    associations
}

#[derive(Default)]
struct DjangoMeta {
    db_table: Option<String>,
    abstract_flag: Option<bool>,
    ordering: Option<Vec<String>>,
}

fn extract_nested_meta_body(class_body: &str) -> Option<String> {
    let lines: Vec<&str> = class_body.split('\n').collect();
    let mut meta_start: Option<(usize, usize)> = None;
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("class Meta") && trimmed.trim_end().ends_with(':') {
            let indent = line.len() - trimmed.len();
            meta_start = Some((i, indent));
            break;
        }
    }
    let (start, indent) = meta_start?;
    let mut body = Vec::new();
    for line in lines.iter().skip(start + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            body.push(String::new());
            continue;
        }
        let line_indent = line.len() - line.trim_start().len();
        if line_indent <= indent {
            break;
        }
        body.push((*line).to_string());
    }
    Some(body.join("\n"))
}

fn extract_django_meta(class_body: &str) -> DjangoMeta {
    let mut meta = DjangoMeta::default();
    let Some(meta_body) = extract_nested_meta_body(class_body) else {
        return meta;
    };
    if let Some(cap) = static_regex(r#"db_table\s*=\s*['"]([^'"]+)['"]"#)
        .ok()
        .and_then(|re| re.captures(&meta_body))
    {
        meta.db_table = cap.get(1).map(|m| m.as_str().to_string());
    }
    if static_regex(r"abstract\s*=\s*True")
        .map(|re| re.is_match(&meta_body))
        .unwrap_or(false)
    {
        meta.abstract_flag = Some(true);
    }
    if let Some(cap) = static_regex(r"ordering\s*=\s*\[([^\]]*)\]")
        .ok()
        .and_then(|re| re.captures(&meta_body))
    {
        let inner = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let items = static_regex(r#"['"]([^'"]+)['"]"#)
            .map(|re| {
                re.captures_iter(inner)
                    .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        meta.ordering = Some(items);
    }
    meta
}

// ── URLs (`urls.ts`) ─────────────────────────────────────────────────────

pub struct UrlExtractionResult {
    pub routes: Vec<RawRoute>,
    pub edges: Vec<RawEdge>,
    pub warnings: Vec<String>,
}

pub fn extract_django_urls(source: &str) -> UrlExtractionResult {
    let mut routes = Vec::new();
    let mut edges = Vec::new();
    extract_path_calls(source, &mut routes, &mut edges);
    extract_re_path_calls(source, &mut routes);
    extract_legacy_url_calls(source, &mut routes, &mut edges);
    extract_drf_router_patterns(source, &mut routes);
    UrlExtractionResult {
        routes,
        edges,
        warnings: Vec::new(),
    }
}

fn extract_path_calls(source: &str, routes: &mut Vec<RawRoute>, edges: &mut Vec<RawEdge>) {
    use super::common::{scan_python_calls, split_top_level_args};
    let quoted_re = static_regex(r#"['"]([^'"]+)['"]"#).unwrap();
    for call in scan_python_calls(source, &["path"]) {
        let parts = split_top_level_args(&call.args);
        let uri = parts.first().map(|s| s.trim()).and_then(|s| {
            if s.starts_with('"') || s.starts_with('\'') {
                Some(s[1..s.len() - 1].to_string())
            } else {
                None
            }
        });
        let Some(uri) = uri else { continue };
        let handler = parts
            .get(1)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let extra_args = parts.iter().skip(2).cloned().collect::<Vec<_>>().join(",");
        if handler.trim_start().starts_with("include") {
            // Parse include(...) arguments so both `include('m')` and
            // `include(('m', 'app'), namespace='ns')` are recognized.
            if let Some(include_call) = scan_python_calls(&handler, &["include"]).into_iter().next()
            {
                let include_parts = split_top_level_args(&include_call.args);
                let first_arg = include_parts.first().map(|s| s.trim()).unwrap_or("");
                let namespace = keyword_value(&include_call.args, "namespace")
                    .map(|v| unquote_python(v.trim()));
                if first_arg.starts_with('(') {
                    let module = quoted_re
                        .captures(first_arg)
                        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
                    if let Some(module) = module {
                        let mut pairs = vec![
                            ("prefix", Value::String(uri.clone())),
                            ("includedModule", Value::String(module)),
                        ];
                        if let Some(ns) = namespace {
                            pairs.push(("namespace", Value::String(ns)));
                        }
                        edges.push(RawEdge::metadata_only(
                            "django_includes_urls",
                            Some(metadata(pairs)),
                        ));
                        continue;
                    }
                }
                let module = if first_arg.starts_with('"') || first_arg.starts_with('\'') {
                    Some(unquote_python(first_arg))
                } else {
                    None
                };
                if let Some(module) = module {
                    let mut pairs = vec![
                        ("prefix", Value::String(uri.clone())),
                        ("includedModule", Value::String(module)),
                    ];
                    if let Some(ns) = namespace {
                        pairs.push(("namespace", Value::String(ns)));
                    }
                    edges.push(RawEdge::metadata_only(
                        "django_includes_urls",
                        Some(metadata(pairs)),
                    ));
                    continue;
                }
            }
        }
        let name = extract_route_name(&extra_args);
        let view_name = normalize_view_ref(&handler);
        routes.push(RawRoute {
            method: "GET".to_string(),
            uri: format!("/{uri}").replace("//", "/"),
            name,
            controller_symbol_id: Some(view_name),
            ..Default::default()
        });
    }
}

fn extract_re_path_calls(source: &str, routes: &mut Vec<RawRoute>) {
    use super::common::{scan_python_calls, split_top_level_args};
    for call in scan_python_calls(source, &["re_path"]) {
        let parts = split_top_level_args(&call.args);
        let pattern = parts
            .first()
            .map(|s| s.trim())
            .map(|s| s.trim_start_matches('r'))
            .and_then(|s| {
                if s.starts_with('"') || s.starts_with('\'') {
                    Some(s[1..s.len() - 1].to_string())
                } else {
                    None
                }
            });
        let Some(pattern) = pattern else { continue };
        let handler = parts
            .get(1)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if handler.contains("include(") {
            continue;
        }
        let extra_args = parts.iter().skip(2).cloned().collect::<Vec<_>>().join(",");
        routes.push(RawRoute {
            method: "GET".to_string(),
            uri: regex_pattern_to_uri(&pattern),
            name: extract_route_name(&extra_args),
            controller_symbol_id: Some(normalize_view_ref(&handler)),
            ..Default::default()
        });
    }
}

fn extract_legacy_url_calls(source: &str, routes: &mut Vec<RawRoute>, edges: &mut Vec<RawEdge>) {
    use super::common::{scan_python_calls, split_top_level_args};
    for call in scan_python_calls(source, &["url"]) {
        let parts = split_top_level_args(&call.args);
        let pattern = parts
            .first()
            .map(|s| s.trim())
            .map(|s| s.trim_start_matches('r'))
            .and_then(|s| {
                if s.starts_with('"') || s.starts_with('\'') {
                    Some(s[1..s.len() - 1].to_string())
                } else {
                    None
                }
            });
        let Some(pattern) = pattern else { continue };
        let handler = parts
            .get(1)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let extra_args = parts.iter().skip(2).cloned().collect::<Vec<_>>().join(",");
        if handler.trim_start().starts_with("include") {
            if let Some(include_call) = scan_python_calls(&handler, &["include"]).into_iter().next()
            {
                let include_parts = split_top_level_args(&include_call.args);
                let first_arg = include_parts.first().map(|s| s.trim()).unwrap_or("");
                let module = if first_arg.starts_with('"') || first_arg.starts_with('\'') {
                    Some(unquote_python(first_arg))
                } else {
                    None
                };
                if let Some(module) = module {
                    edges.push(RawEdge::metadata_only(
                        "django_includes_urls",
                        Some(metadata(vec![
                            ("prefix", Value::String(regex_pattern_to_uri(&pattern))),
                            ("includedModule", Value::String(module)),
                        ])),
                    ));
                    continue;
                }
            }
        }
        routes.push(RawRoute {
            method: "GET".to_string(),
            uri: regex_pattern_to_uri(&pattern),
            name: extract_route_name(&extra_args),
            controller_symbol_id: Some(normalize_view_ref(&handler)),
            ..Default::default()
        });
    }
}

fn extract_drf_router_patterns(source: &str, routes: &mut Vec<RawRoute>) {
    let re = static_regex(
        r#"(\w+)\.register\s*\(\s*r?['"]([^'"]+)['"]\s*,\s*(\w+)(?:\s*,\s*([^)]*))?\s*\)"#,
    )
    .expect("router register regex");
    let basename_re = static_regex(r#"basename\s*=\s*['"]([^'"]+)['"]"#).unwrap();
    let actions = [
        ("GET", "/", "list"),
        ("POST", "/", "create"),
        ("GET", "/{pk}/", "retrieve"),
        ("PUT", "/{pk}/", "update"),
        ("PATCH", "/{pk}/", "partial_update"),
        ("DELETE", "/{pk}/", "destroy"),
    ];
    for cap in re.captures_iter(source) {
        let prefix = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let view_set = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let extra = cap.get(4).map(|m| m.as_str()).unwrap_or("");
        let basename = basename_re
            .captures(extra)
            .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
            .unwrap_or_else(|| prefix.to_string());
        for (method, suffix, action) in actions {
            routes.push(RawRoute {
                method: method.to_string(),
                uri: format!("/{prefix}{suffix}").replace("//", "/"),
                name: Some(format!("{basename}-{action}")),
                controller_symbol_id: Some(format!("{view_set}.{action}")),
                ..Default::default()
            });
        }
    }
}

fn extract_route_name(extra_args: &str) -> Option<String> {
    static_regex(r#"name\s*=\s*['"]([^'"]+)['"]"#)
        .ok()?
        .captures(extra_args)?
        .get(1)
        .map(|m| m.as_str().to_string())
}

fn normalize_view_ref(handler: &str) -> String {
    static_regex(r"\.as_view\s*\(\s*\)")
        .map(|re| re.replace(handler.trim(), "").to_string())
        .unwrap_or_else(|_| handler.trim().to_string())
}

fn regex_pattern_to_uri(pattern: &str) -> String {
    let mut uri = pattern
        .trim_start_matches('^')
        .trim_end_matches('$')
        .to_string();
    let named = static_regex(r"\(\?P<(\w+)>[^)]+\)").expect("named group regex");
    uri = named.replace_all(&uri, "{$1}").to_string();
    let unknown = static_regex(r"\([^)]+\)").expect("group regex");
    uri = unknown.replace_all(&uri, "{param}").to_string();
    if !uri.starts_with('/') {
        format!("/{uri}")
    } else {
        uri
    }
}

// ── Views / Forms / Signals / Admin (index.ts, admin.ts, signals.ts) ─────

fn find_cbv_bodies(source: &str, bases: &[&str]) -> Vec<(String, String)> {
    let alt = bases
        .iter()
        .map(|b| regex::escape(b))
        .collect::<Vec<_>>()
        .join("|");
    let pattern = format!(r"class\s+(\w+)\s*\((?:[\w.,\s]*(?:{alt})[\w.,\s]*)\)\s*:");
    let Ok(re) = cached_regex(&pattern) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for cap in re.captures_iter(source) {
        let class_name = cap
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let body_start = cap.get(0).map(|m| m.end()).unwrap_or(0);
        if let Some(body) = extract_indented_body(source, body_start) {
            out.push((class_name, body));
        }
    }
    out
}

fn extract_view_edges(source: &str, file_path: &str, result: &mut IntegrationResult) {
    let model_re = static_regex(r"model\s*=\s*(\w+)").unwrap();
    let queryset_re = static_regex(r"queryset\s*=\s*(\w+)\.objects").unwrap();
    let template_re = static_regex(r#"template_name\s*=\s*['"]([^'"]+)['"]"#).unwrap();
    let serializer_re = static_regex(r"serializer_class\s*=\s*(\w+)").unwrap();
    for (class_name, body) in find_cbv_bodies(source, CBV_BASES_ALL) {
        if !body.contains("model")
            && !body.contains("queryset")
            && !body.contains("template_name")
            && !body.contains("serializer_class")
        {
            // Still counts as a view body if matched; TS sets role before extracting.
        }
        result.set_role_if_none("view");
        let model_match = model_re
            .captures(&body)
            .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
        if let Some(model_name) = &model_match {
            result.edges.push(RawEdge::metadata_only(
                "django_view_uses_model",
                Some(metadata(vec![
                    ("viewClass", Value::String(class_name.clone())),
                    ("modelName", Value::String(model_name.clone())),
                    ("filePath", Value::String(file_path.to_string())),
                ])),
            ));
        }
        if model_match.is_none() {
            if let Some(cap) = queryset_re.captures(&body) {
                result.edges.push(RawEdge::metadata_only(
                    "django_view_uses_model",
                    Some(metadata(vec![
                        ("viewClass", Value::String(class_name.clone())),
                        (
                            "modelName",
                            Value::String(cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string()),
                        ),
                        ("filePath", Value::String(file_path.to_string())),
                        ("via", Value::String("queryset".to_string())),
                    ])),
                ));
            }
        }
        if let Some(cap) = template_re.captures(&body) {
            result.edges.push(RawEdge::metadata_only(
                "django_view_template",
                Some(metadata(vec![
                    ("viewClass", Value::String(class_name.clone())),
                    (
                        "templateName",
                        Value::String(cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string()),
                    ),
                    ("filePath", Value::String(file_path.to_string())),
                ])),
            ));
        }
        if let Some(cap) = serializer_re.captures(&body) {
            result.edges.push(RawEdge::metadata_only(
                "django_view_uses_model",
                Some(metadata(vec![
                    ("viewClass", Value::String(class_name.clone())),
                    (
                        "serializerClass",
                        Value::String(cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string()),
                    ),
                    ("filePath", Value::String(file_path.to_string())),
                    ("via", Value::String("serializer".to_string())),
                ])),
            ));
        }
    }
}

fn extract_form_edges(source: &str, file_path: &str, result: &mut IntegrationResult) {
    let re =
        static_regex(r"class\s+(\w+)\s*\(\s*(?:forms\.)?ModelForm\s*\)\s*:").expect("form regex");
    let meta_re = static_regex(r"(?s)class\s+Meta\s*:.*?model\s*=\s*(\w+)").unwrap();
    for cap in re.captures_iter(source) {
        let form_class = cap
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let body_start = cap.get(0).map(|m| m.end()).unwrap_or(0);
        let Some(body) = extract_indented_body(source, body_start) else {
            continue;
        };
        result.set_role_if_none("form");
        if let Some(meta) = meta_re.captures(&body) {
            result.edges.push(RawEdge::metadata_only(
                "django_form_meta_model",
                Some(metadata(vec![
                    ("formClass", Value::String(form_class.clone())),
                    (
                        "modelName",
                        Value::String(meta.get(1).map(|m| m.as_str()).unwrap_or("").to_string()),
                    ),
                    ("filePath", Value::String(file_path.to_string())),
                ])),
            ));
        }
    }
}

#[derive(Debug, Clone)]
pub struct SignalConnection {
    pub signal: String,
    pub handler: String,
    pub sender: Option<String>,
    pub line: i64,
}

pub fn extract_signal_connections(source: &str) -> Vec<SignalConnection> {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut connections = Vec::new();

    // @receiver(...) decorators
    let decorator_re = static_regex(r"^@receiver\s*\(\s*(.+)\s*\)\s*$").expect("receiver regex");
    let func_re = static_regex(r"^(?:async\s+)?def\s+(\w+)").expect("signal def regex");
    for (i, raw_line) in lines.iter().enumerate() {
        let line = raw_line.trim();
        let Some(cap) = decorator_re.captures(line) else {
            continue;
        };
        let args_str = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let mut handler = String::new();
        for next in lines.iter().skip(i + 1).take(4) {
            let next_line = next.trim();
            if next_line.is_empty() || next_line.starts_with('@') {
                continue;
            }
            if let Some(func) = func_re.captures(next_line) {
                handler = func
                    .get(1)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default();
            }
            break;
        }
        if handler.is_empty() {
            continue;
        }
        let sender = extract_sender(args_str);
        for signal in extract_signal_names(args_str) {
            connections.push(SignalConnection {
                signal,
                handler: handler.clone(),
                sender: sender.clone(),
                line: (i + 1) as i64,
            });
        }
    }

    // signal.connect(handler, sender=Model)
    let connect_re =
        static_regex(r"(?:(?:signals?\.)?(\w+))\.connect\s*\(\s*(\w+)(?:\s*,\s*(.+))?\s*\)")
            .expect("connect regex");
    for (i, raw_line) in lines.iter().enumerate() {
        let line = raw_line.trim();
        let Some(cap) = connect_re.captures(line) else {
            continue;
        };
        connections.push(SignalConnection {
            signal: cap
                .get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
            handler: cap
                .get(2)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
            sender: extract_sender(cap.get(3).map(|m| m.as_str()).unwrap_or("")),
            line: (i + 1) as i64,
        });
    }
    connections
}

fn extract_sender(args: &str) -> Option<String> {
    let re = static_regex(r#"sender\s*=\s*(?:['"]([^'"]+)['"]|(\w+))"#).ok()?;
    let cap = re.captures(args)?;
    let raw = cap.get(1).or_else(|| cap.get(2))?.as_str().to_string();
    Some(raw.rsplit('.').next().unwrap_or(&raw).to_string())
}

fn extract_signal_names(args: &str) -> Vec<String> {
    let sender_re =
        static_regex(r#",?\s*sender\s*=\s*(?:['"][^'"]+['"]|\w+)"#).expect("sender strip regex");
    let signal_part = sender_re.replace(args, "").trim().to_string();
    if let Some(cap) = static_regex(r"^\[([^\]]+)\]")
        .ok()
        .and_then(|r| r.captures(&signal_part))
    {
        return cap
            .get(1)
            .map(|m| m.as_str())
            .unwrap_or("")
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(normalize_signal_name)
            .collect();
    }
    if let Some(cap) = static_regex(r"^(?:signals?\.)?(\w+)")
        .ok()
        .and_then(|r| r.captures(&signal_part))
    {
        return vec![normalize_signal_name(
            cap.get(0).map(|m| m.as_str()).unwrap_or(""),
        )];
    }
    Vec::new()
}

fn normalize_signal_name(name: &str) -> String {
    static_regex(r"^signals?\.")
        .map(|re| re.replace(name, "").trim().to_string())
        .unwrap_or_else(|_| name.trim().to_string())
}

#[derive(Debug, Clone)]
pub struct AdminRegistration {
    pub model_name: String,
    pub admin_class: Option<String>,
    pub line: i64,
}

pub fn extract_admin_registrations(source: &str) -> Vec<AdminRegistration> {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut registrations = Vec::new();

    let decorator_re =
        static_regex(r"^@admin\.register\s*\(\s*([^)]+)\s*\)").expect("admin dec regex");
    let class_re = static_regex(r"^class\s+(\w+)").expect("admin class regex");
    let site_re = static_regex(r"\bsite\s*=\s*\w+").unwrap();
    for (i, raw_line) in lines.iter().enumerate() {
        let line = raw_line.trim();
        let Some(cap) = decorator_re.captures(line) else {
            continue;
        };
        let args_str = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let mut admin_class = None;
        for next in lines.iter().skip(i + 1).take(4) {
            let next_line = next.trim();
            if next_line.is_empty() || next_line.starts_with('@') {
                continue;
            }
            if let Some(c) = class_re.captures(next_line) {
                admin_class = c.get(1).map(|m| m.as_str().to_string());
            }
            break;
        }
        let stripped = site_re.replace_all(args_str, "").to_string();
        for model_name in stripped
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && !s.contains('='))
        {
            registrations.push(AdminRegistration {
                model_name: model_name.to_string(),
                admin_class: admin_class.clone(),
                line: (i + 1) as i64,
            });
        }
    }

    let single_re = static_regex(r"admin\.site\.register\s*\(\s*(\w+)(?:\s*,\s*(\w+))?\s*\)")
        .expect("site regex");
    let list_re = static_regex(r"admin\.site\.register\s*\(\s*\[([^\]]+)\](?:\s*,\s*(\w+))?\s*\)")
        .expect("site list regex");
    for (i, raw_line) in lines.iter().enumerate() {
        let line = raw_line.trim();
        if let Some(cap) = single_re.captures(line) {
            registrations.push(AdminRegistration {
                model_name: cap
                    .get(1)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default(),
                admin_class: cap.get(2).map(|m| m.as_str().to_string()),
                line: (i + 1) as i64,
            });
            continue;
        }
        if let Some(cap) = list_re.captures(line) {
            let admin_class = cap.get(2).map(|m| m.as_str().to_string());
            let models = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            for model_name in models
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            {
                registrations.push(AdminRegistration {
                    model_name: model_name.to_string(),
                    admin_class: admin_class.clone(),
                    line: (i + 1) as i64,
                });
            }
        }
    }
    registrations
}

fn admin_edges(source: &str, file_path: &str) -> Vec<RawEdge> {
    extract_admin_registrations(source)
        .into_iter()
        .map(|reg| {
            let mut pairs = vec![
                ("modelName", Value::String(reg.model_name)),
                ("filePath", Value::String(file_path.to_string())),
                ("line", Value::from(reg.line)),
            ];
            if let Some(admin) = reg.admin_class {
                pairs.push(("adminClass", Value::String(admin)));
            }
            RawEdge::metadata_only("django_admin_registers", Some(metadata(pairs)))
        })
        .collect()
}

// ── Per-file extraction (`index.ts`) ─────────────────────────────────────

pub fn extract_django_file(rel_path: &str, source: &str) -> IntegrationResult {
    let mut result = IntegrationResult::default();

    // Models
    let models = extract_django_models(source, rel_path);
    if !models.is_empty() {
        result.set_role_if_none("model");
        for mr in models {
            result.orm_models.push(mr.model);
            result.orm_associations.extend(mr.associations);
        }
    }

    // URL patterns
    if is_url_file(rel_path) {
        let urls = extract_django_urls(source);
        result.routes = urls.routes;
        result.edges.extend(urls.edges);
        result.set_role_if_none("url_config");
        result.warnings.extend(urls.warnings);
    }

    // Views (CBV)
    extract_view_edges(source, rel_path, &mut result);

    // Signals
    let signals = extract_signal_connections(source);
    if !signals.is_empty() {
        for conn in &signals {
            let mut pairs = vec![
                ("signal", Value::String(conn.signal.clone())),
                ("handler", Value::String(conn.handler.clone())),
            ];
            if let Some(sender) = &conn.sender {
                pairs.push(("sender", Value::String(sender.clone())));
            }
            pairs.push(("filePath", Value::String(rel_path.to_string())));
            pairs.push(("line", Value::from(conn.line)));
            result.edges.push(RawEdge::metadata_only(
                "django_signal_receiver",
                Some(metadata(pairs)),
            ));
        }
        result.set_role_if_none("signals");
    }

    // Admin
    if is_admin_file(rel_path) {
        let edges = admin_edges(source, rel_path);
        if !edges.is_empty() {
            result.edges.extend(edges);
            result.set_role_if_none("admin");
        }
    }

    // Forms
    extract_form_edges(source, rel_path, &mut result);

    result
}

// ── Pass-2 resolution ────────────────────────────────────────────────────

pub fn resolve_django_edges(files: &[SourceFile], symbols: &SymbolIndex) -> Vec<ResolvedEdge> {
    let python_files: Vec<&SourceFile> = files.iter().filter(|f| f.language == "python").collect();
    let python_file_ids: Vec<i64> = python_files.iter().map(|f| f.file_id).collect();
    let form_re = static_regex(r"class\s+(\w+)\s*\(\s*(?:forms\.)?ModelForm\s*\)\s*:").unwrap();
    let meta_re = static_regex(r"(?s)class\s+Meta\s*:.*?model\s*=\s*(\w+)").unwrap();
    let view_model_re = static_regex(r"model\s*=\s*(\w+)").unwrap();
    let view_queryset_re = static_regex(r"queryset\s*=\s*(\w+)\.objects").unwrap();
    let mut edges = Vec::new();

    for file in python_files {
        let Some(source) = file.read_source() else {
            continue;
        };
        let source = source.as_str();
        let file_symbols = symbols.symbols_by_file(file.file_id);

        // Model relations
        for mr in extract_django_models(source, &file.path) {
            let Some(source_class) = file_symbols
                .iter()
                .find(|s| s.kind == "class" && s.name == mr.model.name)
            else {
                continue;
            };
            for assoc in &mr.associations {
                let Some(target_class) =
                    symbols.find_model_symbol(&assoc.target_model_name, &python_file_ids)
                else {
                    continue;
                };
                let edge_type = format!("django_{}", assoc.kind);
                let field_name = assoc
                    .options
                    .as_ref()
                    .and_then(|o| o.get("fieldName"))
                    .cloned()
                    .unwrap_or(Value::Null);
                edges.push(ResolvedEdge::between_symbols(
                    edge_type,
                    &source_class.symbol_id,
                    &target_class.symbol_id,
                    Some(json!({"fieldName": field_name, "kind": assoc.kind})),
                ));
            }
        }

        // Admin → model
        if is_admin_file(&file.path) {
            for reg in extract_admin_registrations(source) {
                let Some(model_symbol) =
                    symbols.find_model_symbol(&reg.model_name, &python_file_ids)
                else {
                    continue;
                };
                let admin_symbol = reg.admin_class.as_deref().and_then(|name| {
                    file_symbols
                        .iter()
                        .find(|s| s.kind == "class" && s.name == name)
                });
                let source_node = match admin_symbol {
                    Some(sym) => NodeRef::Symbol(sym.symbol_id.clone()),
                    None => NodeRef::File(file.path.clone()),
                };
                let meta = match &reg.admin_class {
                    Some(name) => json!({"adminClass": name}),
                    None => json!({}),
                };
                edges.push(ResolvedEdge::new(
                    "django_admin_registers",
                    source_node,
                    NodeRef::Symbol(model_symbol.symbol_id.clone()),
                    Some(meta),
                ));
            }
        }

        // Signal receiver → sender model
        for conn in extract_signal_connections(source) {
            let Some(sender) = conn.sender.as_deref() else {
                continue;
            };
            let Some(sender_symbol) = symbols.find_model_symbol(sender, &python_file_ids) else {
                continue;
            };
            let handler_symbol = file_symbols
                .iter()
                .find(|s| s.kind == "function" && s.name == conn.handler);
            let source_node = match handler_symbol {
                Some(sym) => NodeRef::Symbol(sym.symbol_id.clone()),
                None => NodeRef::File(file.path.clone()),
            };
            edges.push(ResolvedEdge::new(
                "django_signal_receiver",
                source_node,
                NodeRef::Symbol(sender_symbol.symbol_id.clone()),
                Some(json!({"signal": conn.signal, "handler": conn.handler})),
            ));
        }

        // Forms → model
        for cap in form_re.captures_iter(source) {
            let form_class = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let body_start = cap.get(0).map(|m| m.end()).unwrap_or(0);
            let Some(body) = extract_indented_body(source, body_start) else {
                continue;
            };
            let Some(meta) = meta_re.captures(&body) else {
                continue;
            };
            let model_name = meta.get(1).map(|m| m.as_str()).unwrap_or("");
            let form_symbol = file_symbols
                .iter()
                .find(|s| s.kind == "class" && s.name == form_class);
            let model_symbol = symbols.find_model_symbol(model_name, &python_file_ids);
            if let (Some(form_symbol), Some(model_symbol)) = (form_symbol, model_symbol) {
                edges.push(ResolvedEdge::between_symbols(
                    "django_form_meta_model",
                    &form_symbol.symbol_id,
                    &model_symbol.symbol_id,
                    None,
                ));
            }
        }

        // Views → model (subset of CBV bases, model/queryset only)
        for (class_name, body) in find_cbv_bodies(source, CBV_BASES_PASS2) {
            let Some(view_symbol) = file_symbols
                .iter()
                .find(|s| s.kind == "class" && s.name == class_name)
            else {
                continue;
            };
            let model_match = view_model_re
                .captures(&body)
                .and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
            if let Some(model_name) = model_match {
                if let Some(model_symbol) = symbols.find_model_symbol(&model_name, &python_file_ids)
                {
                    edges.push(ResolvedEdge::between_symbols(
                        "django_view_uses_model",
                        &view_symbol.symbol_id,
                        &model_symbol.symbol_id,
                        None,
                    ));
                }
            } else if let Some(cap) = view_queryset_re.captures(&body) {
                let model_name = cap.get(1).map(|m| m.as_str()).unwrap_or("");
                if let Some(model_symbol) = symbols.find_model_symbol(model_name, &python_file_ids)
                {
                    edges.push(ResolvedEdge::between_symbols(
                        "django_view_uses_model",
                        &view_symbol.symbol_id,
                        &model_symbol.symbol_id,
                        Some(json!({"via": "queryset"})),
                    ));
                }
            }
        }
    }
    edges
}
