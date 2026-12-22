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
