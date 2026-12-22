// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! C++ language plugin (tree-sitter).
//!
//! Mirrors `src/indexer/plugins/language/cpp/index.ts` + `helpers.ts`:
//! namespaces, classes/structs/unions (fields as `property`, in-class
//! methods as `method`), scoped/plain enums with `enum_case` members,
//! free and out-of-line functions, templates, `using` aliases, typedefs,
//! `constexpr` constants, preprocessor macros, and `#include` /
//! `using namespace` imports.
//!
//! Deviations from the TS plugin, both forced by the native
//! tree-sitter-cpp grammar (0.23.x):
//! - In-class method *declarations* (`void draw();`, `virtual void
//!   speak() = 0;`) parse as `field_declaration` with a
//!   `function_declarator`, not as `declaration`. They are routed to
//!   method extraction (the TS helpers' `declaration` branch clearly
//!   intended this) instead of being emitted as `property` fields.
//! - `typedef struct/enum/...` inner specifiers are extracted before the
//!   alias, like the C plugin does (the TS C++ typedef handler only
//!   emitted the alias). The TS plugin emits no call sites; this port
//!   additionally records name-based `call_expression` sites like the
//!   TypeScript/PHP Rust plugins do.

use serde_json::Value;

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::Node;

use crate::util;
use crate::LanguagePlugin;

const FUNCTION_KINDS: &[&str] = &["function", "method"];

/// Tree-sitter plugin for C++ (`.cpp`, `.hpp`, …).
pub struct CppPlugin;

impl LanguagePlugin for CppPlugin {
    fn name(&self) -> &'static str {
        "cpp"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Cpp]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: tree_sitter::Language = tree_sitter_cpp::LANGUAGE.into();
        let tree = util::parse_tree(language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();

        let mut extractor = Extractor {
            path,
            source,
            symbols: Vec::new(),
            imports: Vec::new(),
        };
        extractor.walk_children(root, &[]);
        extractor.collect_imports(root);

        let mut calls = Vec::new();
        walk_calls(root, source, &extractor.symbols, &mut calls);

        Ok(ParsedFile {
            symbols: extractor.symbols,
            calls,
            imports: extractor.imports,
        })
    }
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

impl<'a> Extractor<'a> {
    fn walk_children(&mut self, container: Node, ns_parts: &[String]) {
        {
            let mut cursor = container.walk();
            for child in container.named_children(&mut cursor) {
                {
                    self.walk_node(child, ns_parts);
                }
            }
        }
    }

    fn walk_node(&mut self, node: Node, ns_parts: &[String]) {
        match node.kind() {
            "namespace_definition" => self.extract_namespace(node, ns_parts),
            "class_specifier" => self.extract_class_like(node, ns_parts, None, None),
            "struct_specifier" => self.extract_class_like(node, ns_parts, Some("struct"), None),
            "union_specifier" => self.extract_class_like(node, ns_parts, Some("union"), None),
            "enum_specifier" => self.extract_enum(node, ns_parts, None),
            "function_definition" => self.extract_function(node, ns_parts, None),
            "template_declaration" => self.extract_template(node, ns_parts),
            "alias_declaration" => self.extract_type_alias(node, ns_parts, None),
            "type_definition" => self.extract_typedef(node, ns_parts),
            "preproc_def" | "preproc_function_def" => self.extract_macro(node, ns_parts),
            "declaration" => self.extract_declaration(node, ns_parts, None),
            // Header guards / `#if` chains (see c.rs): descend so symbols
            // in guarded headers are not lost.
            "preproc_ifdef" | "preproc_if" | "preproc_elif" | "preproc_elifdef"
            | "preproc_else" => self.walk_children(node, ns_parts),
            "linkage_specification" => match node.child_by_field_name("body") {
                // `extern "C" { ... }` wraps a declaration list; the
                // unbraced `extern "C" int f() {}` form has the single
                // declaration directly as the body.
                Some(body) if body.kind() == "declaration_list" => {
                    self.walk_children(body, ns_parts)
                }
                Some(body) => self.walk_node(body, ns_parts),
                None => {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        {
                            self.walk_node(child, ns_parts);
                        }
                    }
                }
            },
            _ => {}
        }
    }

    /// Push a symbol with an explicit id (TS C++ ids embed the full FQN
    /// for top-level symbols, e.g. `path::ns::Class#class`).
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        node: Node,
        symbol_id: String,
        name: &str,
        kind: &str,
        fqn: String,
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
        sym.symbol_id = symbol_id;
        sym.metadata = metadata;
        let idx = self.symbols.len();
        self.symbols.push(sym);
        idx
    }

    fn top_id(&self, fqn_parts: &[String], kind: &str) -> String {
        format!("{}::{}#{kind}", self.path, make_fqn(fqn_parts))
    }

    fn extract_namespace(&mut self, node: Node, ns_parts: &[String]) {
        let name = get_node_name(node, self.source);
        let Some(body) = node.child_by_field_name("body") else {
            // `namespace a;` alias-ish form without a body: nothing to walk.
            return;
        };
        let Some(name) = name else {
            // Anonymous namespace — recurse without a new FQN part.
            self.walk_children(body, ns_parts);
            return;
        };
        let mut fqn_parts: Vec<String> = ns_parts.to_vec();
        fqn_parts.push(name.to_string());
        let symbol_id = self.top_id(&fqn_parts, "namespace");
        self.push(
            node,
            symbol_id,
            name,
            "namespace",
            make_fqn(&fqn_parts),
            None,
            Some(format!("namespace {name}")),
            None,
        );
        self.walk_children(body, &fqn_parts);
    }

    fn extract_class_like(
        &mut self,
        node: Node,
        prefix_parts: &[String],
        cpp_kind: Option<&str>,
        template_params: Option<String>,
    ) {
        // A bodyless specifier is a forward declaration (`class Point;`):
        // skip it so a later definition is not shadowed by a duplicate id.
        if node.child_by_field_name("body").is_none() {
            return;
        }
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut fqn_parts: Vec<String> = prefix_parts.to_vec();
        fqn_parts.push(name.clone());

        let mut meta: Vec<(&str, Value)> = Vec::new();
        if let Some(kind) = cpp_kind {
            meta.push(("cppKind", Value::String(kind.to_string())));
        }
        if let Some(params) = &template_params {
            meta.push(("template", Value::String(params.clone())));
        }
        let bases = base_classes(node, self.source);
        if !bases.is_empty() {
            meta.push((
                "bases",
                Value::Array(bases.into_iter().map(Value::String).collect::<Vec<Value>>()),
            ));
        }

        let base_kind = cpp_kind.unwrap_or("class");
        let signature = match &template_params {
            Some(params) => format!("template {params} {base_kind} {name}"),
            None => format!("{base_kind} {name}"),
        };
        let symbol_id = self.top_id(&fqn_parts, "class");
        let idx = self.push(
            node,
            symbol_id,
            &name,
            "class",
            make_fqn(&fqn_parts),
            None,
            Some(signature),
            meta_object(meta),
        );

        if let Some(body) = node.child_by_field_name("body") {
            self.extract_class_fields(body, &fqn_parts, idx);
            self.extract_class_methods(body, &fqn_parts, idx);
        }
    }

    fn extract_class_fields(&mut self, body: Node, fqn_parts: &[String], class_index: usize) {
        let mut current_access: Option<String> = None;
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match child.kind() {
                    "access_specifier" => {
                        current_access = Some(access_text(child, self.source));
                    }
                    "field_declaration" => {
                        let Some(declarator) = child.child_by_field_name("declarator") else {
                            continue;
                        };
                        // Method declarations parse as field_declaration with a
                        // function_declarator — handled by extract_class_methods.
                        // Function-pointer data members (`void (*cb)(int)`) also
                        // parse as a function_declarator wrapping a
                        // parenthesized_declarator; they stay properties.
                        if is_method_declarator(declarator) {
                            continue;
                        }
                        self.push_class_property(
                            child,
                            declarator,
                            fqn_parts,
                            class_index,
                            &current_access,
                            None,
                        );
                    }
                    "template_declaration" => {
                        // Template static data members (`template<class T> static
                        // T value;`) are data, not methods.
                        let Some(inner) = get_template_inner(child) else {
                            continue;
                        };
                        if !matches!(inner.kind(), "declaration" | "field_declaration") {
                            continue;
                        }
                        let Some(declarator) = inner.child_by_field_name("declarator") else {
                            continue;
                        };
                        if is_method_declarator(declarator) {
                            continue;
                        }
                        let tparams = extract_template_params(child, self.source);
                        self.push_class_property(
                            inner,
                            declarator,
                            fqn_parts,
                            class_index,
                            &current_access,
                            tparams.as_deref(),
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    fn push_class_property(
        &mut self,
        node: Node,
        declarator: Node,
        fqn_parts: &[String],
        class_index: usize,
        access: &Option<String>,
        template_params: Option<&str>,
    ) {
        let Some((name, _qualifier)) = extract_name_from_declarator(declarator, self.source) else {
            return;
        };
        let full_fqn = make_fqn(fqn_parts);
        let mut meta: Vec<(&str, Value)> = Vec::new();
        if let Some(access) = access {
            meta.push(("access", Value::String(access.clone())));
        }
        if let Some(type_node) = node.child_by_field_name("type") {
            meta.push((
                "type",
                Value::String(util::node_text(type_node, self.source).to_string()),
            ));
        }
        if util::node_text(node, self.source)
            .trim()
            .starts_with("static ")
        {
            meta.push(("static", Value::Bool(true)));
        }
        if let Some(params) = template_params {
            meta.push(("template", Value::String(params.to_string())));
        }
        let symbol_id = trace_core::make_member_symbol_id(self.path, &full_fqn, &name, "property");
        let mut parts: Vec<String> = fqn_parts.to_vec();
        parts.push(name.clone());
        self.push(
            node,
            symbol_id,
            &name,
            "property",
            make_fqn(&parts),
            Some(class_index),
            Some(first_line_strip_semi(node, self.source)),
            meta_object(meta),
        );
    }

    fn extract_class_methods(&mut self, body: Node, fqn_parts: &[String], class_index: usize) {
        let mut current_access: Option<String> = None;
        {
            let mut cursor = body.walk();
            for child in body.named_children(&mut cursor) {
                match child.kind() {
                    "access_specifier" => {
                        current_access = Some(access_text(child, self.source));
                    }
                    "function_definition" => self.extract_method_from_body(
                        child,
                        fqn_parts,
                        class_index,
                        &current_access,
                        None,
                    ),
                    "declaration" => {
                        if child
                            .child_by_field_name("declarator")
                            .map(is_method_declarator)
                            .unwrap_or(false)
                        {
                            self.extract_method_declaration(
                                child,
                                fqn_parts,
                                class_index,
                                &current_access,
                                None,
                            );
                        }
                    }
                    "field_declaration" => {
                        // In-class method declaration (see module docs).
                        let is_method = child
                            .child_by_field_name("declarator")
                            .map(is_method_declarator)
                            .unwrap_or(false);
                        if is_method {
                            self.extract_method_declaration(
                                child,
                                fqn_parts,
                                class_index,
                                &current_access,
                                None,
                            );
                        }
                    }
                    "template_declaration" => {
                        let tparams = extract_template_params(child, self.source);
                        if let Some(inner) = get_template_inner(child) {
                            match inner.kind() {
                                "function_definition" => self.extract_method_from_body(
                                    inner,
                                    fqn_parts,
                                    class_index,
                                    &current_access,
                                    tparams,
                                ),
                                "declaration" | "field_declaration" => {
                                    let is_method = inner
                                        .child_by_field_name("declarator")
                                        .map(is_method_declarator)
                                        .unwrap_or(false);
                                    if is_method {
                                        self.extract_method_declaration(
                                            inner,
                                            fqn_parts,
                                            class_index,
                                            &current_access,
                                            tparams,
                                        );
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    "class_specifier" => self.extract_class_like(child, fqn_parts, None, None),
                    "struct_specifier" => {
                        self.extract_class_like(child, fqn_parts, Some("struct"), None)
                    }
                    "union_specifier" => {
                        self.extract_class_like(child, fqn_parts, Some("union"), None)
                    }
                    "enum_specifier" => self.extract_enum(child, fqn_parts, None),
                    "alias_declaration" => self.extract_type_alias(child, fqn_parts, None),
                    "type_definition" => self.extract_typedef(child, fqn_parts),
                    // friend_declaration and everything else: skipped (TS parity).
                    _ => {}
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_method_from_body(
        &mut self,
        node: Node,
        fqn_parts: &[String],
        class_index: usize,
        access: &Option<String>,
        template_params: Option<String>,
    ) {
        let Some((name, _qualifier)) = extract_declarator_name(node, self.source) else {
            return;
        };
        let text = util::node_text(node, self.source);
        let mut meta: Vec<(&str, Value)> = Vec::new();
        if let Some(access) = access {
            meta.push(("access", Value::String(access.clone())));
        }
        if is_virtual(node) {
            meta.push(("virtual", Value::Bool(true)));
        }
        if let Some(params) = &template_params {
            meta.push(("template", Value::String(params.clone())));
        }
        if word_before_paren(text, "static") {
            meta.push(("static", Value::Bool(true)));
        }
        if has_const_method_tail(text) {
            meta.push(("const", Value::Bool(true)));
        }
        if contains_word(text, "override") {
            meta.push(("override", Value::Bool(true)));
        }
        self.push_method(node, &name, fqn_parts, class_index, meta);
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_method_declaration(
        &mut self,
        node: Node,
        fqn_parts: &[String],
        class_index: usize,
        access: &Option<String>,
        template_params: Option<String>,
    ) {
        let Some((name, _qualifier)) = extract_declarator_name(node, self.source) else {
            return;
        };
        let text = util::node_text(node, self.source);
        let mut meta: Vec<(&str, Value)> = Vec::new();
        if let Some(access) = access {
            meta.push(("access", Value::String(access.clone())));
        }
        meta.push(("declaration", Value::Bool(true)));
        if let Some(params) = &template_params {
            meta.push(("template", Value::String(params.clone())));
        }
        if is_pure_virtual(node, self.source) {
            meta.push(("abstract", Value::Bool(true)));
            meta.push(("virtual", Value::Bool(true)));
        } else if is_virtual(node) {
            meta.push(("virtual", Value::Bool(true)));
        }
        if word_before_paren(text, "static") {
            meta.push(("static", Value::Bool(true)));
        }
        if contains_word(text, "override") {
            meta.push(("override", Value::Bool(true)));
        }
        self.push_method(node, &name, fqn_parts, class_index, meta);
    }

    fn push_method(
        &mut self,
        node: Node,
        name: &str,
        fqn_parts: &[String],
        class_index: usize,
        meta: Vec<(&str, Value)>,
    ) {
        let class_only = fqn_parts.last().cloned().unwrap_or_default();
        let symbol_id = trace_core::make_member_symbol_id(self.path, &class_only, name, "method");
        let mut parts: Vec<String> = fqn_parts.to_vec();
        parts.push(name.to_string());
        self.push(
            node,
            symbol_id,
            name,
            "method",
            make_fqn(&parts),
            Some(class_index),
            Some(extract_signature(node, self.source)),
            meta_object(meta),
        );
    }

    fn extract_function(
        &mut self,
        node: Node,
        ns_parts: &[String],
        template_params: Option<String>,
    ) {
        let Some((name, qualifier)) = extract_declarator_name(node, self.source) else {
            return;
        };
        let text = util::node_text(node, self.source);
        let mut meta: Vec<(&str, Value)> = Vec::new();
        if let Some(params) = &template_params {
            meta.push(("template", Value::String(params.clone())));
        }
        if let Some(qualifier) = &qualifier {
            meta.push(("outOfLine", Value::Bool(true)));
            meta.push(("qualifier", Value::String(qualifier.clone())));
        }
        if word_before_paren(text, "static") {
            meta.push(("static", Value::Bool(true)));
        }
        if word_before_paren(text, "inline") {
            meta.push(("inline", Value::Bool(true)));
        }
        if word_before_paren(text, "constexpr") {
            meta.push(("constexpr", Value::Bool(true)));
        }
        let mut fqn_parts: Vec<String> = ns_parts.to_vec();
        if let Some(qualifier) = &qualifier {
            fqn_parts.push(qualifier.clone());
        }
        fqn_parts.push(name.clone());
        let kind = if qualifier.is_some() {
            "method"
        } else {
            "function"
        };
        let symbol_id = self.top_id(&fqn_parts, kind);
        self.push(
            node,
            symbol_id,
            &name,
            kind,
            make_fqn(&fqn_parts),
            None,
            Some(extract_signature(node, self.source)),
            meta_object(meta),
        );
    }

    fn extract_template(&mut self, node: Node, ns_parts: &[String]) {
        let tparams = extract_template_params(node, self.source);
        let Some(inner) = get_template_inner(node) else {
            return;
        };
        match inner.kind() {
            "class_specifier" => self.extract_class_like(inner, ns_parts, None, tparams),
            "struct_specifier" => self.extract_class_like(inner, ns_parts, Some("struct"), tparams),
            "union_specifier" => self.extract_class_like(inner, ns_parts, Some("union"), tparams),
            "function_definition" => self.extract_function(inner, ns_parts, tparams),
            "declaration" => self.extract_declaration(inner, ns_parts, tparams),
            "alias_declaration" => self.extract_type_alias(inner, ns_parts, tparams),
            "enum_specifier" => self.extract_enum(inner, ns_parts, tparams),
            "type_definition" => self.extract_typedef(inner, ns_parts),
            "template_declaration" => self.extract_template(inner, ns_parts),
            _ => {}
        }
    }

    fn extract_enum(
        &mut self,
        node: Node,
        prefix_parts: &[String],
        template_params: Option<String>,
    ) {
        // `enum class Color;` is a forward declaration without a body;
        // skip it so the later definition keeps its symbol id.
        if node.child_by_field_name("body").is_none() {
            return;
        }
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut fqn_parts: Vec<String> = prefix_parts.to_vec();
        fqn_parts.push(name.clone());
        let full_fqn = make_fqn(&fqn_parts);

        let mut meta: Vec<(&str, Value)> = Vec::new();
        if let Some(params) = &template_params {
            meta.push(("template", Value::String(params.clone())));
        }
        let text = util::node_text(node, self.source);
        let scoped = is_scoped_enum(text);
        if scoped {
            meta.push(("scoped", Value::Bool(true)));
        }
        if let Some(base) = node.child_by_field_name("base") {
            meta.push((
                "underlyingType",
                Value::String(util::node_text(base, self.source).to_string()),
            ));
        }
        let signature = if scoped {
            format!("enum class {name}")
        } else {
            format!("enum {name}")
        };
        let symbol_id = self.top_id(&fqn_parts, "enum");
        let idx = self.push(
            node,
            symbol_id,
            &name,
            "enum",
            full_fqn.clone(),
            None,
            Some(signature),
            meta_object(meta),
        );

        if let Some(body) = node.child_by_field_name("body") {
            {
                let mut cursor = body.walk();
                for child in body.named_children(&mut cursor) {
                    if child.kind() != "enumerator" {
                        continue;
                    }
                    let Some(case_name) = get_node_name(child, self.source) else {
                        continue;
                    };
                    let case_name = case_name.to_string();
                    let mut case_meta: Vec<(&str, Value)> = Vec::new();
                    if let Some(value) = child.child_by_field_name("value") {
                        case_meta.push((
                            "value",
                            Value::String(util::node_text(value, self.source).to_string()),
                        ));
                    }
                    let symbol_id = trace_core::make_member_symbol_id(
                        self.path,
                        &full_fqn,
                        &case_name,
                        "enum_case",
                    );
                    let mut parts: Vec<String> = fqn_parts.clone();
                    parts.push(case_name.clone());
                    let sig = util::node_text(child, self.source)
                        .trim()
                        .trim_end_matches(',')
                        .trim()
                        .to_string();
                    self.push(
                        child,
                        symbol_id,
                        &case_name,
                        "enum_case",
                        make_fqn(&parts),
                        Some(idx),
                        Some(sig),
                        meta_object(case_meta),
                    );
                }
            }
        }
    }

    fn extract_type_alias(
        &mut self,
        node: Node,
        prefix_parts: &[String],
        template_params: Option<String>,
    ) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut fqn_parts: Vec<String> = prefix_parts.to_vec();
        fqn_parts.push(name.clone());
        let meta = template_params
            .as_ref()
            .and_then(|params| meta_object(vec![("template", Value::String(params.clone()))]));
        let symbol_id = self.top_id(&fqn_parts, "type");
        self.push(
            node,
            symbol_id,
            &name,
            "type",
            make_fqn(&fqn_parts),
            None,
            Some(extract_signature(node, self.source)),
            meta,
        );
    }

    fn extract_typedef(&mut self, node: Node, prefix_parts: &[String]) {
        // Inner specifiers first (`typedef struct {...} Foo;`), like the
        // C plugin and the TS C typedef handler.
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "struct_specifier" => {
                        self.extract_class_like(child, prefix_parts, Some("struct"), None)
                    }
                    "class_specifier" => self.extract_class_like(child, prefix_parts, None, None),
                    "union_specifier" => {
                        self.extract_class_like(child, prefix_parts, Some("union"), None)
                    }
                    "enum_specifier" => self.extract_enum(child, prefix_parts, None),
                    _ => {}
                }
            }
        }
        let Some((name, _qualifier)) = extract_declarator_name(node, self.source) else {
            return;
        };
        let mut fqn_parts: Vec<String> = prefix_parts.to_vec();
        fqn_parts.push(name.clone());
        let symbol_id = self.top_id(&fqn_parts, "type");
        self.push(
            node,
            symbol_id,
            &name,
            "type",
            make_fqn(&fqn_parts),
            None,
            Some(extract_signature(node, self.source)),
            None,
        );
    }

    fn extract_macro(&mut self, node: Node, ns_parts: &[String]) {
        let Some(name) = get_node_name(node, self.source) else {
            return;
        };
        let name = name.to_string();
        let mut fqn_parts: Vec<String> = ns_parts.to_vec();
        fqn_parts.push(name.clone());
        let mut meta: Vec<(&str, Value)> = vec![("macro", Value::Bool(true))];
        if node.kind() == "preproc_function_def" {
            meta.push(("functionLike", Value::Bool(true)));
        }
        // TS quirk: macro symbol ids carry no namespace prefix.
        let symbol_id = trace_core::make_symbol_id(self.path, &name, "constant");
        self.push(
            node,
            symbol_id,
            &name,
            "constant",
            make_fqn(&fqn_parts),
            None,
            Some(first_line_trimmed(node, self.source)),
            meta_object(meta),
        );
    }

    fn extract_declaration(
        &mut self,
        node: Node,
        prefix_parts: &[String],
        template_params: Option<String>,
    ) {
        // `struct Point { ... } origin;` — surface the inner class-like
        // type from the declaration's type field. Only when it carries a
        // body: a bodyless specifier is a forward/elaborated reference
        // (`struct Point;`, `struct Point *p;`) and must not emit a second
        // symbol competing with the later definition.
        if let Some(type_node) = node.child_by_field_name("type") {
            if type_node.child_by_field_name("body").is_some() {
                match type_node.kind() {
                    "struct_specifier" => {
                        self.extract_class_like(type_node, prefix_parts, Some("struct"), None)
                    }
                    "class_specifier" => {
                        self.extract_class_like(type_node, prefix_parts, None, None)
                    }
                    "union_specifier" => {
                        self.extract_class_like(type_node, prefix_parts, Some("union"), None)
                    }
                    "enum_specifier" => self.extract_enum(type_node, prefix_parts, None),
                    _ => {}
                }
            }
        }
        // TS parity: only `constexpr` variable declarations are symbols.
        let text = util::node_text(node, self.source);
        if !contains_word(text, "constexpr") {
            return;
        }
        let Some(declarator) = node.child_by_field_name("declarator") else {
            return;
        };
        if declarator.kind() == "function_declarator" {
            return;
        }
        let Some((name, _qualifier)) = extract_declarator_name(node, self.source) else {
            return;
        };
        let mut fqn_parts: Vec<String> = prefix_parts.to_vec();
        fqn_parts.push(name.clone());
        let mut meta: Vec<(&str, Value)> = vec![("constexpr", Value::Bool(true))];
        if let Some(params) = &template_params {
            meta.push(("template", Value::String(params.clone())));
        }
        let symbol_id = self.top_id(&fqn_parts, "constant");
        self.push(
            node,
            symbol_id,
            &name,
            "constant",
            make_fqn(&fqn_parts),
            None,
            Some(first_line_strip_semi(node, self.source)),
            meta_object(meta),
        );
    }

    fn collect_imports(&mut self, node: Node) {
        // Full preorder walk: `#include` behind header guards at any depth,
        // plus `using namespace X;` (the TS helpers restrict both to root
        // children / conditional wrappers; superset here).
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "preproc_include" => {
                        if let Some(path_node) = child.child_by_field_name("path") {
                            let raw = util::node_text(path_node, self.source).trim();
                            let stripped = strip_include_delims(raw);
                            if !stripped.is_empty() {
                                self.imports.push(ImportRef {
                                    specifier: stripped.to_string(),
                                    line: child.start_position().row as i64 + 1,
                                });
                            }
                        }
                    }
                    "using_declaration" => {
                        let text = util::node_text(child, self.source).trim();
                        if let Some(module) = parse_using_namespace(text) {
                            self.imports.push(ImportRef {
                                specifier: module,
                                line: child.start_position().row as i64 + 1,
                            });
                        }
                    }
                    _ => self.collect_imports(child),
                }
            }
        }
    }
}

fn meta_object(pairs: Vec<(&str, Value)>) -> Option<Value> {
    if pairs.is_empty() {
        return None;
    }
    let mut map = serde_json::Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Some(Value::Object(map))
}

fn make_fqn(parts: &[String]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .cloned()
        .collect::<Vec<String>>()
        .join("::")
}

fn get_node_name<'a>(node: Node, source: &'a str) -> Option<&'a str> {
    let name = node.child_by_field_name("name")?;
    let text = util::node_text(name, source);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn access_text(node: Node, source: &str) -> String {
    util::node_text(node, source)
        .trim()
        .trim_end_matches(':')
        .trim()
        .to_string()
}

/// TS `extractSignature` (C++ helpers): first line, cut at `{`, drop `;`.
fn extract_signature(node: Node, source: &str) -> String {
    let text = util::node_text(node, source);
    let first = text.lines().next().unwrap_or("").trim();
    let cut = match first.find('{') {
        Some(idx) if idx > 0 => &first[..idx],
        _ => first,
    };
    cut.trim_end_matches(';').trim().to_string()
}

fn first_line_strip_semi(node: Node, source: &str) -> String {
    let text = util::node_text(node, source);
    let first = text.lines().next().unwrap_or("").trim();
    first.trim_end_matches(';').trim().to_string()
}

fn first_line_trimmed(node: Node, source: &str) -> String {
    let text = util::node_text(node, source);
    text.lines().next().unwrap_or("").trim().to_string()
}

fn base_classes(node: Node, source: &str) -> Vec<String> {
    let mut bases = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind() != "base_class_clause" {
                continue;
            }
            {
                let mut cursor = child.walk();
                for base in child.named_children(&mut cursor) {
                    if matches!(
                        base.kind(),
                        "type_identifier" | "qualified_identifier" | "template_type"
                    ) {
                        bases.push(util::node_text(base, source).trim().to_string());
                    }
                }
            }
        }
    }
    bases
}

/// Port of the TS `extractDeclaratorName` / `extractNameFromDeclarator`.
fn extract_declarator_name(node: Node, source: &str) -> Option<(String, Option<String>)> {
    let declarator = node.child_by_field_name("declarator")?;
    extract_name_from_declarator(declarator, source)
}

fn extract_name_from_declarator(decl: Node, source: &str) -> Option<(String, Option<String>)> {
    match decl.kind() {
        "function_declarator" => {
            let inner = decl.child_by_field_name("declarator")?;
            extract_name_from_declarator(inner, source)
        }
        "qualified_identifier" => {
            let name_node = decl.child_by_field_name("name")?;
            let name = util::node_text(name_node, source).trim().to_string();
            if name.is_empty() {
                return None;
            }
            let qualifier = decl
                .child_by_field_name("scope")
                .map(|s| util::node_text(s, source).trim().to_string())
                .filter(|s| !s.is_empty());
            Some((name, qualifier))
        }
        "identifier" | "destructor_name" | "operator_name" | "field_identifier" => {
            let name = util::node_text(decl, source).trim().to_string();
            if name.is_empty() {
                None
            } else {
                Some((name, None))
            }
        }
        "pointer_declarator" | "reference_declarator" => {
            let inner = decl.named_child(0)?;
            extract_name_from_declarator(inner, source)
        }
        _ => {
            let first = decl.named_child(0)?;
            extract_name_from_declarator(first, source)
        }
    }
}

/// True when a class-member declarator is a method declaration.
///
/// Only an outermost `function_declarator` whose inner declarator is not a
/// `parenthesized_declarator` counts: a function-pointer data member such as
/// `void (*callback)(int)` parses as a `function_declarator` wrapping a
/// `parenthesized_declarator` and must stay a property. `init_declarator`
/// wrappers (`= nullptr` in some positions) are unwrapped first.
fn is_method_declarator(declarator: Node) -> bool {
    let mut decl = declarator;
    while decl.kind() == "init_declarator" {
        let Some(inner) = decl.child_by_field_name("declarator") else {
            return false;
        };
        decl = inner;
    }
    if decl.kind() != "function_declarator" {
        return false;
    }
    let Some(inner) = decl.child_by_field_name("declarator") else {
        return false;
    };
    inner.kind() != "parenthesized_declarator"
}

fn extract_template_params(node: Node, source: &str) -> Option<String> {
    if node.kind() != "template_declaration" {
        return None;
    }
    if let Some(params) = node.child_by_field_name("parameters") {
        return Some(util::node_text(params, source).to_string());
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "template_parameter_list" {
                    return Some(util::node_text(child, source).to_string());
                }
            }
        }
    }
    None
}

fn get_template_inner<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    let mut last = None;
    for child in node.named_children(&mut cursor) {
        if child.kind() != "template_parameter_list" {
            last = Some(child);
        }
    }
    last
}

fn is_virtual(node: Node) -> bool {
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            {
                if matches!(child.kind(), "virtual_function_specifier" | "virtual") {
                    return true;
                }
            }
        }
    }
    false
}

fn is_pure_virtual(node: Node, source: &str) -> bool {
    {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            {
                if child.kind() == "pure_virtual_clause" {
                    return true;
                }
            }
        }
    }
    let text = util::node_text(node, source).trim();
    let text = text.trim_end_matches(';').trim();
    let Some(before_zero) = text.strip_suffix('0') else {
        return false;
    };
    before_zero.trim_end().ends_with('=')
}

fn is_scoped_enum(text: &str) -> bool {
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .collect();
    for pair in words.windows(2) {
        if pair[0] == "enum" && (pair[1] == "class" || pair[1] == "struct") {
            return true;
        }
    }
    false
}

/// Word-boundary search for a keyword token in `text`.
fn contains_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|token| token == word)
}

fn word_before_paren(text: &str, word: &str) -> bool {
    let head = text.split('(').next().unwrap_or(text);
    contains_word(head, word)
}

/// TS regex `/\bconst\s*(?:\{|$)/m`: a `const` tail (const method) before
/// the body opener or end of line.
fn has_const_method_tail(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i + 5 <= bytes.len() {
        if &bytes[i..i + 5] == b"const" {
            let before_ok =
                i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            let mut j = i + 5;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            let after_ok = j >= bytes.len() || bytes[j] == b'{' || bytes[j] == b'\n';
            if before_ok && after_ok {
                return true;
            }
            i += 5;
        } else {
            i += 1;
        }
    }
    false
}

fn strip_include_delims(raw: &str) -> &str {
    raw.strip_prefix(['"', '<'])
        .unwrap_or(raw)
        .strip_suffix(['"', '>'])
        .unwrap_or(raw.strip_prefix(['"', '<']).unwrap_or(raw))
}

/// `using namespace std;` -> `std` (TS regex on the trimmed text).
fn parse_using_namespace(text: &str) -> Option<String> {
    let rest = text.strip_prefix("using")?;
    if !rest.starts_with(|c: char| c.is_whitespace()) {
        return None;
    }
    let rest = rest.trim().strip_prefix("namespace")?;
    if !rest.starts_with(|c: char| c.is_whitespace()) {
        return None;
    }
    let module = rest.trim().trim_end_matches(';').trim();
    if module.is_empty()
        || !module
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == ':')
    {
        return None;
    }
    Some(module.to_string())
}

fn walk_calls(node: Node, source: &str, symbols: &[ExtractedSymbol], calls: &mut Vec<CallSite>) {
    match node.kind() {
        "call_expression" => {
            if let Some(function) = node.child_by_field_name("function") {
                let callee = callee_name(function, source, 0);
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
        "new_expression" => {
            if let Some(constructor) = node.child_by_field_name("constructor") {
                let callee = callee_name(constructor, source, 0);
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
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                walk_calls(child, source, symbols, calls);
            }
        }
    }
}

fn callee_name(node: Node, source: &str, depth: usize) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match node.kind() {
        "identifier" | "field_identifier" | "type_identifier" => {
            let text = util::node_text(node, source).trim();
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        "field_expression" => node
            .child_by_field_name("field")
            .and_then(|f| callee_name(f, source, depth + 1)),
        "qualified_identifier" | "template_function" | "template_type" => node
            .child_by_field_name("name")
            .and_then(|n| callee_name(n, source, depth + 1)),
        "parenthesized_expression" => node
            .named_child(0)
            .and_then(|c| callee_name(c, source, depth + 1)),
        "call_expression" => node
            .child_by_field_name("function")
            .and_then(|f| callee_name(f, source, depth + 1)),
        // destructor_name / operator_name: not plain identifiers.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        CppPlugin.parse("src/main.cpp", src).unwrap()
    }

    fn by_id<'a>(parsed: &'a ParsedFile, id: &str) -> Option<&'a ExtractedSymbol> {
        parsed.symbols.iter().find(|s| s.symbol_id == id)
    }

    #[test]
    fn extracts_namespaces_classes_methods_fields_and_templates() {
        let src = r#"
#include <vector>
#include "widget.h"
#define VERSION 42

namespace mylib {

class Animal {
public:
    virtual void speak() = 0;
    void move() { step(); }
    int age;
private:
    void hide();
    int secret;
};

struct Point {
    double x;
    double y;
};

enum class Color : int {
    Red,
    Green = 2,
    Blue
};

template<typename T>
class Box {
public:
    T value;
    T get() { return compute(); }
};

using StringList = std::vector<std::string>;
constexpr int kMaxItems = 3;

} // namespace mylib

int mylib::Animal::legs = 0;

void mylib::Animal::announce() { speak(); }

int add(int a, int b) { return a + b; }
inline void helper() { add(1, 2); }
"#;
        let parsed = parse(src);
        let ns = by_id(&parsed, "src/main.cpp::mylib#namespace").expect("namespace");
        assert_eq!(ns.kind, "namespace");

        let animal = by_id(&parsed, "src/main.cpp::mylib::Animal#class").expect("Animal");
        assert_eq!(animal.fqn.as_deref(), Some("mylib::Animal"));

        // Pure-virtual declaration and plain declaration become methods.
        let speak = by_id(&parsed, "src/main.cpp::Animal::speak#method").expect("speak");
        assert_eq!(speak.kind, "method");
        assert_eq!(speak.metadata.as_ref().unwrap()["abstract"], true);
        assert_eq!(speak.metadata.as_ref().unwrap()["virtual"], true);
        assert_eq!(speak.metadata.as_ref().unwrap()["access"], "public");
        assert_eq!(speak.metadata.as_ref().unwrap()["declaration"], true);
        assert_eq!(speak.fqn.as_deref(), Some("mylib::Animal::speak"));

        let hide = by_id(&parsed, "src/main.cpp::Animal::hide#method").expect("hide");
        assert_eq!(hide.metadata.as_ref().unwrap()["access"], "private");

        let move_m = by_id(&parsed, "src/main.cpp::Animal::move#method").expect("move");
        assert_eq!(move_m.kind, "method");

        let age = by_id(&parsed, "src/main.cpp::mylib::Animal::age#property").expect("age");
        assert_eq!(age.metadata.as_ref().unwrap()["access"], "public");
        assert_eq!(age.fqn.as_deref(), Some("mylib::Animal::age"));

        let point = by_id(&parsed, "src/main.cpp::mylib::Point#class").expect("Point");
        assert_eq!(point.metadata.as_ref().unwrap()["cppKind"], "struct");

        let color = by_id(&parsed, "src/main.cpp::mylib::Color#enum").expect("Color");
        assert_eq!(color.signature.as_deref(), Some("enum class Color"));
        assert_eq!(color.metadata.as_ref().unwrap()["scoped"], true);
        let green = by_id(&parsed, "src/main.cpp::mylib::Color::Green#enum_case").expect("Green");
        assert_eq!(green.metadata.as_ref().unwrap()["value"], "2");

        let bx = by_id(&parsed, "src/main.cpp::mylib::Box#class").expect("Box template");
        assert_eq!(
            bx.signature.as_deref(),
            Some("template <typename T> class Box")
        );
        assert!(by_id(&parsed, "src/main.cpp::Box::get#method").is_some());

        assert!(by_id(&parsed, "src/main.cpp::mylib::StringList#type").is_some());
        let kmax = by_id(&parsed, "src/main.cpp::mylib::kMaxItems#constant").expect("kMaxItems");
        assert_eq!(kmax.metadata.as_ref().unwrap()["constexpr"], true);

        let version = by_id(&parsed, "src/main.cpp::VERSION#constant").expect("VERSION");
        assert_eq!(version.metadata.as_ref().unwrap()["macro"], true);

        // Out-of-line method: TS qualifier algorithm (scope::name text).
        let announce =
            by_id(&parsed, "src/main.cpp::mylib::Animal::announce#method").expect("announce");
        assert_eq!(announce.kind, "method");
        assert_eq!(announce.metadata.as_ref().unwrap()["outOfLine"], true);

        let add = by_id(&parsed, "src/main.cpp::add#function").expect("add");
        assert_eq!(add.kind, "function");
        let helper = by_id(&parsed, "src/main.cpp::helper#function").expect("helper");
        assert_eq!(helper.metadata.as_ref().unwrap()["inline"], true);

        // Calls: helper -> add, Animal::announce -> speak, move -> step.
        assert!(parsed.calls.iter().any(|c| c.callee == "add"));
        assert!(parsed.calls.iter().any(|c| c.callee == "speak"));
        assert!(parsed.calls.iter().any(|c| c.callee == "step"));

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["vector", "widget.h"]);
    }

    #[test]
    fn extracts_includes_behind_guards_and_using_namespace() {
        let src = r#"
#ifndef APP_HPP
#define APP_HPP
#include "always.hpp"
#if defined(WINDOWS)
#include "win.hpp"
#elifdef POSIX
#include "posix.hpp"
#else
#include "fallback.hpp"
#endif
#endif
using namespace std;
"#;
        let parsed = parse(src);
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(
            specs,
            vec!["always.hpp", "win.hpp", "posix.hpp", "fallback.hpp", "std"]
        );
    }

    #[test]
    fn function_pointer_fields_stay_properties() {
        let src = r#"
class Callbacks {
public:
    void (*callback)(int);
    void (*cb)(int) = nullptr;
    template<class T> static T value;
    virtual void speak() = 0;
    void draw();
    void move() { step(); }
};
"#;
        let parsed = parse(src);
        let callback =
            by_id(&parsed, "src/main.cpp::Callbacks::callback#property").expect("callback");
        assert_eq!(callback.metadata.as_ref().unwrap()["type"], "void");
        assert!(
            by_id(&parsed, "src/main.cpp::Callbacks::callback#method").is_none(),
            "function pointer field must not be a method"
        );
        let cb = by_id(&parsed, "src/main.cpp::Callbacks::cb#property").expect("cb");
        assert_eq!(cb.metadata.as_ref().unwrap()["type"], "void");
        assert!(by_id(&parsed, "src/main.cpp::Callbacks::cb#method").is_none());

        let value = by_id(&parsed, "src/main.cpp::Callbacks::value#property").expect("value");
        assert_eq!(value.metadata.as_ref().unwrap()["template"], "<class T>");
        assert_eq!(value.metadata.as_ref().unwrap()["static"], true);
        assert!(by_id(&parsed, "src/main.cpp::Callbacks::value#method").is_none());

        // Real method declarations still become methods.
        assert!(by_id(&parsed, "src/main.cpp::Callbacks::speak#method").is_some());
        assert!(by_id(&parsed, "src/main.cpp::Callbacks::draw#method").is_some());
        let mv = by_id(&parsed, "src/main.cpp::Callbacks::move#method").expect("move");
        assert_eq!(mv.metadata.as_ref().unwrap()["access"], "public");
    }

    #[test]
    fn extern_c_single_and_braced_declarations() {
        let src = r#"
extern "C" int exported() { return 1; }
extern "C" { int inside() { return 2; } }
extern "C" int declared();
"#;
        let parsed = parse(src);
        assert!(by_id(&parsed, "src/main.cpp::exported#function").is_some());
        assert!(by_id(&parsed, "src/main.cpp::inside#function").is_some());
        // A non-constexpr declaration is skipped (TS parity).
        assert!(by_id(&parsed, "src/main.cpp::declared#function").is_none());
    }

    #[test]
    fn forward_declarations_do_not_duplicate_definition_ids() {
        let src = r#"
struct Point;
struct Point {
    int x;
};
enum class Color;
enum class Color {
    Red
};
"#;
        let parsed = parse(src);
        let points: Vec<&ExtractedSymbol> = parsed
            .symbols
            .iter()
            .filter(|s| s.symbol_id == "src/main.cpp::Point#class")
            .collect();
        assert_eq!(points.len(), 1, "single Point class symbol");
        let point_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/main.cpp::Point#class")
            .unwrap();
        let x = by_id(&parsed, "src/main.cpp::Point::x#property").expect("x field");
        assert_eq!(x.parent_index, Some(point_idx));

        let colors: Vec<&ExtractedSymbol> = parsed
            .symbols
            .iter()
            .filter(|s| s.symbol_id == "src/main.cpp::Color#enum")
            .collect();
        assert_eq!(colors.len(), 1, "single Color enum symbol");
        let color_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/main.cpp::Color#enum")
            .unwrap();
        let red = by_id(&parsed, "src/main.cpp::Color::Red#enum_case").expect("Red");
        assert_eq!(red.parent_index, Some(color_idx));
    }

    #[test]
    fn handles_broken_syntax_without_panicking() {
        let parsed = parse("class Broken {\n void foo( {\n }\n};\n");
        let _ = parsed;
    }
}
