// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! PHP language plugin (tree-sitter-php).
//!
//! Mirrors `src/indexer/plugins/language/php/index.ts` conventions:
//! - class id `path::ClassName#class`, method id `path::ClassName::method#method`
//! - fqn uses `\` for namespaces and `::` for members:
//!   `App\Models\User::find`, `App\helpers\format`

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node, Parser};

use crate::util;
use crate::LanguagePlugin;

const FUNCTION_KINDS: &[&str] = &["function", "method"];

/// Tree-sitter plugin for PHP (`.php`, `.phtml`).
pub struct PhpPlugin;

impl LanguagePlugin for PhpPlugin {
    fn name(&self) -> &'static str {
        "php"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Php]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_php::LANGUAGE_PHP.into();
        let mut parser = Parser::new();
        parser
            .set_language(&language)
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
        extractor.visit_container(root, None);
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
struct ClassCtx {
    index: usize,
    name: String,
    fqn: String,
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

impl<'a> Extractor<'a> {
    /// Walk a program / namespace / declaration-list container.
    fn visit_container(&mut self, node: Node, mut namespace: Option<String>) {
        for i in 0..node.named_child_count() {
            let Some(child) = node.named_child(i as u32) else {
                continue;
            };
            match child.kind() {
                "namespace_definition" => {
                    let ns_name = child
                        .child_by_field_name("name")
                        .map(|n| {
                            util::node_text(n, self.source)
                                .trim()
                                .trim_start_matches('\\')
                                .to_string()
                        })
                        .filter(|s| !s.is_empty());
                    match child.child_by_field_name("body") {
                        Some(body) => self.visit_container(body, ns_name),
                        None => {
                            // Semicolon form: the namespace applies to following siblings.
                            namespace = ns_name;
                        }
                    }
                }
                "function_definition" => {
                    self.add_function(child, namespace.as_deref());
                }
                "class_declaration" => self.add_type(child, "class", namespace.as_deref()),
                "interface_declaration" => self.add_type(child, "interface", namespace.as_deref()),
                "trait_declaration" => self.add_type(child, "trait", namespace.as_deref()),
                "enum_declaration" => self.add_type(child, "enum", namespace.as_deref()),
                _ => {}
            }
        }
    }

    fn add_function(&mut self, node: Node, namespace: Option<&str>) {
        let Some(name) = util::declaration_name(node, self.source) else {
            return;
        };
        let fqn = join_ns(namespace, name, "\\");
        let signature = php_signature(node, self.source);
        let attributes = php_attributes(node, self.source);
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "function",
            Some(fqn),
            None,
            signature,
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.metadata = util::metadata_object(None, &attributes, None);
        self.symbols.push(sym);
    }

    fn add_type(&mut self, node: Node, kind: &str, namespace: Option<&str>) {
        let Some(name) = util::declaration_name(node, self.source) else {
            return;
        };
        let fqn = join_ns(namespace, name, "\\");
        let signature = php_signature(node, self.source);
        let attributes = php_attributes(node, self.source);
        let class_index = self.symbols.len();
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
        // PHP members include the parent name in the id:
        // `path::ClassName::method#method`.
        sym.metadata = util::metadata_object(None, &attributes, None);
        self.symbols.push(sym);

        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        let ctx = ClassCtx {
            index: class_index,
            name: name.to_string(),
            fqn,
        };
        for i in 0..body.named_child_count() {
            let Some(member) = body.named_child(i as u32) else {
                continue;
            };
            match member.kind() {
                "method_declaration" => self.add_member(member, "method", &ctx),
                "enum_case" => self.add_member(member, "enum_case", &ctx),
                "property_declaration" if kind != "enum" => self.add_property(member, &ctx),
                "const_declaration" if kind != "enum" => self.add_constant(member, &ctx),
                _ => {}
            }
        }
    }

    fn add_member(&mut self, node: Node, kind: &str, ctx: &ClassCtx) {
        let Some(name) = util::declaration_name(node, self.source) else {
            return;
        };
        let symbol_id = trace_core::make_member_symbol_id(self.path, &ctx.name, name, kind);
        let fqn = format!("{}::{}", ctx.fqn, name);
        let signature = php_signature(node, self.source);
        let attributes = php_attributes(node, self.source);
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            Some(fqn),
            Some(ctx.index),
            signature,
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = symbol_id;
        sym.metadata = util::metadata_object(None, &attributes, None);
        self.symbols.push(sym);

        if kind == "method" && name == "__construct" {
            self.add_promoted_properties(node, ctx);
        }
    }

    fn add_property(&mut self, node: Node, ctx: &ClassCtx) {
        let Some(element) = direct_named_child(node, "property_element") else {
            return;
        };
        let Some(name) = element
            .child_by_field_name("name")
            .map(|n| util::node_text(n, self.source))
            .or_else(|| {
                direct_named_child(element, "variable_name")
                    .map(|n| util::node_text(n, self.source))
            })
            .map(|text| text.trim().trim_start_matches('$').to_string())
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        let symbol_id = trace_core::make_member_symbol_id(self.path, &ctx.name, &name, "property");
        let fqn = format!("{}::{}", ctx.fqn, name);
        let mut meta = serde_json::Map::new();
        if has_direct_child_kind(node, "readonly_modifier") {
            meta.insert("readonly".into(), serde_json::Value::Bool(true));
        }
        if let Some(visibility) = modifier_text(node, "visibility_modifier", self.source) {
            meta.insert("visibility".into(), serde_json::Value::String(visibility));
        }
        if has_direct_child_kind(node, "static_modifier") {
            meta.insert("static".into(), serde_json::Value::Bool(true));
        }
        if let Some(type_ref) = php_type_ref(node, self.source) {
            meta.insert("type".into(), serde_json::Value::String(type_ref));
        }
        let metadata = if meta.is_empty() {
            None
        } else {
            Some(serde_json::Value::Object(meta))
        };
        self.symbols.push(ExtractedSymbol {
            symbol_id,
            name,
            kind: "property".to_string(),
            fqn: Some(fqn),
            parent_index: Some(ctx.index),
            signature: None,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            line_start: node.start_position().row as i64 + 1,
            line_end: node.end_position().row as i64 + 1,
            metadata,
        });
    }

    fn add_constant(&mut self, node: Node, ctx: &ClassCtx) {
        let visibility = modifier_text(node, "visibility_modifier", self.source);
        let type_node = node
            .child_by_field_name("type")
            .or_else(|| direct_type_child(node));
        let type_text = type_node.map(|n| util::node_text(n, self.source).trim().to_string());
        for i in 0..node.named_child_count() {
            let Some(element) = node.named_child(i as u32) else {
                continue;
            };
            if element.kind() != "const_element" {
                continue;
            }
            let Some(name) = element
                .child_by_field_name("name")
                .map(|n| util::node_text(n, self.source))
                .or_else(|| {
                    direct_named_child(element, "name").map(|n| util::node_text(n, self.source))
                })
                .map(|text| text.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let symbol_id =
                trace_core::make_member_symbol_id(self.path, &ctx.name, &name, "constant");
            let fqn = format!("{}::{}", ctx.fqn, name);
            let mut meta = serde_json::Map::new();
            if let Some(visibility) = &visibility {
                meta.insert(
                    "visibility".into(),
                    serde_json::Value::String(visibility.clone()),
                );
            }
            if let Some(type_text) = &type_text {
                meta.insert("type".into(), serde_json::Value::String(type_text.clone()));
                meta.insert(
                    "minPhpVersion".into(),
                    serde_json::Value::String("8.3".to_string()),
                );
            }
            let metadata = if meta.is_empty() {
                None
            } else {
                Some(serde_json::Value::Object(meta))
            };
            self.symbols.push(ExtractedSymbol {
                symbol_id,
                name,
                kind: "constant".to_string(),
                fqn: Some(fqn),
                parent_index: Some(ctx.index),
                signature: None,
                byte_start: element.start_byte(),
                byte_end: element.end_byte(),
                line_start: element.start_position().row as i64 + 1,
                line_end: element.end_position().row as i64 + 1,
                metadata,
            });
        }
    }

    fn add_promoted_properties(&mut self, method: Node, ctx: &ClassCtx) {
        let Some(params) = method
            .child_by_field_name("parameters")
            .or_else(|| direct_named_child(method, "formal_parameters"))
        else {
            return;
        };
        for i in 0..params.named_child_count() {
            let Some(param) = params.named_child(i as u32) else {
                continue;
            };
            if param.kind() != "property_promotion_parameter" {
                continue;
            }
            let Some(prop_name) = variable_name_of(param, self.source) else {
                continue;
            };
            let symbol_id =
                trace_core::make_member_symbol_id(self.path, &ctx.name, &prop_name, "property");
            let fqn = format!("{}::{}", ctx.fqn, prop_name);
            let mut meta = serde_json::Map::new();
            if has_direct_child_kind(param, "readonly_modifier")
                || param.child_by_field_name("readonly").is_some()
            {
                meta.insert("readonly".into(), serde_json::Value::Bool(true));
            }
            if let Some(visibility) = modifier_text(param, "visibility_modifier", self.source) {
                meta.insert("visibility".into(), serde_json::Value::String(visibility));
            }
            if let Some(type_ref) = php_type_ref(param, self.source) {
                meta.insert("type".into(), serde_json::Value::String(type_ref));
            }
            meta.insert("promoted".into(), serde_json::Value::Bool(true));
            self.symbols.push(ExtractedSymbol {
                symbol_id,
                name: prop_name,
                kind: "property".to_string(),
                fqn: Some(fqn),
                parent_index: Some(ctx.index),
                signature: Some(util::node_text(param, self.source).trim().to_string()),
                byte_start: param.start_byte(),
                byte_end: param.end_byte(),
                line_start: param.start_position().row as i64 + 1,
                line_end: param.end_position().row as i64 + 1,
                metadata: Some(serde_json::Value::Object(meta)),
            });
        }
    }

    fn collect_imports(&mut self, root: Node) {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if node.kind() == "namespace_use_declaration" {
                let line = node.start_position().row as i64 + 1;
                self.collect_use_clauses(node, line);
            }
            for i in (0..node.named_child_count()).rev() {
                if let Some(child) = node.named_child(i as u32) {
                    stack.push(child);
                }
            }
        }
    }

    fn collect_use_clauses(&mut self, node: Node, line: i64) {
        for i in 0..node.named_child_count() {
            let Some(child) = node.named_child(i as u32) else {
                continue;
            };
            match child.kind() {
                "namespace_use_clause" => {
                    let text = util::node_text(child, self.source).trim();
                    let head = text.split(" as ").next().unwrap_or(text).trim();
                    let specifier = head.trim_start_matches('\\').to_string();
                    if !specifier.is_empty() {
                        self.imports.push(ImportRef { specifier, line });
                    }
                }
                "namespace_use_group" => self.collect_use_clauses(child, line),
                "namespace_use_group_clause" => {
                    let text = util::node_text(child, self.source).trim();
                    let specifier = text.split(" as ").next().unwrap_or(text).trim().to_string();
                    if !specifier.is_empty() {
                        self.imports.push(ImportRef { specifier, line });
                    }
                }
                _ => {}
            }
        }
    }
}

fn join_ns(namespace: Option<&str>, name: &str, sep: &str) -> String {
    match namespace {
        Some(ns) if !ns.is_empty() => format!("{ns}{sep}{name}"),
        _ => name.to_string(),
    }
}

fn direct_named_child<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i as u32) {
            if child.kind() == kind {
                return Some(child);
            }
        }
    }
    None
}

fn has_direct_child_kind(node: Node, kind: &str) -> bool {
    direct_named_child(node, kind).is_some()
}

fn modifier_text(node: Node, kind: &str, source: &str) -> Option<String> {
    let child = direct_named_child(node, kind).or_else(|| {
        // Some promoted parameters expose `visibility`/`readonly` as fields.
        let field = match kind {
            "visibility_modifier" => "visibility",
            "readonly_modifier" => "readonly",
            _ => return None,
        };
        node.child_by_field_name(field)
    })?;
    let text = util::node_text(child, source).trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn direct_type_child<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    for i in 0..node.named_child_count() {
        let Some(child) = node.named_child(i as u32) else {
            continue;
        };
        if matches!(
            child.kind(),
            "named_type"
                | "optional_type"
                | "primitive_type"
                | "union_type"
                | "intersection_type"
                | "disjunctive_normal_form_type"
        ) {
            return Some(child);
        }
    }
    None
}

fn php_type_ref(node: Node, source: &str) -> Option<String> {
    let type_node = node
        .child_by_field_name("type")
        .or_else(|| direct_type_child(node))?;
    extract_simple_type_ref(type_node, source)
}

fn extract_simple_type_ref(node: Node, source: &str) -> Option<String> {
    match node.kind() {
        "named_type" => {
            for i in 0..node.named_child_count() {
                let child = node.named_child(i as u32)?;
                if matches!(child.kind(), "name" | "qualified_name") {
                    let text = util::node_text(child, source).trim();
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
            }
            None
        }
        "optional_type" => node
            .named_child(0)
            .and_then(|inner| extract_simple_type_ref(inner, source)),
        "type" => node
            .named_child(0)
            .and_then(|inner| extract_simple_type_ref(inner, source)),
        _ => None,
    }
}

fn variable_name_of(node: Node, source: &str) -> Option<String> {
    if let Some(name_node) = node.child_by_field_name("name") {
        if let Some(text) = find_variable_name_text(name_node, source) {
            return Some(text);
        }
    }
    find_variable_name_text(node, source)
}

fn find_variable_name_text(node: Node, source: &str) -> Option<String> {
    if node.kind() == "variable_name" {
        let text = util::node_text(node, source)
            .trim()
            .trim_start_matches('$')
            .to_string();
        return if text.is_empty() { None } else { Some(text) };
    }
    for i in 0..node.named_child_count() {
        if let Some(child) = node.named_child(i as u32) {
            if let Some(text) = find_variable_name_text(child, source) {
                return Some(text);
            }
        }
    }
    None
}

/// First non-attribute line of a PHP declaration, body opener stripped.
fn php_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("#[") {
            continue;
        }
        let without_body = match trimmed.find('{') {
            Some(idx) if idx > 0 => &trimmed[..idx],
            _ => trimmed,
        };
        let cleaned = without_body
            .trim_end_matches(';')
            .trim_end_matches('{')
            .trim();
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.chars().count() > 240 {
            let truncated: String = cleaned.chars().take(240).collect();
            return Some(format!("{truncated}…"));
        }
        return Some(cleaned.to_string());
    }
    None
}

/// Names of PHP attributes on a declaration: `#[Route('/x'), IsGranted]`.
fn php_attributes(node: Node, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for i in 0..node.named_child_count() {
        let Some(child) = node.named_child(i as u32) else {
            continue;
        };
        if child.kind() != "attribute_list" {
            continue;
        }
        let raw = util::node_text(child, source).trim();
        let inner = raw.trim_start_matches("#[").trim_end_matches(']').trim();
        for group in split_top_level(inner) {
            let name = group
                .trim()
                .split('(')
                .next()
                .unwrap_or("")
                .trim()
                .trim_start_matches('\\');
            if !name.is_empty() {
                out.push(name.rsplit('\\').next().unwrap_or(name).to_string());
            }
        }
    }
    out
}

/// Split by commas that are not inside parentheses/brackets/quotes.
fn split_top_level(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match ch {
            '\'' | '"' if quote == Some(ch) => {
                quote = None;
                current.push(ch);
            }
            '\'' | '"' if quote.is_none() => {
                quote = Some(ch);
                current.push(ch);
            }
            '(' | '[' => {
                depth += 1;
                current.push(ch);
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            ',' if depth == 0 && quote.is_none() => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
}

fn walk_calls(node: Node, source: &str, symbols: &[ExtractedSymbol], calls: &mut Vec<CallSite>) {
    match node.kind() {
        "function_call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                let callee = php_callee_name(function, source);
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
        "member_call_expression" | "nullsafe_member_call_expression" | "scoped_call_expression" => {
            if let Some(name) = node.child_by_field_name("name") {
                let callee = php_callee_name(name, source);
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

fn php_callee_name(node: Node, source: &str) -> Option<String> {
    match node.kind() {
        "name" => {
            let text = util::node_text(node, source).trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        "qualified_name" => {
            let text = util::node_text(node, source).trim();
            let last = text.rsplit('\\').next().unwrap_or(text);
            if last.is_empty() {
                None
            } else {
                Some(last.to_string())
            }
        }
        "variable_name" => None,
        _ => {
            let text = util::node_text(node, source).trim();
            if util::is_identifier_like(text) {
                Some(text.to_string())
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        PhpPlugin.parse("app/Models/User.php", src).unwrap()
    }

    #[test]
    fn extracts_php_symbols_and_fqns() {
        let src = r#"<?php

namespace App\Models;

use App\Contracts\Authenticatable;
use Illuminate\Database\Eloquent\Model as EloquentModel;

#[AllowDynamicProperties]
class User extends Model implements Authenticatable
{
    public function __construct(private string $email) {}

    #[Route('/users/{id}')]
    public function find(int $id): ?self
    {
        return $this->remember($id);
    }
}

enum Status: string
{
    case Active = 'active';
    case Banned = 'banned';
}

function helper_fn(): void {}
"#;
        let parsed = parse(src);
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let class = by_id("app/Models/User.php::User#class").expect("class");
        assert_eq!(class.fqn.as_deref(), Some("App\\Models\\User"));
        assert_eq!(class.kind, "class");
        assert!(class.metadata.as_ref().unwrap()["decorators"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "AllowDynamicProperties"));

        let ctor = by_id("app/Models/User.php::User::__construct#method").expect("ctor");
        assert_eq!(ctor.kind, "method");
        assert_eq!(ctor.fqn.as_deref(), Some("App\\Models\\User::__construct"));

        let find = by_id("app/Models/User.php::User::find#method").expect("find");
        assert_eq!(find.fqn.as_deref(), Some("App\\Models\\User::find"));
        let class_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "app/Models/User.php::User#class")
            .unwrap();
        assert_eq!(find.parent_index, Some(class_idx));

        let enum_sym = by_id("app/Models/User.php::Status#enum").expect("enum");
        assert_eq!(enum_sym.fqn.as_deref(), Some("App\\Models\\Status"));
        assert!(by_id("app/Models/User.php::Status::Active#enum_case").is_some());

        let func = by_id("app/Models/User.php::helper_fn#function").expect("function");
        assert_eq!(func.fqn.as_deref(), Some("App\\Models\\helper_fn"));

        // `$this->remember($id)` is a member call attributed to `find`.
        let find_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "app/Models/User.php::User::find#method")
            .unwrap();
        assert!(
            parsed
                .calls
                .iter()
                .any(|c| c.callee == "remember" && c.caller_index == Some(find_idx)),
            "calls: {:?}",
            parsed.calls
        );

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert!(specs.contains(&"App\\Contracts\\Authenticatable"));
        assert!(specs.contains(&"Illuminate\\Database\\Eloquent\\Model"));
    }

    #[test]
    fn extracts_php_properties_constants_and_promoted_properties() {
        let src = r#"<?php

namespace App\Models;

class User
{
    public const string STATUS_ACTIVE = 'active';
    protected static ?int $count = 0;
    private readonly Account $owner;
    private string $name;

    public function __construct(
        private string $email,
        #[Inject] public readonly LoggerInterface $logger,
        int $plain = 0,
    ) {}
}
"#;
        let parsed = PhpPlugin.parse("app/Models/User.php", src).unwrap();
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        let by_name_kind = |name: &str, kind: &str| {
            parsed
                .symbols
                .iter()
                .find(|s| s.name == name && s.kind == kind)
        };

        let constant =
            by_id("app/Models/User.php::User::STATUS_ACTIVE#constant").expect("class constant");
        assert_eq!(
            constant.fqn.as_deref(),
            Some("App\\Models\\User::STATUS_ACTIVE")
        );
        assert_eq!(constant.metadata.as_ref().unwrap()["visibility"], "public");
        assert_eq!(constant.metadata.as_ref().unwrap()["type"], "string");
        assert_eq!(constant.metadata.as_ref().unwrap()["minPhpVersion"], "8.3");

        let count = by_name_kind("count", "property").expect("static property");
        assert_eq!(count.metadata.as_ref().unwrap()["visibility"], "protected");
        assert_eq!(count.metadata.as_ref().unwrap()["static"], true);

        let owner = by_name_kind("owner", "property").expect("typed property");
        assert_eq!(owner.metadata.as_ref().unwrap()["readonly"], true);
        assert_eq!(owner.metadata.as_ref().unwrap()["type"], "Account");

        let email = by_name_kind("email", "property").expect("promoted property");
        assert_eq!(email.metadata.as_ref().unwrap()["promoted"], true);
        assert_eq!(email.metadata.as_ref().unwrap()["visibility"], "private");
        assert!(email.signature.as_deref().unwrap().contains("$email"));

        let logger = by_id("app/Models/User.php::User::logger#property")
            .expect("promoted readonly promoted property");
        assert_eq!(logger.metadata.as_ref().unwrap()["promoted"], true);
        assert_eq!(logger.metadata.as_ref().unwrap()["readonly"], true);
        assert_eq!(logger.metadata.as_ref().unwrap()["type"], "LoggerInterface");
        assert!(!parsed.symbols.iter().any(|s| s.name == "plain"));
    }

    #[test]
    fn parses_file_without_php_tag_and_braced_namespace() {
        let src = "<?php\nnamespace App\\Http\\Controllers {\n    class HomeController {\n        public function index() { return view('home'); }\n    }\n}\n";
        let parsed = PhpPlugin
            .parse("app/Http/Controllers/HomeController.php", src)
            .unwrap();
        let method = parsed
            .symbols
            .iter()
            .find(|s| s.name == "index")
            .expect("index method");
        assert_eq!(
            method.fqn.as_deref(),
            Some("App\\Http\\Controllers\\HomeController::index")
        );
        assert!(parsed.calls.iter().any(|c| c.callee == "view"));
    }
}
