// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Go language plugin (tree-sitter-go).
//!
//! Mirrors `src/indexer/plugins/language/go/index.ts`:
//! - functions `path::Name#function`, methods `path::ReceiverType::Name#method`
//! - structs are emitted as kind `class`, interfaces as kind `interface`,
//!   struct fields as kind `property`, interface methods as kind `method`
//! - constants/variables from `const`/`var` specs
//! - imports carry the unquoted module path (`imports` edges)
//! - `minGoVersion` source detection (file-level metadata is not part of the
//!   scaffold's `ParsedFile` contract yet; the detector is exposed for tests)

use std::collections::HashMap;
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

const LANGS: &[Language] = &[Language::Go];

/// Tree-sitter plugin for Go (`.go`).
pub struct GoPlugin;

impl LanguagePlugin for GoPlugin {
    fn name(&self) -> &'static str {
        "go"
    }

    fn languages(&self) -> &'static [Language] {
        LANGS
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_go::LANGUAGE.into();
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .map_err(|e| TraceError::Parse(format!("set_language: {e}")))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();

        let package = extract_package_name(root, source).unwrap_or_default();
        let mut extractor = GoExtractor {
            path,
            source,
            package,
            symbols: Vec::new(),
            pending_parents: Vec::new(),
        };

        for child in named_children(root) {
            match child.kind() {
                "function_declaration" => extractor.extract_function(child),
                "method_declaration" => extractor.extract_method(child),
                "type_declaration" => extractor.extract_type_decl(child),
                "const_declaration" => extractor.extract_values(child, "const_spec", "constant"),
                "var_declaration" => extractor.extract_values(child, "var_spec", "variable"),
                _ => {}
            }
        }

        extractor.finalize_symbols();
        let imports = extract_imports(root, source);

        Ok(ParsedFile {
            symbols: extractor.symbols,
            calls: Vec::new(),
            imports,
        })
    }
}

struct GoExtractor<'a> {
    path: &'a str,
    source: &'a str,
    package: String,
    symbols: Vec<ExtractedSymbol>,
    /// (symbol index, parent symbol id) resolved once all symbols are known.
    pending_parents: Vec<(usize, String)>,
}

impl<'a> GoExtractor<'a> {
    fn extract_function(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(&[&self.package, name]);
        let signature = extract_signature(node, self.source);
        let meta = exported_meta(name);
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "function",
            Some(fqn),
            None,
            Some(signature),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = make_symbol_id(self.path, name, "function");
        sym.metadata = finalize_meta(meta);
        self.symbols.push(sym);
    }

    fn extract_method(&mut self, node: Node) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let receiver = node.child_by_field_name("receiver");
        let mut receiver_type = String::new();
        if let Some(recv) = receiver {
            for param in named_children(recv) {
                if param.kind() == "parameter_declaration" {
                    if let Some(type_node) = param.child_by_field_name("type") {
                        let raw = util::node_text(type_node, self.source);
                        receiver_type = raw.strip_prefix('*').unwrap_or(raw).to_string();
                    }
                }
            }
        }

        let mut meta = Map::new();
        if looks_exported(name) {
            meta.insert("exported".into(), json!(1));
        }
        if let Some(recv) = receiver {
            let raw = util::node_text(recv, self.source);
            let raw = raw.strip_prefix('(').unwrap_or(raw);
            let raw = raw.strip_suffix(')').unwrap_or(raw);
            meta.insert("receiver".into(), json!(raw));
        }

        let symbol_id = if receiver_type.is_empty() {
            make_symbol_id(self.path, name, "method")
        } else {
            make_member_symbol_id(self.path, &receiver_type, name, "method")
        };
        let fqn = if receiver_type.is_empty() {
            make_fqn(&[&self.package, name])
        } else {
            make_fqn(&[&self.package, &receiver_type, name])
        };
        let signature = extract_signature(node, self.source);
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "method",
            Some(fqn),
            None,
            Some(signature),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = symbol_id;
        sym.metadata = finalize_meta(meta);
        let idx = self.symbols.len();
        self.symbols.push(sym);
        if !receiver_type.is_empty() {
            self.pending_parents
                .push((idx, make_symbol_id(self.path, &receiver_type, "class")));
        }
    }

    fn extract_type_decl(&mut self, node: Node) {
        for spec in named_children(node) {
            if spec.kind() != "type_spec" {
                continue;
            }
            let Some(name) = get_node_name(spec, self.source) else {
                continue;
            };
            let Some(type_node) = spec.child_by_field_name("type") else {
                continue;
            };
            let meta = exported_meta(name);

            match type_node.kind() {
                "struct_type" => self.extract_struct(spec, type_node, name.to_string(), meta),
                "interface_type" => self.extract_interface(spec, type_node, name.to_string(), meta),
                _ => {
                    let first_line = util::node_text(type_node, self.source)
                        .split('\n')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    let signature = format!("type {name} {first_line}");
                    let mut sym = ExtractedSymbol::new(
                        self.path,
                        name,
                        "type",
                        Some(make_fqn(&[&self.package, name])),
                        None,
                        Some(signature),
                        spec.start_byte(),
                        spec.end_byte(),
                        spec.start_position().row as i64 + 1,
                        spec.end_position().row as i64 + 1,
                    );
                    sym.symbol_id = make_symbol_id(self.path, name, "type");
                    sym.metadata = finalize_meta(meta);
                    self.symbols.push(sym);
                }
            }
        }
    }

    fn extract_struct(
        &mut self,
        spec: Node,
        type_node: Node,
        name: String,
        mut meta: Map<String, Value>,
    ) {
        let struct_id = make_symbol_id(self.path, &name, "class");
        let body = type_node.child_by_field_name("body").or_else(|| {
            named_children(type_node)
                .into_iter()
                .find(|c| c.kind() == "field_declaration_list")
        });

        let mut fields: Vec<ExtractedSymbol> = Vec::new();
        let mut embeds: Vec<String> = Vec::new();
        if let Some(body) = body {
            for child in named_children(body) {
                if child.kind() != "field_declaration" {
                    continue;
                }
                if let Some(field_name_node) = child.child_by_field_name("name") {
                    let field_name = util::node_text(field_name_node, self.source);
                    if field_name.is_empty() {
                        continue;
                    }
                    let mut field_meta = Map::new();
                    if let Some(field_type) = child.child_by_field_name("type") {
                        field_meta.insert(
                            "type".into(),
                            json!(util::node_text(field_type, self.source)),
                        );
                    }
                    let tag = child.child_by_field_name("tag").or_else(|| {
                        named_children(child).into_iter().find(|c| {
                            matches!(
                                c.kind(),
                                "raw_string_literal" | "interpreted_string_literal"
                            )
                        })
                    });
                    if let Some(tag) = tag {
                        let raw = util::node_text(tag, self.source);
                        let cleaned = raw
                            .strip_prefix('`')
                            .and_then(|s| s.strip_suffix('`'))
                            .unwrap_or(raw);
                        field_meta.insert("tag".into(), json!(cleaned));
                    }
                    let mut field = ExtractedSymbol::new(
                        self.path,
                        field_name,
                        "property",
                        Some(make_fqn(&[&name, field_name])),
                        None,
                        Some(util::node_text(child, self.source).trim().to_string()),
                        child.start_byte(),
                        child.end_byte(),
                        child.start_position().row as i64 + 1,
                        child.end_position().row as i64 + 1,
                    );
                    field.symbol_id =
                        make_member_symbol_id(self.path, &name, field_name, "property");
                    field.metadata = finalize_meta(field_meta);
                    fields.push(field);
                } else if let Some(field_type) = child.child_by_field_name("type") {
                    let raw = util::node_text(field_type, self.source);
                    embeds.push(raw.strip_prefix('*').unwrap_or(raw).to_string());
                }
            }
        }
        if !embeds.is_empty() {
            meta.insert("embeds".into(), json!(embeds));
        }

        let mut struct_sym = ExtractedSymbol::new(
            self.path,
            name.clone(),
            "class",
            Some(make_fqn(&[&self.package, &name])),
            None,
            Some(format!("type {name} struct")),
            spec.start_byte(),
            spec.end_byte(),
            spec.start_position().row as i64 + 1,
            spec.end_position().row as i64 + 1,
        );
        struct_sym.symbol_id = struct_id.clone();
        struct_sym.metadata = finalize_meta(meta);
        self.symbols.push(struct_sym);
        for field in fields {
            let idx = self.symbols.len();
            self.symbols.push(field);
            self.pending_parents.push((idx, struct_id.clone()));
        }
    }

    fn extract_interface(
        &mut self,
        spec: Node,
        type_node: Node,
        name: String,
        meta: Map<String, Value>,
    ) {
        let iface_id = make_symbol_id(self.path, &name, "interface");
        let mut methods: Vec<ExtractedSymbol> = Vec::new();
        for child in named_children(type_node) {
            if !matches!(child.kind(), "method_spec" | "method_elem") {
                continue;
            }
            let Some(method_name) = get_node_name(child, self.source) else {
                continue;
            };
            let mut method = ExtractedSymbol::new(
                self.path,
                method_name,
                "method",
                Some(make_fqn(&[&name, method_name])),
                None,
                Some(util::node_text(child, self.source).trim().to_string()),
                child.start_byte(),
                child.end_byte(),
                child.start_position().row as i64 + 1,
                child.end_position().row as i64 + 1,
            );
            method.symbol_id = make_member_symbol_id(self.path, &name, method_name, "method");
            methods.push(method);
        }

        let mut iface = ExtractedSymbol::new(
            self.path,
            name.clone(),
            "interface",
            Some(make_fqn(&[&self.package, &name])),
            None,
            Some(format!("type {name} interface")),
            spec.start_byte(),
            spec.end_byte(),
            spec.start_position().row as i64 + 1,
            spec.end_position().row as i64 + 1,
        );
        iface.symbol_id = iface_id.clone();
        iface.metadata = finalize_meta(meta);
        self.symbols.push(iface);
        for method in methods {
            let idx = self.symbols.len();
            self.symbols.push(method);
            self.pending_parents.push((idx, iface_id.clone()));
        }
    }

    fn extract_values(&mut self, node: Node, spec_kind: &str, kind: &str) {
        for child in named_children(node) {
            if child.kind() != spec_kind {
                continue;
            }
            let Some(name) = get_node_name(child, self.source) else {
                continue;
            };
            let signature = util::node_text(child, self.source)
                .split('\n')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            let mut sym = ExtractedSymbol::new(
                self.path,
                name,
                kind,
                Some(make_fqn(&[&self.package, name])),
                None,
                Some(signature),
                child.start_byte(),
                child.end_byte(),
                child.start_position().row as i64 + 1,
                child.end_position().row as i64 + 1,
            );
            sym.symbol_id = make_symbol_id(self.path, name, kind);
            sym.metadata = finalize_meta(exported_meta(name));
            self.symbols.push(sym);
        }
    }

    /// Resolve member → container parent links and emit symbols parent-first.
    ///
    /// Go allows methods to be declared before their receiver type; a forward
    /// `parent_index` would be dropped by persistence (which only honors
    /// earlier parents). Reorder stably so every resolvable parent precedes
    /// its members while preserving source order otherwise.
    fn finalize_symbols(&mut self) {
        let n = self.symbols.len();
        if n == 0 {
            return;
        }
        let by_id: HashMap<String, usize> = self
            .symbols
            .iter()
            .enumerate()
            .map(|(idx, s)| (s.symbol_id.clone(), idx))
            .collect();
        let mut parent_of: Vec<Option<usize>> = vec![None; n];
        for (idx, parent_id) in &self.pending_parents {
            if *idx >= n {
                continue;
            }
            if let Some(parent_idx) = by_id.get(parent_id).copied() {
                if parent_idx != *idx {
                    parent_of[*idx] = Some(parent_idx);
                }
            }
        }

        // Stable topological order: first ready symbol in source order.
        let mut order: Vec<usize> = Vec::with_capacity(n);
        let mut emitted = vec![false; n];
        let mut remaining: Vec<usize> = (0..n).collect();
        while !remaining.is_empty() {
            let picked = remaining
                .iter()
                .position(|&idx| parent_of[idx].map(|p| emitted[p]).unwrap_or(true))
                // Cycles (unexpected) fall back to source order and drop links.
                .unwrap_or(0);
            let idx = remaining.remove(picked);
            emitted[idx] = true;
            order.push(idx);
        }

        let mut old_to_new = vec![0usize; n];
        for (new_idx, &old_idx) in order.iter().enumerate() {
            old_to_new[old_idx] = new_idx;
        }

        let mut old_symbols: Vec<Option<ExtractedSymbol>> = std::mem::take(&mut self.symbols)
            .into_iter()
            .map(Some)
            .collect();
        let mut new_symbols = Vec::with_capacity(n);
        for (new_idx, &old_idx) in order.iter().enumerate() {
            let Some(mut sym) = old_symbols[old_idx].take() else {
                continue;
            };
            sym.parent_index = parent_of[old_idx].and_then(|old_parent| {
                let new_parent = old_to_new[old_parent];
                (new_parent < new_idx).then_some(new_parent)
            });
            new_symbols.push(sym);
        }
        self.symbols = new_symbols;
    }
}

fn make_symbol_id(path: &str, name: &str, kind: &str) -> String {
    trace_core::make_symbol_id(path, name, kind)
}

fn make_member_symbol_id(path: &str, parent: &str, name: &str, kind: &str) -> String {
    trace_core::make_member_symbol_id(path, parent, name, kind)
}

fn make_fqn(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(".")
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

/// JS `name[0] === name[0].toUpperCase()` equivalent (Go exported marker).
fn looks_exported(name: &str) -> bool {
    match name.chars().next() {
        Some(c) => c.to_uppercase().to_string() == c.to_string(),
        None => false,
    }
}

fn exported_meta(name: &str) -> Map<String, Value> {
    let mut meta = Map::new();
    if looks_exported(name) {
        meta.insert("exported".into(), json!(1));
    }
    meta
}

fn finalize_meta(meta: Map<String, Value>) -> Option<Value> {
    if meta.is_empty() {
        None
    } else {
        Some(Value::Object(meta))
    }
}

fn extract_signature(node: Node, source: &str) -> String {
    let text = util::node_text(node, source);
    let first_line = text.split('\n').next().unwrap_or("").trim();
    if let Some(idx) = first_line.find('{') {
        if idx > 0 {
            return first_line[..idx].trim().to_string();
        }
    }
    first_line.to_string()
}

fn extract_package_name(root: Node, source: &str) -> Option<String> {
    for child in named_children(root) {
        if child.kind() == "package_clause" {
            for inner in named_children(child) {
                if inner.kind() == "package_identifier" {
                    return Some(util::node_text(inner, source).to_string());
                }
            }
        }
    }
    None
}

fn strip_double_quotes(raw: &str) -> String {
    raw.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(raw)
        .to_string()
}

fn extract_imports(root: Node, source: &str) -> Vec<ImportRef> {
    let mut imports = Vec::new();
    for child in named_children(root) {
        if child.kind() != "import_declaration" {
            continue;
        }
        for spec in named_children(child) {
            match spec.kind() {
                "import_spec" => {
                    if let Some(path_node) = spec.child_by_field_name("path") {
                        let import_path = strip_double_quotes(util::node_text(path_node, source));
                        if !import_path.is_empty() {
                            imports.push(ImportRef {
                                specifier: import_path,
                                line: spec.start_position().row as i64 + 1,
                            });
                        }
                    }
                }
                "import_spec_list" => {
                    for inner in named_children(spec) {
                        if inner.kind() != "import_spec" {
                            continue;
                        }
                        if let Some(path_node) = inner.child_by_field_name("path") {
                            let import_path =
                                strip_double_quotes(util::node_text(path_node, source));
                            if !import_path.is_empty() {
                                imports.push(ImportRef {
                                    specifier: import_path,
                                    line: inner.start_position().row as i64 + 1,
                                });
                            }
                        }
                    }
                }
                "interpreted_string_literal" => {
                    let import_path = strip_double_quotes(util::node_text(spec, source));
                    if !import_path.is_empty() {
                        imports.push(ImportRef {
                            specifier: import_path,
                            line: spec.start_position().row as i64 + 1,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    imports
}

// ─── Version detection (mirrors go/version-features.ts) ──────────────────────

fn go_source_patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            (Regex::new(r"0b[01]").unwrap(), "1.13"),
            (Regex::new(r"[0-9]_[0-9]").unwrap(), "1.13"),
            (Regex::new(r"//go:embed\b").unwrap(), "1.16"),
            (Regex::new(r"\bany\b").unwrap(), "1.18"),
            (Regex::new(r"~[A-Za-z0-9_]+").unwrap(), "1.18"),
            (Regex::new(r"\[T\s").unwrap(), "1.18"),
            (Regex::new(r"\bmin\s*\(").unwrap(), "1.21"),
            (Regex::new(r"\bmax\s*\(").unwrap(), "1.21"),
            (Regex::new(r"\bclear\s*\(").unwrap(), "1.21"),
            (Regex::new(r"log/slog\b").unwrap(), "1.21"),
            (Regex::new(r"range\s+[0-9]").unwrap(), "1.22"),
            (Regex::new(r"range\s+[A-Za-z0-9_]+\s*\(").unwrap(), "1.23"),
        ]
    })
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

/// Detect the minimum Go version implied by source-level feature patterns.
pub fn detect_min_go_version_from_source(source: &str) -> Option<&'static str> {
    let mut max = "0";
    for (re, ver) in go_source_patterns() {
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
        GoPlugin.parse(path, src).unwrap()
    }

    #[test]
    fn extracts_functions_structs_methods_interfaces() {
        let src = r#"
package models

import (
  "fmt"
  mylog "github.com/sirupsen/logrus"
)

type User struct {
  ID   int    `json:"id"`
  Name string `json:"name"`
  *Base
}

type UserRepository interface {
  FindByID(id int) (*User, error)
  Save(user *User) error
}

const MaxRetries = 3
var GlobalConfig Config

func main() { fmt.Println(mylog.Level) }

func (u *User) FullName() string { return u.Name }
"#;
        let parsed = parse("pkg/service/user.go", src);
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let func = by_id("pkg/service/user.go::main#function").expect("main");
        assert_eq!(func.kind, "function");
        assert_eq!(func.fqn.as_deref(), Some("models.main"));
        assert_eq!(func.signature.as_deref(), Some("func main()"));
        assert!(func.metadata.is_none());

        let user = by_id("pkg/service/user.go::User#class").expect("User class");
        assert_eq!(user.kind, "class");
        assert_eq!(user.fqn.as_deref(), Some("models.User"));
        assert_eq!(user.signature.as_deref(), Some("type User struct"));
        assert_eq!(user.metadata.as_ref().unwrap()["exported"], 1);
        assert_eq!(user.metadata.as_ref().unwrap()["embeds"][0], "Base");

        let id_field = by_id("pkg/service/user.go::User::ID#property").expect("ID field");
        assert_eq!(id_field.kind, "property");
        assert_eq!(id_field.fqn.as_deref(), Some("User.ID"));
        assert_eq!(id_field.metadata.as_ref().unwrap()["type"], "int");
        assert_eq!(id_field.metadata.as_ref().unwrap()["tag"], r#"json:"id""#);
        let user_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "pkg/service/user.go::User#class")
            .unwrap();
        assert_eq!(id_field.parent_index, Some(user_idx));

        let method = by_id("pkg/service/user.go::User::FullName#method").expect("method");
        assert_eq!(method.kind, "method");
        assert_eq!(method.fqn.as_deref(), Some("models.User.FullName"));
        assert_eq!(method.metadata.as_ref().unwrap()["receiver"], "u *User");
        assert_eq!(method.metadata.as_ref().unwrap()["exported"], 1);
        assert_eq!(method.parent_index, Some(user_idx));

        let iface = by_id("pkg/service/user.go::UserRepository#interface").expect("interface");
        assert_eq!(iface.kind, "interface");
        assert_eq!(iface.fqn.as_deref(), Some("models.UserRepository"));
        assert_eq!(
            iface.signature.as_deref(),
            Some("type UserRepository interface")
        );
        let iface_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "pkg/service/user.go::UserRepository#interface")
            .unwrap();
        let find = by_id("pkg/service/user.go::UserRepository::FindByID#method")
            .expect("interface method");
        assert_eq!(find.kind, "method");
        assert_eq!(find.fqn.as_deref(), Some("UserRepository.FindByID"));
        assert_eq!(find.parent_index, Some(iface_idx));

        let constant = by_id("pkg/service/user.go::MaxRetries#constant").expect("const");
        assert_eq!(constant.kind, "constant");
        assert_eq!(constant.fqn.as_deref(), Some("models.MaxRetries"));
        assert_eq!(constant.metadata.as_ref().unwrap()["exported"], 1);

        let variable = by_id("pkg/service/user.go::GlobalConfig#variable").expect("var");
        assert_eq!(variable.kind, "variable");
        assert_eq!(variable.fqn.as_deref(), Some("models.GlobalConfig"));
        assert_eq!(variable.metadata.as_ref().unwrap()["exported"], 1);

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["fmt", "github.com/sirupsen/logrus"]);
    }

    #[test]
    fn reorders_method_before_receiver_type_parent_first() {
        let src = r#"
package models

func (u *User) Label() string {
  return u.Name
}

type User struct {
  Name string
}
"#;
        let parsed = parse("pkg/models/method_before_type.go", src);
        let user_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "pkg/models/method_before_type.go::User#class")
            .expect("User struct");
        let label_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "pkg/models/method_before_type.go::User::Label#method")
            .expect("Label method");
        let name_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "pkg/models/method_before_type.go::User::Name#property")
            .expect("Name field");

        assert!(user_idx < label_idx, "parent must precede method");
        assert!(user_idx < name_idx, "parent must precede field");
        assert_eq!(parsed.symbols[label_idx].parent_index, Some(user_idx));
        assert_eq!(parsed.symbols[name_idx].parent_index, Some(user_idx));
    }

    #[test]
    fn detects_go_versions() {
        assert_eq!(
            detect_min_go_version_from_source("//go:embed templates/*"),
            Some("1.16")
        );
        assert_eq!(
            detect_min_go_version_from_source("func Map[T any](s []T) []T {"),
            Some("1.18")
        );
        assert_eq!(
            detect_min_go_version_from_source("x := min(a, b)"),
            Some("1.21")
        );
        assert_eq!(
            detect_min_go_version_from_source(r#"func main() { fmt.Println("hello") }"#),
            None
        );
    }
}
