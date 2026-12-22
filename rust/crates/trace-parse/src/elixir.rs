// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Elixir language plugin (tree-sitter-elixir).
//!
//! Mirrors `src/indexer/plugins/language/elixir/index.ts`:
//! - `defmodule` → class, `defprotocol` → interface, `defimpl` → class
//! - `def`/`defp`/`defmacro`/`defmacrop`/`defguard`/`defguardp`/`defdelegate`
//!   → function (with metadata)
//! - `defstruct` → type, `@type`/`@typep`/`@opaque` → type, `@callback` → function
//! - `import`/`alias`/`use`/`require` → imports (multi-alias expanded)

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node};

use crate::util;
use crate::LanguagePlugin;

const IMPORT_TARGETS: &[&str] = &["import", "alias", "use", "require"];

/// Tree-sitter plugin for Elixir (`.ex`, `.exs`).
pub struct ElixirPlugin;

impl LanguagePlugin for ElixirPlugin {
    fn name(&self) -> &'static str {
        "elixir"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Elixir]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_elixir::LANGUAGE.into();
        let tree = util::parse_tree(language, source)
            .map_err(TraceError::Parse)?
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;

        let mut extractor = Extractor {
            path,
            source,
            symbols: Vec::new(),
            imports: Vec::new(),
            index_by_id: HashMap::new(),
        };
        extractor.walk_node(tree.root_node(), None);

        Ok(ParsedFile {
            symbols: extractor.symbols,
            calls: Vec::new(),
            imports: extractor.imports,
        })
    }
}

#[derive(Clone)]
struct ModuleCtx {
    fqn: String,
    index: usize,
}

struct Extractor<'a> {
    path: &'a str,
    source: &'a str,
    symbols: Vec<ExtractedSymbol>,
    imports: Vec<ImportRef>,
    index_by_id: HashMap<String, usize>,
}

fn def_info(target: &str) -> Option<(&'static str, Option<Value>)> {
    match target {
        "defmodule" => Some(("class", Some(json!({ "module": true })))),
        "defprotocol" => Some(("interface", None)),
        "defimpl" => Some(("class", Some(json!({ "impl": true })))),
        "defdelegate" => Some(("function", Some(json!({ "delegate": true })))),
        "defstruct" => Some(("type", Some(json!({ "struct": true })))),
        "def" => Some(("function", None)),
        "defp" => Some(("function", Some(json!({ "private": true })))),
        "defmacro" => Some(("function", Some(json!({ "macro": true })))),
        "defmacrop" => Some(("function", Some(json!({ "macro": true, "private": true })))),
        "defguard" => Some(("function", Some(json!({ "guard": true })))),
        "defguardp" => Some(("function", Some(json!({ "guard": true, "private": true })))),
        _ => None,
    }
}

fn type_attr_meta(attr: &str) -> Option<Option<Value>> {
    match attr {
        "type" => Some(None),
        "typep" => Some(Some(json!({ "private": true }))),
        "opaque" => Some(Some(json!({ "opaque": true }))),
        _ => None,
    }
}

fn first_line_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        None
    } else {
        Some(util::truncate_chars(line, 120))
    }
}

fn call_target(node: Node, source: &str) -> Option<String> {
    if let Some(target) = node.child_by_field_name("target") {
        if target.kind() == "identifier" {
            return Some(util::node_text(target, source).to_string());
        }
    }
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "identifier" {
                    return Some(util::node_text(child, source).to_string());
                }
            }
        }
    }
    None
}

fn call_arguments<'tree>(node: Node<'tree>) -> Option<Node<'tree>> {
    {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            {
                if child.kind() == "arguments" {
                    return Some(child);
                }
            }
        }
    }
    None
}

fn extract_module_name(node: Node, source: &str) -> Option<String> {
    let args = call_arguments(node)?;
    {
        let mut cursor = args.walk();
        for child in args.named_children(&mut cursor) {
            match child.kind() {
                "alias" => return Some(util::node_text(child, source).to_string()),
                "arguments" => {
                    let mut cursor = child.walk();
                    for inner in child.named_children(&mut cursor) {
                        {
                            if inner.kind() == "alias" {
                                return Some(util::node_text(inner, source).to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn extract_function_name(node: Node, source: &str) -> Option<String> {
    let args = call_arguments(node)?;
    {
        let mut cursor = args.walk();
        for child in args.named_children(&mut cursor) {
            match child.kind() {
                "call" => {
                    if let Some(target) = call_target(child, source) {
                        return Some(target);
                    }
                }
                "identifier" => return Some(util::node_text(child, source).to_string()),
                "arguments" => {
                    let mut cursor = child.walk();
                    for inner in child.named_children(&mut cursor) {
                        {
                            if inner.kind() == "call" {
                                if let Some(target) = call_target(inner, source) {
                                    return Some(target);
                                }
                            } else if inner.kind() == "identifier" {
                                return Some(util::node_text(inner, source).to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn brace_alias_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)^(.+?)\.\{([^}]+)\}$").expect("elixir multi-alias regex"))
}

fn extract_import_targets(node: Node, source: &str) -> Vec<String> {
    let Some(args) = call_arguments(node) else {
        return Vec::new();
    };
    {
        let mut cursor = args.walk();
        for child in args.named_children(&mut cursor) {
            match child.kind() {
                "alias" => return vec![util::node_text(child, source).to_string()],
                "dot" => {
                    if child.named_child_count() >= 2 {
                        if let (Some(left), Some(right)) =
                            (child.named_child(0), child.named_child(1))
                        {
                            if right.kind() == "tuple" {
                                let prefix = util::node_text(left, source);
                                let mut targets = Vec::new();
                                {
                                    let mut cursor = right.walk();
                                    for item in right.named_children(&mut cursor) {
                                        if item.kind() == "comment" {
                                            continue;
                                        }
                                        let raw = util::node_text(item, source);
                                        let cleaned = raw.split('#').next().unwrap_or("").trim();
                                        if !cleaned.is_empty() {
                                            targets.push(format!("{prefix}.{cleaned}"));
                                        }
                                    }
                                }
                                if !targets.is_empty() {
                                    return targets;
                                }
                            }
                        }
                    }
                    let text = util::node_text(child, source);
                    if let Some(caps) = brace_alias_re().captures(text) {
                        let prefix = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
                        let body = caps.get(2).map(|m| m.as_str()).unwrap_or("");
                        let targets: Vec<String> = body
                            .split(',')
                            .map(|s| s.split('#').next().unwrap_or("").trim())
                            .filter(|s| !s.is_empty())
                            .map(|s| format!("{prefix}.{s}"))
                            .collect();
                        if !targets.is_empty() {
                            return targets;
                        }
                    }
                    return vec![text.to_string()];
                }
                "identifier" => return vec![util::node_text(child, source).to_string()],
                "arguments" => {
                    let mut cursor = child.walk();
                    for inner in child.named_children(&mut cursor) {
                        {
                            if inner.kind() == "alias" {
                                return vec![util::node_text(inner, source).to_string()];
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Vec::new()
}

fn attribute_symbol_name(call_node: Node, source: &str) -> Option<String> {
    let args = call_arguments(call_node)?;
    {
        let mut cursor = args.walk();
        for child in args.named_children(&mut cursor) {
            match child.kind() {
                "binary_operator" => {
                    if let Some(left) = child.child_by_field_name("left") {
                        if left.kind() == "call" {
                            if let Some(target) = call_target(left, source) {
                                return Some(target);
                            }
                        }
                        if left.kind() == "identifier" {
                            return Some(util::node_text(left, source).to_string());
                        }
                    }
                }
                "call" => {
                    if let Some(target) = call_target(child, source) {
                        return Some(target);
                    }
                }
                "identifier" => return Some(util::node_text(child, source).to_string()),
                "arguments" => {
                    let mut cursor = child.walk();
                    for inner in child.named_children(&mut cursor) {
                        if inner.kind() == "binary_operator" {
                            if let Some(left) = inner.child_by_field_name("left") {
                                if left.kind() == "call" {
                                    if let Some(target) = call_target(left, source) {
                                        return Some(target);
                                    }
                                }
                                if left.kind() == "identifier" {
                                    return Some(util::node_text(left, source).to_string());
                                }
                            }
                        }
                        if inner.kind() == "call" {
                            return call_target(inner, source);
                        }
                        if inner.kind() == "identifier" {
                            return Some(util::node_text(inner, source).to_string());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    None
}

impl Extractor<'_> {
    fn walk_node<'tree>(&mut self, node: Node<'tree>, ctx: Option<&ModuleCtx>) {
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "call" => self.process_call(child, ctx),
                    "unary_operator" => self.process_attribute(child, ctx),
                    _ => self.walk_node(child, ctx),
                }
            }
        }
    }

    fn push_symbol(&mut self, symbol: ExtractedSymbol) -> usize {
        let idx = self.symbols.len();
        self.index_by_id.insert(symbol.symbol_id.clone(), idx);
        self.symbols.push(symbol);
        idx
    }

    fn has_symbol(&self, symbol_id: &str) -> bool {
        self.index_by_id.contains_key(symbol_id)
    }

    fn process_call<'tree>(&mut self, node: Node<'tree>, ctx: Option<&ModuleCtx>) {
        let Some(target) = call_target(node, self.source) else {
            self.walk_node(node, ctx);
            return;
        };

        if IMPORT_TARGETS.contains(&target.as_str()) {
            let line = node.start_position().row as i64 + 1;
            for module in extract_import_targets(node, self.source) {
                self.imports.push(ImportRef {
                    specifier: module,
                    line,
                });
            }
            return;
        }

        let Some((kind, meta)) = def_info(&target) else {
            self.walk_node(node, ctx);
            return;
        };

        if matches!(target.as_str(), "defmodule" | "defprotocol" | "defimpl") {
            let Some(name) = extract_module_name(node, self.source) else {
                return;
            };
            let fqn = match ctx {
                Some(parent) => format!("{}.{}", parent.fqn, name),
                None => name.clone(),
            };
            let symbol_id = trace_core::make_symbol_id(self.path, &fqn, kind);
            let parent_idx = ctx.map(|c| c.index);
            let idx = match self.index_by_id.get(&symbol_id).copied() {
                Some(existing) => existing,
                None => {
                    let mut sym = ExtractedSymbol::new(
                        self.path,
                        &name,
                        kind,
                        Some(fqn.clone()),
                        parent_idx,
                        first_line_signature(node, self.source),
                        node.start_byte(),
                        node.end_byte(),
                        node.start_position().row as i64 + 1,
                        node.end_position().row as i64 + 1,
                    );
                    sym.symbol_id = symbol_id;
                    sym.metadata = meta;
                    self.push_symbol(sym)
                }
            };
            let child_ctx = ModuleCtx { fqn, index: idx };
            self.walk_node(node, Some(&child_ctx));
            return;
        }

        if target == "defstruct" {
            let struct_name = match ctx {
                Some(parent) => format!("{}.defstruct", parent.fqn),
                None => "defstruct".to_string(),
            };
            let symbol_id = trace_core::make_symbol_id(self.path, &struct_name, "type");
            if !self.has_symbol(&symbol_id) {
                let mut sym = ExtractedSymbol::new(
                    self.path,
                    "defstruct",
                    "type",
                    Some(struct_name),
                    ctx.map(|c| c.index),
                    first_line_signature(node, self.source),
                    node.start_byte(),
                    node.end_byte(),
                    node.start_position().row as i64 + 1,
                    node.end_position().row as i64 + 1,
                );
                sym.symbol_id = symbol_id;
                sym.metadata = Some(json!({ "struct": true }));
                self.push_symbol(sym);
            }
            return;
        }

        let Some(func_name) = extract_function_name(node, self.source) else {
            return;
        };
        let fqn = match ctx {
            Some(parent) => format!("{}.{}", parent.fqn, func_name),
            None => func_name.clone(),
        };
        let symbol_id = trace_core::make_symbol_id(self.path, &fqn, "function");
        if !self.has_symbol(&symbol_id) {
            let mut sym = ExtractedSymbol::new(
                self.path,
                &func_name,
                "function",
                Some(fqn),
                ctx.map(|c| c.index),
                first_line_signature(node, self.source),
                node.start_byte(),
                node.end_byte(),
                node.start_position().row as i64 + 1,
                node.end_position().row as i64 + 1,
            );
            sym.symbol_id = symbol_id;
            sym.metadata = meta;
            self.push_symbol(sym);
        }
    }

    fn process_attribute<'tree>(&mut self, node: Node<'tree>, ctx: Option<&ModuleCtx>) {
        let Some(op) = node.child_by_field_name("operator") else {
            return;
        };
        if util::node_text(op, self.source) != "@" {
            return;
        }
        let Some(operand) = node
            .child_by_field_name("operand")
            .or_else(|| node.named_child(0))
        else {
            return;
        };

        let (attr_name, symbol_name) = if operand.kind() == "call" {
            let Some(target) = call_target(operand, self.source) else {
                return;
            };
            (target, attribute_symbol_name(operand, self.source))
        } else if operand.kind() == "identifier" {
            (util::node_text(operand, self.source).to_string(), None)
        } else {
            return;
        };

        let Some(symbol_name) = symbol_name else {
            return;
        };
        let fqn = match ctx {
            Some(parent) => format!("{}.{}", parent.fqn, symbol_name),
            None => symbol_name.clone(),
        };

        if let Some(meta) = type_attr_meta(&attr_name) {
            let symbol_id = trace_core::make_symbol_id(self.path, &fqn, "type");
            if !self.has_symbol(&symbol_id) {
                let mut sym = ExtractedSymbol::new(
                    self.path,
                    &symbol_name,
                    "type",
                    Some(fqn),
                    ctx.map(|c| c.index),
                    first_line_signature(node, self.source),
                    node.start_byte(),
                    node.end_byte(),
                    node.start_position().row as i64 + 1,
                    node.end_position().row as i64 + 1,
                );
                sym.symbol_id = symbol_id;
                sym.metadata = meta;
                self.push_symbol(sym);
            }
        } else if attr_name == "callback" {
            let symbol_id = trace_core::make_symbol_id(self.path, &fqn, "function");
            if !self.has_symbol(&symbol_id) {
                let mut sym = ExtractedSymbol::new(
                    self.path,
                    &symbol_name,
                    "function",
                    Some(fqn),
                    ctx.map(|c| c.index),
                    first_line_signature(node, self.source),
                    node.start_byte(),
                    node.end_byte(),
                    node.start_position().row as i64 + 1,
                    node.end_position().row as i64 + 1,
                );
                sym.symbol_id = symbol_id;
                sym.metadata = Some(json!({ "callback": true }));
                self.push_symbol(sym);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        ElixirPlugin.parse("lib/app.ex", src).unwrap()
    }

    #[test]
    fn extracts_module_functions_and_attributes() {
        let parsed = parse(
            "defmodule MyApp.App do\n\
             \x20 def hello(name) do\n\
             \x20   name\n\
             \x20 end\n\
             \x20 defp internal(x), do: x\n\
             \x20 defmacro my_macro(arg) do\n\
             \x20   arg\n\
             \x20 end\n\
             \x20 defstruct [:name]\n\
             \x20 @type user :: map()\n\
             \x20 @callback on_event(term()) :: :ok\n\
             end\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        let module = by_id("lib/app.ex::MyApp.App#class").expect("module");
        assert_eq!(module.kind, "class");
        assert_eq!(module.metadata, Some(json!({ "module": true })));

        let hello = by_id("lib/app.ex::MyApp.App.hello#function").expect("hello");
        assert_eq!(hello.parent_index, Some(0));
        assert_eq!(hello.kind, "function");

        let internal = by_id("lib/app.ex::MyApp.App.internal#function").expect("internal");
        assert_eq!(internal.metadata, Some(json!({ "private": true })));

        let mac = by_id("lib/app.ex::MyApp.App.my_macro#function").expect("macro");
        assert_eq!(mac.metadata, Some(json!({ "macro": true })));

        let defstruct = by_id("lib/app.ex::MyApp.App.defstruct#type").expect("defstruct");
        assert_eq!(defstruct.name, "defstruct");
        assert_eq!(defstruct.metadata, Some(json!({ "struct": true })));

        let ty = by_id("lib/app.ex::MyApp.App.user#type").expect("@type");
        assert_eq!(ty.kind, "type");

        let cb = by_id("lib/app.ex::MyApp.App.on_event#function").expect("@callback");
        assert_eq!(cb.metadata, Some(json!({ "callback": true })));
    }

    #[test]
    fn extracts_protocol_and_impl() {
        let parsed = parse(
            "defprotocol MyApp.Describable do\n  def describe(data)\nend\n\ndefimpl MyApp.Describable, for: Integer do\n  def describe(int), do: int\nend\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        assert!(by_id("lib/app.ex::MyApp.Describable#interface").is_some());
        let imp = by_id("lib/app.ex::MyApp.Describable#class").expect("defimpl");
        assert_eq!(imp.metadata, Some(json!({ "impl": true })));
    }

    #[test]
    fn extracts_all_import_kinds_and_expands_multi_alias() {
        let parsed = parse(
            "defmodule MyApp.Web do\n\
             \x20 alias MyApp.Accounts\n\
             \x20 alias MyApp.Controllers.{UserController, PostController}\n\
             \x20 import MyApp.Helpers, only: [format_date: 1]\n\
             \x20 use GenServer\n\
             \x20 require Logger\n\
             end\n",
        );
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert!(specs.contains(&"MyApp.Accounts"));
        assert!(specs.contains(&"MyApp.Controllers.UserController"));
        assert!(specs.contains(&"MyApp.Controllers.PostController"));
        assert!(specs.contains(&"MyApp.Helpers"));
        assert!(specs.contains(&"GenServer"));
        assert!(specs.contains(&"Logger"));
        assert_eq!(specs.len(), 6);
    }

    #[test]
    fn ignores_comments_inside_multi_alias() {
        let parsed = parse(
            "defmodule MyApp.Router do\n\
             \x20 alias MyApp.Controllers.{\n\
             \x20   # Primary\n\
             \x20   UserController,\n\
             \x20   # Secondary\n\
             \x20   PostController\n\
             \x20 }\n\
             end\n",
        );
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(
            specs,
            vec![
                "MyApp.Controllers.UserController",
                "MyApp.Controllers.PostController"
            ]
        );
    }

    #[test]
    fn handles_nested_modules_and_fqns() {
        let parsed = parse(
            "defmodule Outer do\n  defmodule Inner do\n    def inner_fn do\n      :ok\n    end\n  end\nend\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        let outer = by_id("lib/app.ex::Outer#class").expect("outer");
        assert_eq!(outer.fqn.as_deref(), Some("Outer"));
        let inner = by_id("lib/app.ex::Outer.Inner#class").expect("inner");
        assert_eq!(inner.fqn.as_deref(), Some("Outer.Inner"));
        assert_eq!(inner.parent_index, Some(0));
        let func = by_id("lib/app.ex::Outer.Inner.inner_fn#function").expect("fn");
        assert_eq!(func.parent_index, Some(1));
    }
}
