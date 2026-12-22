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

use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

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

        let fields = FieldIds::new(&ts_language);
        let tree = util::parse_tree(ts_language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();
        let mut extractor = Extractor {
            path,
            source,
            fields,
            symbols: Vec::new(),
            imports: Vec::new(),
        };
        extractor.visit_children(root, None);
        let symbols = extractor.symbols;
        let mut imports = extractor.imports;
        let symbol_index = util::EnclosingSymbolIndex::new(&symbols, FUNCTION_KINDS);
        let mut calls = Vec::new();
        let mut dynamic_imports = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();

        // Single pre-order pass for call sites, static imports and dynamic
        // imports (static imports first, then dynamic, matching the previous
        // multi-pass output order).
        let mut cursor = root.walk();
        util::walk_named(root, &mut cursor, |node, ancestors| {
            match node.kind() {
                "call_expression" => {
                    if let Some(function) = node.child_by_field_id(fields.function) {
                        let callee = callee_name(function, source, 0, &fields);
                        util::push_call_indexed(
                            &mut calls,
                            &symbol_index,
                            node.start_byte(),
                            node.start_position().row as i64 + 1,
                            callee,
                        );
                        // WP-B3 TS extra: dynamic `import('./x')` and CommonJS
                        // `require('./x')`, de-duplicated among themselves.
                        let is_require = function.kind() == "identifier"
                            && util::node_text(function, source).trim() == "require";
                        let is_dynamic_import = function.kind() == "import";
                        if (is_require || is_dynamic_import) && !is_in_type_position(ancestors) {
                            if let Some(arguments) = node.child_by_field_id(fields.arguments) {
                                if let Some(first) = arguments.named_child(0) {
                                    if matches!(first.kind(), "string" | "template_string") {
                                        let raw =
                                            util::strip_quotes_str(util::node_text(first, source));
                                        if !raw.is_empty()
                                            && !raw.contains("${")
                                            && seen.insert(raw)
                                        {
                                            dynamic_imports.push(ImportRef {
                                                specifier: raw.to_string(),
                                                line: node.start_position().row as i64 + 1,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                "new_expression" => {
                    if let Some(constructor) = node.child_by_field_id(fields.constructor) {
                        let callee = callee_name(constructor, source, 0, &fields);
                        util::push_call_indexed(
                            &mut calls,
                            &symbol_index,
                            node.start_byte(),
                            node.start_position().row as i64 + 1,
                            callee,
                        );
                    }
                }
                "jsx_opening_element" | "jsx_self_closing_element" => {
                    if let Some(name_node) = node.child_by_field_id(fields.name) {
                        let callee = jsx_callee_name(name_node, source, &fields);
                        util::push_call_indexed(
                            &mut calls,
                            &symbol_index,
                            node.start_byte(),
                            node.start_position().row as i64 + 1,
                            callee,
                        );
                    }
                }
                "import_statement" | "export_statement" => {
                    if let Some(source_node) = node.child_by_field_id(fields.source) {
                        let specifier =
                            util::strip_quotes_str(util::node_text(source_node, source));
                        if !specifier.is_empty() {
                            imports.push(ImportRef {
                                specifier: specifier.to_string(),
                                line: node.start_position().row as i64 + 1,
                            });
                        }
                    }
                }
                _ => {}
            }
            true
        });
        imports.extend(dynamic_imports);

        Ok(ParsedFile {
            symbols,
            calls,
            imports,
        })
    }
}

#[derive(Clone, Copy)]
struct FieldIds {
    name: u16,
    body: u16,
    value: u16,
    source: u16,
    function: u16,
    arguments: u16,
    constructor: u16,
    property: u16,
    object: u16,
}

impl FieldIds {
    fn new(language: &TsLanguage) -> Self {
        Self {
            name: util::field_id(language, "name"),
            body: util::field_id(language, "body"),
            value: util::field_id(language, "value"),
            source: util::field_id(language, "source"),
            function: util::field_id(language, "function"),
            arguments: util::field_id(language, "arguments"),
            constructor: util::field_id(language, "constructor"),
            property: util::field_id(language, "property"),
            object: util::field_id(language, "object"),
        }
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
    fields: FieldIds,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

impl<'a> Extractor<'a> {
    fn visit_children(&mut self, node: Node<'a>, parent: Option<&ParentCtx>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.visit(child, parent, node);
        }
    }

    fn visit(&mut self, node: Node<'a>, parent: Option<&ParentCtx>, parent_node: Node<'a>) {
        match node.kind() {
            "export_statement" => {
                // `export default function () {}` / `export default class {}`
                // parse as `value: (function_expression | class)` with no
                // declaration name; expose them as kind function/class named
                // `default`.
                if let Some(value) = node.child_by_field_id(self.fields.value) {
                    match value.kind() {
                        "function_expression" | "generator_function" => {
                            self.add_default_export(value, "function");
                        }
                        "class" => {
                            if let Some(ctx) = self.add_default_export(value, "class") {
                                if let Some(body) = value.child_by_field_id(self.fields.body) {
                                    self.visit_children(body, Some(&ctx));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                self.visit_children(node, parent);
            }
            "function_declaration" | "generator_function_declaration" => {
                self.add_symbol(node, "function", parent, Some(parent_node));
            }
            "class_declaration" | "abstract_class_declaration" => {
                if let Some(ctx) = self.add_symbol(node, "class", parent, Some(parent_node)) {
                    if let Some(body) = node.child_by_field_id(self.fields.body) {
                        self.visit_children(body, Some(&ctx));
                    }
                }
            }
            "method_definition" => {
                // Only class/interface members carry a parent context.
                if parent.is_some() {
                    self.add_member(node, "method", parent, parent_node);
                }
            }
            // Interface and abstract-class member signatures (method_signature,
            // abstract_method_signature, property_signature) are intentionally
            // not emitted: the TS plugin keeps interfaces as a single symbol
            // and the WP-C outline contract (`wp_c_get_outline_auth.json`)
            // pins that behavior. Revisit with a coordinated snapshot change.
            "interface_declaration" => {
                self.add_symbol(node, "interface", parent, Some(parent_node));
            }
            "type_alias_declaration" => {
                self.add_symbol(node, "type", parent, Some(parent_node));
            }
            "enum_declaration" => {
                self.add_symbol(node, "enum", parent, Some(parent_node));
            }
            "internal_module" => {
                if let Some(ctx) = self.add_symbol(node, "namespace", parent, Some(parent_node)) {
                    let body = node
                        .child_by_field_id(self.fields.body)
                        .or_else(|| find_child_of_kind(node, "statement_block"));
                    if let Some(body) = body {
                        self.visit_children(body, Some(&ctx));
                    }
                }
            }
            "lexical_declaration" | "variable_declaration" => {
                self.add_variable_declaration(node, parent, parent_node);
            }
            _ => {}
        }
    }

    fn add_symbol(
        &mut self,
        node: Node<'a>,
        kind: &str,
        parent: Option<&ParentCtx>,
        parent_node: Option<Node<'a>>,
    ) -> Option<ParentCtx> {
        let name = util::declaration_name_by_id(node, self.fields.name, self.source)?;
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
        let decorators = decorators_of(node, self.source, parent_node);
        let exported = parent_node
            .map(|p| p.kind() == "export_statement")
            .unwrap_or(false);
        let metadata = util::metadata_object(exported.then_some(true), &decorators, None);
        let idx = self.symbols.len();
        self.symbols.push(ExtractedSymbol {
            symbol_id,
            name: name.to_string(),
            kind: kind.to_string(),
            fqn: Some(fqn.clone()),
            parent_index: parent.map(|p| p.index),
            signature,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            line_start: node.start_position().row as i64 + 1,
            line_end: node.end_position().row as i64 + 1,
            metadata,
        });
        Some(ParentCtx {
            index: idx,
            name: name.to_string(),
            fqn,
            is_class: kind == "class",
        })
    }

    fn add_default_export(&mut self, node: Node<'a>, kind: &str) -> Option<ParentCtx> {
        let name = "default";
        let symbol_id = trace_core::make_symbol_id(self.path, name, kind);
        let fqn = "default".to_string();
        let signature = util::header_signature(node, self.source, 240);
        let metadata = util::metadata_object(Some(true), &[], None);
        let idx = self.symbols.len();
        self.symbols.push(ExtractedSymbol {
            symbol_id,
            name: name.to_string(),
            kind: kind.to_string(),
            fqn: Some(fqn.clone()),
            parent_index: None,
            signature,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            line_start: node.start_position().row as i64 + 1,
            line_end: node.end_position().row as i64 + 1,
            metadata,
        });
        Some(ParentCtx {
            index: idx,
            name: name.to_string(),
            fqn,
            is_class: kind == "class",
        })
    }

    fn add_member(
        &mut self,
        node: Node<'a>,
        kind: &str,
        parent: Option<&ParentCtx>,
        parent_node: Node<'a>,
    ) -> Option<ParentCtx> {
        let p = parent?;
        let name = util::declaration_name_by_id(node, self.fields.name, self.source)?;
        let symbol_id = trace_core::make_member_symbol_id(self.path, &p.name, name, kind);
        let fqn = if p.fqn.is_empty() {
            name.to_string()
        } else {
            format!("{}.{}", p.fqn, name)
        };
        let signature = util::header_signature(node, self.source, 240);
        let decorators = decorators_of(node, self.source, Some(parent_node));
        let metadata = util::metadata_object(None, &decorators, None);
        let idx = self.symbols.len();
        self.symbols.push(ExtractedSymbol {
            symbol_id,
            name: name.to_string(),
            kind: kind.to_string(),
            fqn: Some(fqn.clone()),
            parent_index: Some(p.index),
            signature,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            line_start: node.start_position().row as i64 + 1,
            line_end: node.end_position().row as i64 + 1,
            metadata,
        });
        Some(ParentCtx {
            index: idx,
            name: name.to_string(),
            fqn,
            is_class: false,
        })
    }

    fn add_variable_declaration(
        &mut self,
        node: Node<'a>,
        parent: Option<&ParentCtx>,
        parent_node: Node<'a>,
    ) {
        let signature = util::header_signature(node, self.source, 240);
        let exported = parent_node.kind() == "export_statement";
        let mut cursor = node.walk();
        for declarator in node.named_children(&mut cursor) {
            if declarator.kind() != "variable_declarator" {
                continue;
            }
            let Some(name_node) = declarator.child_by_field_id(self.fields.name) else {
                continue;
            };
            if name_node.kind() != "identifier" {
                continue;
            }
            let name = util::node_text(name_node, self.source).trim();
            if name.is_empty() || name == "__proto__" {
                continue;
            }
            let value_node = declarator.child_by_field_id(self.fields.value);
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
            self.symbols.push(ExtractedSymbol {
                symbol_id,
                name: name.to_string(),
                kind: kind.to_string(),
                fqn: Some(fqn.clone()),
                parent_index: parent.map(|p| p.index),
                signature: signature.clone(),
                byte_start: node.start_byte(),
                byte_end: node.end_byte(),
                line_start: node.start_position().row as i64 + 1,
                line_end: node.end_position().row as i64 + 1,
                metadata: util::metadata_object(exported.then_some(true), &[], None),
            });

            // `const Foo = class { bar() {} }`: emit `Foo#class` and extract
            // its methods with the new class as parent (mirrors TS
            // `extractVariable`).
            if let Some(value) = value_node {
                if value.kind() == "class" {
                    if let Some(body) = value.child_by_field_id(self.fields.body) {
                        let ctx = ParentCtx {
                            index: idx,
                            name: name.to_string(),
                            fqn,
                            is_class: true,
                        };
                        self.visit_children(body, Some(&ctx));
                    }
                }
            }
        }
    }
}

/// Port of the TS helpers' `isInTypePosition`: true when an ancestor
/// (within 12 levels) is a type-context node, e.g. the call inside
/// `type T = import('./x').Foo` is a type query, not a runtime import.
/// `ancestors` is root-first (`ancestors.last()` is the immediate parent).
fn is_in_type_position(ancestors: &[Node]) -> bool {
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
    for parent in ancestors.iter().rev().take(12) {
        let kind = parent.kind();
        if kind.ends_with("_type")
            || kind.starts_with("type_")
            || TYPE_POSITION_NODES.contains(&kind)
        {
            return true;
        }
    }
    false
}

fn find_child_of_kind<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|child| child.kind() == kind);
    found
}

fn decorators_of(node: Node, source: &str, parent_node: Option<Node>) -> Vec<String> {
    // Decorators can be: direct children (non-exported class), children of the
    // wrapping `export_statement`, or preceding siblings on the method's
    // `class_body` (tree-sitter-typescript attaches `@Get()` there).
    let mut nodes: Vec<Node> = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "decorator" {
                nodes.push(child);
            }
        }
    }
    if let Some(parent) = parent_node {
        if parent.kind() == "export_statement" {
            let mut cursor = parent.walk();
            for child in parent.named_children(&mut cursor) {
                if child.kind() == "decorator" {
                    nodes.push(child);
                }
            }
        }
    }
    let mut prev_nodes: Vec<Node> = Vec::new();
    let mut prev = node.prev_named_sibling();
    while let Some(sibling) = prev {
        if sibling.kind() == "decorator" {
            prev_nodes.push(sibling);
            prev = sibling.prev_named_sibling();
        } else {
            break;
        }
    }
    prev_nodes.reverse();
    nodes.extend(prev_nodes);
    if nodes.is_empty() {
        return Vec::new();
    }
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

/// Best-effort callee name: `foo()` → `foo`, `obj.bar()` → `bar`,
/// `(expr).baz()` / `a?.b()` unwrap to the final property identifier.
fn callee_name<'a>(
    node: Node<'a>,
    source: &'a str,
    depth: usize,
    fields: &FieldIds,
) -> Option<&'a str> {
    if depth > 4 {
        return None;
    }
    match node.kind() {
        "identifier" | "property_identifier" | "private_property_identifier" => {
            let text = util::node_text(node, source).trim();
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        }
        "member_expression" => node
            .child_by_field_id(fields.property)
            .and_then(|p| callee_name(p, source, depth + 1, fields)),
        "non_null_expression" | "parenthesized_expression" => node
            .named_child(0)
            .and_then(|c| callee_name(c, source, depth + 1, fields)),
        "call_expression" => node
            .child_by_field_id(fields.function)
            .and_then(|f| callee_name(f, source, depth + 1, fields)),
        _ => None,
    }
}

/// Component name for a JSX element: `<Button>` -> `Button`,
/// `<Foo.Bar>` -> `Bar`. Lowercase/native tags yield `None`.
fn jsx_callee_name<'a>(node: Node<'a>, source: &'a str, fields: &FieldIds) -> Option<&'a str> {
    fn starts_uppercase(text: &str) -> bool {
        text.chars().next().is_some_and(|c| c.is_uppercase())
    }
    match node.kind() {
        "identifier" => {
            let text = util::node_text(node, source).trim();
            if starts_uppercase(text) {
                Some(text)
            } else {
                None
            }
        }
        "member_expression" => {
            let object = node.child_by_field_id(fields.object)?;
            if !starts_uppercase(util::node_text(object, source).trim()) {
                return None;
            }
            let property = node.child_by_field_id(fields.property)?;
            let text = util::node_text(property, source).trim();
            if text.is_empty() {
                None
            } else {
                Some(text)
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
                Some(last)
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
    fn emits_jsx_component_calls_and_dynamic_imports_without_interface_members() {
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

        // Interface/abstract member signatures stay unemitted, matching the
        // TS plugin and the pinned WP-C outline contract.
        assert!(by_id("src/App.tsx::Service#interface").is_some());
        assert!(by_id("src/App.tsx::Service::start#method").is_none());
        assert!(by_id("src/App.tsx::Service::name#property").is_none());
        assert!(by_id("src/App.tsx::Base#class").is_some());
        assert!(by_id("src/App.tsx::Base::run#method").is_none());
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
