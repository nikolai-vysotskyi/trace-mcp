// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Swift language plugin (tree-sitter-swift).
//!
//! Mirrors `src/indexer/plugins/language/swift/index.ts`:
//! - `class_declaration` differentiated by keyword child into class / enum /
//!   struct / extension (`swiftKind` metadata)
//! - protocols → interface, functions → method when nested, properties
//!   (let/var), enum cases, typealiases, associatedtypes, init/deinit/subscript
//! - `import` directives → imports

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

use crate::util;
use crate::LanguagePlugin;

/// Tree-sitter plugin for Swift (`.swift`).
pub struct SwiftPlugin;

impl LanguagePlugin for SwiftPlugin {
    fn name(&self) -> &'static str {
        "swift"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Swift]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_swift::LANGUAGE.into();
        let tree = util::parse_tree(language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;

        let mut ex = Extractor {
            path,
            source,
            symbols: Vec::new(),
            imports: Vec::new(),
        };
        let root = tree.root_node();
        {
            let mut cursor = root.walk();
            for child in root.named_children(&mut cursor) {
                {
                    ex.extract_node(child, None, None);
                }
            }
        }

        Ok(ParsedFile {
            symbols: ex.symbols,
            calls: Vec::new(),
            imports: ex.imports,
        })
    }
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

fn make_symbol_id(path: &str, name: &str, kind: &str, parent: Option<&str>) -> String {
    match parent {
        Some(parent) => format!("{path}::{parent}::{name}#{kind}"),
        None => format!("{path}::{name}#{kind}"),
    }
}

fn make_fqn(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(".")
}

fn first_line_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let line = text.lines().next().unwrap_or("").trim();
    (!line.is_empty()).then(|| line.to_string())
}

fn meta_to_option(map: Map<String, Value>) -> Option<Value> {
    if map.is_empty() {
        None
    } else {
        Some(Value::Object(map))
    }
}

fn declaration_name(node: Node, source: &str) -> Option<String> {
    let kind = node.kind();
    if kind == "function_declaration" || kind == "protocol_function_declaration" {
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                {
                    if child.kind() == "simple_identifier" {
                        return Some(util::node_text(child, source).trim().to_string());
                    }
                }
            }
        }
        return None;
    }
    for target in ["type_identifier", "user_type", "simple_identifier"] {
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                {
                    if child.kind() == target {
                        let text = util::node_text(child, source).trim();
                        if !text.is_empty() {
                            return Some(text.to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

fn detect_class_keyword(node: Node) -> &'static str {
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.is_named() {
                continue;
            }
            match child.kind() {
                "struct" => return "struct",
                "enum" => return "enum",
                "extension" => return "extension",
                "class" => return "class",
                _ => {}
            }
        }
    }
    "class"
}

fn extract_modifier_texts(node: Node, source: &str) -> Vec<String> {
    let mut mods = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "modifiers" {
                    {
                        let mut cursor = child.walk();
                        for sub in child.named_children(&mut cursor) {
                            {
                                mods.push(util::node_text(sub, source).trim().to_string());
                            }
                        }
                    }
                }
            }
        }
    }
    mods
}

fn extract_visibility(mods: &[String]) -> Option<String> {
    for m in mods {
        if ["open", "public", "internal", "fileprivate", "private"].contains(&m.as_str()) {
            return Some(m.clone());
        }
    }
    None
}

fn extract_inheritance(node: Node, source: &str) -> Vec<String> {
    let mut out = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "inheritance_specifier" {
                    out.push(util::node_text(child, source).trim().to_string());
                }
            }
        }
    }
    out
}

fn find_body<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                let kind = child.kind();
                if kind == "class_body"
                    || kind == "enum_class_body"
                    || kind == "protocol_body"
                    || kind.ends_with("_body")
                {
                    return Some(child);
                }
            }
        }
    }
    None
}

fn property_name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:let|var)\s+([A-Za-z0-9_]+)").expect("swift property regex"))
}

fn extract_property_name(node: Node, source: &str) -> Option<String> {
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "pattern" {
                    {
                        let mut cursor = child.walk();
                        for id in child.named_children(&mut cursor) {
                            {
                                if id.kind() == "simple_identifier" {
                                    return Some(util::node_text(id, source).trim().to_string());
                                }
                            }
                        }
                    }
                    return Some(util::node_text(child, source).trim().to_string());
                }
            }
        }
    }
    let text = util::node_text(node, source);
    property_name_re()
        .captures(text)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

fn import_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^import\s+(?:(?:typealias|struct|class|enum|protocol|let|var|func)\s+)?([A-Za-z0-9_.]+)")
            .expect("swift import regex")
    })
}

impl Extractor<'_> {
    #[allow(clippy::too_many_arguments)]
    fn add_symbol(
        &mut self,
        node: Node,
        id_name: &str,
        name: &str,
        kind: &str,
        fqn: String,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
        metadata: Option<Value>,
    ) -> usize {
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            kind,
            Some(fqn),
            parent_index,
            first_line_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = make_symbol_id(self.path, id_name, kind, parent_name);
        sym.metadata = metadata;
        let idx = self.symbols.len();
        self.symbols.push(sym);
        idx
    }

    fn extract_node(&mut self, node: Node, parent_name: Option<&str>, parent_index: Option<usize>) {
        match node.kind() {
            "import_declaration" => self.extract_import(node),
            "class_declaration" => self.extract_class(node, parent_name, parent_index),
            "protocol_declaration" => self.extract_protocol(node, parent_name, parent_index),
            "function_declaration" | "protocol_function_declaration" => {
                self.extract_function(node, parent_name, parent_index)
            }
            "init_declaration" => self.extract_init(node, parent_name, parent_index),
            "deinit_declaration" => self.extract_deinit(node, parent_name, parent_index),
            "subscript_declaration" => self.extract_subscript(node, parent_name, parent_index),
            "typealias_declaration" => self.extract_typealias(node, parent_name, parent_index),
            "associatedtype_declaration" => {
                self.extract_associated_type(node, parent_name, parent_index)
            }
            "property_declaration" => self.extract_property(node, parent_name, parent_index),
            "enum_entry" => self.extract_enum_case(node, parent_name, parent_index),
            _ => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    {
                        self.extract_node(child, parent_name, parent_index);
                    }
                }
            }
        }
    }

    fn extract_import(&mut self, node: Node) {
        let text = util::node_text(node, self.source).trim();
        if let Some(caps) = import_re().captures(text) {
            if let Some(m) = caps.get(1) {
                self.imports.push(ImportRef {
                    specifier: m.as_str().to_string(),
                    line: node.start_position().row as i64 + 1,
                });
            }
        }
    }

    fn extract_class(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let keyword = detect_class_keyword(node);
        let Some(name) = declaration_name(node, self.source) else {
            return;
        };
        let mods = extract_modifier_texts(node, self.source);
        let mut meta = Map::new();
        let kind = match keyword {
            "enum" => "enum",
            "struct" => {
                meta.insert("swiftKind".into(), json!("struct"));
                "class"
            }
            "extension" => {
                meta.insert("swiftKind".into(), json!("extension"));
                "class"
            }
            _ => "class",
        };
        if let Some(vis) = extract_visibility(&mods) {
            meta.insert("visibility".into(), json!(vis));
        }
        let mod_keywords: Vec<&str> = mods
            .iter()
            .filter(|m| ["final", "open", "indirect"].contains(&m.as_str()))
            .map(|m| m.as_str())
            .collect();
        if !mod_keywords.is_empty() {
            meta.insert("modifiers".into(), json!(mod_keywords));
        }
        let heritage = extract_inheritance(node, self.source);
        if !heritage.is_empty() {
            meta.insert("extends".into(), json!(heritage[0]));
            if heritage.len() > 1 {
                meta.insert("implements".into(), json!(heritage[1..]));
            }
        }
        let fqn = make_fqn(&[parent_name.unwrap_or(""), &name]);
        let idx = self.add_symbol(
            node,
            &name,
            &name,
            kind,
            fqn,
            parent_name,
            parent_index,
            meta_to_option(meta),
        );
        if let Some(body) = find_body(node) {
            {
                let mut cursor = body.walk();
                for child in body.named_children(&mut cursor) {
                    {
                        self.extract_node(child, Some(&name), Some(idx));
                    }
                }
            }
        }
    }

    fn extract_protocol(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let Some(name) = declaration_name(node, self.source) else {
            return;
        };
        let mods = extract_modifier_texts(node, self.source);
        let mut meta = Map::new();
        meta.insert("swiftKind".into(), json!("protocol"));
        if let Some(vis) = extract_visibility(&mods) {
            meta.insert("visibility".into(), json!(vis));
        }
        let heritage = extract_inheritance(node, self.source);
        if !heritage.is_empty() {
            meta.insert("extends".into(), json!(heritage));
        }
        let fqn = make_fqn(&[parent_name.unwrap_or(""), &name]);
        let idx = self.add_symbol(
            node,
            &name,
            &name,
            "interface",
            fqn,
            parent_name,
            parent_index,
            meta_to_option(meta),
        );
        if let Some(body) = find_body(node) {
            {
                let mut cursor = body.walk();
                for child in body.named_children(&mut cursor) {
                    {
                        self.extract_node(child, Some(&name), Some(idx));
                    }
                }
            }
        }
    }

    fn extract_function(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let Some(name) = declaration_name(node, self.source) else {
            return;
        };
        let kind = if parent_name.is_some() {
            "method"
        } else {
            "function"
        };
        let mods = extract_modifier_texts(node, self.source);
        let mut meta = Map::new();
        if let Some(vis) = extract_visibility(&mods) {
            meta.insert("visibility".into(), json!(vis));
        }
        if mods.iter().any(|m| m == "static" || m == "class") {
            meta.insert("static".into(), json!(true));
        }
        if mods.iter().any(|m| m == "override") {
            meta.insert("override".into(), json!(true));
        }
        if mods.iter().any(|m| m == "mutating") {
            meta.insert("mutating".into(), json!(true));
        }
        let fqn = make_fqn(&[parent_name.unwrap_or(""), &name]);
        self.add_symbol(
            node,
            &name,
            &name,
            kind,
            fqn,
            parent_name,
            parent_index,
            meta_to_option(meta),
        );
    }

    fn extract_init(&mut self, node: Node, parent_name: Option<&str>, parent_index: Option<usize>) {
        let mut meta = Map::new();
        meta.insert("swiftKind".into(), json!("initializer"));
        let mods = extract_modifier_texts(node, self.source);
        if let Some(vis) = extract_visibility(&mods) {
            meta.insert("visibility".into(), json!(vis));
        }
        if mods.iter().any(|m| m == "convenience") {
            meta.insert("convenience".into(), json!(true));
        }
        if mods.iter().any(|m| m == "required") {
            meta.insert("required".into(), json!(true));
        }
        let line = node.start_position().row as i64 + 1;
        let unique_name = match parent_name {
            Some(_) => format!("init_L{line}"),
            None => "init".to_string(),
        };
        let fqn = make_fqn(&[parent_name.unwrap_or(""), "init"]);
        self.add_symbol(
            node,
            &unique_name,
            "init",
            "method",
            fqn,
            parent_name,
            parent_index,
            Some(Value::Object(meta)),
        );
    }

    fn extract_deinit(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let fqn = make_fqn(&[parent_name.unwrap_or(""), "deinit"]);
        self.add_symbol(
            node,
            "deinit",
            "deinit",
            "method",
            fqn,
            parent_name,
            parent_index,
            Some(json!({ "swiftKind": "deinitializer" })),
        );
    }

    fn extract_subscript(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let line = node.start_position().row as i64 + 1;
        let mods = extract_modifier_texts(node, self.source);
        let mut meta = Map::new();
        meta.insert("swiftKind".into(), json!("subscript"));
        if let Some(vis) = extract_visibility(&mods) {
            meta.insert("visibility".into(), json!(vis));
        }
        if mods.iter().any(|m| m == "static" || m == "class") {
            meta.insert("static".into(), json!(true));
        }
        let id_name = format!("subscript_L{line}");
        let fqn = make_fqn(&[parent_name.unwrap_or(""), "subscript"]);
        self.add_symbol(
            node,
            &id_name,
            "subscript",
            "method",
            fqn,
            parent_name,
            parent_index,
            Some(Value::Object(meta)),
        );
    }

    fn extract_typealias(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let Some(name) = declaration_name(node, self.source) else {
            return;
        };
        let mods = extract_modifier_texts(node, self.source);
        let mut meta = Map::new();
        if let Some(vis) = extract_visibility(&mods) {
            meta.insert("visibility".into(), json!(vis));
        }
        let fqn = make_fqn(&[parent_name.unwrap_or(""), &name]);
        self.add_symbol(
            node,
            &name,
            &name,
            "type",
            fqn,
            parent_name,
            parent_index,
            meta_to_option(meta),
        );
    }

    fn extract_associated_type(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let Some(name) = declaration_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(&[parent_name.unwrap_or(""), &name]);
        self.add_symbol(
            node,
            &name,
            &name,
            "type",
            fqn,
            parent_name,
            parent_index,
            Some(json!({ "swiftKind": "associatedtype" })),
        );
    }

    fn extract_property(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let Some(name) = extract_property_name(node, self.source) else {
            return;
        };
        let text = util::node_text(node, self.source);
        let first_line = text.lines().next().unwrap_or("");
        let is_let = Regex::new(r"\blet\b")
            .map(|re| re.is_match(first_line))
            .unwrap_or(false);
        let kind = if parent_name.is_some() {
            "property"
        } else if is_let {
            "constant"
        } else {
            "variable"
        };
        let mods = extract_modifier_texts(node, self.source);
        let mut meta = Map::new();
        if let Some(vis) = extract_visibility(&mods) {
            meta.insert("visibility".into(), json!(vis));
        }
        if mods.iter().any(|m| m == "static" || m == "class") {
            meta.insert("static".into(), json!(true));
        }
        if mods.iter().any(|m| m == "lazy") {
            meta.insert("lazy".into(), json!(true));
        }
        if mods.iter().any(|m| m == "weak") {
            meta.insert("weak".into(), json!(true));
        }
        if mods.iter().any(|m| m == "unowned") {
            meta.insert("unowned".into(), json!(true));
        }
        if mods.iter().any(|m| m == "override") {
            meta.insert("override".into(), json!(true));
        }
        let fqn = make_fqn(&[parent_name.unwrap_or(""), &name]);
        self.add_symbol(
            node,
            &name,
            &name,
            kind,
            fqn,
            parent_name,
            parent_index,
            meta_to_option(meta),
        );
    }

    fn extract_enum_case(
        &mut self,
        node: Node,
        parent_name: Option<&str>,
        parent_index: Option<usize>,
    ) {
        let mut case_names = Vec::new();
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                {
                    if child.kind() == "simple_identifier" {
                        case_names.push(util::node_text(child, self.source).to_string());
                    }
                }
            }
        }
        if case_names.is_empty() {
            static CASE_RE: OnceLock<Regex> = OnceLock::new();
            let re = CASE_RE.get_or_init(|| Regex::new(r"case\s+([A-Za-z0-9_]+)").expect("case"));
            if let Some(caps) = re.captures(util::node_text(node, self.source)) {
                if let Some(m) = caps.get(1) {
                    case_names.push(m.as_str().to_string());
                }
            }
        }
        for name in case_names {
            let fqn = make_fqn(&[parent_name.unwrap_or(""), &name]);
            let mut sym = ExtractedSymbol::new(
                self.path,
                &name,
                "enum_case",
                Some(fqn),
                parent_index,
                Some(format!("case {name}")),
                node.start_byte(),
                node.end_byte(),
                node.start_position().row as i64 + 1,
                node.end_position().row as i64 + 1,
            );
            sym.symbol_id = make_symbol_id(self.path, &name, "enum_case", parent_name);
            sym.metadata = None;
            self.symbols.push(sym);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        SwiftPlugin.parse("Sources/App.swift", src).unwrap()
    }

    #[test]
    fn extracts_swift_decls_and_members() {
        let parsed = parse(
            "import Foundation\n\
             import UIKit\n\
             protocol Drawable {\n\
             \x20 func draw()\n\
             }\n\
             enum Direction {\n\
             \x20 case north, south\n\
             }\n\
             public final class Vehicle: Base, Proto {\n\
             \x20 private var speed: Int = 0\n\
             \x20 static func make() -> Vehicle {\n\
             \x20   Vehicle()\n\
             \x20 }\n\
             \x20 override func drive() {}\n\
             }\n\
             struct Point {\n\
             \x20 var x: Double\n\
             }\n\
             let maxRetries = 5\n\
             var currentCount = 0\n\
             typealias Completion = (Bool) -> Void\n\
             extension String {\n\
             \x20 func trimmed() {}\n\
             }\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let proto = by_id("Sources/App.swift::Drawable#interface").expect("protocol");
        assert_eq!(proto.metadata.as_ref().unwrap()["swiftKind"], "protocol");
        assert!(by_id("Sources/App.swift::Drawable::draw#method").is_some());

        let direction = by_id("Sources/App.swift::Direction#enum").expect("enum");
        assert_eq!(direction.kind, "enum");
        assert!(by_id("Sources/App.swift::Direction::north#enum_case").is_some());
        assert!(by_id("Sources/App.swift::Direction::south#enum_case").is_some());

        let vehicle = by_id("Sources/App.swift::Vehicle#class").expect("class");
        assert_eq!(vehicle.metadata.as_ref().unwrap()["visibility"], "public");
        assert_eq!(
            vehicle.metadata.as_ref().unwrap()["modifiers"],
            json!(["final"])
        );
        assert_eq!(vehicle.metadata.as_ref().unwrap()["extends"], "Base");
        assert_eq!(
            vehicle.metadata.as_ref().unwrap()["implements"],
            json!(["Proto"])
        );
        let speed = by_id("Sources/App.swift::Vehicle::speed#property").expect("property");
        assert_eq!(speed.metadata.as_ref().unwrap()["visibility"], "private");
        let make = by_id("Sources/App.swift::Vehicle::make#method").expect("static method");
        assert_eq!(make.metadata.as_ref().unwrap()["static"], true);
        let drive = by_id("Sources/App.swift::Vehicle::drive#method").expect("override");
        assert_eq!(drive.metadata.as_ref().unwrap()["override"], true);

        let point = by_id("Sources/App.swift::Point#class").expect("struct");
        assert_eq!(point.metadata.as_ref().unwrap()["swiftKind"], "struct");

        assert!(by_id("Sources/App.swift::maxRetries#constant").is_some());
        assert!(by_id("Sources/App.swift::currentCount#variable").is_some());
        assert!(by_id("Sources/App.swift::Completion#type").is_some());

        let ext = by_id("Sources/App.swift::String#class").expect("extension");
        assert_eq!(ext.metadata.as_ref().unwrap()["swiftKind"], "extension");
        assert!(by_id("Sources/App.swift::String::trimmed#method").is_some());

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["Foundation", "UIKit"]);
    }
}
