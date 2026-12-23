// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! PHP language plugin (tree-sitter-php).
//!
//! Mirrors `src/indexer/plugins/language/php/index.ts` conventions:
//! - class id `path::ClassName#class`, method id `path::ClassName::method#method`
//! - fqn uses `\` for namespaces and `::` for members:
//!   `App\Models\User::find`, `App\helpers\format`

use std::sync::OnceLock;

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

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
        let ctx = php_ctx();
        let tree = util::parse_tree(ctx.language.clone(), source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();
        let mut extractor = Extractor {
            path,
            source,
            ctx,
            has_attributes: source.contains("#["),
            symbols: Vec::with_capacity((source.len() / 256).clamp(2, 64)),
            imports: Vec::with_capacity((source.len() / 512).min(16)),
        };
        extractor.visit_container(root, None);
        let symbols = extractor.symbols;
        let mut imports = extractor.imports;
        let call_cap = if source.len() >= 512 {
            (source.len() / 128 - 1).min(128)
        } else {
            0
        };
        let mut calls: Vec<CallSite> = Vec::with_capacity(call_cap);
        let mut symbol_index: Option<util::EnclosingSymbolIndex> = None;
        let kinds = &ctx.kinds;
        let fields = ctx.fields;

        // One pre-order pass for call sites and `use` imports.
        let mut cursor = root.walk();
        util::walk_named_plain(root, &mut cursor, |node| {
            let kind = node.kind_id();
            if kind == kinds.function_call_expression {
                if let Some(function) = node.child_by_field_id(fields.function) {
                    let callee = php_callee_name(function, source, kinds);
                    util::push_call_lazy(
                        &mut calls,
                        &mut symbol_index,
                        &symbols,
                        FUNCTION_KINDS,
                        node.start_byte(),
                        node.start_position().row as i64 + 1,
                        callee,
                    );
                }
            } else if kind == kinds.member_call_expression
                || kind == kinds.nullsafe_member_call_expression
                || kind == kinds.scoped_call_expression
            {
                if let Some(name) = node.child_by_field_id(fields.name) {
                    let callee = php_callee_name(name, source, kinds);
                    util::push_call_lazy(
                        &mut calls,
                        &mut symbol_index,
                        &symbols,
                        FUNCTION_KINDS,
                        node.start_byte(),
                        node.start_position().row as i64 + 1,
                        callee,
                    );
                }
            } else if kind == kinds.namespace_use_declaration {
                let line = node.start_position().row as i64 + 1;
                collect_use_clauses(node, line, source, &mut imports, kinds);
            }
        });

        Ok(ParsedFile {
            symbols,
            calls,
            imports,
        })
    }
}

#[derive(Clone, Copy)]
struct PhpFields {
    name: u16,
    function: u16,
    body: u16,
    type_node: u16,
    parameters: u16,
    visibility: u16,
    readonly: u16,
}

#[derive(Clone, Copy)]
struct PhpKinds {
    namespace_definition: u16,
    function_definition: u16,
    class_declaration: u16,
    interface_declaration: u16,
    trait_declaration: u16,
    enum_declaration: u16,
    method_declaration: u16,
    enum_case: u16,
    property_declaration: u16,
    const_declaration: u16,
    property_element: u16,
    variable_name: u16,
    const_element: u16,
    readonly_modifier: u16,
    static_modifier: u16,
    visibility_modifier: u16,
    named_type: u16,
    optional_type: u16,
    primitive_type: u16,
    union_type: u16,
    intersection_type: u16,
    disjunctive_normal_form_type: u16,
    type_node: u16,
    qualified_name: u16,
    name: u16,
    attribute_list: u16,
    function_call_expression: u16,
    member_call_expression: u16,
    nullsafe_member_call_expression: u16,
    scoped_call_expression: u16,
    namespace_use_declaration: u16,
    namespace_use_clause: u16,
    namespace_use_group: u16,
    namespace_use_group_clause: u16,
    property_promotion_parameter: u16,
    formal_parameters: u16,
}

struct LangCtx {
    language: TsLanguage,
    fields: PhpFields,
    kinds: PhpKinds,
}

static PHP_CTX: OnceLock<LangCtx> = OnceLock::new();

fn php_ctx() -> &'static LangCtx {
    PHP_CTX.get_or_init(|| {
        let language: TsLanguage = tree_sitter_php::LANGUAGE_PHP.into();
        let fields = PhpFields {
            name: util::field_id(&language, "name"),
            function: util::field_id(&language, "function"),
            body: util::field_id(&language, "body"),
            type_node: util::field_id(&language, "type"),
            parameters: util::field_id(&language, "parameters"),
            visibility: util::field_id(&language, "visibility"),
            readonly: util::field_id(&language, "readonly"),
        };
        let id = |name: &str| language.id_for_node_kind(name, true);
        let kinds = PhpKinds {
            namespace_definition: id("namespace_definition"),
            function_definition: id("function_definition"),
            class_declaration: id("class_declaration"),
            interface_declaration: id("interface_declaration"),
            trait_declaration: id("trait_declaration"),
            enum_declaration: id("enum_declaration"),
            method_declaration: id("method_declaration"),
            enum_case: id("enum_case"),
            property_declaration: id("property_declaration"),
            const_declaration: id("const_declaration"),
            property_element: id("property_element"),
            variable_name: id("variable_name"),
            const_element: id("const_element"),
            readonly_modifier: id("readonly_modifier"),
            static_modifier: id("static_modifier"),
            visibility_modifier: id("visibility_modifier"),
            named_type: id("named_type"),
            optional_type: id("optional_type"),
            primitive_type: id("primitive_type"),
            union_type: id("union_type"),
            intersection_type: id("intersection_type"),
            disjunctive_normal_form_type: id("disjunctive_normal_form_type"),
            type_node: id("type"),
            qualified_name: id("qualified_name"),
            name: id("name"),
            attribute_list: id("attribute_list"),
            function_call_expression: id("function_call_expression"),
            member_call_expression: id("member_call_expression"),
            nullsafe_member_call_expression: id("nullsafe_member_call_expression"),
            scoped_call_expression: id("scoped_call_expression"),
            namespace_use_declaration: id("namespace_use_declaration"),
            namespace_use_clause: id("namespace_use_clause"),
            namespace_use_group: id("namespace_use_group"),
            namespace_use_group_clause: id("namespace_use_group_clause"),
            property_promotion_parameter: id("property_promotion_parameter"),
            formal_parameters: id("formal_parameters"),
        };
        LangCtx {
            language,
            fields,
            kinds,
        }
    })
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
    ctx: &'a LangCtx,
    has_attributes: bool,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

impl<'a> Extractor<'a> {
    /// Walk a program / namespace / declaration-list container.
    fn visit_container(&mut self, node: Node<'a>, mut namespace: Option<String>) {
        let kinds = &self.ctx.kinds;
        let fields = self.ctx.fields;
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            let kind = child.kind_id();
            if kind == kinds.namespace_definition {
                let ns_name = child
                    .child_by_field_id(fields.name)
                    .map(|n| {
                        util::node_text(n, self.source)
                            .trim()
                            .trim_start_matches('\\')
                            .to_string()
                    })
                    .filter(|s| !s.is_empty());
                match child.child_by_field_id(fields.body) {
                    Some(body) => self.visit_container(body, ns_name),
                    None => {
                        // Semicolon form: the namespace applies to following siblings.
                        namespace = ns_name;
                    }
                }
            } else if kind == kinds.function_definition {
                self.add_function(child, namespace.as_deref());
            } else if kind == kinds.class_declaration {
                self.add_type(child, "class", namespace.as_deref());
            } else if kind == kinds.interface_declaration {
                self.add_type(child, "interface", namespace.as_deref());
            } else if kind == kinds.trait_declaration {
                self.add_type(child, "trait", namespace.as_deref());
            } else if kind == kinds.enum_declaration {
                self.add_type(child, "enum", namespace.as_deref());
            }
        }
    }

    fn add_function(&mut self, node: Node, namespace: Option<&str>) {
        let Some(name) = util::declaration_name_by_id(node, self.ctx.fields.name, self.source)
        else {
            return;
        };
        let fqn = util::join_fqn(namespace, name, "\\");
        let signature = php_signature(node, self.source);
        let attributes = if self.has_attributes {
            php_attributes(node, self.source, &self.ctx.kinds)
        } else {
            Vec::new()
        };
        let metadata = if attributes.is_empty() {
            None
        } else {
            util::metadata_object(None, &attributes, None)
        };
        self.symbols.push(ExtractedSymbol {
            symbol_id: util::symbol_id(self.path, name, "function"),
            name: name.to_string(),
            kind: "function".to_string(),
            fqn: Some(fqn),
            parent_index: None,
            signature,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            line_start: node.start_position().row as i64 + 1,
            line_end: node.end_position().row as i64 + 1,
            metadata,
        });
    }

    fn add_type(&mut self, node: Node, kind: &str, namespace: Option<&str>) {
        let Some(name) = util::declaration_name_by_id(node, self.ctx.fields.name, self.source)
        else {
            return;
        };
        let fqn = util::join_fqn(namespace, name, "\\");
        let signature = php_signature(node, self.source);
        let attributes = if self.has_attributes {
            php_attributes(node, self.source, &self.ctx.kinds)
        } else {
            Vec::new()
        };
        let metadata = if attributes.is_empty() {
            None
        } else {
            util::metadata_object(None, &attributes, None)
        };
        let class_index = self.symbols.len();
        self.symbols.push(ExtractedSymbol {
            symbol_id: util::symbol_id(self.path, name, kind),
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

        let Some(body) = node.child_by_field_id(self.ctx.fields.body) else {
            return;
        };
        let ctx = ClassCtx {
            index: class_index,
            name: name.to_string(),
            fqn,
        };
        let kinds = &self.ctx.kinds;
        let mut cursor = body.walk();
        for member in body.named_children(&mut cursor) {
            let member_kind = member.kind_id();
            if member_kind == kinds.method_declaration {
                self.add_member(member, "method", &ctx);
            } else if member_kind == kinds.enum_case {
                self.add_member(member, "enum_case", &ctx);
            } else if member_kind == kinds.property_declaration && kind != "enum" {
                self.add_property(member, &ctx);
            } else if member_kind == kinds.const_declaration && kind != "enum" {
                self.add_constant(member, &ctx);
            }
        }
    }

    fn add_member(&mut self, node: Node, kind: &str, ctx: &ClassCtx) {
        let Some(name) = util::declaration_name_by_id(node, self.ctx.fields.name, self.source)
        else {
            return;
        };
        let symbol_id = util::member_symbol_id(self.path, &ctx.name, name, kind);
        let fqn = util::join_fqn(Some(&ctx.fqn), name, "::");
        let signature = php_signature(node, self.source);
        let attributes = if self.has_attributes {
            php_attributes(node, self.source, &self.ctx.kinds)
        } else {
            Vec::new()
        };
        let metadata = if attributes.is_empty() {
            None
        } else {
            util::metadata_object(None, &attributes, None)
        };
        self.symbols.push(ExtractedSymbol {
            symbol_id,
            name: name.to_string(),
            kind: kind.to_string(),
            fqn: Some(fqn),
            parent_index: Some(ctx.index),
            signature,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            line_start: node.start_position().row as i64 + 1,
            line_end: node.end_position().row as i64 + 1,
            metadata,
        });

        if kind == "method" && name == "__construct" {
            self.add_promoted_properties(node, ctx);
        }
    }

    fn add_property(&mut self, node: Node, ctx: &ClassCtx) {
        let kinds = &self.ctx.kinds;
        let fields = self.ctx.fields;
        let mut property_element = None;
        let mut readonly = false;
        let mut static_modifier = false;
        let mut visibility_node = None;
        let mut type_child = None;
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            let kind = child.kind_id();
            if kind == kinds.property_element {
                if property_element.is_none() {
                    property_element = Some(child);
                }
            } else if kind == kinds.readonly_modifier {
                readonly = true;
            } else if kind == kinds.static_modifier {
                static_modifier = true;
            } else if kind == kinds.visibility_modifier {
                if visibility_node.is_none() {
                    visibility_node = Some(child);
                }
            } else if type_child.is_none() && is_direct_type_kind(kinds, kind) {
                type_child = Some(child);
            }
        }
        let Some(element) = property_element else {
            return;
        };
        let Some(name) = element
            .child_by_field_id(fields.name)
            .map(|n| util::node_text(n, self.source))
            .or_else(|| {
                direct_named_child_id(element, kinds.variable_name)
                    .map(|n| util::node_text(n, self.source))
            })
            .map(|text| text.trim().trim_start_matches('$').to_string())
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        let symbol_id = util::member_symbol_id(self.path, &ctx.name, &name, "property");
        let fqn = util::join_fqn(Some(&ctx.fqn), &name, "::");
        let mut meta = serde_json::Map::new();
        if readonly {
            meta.insert("readonly".into(), serde_json::Value::Bool(true));
        }
        if let Some(visibility) = visibility_node
            .or_else(|| node.child_by_field_id(fields.visibility))
            .map(|n| util::node_text(n, self.source).trim())
            .filter(|t| !t.is_empty())
        {
            meta.insert(
                "visibility".into(),
                serde_json::Value::String(visibility.to_string()),
            );
        }
        if static_modifier {
            meta.insert("static".into(), serde_json::Value::Bool(true));
        }
        let type_ref = node
            .child_by_field_id(fields.type_node)
            .or(type_child)
            .and_then(|n| extract_simple_type_ref(n, self.source, kinds));
        if let Some(type_ref) = type_ref {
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
        let kinds = &self.ctx.kinds;
        let fields = self.ctx.fields;
        let mut cursor = node.walk();
        let mut visibility_node = None;
        let mut type_child = None;
        util::for_each_named_child(node, &mut cursor, |child| {
            let kind = child.kind_id();
            if kind == kinds.visibility_modifier && visibility_node.is_none() {
                visibility_node = Some(child);
            } else if type_child.is_none() && is_direct_type_kind(kinds, kind) {
                type_child = Some(child);
            }
        });
        let visibility = visibility_node
            .or_else(|| node.child_by_field_id(fields.visibility))
            .map(|n| util::node_text(n, self.source).trim())
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let type_text = node
            .child_by_field_id(fields.type_node)
            .or(type_child)
            .map(|n| util::node_text(n, self.source).trim().to_string());
        util::for_each_named_child(node, &mut cursor, |element| {
            if element.kind_id() != kinds.const_element {
                return;
            }
            let Some(name) = element
                .child_by_field_id(fields.name)
                .map(|n| util::node_text(n, self.source))
                .or_else(|| {
                    direct_named_child_id(element, kinds.name)
                        .map(|n| util::node_text(n, self.source))
                })
                .map(|text| text.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                return;
            };
            let symbol_id = util::member_symbol_id(self.path, &ctx.name, &name, "constant");
            let fqn = util::join_fqn(Some(&ctx.fqn), &name, "::");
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
        });
    }

    fn add_promoted_properties(&mut self, method: Node, ctx: &ClassCtx) {
        let kinds = &self.ctx.kinds;
        let fields = self.ctx.fields;
        let Some(params) = method
            .child_by_field_id(fields.parameters)
            .or_else(|| direct_named_child_id(method, kinds.formal_parameters))
        else {
            return;
        };
        let mut cursor = params.walk();
        for param in params.named_children(&mut cursor) {
            if param.kind_id() != kinds.property_promotion_parameter {
                continue;
            }
            let Some(prop_name) = variable_name_of(param, self.source, self.ctx) else {
                continue;
            };
            let symbol_id = util::member_symbol_id(self.path, &ctx.name, &prop_name, "property");
            let fqn = util::join_fqn(Some(&ctx.fqn), &prop_name, "::");
            let mut meta = serde_json::Map::new();
            if direct_named_child_id(param, kinds.readonly_modifier).is_some()
                || param.child_by_field_id(fields.readonly).is_some()
            {
                meta.insert("readonly".into(), serde_json::Value::Bool(true));
            }
            if let Some(visibility) = modifier_text(
                param,
                kinds.visibility_modifier,
                fields.visibility,
                self.source,
            ) {
                meta.insert("visibility".into(), serde_json::Value::String(visibility));
            }
            if let Some(type_ref) = php_type_ref(param, self.source, self.ctx) {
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
}

fn collect_use_clauses(
    node: Node,
    line: i64,
    source: &str,
    imports: &mut Vec<ImportRef>,
    kinds: &PhpKinds,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let kind = child.kind_id();
        if kind == kinds.namespace_use_clause {
            let text = util::node_text(child, source).trim();
            let head = text.split(" as ").next().unwrap_or(text).trim();
            let specifier = head.trim_start_matches('\\').to_string();
            if !specifier.is_empty() {
                imports.push(ImportRef { specifier, line });
            }
        } else if kind == kinds.namespace_use_group {
            collect_use_clauses(child, line, source, imports, kinds);
        } else if kind == kinds.namespace_use_group_clause {
            let text = util::node_text(child, source).trim();
            let specifier = text.split(" as ").next().unwrap_or(text).trim().to_string();
            if !specifier.is_empty() {
                imports.push(ImportRef { specifier, line });
            }
        }
    }
}

fn direct_named_child_id<'tree>(node: Node<'tree>, kind_id: u16) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|child| child.kind_id() == kind_id);
    found
}

fn is_direct_type_kind(kinds: &PhpKinds, kind_id: u16) -> bool {
    kind_id == kinds.named_type
        || kind_id == kinds.optional_type
        || kind_id == kinds.primitive_type
        || kind_id == kinds.union_type
        || kind_id == kinds.intersection_type
        || kind_id == kinds.disjunctive_normal_form_type
}

fn direct_type_child<'tree>(node: Node<'tree>, kinds: &PhpKinds) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|child| is_direct_type_kind(kinds, child.kind_id()));
    found
}

fn modifier_text(node: Node, kind_id: u16, field_id: u16, source: &str) -> Option<String> {
    let child =
        direct_named_child_id(node, kind_id).or_else(|| node.child_by_field_id(field_id))?;
    let text = util::node_text(child, source).trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

fn php_type_ref(node: Node, source: &str, ctx: &LangCtx) -> Option<String> {
    let type_node = node
        .child_by_field_id(ctx.fields.type_node)
        .or_else(|| direct_type_child(node, &ctx.kinds))?;
    extract_simple_type_ref(type_node, source, &ctx.kinds)
}

fn extract_simple_type_ref(node: Node, source: &str, kinds: &PhpKinds) -> Option<String> {
    let kind = node.kind_id();
    if kind == kinds.named_type {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            let child_kind = child.kind_id();
            if child_kind == kinds.name || child_kind == kinds.qualified_name {
                let text = util::node_text(child, source).trim();
                if !text.is_empty() {
                    return Some(text.to_string());
                }
            }
        }
        None
    } else if kind == kinds.optional_type {
        node.named_child(0)
            .and_then(|inner| extract_simple_type_ref(inner, source, kinds))
    } else if kind == kinds.type_node {
        node.named_child(0)
            .and_then(|inner| extract_simple_type_ref(inner, source, kinds))
    } else {
        None
    }
}

fn variable_name_of(node: Node, source: &str, ctx: &LangCtx) -> Option<String> {
    if let Some(name_node) = node.child_by_field_id(ctx.fields.name) {
        if let Some(text) = find_variable_name_text(name_node, source, &ctx.kinds) {
            return Some(text);
        }
    }
    find_variable_name_text(node, source, &ctx.kinds)
}

fn find_variable_name_text(node: Node, source: &str, kinds: &PhpKinds) -> Option<String> {
    if node.kind_id() == kinds.variable_name {
        let text = util::node_text(node, source)
            .trim()
            .trim_start_matches('$')
            .to_string();
        return if text.is_empty() { None } else { Some(text) };
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(text) = find_variable_name_text(child, source, kinds) {
            return Some(text);
        }
    }
    None
}

/// First non-attribute line of a PHP declaration, body opener stripped.
fn php_signature(node: Node, source: &str) -> Option<String> {
    let start = node.start_byte();
    let end = node.end_byte();
    // `source` is valid UTF-8 and node spans are char-boundary aligned for
    // normal trees: borrow the slice and iterate lines without per-line UTF-8
    // validation over the whole function/class body.
    if let Some(raw) = source.get(start..end) {
        return php_signature_text(raw);
    }
    let raw = source.as_bytes().get(start..end).unwrap_or(&[]);
    for raw_line in raw.split(|&b| b == b'\n') {
        let Ok(line) = std::str::from_utf8(raw_line) else {
            return php_signature_fallback(node, source);
        };
        if let Some(sig) = php_signature_line(line) {
            return Some(sig);
        }
    }
    None
}

fn php_signature_text(raw: &str) -> Option<String> {
    for line in raw.split('\n') {
        if let Some(sig) = php_signature_line(line) {
            return Some(sig);
        }
    }
    None
}

fn php_signature_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with("#[") {
        return None;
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
        return None;
    }
    if let Some((byte_idx, _)) = cleaned.char_indices().nth(240) {
        let mut out = String::with_capacity(byte_idx + '…'.len_utf8());
        out.push_str(&cleaned[..byte_idx]);
        out.push('…');
        return Some(out);
    }
    Some(cleaned.to_string())
}

fn php_signature_fallback(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    for line in text.lines() {
        if let Some(sig) = php_signature_line(line) {
            return Some(sig);
        }
    }
    None
}

/// Names of PHP attributes on a declaration: `#[Route('/x'), IsGranted]`.
fn php_attributes(node: Node, source: &str, kinds: &PhpKinds) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind_id() != kinds.attribute_list {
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

fn php_callee_name<'a>(node: Node<'a>, source: &'a str, kinds: &PhpKinds) -> Option<&'a str> {
    let kind = node.kind_id();
    if kind == kinds.name {
        let text = util::node_text(node, source).trim();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    } else if kind == kinds.qualified_name {
        let text = util::node_text(node, source).trim();
        let last = text.rsplit('\\').next().unwrap_or(text);
        if last.is_empty() {
            None
        } else {
            Some(last)
        }
    } else if kind == kinds.variable_name {
        None
    } else {
        let text = util::node_text(node, source).trim();
        if util::is_identifier_like(text) {
            Some(text)
        } else {
            None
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
