// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! C# language plugin (tree-sitter-c-sharp).
//!
//! Mirrors `src/indexer/plugins/language/csharp/` conventions:
//! - ids `path::Name#kind` and members `path::Parent::member#kind`
//! - dotted namespace FQNs; nested types keep the namespace (no outer class)
//! - `using` directives anywhere in the file emitted as `ImportRef`s with the
//!   TS edge `from` value (namespace name)

use serde_json::{Map, Value};
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

use crate::util;
use crate::LanguagePlugin;

/// Tree-sitter plugin for C# (`.cs`).
pub struct CSharpPlugin;

impl LanguagePlugin for CSharpPlugin {
    fn name(&self) -> &'static str {
        "csharp"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::CSharp]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_c_sharp::LANGUAGE.into();
        let tree = util::parse_tree(language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();

        let mut extractor = Extractor {
            path,
            source,
            symbols: Vec::new(),
        };
        extractor.walk_children(root, None);
        let imports = extract_imports(root, source);

        Ok(ParsedFile {
            symbols: extractor.symbols,
            calls: Vec::new(),
            imports,
        })
    }
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    symbols: Vec<ExtractedSymbol>,
}

impl<'a> Extractor<'a> {
    fn walk_children(&mut self, parent: Node, namespace_name: Option<&str>) {
        {
            let mut cursor = parent.walk();
            for node in parent.named_children(&mut cursor) {
                match node.kind() {
                    "namespace_declaration" | "file_scoped_namespace_declaration" => {
                        self.extract_namespace(node, namespace_name)
                    }
                    "class_declaration" => self.extract_class(node, namespace_name),
                    "interface_declaration" => self.extract_interface(node, namespace_name),
                    "struct_declaration" => self.extract_struct(node, namespace_name),
                    "enum_declaration" => self.extract_enum(node, namespace_name),
                    "record_declaration" => self.extract_record(node, namespace_name),
                    "delegate_declaration" => self.extract_delegate(node, namespace_name),
                    _ => {}
                }
            }
        }
    }

    fn extract_namespace(&mut self, node: Node, parent_namespace: Option<&str>) {
        let Some(name) = extract_namespace_name(node, self.source) else {
            return;
        };
        let full_namespace = match parent_namespace {
            Some(parent) if !parent.is_empty() => format!("{parent}.{name}"),
            _ => name.to_string(),
        };
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "namespace",
            Some(full_namespace.clone()),
            None,
            Some(format!("namespace {full_namespace}")),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "namespace");
        self.symbols.push(sym);

        match find_body(node) {
            Some(body) => self.walk_children(body, Some(&full_namespace)),
            None => self.walk_children(node, Some(&full_namespace)),
        }
    }

    fn extract_class(&mut self, node: Node, namespace_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(namespace_name, name);
        let modifiers = extract_modifiers(node, self.source);
        let attributes = extract_attributes(node, self.source);
        let base_types = extract_base_types(node, self.source);
        let mut meta = Map::new();
        if !attributes.is_empty() {
            meta.insert("attributes".into(), string_array(&attributes));
        }
        if !base_types.is_empty() {
            meta.insert("baseTypes".into(), string_array(&base_types));
        }
        for (flag, key) in [
            ("abstract", "abstract"),
            ("sealed", "sealed"),
            ("static", "static"),
            ("partial", "partial"),
        ] {
            if modifiers.iter().any(|m| m == flag) {
                meta.insert(key.into(), Value::Bool(true));
            }
        }
        if let Some(visibility) = find_visibility(&modifiers) {
            meta.insert("visibility".into(), Value::String(visibility.to_string()));
        }

        let class_index = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "class",
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "class");
        sym.metadata = metadata(meta);
        self.symbols.push(sym);

        if let Some(body) = find_body(node) {
            self.extract_members(body, name, class_index, namespace_name);
        }
    }

    fn extract_interface(&mut self, node: Node, namespace_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(namespace_name, name);
        let attributes = extract_attributes(node, self.source);
        let base_types = extract_base_types(node, self.source);
        let modifiers = extract_modifiers(node, self.source);
        let mut meta = Map::new();
        if !attributes.is_empty() {
            meta.insert("attributes".into(), string_array(&attributes));
        }
        if !base_types.is_empty() {
            meta.insert("baseTypes".into(), string_array(&base_types));
        }
        if modifiers.iter().any(|m| m == "partial") {
            meta.insert("partial".into(), Value::Bool(true));
        }
        if let Some(visibility) = find_visibility(&modifiers) {
            meta.insert("visibility".into(), Value::String(visibility.to_string()));
        }

        let interface_index = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "interface",
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "interface");
        sym.metadata = metadata(meta);
        self.symbols.push(sym);

        if let Some(body) = find_body(node) {
            self.extract_methods(body, name, interface_index);
            self.extract_properties(body, name, interface_index);
            self.extract_events(body, name, interface_index);
        }
    }

    fn extract_struct(&mut self, node: Node, namespace_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(namespace_name, name);
        let modifiers = extract_modifiers(node, self.source);
        let attributes = extract_attributes(node, self.source);
        let base_types = extract_base_types(node, self.source);
        let mut meta = Map::new();
        meta.insert("csharpKind".into(), Value::String("struct".into()));
        if !attributes.is_empty() {
            meta.insert("attributes".into(), string_array(&attributes));
        }
        if !base_types.is_empty() {
            meta.insert("baseTypes".into(), string_array(&base_types));
        }
        for (flag, key) in [
            ("readonly", "readonly"),
            ("ref", "ref"),
            ("partial", "partial"),
        ] {
            if modifiers.iter().any(|m| m == flag) {
                meta.insert(key.into(), Value::Bool(true));
            }
        }
        if let Some(visibility) = find_visibility(&modifiers) {
            meta.insert("visibility".into(), Value::String(visibility.to_string()));
        }

        let struct_index = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "class",
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "class");
        sym.metadata = metadata(meta);
        self.symbols.push(sym);

        if let Some(body) = find_body(node) {
            self.extract_members(body, name, struct_index, namespace_name);
        }
    }

    fn extract_enum(&mut self, node: Node, namespace_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(namespace_name, name);
        let attributes = extract_attributes(node, self.source);
        let modifiers = extract_modifiers(node, self.source);
        let mut meta = Map::new();
        if !attributes.is_empty() {
            meta.insert("attributes".into(), string_array(&attributes));
        }
        if let Some(visibility) = find_visibility(&modifiers) {
            meta.insert("visibility".into(), Value::String(visibility.to_string()));
        }

        let enum_index = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "enum",
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "enum");
        sym.metadata = metadata(meta);
        self.symbols.push(sym);

        if let Some(body) = find_body(node) {
            self.extract_enum_members(body, name, enum_index);
        }
    }

    fn extract_record(&mut self, node: Node, namespace_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(namespace_name, name);
        let modifiers = extract_modifiers(node, self.source);
        let attributes = extract_attributes(node, self.source);
        let base_types = extract_base_types(node, self.source);
        let mut meta = Map::new();
        meta.insert("csharpKind".into(), Value::String("record".into()));
        if !attributes.is_empty() {
            meta.insert("attributes".into(), string_array(&attributes));
        }
        if !base_types.is_empty() {
            meta.insert("baseTypes".into(), string_array(&base_types));
        }
        for (flag, key) in [
            ("abstract", "abstract"),
            ("sealed", "sealed"),
            ("partial", "partial"),
        ] {
            if modifiers.iter().any(|m| m == flag) {
                meta.insert(key.into(), Value::Bool(true));
            }
        }
        if let Some(visibility) = find_visibility(&modifiers) {
            meta.insert("visibility".into(), Value::String(visibility.to_string()));
        }

        let record_index = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "class",
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "class");
        sym.metadata = metadata(meta);
        self.symbols.push(sym);

        if let Some(body) = find_body(node) {
            self.extract_members(body, name, record_index, namespace_name);
        }
    }

    fn extract_delegate(&mut self, node: Node, namespace_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(namespace_name, name);
        let modifiers = extract_modifiers(node, self.source);
        let attributes = extract_attributes(node, self.source);
        let mut meta = Map::new();
        meta.insert("csharpKind".into(), Value::String("delegate".into()));
        if !attributes.is_empty() {
            meta.insert("attributes".into(), string_array(&attributes));
        }
        if let Some(visibility) = find_visibility(&modifiers) {
            meta.insert("visibility".into(), Value::String(visibility.to_string()));
        }

        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "type",
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "type");
        sym.metadata = metadata(meta);
        self.symbols.push(sym);
    }

    fn extract_members(
        &mut self,
        body: Node,
        class_name: &str,
        class_index: usize,
        namespace_name: Option<&str>,
    ) {
        self.extract_methods(body, class_name, class_index);
        self.extract_properties(body, class_name, class_index);
        self.extract_fields(body, class_name, class_index);
        self.extract_events(body, class_name, class_index);
        self.walk_children(body, namespace_name);
    }

    fn extract_methods(&mut self, body: Node, class_name: &str, class_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                let (name, is_constructor) = match child.kind() {
                    "method_declaration" => {
                        let Some(name) = get_node_name(child, self.source) else {
                            continue;
                        };
                        (name.to_string(), false)
                    }
                    "constructor_declaration" => {
                        let name = get_node_name(child, self.source)
                            .unwrap_or(class_name)
                            .to_string();
                        (name, true)
                    }
                    _ => continue,
                };
                let modifiers = extract_modifiers(child, self.source);
                let attributes = extract_attributes(child, self.source);
                let mut meta = Map::new();
                if !attributes.is_empty() {
                    meta.insert("attributes".into(), string_array(&attributes));
                }
                if is_constructor {
                    meta.insert("isConstructor".into(), Value::Bool(true));
                } else {
                    for (flag, key) in [
                        ("static", "static"),
                        ("abstract", "abstract"),
                        ("virtual", "virtual"),
                        ("override", "override"),
                        ("async", "async"),
                    ] {
                        if modifiers.iter().any(|m| m == flag) {
                            meta.insert(key.into(), Value::Bool(true));
                        }
                    }
                }
                if let Some(visibility) = find_visibility(&modifiers) {
                    meta.insert("visibility".into(), Value::String(visibility.to_string()));
                }

                let mut sym = ExtractedSymbol::new(
                    self.path,
                    name.clone(),
                    "method",
                    None,
                    Some(class_index),
                    extract_signature(child, self.source),
                    child.start_byte(),
                    child.end_byte(),
                    child.start_position().row as i64 + 1,
                    child.end_position().row as i64 + 1,
                );
                sym.symbol_id =
                    trace_core::make_member_symbol_id(self.path, class_name, &name, "method");
                sym.metadata = metadata(meta);
                self.symbols.push(sym);
            }
        }
    }

    fn extract_properties(&mut self, body: Node, class_name: &str, class_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "property_declaration" {
                    continue;
                }
                let Some(name) = get_node_name(child, self.source) else {
                    continue;
                };
                let modifiers = extract_modifiers(child, self.source);
                let attributes = extract_attributes(child, self.source);
                let mut meta = Map::new();
                if !attributes.is_empty() {
                    meta.insert("attributes".into(), string_array(&attributes));
                }
                for (flag, key) in [
                    ("static", "static"),
                    ("abstract", "abstract"),
                    ("virtual", "virtual"),
                    ("override", "override"),
                    ("required", "required"),
                ] {
                    if modifiers.iter().any(|m| m == flag) {
                        meta.insert(key.into(), Value::Bool(true));
                    }
                }
                if let Some(visibility) = find_visibility(&modifiers) {
                    meta.insert("visibility".into(), Value::String(visibility.to_string()));
                }

                let mut sym = ExtractedSymbol::new(
                    self.path,
                    name,
                    "property",
                    None,
                    Some(class_index),
                    extract_signature(child, self.source),
                    child.start_byte(),
                    child.end_byte(),
                    child.start_position().row as i64 + 1,
                    child.end_position().row as i64 + 1,
                );
                sym.symbol_id =
                    trace_core::make_member_symbol_id(self.path, class_name, name, "property");
                sym.metadata = metadata(meta);
                self.symbols.push(sym);
            }
        }
    }

    fn extract_fields(&mut self, body: Node, class_name: &str, class_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "field_declaration" {
                    continue;
                }
                let modifiers = extract_modifiers(child, self.source);
                let attributes = extract_attributes(child, self.source);
                let is_const = modifiers.iter().any(|m| m == "const");
                let var_decl = find_child_by_kind(child, "variable_declaration");
                let decl_node = var_decl.unwrap_or(child);

                {
                    let mut cursor = decl_node.walk();
                    for vc in decl_node.named_children(&mut cursor) {
                        if vc.kind() != "variable_declarator" {
                            continue;
                        }
                        let Some(name) = get_node_name(vc, self.source) else {
                            continue;
                        };
                        let kind = if is_const { "constant" } else { "variable" };
                        let mut meta = Map::new();
                        if !attributes.is_empty() {
                            meta.insert("attributes".into(), string_array(&attributes));
                        }
                        if modifiers.iter().any(|m| m == "static") {
                            meta.insert("static".into(), Value::Bool(true));
                        }
                        if modifiers.iter().any(|m| m == "readonly") {
                            meta.insert("readonly".into(), Value::Bool(true));
                        }
                        if is_const {
                            meta.insert("const".into(), Value::Bool(true));
                        }
                        if let Some(visibility) = find_visibility(&modifiers) {
                            meta.insert("visibility".into(), Value::String(visibility.to_string()));
                        }

                        let mut sym = ExtractedSymbol::new(
                            self.path,
                            name,
                            kind,
                            None,
                            Some(class_index),
                            field_signature(child, self.source),
                            child.start_byte(),
                            child.end_byte(),
                            child.start_position().row as i64 + 1,
                            child.end_position().row as i64 + 1,
                        );
                        sym.symbol_id =
                            trace_core::make_member_symbol_id(self.path, class_name, name, kind);
                        sym.metadata = metadata(meta);
                        self.symbols.push(sym);
                    }
                }
            }
        }
    }

    fn extract_events(&mut self, body: Node, class_name: &str, class_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "event_declaration" && child.kind() != "event_field_declaration"
                {
                    continue;
                }
                let modifiers = extract_modifiers(child, self.source);
                let attributes = extract_attributes(child, self.source);
                let mut meta = Map::new();
                meta.insert("csharpKind".into(), Value::String("event".into()));
                if !attributes.is_empty() {
                    meta.insert("attributes".into(), string_array(&attributes));
                }
                for (flag, key) in [
                    ("static", "static"),
                    ("abstract", "abstract"),
                    ("virtual", "virtual"),
                    ("override", "override"),
                ] {
                    if modifiers.iter().any(|m| m == flag) {
                        meta.insert(key.into(), Value::Bool(true));
                    }
                }
                if let Some(visibility) = find_visibility(&modifiers) {
                    meta.insert("visibility".into(), Value::String(visibility.to_string()));
                }

                if let Some(var_decl) = find_child_by_kind(child, "variable_declaration") {
                    {
                        let mut cursor = var_decl.walk();
                        for vc in var_decl.named_children(&mut cursor) {
                            if vc.kind() != "variable_declarator" {
                                continue;
                            }
                            let Some(name) = get_node_name(vc, self.source) else {
                                continue;
                            };
                            let mut sym = ExtractedSymbol::new(
                                self.path,
                                name,
                                "property",
                                None,
                                Some(class_index),
                                field_signature(child, self.source),
                                child.start_byte(),
                                child.end_byte(),
                                child.start_position().row as i64 + 1,
                                child.end_position().row as i64 + 1,
                            );
                            sym.symbol_id = trace_core::make_member_symbol_id(
                                self.path, class_name, name, "property",
                            );
                            sym.metadata = metadata(meta.clone());
                            self.symbols.push(sym);
                        }
                    }
                } else if let Some(name) = get_node_name(child, self.source) {
                    let mut sym = ExtractedSymbol::new(
                        self.path,
                        name,
                        "property",
                        None,
                        Some(class_index),
                        extract_signature(child, self.source),
                        child.start_byte(),
                        child.end_byte(),
                        child.start_position().row as i64 + 1,
                        child.end_position().row as i64 + 1,
                    );
                    sym.symbol_id =
                        trace_core::make_member_symbol_id(self.path, class_name, name, "property");
                    sym.metadata = metadata(meta);
                    self.symbols.push(sym);
                }
            }
        }
    }

    fn extract_enum_members(&mut self, body: Node, enum_name: &str, enum_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "enum_member_declaration" {
                    continue;
                }
                let Some(name) = get_node_name(child, self.source) else {
                    continue;
                };
                let mut sym = ExtractedSymbol::new(
                    self.path,
                    name,
                    "enum_case",
                    None,
                    Some(enum_index),
                    None,
                    child.start_byte(),
                    child.end_byte(),
                    child.start_position().row as i64 + 1,
                    child.end_position().row as i64 + 1,
                );
                sym.symbol_id =
                    trace_core::make_member_symbol_id(self.path, enum_name, name, "enum_case");
                self.symbols.push(sym);
            }
        }
    }
}

fn make_fqn(namespace_name: Option<&str>, name: &str) -> String {
    match namespace_name {
        Some(ns) if !ns.is_empty() => format!("{ns}.{name}"),
        _ => name.to_string(),
    }
}

fn metadata(map: Map<String, Value>) -> Option<Value> {
    if map.is_empty() {
        None
    } else {
        Some(Value::Object(map))
    }
}

fn string_array(items: &[String]) -> Value {
    Value::Array(items.iter().cloned().map(Value::String).collect())
}

fn get_node_name<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    if let Some(name) = node.child_by_field_name("name") {
        let text = util::node_text(name, source).trim();
        if !text.is_empty() {
            return Some(text);
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "identifier" {
                let text = util::node_text(child, source).trim();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn find_child_by_kind<'tree>(node: Node<'tree>, kind: &str) -> Option<Node<'tree>> {
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == kind {
                return Some(child);
            }
        }
    }
    None
}

fn find_body<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    if let Some(body) = node.child_by_field_name("body") {
        return Some(body);
    }
    find_child_by_kind(node, "declaration_list")
}

fn extract_namespace_name<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    if let Some(name) = node.child_by_field_name("name") {
        let text = util::node_text(name, source).trim();
        if !text.is_empty() {
            return Some(text);
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "qualified_name" || child.kind() == "identifier" {
                let text = util::node_text(child, source).trim();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn extract_modifiers(node: Node, source: &str) -> Vec<String> {
    const KEYWORDS: &[&str] = &[
        "public",
        "private",
        "protected",
        "internal",
        "static",
        "abstract",
        "sealed",
        "virtual",
        "override",
        "readonly",
        "const",
        "new",
        "partial",
        "async",
        "extern",
        "unsafe",
        "volatile",
        "ref",
        "required",
        "file",
    ];
    let mut keywords = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() == "modifier" {
                let text = util::node_text(child, source).trim();
                if !text.is_empty() {
                    keywords.push(text.to_string());
                }
            } else if !child.is_named() {
                let text = util::node_text(child, source);
                if KEYWORDS.contains(&text) {
                    keywords.push(text.to_string());
                }
            }
        }
    }
    keywords
}

fn extract_attributes(node: Node, source: &str) -> Vec<String> {
    let mut attrs = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() != "attribute_list" {
                continue;
            }
            {
                let mut cursor = child.walk();
                for attr in child.named_children(&mut cursor) {
                    if attr.kind() != "attribute" {
                        continue;
                    }
                    let name_node = attr.child_by_field_name("name").or_else(|| {
                        let mut cur = attr.walk();
                        let found = attr
                            .named_children(&mut cur)
                            .find(|c| c.kind() == "identifier" || c.kind() == "qualified_name");
                        found
                    });
                    if let Some(name_node) = name_node {
                        let text = util::node_text(name_node, source).trim();
                        if !text.is_empty() {
                            attrs.push(text.to_string());
                        }
                    }
                }
            }
        }
    }
    attrs
}

fn extract_base_types(node: Node, source: &str) -> Vec<String> {
    let mut bases = Vec::new();
    let Some(base_list) = find_child_by_kind(node, "base_list") else {
        return bases;
    };
    {
        let mut cursor = base_list.walk();
        for child in base_list.named_children(&mut cursor) {
            if child.kind() == "argument_list" {
                continue;
            }
            let text = util::node_text(child, source).trim();
            let text = if matches!(
                child.kind(),
                "identifier" | "generic_name" | "qualified_name"
            ) {
                text
            } else {
                text.trim_start_matches(':').trim()
            };
            if !text.is_empty() {
                bases.push(text.to_string());
            }
        }
    }
    bases
}

fn find_visibility(modifiers: &[String]) -> Option<&str> {
    modifiers
        .iter()
        .find(|m| matches!(m.as_str(), "public" | "private" | "protected" | "internal"))
        .map(String::as_str)
}

fn extract_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let first_line = text.lines().next().unwrap_or("").trim();
    if let Some(idx) = first_line.find('{') {
        if idx > 0 {
            let cleaned = first_line[..idx].trim();
            return (!cleaned.is_empty()).then(|| cleaned.to_string());
        }
    }
    let cleaned = first_line.strip_suffix(';').unwrap_or(first_line).trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

fn field_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let first_line = text.lines().next().unwrap_or("").trim();
    let cleaned = first_line.strip_suffix(';').unwrap_or(first_line).trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

fn extract_imports(root: Node, source: &str) -> Vec<ImportRef> {
    let mut directives = Vec::new();
    collect_using_directives(root, &mut directives);
    let mut imports = Vec::new();
    for node in directives {
        let mut namespace_name = String::new();
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if matches!(child.kind(), "qualified_name" | "identifier" | "name") {
                    namespace_name = util::node_text(child, source).trim().to_string();
                }
            }
        }
        if namespace_name.is_empty() {
            namespace_name = fallback_using_namespace(util::node_text(node, source));
        }
        if namespace_name.is_empty() {
            continue;
        }
        imports.push(ImportRef {
            specifier: namespace_name,
            line: node.start_position().row as i64 + 1,
        });
    }
    imports
}

fn fallback_using_namespace(raw: &str) -> String {
    let mut text = raw.trim();
    text = text.strip_prefix("global").unwrap_or(text).trim();
    text = text.strip_prefix("using").unwrap_or(text).trim();
    text = text.strip_prefix("static").unwrap_or(text).trim();
    text = text.strip_prefix("unsafe").unwrap_or(text).trim();
    if let Some(eq) = text.find('=') {
        text = text[eq + 1..].trim();
    }
    let end = text
        .find(|c: char| c.is_whitespace() || c == ';')
        .unwrap_or(text.len());
    text[..end].trim().to_string()
}

fn collect_using_directives<'tree>(node: Node<'tree>, out: &mut Vec<Node<'tree>>) {
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "using_directive" {
                out.push(child);
            } else {
                collect_using_directives(child, out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        CSharpPlugin.parse("src/Program.cs", src).unwrap()
    }

    fn by_id<'a>(parsed: &'a ParsedFile, id: &str) -> &'a ExtractedSymbol {
        parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == id)
            .unwrap_or_else(|| {
                panic!(
                    "missing symbol {id}; got {:?}",
                    parsed
                        .symbols
                        .iter()
                        .map(|s| &s.symbol_id)
                        .collect::<Vec<_>>()
                )
            })
    }

    #[test]
    fn extracts_namespaces_types_and_members() {
        let parsed = parse(
            r#"using System;
using System.Collections.Generic;

namespace MyApp.Models
{
    [Serializable]
    public class User : BaseEntity, IComparable<User>
    {
        public string Name { get; set; }
        private const int MAX = 10;
        public static readonly string Tag = "user";
        private int age;

        public User(string name) { Name = name; }
        public async Task<int> CountAsync() { return 1; }
    }
}
"#,
        );
        let ns = by_id(&parsed, "src/Program.cs::MyApp.Models#namespace");
        assert_eq!(ns.kind, "namespace");
        assert_eq!(ns.fqn.as_deref(), Some("MyApp.Models"));
        assert_eq!(ns.signature.as_deref(), Some("namespace MyApp.Models"));

        let class = by_id(&parsed, "src/Program.cs::User#class");
        assert_eq!(class.fqn.as_deref(), Some("MyApp.Models.User"));
        let meta = class.metadata.as_ref().unwrap();
        assert_eq!(meta["attributes"], serde_json::json!(["Serializable"]));
        assert_eq!(
            meta["baseTypes"],
            serde_json::json!(["BaseEntity", "IComparable<User>"])
        );
        assert_eq!(meta["visibility"], "public");

        let ctor = by_id(&parsed, "src/Program.cs::User::User#method");
        assert_eq!(ctor.metadata.as_ref().unwrap()["isConstructor"], true);
        let method = by_id(&parsed, "src/Program.cs::User::CountAsync#method");
        assert_eq!(method.metadata.as_ref().unwrap()["async"], true);
        assert_eq!(
            method.parent_index,
            Some(
                parsed
                    .symbols
                    .iter()
                    .position(|s| s.symbol_id == "src/Program.cs::User#class")
                    .unwrap()
            )
        );

        let prop = by_id(&parsed, "src/Program.cs::User::Name#property");
        assert_eq!(prop.kind, "property");
        let max = by_id(&parsed, "src/Program.cs::User::MAX#constant");
        assert_eq!(max.kind, "constant");
        assert_eq!(max.metadata.as_ref().unwrap()["const"], true);
        let tag = by_id(&parsed, "src/Program.cs::User::Tag#variable");
        assert_eq!(tag.kind, "variable");
        assert_eq!(tag.metadata.as_ref().unwrap()["static"], true);
        assert_eq!(tag.metadata.as_ref().unwrap()["readonly"], true);
        assert_eq!(
            by_id(&parsed, "src/Program.cs::User::age#variable").kind,
            "variable"
        );

        let imports: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(imports, vec!["System", "System.Collections.Generic"]);
        assert!(parsed.calls.is_empty());
    }

    #[test]
    fn extracts_structs_records_delegates_enums_interfaces_and_events() {
        let parsed = parse(
            r#"using System;
using static System.Math;
using Alias = System.Collections.Generic.List<string>;

namespace MyApp
{
    public interface IService
    {
        void Start();
        string Name { get; }
        event EventHandler Changed;
    }

    public struct Point
    {
        public double X;
    }

    public enum Color
    {
        Red,
        Green
    }

    public record Person(string Name, int Age);

    public delegate void Handler(string message);

    public class Bus
    {
        public event EventHandler Changed;
        public event EventHandler Extended
        {
            add {}
            remove {}
        }
    }
}
"#,
        );
        let iface = by_id(&parsed, "src/Program.cs::IService#interface");
        assert_eq!(iface.kind, "interface");
        assert_eq!(iface.fqn.as_deref(), Some("MyApp.IService"));
        assert!(parsed.symbols.iter().any(|s| s.symbol_id
            == "src/Program.cs::IService::Changed#property"
            && s.metadata.as_ref().unwrap()["csharpKind"] == "event"));

        let point = by_id(&parsed, "src/Program.cs::Point#class");
        assert_eq!(point.metadata.as_ref().unwrap()["csharpKind"], "struct");
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/Program.cs::Point::X#variable"));

        let color = by_id(&parsed, "src/Program.cs::Color#enum");
        assert_eq!(color.kind, "enum");
        assert_eq!(
            parsed
                .symbols
                .iter()
                .filter(|s| s.kind == "enum_case")
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Red", "Green"]
        );

        let record = by_id(&parsed, "src/Program.cs::Person#class");
        assert_eq!(record.metadata.as_ref().unwrap()["csharpKind"], "record");
        let delegate = by_id(&parsed, "src/Program.cs::Handler#type");
        assert_eq!(delegate.kind, "type");
        assert_eq!(
            delegate.metadata.as_ref().unwrap()["csharpKind"],
            "delegate"
        );

        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/Program.cs::Bus::Changed#property"
                && s.metadata.as_ref().unwrap()["csharpKind"] == "event"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/Program.cs::Bus::Extended#property"
                && s.metadata.as_ref().unwrap()["csharpKind"] == "event"));

        let imports: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(
            imports,
            vec![
                "System",
                "System.Math",
                "System.Collections.Generic.List<string>"
            ]
        );
    }

    #[test]
    fn extracts_file_scoped_namespace_and_nested_types() {
        let parsed = parse(
            r#"namespace Outer.Inner;

using System.Text;

public class FileScoped
{
    public void Run() {}
}
"#,
        );
        let ns = by_id(&parsed, "src/Program.cs::Outer.Inner#namespace");
        assert_eq!(ns.fqn.as_deref(), Some("Outer.Inner"));
        let cls = by_id(&parsed, "src/Program.cs::FileScoped#class");
        assert_eq!(cls.fqn.as_deref(), Some("Outer.Inner.FileScoped"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/Program.cs::FileScoped::Run#method"));
        let imports: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(imports, vec!["System.Text"]);

        let block = parse(
            r#"namespace Block
{
    using IO;

    public class Container
    {
        public class Nested
        {
            public void Go() {}
        }
    }
}
"#,
        );
        let nested = by_id(&block, "src/Program.cs::Nested#class");
        assert_eq!(nested.fqn.as_deref(), Some("Block.Nested"));
        assert_eq!(nested.parent_index, None);
        assert!(block
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/Program.cs::Nested::Go#method"));
        let block_imports: Vec<&str> = block.imports.iter().map(|i| i.specifier.as_str()).collect();
        assert_eq!(block_imports, vec!["IO"]);
    }

    #[test]
    fn spans_are_utf8_byte_offsets_on_non_ascii_source() {
        let src = "public class Greeter\n{\n    public string Greet() { return \"héllo\"; }\n}\n";
        let parsed = CSharpPlugin.parse("src/Greeter.cs", src).unwrap();
        let method = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "src/Greeter.cs::Greeter::Greet#method")
            .expect("Greet method");
        let slice = &src[method.byte_start..method.byte_end];
        assert!(slice.starts_with("public string Greet()"), "slice: {slice}");
        assert!(slice.contains("héllo"));
        assert_eq!(slice.len(), method.byte_end - method.byte_start);
        assert_eq!(method.line_start, 3);
    }
}
