// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Java language plugin (tree-sitter-java).
//!
//! Mirrors `src/indexer/plugins/language/java/` conventions:
//! - top-level id `path::Name#kind`; members `path::Class::member#kind`
//! - dotted fqn `package.Class` for top-level declarations (members keep none)
//! - imports emitted as `ImportRef` specifiers using the TS edge `from` value

use serde_json::{Map, Value};
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node, Parser};

use crate::util;
use crate::LanguagePlugin;

/// Tree-sitter plugin for Java (`.java`).
pub struct JavaPlugin;

impl LanguagePlugin for JavaPlugin {
    fn name(&self) -> &'static str {
        "java"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Java]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_java::LANGUAGE.into();
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .map_err(|e| TraceError::Parse(format!("set_language: {e}")))?;
        let tree = parser
            .parse(source, None)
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
        for i in 0..node.named_child_count() {
            let Some(child) = node.named_child(i as u32) else {
                continue;
            };
            match child.kind() {
                "class_declaration" => self.extract_class(child, package_name),
                "interface_declaration" => self.extract_interface(child, package_name),
                "enum_declaration" => self.extract_enum(child, package_name),
                "annotation_type_declaration" => self.extract_annotation_type(child, package_name),
                _ => {}
            }
        }
    }

    fn extract_class(&mut self, node: Node, package_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(package_name, name);
        let annotations = extract_annotations(node, self.source);
        let (extends, implements) = extract_super_types(node, self.source);
        let mut meta = Map::new();
        if !annotations.is_empty() {
            meta.insert("annotations".into(), string_array(&annotations));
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

        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        self.extract_methods(body, name, class_index);
        self.extract_fields(body, name, class_index);
        for i in 0..body.named_child_count() {
            let Some(inner) = body.named_child(i as u32) else {
                continue;
            };
            match inner.kind() {
                "class_declaration" => self.extract_class(inner, package_name),
                "interface_declaration" => self.extract_interface(inner, package_name),
                "enum_declaration" => self.extract_enum(inner, package_name),
                _ => {}
            }
        }
    }

    fn extract_interface(&mut self, node: Node, package_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(package_name, name);
        let annotations = extract_annotations(node, self.source);
        let extends = extract_interface_extends(node, self.source);
        let mut meta = Map::new();
        if !annotations.is_empty() {
            meta.insert("annotations".into(), string_array(&annotations));
        }
        if !extends.is_empty() {
            meta.insert("extends".into(), string_array(&extends));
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

        if let Some(body) = node.child_by_field_name("body") {
            self.extract_methods(body, name, interface_index);
        }
    }

    fn extract_enum(&mut self, node: Node, package_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(package_name, name);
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
        self.symbols.push(sym);

        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        for i in 0..body.named_child_count() {
            let Some(child) = body.named_child(i as u32) else {
                continue;
            };
            if child.kind() != "enum_constant" {
                continue;
            }
            let Some(case_name) = get_node_name(child, self.source) else {
                continue;
            };
            let mut case = ExtractedSymbol::new(
                self.path,
                case_name,
                "enum_case",
                None,
                Some(enum_index),
                None,
                child.start_byte(),
                child.end_byte(),
                child.start_position().row as i64 + 1,
                child.end_position().row as i64 + 1,
            );
            case.symbol_id =
                trace_core::make_member_symbol_id(self.path, name, case_name, "enum_case");
            self.symbols.push(case);
        }
        self.extract_methods(body, name, enum_index);
    }

    fn extract_annotation_type(&mut self, node: Node, package_name: Option<&str>) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let fqn = make_fqn(package_name, name);
        let mut sym = ExtractedSymbol::new(
            self.path,
            name,
            "decorator",
            Some(fqn),
            None,
            extract_signature(node, self.source),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = trace_core::make_symbol_id(self.path, name, "decorator");
        self.symbols.push(sym);
    }

    fn extract_methods(&mut self, body: Node, class_name: &str, class_index: usize) {
        for i in 0..body.named_child_count() {
            let Some(child) = body.named_child(i as u32) else {
                continue;
            };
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
            let annotations = extract_annotations(child, self.source);
            let modifiers = extract_modifier_keywords(child, self.source);
            let mut meta = Map::new();
            if !annotations.is_empty() {
                meta.insert("annotations".into(), string_array(&annotations));
            }
            if is_constructor {
                meta.insert("isConstructor".into(), Value::Bool(true));
            } else {
                if modifiers.iter().any(|m| m == "static") {
                    meta.insert("static".into(), Value::Bool(true));
                }
                if modifiers.iter().any(|m| m == "abstract") {
                    meta.insert("abstract".into(), Value::Bool(true));
                }
                if modifiers.iter().any(|m| m == "final") {
                    meta.insert("final".into(), Value::Bool(true));
                }
                if annotations.iter().any(|a| a == "Override") {
                    meta.insert("override".into(), Value::Bool(true));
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

    fn extract_fields(&mut self, body: Node, class_name: &str, class_index: usize) {
        for i in 0..body.named_child_count() {
            let Some(child) = body.named_child(i as u32) else {
                continue;
            };
            if child.kind() != "field_declaration" {
                continue;
            }
            let annotations = extract_annotations(child, self.source);
            let modifiers = extract_modifier_keywords(child, self.source);
            let is_constant =
                modifiers.iter().any(|m| m == "static") && modifiers.iter().any(|m| m == "final");
            let kind = if is_constant { "constant" } else { "property" };
            let visibility = find_visibility(&modifiers);
            let signature = field_signature(child, self.source);

            for j in 0..child.named_child_count() {
                let Some(vc) = child.named_child(j as u32) else {
                    continue;
                };
                if vc.kind() != "variable_declarator" {
                    continue;
                }
                let Some(name) = get_node_name(vc, self.source) else {
                    continue;
                };
                let mut meta = Map::new();
                if !annotations.is_empty() {
                    meta.insert("annotations".into(), string_array(&annotations));
                }
                if modifiers.iter().any(|m| m == "static") {
                    meta.insert("static".into(), Value::Bool(true));
                }
                if modifiers.iter().any(|m| m == "final") {
                    meta.insert("final".into(), Value::Bool(true));
                }
                if let Some(visibility) = visibility {
                    meta.insert("visibility".into(), Value::String(visibility.to_string()));
                }

                let mut sym = ExtractedSymbol::new(
                    self.path,
                    name,
                    kind,
                    None,
                    Some(class_index),
                    signature.clone(),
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

fn make_fqn(package_name: Option<&str>, name: &str) -> String {
    match package_name {
        Some(pkg) if !pkg.is_empty() => format!("{pkg}.{name}"),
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
    for i in 0..node.named_child_count() {
        let Some(child) = node.named_child(i as u32) else {
            continue;
        };
        if child.kind() == "identifier" {
            let text = util::node_text(child, source).trim();
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

fn extract_package_name(root: Node, source: &str) -> Option<String> {
    for i in 0..root.named_child_count() {
        let Some(child) = root.named_child(i as u32) else {
            continue;
        };
        if child.kind() != "package_declaration" {
            continue;
        }
        for j in 0..child.named_child_count() {
            let Some(inner) = child.named_child(j as u32) else {
                continue;
            };
            if inner.kind() == "scoped_identifier" || inner.kind() == "identifier" {
                let text = util::node_text(inner, source).trim();
                if !text.is_empty() {
                    return Some(text.to_string());
                }
            }
        }
    }
    None
}

fn extract_imports(root: Node, source: &str) -> Vec<ImportRef> {
    let mut imports = Vec::new();
    for i in 0..root.named_child_count() {
        let Some(node) = root.named_child(i as u32) else {
            continue;
        };
        if node.kind() != "import_declaration" {
            continue;
        }
        let mut import_path = "";
        let mut is_wildcard = false;
        for j in 0..node.named_child_count() {
            let Some(child) = node.named_child(j as u32) else {
                continue;
            };
            match child.kind() {
                "scoped_identifier" | "identifier" => {
                    import_path = util::node_text(child, source).trim();
                }
                "asterisk" => is_wildcard = true,
                _ => {}
            }
        }
        if import_path.is_empty() {
            continue;
        }
        let full_path = if is_wildcard {
            format!("{import_path}.*")
        } else {
            import_path.to_string()
        };
        imports.push(ImportRef {
            specifier: full_path,
            line: node.start_position().row as i64 + 1,
        });
    }
    imports
}

fn find_modifiers<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    if let Some(modifiers) = node.child_by_field_name("modifiers") {
        return Some(modifiers);
    }
    for i in 0..node.named_child_count() {
        let Some(child) = node.named_child(i as u32) else {
            continue;
        };
        if child.kind() == "modifiers" {
            return Some(child);
        }
    }
    None
}

fn extract_annotations(node: Node, source: &str) -> Vec<String> {
    let mut annotations = Vec::new();
    let Some(modifiers) = find_modifiers(node) else {
        return annotations;
    };
    for i in 0..modifiers.named_child_count() {
        let Some(child) = modifiers.named_child(i as u32) else {
            continue;
        };
        if child.kind() != "marker_annotation" && child.kind() != "annotation" {
            continue;
        }
        let name_node = child.child_by_field_name("name").or_else(|| {
            (0..child.named_child_count()).find_map(|j| {
                let c = child.named_child(j as u32)?;
                (c.kind() == "identifier" || c.kind() == "scoped_identifier").then_some(c)
            })
        });
        if let Some(name_node) = name_node {
            let text = util::node_text(name_node, source).trim();
            if !text.is_empty() {
                annotations.push(text.to_string());
            }
        }
    }
    annotations
}

fn extract_modifier_keywords(node: Node, source: &str) -> Vec<String> {
    const KEYWORDS: &[&str] = &[
        "public",
        "private",
        "protected",
        "static",
        "final",
        "abstract",
        "default",
        "synchronized",
        "native",
        "transient",
        "volatile",
    ];
    let mut keywords = Vec::new();
    let Some(modifiers) = find_modifiers(node) else {
        return keywords;
    };
    for i in 0..modifiers.child_count() {
        let Some(child) = modifiers.child(i) else {
            continue;
        };
        if child.is_named() {
            continue;
        }
        let text = util::node_text(child, source);
        if KEYWORDS.contains(&text) {
            keywords.push(text.to_string());
        }
    }
    keywords
}

fn find_visibility(modifiers: &[String]) -> Option<&str> {
    modifiers
        .iter()
        .find(|m| matches!(m.as_str(), "public" | "private" | "protected"))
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

fn extract_super_types(node: Node, source: &str) -> (Option<String>, Option<Vec<String>>) {
    let mut extends = None;
    let mut implements = None;

    if let Some(superclass) = node.child_by_field_name("superclass") {
        let type_node = if matches!(
            superclass.kind(),
            "type_identifier" | "generic_type" | "scoped_type_identifier"
        ) {
            Some(superclass)
        } else {
            (0..superclass.named_child_count()).find_map(|i| {
                let child = superclass.named_child(i as u32)?;
                matches!(
                    child.kind(),
                    "type_identifier" | "generic_type" | "scoped_type_identifier"
                )
                .then_some(child)
            })
        };
        let text = match type_node {
            Some(t) => util::node_text(t, source).trim().to_string(),
            None => util::node_text(superclass, source)
                .trim()
                .strip_prefix("extends")
                .unwrap_or(util::node_text(superclass, source).trim())
                .trim()
                .to_string(),
        };
        if !text.is_empty() {
            extends = Some(text);
        }
    }

    if let Some(interfaces) = node.child_by_field_name("interfaces") {
        let mut types = Vec::new();
        for i in 0..interfaces.named_child_count() {
            let Some(child) = interfaces.named_child(i as u32) else {
                continue;
            };
            if child.kind() == "type_list" {
                for j in 0..child.named_child_count() {
                    if let Some(t) = child.named_child(j as u32) {
                        let text = util::node_text(t, source).trim();
                        if !text.is_empty() {
                            types.push(text.to_string());
                        }
                    }
                }
            } else {
                let text = util::node_text(child, source).trim();
                if !text.is_empty() {
                    types.push(text.to_string());
                }
            }
        }
        if !types.is_empty() {
            implements = Some(types);
        }
    }

    (extends, implements)
}

fn extract_interface_extends(node: Node, source: &str) -> Vec<String> {
    let mut result = Vec::new();
    // Mirrors the TS helper: the grammar exposes interface extends without a
    // `extends` field today, so this stays empty for interface_type_list ASTs
    // (parity with the TS plugin output).
    let Some(extends_node) = node.child_by_field_name("extends") else {
        return result;
    };
    for i in 0..extends_node.named_child_count() {
        let Some(child) = extends_node.named_child(i as u32) else {
            continue;
        };
        if child.kind() == "type_list" {
            for j in 0..child.named_child_count() {
                if let Some(t) = child.named_child(j as u32) {
                    let text = util::node_text(t, source).trim();
                    if !text.is_empty() {
                        result.push(text.to_string());
                    }
                }
            }
        } else {
            let text = util::node_text(child, source).trim();
            if !text.is_empty() {
                result.push(text.to_string());
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        JavaPlugin.parse("com/example/App.java", src).unwrap()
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
    fn extracts_class_with_package_and_members() {
        let parsed = parse(
            r#"package com.example;

public class Service {
    private final String name;
    public static final int MAX = 100;

    public Service(String name) { this.name = name; }
    public String getName() { return name; }
}
"#,
        );
        let class = by_id(&parsed, "com/example/App.java::Service#class");
        assert_eq!(class.kind, "class");
        assert_eq!(class.fqn.as_deref(), Some("com.example.Service"));

        let ctor = by_id(&parsed, "com/example/App.java::Service::Service#method");
        assert_eq!(ctor.kind, "method");
        assert_eq!(ctor.parent_index, Some(0));
        assert_eq!(
            ctor.metadata.as_ref().unwrap()["isConstructor"],
            serde_json::json!(true)
        );
        assert_eq!(ctor.fqn, None);

        let method = by_id(&parsed, "com/example/App.java::Service::getName#method");
        assert_eq!(method.fqn, None);
        assert_eq!(method.parent_index, Some(0));

        let name = by_id(&parsed, "com/example/App.java::Service::name#property");
        assert_eq!(name.kind, "property");
        assert_eq!(name.metadata.as_ref().unwrap()["final"], true);
        assert_eq!(name.metadata.as_ref().unwrap()["visibility"], "private");

        let max = by_id(&parsed, "com/example/App.java::Service::MAX#constant");
        assert_eq!(max.kind, "constant");
        assert_eq!(max.metadata.as_ref().unwrap()["static"], true);
        assert_eq!(max.metadata.as_ref().unwrap()["final"], true);
    }

    #[test]
    fn extracts_annotations_heritage_and_imports() {
        let parsed = parse(
            r#"package com.example;

import java.util.List;
import java.util.*;
import static java.lang.Math.PI;

@RestController
@RequestMapping("/api")
public class ApiController extends BaseService implements UserService, Serializable {
    @GetMapping("/users")
    public List<User> getUsers() { return null; }
}
"#,
        );
        let class = by_id(&parsed, "com/example/App.java::ApiController#class");
        let meta = class.metadata.as_ref().unwrap();
        assert_eq!(
            meta["annotations"],
            serde_json::json!(["RestController", "RequestMapping"])
        );
        assert_eq!(meta["extends"], "BaseService");
        assert_eq!(
            meta["implements"],
            serde_json::json!(["UserService", "Serializable"])
        );

        let method = by_id(
            &parsed,
            "com/example/App.java::ApiController::getUsers#method",
        );
        let method_meta = method.metadata.as_ref().unwrap();
        assert_eq!(
            method_meta["annotations"],
            serde_json::json!(["GetMapping"])
        );
        assert_eq!(method_meta["visibility"], "public");

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(
            specs,
            vec!["java.util.List", "java.util.*", "java.lang.Math.PI"]
        );
        assert!(parsed.calls.is_empty());
    }

    #[test]
    fn extracts_interfaces_enums_and_nested_declarations() {
        let parsed = parse(
            r#"package com.example;

public interface Repository extends CrudRepository {
    User findById(long id);
}

public enum Color {
    RED, GREEN, BLUE;
    public String hex() { return ""; }
}

public @interface Marker {
    String value();
}

public class Outer {
    public static class Inner {
        void go() {}
    }
    public interface Nested {
        void run();
    }
}
"#,
        );
        let iface = by_id(&parsed, "com/example/App.java::Repository#interface");
        assert_eq!(iface.kind, "interface");
        assert_eq!(iface.fqn.as_deref(), Some("com.example.Repository"));
        // The TS grammar has no `extends` field for interface declaration nodes,
        // so parity keeps metadata empty here.
        assert!(iface.metadata.is_none());
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "com/example/App.java::Repository::findById#method"));

        let color = by_id(&parsed, "com/example/App.java::Color#enum");
        assert_eq!(color.kind, "enum");
        assert_eq!(color.fqn.as_deref(), Some("com.example.Color"));
        let red = by_id(&parsed, "com/example/App.java::Color::RED#enum_case");
        assert_eq!(red.kind, "enum_case");
        assert!(red.signature.is_none());
        assert_eq!(
            red.parent_index,
            Some(
                parsed
                    .symbols
                    .iter()
                    .position(|s| s.symbol_id == "com/example/App.java::Color#enum")
                    .unwrap()
            )
        );
        // Enum body declarations are wrapped in `enum_body_declarations`; TS
        // does not extract those methods, so neither do we.
        assert!(!parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "com/example/App.java::Color::hex#method"));

        let marker = by_id(&parsed, "com/example/App.java::Marker#decorator");
        assert_eq!(marker.kind, "decorator");
        assert_eq!(marker.fqn.as_deref(), Some("com.example.Marker"));

        // Nested declarations drop the outer parent from id/fqn in the TS plugin.
        let inner = by_id(&parsed, "com/example/App.java::Inner#class");
        assert_eq!(inner.fqn.as_deref(), Some("com.example.Inner"));
        assert_eq!(inner.parent_index, None);
        let go = by_id(&parsed, "com/example/App.java::Inner::go#method");
        assert_eq!(
            go.parent_index,
            Some(
                parsed
                    .symbols
                    .iter()
                    .position(|s| s.symbol_id == "com/example/App.java::Inner#class")
                    .unwrap()
            )
        );
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "com/example/App.java::Nested#interface"));
    }

    #[test]
    fn handles_multiple_field_declarators_and_signatures() {
        let parsed = parse(
            r#"class Pair {
    private String left, right;
}
"#,
        );
        for field in ["left", "right"] {
            let sym = by_id(
                &parsed,
                &format!("com/example/App.java::Pair::{field}#property"),
            );
            assert_eq!(sym.signature.as_deref(), Some("private String left, right"));
            assert_eq!(sym.line_start, 2);
            assert_eq!(sym.line_end, 2);
            assert_eq!(sym.metadata.as_ref().unwrap()["visibility"], "private");
        }
    }

    #[test]
    fn spans_are_utf8_byte_offsets_on_non_ascii_source() {
        let src = "public class Greeter {\n    String greet() { return \"héllo\"; }\n}\n";
        let parsed = JavaPlugin.parse("src/Greeter.java", src).unwrap();
        let method = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "src/Greeter.java::Greeter::greet#method")
            .expect("greet method");
        let slice = &src[method.byte_start..method.byte_end];
        assert!(slice.starts_with("String greet()"), "slice: {slice}");
        assert!(slice.contains("héllo"));
        assert_eq!(slice.len(), method.byte_end - method.byte_start);
        assert_eq!(method.line_start, 2);
        assert_eq!(method.line_end, 2);
    }
}
