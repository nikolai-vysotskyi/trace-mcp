// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Scala language plugin (tree-sitter-scala).
//!
//! Mirrors `src/indexer/plugins/language/scala/index.ts` + `helpers.ts`:
//! packages (namespace symbol), classes/objects/case classes, traits, enums
//! and enum cases, top-level functions/vals/vars/type aliases/given instances,
//! members (methods, vals, vars, type aliases) inside bodies, and `import`
//! edges.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

use crate::util;
use crate::LanguagePlugin;

const MODIFIER_TYPES: &[&str] = &[
    "sealed",
    "abstract",
    "final",
    "implicit",
    "lazy",
    "override",
    "private",
    "protected",
    "open",
    "transparent",
    "inline",
    "opaque",
    "export",
];

const DEFINITION_KEYWORDS: &[&str] = &[
    "class", "object", "trait", "def", "val", "var", "type", "enum", "given",
];

const TYPE_NAME_KINDS: &[&str] = &["type_identifier", "generic_type", "stable_type_identifier"];

/// Tree-sitter plugin for Scala (`.scala`, `.sc`).
pub struct ScalaPlugin;

impl LanguagePlugin for ScalaPlugin {
    fn name(&self) -> &'static str {
        "scala"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Scala]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_scala::LANGUAGE.into();
        let tree = util::parse_tree(language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;

        let mut ex = Extractor {
            path,
            source,
            symbols: Vec::new(),
        };
        let root = tree.root_node();

        let mut package_parts: Vec<String> = Vec::new();
        {
            let mut cursor = root.walk();
            for child in root.named_children(&mut cursor) {
                if child.kind() == "package_clause" {
                    if let Some(pkg) = extract_package_name(child, source) {
                        let signature = Some(format!("package {pkg}"));
                        ex.push_symbol(
                            child,
                            &pkg,
                            "namespace",
                            pkg.clone(),
                            None,
                            None,
                            signature,
                            None,
                        );
                        package_parts.push(pkg);
                    }
                }
            }
        }
        let package_name = package_parts.join(".");

        ex.walk_top_level(
            root,
            &if package_name.is_empty() {
                Vec::new()
            } else {
                vec![package_name]
            },
        );

        let imports = extract_imports(root, source);

        Ok(ParsedFile {
            symbols: ex.symbols,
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

fn make_symbol_id(path: &str, name: &str, kind: &str, parent_name: Option<&str>) -> String {
    match parent_name {
        Some(parent) => format!("{path}::{parent}::{name}#{kind}"),
        None => format!("{path}::{name}#{kind}"),
    }
}

fn make_fqn(parts: &[String]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(".")
}

fn meta_to_option(map: Map<String, Value>) -> Option<Value> {
    if map.is_empty() {
        None
    } else {
        Some(Value::Object(map))
    }
}

fn get_node_name(node: Node, source: &str) -> Option<String> {
    if let Some(name) = node.child_by_field_name("name") {
        let text = util::node_text(name, source).trim();
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "identifier" || child.kind() == "type_identifier" {
                    let text = util::node_text(child, source).trim();
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
            }
        }
    }
    None
}

fn extract_package_name(node: Node, source: &str) -> Option<String> {
    if let Some(name) = node.child_by_field_name("name") {
        let text = util::node_text(name, source).trim();
        if !text.is_empty() {
            return Some(text.to_string());
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "package_identifier" || child.kind() == "identifier" {
                    let text = util::node_text(child, source).trim();
                    if !text.is_empty() {
                        return Some(text.to_string());
                    }
                }
            }
        }
    }
    None
}

fn extract_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let first_line = text.lines().next().unwrap_or("").trim();
    let cleaned = match first_line.rfind('{') {
        Some(idx) if idx > 0 => first_line[..idx].trim(),
        _ => first_line,
    };
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

fn raw_first_line(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let line = text.lines().next().unwrap_or("").trim();
    (!line.is_empty()).then(|| line.to_string())
}

fn is_case_definition(node: Node, source: &str) -> bool {
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            let text = util::node_text(child, source);
            if child.kind() == "case" || text == "case" {
                return true;
            }
            if text == "class" || text == "object" {
                return false;
            }
        }
    }
    false
}

fn extract_modifiers(node: Node, source: &str) -> Vec<String> {
    let mut mods = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            let text = util::node_text(child, source);
            let trimmed = text.trim();
            if DEFINITION_KEYWORDS.contains(&trimmed) {
                break;
            }
            if MODIFIER_TYPES.contains(&trimmed) {
                mods.push(trimmed.to_string());
            }
            let kind = child.kind();
            if matches!(kind, "modifiers" | "access_modifier" | "annotation") {
                {
                    let mut cursor = child.walk();
                    for inner in child.children(&mut cursor) {
                        {
                            let inner_text = util::node_text(inner, source);
                            let inner_trimmed = inner_text.trim();
                            if MODIFIER_TYPES.contains(&inner_trimmed) {
                                mods.push(inner_trimmed.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    mods
}

fn type_name(node: Node, source: &str) -> String {
    if node.kind() == "generic_type" {
        if let Some(name) = node.child_by_field_name("name") {
            return util::node_text(name, source).trim().to_string();
        }
        if let Some(first) = node.named_child(0) {
            return util::node_text(first, source).trim().to_string();
        }
    }
    util::node_text(node, source).trim().to_string()
}

fn extract_inheritance(node: Node, source: &str) -> (Vec<String>, Vec<String>) {
    let mut extends = Vec::new();
    let mut mixins = Vec::new();
    {
        let mut cursor = node.walk();
        for clause in node.named_children(&mut cursor) {
            if clause.kind() != "extends_clause" {
                continue;
            }
            // Partition the clause once around the first `with`: parent types
            // before it go to extends, every type after it is a mixin.
            let mut seen_with = false;
            {
                let mut cursor = clause.walk();
                for child in clause.children(&mut cursor) {
                    if !child.is_named() && util::node_text(child, source).trim() == "with" {
                        seen_with = true;
                        continue;
                    }
                    if child.is_named() && TYPE_NAME_KINDS.contains(&child.kind()) {
                        let name = type_name(child, source);
                        if seen_with {
                            mixins.push(name);
                        } else {
                            extends.push(name);
                        }
                    }
                }
            }
        }
    }
    (extends, mixins)
}

fn extract_type_params(node: Node, source: &str) -> Option<Vec<String>> {
    let mut type_params = node.child_by_field_name("type_parameters");
    if type_params.is_none() {
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                {
                    if child.kind() == "type_parameters" {
                        type_params = Some(child);
                        break;
                    }
                }
            }
        }
    }
    let type_params = type_params?;
    let mut params = Vec::new();
    {
        let mut cursor = type_params.walk();
        for child in type_params.named_children(&mut cursor) {
            if let Some(name) = child.child_by_field_name("name") {
                let text = util::node_text(name, source).trim();
                if !text.is_empty() {
                    params.push(text.to_string());
                }
                continue;
            }
            if child.kind() == "identifier" || child.kind() == "type_identifier" {
                params.push(util::node_text(child, source).trim().to_string());
                continue;
            }
            if matches!(
                child.kind(),
                "_variant_type_parameter"
                    | "covariant_type_parameter"
                    | "contravariant_type_parameter"
            ) {
                let name = child.child_by_field_name("name").or_else(|| {
                    (0..child.named_child_count()).find_map(|j| {
                        let inner = child.named_child(j as u32)?;
                        (inner.kind() == "identifier" || inner.kind() == "type_identifier")
                            .then_some(inner)
                    })
                });
                if let Some(name) = name {
                    params.push(util::node_text(name, source).trim().to_string());
                }
            }
        }
    }
    (!params.is_empty()).then_some(params)
}

fn extract_val_var_name(node: Node, source: &str) -> Option<String> {
    if let Some(pattern) = node.child_by_field_name("pattern") {
        if pattern.kind() == "identifier" {
            return Some(util::node_text(pattern, source).trim().to_string());
        }
        return None;
    }
    if let Some(name) = node.child_by_field_name("name") {
        return Some(util::node_text(name, source).trim().to_string());
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "identifier" {
                    return Some(util::node_text(child, source).trim().to_string());
                }
            }
        }
    }
    None
}

fn brace_import_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^([A-Za-z0-9_.]+)\.\{([^}]+)\}$").expect("scala brace import regex")
    })
}

fn wildcard_import_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z0-9_.]+)\._$").expect("scala wildcard import regex"))
}

fn import_prefix(import_text: &str) -> String {
    let text = import_text.trim();
    if let Some(caps) = brace_import_re().captures(text) {
        return caps
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
    }
    if let Some(caps) = wildcard_import_re().captures(text) {
        return caps
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
    }
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() > 1 {
        parts[..parts.len() - 1].join(".")
    } else {
        text.to_string()
    }
}

fn extract_imports(root: Node, source: &str) -> Vec<ImportRef> {
    let mut imports = Vec::new();
    {
        let mut cursor = root.walk();
        for child in root.named_children(&mut cursor) {
            if child.kind() != "import_declaration" {
                continue;
            }
            let text = util::node_text(child, source);
            let import_text = text.trim_start_matches("import").trim().to_string();
            if import_text.is_empty() {
                continue;
            }
            imports.push(ImportRef {
                specifier: import_prefix(&import_text),
                line: child.start_position().row as i64 + 1,
            });
        }
    }
    imports
}

fn find_body<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    if let Some(body) = node.child_by_field_name("body") {
        return Some(body);
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if matches!(child.kind(), "template_body" | "block" | "enum_body") {
                    return Some(child);
                }
            }
        }
    }
    None
}

impl Extractor<'_> {
    #[allow(clippy::too_many_arguments)]
    fn push_symbol(
        &mut self,
        node: Node,
        name: &str,
        kind: &str,
        fqn: String,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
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
        sym.symbol_id = make_symbol_id(self.path, name, kind, parent_name);
        sym.metadata = metadata;
        let idx = self.symbols.len();
        self.symbols.push(sym);
        idx
    }

    fn walk_top_level(&mut self, node: Node, fqn_parts: &[String]) {
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "package_clause" => self.walk_package_body(child, fqn_parts),
                    "class_definition" => self.extract_class(child, fqn_parts),
                    "object_definition" => self.extract_object(child, fqn_parts),
                    "trait_definition" => self.extract_trait(child, fqn_parts),
                    "enum_definition" => self.extract_enum(child, fqn_parts),
                    "function_definition" => self.extract_top_level_function(child, fqn_parts),
                    "val_definition" | "val_declaration" => {
                        self.extract_top_level_val(child, fqn_parts)
                    }
                    "var_definition" | "var_declaration" => {
                        self.extract_top_level_var(child, fqn_parts)
                    }
                    "type_definition" => self.extract_top_level_type(child, fqn_parts),
                    "given_definition" => self.extract_given(child, fqn_parts),
                    _ => {}
                }
            }
        }
    }

    fn walk_package_body(&mut self, node: Node, fqn_parts: &[String]) {
        if let Some(body) = node.child_by_field_name("body") {
            self.walk_top_level(body, fqn_parts);
        }
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                {
                    if matches!(child.kind(), "template_body" | "block") {
                        self.walk_top_level(child, fqn_parts);
                    }
                }
            }
        }
    }

    fn spec_parts(fqn_parts: &[String], name: &str) -> Vec<String> {
        let mut parts = fqn_parts.to_vec();
        parts.push(name.to_string());
        parts
    }

    fn extract_class(&mut self, node: Node, fqn_parts: &[String]) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let parts = Self::spec_parts(fqn_parts, &name);
        let mut meta = Map::new();
        let mods = extract_modifiers(node, self.source);
        if is_case_definition(node, self.source) {
            meta.insert("caseClass".into(), json!(true));
        }
        if mods.iter().any(|m| m == "sealed") {
            meta.insert("sealed".into(), json!(true));
        }
        if mods.iter().any(|m| m == "abstract") {
            meta.insert("abstract".into(), json!(true));
        }
        if mods.iter().any(|m| m == "final") {
            meta.insert("final".into(), json!(true));
        }
        if mods.iter().any(|m| m == "implicit") {
            meta.insert("implicit".into(), json!(true));
        }
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        let (extends, mixins) = extract_inheritance(node, self.source);
        if !extends.is_empty() {
            meta.insert("extends".into(), json!(extends));
        }
        if !mixins.is_empty() {
            meta.insert("mixins".into(), json!(mixins));
        }
        if let Some(type_params) = extract_type_params(node, self.source) {
            meta.insert("typeParams".into(), json!(type_params));
        }
        let signature = extract_signature(node, self.source);
        let idx = self.push_symbol(
            node,
            &name,
            "class",
            make_fqn(&parts),
            None,
            None,
            signature,
            meta_to_option(meta),
        );
        if let Some(body) = find_body(node) {
            self.extract_methods(body, &name, idx, &parts);
            self.extract_val_var_members(body, &name, idx, &parts);
            self.extract_type_aliases(body, &name, idx, &parts);
            self.walk_nested_definitions(body, &parts);
        }
    }

    fn extract_object(&mut self, node: Node, fqn_parts: &[String]) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let parts = Self::spec_parts(fqn_parts, &name);
        let mut meta = Map::new();
        meta.insert("object".into(), json!(true));
        if is_case_definition(node, self.source) {
            meta.insert("caseObject".into(), json!(true));
        }
        let mods = extract_modifiers(node, self.source);
        if mods.iter().any(|m| m == "implicit") {
            meta.insert("implicit".into(), json!(true));
        }
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        let (extends, mixins) = extract_inheritance(node, self.source);
        if !extends.is_empty() {
            meta.insert("extends".into(), json!(extends));
        }
        if !mixins.is_empty() {
            meta.insert("mixins".into(), json!(mixins));
        }
        let signature = extract_signature(node, self.source);
        let idx = self.push_symbol(
            node,
            &name,
            "class",
            make_fqn(&parts),
            None,
            None,
            signature,
            Some(Value::Object(meta)),
        );
        if let Some(body) = find_body(node) {
            self.extract_methods(body, &name, idx, &parts);
            self.extract_val_var_members(body, &name, idx, &parts);
            self.extract_type_aliases(body, &name, idx, &parts);
            self.walk_nested_definitions(body, &parts);
        }
    }

    fn extract_trait(&mut self, node: Node, fqn_parts: &[String]) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let parts = Self::spec_parts(fqn_parts, &name);
        let mut meta = Map::new();
        let mods = extract_modifiers(node, self.source);
        if mods.iter().any(|m| m == "sealed") {
            meta.insert("sealed".into(), json!(true));
        }
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        let (extends, mixins) = extract_inheritance(node, self.source);
        if !extends.is_empty() {
            meta.insert("extends".into(), json!(extends));
        }
        if !mixins.is_empty() {
            meta.insert("mixins".into(), json!(mixins));
        }
        if let Some(type_params) = extract_type_params(node, self.source) {
            meta.insert("typeParams".into(), json!(type_params));
        }
        let signature = extract_signature(node, self.source);
        let idx = self.push_symbol(
            node,
            &name,
            "trait",
            make_fqn(&parts),
            None,
            None,
            signature,
            meta_to_option(meta),
        );
        if let Some(body) = find_body(node) {
            self.extract_methods(body, &name, idx, &parts);
            self.extract_val_var_members(body, &name, idx, &parts);
            self.extract_type_aliases(body, &name, idx, &parts);
            self.walk_nested_definitions(body, &parts);
        }
    }

    fn extract_enum(&mut self, node: Node, fqn_parts: &[String]) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let parts = Self::spec_parts(fqn_parts, &name);
        let mut meta = Map::new();
        let mods = extract_modifiers(node, self.source);
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        let (extends, mixins) = extract_inheritance(node, self.source);
        if !extends.is_empty() {
            meta.insert("extends".into(), json!(extends));
        }
        if !mixins.is_empty() {
            meta.insert("mixins".into(), json!(mixins));
        }
        if let Some(type_params) = extract_type_params(node, self.source) {
            meta.insert("typeParams".into(), json!(type_params));
        }
        let signature = extract_signature(node, self.source);
        let idx = self.push_symbol(
            node,
            &name,
            "enum",
            make_fqn(&parts),
            None,
            None,
            signature,
            meta_to_option(meta),
        );
        if let Some(body) = find_body(node) {
            self.extract_enum_cases(body, &name, idx, &parts);
            self.extract_methods(body, &name, idx, &parts);
            self.extract_val_var_members(body, &name, idx, &parts);
        }
    }

    fn extract_top_level_function(&mut self, node: Node, fqn_parts: &[String]) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let mut meta = Map::new();
        let mods = extract_modifiers(node, self.source);
        if mods.iter().any(|m| m == "implicit") {
            meta.insert("implicit".into(), json!(true));
        }
        if mods.iter().any(|m| m == "inline") {
            meta.insert("inline".into(), json!(true));
        }
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        if let Some(type_params) = extract_type_params(node, self.source) {
            meta.insert("typeParams".into(), json!(type_params));
        }
        let parts = Self::spec_parts(fqn_parts, &name);
        let signature = extract_signature(node, self.source);
        self.push_symbol(
            node,
            &name,
            "function",
            make_fqn(&parts),
            None,
            None,
            signature,
            meta_to_option(meta),
        );
    }

    fn extract_top_level_val(&mut self, node: Node, fqn_parts: &[String]) {
        let Some(name) = extract_val_var_name(node, self.source) else {
            return;
        };
        let mut meta = Map::new();
        let mods = extract_modifiers(node, self.source);
        if mods.iter().any(|m| m == "lazy") {
            meta.insert("lazy".into(), json!(true));
        }
        if mods.iter().any(|m| m == "implicit") {
            meta.insert("implicit".into(), json!(true));
        }
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        let parts = Self::spec_parts(fqn_parts, &name);
        let signature = raw_first_line(node, self.source);
        self.push_symbol(
            node,
            &name,
            "constant",
            make_fqn(&parts),
            None,
            None,
            signature,
            meta_to_option(meta),
        );
    }

    fn extract_top_level_var(&mut self, node: Node, fqn_parts: &[String]) {
        let Some(name) = extract_val_var_name(node, self.source) else {
            return;
        };
        let mut meta = Map::new();
        let mods = extract_modifiers(node, self.source);
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        let parts = Self::spec_parts(fqn_parts, &name);
        let signature = raw_first_line(node, self.source);
        self.push_symbol(
            node,
            &name,
            "variable",
            make_fqn(&parts),
            None,
            None,
            signature,
            meta_to_option(meta),
        );
    }

    fn extract_top_level_type(&mut self, node: Node, fqn_parts: &[String]) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let mut meta = Map::new();
        let mods = extract_modifiers(node, self.source);
        if mods.iter().any(|m| m == "opaque") {
            meta.insert("opaque".into(), json!(true));
        }
        if !mods.is_empty() {
            meta.insert("modifiers".into(), json!(mods));
        }
        let parts = Self::spec_parts(fqn_parts, &name);
        let signature = raw_first_line(node, self.source);
        self.push_symbol(
            node,
            &name,
            "type",
            make_fqn(&parts),
            None,
            None,
            signature,
            meta_to_option(meta),
        );
    }

    fn extract_given(&mut self, node: Node, fqn_parts: &[String]) {
        let name = get_node_name(node, self.source).unwrap_or_else(|| {
            let text = util::node_text(node, self.source);
            let first = text.lines().next().unwrap_or("").trim();
            let stripped = first.strip_prefix("given").unwrap_or(first).trim_start();
            let token = stripped
                .split(|c: char| c.is_whitespace() || c == ':' || c == '(')
                .next()
                .unwrap_or("")
                .to_string();
            if token.is_empty() {
                "<anonymous>".to_string()
            } else {
                token
            }
        });
        let meta = json!({ "given": true });
        let parts = Self::spec_parts(fqn_parts, &name);
        let signature = raw_first_line(node, self.source);
        self.push_symbol(
            node,
            &name,
            "constant",
            make_fqn(&parts),
            None,
            None,
            signature,
            Some(meta),
        );
    }

    fn extract_methods(
        &mut self,
        body: Node,
        container_name: &str,
        container_idx: usize,
        fqn_parts: &[String],
    ) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if !matches!(child.kind(), "function_definition" | "function_declaration") {
                    continue;
                }
                let Some(name) = get_node_name(child, self.source) else {
                    continue;
                };
                let mut meta = Map::new();
                if child.kind() == "function_declaration" {
                    meta.insert("abstract".into(), json!(true));
                }
                let mods = extract_modifiers(child, self.source);
                if mods.iter().any(|m| m == "override") {
                    meta.insert("override".into(), json!(true));
                }
                if mods.iter().any(|m| m == "implicit") {
                    meta.insert("implicit".into(), json!(true));
                }
                if mods.iter().any(|m| m == "private") {
                    meta.insert("private".into(), json!(true));
                }
                if mods.iter().any(|m| m == "protected") {
                    meta.insert("protected".into(), json!(true));
                }
                if !mods.is_empty() {
                    meta.insert("modifiers".into(), json!(mods));
                }
                if let Some(type_params) = extract_type_params(child, self.source) {
                    meta.insert("typeParams".into(), json!(type_params));
                }
                let parts = Self::spec_parts(fqn_parts, &name);
                let signature = extract_signature(child, self.source);
                self.push_symbol(
                    child,
                    &name,
                    "method",
                    make_fqn(&parts),
                    Some(container_name),
                    Some(container_idx),
                    signature,
                    meta_to_option(meta),
                );
            }
        }
    }

    fn extract_val_var_members(
        &mut self,
        body: Node,
        container_name: &str,
        container_idx: usize,
        fqn_parts: &[String],
    ) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match child.kind() {
                    "val_definition" | "val_declaration" => {
                        let Some(name) = extract_val_var_name(child, self.source) else {
                            continue;
                        };
                        let mut meta = Map::new();
                        let mods = extract_modifiers(child, self.source);
                        if mods.iter().any(|m| m == "lazy") {
                            meta.insert("lazy".into(), json!(true));
                        }
                        if mods.iter().any(|m| m == "override") {
                            meta.insert("override".into(), json!(true));
                        }
                        if mods.iter().any(|m| m == "implicit") {
                            meta.insert("implicit".into(), json!(true));
                        }
                        if !mods.is_empty() {
                            meta.insert("modifiers".into(), json!(mods));
                        }
                        let parts = Self::spec_parts(fqn_parts, &name);
                        let signature = raw_first_line(child, self.source);
                        self.push_symbol(
                            child,
                            &name,
                            "constant",
                            make_fqn(&parts),
                            Some(container_name),
                            Some(container_idx),
                            signature,
                            meta_to_option(meta),
                        );
                    }
                    "var_definition" | "var_declaration" => {
                        let Some(name) = extract_val_var_name(child, self.source) else {
                            continue;
                        };
                        let mut meta = Map::new();
                        let mods = extract_modifiers(child, self.source);
                        if mods.iter().any(|m| m == "override") {
                            meta.insert("override".into(), json!(true));
                        }
                        if !mods.is_empty() {
                            meta.insert("modifiers".into(), json!(mods));
                        }
                        let parts = Self::spec_parts(fqn_parts, &name);
                        let signature = raw_first_line(child, self.source);
                        self.push_symbol(
                            child,
                            &name,
                            "variable",
                            make_fqn(&parts),
                            Some(container_name),
                            Some(container_idx),
                            signature,
                            meta_to_option(meta),
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn extract_type_aliases(
        &mut self,
        body: Node,
        container_name: &str,
        container_idx: usize,
        fqn_parts: &[String],
    ) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                if child.kind() != "type_definition" {
                    continue;
                }
                let Some(name) = get_node_name(child, self.source) else {
                    continue;
                };
                let mut meta = Map::new();
                let mods = extract_modifiers(child, self.source);
                if mods.iter().any(|m| m == "opaque") {
                    meta.insert("opaque".into(), json!(true));
                }
                if !mods.is_empty() {
                    meta.insert("modifiers".into(), json!(mods));
                }
                let parts = Self::spec_parts(fqn_parts, &name);
                let signature = raw_first_line(child, self.source);
                self.push_symbol(
                    child,
                    &name,
                    "type",
                    make_fqn(&parts),
                    Some(container_name),
                    Some(container_idx),
                    signature,
                    meta_to_option(meta),
                );
            }
        }
    }

    fn extract_enum_cases(
        &mut self,
        body: Node,
        enum_name: &str,
        enum_idx: usize,
        fqn_parts: &[String],
    ) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                let is_case_container = matches!(
                    child.kind(),
                    "enum_case_definitions" | "simple_enum_case" | "enum_case" | "full_enum_case"
                );
                if !is_case_container {
                    continue;
                }
                {
                    let mut cursor = child.walk();
                    for inner in child.named_children(&mut cursor) {
                        let name = match inner.kind() {
                            "identifier" => {
                                Some(util::node_text(inner, self.source).trim().to_string())
                            }
                            "simple_enum_case" | "full_enum_case" | "enum_case" => {
                                get_node_name(inner, self.source).or_else(|| {
                                    Some(util::node_text(inner, self.source).trim().to_string())
                                })
                            }
                            _ => None,
                        };
                        let Some(name) = name.filter(|n| !n.is_empty()) else {
                            continue;
                        };
                        let parts = Self::spec_parts(fqn_parts, &name);
                        let mut sym = ExtractedSymbol::new(
                            self.path,
                            &name,
                            "enum_case",
                            Some(make_fqn(&parts)),
                            Some(enum_idx),
                            None,
                            inner.start_byte(),
                            inner.end_byte(),
                            inner.start_position().row as i64 + 1,
                            inner.end_position().row as i64 + 1,
                        );
                        sym.symbol_id =
                            make_symbol_id(self.path, &name, "enum_case", Some(enum_name));
                        self.symbols.push(sym);
                    }
                }
                if matches!(
                    child.kind(),
                    "simple_enum_case" | "full_enum_case" | "enum_case"
                ) {
                    if let Some(name) = get_node_name(child, self.source) {
                        let already = self.symbols.iter().any(|s| {
                            s.name == name
                                && s.parent_index == Some(enum_idx)
                                && s.kind == "enum_case"
                        });
                        if !already {
                            let parts = Self::spec_parts(fqn_parts, &name);
                            let signature = raw_first_line(child, self.source);
                            let mut sym = ExtractedSymbol::new(
                                self.path,
                                &name,
                                "enum_case",
                                Some(make_fqn(&parts)),
                                Some(enum_idx),
                                signature,
                                child.start_byte(),
                                child.end_byte(),
                                child.start_position().row as i64 + 1,
                                child.end_position().row as i64 + 1,
                            );
                            sym.symbol_id =
                                make_symbol_id(self.path, &name, "enum_case", Some(enum_name));
                            self.symbols.push(sym);
                        }
                    }
                }
            }
        }
    }

    fn walk_nested_definitions(&mut self, body: Node, fqn_parts: &[String]) {
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match child.kind() {
                    "class_definition" => self.extract_class(child, fqn_parts),
                    "object_definition" => self.extract_object(child, fqn_parts),
                    "trait_definition" => self.extract_trait(child, fqn_parts),
                    "enum_definition" => self.extract_enum(child, fqn_parts),
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        ScalaPlugin.parse("src/main/scala/App.scala", src).unwrap()
    }

    #[test]
    fn extracts_package_containers_members_and_imports() {
        let parsed = parse(
            "package models\n\
             import scala.collection.mutable.Map\n\
             import java.util.{List, ArrayList}\n\
             class User(val name: String) extends Base with Trait\n\
             object App {\n\
             \x20 def main(args: Array[String]): Unit = {}\n\
             \x20 val MaxRetries = 3\n\
             \x20 var counter = 0\n\
             }\n\
             trait Service {\n\
             \x20 def start(): Unit\n\
             }\n\
             case class Config(name: String)\n\
             enum Color { case Red, Green }\n\
             given intOrd: Ord[Int] = ???\n\
             val TopLevel: Int = 1\n\
             type Alias = String\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        assert!(by_id("src/main/scala/App.scala::models#namespace").is_some());

        let user = by_id("src/main/scala/App.scala::User#class").expect("class User");
        assert_eq!(user.fqn.as_deref(), Some("models.User"));
        assert_eq!(user.metadata.as_ref().unwrap()["extends"], json!(["Base"]));
        assert_eq!(user.metadata.as_ref().unwrap()["mixins"], json!(["Trait"]));

        let app = by_id("src/main/scala/App.scala::App#class").expect("object App");
        assert_eq!(app.metadata.as_ref().unwrap()["object"], true);

        let main = by_id("src/main/scala/App.scala::App::main#method").expect("main");
        assert_eq!(main.fqn.as_deref(), Some("models.App.main"));
        let app_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/main/scala/App.scala::App#class");
        assert_eq!(main.parent_index, app_idx);

        assert!(by_id("src/main/scala/App.scala::App::MaxRetries#constant").is_some());
        assert!(by_id("src/main/scala/App.scala::App::counter#variable").is_some());

        let service = by_id("src/main/scala/App.scala::Service#trait").expect("trait");
        assert_eq!(service.kind, "trait");
        let start = by_id("src/main/scala/App.scala::Service::start#method").expect("start");
        assert_eq!(start.metadata.as_ref().unwrap()["abstract"], true);

        let config = by_id("src/main/scala/App.scala::Config#class").expect("case class");
        assert_eq!(config.metadata.as_ref().unwrap()["caseClass"], true);

        let color = by_id("src/main/scala/App.scala::Color#enum").expect("enum");
        assert_eq!(color.kind, "enum");
        let red = by_id("src/main/scala/App.scala::Color::Red#enum_case").expect("Red");
        assert_eq!(red.parent_index, color_index(&parsed, "Color"));
        assert!(by_id("src/main/scala/App.scala::Color::Green#enum_case").is_some());

        let given = by_id("src/main/scala/App.scala::intOrd#constant").expect("given");
        assert_eq!(given.metadata, Some(json!({ "given": true })));

        assert!(by_id("src/main/scala/App.scala::TopLevel#constant").is_some());
        assert!(by_id("src/main/scala/App.scala::Alias#type").is_some());

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["scala.collection.mutable", "java.util"]);
    }

    fn color_index(parsed: &ParsedFile, name: &str) -> Option<usize> {
        parsed.symbols.iter().position(|s| s.name == name)
    }

    #[test]
    fn partitions_extends_from_multiple_with_mixins() {
        let parsed = parse("class Multi extends Base with First with Second\n");
        let multi = parsed.symbols.iter().find(|s| s.name == "Multi").unwrap();
        let meta = multi.metadata.as_ref().unwrap();
        assert_eq!(meta["extends"], json!(["Base"]));
        assert_eq!(meta["mixins"], json!(["First", "Second"]));
    }

    #[test]
    fn extracts_top_level_function_and_nested_definitions() {
        let parsed = parse(
            "def topLevel(x: Int): Int = x * 2\nobject Outer {\n  class Inner {\n    def ping(): Unit = {}\n  }\n}\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        assert!(by_id("src/main/scala/App.scala::topLevel#function").is_some());
        let inner = by_id("src/main/scala/App.scala::Inner#class").expect("nested class");
        assert_eq!(inner.fqn.as_deref(), Some("Outer.Inner"));
        let ping = by_id("src/main/scala/App.scala::Inner::ping#method").expect("nested method");
        assert!(ping.parent_index.is_some());
    }
}
