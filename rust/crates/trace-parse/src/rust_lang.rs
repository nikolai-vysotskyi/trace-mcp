// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Rust language plugin (tree-sitter).
//!
//! Mirrors `src/indexer/plugins/language/rust/index.ts` + `helpers.ts`
//! (the TS plugin is named `rust`; this module is `rust_lang` to avoid
//! shadowing the crate namespace it lives in):
//! - free functions, structs as `class` with `property` fields, enums
//!   with `enum_case` variants, traits with `method`s, inherent and
//!   trait `impl` methods/associated items, type aliases, `const` /
//!   `static`, inline and file modules as `namespace`, `macro_rules!`
//!   definitions as `function` with `rustKind: "macro"`;
//! - imports from `use` / `extern crate` / bodyless `mod foo;`
//!   (inline module bodies are walked minus `self::`/`super::` uses).
//!
//! The TS plugin emits no call sites; this port additionally records
//! name-based `call_expression` sites like the TypeScript/PHP Rust
//! plugins do.
//!
//! Note: like the TS plugin, extraction is flat — symbols inside inline
//! modules keep plain names/FQNs with no module prefix, and `impl`
//! methods are parented by type *name* (`path::Type::method#method`)
//! even when the type is declared in another file.

use serde_json::Value;

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::Node;

use crate::util;
use crate::LanguagePlugin;

const FUNCTION_KINDS: &[&str] = &["function", "method"];

/// Tree-sitter plugin for Rust (`.rs`).
pub struct RustPlugin;

impl LanguagePlugin for RustPlugin {
    fn name(&self) -> &'static str {
        "rust"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Rust]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: tree_sitter::Language = tree_sitter_rust::LANGUAGE.into();
        let tree = util::parse_tree(language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();

        let mut extractor = Extractor {
            path,
            source,
            symbols: Vec::new(),
            imports: Vec::new(),
        };
        extractor.walk_top_level(root);
        extractor.collect_imports(root, false);

        let symbol_index = util::EnclosingSymbolIndex::new(&extractor.symbols, FUNCTION_KINDS);
        let mut calls = Vec::new();
        walk_calls(root, source, &symbol_index, &mut calls);

        Ok(ParsedFile {
            symbols: extractor.symbols,
            calls,
            imports: extractor.imports,
        })
    }
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

impl<'a> Extractor<'a> {
    fn walk_top_level(&mut self, container: Node) {
        {
            let mut cursor = container.walk();
            for child in container.named_children(&mut cursor) {
                match child.kind() {
                    "function_item" => self.extract_function(child),
                    "struct_item" => self.extract_struct(child),
                    "enum_item" => self.extract_enum(child),
                    "trait_item" => self.extract_trait(child),
                    "impl_item" => self.extract_impl(child),
                    "type_item" => self.extract_type_alias(child),
                    "const_item" => self.extract_const(child),
                    "static_item" => self.extract_static(child),
                    "mod_item" => self.extract_mod(child),
                    "macro_definition" => self.extract_macro(child),
                    _ => {}
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        node: Node,
        name: &str,
        kind: &str,
        fqn: String,
        parent_index: Option<usize>,
        parent_name: Option<&str>,
        signature: Option<String>,
        metadata: Option<Value>,
    ) -> usize {
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            Some(fqn),
            parent_index,
            signature,
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        if let Some(parent) = parent_name {
            sym.symbol_id = trace_core::make_member_symbol_id(self.path, parent, name, kind);
        }
        sym.metadata = metadata;
        let idx = self.symbols.len();
        self.symbols.push(sym);
        idx
    }

    /// Index of an already-pushed symbol by id (for `impl` parenting when
    /// the type is declared in the same file).
    fn index_of(&self, symbol_id: &str) -> Option<usize> {
        self.symbols.iter().position(|s| s.symbol_id == symbol_id)
    }

    fn extract_function(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut meta: Vec<(&str, Value)> = Vec::new();
        if is_public(node) {
            meta.push(("exported", Value::from(1)));
        }
        if has_keyword(node, self.source, "async") {
            meta.push(("async", Value::Bool(true)));
        }
        if has_keyword(node, self.source, "unsafe") {
            meta.push(("unsafe", Value::Bool(true)));
        }
        self.push(
            node,
            &name,
            "function",
            name.clone(),
            None,
            None,
            Some(extract_signature(node, self.source)),
            meta_object(meta),
        );
    }

    fn extract_struct(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut meta: Vec<(&str, Value)> = vec![("rustKind", Value::String("struct".to_string()))];
        if is_public(node) {
            meta.push(("exported", Value::from(1)));
        }
        let idx = self.push(
            node,
            &name,
            "class",
            name.clone(),
            None,
            None,
            Some(format!("struct {name}")),
            meta_object(meta),
        );
        if let Some(body) = node.child_by_field_name("body") {
            if body.kind() == "field_declaration_list" {
                {
                    let mut cursor = body.walk();
                    for field in body.named_children(&mut cursor) {
                        if field.kind() != "field_declaration" {
                            continue;
                        }
                        let Some(field_name) = get_node_name(field, self.source) else {
                            continue;
                        };
                        let field_name = field_name.to_string();
                        let mut field_meta: Vec<(&str, Value)> = Vec::new();
                        if let Some(type_node) = field.child_by_field_name("type") {
                            field_meta.push((
                                "type",
                                Value::String(util::node_text(type_node, self.source).to_string()),
                            ));
                        }
                        if is_public(field) {
                            field_meta.push(("exported", Value::from(1)));
                        }
                        let fqn = format!("{name}::{field_name}");
                        self.push(
                            field,
                            &field_name,
                            "property",
                            fqn,
                            Some(idx),
                            Some(&name),
                            Some(util::node_text(field, self.source).trim().to_string()),
                            meta_object(field_meta),
                        );
                    }
                }
            }
        }
    }

    fn extract_enum(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut meta: Vec<(&str, Value)> = Vec::new();
        if is_public(node) {
            meta.push(("exported", Value::from(1)));
        }
        let idx = self.push(
            node,
            &name,
            "enum",
            name.clone(),
            None,
            None,
            Some(format!("enum {name}")),
            meta_object(meta),
        );
        if let Some(body) = node.child_by_field_name("body") {
            if body.kind() == "enum_variant_list" {
                {
                    let mut cursor = body.walk();
                    for variant in body.named_children(&mut cursor) {
                        if variant.kind() != "enum_variant" {
                            continue;
                        }
                        let Some(variant_name) = get_node_name(variant, self.source) else {
                            continue;
                        };
                        let variant_name = variant_name.to_string();
                        let fqn = format!("{name}::{variant_name}");
                        self.push(
                            variant,
                            &variant_name,
                            "enum_case",
                            fqn,
                            Some(idx),
                            Some(&name),
                            first_line_trimmed(variant, self.source),
                            None,
                        );
                    }
                }
            }
        }
    }

    fn extract_trait(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut meta: Vec<(&str, Value)> = Vec::new();
        if is_public(node) {
            meta.push(("exported", Value::from(1)));
        }
        if has_keyword(node, self.source, "unsafe") {
            meta.push(("unsafe", Value::Bool(true)));
        }
        let idx = self.push(
            node,
            &name,
            "trait",
            name.clone(),
            None,
            None,
            Some(extract_signature(node, self.source)),
            meta_object(meta),
        );
        if let Some(body) = node.child_by_field_name("body") {
            if body.kind() == "declaration_list" {
                self.extract_trait_items(body, &name, idx);
            }
        }
    }

    fn extract_trait_items(&mut self, body: Node, trait_name: &str, trait_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match child.kind() {
                    "function_signature_item" | "function_item" => {
                        let Some(name) = get_node_name(child, self.source) else {
                            continue;
                        };
                        let name = name.to_string();
                        let meta = if child.kind() == "function_signature_item" {
                            meta_object(vec![("abstract", Value::Bool(true))])
                        } else {
                            None
                        };
                        let fqn = format!("{trait_name}::{name}");
                        self.push(
                            child,
                            &name,
                            "method",
                            fqn,
                            Some(trait_index),
                            Some(trait_name),
                            Some(extract_signature(child, self.source)),
                            meta,
                        );
                    }
                    "associated_type" => {
                        let Some(name) = get_node_name(child, self.source) else {
                            continue;
                        };
                        let name = name.to_string();
                        let fqn = format!("{trait_name}::{name}");
                        self.push(
                            child,
                            &name,
                            "type",
                            fqn,
                            Some(trait_index),
                            Some(trait_name),
                            first_line_trimmed(child, self.source),
                            None,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn extract_impl(&mut self, node: Node) {
        let Some(type_node) = node.child_by_field_name("type") else {
            return;
        };
        // TS: strip generics with /<.*>$/ on the type text.
        let type_text = util::node_text(type_node, self.source);
        let type_name = match type_text.find('<') {
            Some(idx) if type_text.ends_with('>') => type_text[..idx].trim().to_string(),
            _ => type_text.trim().to_string(),
        };
        if type_name.is_empty() {
            return;
        }
        let type_symbol_id = trace_core::make_symbol_id(self.path, &type_name, "class");
        let parent_index = self.index_of(&type_symbol_id);
        let trait_name = node
            .child_by_field_name("trait")
            .map(|t| util::node_text(t, self.source).trim().to_string())
            .filter(|s| !s.is_empty());

        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        if body.kind() != "declaration_list" {
            return;
        }
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match child.kind() {
                    "function_item" => {
                        let Some(name) = get_node_name(child, self.source) else {
                            continue;
                        };
                        let name = name.to_string();
                        let mut meta: Vec<(&str, Value)> = Vec::new();
                        if is_public(child) {
                            meta.push(("exported", Value::from(1)));
                        }
                        if let Some(params) = child.child_by_field_name("parameters") {
                            {
                                let mut cursor = params.walk();
                                for param in params.named_children(&mut cursor) {
                                    {
                                        if param.kind() == "self_parameter" {
                                            meta.push((
                                                "receiver",
                                                Value::String(
                                                    util::node_text(param, self.source).to_string(),
                                                ),
                                            ));
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(trait_name) = &trait_name {
                            meta.push(("implTrait", Value::String(trait_name.clone())));
                        }
                        let fqn = format!("{type_name}::{name}");
                        self.push(
                            child,
                            &name,
                            "method",
                            fqn,
                            parent_index,
                            Some(&type_name),
                            Some(extract_signature(child, self.source)),
                            meta_object(meta),
                        );
                    }
                    "type_item" => {
                        let Some(name) = get_node_name(child, self.source) else {
                            continue;
                        };
                        let name = name.to_string();
                        let fqn = format!("{type_name}::{name}");
                        self.push(
                            child,
                            &name,
                            "type",
                            fqn,
                            parent_index,
                            Some(&type_name),
                            first_line_trimmed(child, self.source),
                            None,
                        );
                    }
                    "const_item" => {
                        let Some(name) = get_node_name(child, self.source) else {
                            continue;
                        };
                        let name = name.to_string();
                        let fqn = format!("{type_name}::{name}");
                        self.push(
                            child,
                            &name,
                            "constant",
                            fqn,
                            parent_index,
                            Some(&type_name),
                            first_line_trimmed(child, self.source),
                            None,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn extract_type_alias(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let meta = if is_public(node) {
            meta_object(vec![("exported", Value::from(1))])
        } else {
            None
        };
        self.push(
            node,
            &name,
            "type",
            name.clone(),
            None,
            None,
            first_line_trimmed(node, self.source),
            meta,
        );
    }

    fn extract_const(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let meta = if is_public(node) {
            meta_object(vec![("exported", Value::from(1))])
        } else {
            None
        };
        self.push(
            node,
            &name,
            "constant",
            name.clone(),
            None,
            None,
            first_line_trimmed(node, self.source),
            meta,
        );
    }

    fn extract_static(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut meta: Vec<(&str, Value)> = Vec::new();
        if is_public(node) {
            meta.push(("exported", Value::from(1)));
        }
        {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                {
                    if child.kind() == "mutable_specifier" {
                        meta.push(("mutable", Value::Bool(true)));
                    }
                }
            }
        }
        self.push(
            node,
            &name,
            "variable",
            name.clone(),
            None,
            None,
            first_line_trimmed(node, self.source),
            meta_object(meta),
        );
    }

    fn extract_mod(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let meta = if is_public(node) {
            meta_object(vec![("exported", Value::from(1))])
        } else {
            None
        };
        self.push(
            node,
            &name,
            "namespace",
            name.clone(),
            None,
            None,
            Some(format!("mod {name}")),
            meta,
        );
        if let Some(body) = node.child_by_field_name("body") {
            if body.kind() == "declaration_list" {
                self.walk_top_level(body);
            }
        }
    }

    fn extract_macro(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        self.push(
            node,
            &name,
            "function",
            name.clone(),
            None,
            None,
            Some(format!("macro_rules! {name}")),
            meta_object(vec![("rustKind", Value::String("macro".to_string()))]),
        );
    }

    fn collect_imports(&mut self, container: Node, nested: bool) {
        {
            let mut cursor = container.walk();
            for child in container.named_children(&mut cursor) {
                match child.kind() {
                    "use_declaration" => {
                        let Some(argument) = child.child_by_field_name("argument") else {
                            continue;
                        };
                        let module = util::node_text(argument, self.source);
                        if nested && is_self_or_super(module) {
                            continue;
                        }
                        if !module.trim().is_empty() {
                            self.imports.push(ImportRef {
                                specifier: module.to_string(),
                                line: child.start_position().row as i64 + 1,
                            });
                        }
                    }
                    "extern_crate_declaration" => {
                        if let Some(name) = get_node_name(child, self.source) {
                            self.imports.push(ImportRef {
                                specifier: name.to_string(),
                                line: child.start_position().row as i64 + 1,
                            });
                        }
                    }
                    "mod_item" => {
                        if let Some(body) = child.child_by_field_name("body") {
                            self.collect_imports(body, true);
                        } else if !nested {
                            if let Some(name) = get_node_name(child, self.source) {
                                self.imports.push(ImportRef {
                                    specifier: format!("self::{name}"),
                                    line: child.start_position().row as i64 + 1,
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn meta_object(pairs: Vec<(&str, Value)>) -> Option<Value> {
    if pairs.is_empty() {
        return None;
    }
    let mut map = serde_json::Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Some(Value::Object(map))
}

fn get_node_name<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    let name = node.child_by_field_name("name")?;
    let text = util::node_text(name, source);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn is_public(node: Node) -> bool {
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            {
                if child.kind() == "visibility_modifier" {
                    return true;
                }
            }
        }
    }
    false
}

/// Keyword-token search among direct children, descending into a
/// `function_modifiers` wrapper (`async` / `unsafe` / `const` live there
/// in the current grammar).
fn has_keyword(node: Node, source: &str, keyword: &str) -> bool {
    fn scan(node: Node, source: &str, keyword: &str, depth: usize) -> bool {
        if depth > 2 {
            return false;
        }
        {
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.kind() == keyword || util::node_text(child, source).trim() == keyword {
                    // Only single-token children match by text; larger wrappers
                    // (parameters, bodies) must not false-positive.
                    if child.named_child_count() == 0 {
                        return true;
                    }
                }
                if child.kind() == "function_modifiers" && scan(child, source, keyword, depth + 1) {
                    return true;
                }
            }
        }
        false
    }
    scan(node, source, keyword, 0)
}

fn is_self_or_super(module: &str) -> bool {
    let trimmed = module.trim_start();
    trimmed.starts_with("self::")
        || trimmed.starts_with("super::")
        || trimmed == "self"
        || trimmed == "super"
}

/// TS `extractSignature`: first line, cut at `{`.
fn extract_signature(node: Node, source: &str) -> String {
    let text = util::node_text(node, source);
    let first = text.lines().next().unwrap_or("").trim();
    match first.find('{') {
        Some(idx) if idx > 0 => first[..idx].trim().to_string(),
        _ => first.to_string(),
    }
}

fn first_line_trimmed(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let first = text.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

fn walk_calls(
    root: Node,
    source: &str,
    symbol_index: &util::EnclosingSymbolIndex,
    calls: &mut Vec<CallSite>,
) {
    let mut cursor = root.walk();
    util::walk_named(root, &mut cursor, |node, _ancestors| {
        if node.kind() == "call_expression" {
            if let Some(function) = node.child_by_field_name("function") {
                let callee = callee_name(function, source, 0);
                util::push_call_indexed(
                    calls,
                    symbol_index,
                    node.start_byte(),
                    node.start_position().row as i64 + 1,
                    callee,
                );
            }
        }
        true
    });
}

fn callee_name<'a>(node: Node<'_>, source: &'a str, depth: usize) -> Option<&'a str> {
    if depth > 4 {
        return None;
    }
    match node.kind() {
        "identifier" | "field_identifier" | "type_identifier" => {
            let text = util::node_text(node, source).trim();
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        "field_expression" => node
            .child_by_field_name("field")
            .and_then(|f| callee_name(f, source, depth + 1)),
        "scoped_identifier" => node
            .child_by_field_name("name")
            .and_then(|n| callee_name(n, source, depth + 1)),
        "generic_function" => node
            .child_by_field_name("function")
            .and_then(|f| callee_name(f, source, depth + 1)),
        "parenthesized_expression" => node
            .named_child(0)
            .and_then(|c| callee_name(c, source, depth + 1)),
        "call_expression" => node
            .child_by_field_name("function")
            .and_then(|f| callee_name(f, source, depth + 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        RustPlugin.parse("src/lib.rs", src).unwrap()
    }

    fn by_id<'a>(parsed: &'a ParsedFile, id: &str) -> Option<&'a ExtractedSymbol> {
        parsed.symbols.iter().find(|s| s.symbol_id == id)
    }

    #[test]
    fn extracts_functions_structs_enums_traits_impls_and_items() {
        let src = r#"
use std::collections::HashMap;
use serde::{Serialize, Deserialize};
extern crate log;

pub mod utils;
mod internal {}

pub struct Config {
    pub name: String,
    pub port: u16,
    secret: String,
}

pub enum Status {
    Active,
    Inactive,
    Error(String),
}

pub trait Service {
    fn start(&self) -> Result<(), Error>;
    fn stop(&self);
    fn name(&self) -> &str {
        "default"
    }
    type Output;
}

struct MyService;

impl Config {
    pub fn new(name: String) -> Self {
        Self::build(name)
    }

    fn validate(&self) -> bool {
        !self.name.is_empty() && self.check()
    }
}

impl Service for MyService {
    fn start(&self) -> Result<(), Error> {
        self.boot();
        Ok(())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
pub const MAX_RETRIES: u32 = 3;
static mut COUNTER: u32 = 0;

pub async fn fetch_data() -> Vec<u8> {
    download().await
}

fn helper() { fetch_data(); }

macro_rules! log {
    ($msg:expr) => { println!("{}", $msg) };
}
"#;
        let parsed = parse(src);

        let hello = by_id(&parsed, "src/lib.rs::fetch_data#function").expect("fetch_data");
        assert_eq!(hello.metadata.as_ref().unwrap()["exported"], 1);
        assert_eq!(hello.metadata.as_ref().unwrap()["async"], true);
        assert!(by_id(&parsed, "src/lib.rs::helper#function").is_some());

        let st = by_id(&parsed, "src/lib.rs::Config#class").expect("Config");
        assert_eq!(st.metadata.as_ref().unwrap()["rustKind"], "struct");
        assert_eq!(st.metadata.as_ref().unwrap()["exported"], 1);
        let fields: Vec<&ExtractedSymbol> = parsed
            .symbols
            .iter()
            .filter(|s| s.kind == "property")
            .collect();
        assert_eq!(fields.len(), 3, "symbols: {:?}", parsed.symbols);
        let name_field = by_id(&parsed, "src/lib.rs::Config::name#property").expect("name");
        assert_eq!(name_field.metadata.as_ref().unwrap()["exported"], 1);
        assert_eq!(name_field.metadata.as_ref().unwrap()["type"], "String");
        assert_eq!(name_field.fqn.as_deref(), Some("Config::name"));

        let e = by_id(&parsed, "src/lib.rs::Status#enum").expect("Status");
        assert_eq!(e.kind, "enum");
        assert!(by_id(&parsed, "src/lib.rs::Status::Active#enum_case").is_some());
        assert!(by_id(&parsed, "src/lib.rs::Status::Error#enum_case").is_some());

        let t = by_id(&parsed, "src/lib.rs::Service#trait").expect("Service");
        assert_eq!(t.kind, "trait");
        let start = by_id(&parsed, "src/lib.rs::Service::start#method").expect("start");
        assert_eq!(start.metadata.as_ref().unwrap()["abstract"], true);
        assert!(by_id(&parsed, "src/lib.rs::Service::name#method").is_some());
        assert!(by_id(&parsed, "src/lib.rs::Service::Output#type").is_some());

        // Inherent impl methods parent to the in-file Config symbol.
        let new_fn = by_id(&parsed, "src/lib.rs::Config::new#method").expect("Config::new");
        assert_eq!(new_fn.metadata.as_ref().unwrap()["exported"], 1);
        let config_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/lib.rs::Config#class")
            .unwrap();
        assert_eq!(new_fn.parent_index, Some(config_idx));
        assert!(by_id(&parsed, "src/lib.rs::Config::validate#method").is_some());

        // Trait impl methods carry implTrait.
        let run = by_id(&parsed, "src/lib.rs::MyService::start#method").expect("impl start");
        assert_eq!(run.metadata.as_ref().unwrap()["implTrait"], "Service");

        assert!(by_id(&parsed, "src/lib.rs::Result#type").is_some());
        let c = by_id(&parsed, "src/lib.rs::MAX_RETRIES#constant").expect("MAX_RETRIES");
        assert_eq!(c.metadata.as_ref().unwrap()["exported"], 1);
        let s = by_id(&parsed, "src/lib.rs::COUNTER#variable").expect("COUNTER");
        assert_eq!(s.metadata.as_ref().unwrap()["mutable"], true);

        let mods: Vec<&ExtractedSymbol> = parsed
            .symbols
            .iter()
            .filter(|s| s.kind == "namespace")
            .collect();
        assert_eq!(mods.len(), 2, "utils + internal");

        let m = by_id(&parsed, "src/lib.rs::log#function").expect("macro log");
        assert_eq!(m.metadata.as_ref().unwrap()["rustKind"], "macro");

        // Calls: validate -> check (field), new -> build (scoped),
        // helper -> fetch_data (bare), trait start -> boot (field).
        for callee in ["check", "build", "fetch_data", "boot"] {
            assert!(
                parsed.calls.iter().any(|c| c.callee == callee),
                "missing call {callee}: {:?}",
                parsed.calls
            );
        }

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(
            specs,
            vec![
                "std::collections::HashMap",
                "serde::{Serialize, Deserialize}",
                "log",
                "self::utils",
            ],
            "imports: {specs:?}"
        );
    }

    #[test]
    fn inline_mod_imports_skip_self_super_and_broken_syntax_is_ok() {
        let src = r#"
mod inner {
    use super::Config;
    use crate::outside::Thing;
    pub fn doit() { external(); }
}
pub fn broken( {
"#;
        let parsed = parse(src);
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["crate::outside::Thing"], "imports: {specs:?}");
        assert!(parsed.symbols.iter().any(|s| s.name == "doit"));
        assert!(parsed.calls.iter().any(|c| c.callee == "external"));
    }
}
