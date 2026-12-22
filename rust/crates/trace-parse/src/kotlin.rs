// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Kotlin language plugin (tree-sitter-kotlin-ng).
//!
//! Mirrors `src/indexer/plugins/language/kotlin/` conventions:
//! - top-level id `path::Name#kind`; nested declarations keep the immediate
//!   parent segment (`path::Parent::Inner#class`), members use the declaring
//!   class name (`path::Class::member#kind`)
//! - nested class FQNs drop the outer class (`package.Inner`); companion
//!   members include `package.Outer.Companion.member`
//! - imports emit the TS `from` value (`pkg.name` or `pkg.name.*`)

use serde_json::{Map, Value};
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

use crate::util;
use crate::LanguagePlugin;

/// Tree-sitter plugin for Kotlin (`.kt`, `.kts`).
pub struct KotlinPlugin;

impl LanguagePlugin for KotlinPlugin {
    fn name(&self) -> &'static str {
        "kotlin"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Kotlin]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_kotlin_ng::LANGUAGE.into();
        let tree = util::parse_tree(language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();

        let package_name = extract_package_name(root, source);
        let mut extractor = Extractor {
            path,
            source,
            symbols: Vec::new(),
        };
        extractor.walk_top_level(root, package_name.as_deref());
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
    fn walk_top_level(&mut self, node: Node, package_name: Option<&str>) {
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "class_declaration" => {
                        self.extract_class_declaration(child, package_name, None)
                    }
                    "object_declaration" => {
                        self.extract_object_declaration(child, package_name, None)
                    }
                    "function_declaration" => self.extract_top_level_function(child, package_name),
                    "property_declaration" => self.extract_top_level_property(child, package_name),
                    "type_alias" => self.extract_type_alias(child, package_name),
                    _ => {}
                }
            }
        }
    }

    fn extract_class_declaration(
        &mut self,
        node: Node,
        package_name: Option<&str>,
        parent_name: Option<&str>,
    ) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let kind = detect_class_kind(node, self.source);
        let fqn = make_fqn(package_name, name);
        let symbol_id = make_id(self.path, name, kind, parent_name);
        let modifiers = extract_modifiers(node, self.source);
        let annotations = extract_annotations(node, self.source);
        let (extends, implements) = extract_heritage(node, self.source);

        let mut meta = Map::new();
        if !annotations.is_empty() {
            meta.insert("annotations".into(), string_array(&annotations));
        }
        if !modifiers.is_empty() {
            meta.insert("modifiers".into(), Value::String(modifiers.join(" ")));
        }
        for (flag, key) in [
            ("data", "data"),
            ("sealed", "sealed"),
            ("abstract", "abstract"),
            ("open", "open"),
            ("inner", "inner"),
            ("annotation", "annotation"),
        ] {
            if modifiers.iter().any(|m| m == flag) {
                meta.insert(key.into(), Value::Bool(true));
            }
        }
        if let Some(extends) = extends {
            meta.insert("extends".into(), Value::String(extends));
        }
        if let Some(implements) = implements {
            meta.insert("implements".into(), string_array(&implements));
        }

        let class_index = self.symbols.len();
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = symbol_id;
        sym.metadata = metadata(meta);
        self.symbols.push(sym);

        let Some(body) = find_class_body(node) else {
            return;
        };
        self.extract_class_methods(body, name, class_index, package_name);
        self.extract_class_properties(body, name, class_index, package_name);
        self.extract_companion_object(body, name, class_index, package_name);
        if kind == "enum" {
            self.extract_enum_entries(body, name, class_index);
        }
        {
            let mut cursor = body.walk();
            for inner in body.named_children(&mut cursor) {
                match inner.kind() {
                    "class_declaration" => {
                        self.extract_class_declaration(inner, package_name, Some(name))
                    }
                    "object_declaration" => {
                        self.extract_object_declaration(inner, package_name, Some(name))
                    }
                    _ => {}
                }
            }
        }
    }

    fn extract_object_declaration(
        &mut self,
        node: Node,
        package_name: Option<&str>,
        parent_name: Option<&str>,
    ) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(package_name, name);
        let symbol_id = make_id(self.path, name, "class", parent_name);
        let modifiers = extract_modifiers(node, self.source);
        let annotations = extract_annotations(node, self.source);
        let (extends, implements) = extract_heritage(node, self.source);

        let mut meta = Map::new();
        meta.insert("object".into(), Value::Bool(true));
        if !annotations.is_empty() {
            meta.insert("annotations".into(), string_array(&annotations));
        }
        if !modifiers.is_empty() {
            meta.insert("modifiers".into(), Value::String(modifiers.join(" ")));
        }
        if let Some(extends) = extends {
            meta.insert("extends".into(), Value::String(extends));
        }
        if let Some(implements) = implements {
            meta.insert("implements".into(), string_array(&implements));
        }

        let object_index = self.symbols.len();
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
        sym.symbol_id = symbol_id;
        sym.metadata = metadata(meta);
        self.symbols.push(sym);

        let Some(body) = find_class_body(node) else {
            return;
        };
        self.extract_class_methods(body, name, object_index, package_name);
        self.extract_class_properties(body, name, object_index, package_name);
        {
            let mut cursor = body.walk();
            for inner in body.named_children(&mut cursor) {
                match inner.kind() {
                    "class_declaration" => {
                        self.extract_class_declaration(inner, package_name, Some(name))
                    }
                    "object_declaration" => {
                        self.extract_object_declaration(inner, package_name, Some(name))
                    }
                    _ => {}
                }
            }
        }
    }

    fn extract_top_level_function(&mut self, node: Node, package_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let modifiers = extract_modifiers(node, self.source);
        let annotations = extract_annotations(node, self.source);
        let fqn = make_fqn(package_name, name);
        let mut meta = Map::new();
        if !annotations.is_empty() {
            meta.insert("annotations".into(), string_array(&annotations));
        }
        if modifiers.iter().any(|m| m == "suspend") {
            meta.insert("suspend".into(), Value::Bool(true));
        }
        if modifiers.iter().any(|m| m == "inline") {
            meta.insert("inline".into(), Value::Bool(true));
        }
        if let Some(visibility) = find_visibility(&modifiers) {
            meta.insert("visibility".into(), Value::String(visibility.to_string()));
        }

        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "function",
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "function");
        sym.metadata = metadata(meta);
        self.symbols.push(sym);
    }

    fn extract_top_level_property(&mut self, node: Node, package_name: Option<&str>) {
        let modifiers = extract_modifiers(node, self.source);
        let is_const = modifiers.iter().any(|m| m == "const");
        let is_val = has_token_text(node, self.source, "val");

        let mut name = None;
        let mut type_text = None;
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "variable_declaration" {
                    name = get_node_name(child, self.source);
                    {
                        let mut cursor = child.walk();
                        for vc in child.named_children(&mut cursor) {
                            {
                                if vc.kind() == "user_type" || vc.kind() == "nullable_type" {
                                    type_text =
                                        Some(util::node_text(vc, self.source).trim().to_string());
                                }
                            }
                        }
                    }
                    break;
                }
            }
        }
        if name.is_none() {
            name = get_node_name(node, self.source);
        }
        let Some(name) = name else {
            return;
        };
        let is_constant = is_const || (is_val && is_all_caps(name));
        let kind = if is_constant { "constant" } else { "property" };
        let fqn = make_fqn(package_name, name);
        let mut meta = Map::new();
        if let Some(type_text) = type_text {
            if !type_text.is_empty() {
                meta.insert("type".into(), Value::String(type_text));
            }
        }
        if is_val {
            meta.insert("val".into(), Value::Bool(true));
        }
        if let Some(visibility) = find_visibility(&modifiers) {
            meta.insert("visibility".into(), Value::String(visibility.to_string()));
        }

        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, kind);
        sym.metadata = metadata(meta);
        self.symbols.push(sym);
    }

    fn extract_type_alias(&mut self, node: Node, package_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(package_name, name);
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
        self.symbols.push(sym);
    }

    fn extract_class_methods(
        &mut self,
        body: Node,
        class_name: &str,
        class_index: usize,
        fqn_prefix: Option<&str>,
    ) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match child.kind() {
                    "function_declaration" => {
                        let Some(name) = get_node_name(child, self.source) else {
                            continue;
                        };
                        let modifiers = extract_modifiers(child, self.source);
                        let annotations = extract_annotations(child, self.source);
                        let mut meta = Map::new();
                        if !annotations.is_empty() {
                            meta.insert("annotations".into(), string_array(&annotations));
                        }
                        for (flag, key) in [
                            ("override", "override"),
                            ("suspend", "suspend"),
                            ("abstract", "abstract"),
                            ("open", "open"),
                            ("inline", "inline"),
                        ] {
                            if modifiers.iter().any(|m| m == flag) {
                                meta.insert(key.into(), Value::Bool(true));
                            }
                        }
                        if let Some(visibility) = find_visibility(&modifiers) {
                            meta.insert("visibility".into(), Value::String(visibility.to_string()));
                        }
                        let fqn = match fqn_prefix {
                            Some(prefix) if !prefix.is_empty() => {
                                format!("{prefix}.{class_name}.{name}")
                            }
                            _ => format!("{class_name}.{name}"),
                        };
                        let mut sym = ExtractedSymbol::new(
                            self.path,
                            name,
                            "method",
                            Some(fqn),
                            Some(class_index),
                            extract_signature(child, self.source),
                            child.start_byte(),
                            child.end_byte(),
                            child.start_position().row as i64 + 1,
                            child.end_position().row as i64 + 1,
                        );
                        sym.symbol_id = trace_core::make_member_symbol_id(
                            self.path, class_name, name, "method",
                        );
                        sym.metadata = metadata(meta);
                        self.symbols.push(sym);
                    }
                    "secondary_constructor" => {
                        let modifiers = extract_modifiers(child, self.source);
                        let mut meta = Map::new();
                        meta.insert("isConstructor".into(), Value::Bool(true));
                        if let Some(visibility) = find_visibility(&modifiers) {
                            meta.insert("visibility".into(), Value::String(visibility.to_string()));
                        }
                        let mut sym = ExtractedSymbol::new(
                            self.path,
                            "constructor",
                            "method",
                            None,
                            Some(class_index),
                            extract_signature(child, self.source),
                            child.start_byte(),
                            child.end_byte(),
                            child.start_position().row as i64 + 1,
                            child.end_position().row as i64 + 1,
                        );
                        sym.symbol_id = trace_core::make_member_symbol_id(
                            self.path,
                            class_name,
                            "constructor",
                            "method",
                        );
                        sym.metadata = metadata(meta);
                        self.symbols.push(sym);
                    }
                    _ => {}
                }
            }
        }
    }

    fn extract_class_properties(
        &mut self,
        body: Node,
        class_name: &str,
        class_index: usize,
        fqn_prefix: Option<&str>,
    ) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "property_declaration" {
                    continue;
                }
                let Some(info) = extract_property_info(child, self.source) else {
                    continue;
                };
                let modifiers = extract_modifiers(child, self.source);
                let kind = if info.is_const {
                    "constant"
                } else {
                    "property"
                };
                let mut meta = Map::new();
                if let Some(type_text) = info.type_text {
                    if !type_text.is_empty() {
                        meta.insert("type".into(), Value::String(type_text));
                    }
                }
                if info.is_val {
                    meta.insert("val".into(), Value::Bool(true));
                }
                for (flag, key) in [
                    ("override", "override"),
                    ("lateinit", "lateinit"),
                    ("lazy", "lazy"),
                ] {
                    if modifiers.iter().any(|m| m == flag) {
                        meta.insert(key.into(), Value::Bool(true));
                    }
                }
                if let Some(visibility) = find_visibility(&modifiers) {
                    meta.insert("visibility".into(), Value::String(visibility.to_string()));
                }
                let fqn = match fqn_prefix {
                    Some(prefix) if !prefix.is_empty() => {
                        format!("{prefix}.{class_name}.{}", info.name)
                    }
                    _ => format!("{class_name}.{}", info.name),
                };
                let name = info.name;
                let mut sym = ExtractedSymbol::new(
                    self.path,
                    name.clone(),
                    kind,
                    Some(fqn),
                    Some(class_index),
                    extract_signature(child, self.source),
                    child.start_byte(),
                    child.end_byte(),
                    child.start_position().row as i64 + 1,
                    child.end_position().row as i64 + 1,
                );
                sym.symbol_id =
                    trace_core::make_member_symbol_id(self.path, class_name, &name, kind);
                sym.metadata = metadata(meta);
                self.symbols.push(sym);
            }
        }
    }

    fn extract_companion_object(
        &mut self,
        body: Node,
        outer_name: &str,
        outer_index: usize,
        package_name: Option<&str>,
    ) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "companion_object" {
                    continue;
                }
                let companion_name = get_node_name(child, self.source).unwrap_or("Companion");
                let fqn = match package_name {
                    Some(pkg) if !pkg.is_empty() => {
                        format!("{pkg}.{outer_name}.{companion_name}")
                    }
                    _ => format!("{outer_name}.{companion_name}"),
                };
                let companion_index = self.symbols.len();
                let mut sym = ExtractedSymbol::new(
                    self.path,
                    companion_name,
                    "class",
                    Some(fqn),
                    Some(outer_index),
                    extract_signature(child, self.source),
                    child.start_byte(),
                    child.end_byte(),
                    child.start_position().row as i64 + 1,
                    child.end_position().row as i64 + 1,
                );
                sym.symbol_id = trace_core::make_member_symbol_id(
                    self.path,
                    outer_name,
                    companion_name,
                    "class",
                );
                let mut meta = Map::new();
                meta.insert("companion".into(), Value::Bool(true));
                sym.metadata = metadata(meta);
                self.symbols.push(sym);

                let companion_body = find_child_by_kind(child, "class_body");
                if let Some(companion_body) = companion_body {
                    let prefix = match package_name {
                        Some(pkg) if !pkg.is_empty() => format!("{pkg}.{outer_name}"),
                        _ => outer_name.to_string(),
                    };
                    self.extract_class_methods(
                        companion_body,
                        companion_name,
                        companion_index,
                        Some(&prefix),
                    );
                    self.extract_class_properties(
                        companion_body,
                        companion_name,
                        companion_index,
                        Some(&prefix),
                    );
                }
            }
        }
    }

    fn extract_enum_entries(&mut self, body: Node, enum_name: &str, enum_index: usize) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "enum_entry" {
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

struct PropertyInfo {
    name: String,
    type_text: Option<String>,
    is_const: bool,
    is_val: bool,
}

fn make_fqn(package_name: Option<&str>, name: &str) -> String {
    match package_name {
        Some(pkg) if !pkg.is_empty() => format!("{pkg}.{name}"),
        _ => name.to_string(),
    }
}

fn make_id(path: &str, name: &str, kind: &str, parent_name: Option<&str>) -> String {
    match parent_name {
        Some(parent) => trace_core::make_member_symbol_id(path, parent, name, kind),
        None => trace_core::make_symbol_id(path, name, kind),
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
    if node.kind() == "type_alias" {
        if let Some(alias) = node.child_by_field_name("type") {
            let text = util::node_text(alias, source).trim();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if matches!(
                child.kind(),
                "type_identifier" | "simple_identifier" | "identifier"
            ) {
                let text = util::node_text(child, source).trim();
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

fn has_token_text(node: Node, source: &str, token: &str) -> bool {
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            {
                if util::node_text(child, source).trim() == token {
                    return true;
                }
            }
        }
    }
    false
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

fn find_class_body<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() == "class_body" || child.kind() == "enum_class_body" {
                return Some(child);
            }
        }
    }
    None
}

fn find_modifiers<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    find_child_by_kind(node, "modifiers")
}

fn extract_modifiers(node: Node, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(modifiers) = find_modifiers(node) else {
        return out;
    };
    {
        let mut cursor = modifiers.walk();
        for child in modifiers.named_children(&mut cursor) {
            let text = util::node_text(child, source).trim();
            // tree-sitter-kotlin-ng models `enum` as a class_modifier; the TS
            // grammar keeps it as a keyword, so it never lands in `modifiers`.
            if !text.is_empty() && text != "enum" {
                out.push(text.to_string());
            }
        }
    }
    out
}

fn strip_paren_suffix(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.ends_with(')') {
        if let Some(idx) = trimmed.find('(') {
            return trimmed[..idx].trim().to_string();
        }
    }
    trimmed.to_string()
}

fn extract_annotations(node: Node, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(modifiers) = find_modifiers(node) else {
        return out;
    };
    {
        let mut cursor = modifiers.walk();
        for child in modifiers.named_children(&mut cursor) {
            if child.kind() != "annotation" {
                continue;
            }
            let found = find_child_by_kind(child, "user_type")
                .or_else(|| find_child_by_kind(child, "constructor_invocation"));
            if let Some(found) = found {
                let cleaned = strip_paren_suffix(util::node_text(found, source));
                if !cleaned.is_empty() {
                    out.push(cleaned);
                }
            } else {
                let raw = util::node_text(child, source).trim();
                let raw = raw.strip_prefix('@').unwrap_or(raw);
                let cleaned = strip_paren_suffix(raw);
                if !cleaned.is_empty() {
                    out.push(cleaned);
                }
            }
        }
    }
    out
}

fn detect_class_kind(node: Node, source: &str) -> &'static str {
    let modifiers = extract_modifiers(node, source);
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if util::node_text(child, source) == "interface" {
                return "interface";
            }
            if child.kind() == "enum_class_body" {
                return "enum";
            }
        }
    }
    if modifiers.iter().any(|m| m == "enum") {
        return "enum";
    }
    if let Some(modifiers_node) = find_modifiers(node) {
        {
            let mut cursor = modifiers_node.walk();
            for child in modifiers_node.named_children(&mut cursor) {
                {
                    if util::node_text(child, source).trim() == "enum" {
                        return "enum";
                    }
                }
            }
        }
    }
    "class"
}

fn extract_heritage(node: Node, source: &str) -> (Option<String>, Option<Vec<String>>) {
    let mut parents = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "delegation_specifier" => collect_delegation_specifier(child, source, &mut parents),
                "delegation_specifiers" => {
                    let mut cursor = child.walk();
                    for inner in child.named_children(&mut cursor) {
                        {
                            if inner.kind() == "delegation_specifier" {
                                collect_delegation_specifier(inner, source, &mut parents);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if parents.is_empty() {
        return (None, None);
    }
    let extends = parents[0].clone();
    let implements = if parents.len() > 1 {
        Some(parents[1..].to_vec())
    } else {
        None
    };
    (Some(extends), implements)
}

fn collect_delegation_specifier(node: Node, source: &str, parents: &mut Vec<String>) {
    {
        let mut cursor = node.walk();
        for inner in node.named_children(&mut cursor) {
            match inner.kind() {
                "constructor_invocation" => {
                    if let Some(user_type) = find_child_by_kind(inner, "user_type") {
                        let text = util::node_text(user_type, source).trim();
                        if !text.is_empty() {
                            parents.push(text.to_string());
                        }
                    } else {
                        let text = strip_paren_suffix(util::node_text(inner, source));
                        if !text.is_empty() {
                            parents.push(text);
                        }
                    }
                }
                "user_type" => {
                    let text = util::node_text(inner, source).trim();
                    if !text.is_empty() {
                        parents.push(text.to_string());
                    }
                }
                "explicit_delegation" => {
                    if let Some(user_type) = find_child_by_kind(inner, "user_type") {
                        let text = util::node_text(user_type, source).trim();
                        if !text.is_empty() {
                            parents.push(text.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn extract_property_info(node: Node, source: &str) -> Option<PropertyInfo> {
    let modifiers = extract_modifiers(node, source);
    let is_const_mod = modifiers.iter().any(|m| m == "const");
    let is_val = has_token_text(node, source, "val");

    if let Some(var_decl) = find_child_by_kind(node, "variable_declaration") {
        let name = get_node_name(var_decl, source)?;
        let type_text = find_child_by_kind(var_decl, "user_type")
            .or_else(|| find_child_by_kind(var_decl, "nullable_type"))
            .map(|n| util::node_text(n, source).trim().to_string());
        return Some(PropertyInfo {
            name: name.to_string(),
            type_text,
            is_const: is_const_mod || (is_val && is_all_caps(name)),
            is_val,
        });
    }
    let name = get_node_name(node, source)?;
    let type_text = find_child_by_kind(node, "user_type")
        .or_else(|| find_child_by_kind(node, "nullable_type"))
        .map(|n| util::node_text(n, source).trim().to_string());
    Some(PropertyInfo {
        name: name.to_string(),
        type_text,
        is_const: is_const_mod || (is_val && is_all_caps(name)),
        is_val,
    })
}

fn is_all_caps(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    if rest.is_empty() {
        return false;
    }
    rest.iter()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
}

fn find_visibility(modifiers: &[String]) -> Option<&str> {
    modifiers
        .iter()
        .find(|m| matches!(m.as_str(), "public" | "private" | "protected" | "internal"))
        .map(String::as_str)
}

fn extract_package_name(root: Node, source: &str) -> Option<String> {
    let pkg_header = find_child_by_kind(root, "package_header")?;
    if let Some(ident) = find_child_by_kind(pkg_header, "qualified_identifier")
        .or_else(|| find_child_by_kind(pkg_header, "identifier"))
    {
        let text = util::node_text(ident, source).trim();
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    let raw = util::node_text(pkg_header, source).trim();
    let rest = raw.strip_prefix("package")?.trim();
    let name = rest
        .split(|c: char| c.is_whitespace() || c == ';')
        .next()
        .unwrap_or("")
        .trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn extract_imports(root: Node, source: &str) -> Vec<ImportRef> {
    let mut nodes = Vec::new();
    collect_import_nodes(root, &mut nodes);
    let mut imports = Vec::new();
    for node in nodes {
        let path = find_child_by_kind(node, "qualified_identifier")
            .or_else(|| find_child_by_kind(node, "identifier"))
            .map(|n| util::node_text(n, source).trim().to_string())
            .unwrap_or_default();
        if path.is_empty() {
            continue;
        }
        let mut is_wildcard = false;
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                {
                    if child.kind() == "wildcard_import"
                        || util::node_text(child, source).trim() == "*"
                    {
                        is_wildcard = true;
                    }
                }
            }
        }
        if util::node_text(node, source).contains('*') {
            is_wildcard = true;
        }
        let full_path = if is_wildcard {
            format!("{path}.*")
        } else {
            path
        };
        imports.push(ImportRef {
            specifier: full_path,
            line: node.start_position().row as i64 + 1,
        });
    }
    imports
}

fn collect_import_nodes<'tree>(node: Node<'tree>, out: &mut Vec<Node<'tree>>) {
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "import" | "import_header" => out.push(child),
                "import_list" => collect_import_nodes(child, out),
                _ => {}
            }
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        KotlinPlugin.parse("com/example/App.kt", src).unwrap()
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
    fn extracts_classes_functions_and_imports() {
        let parsed = parse(
            r#"package com.example

import java.util.List
import kotlinx.coroutines.launch as launchCoroutine
import java.util.*

@RestController
@RequestMapping("/api")
data class UserService(val name: String) {
    private val count: Int = 0
    const val MAX_VALUE = 10

    @GetMapping("/users")
    suspend fun fetch(): List<User> {
        return emptyList()
    }

    constructor(name: String, count: Int) : this(name)

    override fun close() {}
}

fun fetchUser(id: Long): User {
    return User()
}
"#,
        );
        let class = by_id(&parsed, "com/example/App.kt::UserService#class");
        assert_eq!(class.kind, "class");
        assert_eq!(class.fqn.as_deref(), Some("com.example.UserService"));
        let meta = class.metadata.as_ref().unwrap();
        assert_eq!(meta["data"], true);
        assert_eq!(
            meta["annotations"],
            serde_json::json!(["RestController", "RequestMapping"])
        );
        assert_eq!(
            meta["modifiers"],
            "@RestController @RequestMapping(\"/api\") data"
        );

        let fetch = by_id(&parsed, "com/example/App.kt::UserService::fetch#method");
        assert_eq!(fetch.fqn.as_deref(), Some("com.example.UserService.fetch"));
        assert_eq!(fetch.metadata.as_ref().unwrap()["suspend"], true);
        assert_eq!(fetch.parent_index, Some(0));

        let ctor = by_id(
            &parsed,
            "com/example/App.kt::UserService::constructor#method",
        );
        assert_eq!(ctor.fqn, None);
        assert_eq!(ctor.metadata.as_ref().unwrap()["isConstructor"], true);

        let close = by_id(&parsed, "com/example/App.kt::UserService::close#method");
        assert_eq!(close.metadata.as_ref().unwrap()["override"], true);

        let count = by_id(&parsed, "com/example/App.kt::UserService::count#property");
        assert_eq!(count.kind, "property");
        assert_eq!(count.metadata.as_ref().unwrap()["type"], "Int");
        assert_eq!(count.metadata.as_ref().unwrap()["val"], true);
        assert_eq!(count.metadata.as_ref().unwrap()["visibility"], "private");

        let max = by_id(
            &parsed,
            "com/example/App.kt::UserService::MAX_VALUE#constant",
        );
        assert_eq!(max.kind, "constant");
        assert_eq!(max.metadata.as_ref().unwrap()["val"], true);

        let top_fn = by_id(&parsed, "com/example/App.kt::fetchUser#function");
        assert_eq!(top_fn.fqn.as_deref(), Some("com.example.fetchUser"));
        assert_eq!(top_fn.parent_index, None);

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(
            specs,
            vec!["java.util.List", "kotlinx.coroutines.launch", "java.util.*"]
        );
        assert!(parsed.calls.is_empty());
    }

    #[test]
    fn preserves_ts_nested_and_companion_identity_rules() {
        let parsed = parse(
            r#"package com.example

sealed class Result {
    data class Success(val value: String) : Result()
    data class Failure(val error: Throwable) : Result()
}

class UserService {
    companion object {
        const val TAG = "UserService"

        fun create(): UserService = UserService("x")
    }

    class Inner {
        fun deep() {}
    }

    object NestedObj {
        fun objFun() {}
    }

    enum class Status {
        ACTIVE,
        INACTIVE
    }
}

object DatabasePool {
    fun getConnection() {}
}
"#,
        );
        let result = by_id(&parsed, "com/example/App.kt::Result#class");
        assert_eq!(result.metadata.as_ref().unwrap()["sealed"], true);
        let success = by_id(&parsed, "com/example/App.kt::Result::Success#class");
        assert_eq!(success.fqn.as_deref(), Some("com.example.Success"));
        assert_eq!(success.parent_index, None);

        let companion = by_id(&parsed, "com/example/App.kt::UserService::Companion#class");
        assert_eq!(
            companion.fqn.as_deref(),
            Some("com.example.UserService.Companion")
        );
        assert_eq!(companion.metadata.as_ref().unwrap()["companion"], true);
        let companion_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "com/example/App.kt::UserService::Companion#class")
            .unwrap();
        assert_eq!(
            companion.parent_index,
            Some(
                parsed
                    .symbols
                    .iter()
                    .position(|s| s.symbol_id == "com/example/App.kt::UserService#class")
                    .unwrap()
            )
        );

        // Companion members use the companion name as their parent id segment,
        // while FQNs include the outer class.
        let create = by_id(&parsed, "com/example/App.kt::Companion::create#method");
        assert_eq!(
            create.fqn.as_deref(),
            Some("com.example.UserService.Companion.create")
        );
        assert_eq!(create.parent_index, Some(companion_idx));
        let tag = by_id(&parsed, "com/example/App.kt::Companion::TAG#constant");
        assert_eq!(
            tag.fqn.as_deref(),
            Some("com.example.UserService.Companion.TAG")
        );

        // Nested class id keeps the outer name, fqn drops it, and members use
        // the nested class name (not the outer name) as their id segment.
        let inner = by_id(&parsed, "com/example/App.kt::UserService::Inner#class");
        assert_eq!(inner.fqn.as_deref(), Some("com.example.Inner"));
        let inner_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "com/example/App.kt::UserService::Inner#class")
            .unwrap();
        let deep = by_id(&parsed, "com/example/App.kt::Inner::deep#method");
        assert_eq!(deep.fqn.as_deref(), Some("com.example.Inner.deep"));
        assert_eq!(deep.parent_index, Some(inner_idx));

        let nested_obj = by_id(&parsed, "com/example/App.kt::UserService::NestedObj#class");
        assert_eq!(nested_obj.metadata.as_ref().unwrap()["object"], true);
        assert_eq!(nested_obj.fqn.as_deref(), Some("com.example.NestedObj"));

        let status = by_id(&parsed, "com/example/App.kt::UserService::Status#enum");
        assert_eq!(status.kind, "enum");
        assert_eq!(status.fqn.as_deref(), Some("com.example.Status"));
        assert!(status.metadata.is_none());
        assert_eq!(
            parsed
                .symbols
                .iter()
                .filter(|s| s.kind == "enum_case")
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["ACTIVE", "INACTIVE"]
        );

        let pool = by_id(&parsed, "com/example/App.kt::DatabasePool#class");
        assert_eq!(pool.metadata.as_ref().unwrap()["object"], true);
        assert_eq!(pool.fqn.as_deref(), Some("com.example.DatabasePool"));
    }

    #[test]
    fn extracts_heritage_typealias_and_constants() {
        let parsed = parse(
            r#"package com.example

class Repository : BaseRepo(), Serializable, Closeable {
    override fun close() {}
}

typealias EventHandler = (String, Int) -> Unit

const val API_URL = "http://api"
val SOME_NAME = "x"
val lowerCase = "x"
"#,
        );
        let repo = by_id(&parsed, "com/example/App.kt::Repository#class");
        let meta = repo.metadata.as_ref().unwrap();
        assert_eq!(meta["extends"], "BaseRepo");
        assert_eq!(
            meta["implements"],
            serde_json::json!(["Serializable", "Closeable"])
        );

        let alias = by_id(&parsed, "com/example/App.kt::EventHandler#type");
        assert_eq!(alias.kind, "type");
        assert_eq!(alias.fqn.as_deref(), Some("com.example.EventHandler"));

        assert_eq!(
            by_id(&parsed, "com/example/App.kt::API_URL#constant").kind,
            "constant"
        );
        assert_eq!(
            by_id(&parsed, "com/example/App.kt::SOME_NAME#constant").kind,
            "constant"
        );
        assert_eq!(
            by_id(&parsed, "com/example/App.kt::lowerCase#property").kind,
            "property"
        );
    }

    #[test]
    fn spans_are_utf8_byte_offsets_on_non_ascii_source() {
        let src = "@file:JvmName(\"AppKt\")\npackage com.example\n\nfun greet(): String {\n    return \"héllo\"\n}\n";
        let parsed = KotlinPlugin.parse("com/example/App.kt", src).unwrap();
        let fn_sym = by_id(&parsed, "com/example/App.kt::greet#function");
        let slice = &src[fn_sym.byte_start..fn_sym.byte_end];
        assert!(slice.starts_with("fun greet()"), "slice: {slice}");
        assert!(slice.contains("héllo"));
        assert_eq!(slice.len(), fn_sym.byte_end - fn_sym.byte_start);
        assert_eq!(fn_sym.line_start, 4);
    }
}
