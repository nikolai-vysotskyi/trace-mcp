// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! C language plugin (tree-sitter).
//!
//! Mirrors `src/indexer/plugins/language/c/index.ts` + `helpers.ts`:
//! - functions (definitions and prototypes), structs/unions as `class`
//!   with `cKind` metadata, enums with `enum_case` members, typedefs as
//!   `type`, macros as `constant`, globals as `variable`, `#include`
//!   imports (including behind header guards / `#if` chains).
//!
//! The TS plugin emits no call sites; this port additionally records
//! name-based `call_expression` sites like the TypeScript/PHP Rust
//! plugins do, so the shared pipeline can resolve same-file calls.

use serde_json::Value;

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::Node;

use crate::util;
use crate::LanguagePlugin;

const FUNCTION_KINDS: &[&str] = &["function", "method"];

/// Tree-sitter plugin for C (`.c`, `.h`).
pub struct CPlugin;

impl LanguagePlugin for CPlugin {
    fn name(&self) -> &'static str {
        "c"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::C]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: tree_sitter::Language = tree_sitter_c::LANGUAGE.into();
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
        extractor.collect_imports(root);

        let mut calls = Vec::new();
        walk_calls(root, source, &extractor.symbols, &mut calls);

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
    fn walk_top_level(&mut self, root: Node) {
        {
            let mut cursor = root.walk();
            for child in root.named_children(&mut cursor) {
                {
                    self.walk_node(child);
                }
            }
        }
    }

    fn walk_node(&mut self, node: Node) {
        match node.kind() {
            "function_definition" => self.extract_function(node),
            "struct_specifier" => self.extract_struct_like(node, "struct"),
            "enum_specifier" => self.extract_enum(node),
            "union_specifier" => self.extract_struct_like(node, "union"),
            "type_definition" => self.extract_typedef(node),
            "declaration" => self.extract_declaration(node),
            "preproc_def" => self.extract_macro(node),
            "preproc_function_def" => self.extract_function_macro(node),
            // Header guards / `#if` chains flatten their body onto the
            // conditional wrapper's named children. The TS plugin only
            // descended here for `#include` edges, losing every symbol in
            // a guarded header; descend for symbols too.
            "preproc_ifdef" | "preproc_if" | "preproc_elif" | "preproc_elifdef"
            | "preproc_else" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    {
                        self.walk_node(child);
                    }
                }
            }
            _ => {}
        }
    }

    /// Push a symbol, optionally as a member of `parent_name`. Returns its index.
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

    fn extract_function(&mut self, node: Node) {
        let Some(declarator) = node.child_by_field_name("declarator") else {
            return;
        };
        let Some(name) = find_declarator_name(declarator, self.source) else {
            return;
        };
        let mut meta: Vec<(&str, Value)> = Vec::new();
        for q in extract_qualifiers(node, self.source) {
            match q.as_str() {
                "static" => meta.push(("static", Value::Bool(true))),
                "inline" => meta.push(("inline", Value::Bool(true))),
                "extern" => meta.push(("extern", Value::Bool(true))),
                _ => {}
            }
        }
        let signature = util::header_signature(node, self.source, 240);
        let name = name.to_string();
        self.push(
            node,
            &name,
            "function",
            name.clone(),
            None,
            None,
            signature,
            meta_object(meta),
        );
    }

    fn extract_struct_like(&mut self, node: Node, c_kind: &str) {
        // A bodyless specifier is a forward declaration (`struct Point;`) or
        // an elaborated type reference (`struct Point *p;`): skip it so a
        // later definition is not shadowed by a duplicate symbol id.
        if node.child_by_field_name("body").is_none() {
            return;
        }
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let idx = self.push(
            node,
            &name,
            "class",
            name.clone(),
            None,
            None,
            Some(format!("{c_kind} {name}")),
            meta_object(vec![("cKind", Value::String(c_kind.to_string()))]),
        );
        if let Some(body) = node.child_by_field_name("body") {
            if body.kind() == "field_declaration_list" {
                self.extract_fields(body, &name, idx);
            }
        }
    }

    fn extract_fields(&mut self, body: Node, parent_name: &str, parent_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "field_declaration" {
                    continue;
                }
                let Some(declarator) = child.child_by_field_name("declarator") else {
                    continue;
                };
                let Some(name) = find_declarator_name(declarator, self.source) else {
                    continue;
                };
                let name = name.to_string();
                let mut meta: Vec<(&str, Value)> = Vec::new();
                if let Some(type_node) = child.child_by_field_name("type") {
                    meta.push((
                        "type",
                        Value::String(util::node_text(type_node, self.source).to_string()),
                    ));
                }
                let signature = util::node_text(child, self.source)
                    .trim()
                    .replace('\n', " ");
                let fqn = format!("{parent_name}::{name}");
                self.push(
                    child,
                    &name,
                    "property",
                    fqn,
                    Some(parent_index),
                    Some(parent_name),
                    Some(signature),
                    meta_object(meta),
                );
            }
        }
    }

    fn extract_enum(&mut self, node: Node) {
        // Forward declarations (`enum Color;`) have no body: skip like
        // struct/union so they cannot duplicate the definition's id.
        if node.child_by_field_name("body").is_none() {
            return;
        }
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let idx = self.push(
            node,
            &name,
            "enum",
            name.clone(),
            None,
            None,
            Some(format!("enum {name}")),
            None,
        );
        if let Some(body) = node.child_by_field_name("body") {
            if body.kind() == "enumerator_list" {
                self.extract_enumerators(body, &name, idx);
            }
        }
    }

    fn extract_enumerators(&mut self, body: Node, parent_name: &str, parent_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "enumerator" {
                    continue;
                }
                let Some(name) = get_node_name(child, self.source) else {
                    continue;
                };
                let name = name.to_string();
                let meta = child.child_by_field_name("value").and_then(|v| {
                    meta_object(vec![(
                        "value",
                        Value::String(util::node_text(v, self.source).to_string()),
                    )])
                });
                let signature = util::node_text(child, self.source).trim().to_string();
                let fqn = format!("{parent_name}::{name}");
                self.push(
                    child,
                    &name,
                    "enum_case",
                    fqn,
                    Some(parent_index),
                    Some(parent_name),
                    Some(signature),
                    meta,
                );
            }
        }
    }

    fn extract_typedef(&mut self, node: Node) {
        // `typedef struct Node { ... } Node;` — inner specifier first (TS order).
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "struct_specifier" => self.extract_struct_like(child, "struct"),
                    "enum_specifier" => self.extract_enum(child),
                    "union_specifier" => self.extract_struct_like(child, "union"),
                    _ => {}
                }
            }
        }
        let Some(declarator) = node.child_by_field_name("declarator") else {
            return;
        };
        let Some(name) = find_declarator_name(declarator, self.source) else {
            return;
        };
        let name = name.to_string();
        let signature = first_line_trimmed(node, self.source);
        self.push(
            node,
            &name,
            "type",
            name.clone(),
            None,
            None,
            signature,
            None,
        );
    }

    fn extract_declaration(&mut self, node: Node) {
        // `struct Point { ... } origin;` — the type field carries the
        // specifier; extract it before the declarator (the same inner-first
        // order the TS typedef handler uses). Only when it has a body: a
        // bodyless specifier is a forward/elaborated reference and must not
        // duplicate a later definition's symbol id.
        if let Some(type_node) = node.child_by_field_name("type") {
            if type_node.child_by_field_name("body").is_some() {
                match type_node.kind() {
                    "struct_specifier" => self.extract_struct_like(type_node, "struct"),
                    "enum_specifier" => self.extract_enum(type_node),
                    "union_specifier" => self.extract_struct_like(type_node, "union"),
                    _ => {}
                }
            }
        }
        let Some(declarator) = node.child_by_field_name("declarator") else {
            return;
        };
        let qualifiers = extract_qualifiers(node, self.source);
        let signature = declaration_signature(node, self.source);
        if contains_function_declarator(declarator) {
            let Some(name) = find_declarator_name(declarator, self.source) else {
                return;
            };
            let name = name.to_string();
            let mut meta: Vec<(&str, Value)> = vec![("declaration", Value::Bool(true))];
            for q in &qualifiers {
                match q.as_str() {
                    "extern" => meta.push(("extern", Value::Bool(true))),
                    "static" => meta.push(("static", Value::Bool(true))),
                    _ => {}
                }
            }
            self.push(
                node,
                &name,
                "function",
                name.clone(),
                None,
                None,
                signature,
                meta_object(meta),
            );
        } else {
            let Some(name) = find_declarator_name(declarator, self.source) else {
                return;
            };
            let name = name.to_string();
            let mut meta: Vec<(&str, Value)> = Vec::new();
            for q in &qualifiers {
                match q.as_str() {
                    "static" => meta.push(("static", Value::Bool(true))),
                    "extern" => meta.push(("extern", Value::Bool(true))),
                    "const" => meta.push(("const", Value::Bool(true))),
                    "volatile" => meta.push(("volatile", Value::Bool(true))),
                    _ => {}
                }
            }
            if let Some(type_node) = node.child_by_field_name("type") {
                meta.push((
                    "type",
                    Value::String(util::node_text(type_node, self.source).to_string()),
                ));
            }
            self.push(
                node,
                &name,
                "variable",
                name.clone(),
                None,
                None,
                signature,
                meta_object(meta),
            );
        }
    }

    fn extract_macro(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let value = node
            .child_by_field_name("value")
            .map(|v| util::node_text(v, self.source).trim().to_string());
        let mut meta: Vec<(&str, Value)> = vec![("cKind", Value::String("macro".to_string()))];
        if let Some(value) = &value {
            meta.push(("value", Value::String(value.clone())));
        }
        let signature = match &value {
            Some(value) if !value.is_empty() => format!("#define {name} {value}"),
            _ => format!("#define {name}"),
        };
        self.push(
            node,
            &name,
            "constant",
            name.clone(),
            None,
            None,
            Some(signature),
            meta_object(meta),
        );
    }

    fn extract_function_macro(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let params = node
            .child_by_field_name("parameters")
            .map(|p| util::node_text(p, self.source).to_string());
        let mut meta: Vec<(&str, Value)> =
            vec![("cKind", Value::String("function_macro".to_string()))];
        if let Some(params) = &params {
            meta.push(("parameters", Value::String(params.clone())));
        }
        let signature = format!("#define {name}{}", params.as_deref().unwrap_or("()"));
        self.push(
            node,
            &name,
            "constant",
            name.clone(),
            None,
            None,
            Some(signature),
            meta_object(meta),
        );
    }

    fn collect_imports(&mut self, node: Node) {
        // Preorder over named children: `#include` directives behind
        // header guards / `#if` chains (flattened by tree-sitter-c onto the
        // conditional wrapper) are found at any depth, in document order.
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "preproc_include" {
                    if let Some(path_node) = child.child_by_field_name("path") {
                        let raw = util::node_text(path_node, self.source).trim();
                        let module = raw
                            .strip_prefix(['"', '<'])
                            .unwrap_or(raw)
                            .strip_suffix(['"', '>'])
                            .unwrap_or(raw.strip_prefix(['"', '<']).unwrap_or(raw));
                        if !module.is_empty() {
                            self.imports.push(ImportRef {
                                specifier: module.to_string(),
                                line: child.start_position().row as i64 + 1,
                            });
                        }
                    }
                } else {
                    self.collect_imports(child);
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

fn first_line_trimmed(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let first = text.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

/// TS `extractDeclaration` signature: full text trimmed, trailing `;` off.
fn declaration_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source).trim();
    let cleaned = text.trim_end_matches(';').trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

/// Storage-class / type-qualifier keywords among all children (TS helper).
fn extract_qualifiers(node: Node, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            {
                if child.kind() == "storage_class_specifier" || child.kind() == "type_qualifier" {
                    out.push(util::node_text(child, source).trim().to_string());
                }
            }
        }
    }
    out
}

/// Port of the TS `findDeclaratorName` helper.
fn find_declarator_name<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    match node.kind() {
        "identifier" | "field_identifier" | "type_identifier" | "primitive_type" => {
            let text = util::node_text(node, source);
            return if text.is_empty() { None } else { Some(text) };
        }
        _ => {}
    }
    if let Some(declarator) = node.child_by_field_name("declarator") {
        if let Some(name) = find_declarator_name(declarator, source) {
            return Some(name);
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "identifier" | "field_identifier" | "type_identifier" | "primitive_type" => {
                    let text = util::node_text(child, source);
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
                "pointer_declarator"
                | "function_declarator"
                | "array_declarator"
                | "parenthesized_declarator" => {
                    if let Some(name) = find_declarator_name(child, source) {
                        return Some(name);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// Port of the TS `containsFunctionDeclarator` helper.
fn contains_function_declarator(node: Node) -> bool {
    if node.kind() == "function_declarator" {
        return true;
    }
    if let Some(declarator) = node.child_by_field_name("declarator") {
        if contains_function_declarator(declarator) {
            return true;
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "function_declarator" {
                return true;
            }
            if matches!(
                child.kind(),
                "pointer_declarator" | "parenthesized_declarator"
            ) && contains_function_declarator(child)
            {
                return true;
            }
        }
    }
    false
}

fn walk_calls(node: Node, source: &str, symbols: &[ExtractedSymbol], calls: &mut Vec<CallSite>) {
    if node.kind() == "call_expression" {
        if let Some(function) = node.child_by_field_name("function") {
            let callee = callee_name(function, source, 0);
            util::push_call(
                calls,
                symbols,
                FUNCTION_KINDS,
                node.start_byte(),
                node.start_position().row as i64 + 1,
                callee.as_deref(),
            );
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                walk_calls(child, source, symbols, calls);
            }
        }
    }
}

fn callee_name(node: Node, source: &str, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match node.kind() {
        "identifier" | "field_identifier" | "type_identifier" => {
            let text = util::node_text(node, source).trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        "field_expression" => node
            .child_by_field_name("field")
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
        CPlugin.parse("src/main.c", src).unwrap()
    }

    fn by_id<'a>(parsed: &'a ParsedFile, id: &str) -> Option<&'a ExtractedSymbol> {
        parsed.symbols.iter().find(|s| s.symbol_id == id)
    }

    #[test]
    fn extracts_functions_structs_enums_typedefs_and_macros() {
        let src = r#"
#include <stdio.h>
#define MAX_SIZE 1024
#define MIN(a, b) ((a) < (b) ? (a) : (b))

struct Point {
    int x;
    int y;
};

enum Color {
    RED,
    GREEN = 2,
    BLUE
};

union Data {
    int i;
    float f;
};

typedef unsigned long size_t;
typedef struct Node {
    int value;
    struct Node *next;
} Node;

static void helper(void) { compute(1); }
int main(int argc, char **argv) { return helper(); }
extern int counter;
static const int LIMIT = 5;
int compute(int x);
"#;
        let parsed = parse(src);
        let main = by_id(&parsed, "src/main.c::main#function").expect("main");
        assert_eq!(main.kind, "function");
        let helper = by_id(&parsed, "src/main.c::helper#function").expect("helper");
        assert_eq!(helper.metadata.as_ref().unwrap()["static"], true);

        let point = by_id(&parsed, "src/main.c::Point#class").expect("Point");
        assert_eq!(point.metadata.as_ref().unwrap()["cKind"], "struct");
        let x = by_id(&parsed, "src/main.c::Point::x#property").expect("x");
        assert_eq!(x.metadata.as_ref().unwrap()["type"], "int");
        assert_eq!(x.fqn.as_deref(), Some("Point::x"));
        assert!(by_id(&parsed, "src/main.c::Point::y#property").is_some());

        let color = by_id(&parsed, "src/main.c::Color#enum").expect("Color");
        assert_eq!(color.kind, "enum");
        let green = by_id(&parsed, "src/main.c::Color::GREEN#enum_case").expect("GREEN");
        assert_eq!(green.metadata.as_ref().unwrap()["value"], "2");

        let data = by_id(&parsed, "src/main.c::Data#class").expect("Data union");
        assert_eq!(data.metadata.as_ref().unwrap()["cKind"], "union");

        assert!(by_id(&parsed, "src/main.c::size_t#type").is_some());
        let node = by_id(&parsed, "src/main.c::Node#class").expect("Node struct");
        assert_eq!(node.metadata.as_ref().unwrap()["cKind"], "struct");
        assert!(
            by_id(&parsed, "src/main.c::Node#type").is_some(),
            "typedef alias"
        );
        assert!(by_id(&parsed, "src/main.c::Node::next#property").is_some());

        let max = by_id(&parsed, "src/main.c::MAX_SIZE#constant").expect("MAX_SIZE");
        assert_eq!(max.metadata.as_ref().unwrap()["value"], "1024");
        let min = by_id(&parsed, "src/main.c::MIN#constant").expect("MIN");
        assert_eq!(min.metadata.as_ref().unwrap()["cKind"], "function_macro");

        let counter = by_id(&parsed, "src/main.c::counter#variable").expect("counter");
        assert_eq!(counter.metadata.as_ref().unwrap()["extern"], true);
        let limit = by_id(&parsed, "src/main.c::LIMIT#variable").expect("LIMIT");
        assert_eq!(limit.metadata.as_ref().unwrap()["const"], true);
        assert_eq!(limit.metadata.as_ref().unwrap()["static"], true);

        let proto = by_id(&parsed, "src/main.c::compute#function").expect("prototype");
        assert_eq!(proto.metadata.as_ref().unwrap()["declaration"], true);

        // Calls: helper -> compute, main -> helper.
        assert!(parsed.calls.iter().any(|c| c.callee == "compute"));
        assert!(parsed.calls.iter().any(|c| c.callee == "helper"));

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["stdio.h"]);
    }

    #[test]
    fn extracts_includes_behind_header_guards() {
        let src = r#"
#ifndef APP_H
#define APP_H
#include "always.h"
#if defined(WINDOWS)
#include "win.h"
#elifdef POSIX
#include "posix.h"
#else
#include "fallback.h"
#endif
#endif
"#;
        let parsed = parse(src);
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["always.h", "win.h", "posix.h", "fallback.h"]);
    }

    #[test]
    fn handles_pointer_returning_functions_and_broken_syntax() {
        let parsed = parse("char *name_of(int id) { return lookup(id); }\n");
        let f = by_id(&parsed, "src/main.c::name_of#function").expect("name_of");
        assert_eq!(f.kind, "function");
        assert!(parsed.calls.iter().any(|c| c.callee == "lookup"));

        // Broken syntax still parses (tree-sitter error recovery), no panic.
        let parsed = parse("int broken( {\n}\n");
        let _ = parsed;
    }

    #[test]
    fn forward_declarations_do_not_duplicate_definition_ids() {
        let src = r#"
struct Point;
struct Point {
    int x;
};
enum Color;
enum Color {
    RED
};
"#;
        let parsed = parse(src);
        let points: Vec<&ExtractedSymbol> = parsed
            .symbols
            .iter()
            .filter(|s| s.symbol_id == "src/main.c::Point#class")
            .collect();
        assert_eq!(points.len(), 1, "single Point class symbol");
        let point_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/main.c::Point#class")
            .unwrap();
        let x = by_id(&parsed, "src/main.c::Point::x#property").expect("x field");
        assert_eq!(x.parent_index, Some(point_idx));

        let colors: Vec<&ExtractedSymbol> = parsed
            .symbols
            .iter()
            .filter(|s| s.symbol_id == "src/main.c::Color#enum")
            .collect();
        assert_eq!(colors.len(), 1, "single Color enum symbol");
        let red = by_id(&parsed, "src/main.c::Color::RED#enum_case").expect("RED");
        let color_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/main.c::Color#enum")
            .unwrap();
        assert_eq!(red.parent_index, Some(color_idx));
    }
}
