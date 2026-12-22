// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Python language plugin (tree-sitter-python).
//!
//! Mirrors `src/indexer/plugins/language/python/{index,helpers,version-features}.ts`:
//! - top-level functions/classes, class methods, class/instance attributes,
//!   module variables/constants, PEP 695 type aliases, nested definitions and
//!   the synthetic `<module>` symbol for module-level call sites
//! - decorators, visibility, docstrings, `__all__` export marking,
//!   `if __name__ == "__main__"` entry-point marking, `__slots__`, metaclass,
//!   typing/inheritance detection flags and `minPythonVersion`
//! - Python call-site extraction (bare/attribute/self/super calls, inferred
//!   receiver types, `getattr`, dict dispatch) stored in symbol metadata and
//!   projected into `ParsedFile.calls`
//! - import statements (plain, relative, wildcard) as `ParsedFile.imports`;
//!   `TYPE_CHECKING` and `try/except ImportError` imports are included too
//! - `filePathToModule`, duplicate symbol-id `:L<line>` disambiguation, and the
//!   Python source version feature map

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use tree_sitter::{Language as TsLanguage, Node, Parser};

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};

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

const LANGS: &[Language] = &[Language::Python];

/// Tree-sitter plugin for Python (`.py`, `.pyi`).
pub struct PythonPlugin;

impl LanguagePlugin for PythonPlugin {
    fn name(&self) -> &'static str {
        "python"
    }

    fn languages(&self) -> &'static [Language] {
        LANGS
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_python::LANGUAGE.into();
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .map_err(|e| TraceError::Parse(format!("set_language: {e}")))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;
        let root = tree.root_node();
        let module_path = file_path_to_module(path);

        let mut symbols = Vec::new();
        walk_top_level(root, path, source, &module_path, &mut symbols);

        // Disambiguate duplicate symbolIds (valid in Python: redefinition).
        disambiguate_symbol_ids(&mut symbols);

        // ── Mark exported symbols (top-level only) ──────────────────
        let all_list = extract_all_list(root, source);
        let exported_names: Option<HashSet<String>> = all_list
            .as_ref()
            .map(|names| names.iter().cloned().collect());
        for sym in symbols.iter_mut() {
            if sym.parent_index.is_some() {
                continue;
            }
            let is_exported = match &exported_names {
                Some(names) => names.contains(&sym.name),
                None => detect_visibility(&sym.name) == "public",
            };
            if is_exported {
                ensure_metadata_map(sym).insert("exported".into(), Value::Bool(true));
            }
        }

        // ── if __name__ == "__main__" entry points ─────────────────
        let name_main_callees = extract_name_main_callees(root, source);
        if !name_main_callees.is_empty() {
            let callee_set: HashSet<String> = name_main_callees.into_iter().collect();
            for sym in symbols.iter_mut() {
                if sym.parent_index.is_some() {
                    continue;
                }
                if callee_set.contains(&sym.name) {
                    ensure_metadata_map(sym).insert("is_entry_point".into(), json!("name_main"));
                }
            }
        }

        // ── Module-level call sites → synthetic `<module>` symbol ──
        let module_calls = extract_call_sites(root, source);
        if !module_calls.is_empty() {
            let mut meta = Map::new();
            meta.insert("synthetic".into(), Value::Bool(true));
            meta.insert("callSites".into(), call_sites_to_json(&module_calls));
            let mut sym = ExtractedSymbol::new(
                path,
                "<module>",
                "function",
                Some(make_fqn(&[&module_path, "<module>"])),
                None,
                Some(format!("module {path}")),
                root.start_byte(),
                root.end_byte(),
                1,
                root.end_position().row as i64 + 1,
            );
            sym.metadata = Some(Value::Object(meta));
            symbols.push(sym);
        }

        let imports = collect_imports(root, source);
        let calls = calls_from_metadata(&symbols);

        // File-level metadata (__all__, module docstring, isPackageInit) is
        // not representable in the scaffold's ParsedFile contract yet.
        let _ = (&all_list, &module_path);

        Ok(ParsedFile {
            symbols,
            calls,
            imports,
        })
    }
}

// ─── Small helpers ───────────────────────────────────────────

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

fn finalize_meta(meta: Map<String, Value>) -> Option<Value> {
    if meta.is_empty() {
        None
    } else {
        Some(Value::Object(meta))
    }
}

fn ensure_metadata_map(sym: &mut ExtractedSymbol) -> &mut Map<String, Value> {
    if !matches!(sym.metadata, Some(Value::Object(_))) {
        sym.metadata = Some(Value::Object(Map::new()));
    }
    match sym.metadata.as_mut() {
        Some(Value::Object(map)) => map,
        _ => unreachable!("metadata was just set to an object"),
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

fn first_line_trimmed(node: Node, source: &str) -> String {
    util::node_text(node, source)
        .split('\n')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

fn extract_signature(node: Node, source: &str) -> String {
    let first_line = first_line_trimmed(node, source);
    if let Some(idx) = first_line.rfind(':') {
        if idx > 0 {
            return first_line[..idx].trim().to_string();
        }
    }
    first_line
}

fn truncate_chars(input: &str, max: usize) -> String {
    input.chars().take(max).collect()
}

fn starts_upper(text: &str) -> bool {
    text.chars()
        .next()
        .map(|c| c.is_ascii_uppercase())
        .unwrap_or(false)
}

fn detect_visibility(name: &str) -> &'static str {
    if name.starts_with("__") && name.ends_with("__") && name.chars().count() > 4 {
        "dunder"
    } else if name.starts_with("__") && !name.ends_with("__") {
        "mangled"
    } else if name.starts_with('_') && !name.starts_with("__") {
        "private"
    } else {
        "public"
    }
}

/// Mirrors `/^[A-Z][A-Z0-9_]{2,}$/`.
fn is_all_caps(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    rest.len() >= 2
        && rest
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
}

fn has_special_decorator(decorators: &[String], name: &str) -> bool {
    decorators
        .iter()
        .any(|d| d == name || d.ends_with(&format!(".{name}")))
}

fn is_wrapper_type(name: &str) -> bool {
    matches!(
        name,
        "Optional" | "List" | "Set" | "Dict" | "Tuple" | "Type" | "Sequence" | "Iterable"
    )
}

/// `src/foo/bar.py` → `src.foo.bar` (`__init__.py` → `src.foo`).
fn file_path_to_module(file_path: &str) -> String {
    let mut module = file_path.replace('\\', "/");
    if let Some(stripped) = module.strip_suffix(".pyi") {
        module = stripped.to_string();
    } else if let Some(stripped) = module.strip_suffix(".py") {
        module = stripped.to_string();
    }
    if let Some(stripped) = module.strip_suffix("/__init__") {
        module = stripped.to_string();
    }
    module.replace('/', ".")
}

fn disambiguate_symbol_ids(symbols: &mut [ExtractedSymbol]) {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for sym in symbols.iter() {
        *counts.entry(sym.symbol_id.clone()).or_insert(0) += 1;
    }
    for sym in symbols.iter_mut() {
        if counts.get(&sym.symbol_id).copied().unwrap_or(0) > 1 {
            sym.symbol_id = format!("{}:L{}", sym.symbol_id, sym.line_start);
        }
    }
}

// ─── Top-level walk / extraction ─────────────────────────────

fn walk_top_level(
    root: Node,
    path: &str,
    source: &str,
    module_path: &str,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    for node in named_children(root) {
        match node.kind() {
            "function_definition" => {
                extract_function(node, &[], None, path, source, module_path, symbols)
            }
            "class_definition" => {
                extract_class(node, &[], None, path, source, module_path, symbols)
            }
            "decorated_definition" => extract_decorated(node, path, source, module_path, symbols),
            "expression_statement" => {
                extract_module_variable(node, path, source, module_path, symbols)
            }
            "type_alias_statement" => {
                if let Some(sym) = extract_type_alias(node, path, source, module_path) {
                    symbols.push(sym);
                }
            }
            _ => {}
        }
    }
}

fn extract_decorated(
    node: Node,
    path: &str,
    source: &str,
    module_path: &str,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let decorators = extract_decorators(node, source);
    for child in named_children(node) {
        if child.kind() == "function_definition" {
            extract_function(
                child,
                &decorators,
                Some(node),
                path,
                source,
                module_path,
                symbols,
            );
            return;
        }
        if child.kind() == "class_definition" {
            extract_class(
                child,
                &decorators,
                Some(node),
                path,
                source,
                module_path,
                symbols,
            );
            return;
        }
    }
}

fn extract_decorators(node: Node, source: &str) -> Vec<String> {
    let mut decorators = Vec::new();
    for child in named_children(node) {
        if child.kind() != "decorator" {
            continue;
        }
        let Some(expr) = child.named_child(0) else {
            continue;
        };
        match expr.kind() {
            "identifier" => decorators.push(util::node_text(expr, source).to_string()),
            "call" => {
                if let Some(function) = expr.child_by_field_name("function") {
                    decorators.push(util::node_text(function, source).to_string());
                }
            }
            _ => decorators.push(util::node_text(expr, source).to_string()),
        }
    }
    decorators
}

fn first_identifier<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    if node.kind() == "identifier" {
        return Some(node);
    }
    for child in named_children(node) {
        if let Some(found) = first_identifier(child) {
            return Some(found);
        }
    }
    None
}

fn extract_type_params(node: Node, source: &str) -> Option<Vec<String>> {
    let type_params = node.child_by_field_name("type_parameters")?;
    let mut params = Vec::new();
    for child in named_children(type_params) {
        if let Some(name) = child.child_by_field_name("name") {
            params.push(util::node_text(name, source).to_string());
        } else if child.kind() == "identifier" {
            params.push(util::node_text(child, source).to_string());
        } else if let Some(identifier) = first_identifier(child) {
            params.push(util::node_text(identifier, source).to_string());
        }
    }
    if params.is_empty() {
        None
    } else {
        Some(params)
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_function(
    node: Node,
    decorators: &[String],
    range_node: Option<Node>,
    path: &str,
    source: &str,
    module_path: &str,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let Some(name) = get_node_name(node, source) else {
        return;
    };
    let name = name.to_string();
    let effective_node = range_node.unwrap_or(node);

    let mut meta = Map::new();
    let async_flag = util::node_text(node, source)
        .trim_start()
        .starts_with("async");
    if async_flag {
        meta.insert("async".into(), Value::Bool(true));
    }
    if !decorators.is_empty() {
        meta.insert("decorators".into(), json!(decorators));
    }
    if has_special_decorator(decorators, "override") {
        meta.insert("override".into(), Value::Bool(true));
    }
    if has_special_decorator(decorators, "overload") {
        meta.insert("overload".into(), Value::Bool(true));
    }
    if let Some(type_params) = extract_type_params(node, source) {
        meta.insert("typeParams".into(), json!(type_params));
    }
    let visibility = detect_visibility(&name);
    if visibility != "public" {
        meta.insert("visibility".into(), json!(visibility));
    }
    if let Some(doc) = extract_docstring(node, source) {
        meta.insert("docstring".into(), json!(doc));
    }
    let node_types = collect_node_types(effective_node);
    if let Some(version) = detect_min_python_version(&node_types) {
        meta.insert("minPythonVersion".into(), json!(version));
    }
    if let Some(body) = node.child_by_field_name("body") {
        let call_sites = extract_call_sites(body, source);
        if !call_sites.is_empty() {
            meta.insert("callSites".into(), call_sites_to_json(&call_sites));
        }
    }
    let type_refs = collect_function_type_refs(node, source);
    if !type_refs.is_empty() {
        meta.insert("typeRefs".into(), json!(type_refs));
    }

    let idx = symbols.len();
    let mut sym = ExtractedSymbol::new(
        path,
        name.as_str(),
        "function",
        Some(make_fqn(&[module_path, &name])),
        None,
        Some(extract_signature(node, source)),
        effective_node.start_byte(),
        effective_node.end_byte(),
        effective_node.start_position().row as i64 + 1,
        effective_node.end_position().row as i64 + 1,
    );
    sym.symbol_id = make_symbol_id(path, &name, "function");
    sym.metadata = finalize_meta(meta);
    symbols.push(sym);

    if let Some(body) = node.child_by_field_name("body") {
        let nested = extract_nested_definitions(body, path, source, &name, idx, module_path);
        symbols.extend(nested);
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_class(
    node: Node,
    decorators: &[String],
    range_node: Option<Node>,
    path: &str,
    source: &str,
    module_path: &str,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let Some(name) = get_node_name(node, source) else {
        return;
    };
    let name = name.to_string();
    let effective_node = range_node.unwrap_or(node);
    let bases = extract_class_bases(node, source);
    let type_params = extract_type_params(node, source);

    let mut meta = build_class_metadata(
        node,
        effective_node,
        &bases,
        decorators,
        type_params.as_deref(),
        &name,
        source,
    );

    let body = node.child_by_field_name("body");
    if let Some(body) = body {
        if let Some(slots) = extract_slots(body, source) {
            meta.insert("slots".into(), json!(slots));
        }
        let class_calls = extract_call_sites(body, source);
        if !class_calls.is_empty() {
            meta.insert("callSites".into(), call_sites_to_json(&class_calls));
        }
    }

    let class_index = symbols.len();
    let mut sym = ExtractedSymbol::new(
        path,
        name.as_str(),
        "class",
        Some(make_fqn(&[module_path, &name])),
        None,
        Some(extract_signature(node, source)),
        effective_node.start_byte(),
        effective_node.end_byte(),
        effective_node.start_position().row as i64 + 1,
        effective_node.end_position().row as i64 + 1,
    );
    sym.symbol_id = make_symbol_id(path, &name, "class");
    sym.metadata = finalize_meta(meta);
    symbols.push(sym);

    if let Some(body) = body {
        process_class_methods(body, path, source, module_path, &name, class_index, symbols);
        extract_class_attribute_symbols(
            body,
            path,
            source,
            module_path,
            &name,
            class_index,
            symbols,
        );
        append_instance_attributes(body, path, source, module_path, &name, class_index, symbols);
        append_nested_classes(body, path, source, module_path, &name, class_index, symbols);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_class_metadata(
    node: Node,
    effective_node: Node,
    bases: &[String],
    decorators: &[String],
    type_params: Option<&[String]>,
    name: &str,
    source: &str,
) -> Map<String, Value> {
    let mut meta = Map::new();
    if !decorators.is_empty() {
        meta.insert("decorators".into(), json!(decorators));
    }
    if !bases.is_empty() {
        meta.insert("bases".into(), json!(bases));
    }
    if let Some(type_params) = type_params {
        meta.insert("typeParams".into(), json!(type_params));
    }
    let visibility = detect_visibility(name);
    if visibility != "public" {
        meta.insert("visibility".into(), json!(visibility));
    }
    if let Some(doc) = extract_docstring(node, source) {
        meta.insert("docstring".into(), json!(doc));
    }
    if let Some(metaclass) = extract_metaclass(node, source) {
        meta.insert("metaclass".into(), json!(metaclass));
    }
    let node_types = collect_node_types(effective_node);
    if let Some(version) = detect_min_python_version(&node_types) {
        meta.insert("minPythonVersion".into(), json!(version));
    }
    if decorators
        .iter()
        .any(|d| d == "dataclass" || d == "dataclasses.dataclass")
    {
        meta.insert("dataclass".into(), Value::Bool(true));
    }
    if bases
        .iter()
        .any(|b| b == "BaseModel" || b.ends_with(".BaseModel"))
    {
        meta.insert("pydantic".into(), Value::Bool(true));
    }
    if bases
        .iter()
        .any(|b| b == "Protocol" || b.ends_with(".Protocol"))
    {
        meta.insert("protocol".into(), Value::Bool(true));
    }
    if bases
        .iter()
        .any(|b| b == "ABC" || b == "ABCMeta" || b.ends_with(".ABC"))
    {
        meta.insert("abstract".into(), Value::Bool(true));
    }
    if bases
        .iter()
        .any(|b| b == "Enum" || b == "IntEnum" || b == "StrEnum" || b.ends_with(".Enum"))
    {
        meta.insert("enum".into(), Value::Bool(true));
    }
    if bases
        .iter()
        .any(|b| b == "NamedTuple" || b == "typing.NamedTuple")
    {
        meta.insert("namedTuple".into(), Value::Bool(true));
    }
    if bases
        .iter()
        .any(|b| b == "TypedDict" || b == "typing.TypedDict" || b == "typing_extensions.TypedDict")
    {
        meta.insert("typedDict".into(), Value::Bool(true));
    }
    if bases.iter().any(|b| is_generic_base(b)) {
        meta.insert("generic".into(), Value::Bool(true));
    }
    let class_type_refs = collect_class_type_refs(node, source);
    if !class_type_refs.is_empty() {
        meta.insert("typeRefs".into(), json!(class_type_refs));
    }
    meta
}

fn is_generic_base(base: &str) -> bool {
    let b = base.strip_prefix("typing.").unwrap_or(base);
    if b == "Generic" {
        return true;
    }
    if let Some(rest) = b.strip_prefix("Generic[") {
        if let Some(inner) = rest.strip_suffix(']') {
            return !inner.is_empty();
        }
    }
    false
}

fn extract_type_alias(
    node: Node,
    path: &str,
    source: &str,
    module_path: &str,
) -> Option<ExtractedSymbol> {
    let name = if let Some(name_node) = node.child_by_field_name("name") {
        util::node_text(name_node, source).to_string()
    } else {
        let left = node.child_by_field_name("left")?;
        let text = util::node_text(left, source).trim();
        if let Some(bracket) = text.find('[') {
            text[..bracket].trim().to_string()
        } else {
            text.to_string()
        }
    };
    if name.is_empty() {
        return None;
    }
    let mut sym = ExtractedSymbol::new(
        path,
        name.as_str(),
        "type",
        Some(make_fqn(&[module_path, &name])),
        None,
        Some(first_line_trimmed(node, source)),
        node.start_byte(),
        node.end_byte(),
        node.start_position().row as i64 + 1,
        node.end_position().row as i64 + 1,
    );
    sym.symbol_id = make_symbol_id(path, &name, "type");
    sym.metadata = Some(json!({ "minPythonVersion": "3.12" }));
    Some(sym)
}

#[allow(clippy::too_many_arguments)]
fn extract_module_variable(
    node: Node,
    path: &str,
    source: &str,
    module_path: &str,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let Some(expr) = node.named_child(0) else {
        return;
    };
    if expr.kind() != "assignment" {
        return;
    }
    let Some(left) = expr.child_by_field_name("left") else {
        return;
    };
    if left.kind() == "identifier" {
        let name = util::node_text(left, source);
        if name == "__all__" {
            return;
        }
        let kind = if is_all_caps(name) {
            "constant"
        } else {
            "variable"
        };
        let mut meta = Map::new();
        let visibility = detect_visibility(name);
        if visibility != "public" {
            meta.insert("visibility".into(), json!(visibility));
        }
        let signature = truncate_chars(&first_line_trimmed(node, source), 80);
        let mut sym = ExtractedSymbol::new(
            path,
            name,
            kind,
            Some(make_fqn(&[module_path, name])),
            None,
            Some(signature),
            node.start_byte(),
            node.end_byte(),
            node.start_position().row as i64 + 1,
            node.end_position().row as i64 + 1,
        );
        sym.symbol_id = make_symbol_id(path, name, kind);
        sym.metadata = finalize_meta(meta);
        symbols.push(sym);
    }
    if left.kind() == "pattern_list" {
        for id in named_children(left) {
            if id.kind() != "identifier" {
                continue;
            }
            let name = util::node_text(id, source);
            let kind = if is_all_caps(name) {
                "constant"
            } else {
                "variable"
            };
            let mut meta = Map::new();
            let visibility = detect_visibility(name);
            if visibility != "public" {
                meta.insert("visibility".into(), json!(visibility));
            }
            let mut sym = ExtractedSymbol::new(
                path,
                name,
                kind,
                Some(make_fqn(&[module_path, name])),
                None,
                None,
                node.start_byte(),
                node.end_byte(),
                node.start_position().row as i64 + 1,
                node.end_position().row as i64 + 1,
            );
            sym.symbol_id = make_symbol_id(path, name, kind);
            sym.metadata = finalize_meta(meta);
            symbols.push(sym);
        }
    }
}

fn extract_nested_definitions(
    body: Node,
    path: &str,
    source: &str,
    parent_name: &str,
    parent_index: usize,
    module_path: &str,
) -> Vec<ExtractedSymbol> {
    let mut out = Vec::new();
    for child in named_children(body) {
        let mut decorators = Vec::new();
        let def_node = if child.kind() == "decorated_definition" {
            decorators = extract_decorators(child, source);
            named_children(child)
                .into_iter()
                .find(|c| matches!(c.kind(), "function_definition" | "class_definition"))
                .unwrap_or(child)
        } else {
            child
        };
        let range_node = if child.kind() == "decorated_definition" {
            child
        } else {
            def_node
        };
        match def_node.kind() {
            "function_definition" => {
                let Some(name) = get_node_name(def_node, source) else {
                    continue;
                };
                let mut meta = Map::new();
                if !decorators.is_empty() {
                    meta.insert("decorators".into(), json!(decorators));
                }
                if util::node_text(def_node, source)
                    .trim_start()
                    .starts_with("async")
                {
                    meta.insert("async".into(), Value::Bool(true));
                }
                meta.insert("nested".into(), Value::Bool(true));
                let mut sym = ExtractedSymbol::new(
                    path,
                    name,
                    "function",
                    Some(make_fqn(&[module_path, parent_name, name])),
                    Some(parent_index),
                    None,
                    range_node.start_byte(),
                    range_node.end_byte(),
                    range_node.start_position().row as i64 + 1,
                    range_node.end_position().row as i64 + 1,
                );
                sym.symbol_id = make_member_symbol_id(path, parent_name, name, "function");
                sym.metadata = Some(Value::Object(meta));
                out.push(sym);
            }
            "class_definition" => {
                let Some(name) = get_node_name(def_node, source) else {
                    continue;
                };
                let mut meta = Map::new();
                if !decorators.is_empty() {
                    meta.insert("decorators".into(), json!(decorators));
                }
                let bases = extract_class_bases(def_node, source);
                if !bases.is_empty() {
                    meta.insert("bases".into(), json!(bases));
                }
                meta.insert("nested".into(), Value::Bool(true));
                let mut sym = ExtractedSymbol::new(
                    path,
                    name,
                    "class",
                    Some(make_fqn(&[module_path, parent_name, name])),
                    Some(parent_index),
                    None,
                    range_node.start_byte(),
                    range_node.end_byte(),
                    range_node.start_position().row as i64 + 1,
                    range_node.end_position().row as i64 + 1,
                );
                sym.symbol_id = make_member_symbol_id(path, parent_name, name, "class");
                sym.metadata = Some(Value::Object(meta));
                out.push(sym);
            }
            _ => {}
        }
    }
    out
}

// ─── Class members ───────────────────────────────────────────

fn find_method_node<'tree>(
    body: Node<'tree>,
    method_name: &str,
    source: &str,
) -> Option<Node<'tree>> {
    for child in named_children(body) {
        if child.kind() == "function_definition"
            && get_node_name(child, source) == Some(method_name)
        {
            return Some(child);
        }
        if child.kind() == "decorated_definition" {
            if let Some(inner) = named_children(child)
                .into_iter()
                .find(|c| c.kind() == "function_definition")
            {
                if get_node_name(inner, source) == Some(method_name) {
                    return Some(inner);
                }
            }
        }
    }
    None
}

fn find_init_method<'tree>(body: Node<'tree>, source: &str) -> Option<Node<'tree>> {
    for child in named_children(body) {
        if child.kind() == "function_definition" && get_node_name(child, source) == Some("__init__")
        {
            return Some(child);
        }
        if child.kind() == "decorated_definition" {
            if let Some(inner) = named_children(child)
                .into_iter()
                .find(|c| c.kind() == "function_definition")
            {
                if get_node_name(inner, source) == Some("__init__") {
                    return Some(inner);
                }
            }
        }
    }
    None
}

fn detect_property_grouping(decorator: &str) -> Option<(String, String)> {
    let idx = decorator.rfind('.')?;
    let prefix = &decorator[..idx];
    let suffix = &decorator[idx + 1..];
    if prefix.is_empty() {
        return None;
    }
    if suffix == "setter" || suffix == "deleter" {
        Some((prefix.to_string(), suffix.to_string()))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn process_class_methods(
    body: Node,
    path: &str,
    source: &str,
    module_path: &str,
    class_name: &str,
    class_index: usize,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    for child in named_children(body) {
        let (func_node, decorators, is_decorated) = if child.kind() == "function_definition" {
            (child, Vec::new(), false)
        } else if child.kind() == "decorated_definition" {
            let decorators = extract_decorators(child, source);
            match named_children(child)
                .into_iter()
                .find(|c| c.kind() == "function_definition")
            {
                Some(func) => (func, decorators, true),
                None => continue,
            }
        } else {
            continue;
        };
        let Some(name) = get_node_name(func_node, source) else {
            continue;
        };
        let name = name.to_string();

        let async_flag = util::node_text(func_node, source)
            .trim_start()
            .starts_with("async")
            || named_children(func_node)
                .into_iter()
                .any(|c| c.kind() == "async");

        let mut meta = Map::new();
        if async_flag {
            meta.insert("async".into(), Value::Bool(true));
        }
        if !decorators.is_empty() {
            meta.insert("decorators".into(), json!(decorators));
        }
        if decorators.iter().any(|d| d == "staticmethod") {
            meta.insert("static".into(), Value::Bool(true));
        }
        if decorators.iter().any(|d| d == "classmethod") {
            meta.insert("classmethod".into(), Value::Bool(true));
        }
        if decorators.iter().any(|d| d == "property") {
            meta.insert("property".into(), Value::Bool(true));
        }
        if decorators.iter().any(|d| d == "abstractmethod") {
            meta.insert("abstract".into(), Value::Bool(true));
        }
        if has_special_decorator(&decorators, "override") {
            meta.insert("override".into(), Value::Bool(true));
        }
        if has_special_decorator(&decorators, "overload") {
            meta.insert("overload".into(), Value::Bool(true));
        }
        if let Some(type_params) = extract_type_params(func_node, source) {
            meta.insert("typeParams".into(), json!(type_params));
            meta.insert("minPythonVersion".into(), json!("3.12"));
        }

        let range_node = if is_decorated { child } else { func_node };
        let visibility = detect_visibility(&name);
        if visibility != "public" {
            meta.insert("visibility".into(), json!(visibility));
        }
        if let Some(method_node) = find_method_node(body, &name, source) {
            if let Some(doc) = extract_docstring(method_node, source) {
                meta.insert("docstring".into(), json!(doc));
            }
            if let Some(method_body) = method_node.child_by_field_name("body") {
                let call_sites = extract_call_sites(method_body, source);
                if !call_sites.is_empty() {
                    meta.insert("callSites".into(), call_sites_to_json(&call_sites));
                }
            }
        }
        for decorator in &decorators {
            if let Some((property_name, accessor)) = detect_property_grouping(decorator) {
                meta.insert("propertyAccessor".into(), json!(accessor));
                meta.insert("propertyName".into(), json!(property_name));
                break;
            }
        }

        let mut sym = ExtractedSymbol::new(
            path,
            name.as_str(),
            "method",
            Some(make_fqn(&[module_path, class_name, &name])),
            Some(class_index),
            Some(extract_signature(func_node, source)),
            range_node.start_byte(),
            range_node.end_byte(),
            range_node.start_position().row as i64 + 1,
            range_node.end_position().row as i64 + 1,
        );
        sym.symbol_id = make_member_symbol_id(path, class_name, &name, "method");
        sym.metadata = finalize_meta(meta);
        symbols.push(sym);
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_class_attribute_symbols(
    body: Node,
    path: &str,
    source: &str,
    module_path: &str,
    class_name: &str,
    class_index: usize,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    // Plain assignments (and annotated assignments exposed as `assignment`).
    for child in named_children(body) {
        if child.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = child.named_child(0) else {
            continue;
        };
        if expr.kind() == "assignment" {
            let Some(left) = expr.child_by_field_name("left") else {
                continue;
            };
            if left.kind() == "identifier" {
                let name = util::node_text(left, source);
                push_class_attribute(
                    symbols,
                    path,
                    source,
                    module_path,
                    class_name,
                    class_index,
                    name,
                    child,
                );
            }
        }
    }
    // Annotated-only attributes wrapped in a `type` node.
    for child in named_children(body) {
        if child.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = child.named_child(0) else {
            continue;
        };
        if expr.kind() != "type" {
            continue;
        }
        let Some(inner) = expr.named_child(0) else {
            continue;
        };
        if inner.kind() != "identifier" {
            continue;
        }
        let name = util::node_text(inner, source);
        let exists = symbols
            .iter()
            .any(|s| s.parent_index == Some(class_index) && s.name == name);
        if exists {
            continue;
        }
        push_class_attribute(
            symbols,
            path,
            source,
            module_path,
            class_name,
            class_index,
            name,
            child,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn push_class_attribute(
    symbols: &mut Vec<ExtractedSymbol>,
    path: &str,
    _source: &str,
    module_path: &str,
    class_name: &str,
    class_index: usize,
    name: &str,
    statement_node: Node,
) {
    let kind = if is_all_caps(name) {
        "constant"
    } else {
        "property"
    };
    let mut meta = Map::new();
    let visibility = detect_visibility(name);
    if visibility != "public" {
        meta.insert("visibility".into(), json!(visibility));
    }
    let mut sym = ExtractedSymbol::new(
        path,
        name,
        kind,
        Some(make_fqn(&[module_path, class_name, name])),
        Some(class_index),
        None,
        statement_node.start_byte(),
        statement_node.end_byte(),
        statement_node.start_position().row as i64 + 1,
        statement_node.end_position().row as i64 + 1,
    );
    sym.symbol_id = make_member_symbol_id(path, class_name, name, kind);
    sym.metadata = finalize_meta(meta);
    symbols.push(sym);
}

struct AttrRecord {
    name: String,
    start: usize,
    end: usize,
    line_start: i64,
    line_end: i64,
}

fn walk_self_assignments(
    node: Node,
    source: &str,
    seen: &mut HashSet<String>,
    out: &mut Vec<AttrRecord>,
) {
    for child in named_children(node) {
        if child.kind() == "expression_statement" {
            if let Some(expr) = child.named_child(0) {
                if expr.kind() == "assignment" {
                    if let Some(left) = expr.child_by_field_name("left") {
                        if left.kind() == "attribute" {
                            if let Some(obj) = left.child_by_field_name("object") {
                                if util::node_text(obj, source) == "self" {
                                    if let Some(attr) = left.child_by_field_name("attribute") {
                                        let name = util::node_text(attr, source);
                                        if !name.is_empty() && seen.insert(name.to_string()) {
                                            out.push(AttrRecord {
                                                name: name.to_string(),
                                                start: child.start_byte(),
                                                end: child.end_byte(),
                                                line_start: child.start_position().row as i64 + 1,
                                                line_end: child.end_position().row as i64 + 1,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if matches!(
            child.kind(),
            "if_statement"
                | "for_statement"
                | "while_statement"
                | "try_statement"
                | "with_statement"
                | "block"
        ) {
            walk_self_assignments(child, source, seen, out);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_instance_attributes(
    body: Node,
    path: &str,
    source: &str,
    module_path: &str,
    class_name: &str,
    class_index: usize,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let Some(init_method) = find_init_method(body, source) else {
        return;
    };
    let Some(init_body) = init_method.child_by_field_name("body") else {
        return;
    };
    let mut seen = HashSet::new();
    let mut attrs = Vec::new();
    walk_self_assignments(init_body, source, &mut seen, &mut attrs);
    for attr in attrs {
        let exists = symbols
            .iter()
            .any(|s| s.parent_index == Some(class_index) && s.name == attr.name);
        if exists {
            continue;
        }
        let mut meta = Map::new();
        let visibility = detect_visibility(&attr.name);
        if visibility != "public" {
            meta.insert("visibility".into(), json!(visibility));
        }
        let mut sym = ExtractedSymbol::new(
            path,
            attr.name.as_str(),
            "property",
            Some(make_fqn(&[module_path, class_name, &attr.name])),
            Some(class_index),
            None,
            attr.start,
            attr.end,
            attr.line_start,
            attr.line_end,
        );
        sym.symbol_id = make_member_symbol_id(path, class_name, &attr.name, "property");
        sym.metadata = finalize_meta(meta);
        symbols.push(sym);
    }
}

#[allow(clippy::too_many_arguments)]
fn append_nested_classes(
    body: Node,
    path: &str,
    source: &str,
    module_path: &str,
    class_name: &str,
    class_index: usize,
    symbols: &mut Vec<ExtractedSymbol>,
) {
    let nested =
        extract_nested_definitions(body, path, source, class_name, class_index, module_path);
    for sym in nested {
        if sym.kind == "class" {
            symbols.push(sym);
        }
    }
}

fn extract_class_bases(node: Node, source: &str) -> Vec<String> {
    let mut bases = Vec::new();
    let Some(superclasses) = node.child_by_field_name("superclasses") else {
        return bases;
    };
    for child in named_children(superclasses) {
        match child.kind() {
            "identifier" | "attribute" => {
                bases.push(util::node_text(child, source).to_string());
            }
            "call" => {
                if let Some(function) = child.child_by_field_name("function") {
                    bases.push(util::node_text(function, source).to_string());
                }
            }
            _ => {}
        }
    }
    bases
}

fn extract_metaclass(node: Node, source: &str) -> Option<String> {
    let superclasses = node.child_by_field_name("superclasses")?;
    for child in named_children(superclasses) {
        if child.kind() != "keyword_argument" {
            continue;
        }
        let key = child.child_by_field_name("name")?;
        if util::node_text(key, source) == "metaclass" {
            let value = child.child_by_field_name("value")?;
            return Some(util::node_text(value, source).to_string());
        }
    }
    None
}

fn extract_slots(body: Node, source: &str) -> Option<Vec<String>> {
    for child in named_children(body) {
        if child.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = child.named_child(0) else {
            continue;
        };
        if expr.kind() != "assignment" {
            continue;
        }
        let Some(left) = expr.child_by_field_name("left") else {
            continue;
        };
        if util::node_text(left, source) != "__slots__" {
            continue;
        }
        let Some(right) = expr.child_by_field_name("right") else {
            continue;
        };
        if matches!(right.kind(), "tuple" | "list" | "set") {
            let mut names = Vec::new();
            for item in named_children(right) {
                if item.kind() != "string" {
                    continue;
                }
                let value = strip_outer_quotes(util::node_text(item, source));
                if !value.is_empty() {
                    names.push(value);
                }
            }
            return if names.is_empty() { None } else { Some(names) };
        }
    }
    None
}

fn extract_docstring(node: Node, source: &str) -> Option<String> {
    let body = node.child_by_field_name("body").unwrap_or(node);
    let first_child = body.named_child(0)?;
    if first_child.kind() != "expression_statement" {
        return None;
    }
    let expr = first_child.named_child(0)?;
    if !matches!(expr.kind(), "string" | "concatenated_string") {
        return None;
    }
    let raw = util::node_text(expr, source);
    let stripped = if raw.starts_with("\"\"\"") || raw.starts_with("'''") {
        if raw.len() >= 6 {
            raw[3..raw.len() - 3].to_string()
        } else {
            String::new()
        }
    } else if raw.starts_with('"') || raw.starts_with('\'') {
        if raw.len() >= 2 {
            raw[1..raw.len() - 1].to_string()
        } else {
            String::new()
        }
    } else {
        raw.to_string()
    };
    let first_para = stripped.split("\n\n").next().unwrap_or("");
    let mut collapsed = String::new();
    let mut in_ws = false;
    for ch in first_para.chars() {
        if ch.is_whitespace() {
            if !collapsed.is_empty() && !in_ws {
                collapsed.push(' ');
            }
            in_ws = true;
        } else {
            collapsed.push(ch);
            in_ws = false;
        }
    }
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_chars(trimmed, 200))
    }
}

fn strip_outer_quotes(raw: &str) -> String {
    if raw.len() >= 2 && (raw.starts_with('"') || raw.starts_with('\'')) {
        raw[1..raw.len() - 1].to_string()
    } else {
        raw.to_string()
    }
}

fn extract_all_list(root: Node, source: &str) -> Option<Vec<String>> {
    for node in named_children(root) {
        if node.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = node.named_child(0) else {
            continue;
        };
        if expr.kind() != "assignment" {
            continue;
        }
        let Some(left) = expr.child_by_field_name("left") else {
            continue;
        };
        if util::node_text(left, source) != "__all__" {
            continue;
        }
        let Some(right) = expr.child_by_field_name("right") else {
            continue;
        };
        if matches!(right.kind(), "list" | "tuple") {
            let mut names = Vec::new();
            for child in named_children(right) {
                if child.kind() == "string" {
                    let value = strip_outer_quotes(util::node_text(child, source));
                    if !value.is_empty() {
                        names.push(value);
                    }
                }
            }
            return if names.is_empty() { None } else { Some(names) };
        }
    }
    None
}

// ─── __name__ == "__main__" detection ───────────────────────

fn extract_name_main_callees(root: Node, source: &str) -> Vec<String> {
    let mut callees = Vec::new();
    for node in named_children(root) {
        if node.kind() != "if_statement" {
            continue;
        }
        let Some(condition) = node.child_by_field_name("condition") else {
            continue;
        };
        if !is_name_main_condition(condition, source) {
            continue;
        }
        let Some(body) = node.child_by_field_name("consequence") else {
            continue;
        };
        collect_callee_names(body, source, &mut callees);
    }
    callees
}

fn is_name_main_condition(node: Node, source: &str) -> bool {
    if node.kind() != "comparison_operator" {
        return false;
    }
    let text = util::node_text(node, source);
    text.contains("__name__") && (text.contains("\"__main__\"") || text.contains("'__main__'"))
}

fn collect_callee_names(node: Node, source: &str, out: &mut Vec<String>) {
    for child in named_children(node) {
        match child.kind() {
            "expression_statement" => collect_callee_names(child, source, out),
            "call" => {
                if let Some(function) = child.child_by_field_name("function") {
                    if function.kind() == "identifier" {
                        out.push(util::node_text(function, source).to_string());
                    }
                    if let Some(args) = child.child_by_field_name("arguments") {
                        collect_callee_names(args, source, out);
                    }
                }
            }
            "function_definition" | "class_definition" => {}
            _ => collect_callee_names(child, source, out),
        }
    }
}

// ─── Imports ─────────────────────────────────────────────────

fn collect_imports(root: Node, source: &str) -> Vec<ImportRef> {
    let mut imports = Vec::new();
    for node in named_children(root) {
        match node.kind() {
            "import_statement" | "import_from_statement" => {
                collect_import_statement(node, source, &mut imports)
            }
            "if_statement" => {
                if let Some(condition) = node.child_by_field_name("condition") {
                    let text = util::node_text(condition, source);
                    if text == "TYPE_CHECKING" || text.ends_with(".TYPE_CHECKING") {
                        if let Some(body) = node.child_by_field_name("consequence") {
                            for child in named_children(body) {
                                if matches!(
                                    child.kind(),
                                    "import_from_statement" | "import_statement"
                                ) {
                                    collect_import_statement(child, source, &mut imports);
                                }
                            }
                        }
                    }
                }
            }
            "try_statement" => {
                let is_import_guard = named_children(node).into_iter().any(|child| {
                    child.kind() == "except_clause" && {
                        let text = util::node_text(child, source);
                        text.contains("ImportError") || text.contains("ModuleNotFoundError")
                    }
                });
                if is_import_guard {
                    if let Some(body) = node.named_child(0) {
                        if body.kind() == "block" {
                            for stmt in named_children(body) {
                                if matches!(
                                    stmt.kind(),
                                    "import_from_statement" | "import_statement"
                                ) {
                                    collect_import_statement(stmt, source, &mut imports);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    imports
}

fn collect_import_statement(node: Node, source: &str, imports: &mut Vec<ImportRef>) {
    let line = node.start_position().row as i64 + 1;
    match node.kind() {
        "import_statement" => {
            for child in named_children(node) {
                match child.kind() {
                    "dotted_name" => {
                        let specifier = util::node_text(child, source);
                        if !specifier.is_empty() {
                            imports.push(ImportRef {
                                specifier: specifier.to_string(),
                                line,
                            });
                        }
                    }
                    "aliased_import" => {
                        let name_node = child
                            .child_by_field_name("name")
                            .or_else(|| child.named_child(0));
                        if let Some(name_node) = name_node {
                            let specifier = util::node_text(name_node, source);
                            if !specifier.is_empty() {
                                imports.push(ImportRef {
                                    specifier: specifier.to_string(),
                                    line,
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        "import_from_statement" => {
            if let Some(from_path) = import_from_path(node, source) {
                imports.push(ImportRef {
                    specifier: from_path,
                    line,
                });
            }
        }
        _ => {}
    }
}

fn import_from_path(node: Node, source: &str) -> Option<String> {
    let mut dots = String::new();
    let mut module = String::new();
    for child in named_children(node) {
        if child.kind() != "relative_import" {
            continue;
        }
        for rc in named_children(child) {
            match rc.kind() {
                "dotted_name" => module = util::node_text(rc, source).to_string(),
                "import_prefix" => dots = util::node_text(rc, source).to_string(),
                _ => {}
            }
        }
        if dots.is_empty() {
            let raw = util::node_text(child, source);
            let dot_count = raw.bytes().take_while(|b| *b == b'.').count();
            dots = raw[..dot_count].to_string();
            let after = raw[dot_count..].trim();
            if !after.is_empty() && module.is_empty() {
                module = after.to_string();
            }
        }
        break;
    }
    if dots.is_empty() && module.is_empty() {
        if let Some(module_node) = node.child_by_field_name("module_name") {
            module = util::node_text(module_node, source).to_string();
        }
    }
    if dots.is_empty() && module.is_empty() {
        for child in named_children(node) {
            if child.kind() == "dotted_name" {
                module = util::node_text(child, source).to_string();
                break;
            }
        }
    }
    let from_path = if !dots.is_empty() {
        format!("{dots}{module}")
    } else {
        module
    };
    if from_path.is_empty() {
        None
    } else {
        Some(from_path)
    }
}

// ─── Call-site extraction ────────────────────────────────────

#[derive(Debug, Clone)]
struct PyCallSite {
    callee_name: String,
    line: i64,
    receiver: Option<String>,
    is_self_call: bool,
    receiver_type: Option<String>,
    receiver_assigned_from: Option<String>,
    pattern_prefix: Option<String>,
}

impl PyCallSite {
    fn new(callee_name: &str, line: i64) -> Self {
        Self {
            callee_name: callee_name.to_string(),
            line,
            receiver: None,
            is_self_call: false,
            receiver_type: None,
            receiver_assigned_from: None,
            pattern_prefix: None,
        }
    }

    fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("calleeName".into(), json!(self.callee_name));
        map.insert("line".into(), json!(self.line));
        if let Some(receiver) = &self.receiver {
            map.insert("receiver".into(), json!(receiver));
        }
        if self.is_self_call {
            map.insert("isSelfCall".into(), Value::Bool(true));
        }
        if let Some(receiver_type) = &self.receiver_type {
            map.insert("receiverType".into(), json!(receiver_type));
        }
        if let Some(assigned) = &self.receiver_assigned_from {
            map.insert("receiverAssignedFrom".into(), json!(assigned));
        }
        if let Some(prefix) = &self.pattern_prefix {
            map.insert(
                "metadata".into(),
                json!({ "pattern": true, "prefix": prefix }),
            );
        }
        Value::Object(map)
    }
}

fn call_sites_to_json(sites: &[PyCallSite]) -> Value {
    Value::Array(sites.iter().map(|s| s.to_json()).collect())
}

fn calls_from_metadata(symbols: &[ExtractedSymbol]) -> Vec<CallSite> {
    let mut calls = Vec::new();
    for (idx, sym) in symbols.iter().enumerate() {
        let Some(Value::Object(map)) = sym.metadata.as_ref() else {
            continue;
        };
        let Some(Value::Array(sites)) = map.get("callSites") else {
            continue;
        };
        for site in sites {
            let Some(obj) = site.as_object() else {
                continue;
            };
            let callee = obj.get("calleeName").and_then(|v| v.as_str());
            let line = obj.get("line").and_then(|v| v.as_i64());
            if let (Some(callee), Some(line)) = (callee, line) {
                if !callee.is_empty() {
                    calls.push(CallSite {
                        caller_index: Some(idx),
                        callee: callee.to_string(),
                        line,
                    });
                }
            }
        }
    }
    calls
}

#[derive(Debug, Clone, Default)]
struct LocalVarInfo {
    type_name: Option<String>,
    assigned_from: Option<String>,
}

fn infer_local_types(body: Node, source: &str) -> HashMap<String, LocalVarInfo> {
    let mut types = HashMap::new();

    if let Some(parent) = body.parent() {
        if matches!(
            parent.kind(),
            "function_definition" | "decorated_definition"
        ) {
            let def_node = if parent.kind() == "decorated_definition" {
                named_children(parent)
                    .into_iter()
                    .find(|c| c.kind() == "function_definition")
            } else {
                Some(parent)
            };
            if let Some(def_node) = def_node {
                if let Some(params) = def_node.child_by_field_name("parameters") {
                    for param in named_children(params) {
                        if !matches!(param.kind(), "typed_parameter" | "typed_default_parameter") {
                            continue;
                        }
                        let name_node = param.child_by_field_name("name").or_else(|| {
                            named_children(param)
                                .into_iter()
                                .find(|c| c.kind() == "identifier")
                        });
                        let type_node = param.child_by_field_name("type");
                        if let (Some(name_node), Some(type_node)) = (name_node, type_node) {
                            let param_name = util::node_text(name_node, source);
                            if param_name == "self" || param_name == "cls" {
                                continue;
                            }
                            if let Some(type_name) =
                                extract_param_annotation_type(type_node, source)
                            {
                                types.insert(
                                    param_name.to_string(),
                                    LocalVarInfo {
                                        type_name: Some(type_name),
                                        assigned_from: None,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    for child in named_children(body) {
        if child.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = child.named_child(0) else {
            continue;
        };
        if expr.kind() == "assignment" {
            let Some(left) = expr.child_by_field_name("left") else {
                continue;
            };
            let Some(right) = expr.child_by_field_name("right") else {
                continue;
            };
            if left.kind() == "identifier" && right.kind() == "call" {
                let var_name = util::node_text(left, source).to_string();
                if let Some(call_fn) = right.child_by_field_name("function") {
                    if let Some(type_name) = extract_constructor_name(call_fn, source) {
                        types.insert(
                            var_name,
                            LocalVarInfo {
                                type_name: Some(type_name),
                                assigned_from: None,
                            },
                        );
                    } else if call_fn.kind() == "identifier" {
                        types.insert(
                            var_name,
                            LocalVarInfo {
                                type_name: None,
                                assigned_from: Some(util::node_text(call_fn, source).to_string()),
                            },
                        );
                    } else if call_fn.kind() == "attribute" {
                        if let Some(attr) = call_fn.child_by_field_name("attribute") {
                            types.insert(
                                var_name,
                                LocalVarInfo {
                                    type_name: None,
                                    assigned_from: Some(util::node_text(attr, source).to_string()),
                                },
                            );
                        }
                    }
                }
            }
        } else if expr.kind() == "type" {
            if let Some(inner) = expr.named_child(0) {
                if inner.kind() == "assignment" {
                    if let Some(left) = inner.child_by_field_name("left") {
                        if left.kind() == "identifier" {
                            if let Some(annotation) = extract_annotation_type(expr, source) {
                                types.insert(
                                    util::node_text(left, source).to_string(),
                                    LocalVarInfo {
                                        type_name: Some(annotation),
                                        assigned_from: None,
                                    },
                                );
                            }
                        }
                    }
                } else if inner.kind() == "identifier" {
                    if let Some(annotation) = extract_annotation_type(expr, source) {
                        types.insert(
                            util::node_text(inner, source).to_string(),
                            LocalVarInfo {
                                type_name: Some(annotation),
                                assigned_from: None,
                            },
                        );
                    }
                }
            }
        }
    }

    types
}

fn infer_local_strings(body: Node, source: &str) -> HashMap<String, Vec<String>> {
    let mut strings = HashMap::new();
    for child in named_children(body) {
        if child.kind() == "expression_statement" {
            if let Some(expr) = child.named_child(0) {
                if expr.kind() == "assignment" {
                    let left = expr.child_by_field_name("left");
                    let right = expr.child_by_field_name("right");
                    if let (Some(left), Some(right)) = (left, right) {
                        if left.kind() == "identifier" {
                            let values = extract_string_values(right, source);
                            if !values.is_empty() {
                                strings.insert(util::node_text(left, source).to_string(), values);
                            }
                        }
                    }
                }
            }
        }
        if child.kind() == "for_statement" {
            let left = child.child_by_field_name("left");
            let right = child.child_by_field_name("right");
            if let (Some(left), Some(right)) = (left, right) {
                if left.kind() == "identifier" {
                    let values = extract_iterable_strings(right, source);
                    if !values.is_empty() {
                        strings.insert(util::node_text(left, source).to_string(), values);
                    }
                }
            }
        }
    }
    strings
}

fn extract_string_literal(node: Node, source: &str) -> Option<String> {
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

fn extract_fstring_prefix(raw: &str) -> Option<String> {
    let mut chars = raw.chars();
    if chars.next()? != 'f' {
        return None;
    }
    let quote = chars.next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let mut prefix = String::new();
    let mut first = true;
    for ch in chars {
        if first {
            if !(ch.is_ascii_alphabetic() || ch == '_') {
                return None;
            }
            first = false;
            prefix.push(ch);
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            prefix.push(ch);
        } else if ch == '{' {
            return Some(prefix);
        } else {
            return None;
        }
    }
    None
}

fn extract_string_values(node: Node, source: &str) -> Vec<String> {
    if node.kind() == "string" {
        return extract_string_literal(node, source).into_iter().collect();
    }
    if node.kind() == "conditional_expression" {
        let mut results = Vec::new();
        for child in named_children(node) {
            if child.kind() == "string" {
                if let Some(literal) = extract_string_literal(child, source) {
                    results.push(literal);
                }
            }
        }
        return results;
    }
    Vec::new()
}

fn extract_iterable_strings(node: Node, source: &str) -> Vec<String> {
    if !matches!(node.kind(), "list" | "tuple") {
        return Vec::new();
    }
    let mut results = Vec::new();
    for child in named_children(node) {
        if child.kind() == "string" {
            if let Some(literal) = extract_string_literal(child, source) {
                results.push(literal);
            }
        }
    }
    results
}

fn extract_constructor_name(call_fn: Node, source: &str) -> Option<String> {
    match call_fn.kind() {
        "identifier" => {
            let name = util::node_text(call_fn, source);
            if starts_upper(name) {
                Some(name.to_string())
            } else {
                None
            }
        }
        "attribute" => {
            let attr = call_fn.child_by_field_name("attribute")?;
            let name = util::node_text(attr, source);
            if starts_upper(name) {
                Some(name.to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn extract_annotation_type(type_node: Node, source: &str) -> Option<String> {
    for child in named_children(type_node) {
        if child.kind() == "identifier" {
            let text = util::node_text(child, source);
            if starts_upper(text) {
                return Some(text.to_string());
            }
        } else if child.kind() == "attribute" {
            if let Some(attr) = child.child_by_field_name("attribute") {
                let text = util::node_text(attr, source);
                if starts_upper(text) {
                    return Some(text.to_string());
                }
            }
        }
    }
    None
}

fn extract_param_annotation_type(type_node: Node, source: &str) -> Option<String> {
    match type_node.kind() {
        "type" => extract_annotation_type(type_node, source),
        "identifier" => {
            let text = util::node_text(type_node, source);
            if starts_upper(text) {
                Some(text.to_string())
            } else {
                None
            }
        }
        "attribute" => {
            let attr = type_node.child_by_field_name("attribute")?;
            let text = util::node_text(attr, source);
            if starts_upper(text) {
                Some(text.to_string())
            } else {
                None
            }
        }
        "subscript" | "generic_type" => {
            for child in named_children(type_node) {
                if child.kind() == "identifier" {
                    let text = util::node_text(child, source);
                    if starts_upper(text) && !is_wrapper_type(text) {
                        return Some(text.to_string());
                    }
                }
            }
            for child in named_children(type_node) {
                if let Some(inner) = extract_param_annotation_type(child, source) {
                    return Some(inner);
                }
            }
            extract_annotation_type(type_node, source)
        }
        _ => extract_annotation_type(type_node, source),
    }
}

fn parse_call_target(
    fn_node: Node,
    line: i64,
    local_types: &HashMap<String, LocalVarInfo>,
    source: &str,
) -> Option<PyCallSite> {
    match fn_node.kind() {
        "identifier" => {
            let name = util::node_text(fn_node, source);
            if is_python_builtin(name) {
                None
            } else {
                Some(PyCallSite::new(name, line))
            }
        }
        "attribute" => {
            let attr = fn_node.child_by_field_name("attribute")?;
            let obj = fn_node.child_by_field_name("object")?;
            let callee_name = util::node_text(attr, source);
            let receiver = util::node_text(obj, source).to_string();

            if receiver == "self" || receiver == "cls" {
                let mut site = PyCallSite::new(callee_name, line);
                site.receiver = Some(receiver);
                site.is_self_call = true;
                return Some(site);
            }
            if obj.kind() == "call" {
                if let Some(super_fn) = obj.child_by_field_name("function") {
                    if util::node_text(super_fn, source) == "super" {
                        let mut site = PyCallSite::new(callee_name, line);
                        site.receiver = Some("super".to_string());
                        site.is_self_call = true;
                        return Some(site);
                    }
                }
            }
            if let Some(info) = local_types.get(&receiver) {
                if let Some(type_name) = &info.type_name {
                    let mut site = PyCallSite::new(callee_name, line);
                    site.receiver = Some(receiver);
                    site.receiver_type = Some(type_name.clone());
                    return Some(site);
                }
                if let Some(assigned) = &info.assigned_from {
                    let mut site = PyCallSite::new(callee_name, line);
                    site.receiver = Some(receiver);
                    site.receiver_assigned_from = Some(assigned.clone());
                    return Some(site);
                }
            }
            let mut site = PyCallSite::new(callee_name, line);
            site.receiver = Some(receiver);
            Some(site)
        }
        _ => None,
    }
}

fn parse_getattr_call(
    args: Node,
    line: i64,
    local_strings: &HashMap<String, Vec<String>>,
    source: &str,
) -> Vec<PyCallSite> {
    let arg_nodes: Vec<Node> = named_children(args);
    if arg_nodes.len() < 2 {
        return Vec::new();
    }
    let obj = arg_nodes[0];
    let name_node = arg_nodes[1];
    let receiver = util::node_text(obj, source).to_string();
    let is_self_call = receiver == "self" || receiver == "cls";

    if name_node.kind() == "string" {
        let raw = util::node_text(name_node, source);
        if raw.starts_with("f\"") || raw.starts_with("f'") {
            if let Some(prefix) = extract_fstring_prefix(raw) {
                let mut site = PyCallSite::new(&format!("{prefix}*"), line);
                site.receiver = Some(receiver);
                site.is_self_call = is_self_call;
                site.pattern_prefix = Some(prefix);
                return vec![site];
            }
        }
        if let Some(literal) = extract_string_literal(name_node, source) {
            let mut site = PyCallSite::new(&literal, line);
            site.receiver = Some(receiver);
            site.is_self_call = is_self_call;
            return vec![site];
        }
    }
    if name_node.kind() == "identifier" {
        if let Some(strings) = local_strings.get(util::node_text(name_node, source)) {
            return strings
                .iter()
                .map(|s| {
                    let mut site = PyCallSite::new(s, line);
                    site.receiver = Some(receiver.clone());
                    site.is_self_call = is_self_call;
                    site
                })
                .collect();
        }
    }
    Vec::new()
}

fn find_dict_assignment<'tree>(
    var_name: &str,
    body: Node<'tree>,
    source: &str,
) -> Option<Node<'tree>> {
    for child in named_children(body) {
        if child.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = child.named_child(0) else {
            continue;
        };
        if expr.kind() != "assignment" {
            continue;
        }
        let Some(left) = expr.child_by_field_name("left") else {
            continue;
        };
        let Some(right) = expr.child_by_field_name("right") else {
            continue;
        };
        if left.kind() == "identifier"
            && util::node_text(left, source) == var_name
            && right.kind() == "dictionary"
        {
            return Some(right);
        }
    }
    None
}

fn parse_dict_dispatch(subscript: Node, line: i64, body: Node, source: &str) -> Vec<PyCallSite> {
    let Some(obj) = subscript
        .child_by_field_name("value")
        .or_else(|| subscript.child_by_field_name("object"))
        .or_else(|| subscript.named_child(0))
    else {
        return Vec::new();
    };
    let dict_node = if obj.kind() == "dictionary" {
        Some(obj)
    } else if obj.kind() == "identifier" {
        find_dict_assignment(util::node_text(obj, source), body, source)
    } else {
        None
    };
    let Some(dict_node) = dict_node else {
        return Vec::new();
    };
    let mut sites = Vec::new();
    for pair in named_children(dict_node) {
        if pair.kind() != "pair" {
            continue;
        }
        let Some(value) = pair.child_by_field_name("value") else {
            continue;
        };
        if value.kind() == "identifier" {
            let name = util::node_text(value, source);
            if !is_python_builtin(name) {
                sites.push(PyCallSite::new(name, line));
            }
        }
    }
    sites
}

#[allow(clippy::too_many_arguments)]
fn walk_call_tree<'tree>(
    node: Node<'tree>,
    source: &str,
    body: Node<'tree>,
    local_types: &HashMap<String, LocalVarInfo>,
    local_strings: &HashMap<String, Vec<String>>,
    sites: &mut Vec<PyCallSite>,
    seen: &mut HashSet<String>,
) {
    if node.kind() == "call" {
        if let Some(fn_node) = node.child_by_field_name("function") {
            let line = node.start_position().row as i64 + 1;
            let mut found: Vec<PyCallSite> = Vec::new();
            if fn_node.kind() == "identifier"
                && util::node_text(fn_node, source) == "getattr"
                && node.child_by_field_name("arguments").is_some()
            {
                if let Some(args) = node.child_by_field_name("arguments") {
                    found = parse_getattr_call(args, line, local_strings, source);
                }
            } else if fn_node.kind() == "subscript" {
                found = parse_dict_dispatch(fn_node, line, body, source);
            } else if let Some(site) = parse_call_target(fn_node, line, local_types, source) {
                found.push(site);
            }
            for site in found {
                let key = format!(
                    "{}:{}:{}",
                    site.receiver.as_deref().unwrap_or(""),
                    site.callee_name,
                    site.line
                );
                if seen.insert(key) {
                    sites.push(site);
                }
            }
        }
    }
    for child in named_children(node) {
        if matches!(
            child.kind(),
            "function_definition" | "class_definition" | "decorated_definition"
        ) {
            continue;
        }
        walk_call_tree(child, source, body, local_types, local_strings, sites, seen);
    }
}

fn extract_call_sites(body: Node, source: &str) -> Vec<PyCallSite> {
    let local_types = infer_local_types(body, source);
    let local_strings = infer_local_strings(body, source);
    let mut sites = Vec::new();
    let mut seen = HashSet::new();
    walk_call_tree(
        body,
        source,
        body,
        &local_types,
        &local_strings,
        &mut sites,
        &mut seen,
    );
    sites
}

// ─── Type-reference names ────────────────────────────────────

fn is_type_name_noise(id: &str) -> bool {
    matches!(
        id,
        "Optional"
            | "Union"
            | "List"
            | "Dict"
            | "Tuple"
            | "Set"
            | "FrozenSet"
            | "Sequence"
            | "MutableSequence"
            | "Mapping"
            | "MutableMapping"
            | "Iterable"
            | "Iterator"
            | "Generator"
            | "AsyncIterator"
            | "AsyncGenerator"
            | "AsyncIterable"
            | "Awaitable"
            | "Coroutine"
            | "Callable"
            | "Type"
            | "ClassVar"
            | "Final"
            | "Annotated"
            | "Literal"
            | "TypeVar"
            | "Any"
            | "NoReturn"
            | "Never"
            | "Self"
            | "TypedDict"
            | "Protocol"
            | "Generic"
            | "Concatenate"
            | "ParamSpec"
            | "Required"
            | "NotRequired"
            | "Unpack"
            | "None"
            | "True"
            | "False"
            | "str"
            | "int"
            | "float"
            | "bool"
            | "bytes"
            | "bytearray"
            | "complex"
            | "object"
            | "dict"
            | "list"
            | "tuple"
            | "set"
            | "frozenset"
            | "type"
            | "memoryview"
            | "range"
    )
}

fn extract_python_type_names(annotation: &str) -> Vec<String> {
    if annotation.is_empty() {
        return Vec::new();
    }
    static TYPE_ID_RE: OnceLock<Regex> = OnceLock::new();
    let re = TYPE_ID_RE.get_or_init(|| {
        Regex::new(r"[A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)*").unwrap()
    });
    let cleaned: String = annotation
        .chars()
        .filter(|c| *c != '\'' && *c != '"')
        .collect();
    let mut out: Vec<String> = Vec::new();
    for m in re.find_iter(&cleaned) {
        let full = m.as_str();
        let id = full.rsplit('.').next().unwrap_or(full);
        if id.is_empty() || is_type_name_noise(id) {
            continue;
        }
        if !out.iter().any(|existing| existing == id) {
            out.push(id.to_string());
        }
    }
    out
}

fn push_unique(out: &mut Vec<String>, value: String) {
    if !out.iter().any(|existing| existing == &value) {
        out.push(value);
    }
}

fn collect_function_type_refs(func_node: Node, source: &str) -> Vec<String> {
    let mut refs = Vec::new();
    if let Some(params) = func_node.child_by_field_name("parameters") {
        for param in named_children(params) {
            if let Some(type_node) = param.child_by_field_name("type") {
                for name in extract_python_type_names(util::node_text(type_node, source)) {
                    push_unique(&mut refs, name);
                }
            }
        }
    }
    if let Some(return_type) = func_node.child_by_field_name("return_type") {
        for name in extract_python_type_names(util::node_text(return_type, source)) {
            push_unique(&mut refs, name);
        }
    }
    refs
}

fn collect_class_type_refs(class_node: Node, source: &str) -> Vec<String> {
    let Some(body) = class_node.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut refs = Vec::new();
    for child in named_children(body) {
        if child.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = child.named_child(0) else {
            continue;
        };
        let annotation_node = expr.child_by_field_name("type").or_else(|| {
            if expr.kind() == "type" {
                expr.named_child(1)
            } else {
                None
            }
        });
        if let Some(annotation_node) = annotation_node {
            for name in extract_python_type_names(util::node_text(annotation_node, source)) {
                push_unique(&mut refs, name);
            }
        }
    }
    refs
}

// ─── Version features ────────────────────────────────────────

fn collect_node_types(node: Node) -> Vec<String> {
    let mut types = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |kind: &str| {
        if seen.insert(kind.to_string()) {
            types.push(kind.to_string());
        }
    };
    add(node.kind());
    for child in named_children(node) {
        add(child.kind());
        for grandchild in named_children(child) {
            add(grandchild.kind());
        }
    }
    types
}

fn python_min_version(node_type: &str) -> Option<&'static str> {
    match node_type {
        "nonlocal_statement" => Some("3.0"),
        "yield_from" => Some("3.3"),
        "await_expression" | "async_function_definition" => Some("3.5"),
        "format_string" => Some("3.6"),
        "named_expression" => Some("3.8"),
        "match_statement" => Some("3.10"),
        "type_alias_statement" | "type_parameter" => Some("3.12"),
        _ => None,
    }
}

fn detect_min_python_version(node_types: &[String]) -> Option<&'static str> {
    let mut max: Option<&'static str> = None;
    for node_type in node_types {
        if let Some(version) = python_min_version(node_type) {
            if max.map(|current| version > current).unwrap_or(true) {
                max = Some(version);
            }
        }
    }
    max
}

const PYTHON_BUILTINS: &[&str] = &[
    "print",
    "len",
    "range",
    "int",
    "str",
    "float",
    "bool",
    "list",
    "dict",
    "set",
    "tuple",
    "type",
    "isinstance",
    "issubclass",
    "hasattr",
    "getattr",
    "setattr",
    "delattr",
    "callable",
    "super",
    "property",
    "staticmethod",
    "classmethod",
    "abs",
    "all",
    "any",
    "bin",
    "chr",
    "ord",
    "hex",
    "oct",
    "id",
    "hash",
    "iter",
    "next",
    "reversed",
    "sorted",
    "enumerate",
    "zip",
    "map",
    "filter",
    "min",
    "max",
    "sum",
    "round",
    "pow",
    "divmod",
    "input",
    "open",
    "repr",
    "vars",
    "dir",
    "globals",
    "locals",
    "exec",
    "eval",
    "compile",
    "format",
    "ascii",
    "bytes",
    "bytearray",
    "memoryview",
    "frozenset",
    "object",
    "slice",
    "complex",
    "breakpoint",
    "exit",
    "quit",
    "Exception",
    "ValueError",
    "TypeError",
    "KeyError",
    "IndexError",
    "AttributeError",
    "ImportError",
    "RuntimeError",
    "StopIteration",
    "NotImplementedError",
    "OSError",
    "IOError",
    "FileNotFoundError",
    "PermissionError",
    "AssertionError",
    "ZeroDivisionError",
    "OverflowError",
    "NameError",
    "SyntaxError",
    "UnicodeError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "SystemExit",
    "KeyboardInterrupt",
    "GeneratorExit",
    "Warning",
    "DeprecationWarning",
    "FutureWarning",
    "UserWarning",
];

fn is_python_builtin(name: &str) -> bool {
    PYTHON_BUILTINS.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_with_path(path: &str, src: &str) -> ParsedFile {
        PythonPlugin.parse(path, src).unwrap()
    }

    fn parse(src: &str) -> ParsedFile {
        parse_with_path("mypackage/module.py", src)
    }

    #[test]
    fn extracts_functions_classes_methods_and_metadata() {
        let src = r#"
import os.path as osp
from .models import User as U

__all__ = ["greet", "User"]

@dataclass
class User(BaseModel, metaclass=Meta):
    """A user model."""

    __slots__ = ("id", "name")
    MAX: int = 3

    def __init__(self, name: str = "x"):
        self.name = name
        self.age = 30

    @property
    def display(self) -> str:
        """Display name."""
        return self.name

    @display.setter
    def display(self, value):
        self.name = value

async def greet(user: User) -> Optional[str]:
    """Greet a user."""
    def inner():
        return helper(user)
    user.save()
    handle = User()
    handle.send()
    return inner()

def helper(x):
    return x

MAX_RETRIES = 3
default_timeout = 30
_internal_cache = {}
"#;
        let parsed = parse(src);
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let cls = by_id("mypackage/module.py::User#class").expect("User class");
        assert_eq!(cls.kind, "class");
        assert_eq!(cls.fqn.as_deref(), Some("mypackage.module.User"));
        let cls_meta = cls.metadata.as_ref().unwrap();
        assert_eq!(cls_meta["bases"][0], "BaseModel");
        assert_eq!(cls_meta["metaclass"], "Meta");
        assert_eq!(cls_meta["dataclass"], true);
        assert_eq!(cls_meta["pydantic"], true);
        assert_eq!(cls_meta["docstring"], "A user model.");
        assert_eq!(cls_meta["slots"], json!(["id", "name"]));
        assert_eq!(cls_meta["exported"], true);
        let cls_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "mypackage/module.py::User#class")
            .unwrap();

        let init = by_id("mypackage/module.py::User::__init__#method").expect("__init__");
        assert_eq!(init.kind, "method");
        assert_eq!(init.fqn.as_deref(), Some("mypackage.module.User.__init__"));
        assert_eq!(init.parent_index, Some(cls_idx));

        let display_methods: Vec<_> = parsed
            .symbols
            .iter()
            .filter(|s| s.kind == "method" && s.name == "display")
            .collect();
        assert_eq!(display_methods.len(), 2, "getter + setter both emitted");
        assert_eq!(
            display_methods[0].metadata.as_ref().unwrap()["property"],
            true
        );
        assert_eq!(
            display_methods[1].metadata.as_ref().unwrap()["propertyAccessor"],
            "setter"
        );
        assert_eq!(
            display_methods[1].metadata.as_ref().unwrap()["propertyName"],
            "display"
        );
        assert!(display_methods[0].symbol_id.ends_with(":L18"));
        assert!(display_methods[1].symbol_id.ends_with(":L23"));

        let attr_name =
            by_id("mypackage/module.py::User::name#property").expect("instance attr name");
        assert_eq!(attr_name.kind, "property");
        assert_eq!(attr_name.fqn.as_deref(), Some("mypackage.module.User.name"));
        assert!(by_id("mypackage/module.py::User::age#property").is_some());
        let max_attr = by_id("mypackage/module.py::User::MAX#constant").expect("class const");
        assert_eq!(max_attr.kind, "constant");

        let greet = by_id("mypackage/module.py::greet#function").expect("greet function");
        assert_eq!(greet.kind, "function");
        assert_eq!(greet.fqn.as_deref(), Some("mypackage.module.greet"));
        let greet_meta = greet.metadata.as_ref().unwrap();
        assert_eq!(greet_meta["async"], true);
        assert_eq!(greet_meta["docstring"], "Greet a user.");
        assert_eq!(greet_meta["exported"], true);
        assert_eq!(greet_meta["typeRefs"], json!(["User"]));
        let greet_sites = greet_meta["callSites"].as_array().unwrap();
        // Calls inside the nested `inner` definition are skipped (TS parity).
        assert!(!greet_sites.iter().any(|s| s["calleeName"] == "helper"));
        assert!(greet_sites
            .iter()
            .any(|s| s["calleeName"] == "save" && s["receiverType"] == "User"));
        assert!(greet_sites
            .iter()
            .any(|s| s["calleeName"] == "send" && s["receiverType"] == "User"));

        let inner = by_id("mypackage/module.py::greet::inner#function").expect("nested inner");
        assert_eq!(inner.kind, "function");
        assert_eq!(inner.fqn.as_deref(), Some("mypackage.module.greet.inner"));
        assert_eq!(
            inner.parent_index,
            Some(
                parsed
                    .symbols
                    .iter()
                    .position(|s| s.symbol_id == "mypackage/module.py::greet#function")
                    .unwrap()
            )
        );
        assert_eq!(inner.metadata.as_ref().unwrap()["nested"], true);

        let helper = by_id("mypackage/module.py::helper#function").expect("helper");
        // Public but not listed in __all__ → not exported (no metadata).
        assert!(helper.metadata.is_none());

        let max_retries = by_id("mypackage/module.py::MAX_RETRIES#constant").expect("const");
        assert_eq!(max_retries.kind, "constant");
        // Excluded from __all__ → not exported.
        assert!(max_retries.metadata.is_none());
        let timeout = by_id("mypackage/module.py::default_timeout#variable").expect("var");
        assert_eq!(timeout.kind, "variable");
        let cache = by_id("mypackage/module.py::_internal_cache#variable").expect("var2");
        assert_eq!(cache.metadata.as_ref().unwrap()["visibility"], "private");

        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["os.path", ".models"]);
    }

    #[test]
    fn extracts_call_sites_getattr_and_dict_dispatch() {
        let src = r#"
def dispatch_action(action, data):
    handlers = {"create": handle_create, "delete": handle_delete}
    handlers[action](data)
    getattr(self, "handle_click")(data)
    name = "save" if cond else "update"
    getattr(self, name)(data)
    getattr(self, f"prefix_{action}")(data)
"#;
        let parsed = parse(src);
        let fn_sym = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "mypackage/module.py::dispatch_action#function")
            .expect("fn");
        let sites = fn_sym.metadata.as_ref().unwrap()["callSites"]
            .as_array()
            .unwrap();
        let names: Vec<&str> = sites
            .iter()
            .map(|s| s["calleeName"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"handle_create"), "{names:?}");
        assert!(names.contains(&"handle_delete"));
        assert!(names.contains(&"handle_click"));
        assert!(names.contains(&"save"));
        assert!(names.contains(&"update"));
        assert!(names.contains(&"prefix_*"));

        // Projected into ParsedFile.calls with the enclosing caller index.
        let fn_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "mypackage/module.py::dispatch_action#function")
            .unwrap();
        assert!(parsed
            .calls
            .iter()
            .any(|c| c.callee == "handle_click" && c.caller_index == Some(fn_idx)));
    }

    #[test]
    fn handles_duplicate_symbol_ids_exports_and_entry_points() {
        let src = r#"
def main():
    pass

def main():
    pass

if __name__ == "__main__":
    main()
"#;
        let parsed = parse(src);
        let mains: Vec<&ExtractedSymbol> = parsed
            .symbols
            .iter()
            .filter(|s| s.name == "main" && s.kind == "function")
            .collect();
        assert_eq!(mains.len(), 2);
        assert_eq!(mains[0].symbol_id, "mypackage/module.py::main#function:L2");
        assert_eq!(mains[1].symbol_id, "mypackage/module.py::main#function:L5");
        assert_eq!(
            mains[0].metadata.as_ref().unwrap()["is_entry_point"],
            "name_main"
        );
        assert_eq!(
            mains[1].metadata.as_ref().unwrap()["is_entry_point"],
            "name_main"
        );
    }

    #[test]
    fn handles_type_aliases_visibility_and_typing_patterns() {
        let src = r#"
from typing import NamedTuple, TypedDict, Protocol

type Alias = list[int]

class Point(NamedTuple):
    x: float

class UserDict(TypedDict):
    name: str

class Drawable(Protocol):
    def draw(self) -> None: ...

def _private():
    pass

class Foo:
    def __secret(self):
        pass
    def __repr__(self):
        pass
"#;
        let parsed = parse(src);
        let alias = parsed
            .symbols
            .iter()
            .find(|s| s.name == "Alias")
            .expect("type alias");
        assert_eq!(alias.kind, "type");
        assert_eq!(alias.metadata.as_ref().unwrap()["minPythonVersion"], "3.12");
        assert_eq!(alias.metadata.as_ref().unwrap()["exported"], true);

        let generics =
            parse("class Box[T]:\n    pass\n\ndef identity[T](x: T) -> T:\n    return x\n");
        let box_cls = generics
            .symbols
            .iter()
            .find(|s| s.name == "Box" && s.kind == "class")
            .expect("Box");
        assert_eq!(
            box_cls.metadata.as_ref().unwrap()["typeParams"],
            json!(["T"])
        );
        let identity = generics
            .symbols
            .iter()
            .find(|s| s.name == "identity")
            .expect("identity");
        assert_eq!(
            identity.metadata.as_ref().unwrap()["typeParams"],
            json!(["T"])
        );
        assert_eq!(
            identity.metadata.as_ref().unwrap()["minPythonVersion"],
            "3.12"
        );

        let pt = parsed
            .symbols
            .iter()
            .find(|s| s.name == "Point" && s.kind == "class")
            .expect("Point");
        assert_eq!(pt.metadata.as_ref().unwrap()["namedTuple"], true);
        let ud = parsed
            .symbols
            .iter()
            .find(|s| s.name == "UserDict")
            .expect("UserDict");
        assert_eq!(ud.metadata.as_ref().unwrap()["typedDict"], true);
        let dr = parsed
            .symbols
            .iter()
            .find(|s| s.name == "Drawable")
            .expect("Drawable");
        assert_eq!(dr.metadata.as_ref().unwrap()["protocol"], true);

        let private = parsed
            .symbols
            .iter()
            .find(|s| s.name == "_private")
            .expect("_private");
        assert_eq!(private.metadata.as_ref().unwrap()["visibility"], "private");
        assert!(private.metadata.as_ref().unwrap().get("exported").is_none());

        let secret = parsed
            .symbols
            .iter()
            .find(|s| s.name == "__secret")
            .expect("__secret");
        assert_eq!(secret.metadata.as_ref().unwrap()["visibility"], "mangled");
        let repr = parsed
            .symbols
            .iter()
            .find(|s| s.name == "__repr__")
            .expect("__repr__");
        assert_eq!(repr.metadata.as_ref().unwrap()["visibility"], "dunder");
    }

    #[test]
    fn handles_imports_reexports_and_type_checking() {
        let src = r#"
from __future__ import annotations
from typing import TYPE_CHECKING
from .models import User, Post

if TYPE_CHECKING:
    from myapp.models import User
    from myapp.services import AuthService

try:
    import ujson as json
except ImportError:
    import json
"#;
        let parsed = parse_with_path("mypackage/__init__.py", src);
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert!(specs.contains(&"typing"));
        assert!(specs.contains(&".models"));
        assert!(specs.contains(&"myapp.models"));
        assert!(specs.contains(&"myapp.services"));
        assert!(specs.contains(&"ujson"));
    }

    #[test]
    fn detects_python_versions_and_property_grouping() {
        assert_eq!(
            detect_min_python_version(&["nonlocal_statement".into()]),
            Some("3.0")
        );
        assert_eq!(
            detect_min_python_version(&["yield_from".into()]),
            Some("3.3")
        );
        assert_eq!(
            detect_min_python_version(&["async_function_definition".into()]),
            Some("3.5")
        );
        assert_eq!(
            detect_min_python_version(&["format_string".into()]),
            Some("3.6")
        );
        assert_eq!(
            detect_min_python_version(&["named_expression".into()]),
            Some("3.8")
        );
        assert_eq!(
            detect_min_python_version(&["match_statement".into()]),
            Some("3.10")
        );
        assert_eq!(
            detect_min_python_version(&["type_alias_statement".into()]),
            Some("3.12")
        );
        assert_eq!(
            detect_min_python_version(&["function_definition".into(), "if_statement".into()]),
            None
        );
        assert_eq!(
            detect_property_grouping("name.setter"),
            Some(("name".to_string(), "setter".to_string()))
        );
        assert_eq!(detect_property_grouping("property"), None);
    }
}
