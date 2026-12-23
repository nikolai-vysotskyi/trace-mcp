// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! TypeScript / JavaScript / TSX / JSX language plugin (tree-sitter).
//!
//! Mirrors the symbol conventions of
//! `src/indexer/plugins/language/typescript/index.ts`:
//! - top-level id: `path::Name#kind`
//! - class method id: `path::ClassName::method#method`
//! - kinds: class, function, method, interface, type, enum, namespace, variable

use std::collections::HashSet;
use std::sync::OnceLock;

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

use crate::util;
use crate::LanguagePlugin;

const LANGS: &[Language] = &[
    Language::TypeScript,
    Language::JavaScript,
    Language::Tsx,
    Language::Jsx,
];

const FUNCTION_KINDS: &[&str] = &["function", "method"];

/// Tree-sitter plugin for TypeScript, JavaScript, TSX and JSX.
pub struct TypeScriptPlugin;

impl LanguagePlugin for TypeScriptPlugin {
    fn name(&self) -> &'static str {
        "typescript"
    }

    fn languages(&self) -> &'static [Language] {
        LANGS
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language = util::language_from_path(path).unwrap_or(Language::TypeScript);
        let ctx = match language {
            Language::TypeScript => {
                TS_CTX.get_or_init(|| build_ctx(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()))
            }
            Language::Tsx => {
                TSX_CTX.get_or_init(|| build_ctx(tree_sitter_typescript::LANGUAGE_TSX.into()))
            }
            Language::JavaScript | Language::Jsx => {
                JS_CTX.get_or_init(|| build_ctx(tree_sitter_javascript::LANGUAGE.into()))
            }
            other => {
                return Err(TraceError::InvalidInput(format!(
                    "typescript plugin cannot parse {other}"
                )))
            }
        };

        let tree = util::parse_tree(ctx.language.clone(), source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();
        let symbol_cap = (source.len() / 256).clamp(2, 64);
        let import_cap = (source.len() / 512).min(16);
        let mut extractor = Extractor {
            path,
            source,
            ctx,
            has_decorators: source.contains('@'),
            symbols: Vec::with_capacity(symbol_cap),
            imports: Vec::with_capacity(import_cap),
        };
        extractor.visit_children(root, None);
        let symbols = extractor.symbols;
        let mut imports = extractor.imports;
        let call_cap = if source.len() >= 512 {
            (source.len() / 128 - 1).min(128)
        } else {
            0
        };
        let mut calls: Vec<CallSite> = Vec::with_capacity(call_cap);
        let mut dynamic_imports = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let mut symbol_index: Option<util::EnclosingSymbolIndex> = None;
        let kinds = &ctx.kinds;

        // Single pre-order pass for call sites, static imports and dynamic
        // imports (static imports first, then dynamic, matching the previous
        // multi-pass output order).
        let mut cursor = root.walk();
        util::walk_named_plain(root, &mut cursor, |node| {
            let kind = node.kind_id();
            if kind == kinds.call_expression {
                if let Some(function) = node.child_by_field_id(ctx.fields.function) {
                    let function_kind = function.kind_id();
                    let callee = callee_name(function, source, 0, ctx);
                    let line = node.start_position().row as i64 + 1;
                    util::push_call_lazy(
                        &mut calls,
                        &mut symbol_index,
                        &symbols,
                        FUNCTION_KINDS,
                        node.start_byte(),
                        line,
                        callee,
                    );
                    // WP-B3 TS extra: dynamic `import('./x')` and CommonJS
                    // `require('./x')`, de-duplicated among themselves.
                    let is_require = function_kind == kinds.identifier
                        && util::node_text(function, source).trim() == "require";
                    let is_dynamic_import = function_kind == kinds.import;
                    if (is_require || is_dynamic_import)
                        && !is_in_type_position(node, &ctx.type_position)
                    {
                        if let Some(arguments) = node.child_by_field_id(ctx.fields.arguments) {
                            if let Some(first) = arguments.named_child(0) {
                                let first_kind = first.kind_id();
                                if first_kind == kinds.string || first_kind == kinds.template_string
                                {
                                    let raw =
                                        util::strip_quotes_str(util::node_text(first, source));
                                    if !raw.is_empty() && !raw.contains("${") && seen.insert(raw) {
                                        dynamic_imports.push(ImportRef {
                                            specifier: raw.to_string(),
                                            line,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            } else if kind == kinds.new_expression {
                if let Some(constructor) = node.child_by_field_id(ctx.fields.constructor) {
                    let callee = callee_name(constructor, source, 0, ctx);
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
            } else if kind == kinds.jsx_opening_element || kind == kinds.jsx_self_closing_element {
                if let Some(name_node) = node.child_by_field_id(ctx.fields.name) {
                    let callee = jsx_callee_name(name_node, source, ctx);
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
            } else if kind == kinds.import_statement || kind == kinds.export_statement {
                if let Some(source_node) = node.child_by_field_id(ctx.fields.source) {
                    let specifier = util::strip_quotes_str(util::node_text(source_node, source));
                    if !specifier.is_empty() {
                        imports.push(ImportRef {
                            specifier: specifier.to_string(),
                            line: node.start_position().row as i64 + 1,
                        });
                    }
                }
            }
        });
        imports.extend(dynamic_imports);

        Ok(ParsedFile {
            symbols,
            calls,
            imports,
        })
    }
}

#[derive(Clone, Copy)]
struct FieldIds {
    name: u16,
    body: u16,
    value: u16,
    source: u16,
    function: u16,
    arguments: u16,
    constructor: u16,
    property: u16,
    object: u16,
}

impl FieldIds {
    fn new(language: &TsLanguage) -> Self {
        Self {
            name: util::field_id(language, "name"),
            body: util::field_id(language, "body"),
            value: util::field_id(language, "value"),
            source: util::field_id(language, "source"),
            function: util::field_id(language, "function"),
            arguments: util::field_id(language, "arguments"),
            constructor: util::field_id(language, "constructor"),
            property: util::field_id(language, "property"),
            object: util::field_id(language, "object"),
        }
    }
}

/// Precomputed node-kind ids for one TS/JS grammar. Comparing numeric kind ids
/// avoids resolving + UTF-8 validating the kind name on every visited node.
#[derive(Clone, Copy)]
struct KindIds {
    export_statement: u16,
    function_declaration: u16,
    generator_function_declaration: u16,
    class_declaration: u16,
    abstract_class_declaration: u16,
    method_definition: u16,
    interface_declaration: u16,
    type_alias_declaration: u16,
    enum_declaration: u16,
    internal_module: u16,
    lexical_declaration: u16,
    variable_declaration: u16,
    function_expression: u16,
    generator_function: u16,
    class: u16,
    decorator: u16,
    variable_declarator: u16,
    identifier: u16,
    property_identifier: u16,
    private_property_identifier: u16,
    arrow_function: u16,
    function: u16,
    call_expression: u16,
    new_expression: u16,
    jsx_opening_element: u16,
    jsx_self_closing_element: u16,
    import_statement: u16,
    import: u16,
    string: u16,
    template_string: u16,
    member_expression: u16,
    non_null_expression: u16,
    parenthesized_expression: u16,
    jsx_namespace_name: u16,
    statement_block: u16,
}

struct LangCtx {
    language: TsLanguage,
    fields: FieldIds,
    kinds: KindIds,
    /// Indexed by node kind id: true for type-context ancestor kinds.
    type_position: Vec<bool>,
}

static TS_CTX: OnceLock<LangCtx> = OnceLock::new();
static TSX_CTX: OnceLock<LangCtx> = OnceLock::new();
static JS_CTX: OnceLock<LangCtx> = OnceLock::new();

fn build_ctx(language: TsLanguage) -> LangCtx {
    let fields = FieldIds::new(&language);
    let id = |name: &str| language.id_for_node_kind(name, true);
    let kinds = KindIds {
        export_statement: id("export_statement"),
        function_declaration: id("function_declaration"),
        generator_function_declaration: id("generator_function_declaration"),
        class_declaration: id("class_declaration"),
        abstract_class_declaration: id("abstract_class_declaration"),
        method_definition: id("method_definition"),
        interface_declaration: id("interface_declaration"),
        type_alias_declaration: id("type_alias_declaration"),
        enum_declaration: id("enum_declaration"),
        internal_module: id("internal_module"),
        lexical_declaration: id("lexical_declaration"),
        variable_declaration: id("variable_declaration"),
        function_expression: id("function_expression"),
        generator_function: id("generator_function"),
        class: id("class"),
        decorator: id("decorator"),
        variable_declarator: id("variable_declarator"),
        identifier: id("identifier"),
        property_identifier: id("property_identifier"),
        private_property_identifier: id("private_property_identifier"),
        arrow_function: id("arrow_function"),
        function: id("function"),
        call_expression: id("call_expression"),
        new_expression: id("new_expression"),
        jsx_opening_element: id("jsx_opening_element"),
        jsx_self_closing_element: id("jsx_self_closing_element"),
        import_statement: id("import_statement"),
        import: id("import"),
        string: id("string"),
        template_string: id("template_string"),
        member_expression: id("member_expression"),
        non_null_expression: id("non_null_expression"),
        parenthesized_expression: id("parenthesized_expression"),
        jsx_namespace_name: id("jsx_namespace_name"),
        statement_block: id("statement_block"),
    };
    const TYPE_POSITION_NODES: &[&str] = &[
        "type_annotation",
        "opting_type_annotation",
        "asserts_annotation",
        "type_alias_declaration",
        "type_parameter",
        "type_parameters",
        "type_arguments",
        "type_query",
        "predefined_type",
        "generic_type",
        "function_type",
        "constructor_type",
        "tuple_type",
        "array_type",
        "object_type",
        "union_type",
        "intersection_type",
        "parenthesized_type",
        "conditional_type",
        "infer_type",
        "index_type_query",
        "lookup_type",
        "mapped_type_clause",
        "template_literal_type",
        "template_type",
        "literal_type",
        "existential_type",
        "import_type",
        "readonly_type",
        "nested_type_identifier",
    ];
    let count = language.node_kind_count();
    let mut type_position = vec![false; count];
    for (kind_id, is_type) in type_position.iter_mut().enumerate() {
        if let Some(name) = language.node_kind_for_id(kind_id as u16) {
            if name.ends_with("_type")
                || name.starts_with("type_")
                || TYPE_POSITION_NODES.contains(&name)
            {
                *is_type = true;
            }
        }
    }
    LangCtx {
        language,
        fields,
        kinds,
        type_position,
    }
}

#[derive(Clone)]
struct ParentCtx {
    index: usize,
    name: String,
    fqn: String,
    is_class: bool,
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    ctx: &'a LangCtx,
    has_decorators: bool,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
}

impl<'a> Extractor<'a> {
    fn visit_children(&mut self, node: Node<'a>, parent: Option<&ParentCtx>) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.visit(child, parent, node);
        }
    }

    fn visit(&mut self, node: Node<'a>, parent: Option<&ParentCtx>, parent_node: Node<'a>) {
        let kind = node.kind_id();
        let kinds = &self.ctx.kinds;
        if kind == kinds.export_statement {
            // `export default function () {}` / `export default class {}`
            // parse as `value: (function_expression | class)` with no
            // declaration name; expose them as kind function/class named
            // `default`.
            if let Some(value) = node.child_by_field_id(self.ctx.fields.value) {
                let value_kind = value.kind_id();
                if value_kind == kinds.function_expression || value_kind == kinds.generator_function
                {
                    self.add_default_export(value, "function");
                } else if value_kind == kinds.class {
                    if let Some(ctx) = self.add_default_export(value, "class") {
                        if let Some(body) = value.child_by_field_id(self.ctx.fields.body) {
                            self.visit_children(body, Some(&ctx));
                        }
                    }
                }
            }
            self.visit_children(node, parent);
        } else if kind == kinds.function_declaration || kind == kinds.generator_function_declaration
        {
            self.add_symbol(node, "function", parent, Some(parent_node), false);
        } else if kind == kinds.class_declaration || kind == kinds.abstract_class_declaration {
            if let Some(ctx) = self.add_symbol(node, "class", parent, Some(parent_node), true) {
                if let Some(body) = node.child_by_field_id(self.ctx.fields.body) {
                    self.visit_children(body, Some(&ctx));
                }
            }
        } else if kind == kinds.method_definition {
            // Only class/interface members carry a parent context.
            if parent.is_some() {
                self.add_member(node, "method", parent, parent_node);
            }
        } else if kind == kinds.interface_declaration {
            // Interface and abstract-class member signatures (method_signature,
            // abstract_method_signature, property_signature) are intentionally
            // not emitted: the TS plugin keeps interfaces as a single symbol
            // and the WP-C outline contract (`wp_c_get_outline_auth.json`)
            // pins that behavior. Revisit with a coordinated snapshot change.
            self.add_symbol(node, "interface", parent, Some(parent_node), false);
        } else if kind == kinds.type_alias_declaration {
            self.add_symbol(node, "type", parent, Some(parent_node), false);
        } else if kind == kinds.enum_declaration {
            self.add_symbol(node, "enum", parent, Some(parent_node), false);
        } else if kind == kinds.internal_module {
            if let Some(ctx) = self.add_symbol(node, "namespace", parent, Some(parent_node), true) {
                let body = node
                    .child_by_field_id(self.ctx.fields.body)
                    .or_else(|| find_child_of_kind(node, kinds.statement_block));
                if let Some(body) = body {
                    self.visit_children(body, Some(&ctx));
                }
            }
        } else if kind == kinds.lexical_declaration || kind == kinds.variable_declaration {
            self.add_variable_declaration(node, parent, parent_node);
        }
    }

    fn add_symbol(
        &mut self,
        node: Node<'a>,
        kind: &str,
        parent: Option<&ParentCtx>,
        parent_node: Option<Node<'a>>,
        need_ctx: bool,
    ) -> Option<ParentCtx> {
        let name = util::declaration_name_by_id(node, self.ctx.fields.name, self.source)?;
        let symbol_id = match parent {
            Some(p) if p.is_class => util::member_symbol_id(self.path, &p.name, name, kind),
            _ => util::symbol_id(self.path, name, kind),
        };
        let fqn = match parent {
            Some(p) if !p.fqn.is_empty() => util::join_fqn(Some(&p.fqn), name, "."),
            _ => name.to_string(),
        };
        let signature = util::header_signature(node, self.source, 240);
        let decorators = if self.has_decorators {
            decorators_of(node, self.source, parent_node, self.ctx)
        } else {
            Vec::new()
        };
        let exported = parent_node
            .map(|p| p.kind_id() == self.ctx.kinds.export_statement)
            .unwrap_or(false);
        let metadata = if exported || !decorators.is_empty() {
            util::metadata_object(exported.then_some(true), &decorators, None)
        } else {
            None
        };
        let idx = self.symbols.len();
        let (symbol_fqn, ctx_fqn) = if need_ctx {
            (Some(fqn.clone()), Some(fqn))
        } else {
            (Some(fqn), None)
        };
        self.symbols.push(ExtractedSymbol {
            symbol_id,
            name: name.to_string(),
            kind: kind.to_string(),
            fqn: symbol_fqn,
            parent_index: parent.map(|p| p.index),
            signature,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            line_start: node.start_position().row as i64 + 1,
            line_end: node.end_position().row as i64 + 1,
            metadata,
        });
        if need_ctx {
            Some(ParentCtx {
                index: idx,
                name: name.to_string(),
                fqn: ctx_fqn.expect("ctx fqn present"),
                is_class: kind == "class",
            })
        } else {
            None
        }
    }

    fn add_default_export(&mut self, node: Node<'a>, kind: &str) -> Option<ParentCtx> {
        let name = "default";
        let symbol_id = util::symbol_id(self.path, name, kind);
        let fqn = "default".to_string();
        let signature = util::header_signature(node, self.source, 240);
        let metadata = util::metadata_object(Some(true), &[], None);
        let idx = self.symbols.len();
        self.symbols.push(ExtractedSymbol {
            symbol_id,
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
        Some(ParentCtx {
            index: idx,
            name: name.to_string(),
            fqn,
            is_class: kind == "class",
        })
    }

    fn add_member(
        &mut self,
        node: Node<'a>,
        kind: &str,
        parent: Option<&ParentCtx>,
        parent_node: Node<'a>,
    ) {
        let Some(p) = parent else { return };
        let Some(name) = util::declaration_name_by_id(node, self.ctx.fields.name, self.source)
        else {
            return;
        };
        let symbol_id = util::member_symbol_id(self.path, &p.name, name, kind);
        let fqn = if p.fqn.is_empty() {
            name.to_string()
        } else {
            util::join_fqn(Some(&p.fqn), name, ".")
        };
        let signature = util::header_signature(node, self.source, 240);
        let decorators = if self.has_decorators {
            decorators_of(node, self.source, Some(parent_node), self.ctx)
        } else {
            Vec::new()
        };
        let metadata = if decorators.is_empty() {
            None
        } else {
            util::metadata_object(None, &decorators, None)
        };
        self.symbols.push(ExtractedSymbol {
            symbol_id,
            name: name.to_string(),
            kind: kind.to_string(),
            fqn: Some(fqn),
            parent_index: Some(p.index),
            signature,
            byte_start: node.start_byte(),
            byte_end: node.end_byte(),
            line_start: node.start_position().row as i64 + 1,
            line_end: node.end_position().row as i64 + 1,
            metadata,
        });
    }

    fn add_variable_declaration(
        &mut self,
        node: Node<'a>,
        parent: Option<&ParentCtx>,
        parent_node: Node<'a>,
    ) {
        let kinds = &self.ctx.kinds;
        let exported = parent_node.kind_id() == kinds.export_statement;
        let mut cursor = node.walk();
        for declarator in node.named_children(&mut cursor) {
            if declarator.kind_id() != kinds.variable_declarator {
                continue;
            }
            let Some(name_node) = declarator.child_by_field_id(self.ctx.fields.name) else {
                continue;
            };
            if name_node.kind_id() != kinds.identifier {
                continue;
            }
            let name = util::node_text(name_node, self.source).trim();
            if name.is_empty() || name == "__proto__" {
                continue;
            }
            let value_node = declarator.child_by_field_id(self.ctx.fields.value);
            let value_kind = value_node.map(|v| v.kind_id());
            let kind = match value_kind {
                Some(k)
                    if k == kinds.arrow_function
                        || k == kinds.function_expression
                        || k == kinds.function
                        || k == kinds.generator_function =>
                {
                    "function"
                }
                Some(k) if k == kinds.class => "class",
                _ => "variable",
            };
            let fqn = match parent {
                Some(p) if !p.fqn.is_empty() => util::join_fqn(Some(&p.fqn), name, "."),
                _ => name.to_string(),
            };
            let symbol_id = util::symbol_id(self.path, name, kind);
            let signature = util::header_signature(node, self.source, 240);
            let class_body = value_node.and_then(|v| {
                if v.kind_id() == kinds.class {
                    v.child_by_field_id(self.ctx.fields.body)
                } else {
                    None
                }
            });
            let (symbol_fqn, ctx_fqn) = if class_body.is_some() {
                (Some(fqn.clone()), Some(fqn))
            } else {
                (Some(fqn), None)
            };
            let idx = self.symbols.len();
            let metadata = if exported {
                util::metadata_object(Some(true), &[], None)
            } else {
                None
            };
            self.symbols.push(ExtractedSymbol {
                symbol_id,
                name: name.to_string(),
                kind: kind.to_string(),
                fqn: symbol_fqn,
                parent_index: parent.map(|p| p.index),
                signature,
                byte_start: node.start_byte(),
                byte_end: node.end_byte(),
                line_start: node.start_position().row as i64 + 1,
                line_end: node.end_position().row as i64 + 1,
                metadata,
            });

            // `const Foo = class { bar() {} }`: emit `Foo#class` and extract
            // its methods with the new class as parent (mirrors TS
            // `extractVariable`).
            if let Some(body) = class_body {
                let ctx = ParentCtx {
                    index: idx,
                    name: name.to_string(),
                    fqn: ctx_fqn.expect("ctx fqn present"),
                    is_class: true,
                };
                self.visit_children(body, Some(&ctx));
            }
        }
    }
}

/// Port of the TS helpers' `isInTypePosition`: true when an ancestor (within
/// 12 levels) is a type-context node, e.g. the call inside
/// `type T = import('./x').Foo` is a type query, not a runtime import.
fn is_in_type_position(node: Node, type_position: &[bool]) -> bool {
    let mut current = node.parent();
    for _ in 0..12 {
        let Some(parent) = current else { return false };
        if type_position
            .get(parent.kind_id() as usize)
            .copied()
            .unwrap_or(false)
        {
            return true;
        }
        current = parent.parent();
    }
    false
}

fn find_child_of_kind<'tree>(node: Node<'tree>, kind_id: u16) -> Option<Node<'tree>> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|child| child.kind_id() == kind_id);
    found
}

fn decorators_of(
    node: Node,
    source: &str,
    parent_node: Option<Node>,
    ctx: &LangCtx,
) -> Vec<String> {
    // Decorators can be: direct children (non-exported class), children of the
    // wrapping `export_statement`, or preceding siblings on the method's
    // `class_body` (tree-sitter-typescript attaches `@Get()` there).
    let mut nodes: Vec<Node> = Vec::new();
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if child.kind_id() == ctx.kinds.decorator {
                nodes.push(child);
            }
        }
    }
    if let Some(parent) = parent_node {
        if parent.kind_id() == ctx.kinds.export_statement {
            let mut cursor = parent.walk();
            for child in parent.named_children(&mut cursor) {
                if child.kind_id() == ctx.kinds.decorator {
                    nodes.push(child);
                }
            }
        }
    }
    let mut prev_nodes: Vec<Node> = Vec::new();
    let mut prev = node.prev_named_sibling();
    while let Some(sibling) = prev {
        if sibling.kind_id() == ctx.kinds.decorator {
            prev_nodes.push(sibling);
            prev = sibling.prev_named_sibling();
        } else {
            break;
        }
    }
    prev_nodes.reverse();
    nodes.extend(prev_nodes);
    if nodes.is_empty() {
        return Vec::new();
    }
    nodes.sort_by_key(|n| n.start_byte());
    nodes.dedup_by_key(|n| n.start_byte());

    let mut out = Vec::new();
    for child in nodes {
        let raw = util::node_text(child, source).trim();
        let name = raw
            .trim_start_matches('@')
            .split('(')
            .next()
            .unwrap_or("")
            .trim();
        if !name.is_empty() {
            out.push(name.to_string());
        }
    }
    out
}

/// Best-effort callee name: `foo()` → `foo`, `obj.bar()` → `bar`,
/// `(expr).baz()` / `a?.b()` unwrap to the final property identifier.
fn callee_name<'a>(
    node: Node<'a>,
    source: &'a str,
    depth: usize,
    ctx: &LangCtx,
) -> Option<&'a str> {
    if depth > 4 {
        return None;
    }
    let kind = node.kind_id();
    let kinds = &ctx.kinds;
    if kind == kinds.identifier
        || kind == kinds.property_identifier
        || kind == kinds.private_property_identifier
    {
        let text = util::node_text(node, source).trim();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    } else if kind == kinds.member_expression {
        node.child_by_field_id(ctx.fields.property)
            .and_then(|p| callee_name(p, source, depth + 1, ctx))
    } else if kind == kinds.non_null_expression || kind == kinds.parenthesized_expression {
        node.named_child(0)
            .and_then(|c| callee_name(c, source, depth + 1, ctx))
    } else if kind == kinds.call_expression {
        node.child_by_field_id(ctx.fields.function)
            .and_then(|f| callee_name(f, source, depth + 1, ctx))
    } else {
        None
    }
}

/// Component name for a JSX element: `<Button>` -> `Button`,
/// `<Foo.Bar>` -> `Bar`. Lowercase/native tags yield `None`.
fn jsx_callee_name<'a>(node: Node<'a>, source: &'a str, ctx: &LangCtx) -> Option<&'a str> {
    fn starts_uppercase(text: &str) -> bool {
        text.chars().next().is_some_and(|c| c.is_uppercase())
    }
    let kind = node.kind_id();
    let kinds = &ctx.kinds;
    if kind == kinds.identifier {
        let text = util::node_text(node, source).trim();
        if starts_uppercase(text) {
            Some(text)
        } else {
            None
        }
    } else if kind == kinds.member_expression {
        let object = node.child_by_field_id(ctx.fields.object)?;
        if !starts_uppercase(util::node_text(object, source).trim()) {
            return None;
        }
        let property = node.child_by_field_id(ctx.fields.property)?;
        let text = util::node_text(property, source).trim();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    } else if kind == kinds.jsx_namespace_name {
        let text = util::node_text(node, source).trim();
        if !starts_uppercase(text) {
            return None;
        }
        let last = text.rsplit(':').next().unwrap_or(text);
        if last.is_empty() {
            None
        } else {
            Some(last)
        }
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        TypeScriptPlugin.parse("src/auth.ts", src).unwrap()
    }

    #[test]
    fn extracts_ts_symbols_with_expected_ids_and_kinds() {
        let src = r#"
export interface User {
  id: string;
}

export type UserId = string;

export enum Role {
  Admin = 'admin',
  Member = 'member',
}

@Injectable()
export class AuthService extends BaseService implements TokenSource {
  private cache = new Map<string, string>();

  async login(email: string, password: string): Promise<User> {
    const token = await this.signToken(email);
    return this.verify(token);
  }
}

export function formatEmail(email: string): string {
  return email.trim().toLowerCase();
}

export const signToken = async (email: string): Promise<string> => email;
export const MAX_ATTEMPTS = 5;

export default function () {}
"#;
        let parsed = parse(src);
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let class = by_id("src/auth.ts::AuthService#class").expect("class");
        assert_eq!(class.kind, "class");
        assert_eq!(class.fqn.as_deref(), Some("AuthService"));
        assert_eq!(class.metadata.as_ref().unwrap()["exported"], true);
        assert_eq!(
            class.metadata.as_ref().unwrap()["decorators"][0],
            "Injectable"
        );

        let method = by_id("src/auth.ts::AuthService::login#method").expect("method");
        assert_eq!(method.kind, "method");
        assert_eq!(method.fqn.as_deref(), Some("AuthService.login"));
        let class_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/auth.ts::AuthService#class")
            .unwrap();
        assert_eq!(method.parent_index, Some(class_idx));

        let func = by_id("src/auth.ts::formatEmail#function").expect("function");
        assert_eq!(func.fqn.as_deref(), Some("formatEmail"));

        assert!(by_id("src/auth.ts::User#interface").is_some());
        assert!(by_id("src/auth.ts::UserId#type").is_some());
        assert!(by_id("src/auth.ts::Role#enum").is_some());
        assert!(by_id("src/auth.ts::signToken#function").is_some());
        assert!(by_id("src/auth.ts::MAX_ATTEMPTS#variable").is_some());
        assert!(by_id("src/auth.ts::default#function").is_some());

        // Calls inside `login` are attributed to the method symbol.
        let login_calls: Vec<&str> = parsed
            .calls
            .iter()
            .filter(|c| {
                c.caller_index
                    == Some(
                        parsed
                            .symbols
                            .iter()
                            .position(|s| s.symbol_id == "src/auth.ts::AuthService::login#method")
                            .unwrap(),
                    )
            })
            .map(|c| c.callee.as_str())
            .collect();
        assert!(
            login_calls.contains(&"signToken"),
            "calls: {:?}",
            parsed.calls
        );
        assert!(login_calls.contains(&"verify"), "calls: {:?}", parsed.calls);
    }

    #[test]
    fn extracts_methods_from_class_expressions() {
        let src = "export const Widget = class {\n  render() { return this.mount(); }\n  mount() {}\n};\n";
        let parsed = TypeScriptPlugin.parse("src/widget.ts", src).unwrap();
        let class_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/widget.ts::Widget#class")
            .expect("Widget class");
        let render = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "src/widget.ts::Widget::render#method")
            .expect("render method");
        assert_eq!(render.parent_index, Some(class_idx));
        assert_eq!(render.fqn.as_deref(), Some("Widget.render"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/widget.ts::Widget::mount#method"));
    }

    #[test]
    fn extracts_imports() {
        let src = "import { foo } from './foo';\nimport type { Bar } from '../bar';\nexport { x } from './re-export';\n";
        let parsed = parse(src);
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["./foo", "../bar", "./re-export"]);
    }

    #[test]
    fn parses_tsx_and_javascript() {
        let tsx = "<Button onClick={() => go()} disabled>Hi</Button>;\nexport function App() { return <Button />; }\n";
        let file = TypeScriptPlugin.parse("src/App.tsx", tsx).unwrap();
        assert!(file.symbols.iter().any(|s| s.name == "App"));

        let js = "function greet(name) { return format(name); }\nconst helper = (x) => x + 1;\n";
        let file = TypeScriptPlugin.parse("src/greet.js", js).unwrap();
        assert!(file
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/greet.js::greet#function"));
        assert!(file
            .symbols
            .iter()
            .any(|s| s.symbol_id == "src/greet.js::helper#function"));
        assert!(file.calls.iter().any(|c| c.callee == "format"));
    }

    #[test]
    fn emits_jsx_component_calls_and_dynamic_imports_without_interface_members() {
        // WP-B3 TS extras.
        let src = r#"
export interface Service {
  start(): void;
  stop(): void;
  name: string;
}

export abstract class Base {
  abstract run(): number;
  concrete() { return helper(); }
}

export function App() {
  return <div><Button label="x" /><Foo.Bar /></div>;
}

const lazy = import('./lazy');
const cjs = require('./cjs');
const lazyAgain = import('./lazy');
type T = import('./types').Foo;
"#;
        let parsed = TypeScriptPlugin.parse("src/App.tsx", src).unwrap();
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        // Interface/abstract member signatures stay unemitted, matching the
        // TS plugin and the pinned WP-C outline contract.
        assert!(by_id("src/App.tsx::Service#interface").is_some());
        assert!(by_id("src/App.tsx::Service::start#method").is_none());
        assert!(by_id("src/App.tsx::Service::name#property").is_none());
        assert!(by_id("src/App.tsx::Base#class").is_some());
        assert!(by_id("src/App.tsx::Base::run#method").is_none());
        assert!(by_id("src/App.tsx::Base::concrete#method").is_some());

        // JSX component calls attributed to App; `<div>` ignored.
        let app_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/App.tsx::App#function")
            .unwrap();
        let app_calls: Vec<&str> = parsed
            .calls
            .iter()
            .filter(|c| c.caller_index == Some(app_idx))
            .map(|c| c.callee.as_str())
            .collect();
        assert!(app_calls.contains(&"Button"), "calls: {app_calls:?}");
        assert!(app_calls.contains(&"Bar"), "calls: {app_calls:?}");
        assert!(!app_calls.contains(&"div"), "calls: {app_calls:?}");

        // Dynamic import/require collected once; the type-position
        // `import('./types')` is excluded.
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["./lazy", "./cjs"], "imports: {specs:?}");
    }
}
