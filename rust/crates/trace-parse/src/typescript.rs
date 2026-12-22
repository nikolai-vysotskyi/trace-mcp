// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! TypeScript / JavaScript / TSX / JSX language plugin (tree-sitter).
//!
//! Mirrors the symbol conventions of
//! `src/indexer/plugins/language/typescript/index.ts`:
//! - top-level id: `path::Name#kind`
//! - class method id: `path::ClassName::method#method`
//! - kinds: class, function, method, interface, type, enum, namespace, variable

use std::collections::HashSet;
use std::path::Path;

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node, Parser};

use crate::util;
use crate::LanguagePlugin;

const LANGS: &[Language] = &[
    Language::TypeScript,
    Language::JavaScript,
    Language::Tsx,
    Language::Jsx,
];

const FUNCTION_KINDS: &[&str] = &["function", "method"];

/// Tree-sitter plugin for TypeScript, JavaScript, TSX and JSX.
pub struct TypeScriptPlugin;

impl LanguagePlugin for TypeScriptPlugin {
    fn name(&self) -> &'static str {
        "typescript"
    }

    fn languages(&self) -> &'static [Language] {
        LANGS
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language = Language::from_path(Path::new(path)).unwrap_or(Language::TypeScript);
        let ts_language: TsLanguage = match language {
            Language::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Language::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Language::JavaScript | Language::Jsx => tree_sitter_javascript::LANGUAGE.into(),
            other => {
                return Err(TraceError::InvalidInput(format!(
                    "typescript plugin cannot parse {other}"
                )))
            }
        };

        let mut parser = Parser::new();
        parser
            .set_language(&ts_language)
            .map_err(|e| TraceError::Parse(format!("set_language: {e}")))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();

        let mut extractor = Extractor {
            path,
            source,
            symbols: Vec::new(),
            imports: Vec::new(),
        };
        extractor.visit_children(root, None);
        let mut calls = Vec::new();
        walk_calls(root, source, &extractor.symbols, &mut calls);
        extractor.collect_imports(root);

        Ok(ParsedFile {
            symbols: extractor.symbols,
            calls,
            imports: extractor.imports,
        })
    }
}

#[derive(Clone)]
struct ParentCtx {
    index: usize,
    name: String,
    fqn: String,
    is_class: bool,
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

impl<'a> Extractor<'a> {
    fn visit_children(&mut self, node: Node, parent: Option<ParentCtx>) {
        for i in 0..node.named_child_count() {
            if let Some(child) = node.named_child(i as u32) {
                self.visit(child, parent.clone());
            }
        }
    }

    fn visit(&mut self, node: Node, parent: Option<ParentCtx>) {
        match node.kind() {
            "export_statement" => {
                // `export default function () {}` / `export default class {}`
                // parse as `value: (function_expression | class)` with no
                // declaration name; expose them as kind function/class named
                // `default`.
                if let Some(value) = node.child_by_field_name("value") {
                    match value.kind() {
                        "function_expression" | "generator_function" => {
                            self.add_default_export(value, "function");
                        }
                        "class" => {
                            if let Some(ctx) = self.add_default_export(value, "class") {
                                if let Some(body) = value.child_by_field_name("body") {
                                    self.visit_children(body, Some(ctx));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.visit_children(node, parent);
            }
            "function_declaration" | "generator_function_declaration" => {
                self.add_symbol(node, "function", &parent);
            }
            "class_declaration" | "abstract_class_declaration" => {
                if let Some(ctx) = self.add_symbol(node, "class", &parent) {
                    if let Some(body) = node.child_by_field_name("body") {
                        self.visit_children(body, Some(ctx));
                    }
                }
            }
            "method_definition" => {
                // Only class/interface members carry a parent context.
                if parent.is_some() {
                    self.add_member(node, "method", &parent);
                }
            }
            // WP-B3 TS extra: interface method signatures and abstract
            // method signatures become `method` members of their
            // interface/class. (`property_signature` members stay
            // unemitted for now — emitting them would change the
            // scaffold sample-repo outline snapshot, see WP-B3 report.)
            "method_signature" | "abstract_method_signature" => {
                if parent.is_some() {
                    self.add_member(node, "method", &parent);
                }
            }
            "interface_declaration" => {
                if let Some(ctx) = self.add_symbol(node, "interface", &parent) {
                    if let Some(body) = node.child_by_field_name("body") {
                        self.visit_children(body, Some(ctx));
                    }
                }
            }
            "type_alias_declaration" => {
                self.add_symbol(node, "type", &parent);
            }
            "enum_declaration" => {
                self.add_symbol(node, "enum", &parent);
            }
            "internal_module" => {
                if let Some(ctx) = self.add_symbol(node, "namespace", &parent) {
                    let body = node
                        .child_by_field_name("body")
                        .or_else(|| find_child_of_kind(node, "statement_block"));
                    if let Some(body) = body {
                        self.visit_children(body, Some(ctx));
                    }
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                self.add_variable_declaration(node, &parent);
            }
            _ => {}
        }
    }

    fn add_symbol(
        &mut self,
        node: Node,
        kind: &str,
        parent: &Option<ParentCtx>,
    ) -> Option<ParentCtx> {
        let name = util::declaration_name(node, self.source)?;
        let symbol_id = match parent {
            Some(p) if p.is_class => {
                trace_core::make_member_symbol_id(self.path, &p.name, name, kind)
            }
            _ => trace_core::make_symbol_id(self.path, name, kind),
        };
        let fqn = match parent {
            Some(p) if !p.fqn.is_empty() => format!("{}.{}", p.fqn, name),
            _ => name.to_string(),
        };
        let signature = util::header_signature(node, self.source, 240);
        let decorators = decorators_of(node, self.source);
        let exported = node
            .parent()
            .map(|p| p.kind() == "export_statement")
            .unwrap_or(false);
        let metadata = util::metadata_object(exported.then_some(true), &decorators, None);
        let idx = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            Some(fqn.clone()),
            parent.as_ref().map(|p| p.index),
            signature,
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = symbol_id;
        sym.metadata = metadata;
        self.symbols.push(sym);
        Some(ParentCtx {
            index: idx,
            name: name.to_string(),
            fqn,
            is_class: kind == "class",
        })
    }

    fn add_default_export(&mut self, node: Node, kind: &str) -> Option<ParentCtx> {
        let name = "default";
        let symbol_id = trace_core::make_symbol_id(self.path, name, kind);
        let fqn = "default".to_string();
        let signature = util::header_signature(node, self.source, 240);
        let metadata = util::metadata_object(Some(true), &[], None);
        let idx = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            Some(fqn.clone()),
            None,
            signature,
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = symbol_id;
        sym.metadata = metadata;
        self.symbols.push(sym);
        Some(ParentCtx {
            index: idx,
            name: name.to_string(),
            fqn,
            is_class: kind == "class",
        })
    }

    fn add_member(
        &mut self,
        node: Node,
        kind: &str,
        parent: &Option<ParentCtx>,
    ) -> Option<ParentCtx> {
        let p = parent.as_ref()?;
        let name = util::declaration_name(node, self.source)?;
        let symbol_id = trace_core::make_member_symbol_id(self.path, &p.name, name, kind);
        let fqn = if p.fqn.is_empty() {
            name.to_string()
        } else {
            format!("{}.{}", p.fqn, name)
        };
        let signature = util::header_signature(node, self.source, 240);
        let decorators = decorators_of(node, self.source);
        let metadata = util::metadata_object(None, &decorators, None);
        let idx = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            Some(fqn.clone()),
            Some(p.index),
            signature,
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = symbol_id;
        sym.metadata = metadata;
        self.symbols.push(sym);
        Some(ParentCtx {
            index: idx,
            name: name.to_string(),
            fqn,
            is_class: false,
        })
    }

    fn add_variable_declaration(&mut self, node: Node, parent: &Option<ParentCtx>) {
        let signature = util::header_signature(node, self.source, 240);
        let exported = node
            .parent()
            .map(|p| p.kind() == "export_statement")
            .unwrap_or(false);
        for i in 0..node.named_child_count() {
            let Some(declarator) = node.named_child(i as u32) else {
                continue;
            };
            if declarator.kind() != "variable_declarator" {
                continue;
            }
            let Some(name_node) = declarator.child_by_field_name("name") else {
                continue;
            };
            if name_node.kind() != "identifier" {
                continue;
            }
            let name = util::node_text(name_node, self.source).trim();
            if name.is_empty() || name == "__proto__" {
                continue;
            }
            let value_node = declarator.child_by_field_name("value");
            let kind = match value_node.map(|v| v.kind()) {
                Some("arrow_function")
                | Some("function_expression")
                | Some("function")
                | Some("generator_function") => "function",
                Some("class") => "class",
                _ => "variable",
            };
            let fqn = match parent {
                Some(p) if !p.fqn.is_empty() => format!("{}.{}", p.fqn, name),
                _ => name.to_string(),
            };
            let symbol_id = trace_core::make_symbol_id(self.path, name, kind);
            let idx = self.symbols.len();
            let mut sym = ExtractedSymbol::new(
                self.path,
                name,
                kind,
                Some(fqn.clone()),
                parent.as_ref().map(|p| p.index),
                signature.clone(),
                node.start_byte(),
                node.end_byte(),
                node.start_position().row as i64 + 1,
                node.end_position().row as i64 + 1,
            );
            sym.symbol_id = symbol_id;
            sym.metadata = util::metadata_object(exported.then_some(true), &[], None);
            self.symbols.push(sym);

            // `const Foo = class { bar() {} }`: emit `Foo#class` and extract
            // its methods with the new class as parent (mirrors TS
            // `extractVariable`).
            if let Some(value) = value_node {
                if value.kind() == "class" {
                    if let Some(body) = value.child_by_field_name("body") {
                        self.visit_children(
                            body,
                            Some(ParentCtx {
                                index: idx,
                                name: name.to_string(),
                                fqn,
                                is_class: true,
                            }),
                        );
                    }
                }
            }
        }
    }

    fn collect_imports(&mut self, root: Node) {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "import_statement" | "export_statement" => {
                    if let Some(source) = node.child_by_field_name("source") {
                        let raw = util::node_text(source, self.source);
                        let specifier = util::strip_quotes(raw);
                        if !specifier.is_empty() {
                            self.imports.push(ImportRef {
                                specifier,
                                line: node.start_position().row as i64 + 1,
                            });
                        }
                    }
                }
                _ => {}
            }
            for i in (0..node.named_child_count()).rev() {
                if let Some(child) = node.named_child(i as u32) {
                    stack.push(child);
                }
            }
        }
        // WP-B3 TS extra: dynamic `import('./x')` and CommonJS
        // `require('./x')` (TS helpers pass 2), appended after the static
        // imports and de-duplicated among themselves.
        let mut seen: HashSet<String> = HashSet::new();
        self.collect_dynamic_imports(root, &mut seen);
    }

    fn collect_dynamic_imports(&mut self, node: Node, seen: &mut HashSet<String>) {
        if node.kind() == "call_expression" && !is_in_type_position(node) {
            if let Some(function) = node.child_by_field_name("function") {
                let is_require = function.kind() == "identifier"
                    && util::node_text(function, self.source).trim() == "require";
                let is_dynamic_import = function.kind() == "import";
                if is_require || is_dynamic_import {
                    if let Some(arguments) = node.child_by_field_name("arguments") {
                        if let Some(first) = arguments.named_child(0) {
                            if matches!(first.kind(), "string" | "template_string") {
                                let raw = util::strip_quotes(util::node_text(first, self.source));
                                if !raw.is_empty()
                                    && !raw.contains("${")
                                    && seen.insert(raw.clone())
                                {
                                    self.imports.push(ImportRef {
                                        specifier: raw,
                                        line: node.start_position().row as i64 + 1,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        for i in 0..node.named_child_count() {
            if let Some(child) = node.named_child(i as u32) {
                self.collect_dynamic_imports(child, seen);
            }
        }
    }
}

/// Port of the TS helpers' `isInTypePosition`: true when an ancestor
/// (within 12 levels) is a type-context node, e.g. the call inside
/// `type T = import('./x').Foo` is a type query, not a runtime import.
fn is_in_type_position(node: Node) -> bool {
    const TYPE_POSITION_NODES: &[&str] = &[
        "type_annotation",
        "opting_type_annotation",
        "asserts_annotation",
        "type_alias_declaration",
        "type_parameter",
        "type_parameters",
        "type_arguments",
        "type_query",
        "predefined_type",
        "generic_type",
        "function_type",
        "constructor_type",
        "tuple_type",
        "array_type",
        "object_type",
        "union_type",
        "intersection_type",
        "parenthesized_type",
        "conditional_type",
        "infer_type",
        "index_type_query",
        "lookup_type",
        "mapped_type_clause",
        "template_literal_type",
        "template_type",
        "literal_type",
        "existential_type",
        "import_type",
        "readonly_type",
        "nested_type_identifier",
    ];
    let mut current = node.parent();
    for _ in 0..12 {
        let Some(parent) = current else { break };
        let kind = parent.kind();
        if TYPE_POSITION_NODES.contains(&kind)
            || kind.ends_with("_type")
            || kind.starts_with("type_")
        {
            return true;
        }
        current = parent.parent();
    }
    false
}

fn find_child_of_kind<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i as u32) {
            if child.kind() == kind {
                return Some(child);
            }
        }
    }
    None
}

fn decorators_of(node: Node, source: &str) -> Vec<String> {
    // Decorators can be: direct children (non-exported class), children of the
    // wrapping `export_statement`, or preceding siblings on the method's
    // `class_body` (tree-sitter-typescript attaches `@Get()` there).
    let mut nodes: Vec<Node> = Vec::new();
    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i as u32) {
            if child.kind() == "decorator" {
                nodes.push(child);
            }
        }
    }
    if let Some(parent) = node.parent() {
        if parent.kind() == "export_statement" {
            for i in 0..parent.named_child_count() {
                if let Some(child) = parent.named_child(i as u32) {
                    if child.kind() == "decorator" {
                        nodes.push(child);
                    }
                }
            }
        }
    }
    let mut prev_nodes: Vec<Node> = Vec::new();
    let mut cursor = node.prev_named_sibling();
    while let Some(sibling) = cursor {
        if sibling.kind() == "decorator" {
            prev_nodes.push(sibling);
            cursor = sibling.prev_named_sibling();
        } else {
            break;
        }
    }
    prev_nodes.reverse();
    nodes.extend(prev_nodes);
    nodes.sort_by_key(|n| n.start_byte());
    nodes.dedup_by_key(|n| n.start_byte());

    let mut out = Vec::new();
    for child in nodes {
        let raw = util::node_text(child, source).trim();
        let name = raw
            .trim_start_matches('@')
            .split('(')
            .next()
            .unwrap_or("")
            .trim();
        if !name.is_empty() {
            out.push(name.to_string());
        }
    }
    out
}

fn walk_calls(node: Node, source: &str, symbols: &[ExtractedSymbol], calls: &mut Vec<CallSite>) {
    match node.kind() {
        "call_expression" => {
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
        "new_expression" => {
            if let Some(constructor) = node.child_by_field_name("constructor") {
                let callee = callee_name(constructor, source, 0);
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
        // WP-B3 TS extra: JSX component usage as a call site (TS helpers
        // `parseJsxElement` in call-site extraction). Native lowercase
        // tags (`<div>`) are ignored.
        "jsx_opening_element" | "jsx_self_closing_element" => {
            if let Some(name_node) = node.child_by_field_name("name") {
                let callee = jsx_callee_name(name_node, source);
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
        _ => {}
    }
    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i as u32) {
            walk_calls(child, source, symbols, calls);
        }
    }
}

/// Best-effort callee name: `foo()` → `foo`, `obj.bar()` → `bar`,
/// `(expr).baz()` / `a?.b()` unwrap to the final property identifier.
fn callee_name(node: Node, source: &str, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match node.kind() {
        "identifier" | "property_identifier" | "private_property_identifier" => {
            let text = util::node_text(node, source).trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        "member_expression" => node
            .child_by_field_name("property")
            .and_then(|p| callee_name(p, source, depth + 1)),
        "non_null_expression" | "parenthesized_expression" => node
            .named_child(0)
            .and_then(|c| callee_name(c, source, depth + 1)),
        "call_expression" => node
            .child_by_field_name("function")
            .and_then(|f| callee_name(f, source, depth + 1)),
        _ => None,
    }
}

/// Component name for a JSX element: `<Button>` -> `Button`,
/// `<Foo.Bar>` -> `Bar`. Lowercase/native tags yield `None`.
fn jsx_callee_name(node: Node, source: &str) -> Option<String> {
    fn starts_uppercase(text: &str) -> bool {
        text.chars().next().is_some_and(|c| c.is_uppercase())
    }
    match node.kind() {
        "identifier" => {
            let text = util::node_text(node, source).trim();
            if starts_uppercase(text) {
                Some(text.to_string())
            } else {
                None
            }
        }
        "member_expression" => {
            let object = node.child_by_field_name("object")?;
            if !starts_uppercase(util::node_text(object, source).trim()) {
                return None;
            }
            let property = node.child_by_field_name("property")?;
            let text = util::node_text(property, source).trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        "jsx_namespace_name" => {
            let text = util::node_text(node, source).trim();
            if !starts_uppercase(text) {
                return None;
            }
            let last = text.rsplit(':').next().unwrap_or(text);
            if last.is_empty() {
                None
            } else {
                Some(last.to_string())
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        TypeScriptPlugin.parse("src/auth.ts", src).unwrap()
    }

    #[test]
    fn extracts_ts_symbols_with_expected_ids_and_kinds() {
        let src = r#"
export interface User {
  id: string;
}

export type UserId = string;

export enum Role {
  Admin = 'admin',
  Member = 'member',
}

@Injectable()
export class AuthService extends BaseService implements TokenSource {
  private cache = new Map<string, string>();

  async login(email: string, password: string): Promise<User> {
    const token = await this.signToken(email);
    return this.verify(token);
  }
}

export function formatEmail(email: string): string {
  return email.trim().toLowerCase();
}

export const signToken = async (email: string): Promise<string> => email;
export const MAX_ATTEMPTS = 5;

export default function () {}
"#;
        let parsed = parse(src);
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let class = by_id("src/auth.ts::AuthService#class").expect("class");
        assert_eq!(class.kind, "class");
        assert_eq!(class.fqn.as_deref(), Some("AuthService"));
        assert_eq!(class.metadata.as_ref().unwrap()["exported"], true);
        assert_eq!(
            class.metadata.as_ref().unwrap()["decorators"][0],
            "Injectable"
        );

        let method = by_id("src/auth.ts::AuthService::login#method").expect("method");
        assert_eq!(method.kind, "method");
        assert_eq!(method.fqn.as_deref(), Some("AuthService.login"));
        let class_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/auth.ts::AuthService#class")
            .unwrap();
        assert_eq!(method.parent_index, Some(class_idx));

        let func = by_id("src/auth.ts::formatEmail#function").expect("function");
        assert_eq!(func.fqn.as_deref(), Some("formatEmail"));

        assert!(by_id("src/auth.ts::User#interface").is_some());
        assert!(by_id("src/auth.ts::UserId#type").is_some());
        assert!(by_id("src/auth.ts::Role#enum").is_some());
        assert!(by_id("src/auth.ts::signToken#function").is_some());
        assert!(by_id("src/auth.ts::MAX_ATTEMPTS#variable").is_some());
        assert!(by_id("src/auth.ts::default#function").is_some());

        // Calls inside `login` are attributed to the method symbol.
        let login_calls: Vec<&str> = parsed
            .calls
            .iter()
            .filter(|c| {
                c.caller_index
                    == Some(
                        parsed
                            .symbols
                            .iter()
                            .position(|s| s.symbol_id == "src/auth.ts::AuthService::login#method")
                            .unwrap(),
                    )
            })
            .map(|c| c.callee.as_str())
            .collect();
        assert!(
            login_calls.contains(&"signToken"),
            "calls: {:?}",
            parsed.calls
        );
        assert!(login_calls.contains(&"verify"), "calls: {:?}", parsed.calls);
    }

    #[test]
    fn extracts_methods_from_class_expressions() {
        let src = "export const Widget = class {\n  render() { return this.mount(); }\n  mount() {}\n};\n";
        let parsed = TypeScriptPlugin.parse("src/widget.ts", src).unwrap();
        let class_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/widget.ts::Widget#class")
            .expect("Widget class");
        let render = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "src/widget.ts::Widget::render#method")
            .expect("render method");
        assert_eq!(render.parent_index, Some(class_idx));
        assert_eq!(render.fqn.as_deref(), Some("Widget.render"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/widget.ts::Widget::mount#method"));
    }

    #[test]
    fn extracts_imports() {
        let src = "import { foo } from './foo';\nimport type { Bar } from '../bar';\nexport { x } from './re-export';\n";
        let parsed = parse(src);
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["./foo", "../bar", "./re-export"]);
    }

    #[test]
    fn parses_tsx_and_javascript() {
        let tsx = "<Button onClick={() => go()} disabled>Hi</Button>;\nexport function App() { return <Button />; }\n";
        let file = TypeScriptPlugin.parse("src/App.tsx", tsx).unwrap();
        assert!(file.symbols.iter().any(|s| s.name == "App"));

        let js = "function greet(name) { return format(name); }\nconst helper = (x) => x + 1;\n";
        let file = TypeScriptPlugin.parse("src/greet.js", js).unwrap();
        assert!(file
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/greet.js::greet#function"));
        assert!(file
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/greet.js::helper#function"));
        assert!(file.calls.iter().any(|c| c.callee == "format"));
    }

    #[test]
    fn extracts_interface_abstract_methods_jsx_calls_and_dynamic_imports() {
        // WP-B3 TS extras.
        let src = r#"
export interface Service {
  start(): void;
  stop(): void;
  name: string;
}

export abstract class Base {
  abstract run(): number;
  concrete() { return helper(); }
}

export function App() {
  return <div><Button label="x" /><Foo.Bar /></div>;
}

const lazy = import('./lazy');
const cjs = require('./cjs');
const lazyAgain = import('./lazy');
type T = import('./types').Foo;
"#;
        let parsed = TypeScriptPlugin.parse("src/App.tsx", src).unwrap();
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let start = by_id("src/App.tsx::Service::start#method").expect("interface start");
        assert_eq!(start.fqn.as_deref(), Some("Service.start"));
        let iface_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/App.tsx::Service#interface")
            .unwrap();
        assert_eq!(start.parent_index, Some(iface_idx));
        assert!(by_id("src/App.tsx::Service::stop#method").is_some());
        // property_signature members are not emitted yet (WP-B3 report).
        assert!(by_id("src/App.tsx::Service::name#property").is_none());

        let run = by_id("src/App.tsx::Base::run#method").expect("abstract run");
        assert_eq!(run.kind, "method");
        assert!(by_id("src/App.tsx::Base::concrete#method").is_some());

        // JSX component calls attributed to App; `<div>` ignored.
        let app_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/App.tsx::App#function")
            .unwrap();
        let app_calls: Vec<&str> = parsed
            .calls
            .iter()
            .filter(|c| c.caller_index == Some(app_idx))
            .map(|c| c.callee.as_str())
            .collect();
        assert!(app_calls.contains(&"Button"), "calls: {app_calls:?}");
        assert!(app_calls.contains(&"Bar"), "calls: {app_calls:?}");
        assert!(!app_calls.contains(&"div"), "calls: {app_calls:?}");

        // Dynamic import/require collected once; the type-position
        // `import('./types')` is excluded.
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["./lazy", "./cjs"], "imports: {specs:?}");
    }
}
