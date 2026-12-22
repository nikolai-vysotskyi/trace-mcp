// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Ruby language plugin (tree-sitter-ruby).
//!
//! Mirrors `src/indexer/plugins/language/ruby/index.ts`:
//! - classes `path::Name#class` (nested: `path::Outer::Name#class`), modules as
//!   kind `namespace`, methods `path::Class::name#method`, `def self.x` as
//!   `self.x` with `metadata.static = true`
//! - `attr_accessor`/`attr_reader`/`attr_writer` as kind `property`
//! - constant assignments as kind `constant`
//! - `include`/`extend`/`prepend` mixins as metadata
//! - `require` / `require_relative` imports (import specifiers)
//! - `minRubyVersion` source detection (file-level metadata not yet carried by
//!   the scaffold's `ParsedFile` contract; detector exposed for tests)

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use tree_sitter::{Language as TsLanguage, Node, Parser};

use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};

use crate::util;
use crate::LanguagePlugin;

fn named_children<'tree>(node: Node<'tree>) -> Vec<Node<'tree>> {
    let mut cursor = node.walk();
    let mut out = Vec::new();
    for child in node.named_children(&mut cursor) {
        out.push(child);
    }
    out
}

const LANGS: &[Language] = &[Language::Ruby];

/// Tree-sitter plugin for Ruby (`.rb`, `.rake`).
pub struct RubyPlugin;

impl LanguagePlugin for RubyPlugin {
    fn name(&self) -> &'static str {
        "ruby"
    }

    fn languages(&self) -> &'static [Language] {
        LANGS
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_ruby::LANGUAGE.into();
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .map_err(|e| TraceError::Parse(format!("set_language: {e}")))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();

        let mut symbols = Vec::new();
        walk_node(root, path, source, &[], &mut symbols);
        let imports = extract_imports(root, source);

        Ok(ParsedFile {
            symbols,
            calls: Vec::new(),
            imports,
        })
    }
}

fn get_node_name<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    let name_node = node.child_by_field_name("name")?;
    let text = util::node_text(name_node, source);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn finalize_meta(meta: Map<String, Value>) -> Option<Value> {
    if meta.is_empty() {
        None
    } else {
        Some(Value::Object(meta))
    }
}

/// First line of the node text, trimmed.
fn extract_signature(node: Node, source: &str) -> String {
    util::node_text(node, source)
        .split('\n')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

fn truncate_chars(input: &str, max: usize) -> String {
    input.chars().take(max).collect()
}

fn join_namespace(parts: &[String]) -> String {
    parts.join("::")
}

struct Mixins {
    include: Vec<String>,
    extend: Vec<String>,
    prepend: Vec<String>,
}

fn extract_mixins(body: Node, source: &str) -> Mixins {
    let mut mixins = Mixins {
        include: Vec::new(),
        extend: Vec::new(),
        prepend: Vec::new(),
    };
    for child in named_children(body) {
        if child.kind() != "call" {
            continue;
        }
        let Some(method_node) = child.child_by_field_name("method") else {
            continue;
        };
        let method_name = util::node_text(method_node, source);
        if !matches!(method_name, "include" | "extend" | "prepend") {
            continue;
        }
        let Some(args) = child.child_by_field_name("arguments") else {
            continue;
        };
        for arg in named_children(args) {
            if matches!(arg.kind(), "constant" | "scope_resolution") {
                let value = util::node_text(arg, source).to_string();
                match method_name {
                    "include" => mixins.include.push(value),
                    "extend" => mixins.extend.push(value),
                    "prepend" => mixins.prepend.push(value),
                    _ => {}
                }
            }
        }
    }
    mixins
}

fn extract_superclass(node: Node, source: &str) -> Option<String> {
    let super_node = node.child_by_field_name("superclass")?;
    let raw = util::node_text(super_node, source).trim();
    let stripped = raw.strip_prefix('<').unwrap_or(raw).trim();
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

fn walk_node(
    node: Node,
    path: &str,
    source: &str,
    namespace_parts: &[String],
    symbols: &mut Vec<ExtractedSymbol>,
) {
    for child in named_children(node) {
        match child.kind() {
            "class" => extract_class(child, path, source, namespace_parts, symbols),
            "module" => extract_module(child, path, source, namespace_parts, symbols),
            "method" => extract_top_level_method(child, path, source, namespace_parts, symbols),
            "assignment" => {
                extract_top_level_constant(child, path, source, namespace_parts, symbols)
            }
            _ => {}
        }
    }
}

fn extract_class(
    node: Node,
    path: &str,
    source: &str,
    namespace_parts: &[String],
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let Some(name) = get_node_name(node, source) else {
        return;
    };
    let name = name.to_string();
    let mut parts = namespace_parts.to_vec();
    parts.push(name.clone());

    let symbol_id = if namespace_parts.is_empty() {
        trace_core::make_symbol_id(path, &name, "class")
    } else {
        trace_core::make_member_symbol_id(path, &join_namespace(namespace_parts), &name, "class")
    };

    let body = node.child_by_field_name("body").unwrap_or(node);
    let mut meta = Map::new();
    if let Some(superclass) = extract_superclass(node, source) {
        meta.insert("extends".into(), json!(superclass));
    }
    let mixins = extract_mixins(body, source);
    if !mixins.include.is_empty() {
        meta.insert("includes".into(), json!(mixins.include));
    }
    if !mixins.extend.is_empty() {
        meta.insert("extends_modules".into(), json!(mixins.extend));
    }
    if !mixins.prepend.is_empty() {
        meta.insert("prepends".into(), json!(mixins.prepend));
    }

    let container_index = symbols.len();
    let mut sym = ExtractedSymbol::new(
        path,
        name.clone(),
        "class",
        Some(join_namespace(&parts)),
        None,
        Some(extract_signature(node, source)),
        node.start_byte(),
        node.end_byte(),
        node.start_position().row as i64 + 1,
        node.end_position().row as i64 + 1,
    );
    sym.symbol_id = symbol_id;
    sym.metadata = finalize_meta(meta);
    symbols.push(sym);

    extract_methods(body, path, source, &name, container_index, &parts, symbols);
    extract_attributes(body, path, source, &name, container_index, &parts, symbols);
    extract_constants(body, path, source, &name, container_index, &parts, symbols);
    // Follows the TS plugin: re-walks the body for nested classes/modules
    // (which also re-emits direct methods/constants under their namespace).
    walk_node(body, path, source, &parts, symbols);
}

fn extract_module(
    node: Node,
    path: &str,
    source: &str,
    namespace_parts: &[String],
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let Some(name) = get_node_name(node, source) else {
        return;
    };
    let name = name.to_string();
    let mut parts = namespace_parts.to_vec();
    parts.push(name.clone());

    let symbol_id = if namespace_parts.is_empty() {
        trace_core::make_symbol_id(path, &name, "namespace")
    } else {
        trace_core::make_member_symbol_id(
            path,
            &join_namespace(namespace_parts),
            &name,
            "namespace",
        )
    };

    let body = node.child_by_field_name("body").unwrap_or(node);
    let mut meta = Map::new();
    let mixins = extract_mixins(body, source);
    if !mixins.include.is_empty() {
        meta.insert("includes".into(), json!(mixins.include));
    }
    if !mixins.extend.is_empty() {
        meta.insert("extends_modules".into(), json!(mixins.extend));
    }

    let container_index = symbols.len();
    let mut sym = ExtractedSymbol::new(
        path,
        name.clone(),
        "namespace",
        Some(join_namespace(&parts)),
        None,
        Some(extract_signature(node, source)),
        node.start_byte(),
        node.end_byte(),
        node.start_position().row as i64 + 1,
        node.end_position().row as i64 + 1,
    );
    sym.symbol_id = symbol_id;
    sym.metadata = finalize_meta(meta);
    symbols.push(sym);

    extract_methods(body, path, source, &name, container_index, &parts, symbols);
    extract_attributes(body, path, source, &name, container_index, &parts, symbols);
    extract_constants(body, path, source, &name, container_index, &parts, symbols);
    walk_node(body, path, source, &parts, symbols);
}

fn extract_methods(
    body: Node,
    path: &str,
    source: &str,
    container_name: &str,
    container_index: usize,
    namespace_parts: &[String],
    symbols: &mut Vec<ExtractedSymbol>,
) {
    for child in named_children(body) {
        match child.kind() {
            "method" => {
                let Some(name) = get_node_name(child, source) else {
                    continue;
                };
                let fqn = format!("{}.{}", join_namespace(namespace_parts), name);
                let mut sym = ExtractedSymbol::new(
                    path,
                    name,
                    "method",
                    Some(fqn),
                    Some(container_index),
                    Some(extract_signature(child, source)),
                    child.start_byte(),
                    child.end_byte(),
                    child.start_position().row as i64 + 1,
                    child.end_position().row as i64 + 1,
                );
                sym.symbol_id =
                    trace_core::make_member_symbol_id(path, container_name, name, "method");
                symbols.push(sym);
            }
            "singleton_method" => {
                let Some(name_node) = child.child_by_field_name("name") else {
                    continue;
                };
                let raw_name = util::node_text(name_node, source);
                let name = format!("self.{raw_name}");
                let fqn = format!("{}.{}", join_namespace(namespace_parts), name);
                let mut sym = ExtractedSymbol::new(
                    path,
                    name.clone(),
                    "method",
                    Some(fqn),
                    Some(container_index),
                    Some(extract_signature(child, source)),
                    child.start_byte(),
                    child.end_byte(),
                    child.start_position().row as i64 + 1,
                    child.end_position().row as i64 + 1,
                );
                sym.symbol_id =
                    trace_core::make_member_symbol_id(path, container_name, &name, "method");
                sym.metadata = Some(json!({ "static": true }));
                symbols.push(sym);
            }
            _ => {}
        }
    }
}

fn extract_attributes(
    body: Node,
    path: &str,
    source: &str,
    container_name: &str,
    container_index: usize,
    namespace_parts: &[String],
    symbols: &mut Vec<ExtractedSymbol>,
) {
    for child in named_children(body) {
        if child.kind() != "call" {
            continue;
        }
        let Some(method_node) = child.child_by_field_name("method") else {
            continue;
        };
        let method_name = util::node_text(method_node, source);
        if !matches!(method_name, "attr_accessor" | "attr_reader" | "attr_writer") {
            continue;
        }
        let Some(args) = child.child_by_field_name("arguments") else {
            continue;
        };
        for arg in named_children(args) {
            if !matches!(arg.kind(), "simple_symbol" | "symbol") {
                continue;
            }
            let raw = util::node_text(arg, source);
            let attr_name = raw.strip_prefix(':').unwrap_or(raw);
            if attr_name.is_empty() {
                continue;
            }
            let fqn = format!("{}.{}", join_namespace(namespace_parts), attr_name);
            let mut sym = ExtractedSymbol::new(
                path,
                attr_name,
                "property",
                Some(fqn),
                Some(container_index),
                None,
                arg.start_byte(),
                arg.end_byte(),
                arg.start_position().row as i64 + 1,
                arg.end_position().row as i64 + 1,
            );
            sym.symbol_id =
                trace_core::make_member_symbol_id(path, container_name, attr_name, "property");
            sym.metadata = Some(json!({ "accessor": method_name }));
            symbols.push(sym);
        }
    }
}

fn extract_constants(
    body: Node,
    path: &str,
    source: &str,
    container_name: &str,
    container_index: usize,
    namespace_parts: &[String],
    symbols: &mut Vec<ExtractedSymbol>,
) {
    for child in named_children(body) {
        if child.kind() != "assignment" {
            continue;
        }
        let Some(left) = child.child_by_field_name("left") else {
            continue;
        };
        if left.kind() != "constant" {
            continue;
        }
        let name = util::node_text(left, source);
        let mut parts = namespace_parts.to_vec();
        parts.push(name.to_string());
        let mut sym = ExtractedSymbol::new(
            path,
            name,
            "constant",
            Some(join_namespace(&parts)),
            Some(container_index),
            Some(truncate_chars(&extract_signature(child, source), 120)),
            child.start_byte(),
            child.end_byte(),
            child.start_position().row as i64 + 1,
            child.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_member_symbol_id(path, container_name, name, "constant");
        symbols.push(sym);
    }
}

fn extract_top_level_method(
    node: Node,
    path: &str,
    source: &str,
    namespace_parts: &[String],
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let Some(name) = get_node_name(node, source) else {
        return;
    };
    let fqn = if namespace_parts.is_empty() {
        name.to_string()
    } else {
        format!("{}.{}", join_namespace(namespace_parts), name)
    };
    let mut sym = ExtractedSymbol::new(
        path,
        name,
        "function",
        Some(fqn),
        None,
        Some(extract_signature(node, source)),
        node.start_byte(),
        node.end_byte(),
        node.start_position().row as i64 + 1,
        node.end_position().row as i64 + 1,
    );
    sym.symbol_id = trace_core::make_symbol_id(path, name, "function");
    symbols.push(sym);
}

fn extract_top_level_constant(
    node: Node,
    path: &str,
    source: &str,
    namespace_parts: &[String],
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let Some(left) = node.child_by_field_name("left") else {
        return;
    };
    if left.kind() != "constant" {
        return;
    }
    let name = util::node_text(left, source);
    let fqn = if namespace_parts.is_empty() {
        name.to_string()
    } else {
        format!("{}::{}", join_namespace(namespace_parts), name)
    };
    let mut sym = ExtractedSymbol::new(
        path,
        name,
        "constant",
        Some(fqn),
        None,
        Some(truncate_chars(&extract_signature(node, source), 120)),
        node.start_byte(),
        node.end_byte(),
        node.start_position().row as i64 + 1,
        node.end_position().row as i64 + 1,
    );
    sym.symbol_id = trace_core::make_symbol_id(path, name, "constant");
    symbols.push(sym);
}

fn extract_imports(root: Node, source: &str) -> Vec<ImportRef> {
    let mut imports = Vec::new();
    walk_imports(root, source, &mut imports);
    imports
}

fn walk_imports(node: Node, source: &str, imports: &mut Vec<ImportRef>) {
    if node.kind() == "call" {
        if let Some(method_node) = node.child_by_field_name("method") {
            let method_name = util::node_text(method_node, source);
            if matches!(method_name, "require" | "require_relative") {
                if let Some(args) = node.child_by_field_name("arguments") {
                    for arg in named_children(args) {
                        if arg.kind() != "string" {
                            continue;
                        }
                        if let Some(content) = extract_ruby_string_content(arg, source) {
                            if !content.is_empty() {
                                imports.push(ImportRef {
                                    specifier: content,
                                    line: node.start_position().row as i64 + 1,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    for child in named_children(node) {
        walk_imports(child, source, imports);
    }
}

fn extract_ruby_string_content(node: Node, source: &str) -> Option<String> {
    for child in named_children(node) {
        if child.kind() == "string_content" {
            return Some(util::node_text(child, source).to_string());
        }
    }
    let text = util::node_text(node, source);
    let bytes = text.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return Some(text[1..text.len() - 1].to_string());
        }
    }
    None
}

// ─── Version detection (mirrors ruby/version-features.ts) ────────────────────

fn ruby_source_patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            (
                Regex::new(r"def\s+[A-Za-z0-9_]+\s*\(\s*[A-Za-z0-9_]+:").unwrap(),
                "2.0",
            ),
            (Regex::new(r"&\.").unwrap(), "2.3"),
            (
                Regex::new(r"#\s*frozen_string_literal:\s*true").unwrap(),
                "2.3",
            ),
            (Regex::new(r"\brescue\b.*\bensure\b").unwrap(), "2.5"),
            (Regex::new(r"\bin\s+\[").unwrap(), "2.7"),
            (Regex::new(r"_1\b").unwrap(), "2.7"),
            (Regex::new(r"\.\.\.\s*\)").unwrap(), "2.7"),
            (Regex::new(r"=>\s*[A-Za-z0-9_]+").unwrap(), "3.0"),
            (Regex::new(r"Ractor\.new").unwrap(), "3.0"),
            (Regex::new(r"\bpin\b").unwrap(), "3.1"),
            (Regex::new(r"Data\.define").unwrap(), "3.2"),
            (
                Regex::new(r"def\s+[A-Za-z0-9_]+\s*\(\s*\*\s*\)").unwrap(),
                "3.2",
            ),
            (Regex::new(r"\bit\b").unwrap(), "3.3"),
        ]
    })
}

fn matches_endless_range(source: &str) -> bool {
    static RANGE_RE: OnceLock<Regex> = OnceLock::new();
    let re = RANGE_RE.get_or_init(|| Regex::new(r"[0-9]+\.\.").unwrap());
    for m in re.find_iter(source) {
        let rest = &source[m.end()..];
        let next_is_digit = rest
            .chars()
            .next()
            .map(|c| c.is_ascii_digit())
            .unwrap_or(false);
        if !next_is_digit {
            return true;
        }
    }
    false
}

fn semver_gt(a: &str, b: &str) -> bool {
    let pa: Vec<i64> = a
        .split('.')
        .map(|p| p.parse::<i64>().unwrap_or(0))
        .collect();
    let pb: Vec<i64> = b
        .split('.')
        .map(|p| p.parse::<i64>().unwrap_or(0))
        .collect();
    for i in 0..pa.len().max(pb.len()) {
        let na = pa.get(i).copied().unwrap_or(0);
        let nb = pb.get(i).copied().unwrap_or(0);
        if na > nb {
            return true;
        }
        if na < nb {
            return false;
        }
    }
    false
}

/// Detect the minimum Ruby version implied by source-level feature patterns.
pub fn detect_min_ruby_version_from_source(source: &str) -> Option<&'static str> {
    let mut max = "0";
    if matches_endless_range(source) && semver_gt("2.6", max) {
        max = "2.6";
    }
    for (re, ver) in ruby_source_patterns() {
        if re.is_match(source) && semver_gt(ver, max) {
            max = ver;
        }
    }
    if max == "0" {
        None
    } else {
        Some(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(path: &str, src: &str) -> ParsedFile {
        RubyPlugin.parse(path, src).unwrap()
    }

    #[test]
    fn extracts_classes_modules_methods_attrs_constants_and_mixins() {
        let src = r##"
require 'json'
require_relative './helpers'

module Concerns
  module Searchable
    def search(query)
    end
  end
end

class User < ApplicationRecord
  include Comparable
  extend ClassMethods
  attr_accessor :name, :age
  attr_reader :id
  VERSION = "1.0.0"

  def full_name
    "#{first_name} #{last_name}"
  end

  def self.load
  end
end

def top_fn
end

TOP_CONST = 1
"##;
        let parsed = parse("app/models/user.rb", src);

        let cls = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "app/models/user.rb::User#class")
            .expect("User class");
        assert_eq!(cls.kind, "class");
        assert_eq!(cls.fqn.as_deref(), Some("User"));
        assert_eq!(
            cls.metadata.as_ref().unwrap()["extends"],
            "ApplicationRecord"
        );
        assert_eq!(cls.metadata.as_ref().unwrap()["includes"][0], "Comparable");
        assert_eq!(
            cls.metadata.as_ref().unwrap()["extends_modules"][0],
            "ClassMethods"
        );
        let class_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "app/models/user.rb::User#class")
            .unwrap();

        let method = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "app/models/user.rb::User::full_name#method")
            .expect("full_name method");
        assert_eq!(method.kind, "method");
        assert_eq!(method.fqn.as_deref(), Some("User.full_name"));
        assert_eq!(method.parent_index, Some(class_idx));

        let static_method = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "app/models/user.rb::User::self.load#method")
            .expect("self.load method");
        assert_eq!(static_method.name, "self.load");
        assert_eq!(static_method.metadata.as_ref().unwrap()["static"], true);
        assert_eq!(static_method.fqn.as_deref(), Some("User.self.load"));

        let name_prop = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "app/models/user.rb::User::name#property")
            .expect("name property");
        assert_eq!(name_prop.kind, "property");
        assert_eq!(
            name_prop.metadata.as_ref().unwrap()["accessor"],
            "attr_accessor"
        );
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "app/models/user.rb::User::age#property"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "app/models/user.rb::User::id#property"));

        let constant = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "app/models/user.rb::User::VERSION#constant")
            .expect("VERSION constant");
        assert_eq!(constant.kind, "constant");
        assert_eq!(constant.fqn.as_deref(), Some("User::VERSION"));

        let namespace = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "app/models/user.rb::Concerns#namespace")
            .expect("Concerns namespace");
        assert_eq!(namespace.kind, "namespace");
        assert_eq!(namespace.fqn.as_deref(), Some("Concerns"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "app/models/user.rb::Concerns::Searchable#namespace"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "app/models/user.rb::Searchable::search#method"));

        let top_fn = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "app/models/user.rb::top_fn#function")
            .expect("top-level function");
        assert_eq!(top_fn.kind, "function");
        assert_eq!(top_fn.fqn.as_deref(), Some("top_fn"));

        let top_const = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "app/models/user.rb::TOP_CONST#constant")
            .expect("top-level constant");
        assert_eq!(top_const.fqn.as_deref(), Some("TOP_CONST"));

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert!(specs.contains(&"json"));
        assert!(specs.contains(&"./helpers"));
    }

    #[test]
    fn detects_ruby_versions() {
        assert_eq!(
            detect_min_ruby_version_from_source("user&.name"),
            Some("2.3")
        );
        assert_eq!(
            detect_min_ruby_version_from_source("# frozen_string_literal: true"),
            Some("2.3")
        );
        assert_eq!(detect_min_ruby_version_from_source("(1..)"), Some("2.6"));
        assert_eq!(
            detect_min_ruby_version_from_source("items.map { _1.to_s }"),
            Some("2.7")
        );
        assert_eq!(
            detect_min_ruby_version_from_source("Point = Data.define(:x, :y)"),
            Some("3.2")
        );
        assert_eq!(
            detect_min_ruby_version_from_source(r#"def hello; puts "hi"; end"#),
            None
        );
    }
}
