// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Dart language plugin (tree-sitter-dart).
//!
//! Mirrors `src/indexer/plugins/language/dart/{index,dart-members,dart-edges}.ts`
//! against the tree-sitter-dart 0.3.0 grammar shipped as a Rust crate:
//! - top-level classes/mixins/extensions/extension types/enums/typedefs
//! - functions, getters/setters, top-level `const`/`final`/`var` declarations
//! - class/mixin/extension/enum members (methods, getters/setters, fields,
//!   constructors, factories)
//! - `import`/`export`/`part`/`part of` URI directives → imports
//!
//! The crate grammar nests class members under `member_declaration >
//! method_declaration/declaration` and represents top-level variables as
//! `top_level_variable_declaration`; both shapes are handled here.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

use crate::util;
use crate::LanguagePlugin;

/// Tree-sitter plugin for Dart (`.dart`).
pub struct DartPlugin;

impl LanguagePlugin for DartPlugin {
    fn name(&self) -> &'static str {
        "dart"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Dart]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_dart::LANGUAGE.into();
        let tree = util::parse_tree(language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;

        let mut ex = Extractor {
            path,
            source,
            symbols: Vec::new(),
            imports: Vec::new(),
        };
        let root = tree.root_node();
        ex.walk_top_level(root);

        Ok(ParsedFile {
            symbols: ex.symbols,
            calls: Vec::new(),
            imports: ex.imports,
        })
    }
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

fn make_symbol_id(path: &str, name: &str, kind: &str, parent: Option<&str>) -> String {
    match parent {
        Some(parent) => format!("{path}::{parent}.{name}#{kind}"),
        None => format!("{path}::{name}#{kind}"),
    }
}

fn meta_to_option(map: Map<String, Value>) -> Option<Value> {
    if map.is_empty() {
        None
    } else {
        Some(Value::Object(map))
    }
}

/// Skip leading Dart annotations (`@Name`, `@qualified.Name(...)`) so the
/// modifier prefix check sees the declaration's `static`/`const` keywords.
fn skip_leading_annotations(text: &str) -> &str {
    let mut rest = text.trim_start();
    while rest.starts_with('@') {
        let bytes = rest.as_bytes();
        let mut i = 1;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'('
            && bytes[i] != b'@'
        {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'(' {
            i += 1;
            let mut depth = 1usize;
            let mut quote: Option<u8> = None;
            while i < bytes.len() && depth > 0 {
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
                    b'\'' | b'"' => {
                        quote = Some(b);
                        i += 1;
                    }
                    b'(' => {
                        depth += 1;
                        i += 1;
                    }
                    b')' => {
                        depth -= 1;
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
        }
        rest = rest[i..].trim_start();
    }
    rest
}

/// True when the declaration's modifier prefix starts with `const`
/// (optionally after leading annotations and `static`). Anchoring at the
/// prefix avoids classifying a `final` variable whose initializer contains a
/// `const` constructor call.
fn declares_const(text: &str) -> bool {
    let mut rest = skip_leading_annotations(text);
    if let Some(after_static) = rest.strip_prefix("static") {
        if !after_static.starts_with(char::is_whitespace) {
            return false;
        }
        rest = after_static.trim_start();
    }
    match rest.strip_prefix("const") {
        Some(after_const) => after_const.starts_with(char::is_whitespace),
        None => false,
    }
}

fn first_line_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let line = text.lines().next().unwrap_or("").trim();
    (!line.is_empty()).then(|| line.to_string())
}

/// Top-level `extractSignature`: first line trimmed.
fn node_signature(node: Node, source: &str) -> Option<String> {
    first_line_signature(node, source)
}

/// Member `extractSignature` from `dart-members.ts`: text before `{`, first
/// line trimmed and truncated to 120 chars.
fn member_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let body_split = text.split('{').next().unwrap_or(text);
    let line = body_split.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        None
    } else {
        Some(util::truncate_chars(line, 120))
    }
}

/// `text.split('\n')[0].trim().slice(0, 120)` used for variables.
fn variable_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let line = text.trim_start().lines().next().unwrap_or("").trim();
    if line.is_empty() {
        None
    } else {
        Some(util::truncate_chars(line, 120))
    }
}

fn get_node_name(node: Node, source: &str) -> Option<String> {
    if let Some(name) = node.child_by_field_name("name") {
        let text = util::node_text(name, source).trim();
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "identifier" || child.kind() == "type_identifier" {
                    let text = util::node_text(child, source).trim();
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
            }
        }
    }
    if let Some(sig) = node.child_by_field_name("signature") {
        if let Some(name) = get_node_name(sig, source) {
            return Some(name);
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if matches!(
                    child.kind(),
                    "function_signature"
                        | "getter_signature"
                        | "setter_signature"
                        | "constructor_signature"
                        | "factory_constructor_signature"
                        | "extension_type_name"
                ) {
                    if let Some(name) = get_node_name(child, source) {
                        return Some(name);
                    }
                }
            }
        }
    }
    None
}

fn getter_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"get\s+([A-Za-z0-9_]+)").expect("dart getter regex"))
}

fn setter_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"set\s+([A-Za-z0-9_]+)").expect("dart setter regex"))
}

fn uri_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"['"]([^'"]+)['"]"#).expect("dart uri regex"))
}

fn find_child<'tree>(node: Node<'tree>, kinds: &[&str]) -> Option<Node<'tree>> {
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if kinds.contains(&child.kind()) {
                    return Some(child);
                }
            }
        }
    }
    None
}

fn extract_uri(node: Node, source: &str) -> Option<String> {
    for target in ["configurable_uri", "uri", "string_literal"] {
        fn find_uri_node<'tree>(n: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
            if n.kind() == kind {
                return Some(n);
            }
            {
                let mut cursor = n.walk();
                for c in n.named_children(&mut cursor) {
                    {
                        if let Some(found) = find_uri_node(c, kind) {
                            return Some(found);
                        }
                    }
                }
            }
            None
        }
        if let Some(n) = find_uri_node(node, target) {
            if let Some(caps) = uri_re().captures(util::node_text(n, source)) {
                if let Some(m) = caps.get(1) {
                    return Some(m.as_str().to_string());
                }
            }
        }
    }
    uri_re()
        .captures(util::node_text(node, source))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

impl Extractor<'_> {
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        span_node: Node,
        name: &str,
        kind: &str,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
        signature: Option<String>,
        metadata: Option<Value>,
    ) {
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            None,
            parent_index,
            signature,
            span_node.start_byte(),
            span_node.end_byte(),
            span_node.start_position().row as i64 + 1,
            span_node.end_position().row as i64 + 1,
        );
        sym.symbol_id = make_symbol_id(self.path, name, kind, parent_name);
        sym.metadata = metadata;
        self.symbols.push(sym);
    }

    fn walk_top_level(&mut self, root: Node) {
        {
            let mut cursor = root.walk();
            for node in root.named_children(&mut cursor) {
                match node.kind() {
                    "import_or_export" | "part_directive" | "part_of_directive" => {
                        self.extract_directive(node)
                    }
                    "class_declaration" => self.extract_class(node),
                    "mixin_declaration" => self.extract_mixin(node),
                    "extension_declaration" => self.extract_extension(node, "extension", "class"),
                    "extension_type_declaration" => self.extract_extension_type(node),
                    "enum_declaration" => self.extract_enum(node),
                    "type_alias" => self.extract_typedef(node),
                    "function_declaration" => self.extract_top_level_function(node),
                    "getter_declaration" => self.extract_top_level_getter(node),
                    "setter_declaration" => self.extract_top_level_setter(node),
                    "top_level_variable_declaration" => self.extract_top_level_variable(node),
                    _ => {}
                }
            }
        }
    }

    fn extract_directive(&mut self, node: Node) {
        if let Some(uri) = extract_uri(node, self.source) {
            self.imports.push(ImportRef {
                specifier: uri,
                line: node.start_position().row as i64 + 1,
            });
        }
    }

    fn class_modifiers(&self, node: Node) -> Vec<String> {
        let mut mods = Vec::new();
        {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.is_named() {
                    continue;
                }
                let text = child.kind();
                match text {
                    "abstract" | "sealed" | "base" | "final" | "mixin" | "interface" => {
                        mods.push(text.to_string())
                    }
                    "class" => break,
                    _ => {}
                }
            }
        }
        mods
    }

    fn extract_class(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let mut meta = Map::new();
        let mods = self.class_modifiers(node);
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        if let Some(superclass) = node.child_by_field_name("superclass") {
            let text = util::node_text(superclass, self.source);
            let trimmed = text.trim().strip_prefix("extends").unwrap_or(text).trim();
            let super_name = trimmed
                .split(|c: char| c.is_whitespace() || c == '<' || c == '{')
                .next()
                .unwrap_or("");
            if !super_name.is_empty() {
                meta.insert("extends".into(), json!(super_name));
            }
        }
        if let Some(interfaces) = node.child_by_field_name("interfaces") {
            let text = util::node_text(interfaces, self.source);
            let trimmed = text
                .trim()
                .strip_prefix("implements")
                .unwrap_or(text)
                .trim();
            let impls: Vec<&str> = trimmed
                .split(',')
                .map(|s| {
                    s.trim()
                        .split(|c: char| c.is_whitespace() || c == '<')
                        .next()
                        .unwrap_or("")
                })
                .filter(|s| !s.is_empty())
                .collect();
            if !impls.is_empty() {
                meta.insert("implements".into(), json!(impls));
            }
        }
        if let Some(mixins) = self.extract_mixins(node) {
            meta.insert("mixins".into(), json!(mixins));
        }

        let signature = node_signature(node, self.source);
        let idx = self.symbols.len();
        self.push(
            node,
            &name,
            "class",
            None,
            None,
            signature,
            meta_to_option(meta),
        );
        if let Some(body) = node
            .child_by_field_name("body")
            .or_else(|| find_child(node, &["class_body"]))
        {
            self.extract_members(body, &name, idx);
        }
    }

    fn extract_mixins(&self, node: Node) -> Option<Vec<String>> {
        let header = util::node_text(node, self.source)
            .split('{')
            .next()
            .unwrap_or("")
            .to_string();
        if let Some(with_pos) = header.find(" with ") {
            let rest = &header[with_pos + " with ".len()..];
            let rest = rest.split(" implements ").next().unwrap_or(rest).trim();
            let items: Vec<String> = rest
                .split(',')
                .map(|s| {
                    s.trim()
                        .split(|c: char| c.is_whitespace() || c == '<')
                        .next()
                        .unwrap_or("")
                        .to_string()
                })
                .filter(|s| !s.is_empty())
                .collect();
            if !items.is_empty() {
                return Some(items);
            }
        }
        None
    }

    fn extract_mixin(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let mut meta = Map::new();
        meta.insert("dartKind".into(), json!("mixin"));
        let mut bases: Vec<String> = Vec::new();
        let mut after_on = false;
        {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if !child.is_named() {
                    let text = child.kind();
                    if text == "on" {
                        after_on = true;
                    } else if text == "mixin" {
                        after_on = false;
                    }
                    continue;
                }
                if after_on {
                    if child.kind() == "interfaces" {
                        after_on = false;
                        continue;
                    }
                    if child.kind() == "type" || child.kind() == "type_identifier" {
                        let text = util::node_text(child, self.source);
                        let base = text
                            .trim()
                            .split(|c: char| c.is_whitespace() || c == '<')
                            .next()
                            .unwrap_or("");
                        if !base.is_empty() {
                            bases.push(base.to_string());
                        }
                    }
                }
            }
        }
        if !bases.is_empty() {
            meta.insert("on".into(), json!(bases));
        }
        let signature = node_signature(node, self.source);
        let idx = self.symbols.len();
        self.push(
            node,
            &name,
            "trait",
            None,
            None,
            signature,
            Some(Value::Object(meta)),
        );
        if let Some(body) = node
            .child_by_field_name("body")
            .or_else(|| find_child(node, &["class_body", "mixin_body"]))
        {
            self.extract_members(body, &name, idx);
        }
    }

    fn extract_extension(&mut self, node: Node, dart_kind: &str, kind: &str) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let mut meta = Map::new();
        meta.insert("dartKind".into(), json!(dart_kind));
        let mut on_type: Option<String> = None;
        let mut after_on = false;
        {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if !child.is_named() {
                    if child.kind() == "on" {
                        after_on = true;
                    }
                    continue;
                }
                if after_on {
                    let text = util::node_text(child, self.source);
                    if child.kind() == "type"
                        || child.kind() == "type_identifier"
                        || child.kind() == "on_type"
                    {
                        on_type = Some(text.trim().to_string());
                        break;
                    }
                }
            }
        }
        if on_type.is_none() {
            if let Some(t) = find_child(node, &["type", "type_identifier", "on_type"]) {
                on_type = Some(util::node_text(t, self.source).trim().to_string());
            }
        }
        if let Some(on) = on_type.filter(|s| !s.is_empty()) {
            meta.insert("on".into(), json!(on));
        }
        let signature = node_signature(node, self.source);
        let idx = self.symbols.len();
        self.push(
            node,
            &name,
            kind,
            None,
            None,
            signature,
            Some(Value::Object(meta)),
        );
        if let Some(body) = node
            .child_by_field_name("body")
            .or_else(|| find_child(node, &["extension_body", "class_body"]))
        {
            self.extract_members(body, &name, idx);
        }
    }

    fn extract_extension_type(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let meta = json!({ "dartKind": "extension_type" });
        let signature = node_signature(node, self.source);
        let idx = self.symbols.len();
        self.push(node, &name, "class", None, None, signature, Some(meta));
        if let Some(body) = node
            .child_by_field_name("body")
            .or_else(|| find_child(node, &["extension_body", "class_body"]))
        {
            self.extract_members(body, &name, idx);
        }
    }

    fn extract_enum(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let signature = node_signature(node, self.source);
        let idx = self.symbols.len();
        self.push(node, &name, "enum", None, None, signature, None);
        if let Some(body) = node
            .child_by_field_name("body")
            .or_else(|| find_child(node, &["enum_body"]))
        {
            {
                let mut cursor = body.walk();
                for child in body.named_children(&mut cursor) {
                    if child.kind() != "enum_entry" {
                        continue;
                    }
                    let case_name = get_node_name(child, self.source).or_else(|| {
                        let mut cur = child.walk();
                        for c in child.named_children(&mut cur) {
                            if c.kind() == "identifier" {
                                return Some(util::node_text(c, self.source).to_string());
                            }
                        }
                        None
                    });
                    if let Some(case_name) = case_name {
                        self.push(
                            child,
                            &case_name,
                            "enum_case",
                            Some(&name),
                            Some(idx),
                            None,
                            None,
                        );
                    }
                }
            }
            self.extract_members(body, &name, idx);
        }
    }

    fn extract_typedef(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let signature = node_signature(node, self.source);
        self.push(node, &name, "type", None, None, signature, None);
    }

    fn extract_top_level_function(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let text = util::node_text(node, self.source).trim_start();
        let mut meta = Map::new();
        if text.starts_with("async") || text.contains(" async ") {
            meta.insert("async".into(), json!(true));
        }
        let signature = node_signature(node, self.source);
        self.push(
            node,
            &name,
            "function",
            None,
            None,
            signature,
            meta_to_option(meta),
        );
    }

    fn extract_top_level_getter(&mut self, node: Node) {
        let name = get_node_name(node, self.source).or_else(|| {
            getter_re()
                .captures(util::node_text(node, self.source))
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_string())
        });
        let Some(name) = name else { return };
        let signature = node_signature(node, self.source);
        self.push(
            node,
            &name,
            "property",
            None,
            None,
            signature,
            Some(json!({ "dartKind": "getter" })),
        );
    }

    fn extract_top_level_setter(&mut self, node: Node) {
        let name = get_node_name(node, self.source).or_else(|| {
            setter_re()
                .captures(util::node_text(node, self.source))
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().to_string())
        });
        let Some(name) = name else { return };
        let signature = node_signature(node, self.source);
        self.push(
            node,
            &name,
            "property",
            None,
            None,
            signature,
            Some(json!({ "dartKind": "setter" })),
        );
    }

    fn extract_top_level_variable(&mut self, node: Node) {
        let text = util::node_text(node, self.source).trim_start();
        let is_const = declares_const(text);
        let kind = if is_const { "constant" } else { "variable" };
        let signature = variable_signature(node, self.source);
        for name in variable_names(node, self.source) {
            self.push(node, &name, kind, None, None, signature.clone(), None);
        }
    }

    // ── Class / container members ────────────────────────────────────────

    fn extract_members(&mut self, container: Node, parent_name: &str, parent_idx: usize) {
        {
            let mut cursor = container.walk();
            for child in container.named_children(&mut cursor) {
                match child.kind() {
                    "member_declaration" => {
                        let mut cursor = child.walk();
                        for inner in child.named_children(&mut cursor) {
                            match inner.kind() {
                                "method_declaration" => {
                                    self.extract_method_declaration(inner, parent_name, parent_idx)
                                }
                                "declaration" => {
                                    self.extract_declaration(inner, parent_name, parent_idx)
                                }
                                _ => {}
                            }
                        }
                    }
                    "method_declaration" => {
                        self.extract_method_declaration(child, parent_name, parent_idx)
                    }
                    "declaration" => self.extract_declaration(child, parent_name, parent_idx),
                    "method_signature" => {
                        self.dispatch_signature(child, child, parent_name, parent_idx)
                    }
                    "static_final_declaration_list" | "initialized_identifier_list" => {
                        self.extract_variable_list(child, parent_name, parent_idx)
                    }
                    "function_signature"
                    | "getter_signature"
                    | "setter_signature"
                    | "constructor_signature"
                    | "factory_constructor_signature" => {
                        self.dispatch_signature(child, child, parent_name, parent_idx)
                    }
                    _ => {}
                }
            }
        }
    }

    fn extract_method_declaration(&mut self, node: Node, parent_name: &str, parent_idx: usize) {
        let sig = node
            .child_by_field_name("signature")
            .or_else(|| find_child(node, &["method_signature"]));
        if let Some(sig) = sig {
            self.dispatch_signature(sig, node, parent_name, parent_idx);
        }
    }

    fn extract_declaration(&mut self, node: Node, parent_name: &str, parent_idx: usize) {
        let text = util::node_text(node, self.source).trim_start();
        let looks_like_variable = text.starts_with("const ")
            || text.starts_with("final ")
            || text.starts_with("var ")
            || text.starts_with("late ")
            || text.starts_with("static ")
            || text.starts_with("external ")
            || text.starts_with('@');
        if looks_like_variable {
            self.extract_member_variable(node, parent_name, parent_idx);
            return;
        }
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "method_signature" => {
                        self.dispatch_signature(child, node, parent_name, parent_idx)
                    }
                    "function_signature"
                    | "getter_signature"
                    | "setter_signature"
                    | "constructor_signature"
                    | "factory_constructor_signature"
                    | "redirecting_factory_constructor_signature"
                    | "constant_constructor_signature" => {
                        self.dispatch_signature(child, node, parent_name, parent_idx)
                    }
                    "static_final_declaration_list" | "initialized_identifier_list" => {
                        self.extract_variable_list(child, parent_name, parent_idx)
                    }
                    "method_declaration" => {
                        self.extract_method_declaration(child, parent_name, parent_idx)
                    }
                    _ => {}
                }
            }
        }
    }

    /// Dispatch a signature node, using `enclosing` for spans / metadata /
    /// signatures (in the crate grammar `method_declaration` wraps the
    /// signature and its body).
    fn dispatch_signature(
        &mut self,
        sig: Node,
        enclosing: Node,
        parent_name: &str,
        parent_idx: usize,
    ) {
        let mut leaf = sig;
        if matches!(sig.kind(), "method_signature" | "declaration") {
            let mut found = None;
            {
                let mut cursor = sig.walk();
                for child in sig.named_children(&mut cursor) {
                    if matches!(
                        child.kind(),
                        "function_signature"
                            | "getter_signature"
                            | "setter_signature"
                            | "constructor_signature"
                            | "factory_constructor_signature"
                            | "redirecting_factory_constructor_signature"
                            | "constant_constructor_signature"
                            | "operator_signature"
                            | "primary_constructor_body_signature"
                    ) {
                        found = Some(child);
                        break;
                    }
                }
            }
            let Some(found) = found else { return };
            leaf = found;
        }

        let enclosing_text = util::node_text(enclosing, self.source);
        let text = enclosing_text.trim_start();
        match leaf.kind() {
            "getter_signature" => {
                let name = get_node_name(leaf, self.source)
                    .or_else(|| {
                        getter_re()
                            .captures(util::node_text(leaf, self.source))
                            .and_then(|c| c.get(1))
                            .map(|m| m.as_str().to_string())
                    })
                    .unwrap_or_default();
                if name.is_empty() {
                    return;
                }
                let signature = member_signature(enclosing, self.source);
                self.push(
                    enclosing,
                    &name,
                    "property",
                    Some(parent_name),
                    Some(parent_idx),
                    signature,
                    Some(json!({ "dartKind": "getter" })),
                );
            }
            "setter_signature" => {
                let name = get_node_name(leaf, self.source)
                    .or_else(|| {
                        setter_re()
                            .captures(util::node_text(leaf, self.source))
                            .and_then(|c| c.get(1))
                            .map(|m| m.as_str().to_string())
                    })
                    .unwrap_or_default();
                if name.is_empty() {
                    return;
                }
                let signature = member_signature(enclosing, self.source);
                self.push(
                    enclosing,
                    &name,
                    "property",
                    Some(parent_name),
                    Some(parent_idx),
                    signature,
                    Some(json!({ "dartKind": "setter" })),
                );
            }
            "constructor_signature" | "constant_constructor_signature" => {
                let name =
                    get_node_name(leaf, self.source).unwrap_or_else(|| parent_name.to_string());
                let signature = member_signature(enclosing, self.source);
                self.push(
                    enclosing,
                    &name,
                    "method",
                    Some(parent_name),
                    Some(parent_idx),
                    signature,
                    Some(json!({ "dartKind": "constructor" })),
                );
            }
            "factory_constructor_signature" | "redirecting_factory_constructor_signature" => {
                let name =
                    get_node_name(leaf, self.source).unwrap_or_else(|| parent_name.to_string());
                let signature = member_signature(enclosing, self.source);
                self.push(
                    enclosing,
                    &name,
                    "method",
                    Some(parent_name),
                    Some(parent_idx),
                    signature,
                    Some(json!({ "dartKind": "factory" })),
                );
            }
            _ => {
                let Some(name) = get_node_name(leaf, self.source) else {
                    return;
                };
                let mut meta = Map::new();
                if text.starts_with("static ") || text.contains(" static ") {
                    meta.insert("static".into(), json!(true));
                }
                if text.starts_with("abstract ") || text.contains(" abstract ") {
                    meta.insert("abstract".into(), json!(true));
                }
                if text.starts_with("override ") || text.contains("@override") {
                    meta.insert("override".into(), json!(true));
                }
                let signature = member_signature(enclosing, self.source);
                self.push(
                    enclosing,
                    &name,
                    "method",
                    Some(parent_name),
                    Some(parent_idx),
                    signature,
                    meta_to_option(meta),
                );
            }
        }
    }

    fn extract_member_variable(&mut self, node: Node, parent_name: &str, parent_idx: usize) {
        let text = util::node_text(node, self.source).trim_start();
        let is_const = declares_const(text);
        let kind = if is_const { "constant" } else { "property" };
        let signature = variable_signature(node, self.source);
        for name in variable_names(node, self.source) {
            self.push(
                node,
                &name,
                kind,
                Some(parent_name),
                Some(parent_idx),
                signature.clone(),
                None,
            );
        }
    }

    fn extract_variable_list(&mut self, list: Node, parent_name: &str, parent_idx: usize) {
        let mut names = Vec::new();
        {
            let mut cursor = list.walk();
            for inner in list.named_children(&mut cursor) {
                {
                    if let Some(name) = get_node_name(inner, self.source) {
                        names.push(name);
                    }
                }
            }
        }
        let is_const = util::node_text(list, self.source)
            .trim_start()
            .starts_with("const ");
        let kind = if is_const { "constant" } else { "property" };
        let signature = variable_signature(list, self.source);
        for name in names {
            self.push(
                list,
                &name,
                kind,
                Some(parent_name),
                Some(parent_idx),
                signature.clone(),
                None,
            );
        }
    }
}

/// Collect names declared by a variable declaration node or list.
fn variable_names(node: Node, source: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut visited: HashMap<usize, ()> = HashMap::new();
    fn collect(
        node: Node,
        source: &str,
        names: &mut Vec<String>,
        visited: &mut HashMap<usize, ()>,
    ) {
        let id = node.id();
        if visited.contains_key(&id) {
            return;
        }
        visited.insert(id, ());
        match node.kind() {
            "static_final_declaration" | "initialized_identifier" => {
                if let Some(name) = get_node_name(node, source) {
                    names.push(name);
                }
                return;
            }
            "static_final_declaration_list" | "initialized_identifier_list" => {
                {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        {
                            collect(child, source, names, visited);
                        }
                    }
                }
                return;
            }
            "identifier_list" => {
                {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        {
                            if child.kind() == "identifier" {
                                names.push(util::node_text(child, source).to_string());
                            }
                        }
                    }
                }
                return;
            }
            _ => {}
        }
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                {
                    if matches!(
                        child.kind(),
                        "static_final_declaration_list"
                            | "initialized_identifier_list"
                            | "static_final_declaration"
                            | "initialized_identifier"
                            | "identifier_list"
                    ) {
                        collect(child, source, names, visited);
                    }
                }
            }
        }
    }
    collect(node, source, &mut names, &mut visited);
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        DartPlugin.parse("lib/main.dart", src).unwrap()
    }

    #[test]
    fn extracts_top_level_declarations_and_imports() {
        let parsed = parse(
            "import 'package:flutter/material.dart';\n\
             import 'dart:async';\n\
             export 'src/a.dart' show Foo;\n\
             part 'src/b.dart';\n\
             part of 'src/c.dart';\n\
             abstract class BaseService {\n\
             \x20 void init();\n\
             }\n\
             class UserRepository {\n\
             \x20 void save() {}\n\
             }\n\
             mixin Printable {\n\
             \x20 void printInfo() {}\n\
             }\n\
             enum Color { red, green }\n\
             const maxItems = 100;\n\
             final String appName = 'MyApp';\n\
             void fetchData() async {}\n\
             Future<String> loadName() async {\n\
             \x20 return '';\n\
             }\n\
             String get name => _name;\n\
             typedef Callback = void Function(int x);\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        assert!(by_id("lib/main.dart::BaseService#class").is_some());
        let repo = by_id("lib/main.dart::UserRepository#class").expect("class");
        assert_eq!(repo.kind, "class");
        assert!(by_id("lib/main.dart::UserRepository.save#method").is_some());
        let mixin = by_id("lib/main.dart::Printable#trait").expect("mixin");
        assert_eq!(mixin.metadata.as_ref().unwrap()["dartKind"], "mixin");
        assert!(by_id("lib/main.dart::Printable.printInfo#method").is_some());

        let color = by_id("lib/main.dart::Color#enum").expect("enum");
        assert_eq!(color.kind, "enum");
        assert!(by_id("lib/main.dart::Color.red#enum_case").is_some());
        assert!(by_id("lib/main.dart::Color.green#enum_case").is_some());

        assert!(by_id("lib/main.dart::maxItems#constant").is_some());
        assert!(by_id("lib/main.dart::appName#variable").is_some());
        assert!(by_id("lib/main.dart::fetchData#function").is_some());
        assert!(by_id("lib/main.dart::loadName#function").is_some());
        let getter = by_id("lib/main.dart::name#property").expect("getter");
        assert_eq!(getter.metadata.as_ref().unwrap()["dartKind"], "getter");
        assert!(by_id("lib/main.dart::Callback#type").is_some());

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(
            specs,
            vec![
                "package:flutter/material.dart",
                "dart:async",
                "src/a.dart",
                "src/b.dart",
                "src/c.dart"
            ]
        );
    }

    #[test]
    fn annotated_const_declarations_are_constants() {
        let parsed = parse(
            "@Deprecated('x')\n\
             const level = 1;\n\
             class Box {\n\
             \x20 @Deprecated('y')\n\
             \x20 static const int level = 1;\n\
             \x20 @Deprecated('z')\n\
             \x20 static final instance = const Box._();\n\
             \x20 Box._();\n\
             }\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        assert!(by_id("lib/main.dart::level#constant").is_some());
        assert!(by_id("lib/main.dart::level#variable").is_none());
        assert!(by_id("lib/main.dart::Box.level#constant").is_some());
        assert!(by_id("lib/main.dart::Box.level#property").is_none());
        let instance = by_id("lib/main.dart::Box.instance#property").expect("final member");
        assert_eq!(instance.kind, "property");
    }

    #[test]
    fn const_initializers_do_not_mark_variables_constant() {
        let parsed = parse(
            "final cache = const Cache();\n\
             const maxItems = 10;\n\
             class Box {\n\
             \x20 static final instance = const Box._();\n\
             \x20 Box._();\n\
             }\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        let cache = by_id("lib/main.dart::cache#variable").expect("final cache");
        assert_eq!(cache.kind, "variable");
        assert!(by_id("lib/main.dart::maxItems#constant").is_some());
        let instance = by_id("lib/main.dart::Box.instance#property").expect("static final field");
        assert_eq!(instance.kind, "property");
        assert!(by_id("lib/main.dart::Box.instance#constant").is_none());
    }

    #[test]
    fn extracts_class_modifiers_inheritance_and_members() {
        let parsed = parse(
            "abstract class Base {\n\
             \x20 static const int max = 5;\n\
             \x20 final String name = 'x';\n\
             \x20 int get size => 0;\n\
             \x20 set size(int v) {}\n\
             \x20 void run() {}\n\
             \x20 factory Base.create() => Base._();\n\
             \x20 Base._();\n\
             }\n\
             class Child extends Base with Mixin implements Contract {\n\
             \x20 @override\n\
             \x20 void run() {}\n\
             }\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let base = by_id("lib/main.dart::Base#class").expect("abstract class");
        assert_eq!(
            base.metadata.as_ref().unwrap()["modifiers"],
            json!(["abstract"])
        );
        let max = by_id("lib/main.dart::Base.max#constant").expect("const member");
        assert_eq!(max.kind, "constant");
        assert_eq!(max.parent_index, Some(0));
        let name = by_id("lib/main.dart::Base.name#property").expect("final field");
        assert_eq!(name.kind, "property");
        let size_get = parsed
            .symbols
            .iter()
            .find(|s| {
                s.name == "size"
                    && s.metadata.as_ref().and_then(|m| m.get("dartKind")) == Some(&json!("getter"))
            })
            .expect("getter");
        assert_eq!(size_get.kind, "property");
        let run = by_id("lib/main.dart::Base.run#method").expect("method");
        assert_eq!(run.kind, "method");
        let factory = parsed
            .symbols
            .iter()
            .find(|s| {
                s.metadata.as_ref().and_then(|m| m.get("dartKind")) == Some(&json!("factory"))
            })
            .expect("factory");
        assert_eq!(factory.kind, "method");

        let child = by_id("lib/main.dart::Child#class").expect("child");
        assert_eq!(child.metadata.as_ref().unwrap()["extends"], "Base");
        assert_eq!(
            child.metadata.as_ref().unwrap()["implements"],
            json!(["Contract"])
        );
        assert_eq!(child.metadata.as_ref().unwrap()["mixins"], json!(["Mixin"]));
        let child_run = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "lib/main.dart::Child.run#method")
            .expect("override method");
        assert_eq!(child_run.metadata.as_ref().unwrap()["override"], true);
    }
}
