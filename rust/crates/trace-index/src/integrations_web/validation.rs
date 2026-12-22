// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Validation framework integrations: Zod and class-validator.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};
use trace_core::Language;

use super::model::{Endpoint, FileExtraction, WebEdge, WebRoute};
use super::ResolveCtx;

const VALIDATOR_DECORATORS: &[&str] = &[
    "IsDefined",
    "IsOptional",
    "Equals",
    "NotEquals",
    "IsEmpty",
    "IsNotEmpty",
    "IsIn",
    "IsNotIn",
    "IsBoolean",
    "IsDate",
    "IsString",
    "IsNumber",
    "IsInt",
    "IsArray",
    "IsEnum",
    "IsObject",
    "Min",
    "Max",
    "IsPositive",
    "IsNegative",
    "Contains",
    "NotContains",
    "IsAlpha",
    "IsAlphanumeric",
    "IsAscii",
    "IsBase64",
    "IsByteLength",
    "IsCreditCard",
    "IsCurrency",
    "IsEmail",
    "IsFQDN",
    "IsHexColor",
    "IsHexadecimal",
    "IsIP",
    "IsISBN",
    "IsISO8601",
    "IsJSON",
    "IsLowercase",
    "IsMobilePhone",
    "IsMongoId",
    "IsMultibyte",
    "IsNumberString",
    "IsPhoneNumber",
    "IsPostalCode",
    "IsSurrogatePair",
    "IsUrl",
    "IsUUID",
    "IsUppercase",
    "Length",
    "MinLength",
    "MaxLength",
    "Matches",
    "ArrayContains",
    "ArrayNotContains",
    "ArrayNotEmpty",
    "ArrayMinSize",
    "ArrayMaxSize",
    "ArrayUnique",
    "ValidateNested",
    "ValidateIf",
    "Allow",
    "Validate",
];

fn ts_or_js(language: Language) -> bool {
    matches!(language, Language::TypeScript | Language::JavaScript)
}

// ─────────────────────────────────────────────────────────────────────────
// Zod
// ─────────────────────────────────────────────────────────────────────────

fn zod_object_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?:export\s+(?:default\s+)?)?(?:const|let|var)\s+(\w+)\s*=\s*z\.object\s*\(\s*\{([\s\S]*?)\}\s*\)",
        )
        .unwrap()
    })
}
fn zod_field_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\w+)\s*:\s*z\.(\w+)\s*\(([^)]*)\)([.\w()]*)").unwrap())
}

pub fn extract_zod(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    let mut routes = Vec::new();
    for cap in zod_object_re().captures_iter(source) {
        let name = cap[1].to_string();
        let body = &cap[2];
        let mut fields = Vec::new();
        for field in zod_field_re().captures_iter(body) {
            let field_name = &field[1];
            let base_type = &field[2];
            let chain = field.get(4).map(|m| m.as_str()).unwrap_or("");
            let mut ty = base_type.to_string();
            if chain.contains(".optional()") {
                ty.push('?');
            }
            if chain.contains(".nullable()") {
                ty.push_str(" | null");
            }
            fields.push(json!({ "name": field_name, "type": ty }));
        }
        routes.push(WebRoute {
            method: "SCHEMA".into(),
            uri: format!("zod:{name}"),
            metadata: Some(json!({ "fields": fields })),
            ..Default::default()
        });
    }
    if routes.is_empty() {
        return FileExtraction::default();
    }
    FileExtraction {
        framework_role: Some("zod_schema".into()),
        routes,
        ..Default::default()
    }
}

// ─────────────────────────────────────────────────────────────────────────
// class-validator
// ─────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Decorator {
    name: String,
}

#[derive(Debug, Clone)]
struct ValidatedField {
    name: String,
    optional: bool,
    ty: Option<String>,
    decorators: Vec<String>,
}

#[derive(Debug, Clone)]
struct ValidatedClass {
    name: String,
    fields: Vec<ValidatedField>,
    nested_types: Vec<String>,
}

fn is_validator(name: &str) -> bool {
    VALIDATOR_DECORATORS.contains(&name)
}

fn extract_class_body(source: &str, class_start: usize) -> Option<String> {
    let open = source.get(class_start..)?.find('{')? + class_start;
    let bytes = source.as_bytes();
    let mut depth = 0i32;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(source[open + 1..i].to_string());
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    i
}

fn read_decorator_run(body: &str, start: usize) -> (Vec<Decorator>, usize) {
    let bytes = body.as_bytes();
    let mut decorators = Vec::new();
    let mut i = start;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'@' {
            break;
        }
        let name_start = i + 1;
        let mut j = name_start;
        while j < bytes.len() && is_ident_char(bytes[j]) {
            j += 1;
        }
        let name = &body[name_start..j];
        if name.is_empty() {
            break;
        }
        let mut k = j;
        while k < bytes.len() && (bytes[k] as char).is_whitespace() {
            k += 1;
        }
        if k < bytes.len() && bytes[k] == b'(' {
            let mut depth = 0i32;
            while k < bytes.len() {
                match bytes[k] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            k += 1;
                            break;
                        }
                    }
                    b'"' | b'\'' | b'`' => {
                        k = skip_string(bytes, k);
                        continue;
                    }
                    _ => {}
                }
                k += 1;
            }
        }
        decorators.push(Decorator {
            name: name.to_string(),
        });
        i = k;
    }
    (decorators, i)
}

struct PropertyDecl {
    name: String,
    optional: bool,
    ty: Option<String>,
    end: usize,
}

fn read_property_decl(body: &str, pos: usize) -> Option<PropertyDecl> {
    let bytes = body.as_bytes();
    let mut i = pos;
    let modifiers = [
        "public",
        "private",
        "protected",
        "readonly",
        "declare",
        "static",
    ];
    loop {
        let rest = &body[i..];
        let mut consumed = false;
        for m in modifiers {
            if rest.starts_with(m) {
                let after = i + m.len();
                if body
                    .get(after..)
                    .map(|s| s.chars().next().map(|c| c.is_whitespace()).unwrap_or(false))
                    .unwrap_or(false)
                {
                    i = after;
                    while i < bytes.len() && (bytes[i] as char).is_whitespace() {
                        i += 1;
                    }
                    consumed = true;
                    break;
                }
            }
        }
        if !consumed {
            break;
        }
    }
    if i >= bytes.len() || !is_ident_start(bytes[i]) {
        return None;
    }
    let name_start = i;
    i += 1;
    while i < bytes.len() && is_ident_char(bytes[i]) {
        i += 1;
    }
    let name = body[name_start..i].to_string();
    let mut optional = false;
    if i < bytes.len() && bytes[i] == b'?' {
        optional = true;
        i += 1;
    }
    let mut ty = None;
    if i < bytes.len() && bytes[i] == b':' {
        i += 1;
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        let type_start = i;
        let mut angle = 0i32;
        let mut paren = 0i32;
        while i < bytes.len() {
            let ch = bytes[i];
            if ch == b'<' {
                angle += 1;
            } else if ch == b'>' && angle > 0 {
                angle -= 1;
            } else if ch == b'(' {
                paren += 1;
            } else if ch == b')' && paren > 0 {
                paren -= 1;
            } else if angle == 0
                && paren == 0
                && (ch == b';' || ch == b'=' || ch == b'\n' || ch == b'}')
            {
                break;
            }
            i += 1;
        }
        let t = body[type_start..i].trim().to_string();
        if !t.is_empty() {
            ty = Some(t);
        }
    }
    let term = bytes.get(i).copied();
    if term == Some(b'(')
        || (ty.is_none() && !matches!(term, Some(b';') | Some(b'=') | Some(b'\n') | Some(b'}')))
    {
        return None;
    }
    if matches!(term, Some(b';') | Some(b'=') | Some(b'\n')) {
        i += 1;
    }
    Some(PropertyDecl {
        name,
        optional,
        ty,
        end: i,
    })
}

fn strip_nested_blocks(body: &str) -> String {
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut i = 0usize;
    let mut paren_depth = 0i32;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'"' || ch == b'\'' || ch == b'`' {
            let end = skip_string(bytes, i);
            out.push_str(&body[i..end]);
            i = end;
            continue;
        }
        if ch == b'(' {
            paren_depth += 1;
            out.push('(');
            i += 1;
            continue;
        }
        if ch == b')' {
            if paren_depth > 0 {
                paren_depth -= 1;
            }
            out.push(')');
            i += 1;
            continue;
        }
        if ch == b'{' && paren_depth == 0 {
            let mut depth = 1i32;
            i += 1;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'"' | b'\'' | b'`' => {
                        i = skip_string(bytes, i);
                    }
                    b'{' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' => {
                        depth -= 1;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            continue;
        }
        let c = body[i..].chars().next().unwrap_or('\u{FFFD}');
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn extract_fields_from_body(body: &str) -> Vec<ValidatedField> {
    let body = strip_nested_blocks(body);
    let bytes = body.as_bytes();
    let mut fields = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] != b'@' {
            match body[i..].find('@') {
                Some(rel) => {
                    i += rel;
                    continue;
                }
                None => break,
            }
        }
        let (decorators, end) = read_decorator_run(&body, i);
        i = end;
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        let decorators: Vec<Decorator> = decorators
            .into_iter()
            .filter(|d| is_validator(&d.name))
            .collect();
        if decorators.is_empty() {
            continue;
        }
        let Some(prop) = read_property_decl(&body, i) else {
            continue;
        };
        fields.push(ValidatedField {
            optional: prop.optional || decorators.iter().any(|d| d.name == "IsOptional"),
            name: prop.name,
            ty: prop.ty,
            decorators: decorators.into_iter().map(|d| d.name).collect(),
        });
        i = prop.end;
    }
    fields
}

fn extract_nested_types(body: &str) -> Vec<String> {
    let re = Regex::new(r"@Type\s*\(\s*\(\)\s*=>\s*(\w+)").unwrap();
    let mut out: Vec<String> = Vec::new();
    for cap in re.captures_iter(body) {
        let name = cap[1].to_string();
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

fn extract_validated_classes(source: &str) -> Vec<ValidatedClass> {
    let source = trace_parse::integrations::web::scan::strip_js_comments(source);
    let re = Regex::new(r"(?:^|[^.\w])(?:export\s+(?:default\s+)?)?(?:abstract\s+)?class\s+(\w+)")
        .unwrap();
    let mut result = Vec::new();
    for cap in re.captures_iter(&source) {
        let whole = cap.get(0).unwrap();
        let class_name = cap[1].to_string();
        // TS passes `m.index` (start of match); the class keyword may be a bit
        // later, but `extractClassBody` looks for the next `{` after that.
        let Some(body) = extract_class_body(&source, whole.start()) else {
            continue;
        };
        let fields = extract_fields_from_body(&body);
        if fields.is_empty() {
            continue;
        }
        let nested_types = extract_nested_types(&body);
        result.push(ValidatedClass {
            name: class_name,
            fields,
            nested_types,
        });
    }
    result
}

fn class_validator_precheck(source: &str) -> bool {
    static PRE_RE: OnceLock<Regex> = OnceLock::new();
    source.contains("class-validator")
        || PRE_RE
            .get_or_init(|| Regex::new(r"@(?:Is|Min|Max|Length|Matches|Validate)").unwrap())
            .is_match(source)
}

pub fn extract_class_validator(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) || !class_validator_precheck(source) {
        return FileExtraction::default();
    }
    let classes = extract_validated_classes(source);
    if classes.is_empty() {
        return FileExtraction::default();
    }
    let routes: Vec<WebRoute> = classes
        .iter()
        .map(|cls| {
            let fields: Vec<Value> = cls
                .fields
                .iter()
                .map(|f| {
                    json!({
                        "name": f.name,
                        "type": f.ty,
                        "optional": f.optional,
                        "validators": f.decorators,
                    })
                })
                .collect();
            WebRoute {
                method: "DTO".into(),
                uri: format!("class-validator:{}", cls.name),
                metadata: Some(json!({
                    "fields": fields,
                    "nestedTypes": cls.nested_types,
                })),
                ..Default::default()
            }
        })
        .collect();
    FileExtraction {
        framework_role: Some("class_validator_dto".into()),
        routes,
        ..Default::default()
    }
}

pub fn resolve_class_validator(ctx: &ResolveCtx) -> Vec<WebEdge> {
    resolve_class_validator_scoped(ctx, None, None)
}

pub(crate) fn resolve_class_validator_scoped(
    ctx: &ResolveCtx,
    cross_scope: Option<&HashSet<i64>>,
    field_scope: Option<&HashSet<i64>>,
) -> Vec<WebEdge> {
    let mut edges = Vec::new();

    let ts_js_ids: Vec<i64> = ctx
        .files
        .iter()
        .filter(|f| {
            matches!(
                f.language.as_deref(),
                Some("typescript") | Some("javascript")
            )
        })
        .map(|f| f.id)
        .collect();
    ctx.preload_symbols(&ts_js_ids);

    // name → all matching class symbols across all TS/JS files.
    let mut classes_by_name: std::collections::HashMap<String, Vec<trace_core::SymbolRow>> =
        std::collections::HashMap::new();
    for file in ctx.files {
        if !matches!(
            file.language.as_deref(),
            Some("typescript") | Some("javascript")
        ) {
            continue;
        }
        for sym in ctx.symbols_for(file.id).iter() {
            if sym.kind == "class" {
                classes_by_name
                    .entry(sym.name.clone())
                    .or_default()
                    .push(sym.clone());
            }
        }
    }

    for file in ctx.files {
        if !matches!(
            file.language.as_deref(),
            Some("typescript") | Some("javascript")
        ) {
            continue;
        }
        let in_cross = cross_scope.map(|s| s.contains(&file.id)).unwrap_or(true);
        let in_field = field_scope.map(|s| s.contains(&file.id)).unwrap_or(true);
        if !in_cross && !in_field {
            continue;
        }
        let Some(source) = ctx.read_source(&file.path) else {
            continue;
        };
        let source = source.as_str();
        if !class_validator_precheck(source) {
            continue;
        }
        let classes = extract_validated_classes(source);
        if classes.is_empty() {
            continue;
        }
        let file_symbols = ctx.symbols_for(file.id);
        let mut owner_by_name: std::collections::HashMap<String, trace_core::SymbolRow> =
            std::collections::HashMap::new();
        for sym in file_symbols.iter() {
            if sym.kind == "class" {
                owner_by_name.insert(sym.name.clone(), sym.clone());
            }
        }
        for cls in &classes {
            let Some(owner) = owner_by_name.get(&cls.name) else {
                continue;
            };
            if in_cross {
                for nested in &cls.nested_types {
                    let Some(targets) = classes_by_name.get(nested) else {
                        continue;
                    };
                    if targets.is_empty() {
                        continue;
                    }
                    for target in targets {
                        let mut meta = serde_json::Map::new();
                        meta.insert("via".into(), json!("ValidateNested+Type"));
                        if targets.len() > 1 {
                            meta.insert("ambiguous".into(), json!(targets.len()));
                        }
                        edges.push(
                            WebEdge::new(
                                Endpoint::SymbolId(owner.symbol_id.clone()),
                                Some(Endpoint::SymbolId(target.symbol_id.clone())),
                                "class_validator_nested",
                            )
                            .with_tier("ast_inferred")
                            .with_metadata(Value::Object(meta)),
                        );
                    }
                }
            }
            if in_field && !cls.fields.is_empty() {
                let fields: Vec<Value> = cls
                    .fields
                    .iter()
                    .map(|f| {
                        json!({
                            "name": f.name,
                            "optional": f.optional,
                            "type": f.ty,
                            "validators": f.decorators,
                        })
                    })
                    .collect();
                edges.push(
                    WebEdge::new(
                        Endpoint::SymbolId(owner.symbol_id.clone()),
                        Some(Endpoint::SymbolId(owner.symbol_id.clone())),
                        "class_validator_field",
                    )
                    .with_tier("ast_inferred")
                    .with_metadata(json!({ "fields": fields })),
                );
            }
        }
    }
    edges
}

// Keep unused HashSet import meaningful for future nested dedupe.
#[allow(dead_code)]
fn _dedup_set() -> HashSet<String> {
    HashSet::new()
}
