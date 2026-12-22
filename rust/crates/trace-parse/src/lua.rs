// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Lua language plugin (tree-sitter-lua + regex fallbacks).
//!
//! Mirrors `src/indexer/plugins/language/lua/index.ts`:
//! - global/local functions → function (local carries `local: true`)
//! - `Module.name` / `Module:name` functions and `Module.name = function`
//!   assignments → method (`selfMethod: true` for `:` syntax)
//! - `local name = ...` → variable (`local: true`)
//! - Lua-aware `require`/`pcall(require, ...)` scanner → imports
//!
//! The TS plugin used regex fallbacks because the WASM grammar corrupted state
//! after the first parse. The Rust crate grammar is stable, so tree-sitter
//! extraction covers top-level function declarations directly while the same
//! regex passes fill in the remaining constructs (table-field assignments,
//! local variables, edge cases).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::json;
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};
use tree_sitter::{Language as TsLanguage, Node, Parser};

use crate::util;
use crate::LanguagePlugin;

/// Tree-sitter + regex plugin for Lua (`.lua`, `.luau`).
pub struct LuaPlugin;

impl LanguagePlugin for LuaPlugin {
    fn name(&self) -> &'static str {
        "lua"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Lua]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let language: TsLanguage = tree_sitter_lua::LANGUAGE.into();
        let mut parser = Parser::new();
        parser
            .set_language(&language)
            .map_err(|e| TraceError::Parse(format!("set_language: {e}")))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| TraceError::Parse(format!("failed to parse {path}")))?;

        let mut ex = Extractor {
            path,
            source,
            lines: util::LineIndex::new(source),
            symbols: Vec::new(),
            seen: HashSet::new(),
            pending_parents: Vec::new(),
        };

        // Tree-sitter pass: top-level function declarations.
        let root = tree.root_node();
        for i in 0..root.named_child_count() {
            if let Some(child) = root.named_child(i as u32) {
                if child.kind() == "function_declaration" {
                    ex.extract_function_declaration(child);
                }
            }
        }

        // Regex fallbacks (same order as the TS plugin).
        ex.extract_module_methods();
        ex.extract_local_functions();
        ex.extract_global_functions();
        ex.extract_table_field_assignments();
        ex.extract_local_variables();

        // Resolve method → owning table variable when both were extracted.
        let index_by_id: HashMap<String, usize> = ex
            .symbols
            .iter()
            .enumerate()
            .map(|(i, s)| (s.symbol_id.clone(), i))
            .collect();
        for (idx, parent_id) in &ex.pending_parents {
            if let Some(parent_idx) = index_by_id.get(parent_id) {
                ex.symbols[*idx].parent_index = Some(*parent_idx);
            }
        }

        let imports = extract_require_imports(source);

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
    lines: util::LineIndex,
    symbols: Vec<ExtractedSymbol>,
    seen: HashSet<String>,
    pending_parents: Vec<(usize, String)>,
}

fn first_line_signature(node: Node, source: &str) -> Option<String> {
    let text = util::node_text(node, source);
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        None
    } else {
        Some(line.to_string())
    }
}

impl Extractor<'_> {
    fn push_symbol(&mut self, mut symbol: ExtractedSymbol, parent_id: Option<String>) -> bool {
        if !self.seen.insert(symbol.symbol_id.clone()) {
            return false;
        }
        // The TS Lua plugin emits symbols without an fqn (RawSymbol omits it).
        symbol.fqn = None;
        if let Some(parent_id) = parent_id {
            let idx = self.symbols.len();
            self.pending_parents.push((idx, parent_id));
        }
        symbol.parent_index = None;
        self.symbols.push(symbol);
        true
    }

    fn extract_function_declaration(&mut self, node: Node) {
        let is_local = (0..node.child_count()).any(|i| {
            node.child(i)
                .map(|c| !c.is_named() && c.kind() == "local")
                .unwrap_or(false)
        });
        let name_node = node.child_by_field_name("name").or_else(|| {
            (0..node.named_child_count()).find_map(|i| {
                let c = node.named_child(i as u32)?;
                matches!(
                    c.kind(),
                    "identifier" | "dot_index_expression" | "method_index_expression"
                )
                .then_some(c)
            })
        });
        let Some(name_node) = name_node else {
            return;
        };
        let signature = first_line_signature(node, self.source);
        let line_start = node.start_position().row as i64 + 1;
        let line_end = node.end_position().row as i64 + 1;

        match name_node.kind() {
            "identifier" => {
                let name = util::node_text(name_node, self.source).to_string();
                let symbol_id = trace_core::make_symbol_id(self.path, &name, "function");
                let mut sym = ExtractedSymbol::new(
                    self.path,
                    &name,
                    "function",
                    Some(name.clone()),
                    None,
                    signature,
                    node.start_byte(),
                    node.end_byte(),
                    line_start,
                    line_end,
                );
                sym.symbol_id = symbol_id;
                if is_local {
                    sym.metadata = Some(json!({ "local": true }));
                }
                self.push_symbol(sym, None);
            }
            "dot_index_expression" | "method_index_expression" => {
                let named: Vec<Node> = (0..name_node.named_child_count())
                    .filter_map(|i| name_node.named_child(i as u32))
                    .collect();
                if named.len() < 2 {
                    return;
                }
                let table_name = util::node_text(named[0], self.source).to_string();
                let member_name = util::node_text(named[named.len() - 1], self.source).to_string();
                let is_colon = name_node.kind() == "method_index_expression";
                let symbol_id = format!("{}::{}.{}#method", self.path, table_name, member_name);
                let mut sym = ExtractedSymbol::new(
                    self.path,
                    &member_name,
                    "method",
                    Some(format!("{table_name}.{member_name}")),
                    None,
                    signature,
                    node.start_byte(),
                    node.end_byte(),
                    line_start,
                    line_end,
                );
                sym.symbol_id = symbol_id;
                if is_colon {
                    sym.metadata = Some(json!({ "selfMethod": true }));
                }
                let parent_id = format!("{}::{table_name}#variable", self.path);
                self.push_symbol(sym, Some(parent_id));
            }
            _ => {}
        }
    }

    fn extract_module_methods(&mut self) {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| {
            Regex::new(r"\bfunction\s+([a-zA-Z_][a-zA-Z0-9_]*)([.:])([a-zA-Z_][a-zA-Z0-9_]*)\s*\(")
                .expect("lua module method regex")
        });
        for caps in re.captures_iter(self.source) {
            let full = caps.get(0).expect("full");
            let table = caps.get(1).expect("table").as_str();
            let sep = caps.get(2).expect("sep").as_str();
            let member = caps.get(3).expect("member").as_str();
            let symbol_id = format!("{}::{}.{}#method", self.path, table, member);
            let line = self.lines.line_at(full.start());
            let mut sym = ExtractedSymbol::new(
                self.path,
                member,
                "method",
                Some(format!("{table}.{member}")),
                None,
                Some(full.as_str().to_string()),
                full.start(),
                full.end(),
                line,
                line,
            );
            sym.symbol_id = symbol_id;
            if sep == ":" {
                sym.metadata = Some(json!({ "selfMethod": true }));
            }
            let parent_id = format!("{}::{table}#variable", self.path);
            self.push_symbol(sym, Some(parent_id));
        }
    }

    fn extract_local_functions(&mut self) {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| {
            Regex::new(r"\blocal\s+function\s+([a-zA-Z_][a-zA-Z0-9_]*)\s*\(")
                .expect("lua local function regex")
        });
        for caps in re.captures_iter(self.source) {
            let full = caps.get(0).expect("full");
            let name = caps.get(1).expect("name").as_str();
            let symbol_id = trace_core::make_symbol_id(self.path, name, "function");
            let line = self.lines.line_at(full.start());
            let mut sym = ExtractedSymbol::new(
                self.path,
                name,
                "function",
                Some(name.to_string()),
                None,
                Some(full.as_str().to_string()),
                full.start(),
                full.end(),
                line,
                line,
            );
            sym.symbol_id = symbol_id;
            sym.metadata = Some(json!({ "local": true }));
            self.push_symbol(sym, None);
        }
    }

    fn extract_global_functions(&mut self) {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| {
            Regex::new(r"\bfunction\s+([a-zA-Z_][a-zA-Z0-9_]*)\s*\(")
                .expect("lua global function regex")
        });
        for caps in re.captures_iter(self.source) {
            let full = caps.get(0).expect("full");
            let name = caps.get(1).expect("name").as_str();
            let symbol_id = trace_core::make_symbol_id(self.path, name, "function");
            let line = self.lines.line_at(full.start());
            let mut sym = ExtractedSymbol::new(
                self.path,
                name,
                "function",
                Some(name.to_string()),
                None,
                Some(full.as_str().to_string()),
                full.start(),
                full.end(),
                line,
                line,
            );
            sym.symbol_id = symbol_id;
            self.push_symbol(sym, None);
        }
    }

    fn extract_table_field_assignments(&mut self) {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| {
            Regex::new(
                r"\b([a-zA-Z_][a-zA-Z0-9_]*)[.:]\s*([a-zA-Z_][a-zA-Z0-9_]*)\s*=\s*function\s*\(",
            )
            .expect("lua table field regex")
        });
        for caps in re.captures_iter(self.source) {
            let full = caps.get(0).expect("full");
            let table = caps.get(1).expect("table").as_str();
            let member = caps.get(2).expect("member").as_str();
            let symbol_id = format!("{}::{}.{}#method", self.path, table, member);
            let line = self.lines.line_at(full.start());
            let mut sym = ExtractedSymbol::new(
                self.path,
                member,
                "method",
                Some(format!("{table}.{member}")),
                None,
                Some(full.as_str().to_string()),
                full.start(),
                full.end(),
                line,
                line,
            );
            sym.symbol_id = symbol_id;
            let parent_id = format!("{}::{table}#variable", self.path);
            self.push_symbol(sym, Some(parent_id));
        }
    }

    fn extract_local_variables(&mut self) {
        static RE: OnceLock<Regex> = OnceLock::new();
        let re = RE.get_or_init(|| {
            Regex::new(r"\blocal\s+([a-zA-Z_][a-zA-Z0-9_]*)\s*=").expect("lua local variable regex")
        });
        for caps in re.captures_iter(self.source) {
            let full = caps.get(0).expect("full");
            let name = caps.get(1).expect("name").as_str();
            if name == "function" {
                continue;
            }
            let symbol_id = trace_core::make_symbol_id(self.path, name, "variable");
            let line = self.lines.line_at(full.start());
            let mut sym = ExtractedSymbol::new(
                self.path,
                name,
                "variable",
                Some(name.to_string()),
                None,
                Some(full.as_str().to_string()),
                full.start(),
                full.end(),
                line,
                line,
            );
            sym.symbol_id = symbol_id;
            sym.metadata = Some(json!({ "local": true }));
            self.push_symbol(sym, None);
        }
    }
}

// ── Lua-aware require() scanner (ported from lua/index.ts) ────────────────

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn match_long_open(bytes: &[u8], pos: usize) -> Option<(String, usize)> {
    if bytes.get(pos) != Some(&b'[') {
        return None;
    }
    let mut j = pos + 1;
    while bytes.get(j) == Some(&b'=') {
        j += 1;
    }
    if bytes.get(j) != Some(&b'[') {
        return None;
    }
    let equals = String::from_utf8_lossy(&bytes[pos + 1..j]).into_owned();
    Some((equals, j - pos + 1))
}

fn find_long_close(bytes: &[u8], open_end: usize, equals: &str) -> Option<usize> {
    let pattern = format!("]{equals}]");
    let needle = pattern.as_bytes();
    if needle.is_empty() || open_end >= bytes.len() {
        return None;
    }
    bytes[open_end..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|idx| open_end + idx)
}

fn parse_quoted(bytes: &[u8], pos: usize) -> Option<(String, usize)> {
    let q = *bytes.get(pos)?;
    if q != b'"' && q != b'\'' {
        return None;
    }
    let n = bytes.len();
    let mut j = pos + 1;
    while j < n {
        let c = bytes[j];
        if c == b'\\' && j + 1 < n {
            j += 2;
            continue;
        }
        if c == q {
            return Some((
                String::from_utf8_lossy(&bytes[pos + 1..j]).into_owned(),
                j + 1,
            ));
        }
        if c == b'\n' || c == b'\r' {
            return None;
        }
        j += 1;
    }
    None
}

fn parse_long_literal(bytes: &[u8], pos: usize) -> Option<(String, usize)> {
    let (equals, open_len) = match_long_open(bytes, pos)?;
    let idx = find_long_close(bytes, pos + open_len, &equals)?;
    Some((
        String::from_utf8_lossy(&bytes[pos + open_len..idx]).into_owned(),
        idx + equals.len() + 2,
    ))
}

fn skip_spaces(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && is_space(bytes[pos]) {
        pos += 1;
    }
    pos
}

fn parse_require_call(
    bytes: &[u8],
    pos: usize,
    push: &mut dyn FnMut(String, usize),
) -> Option<usize> {
    let mut j = skip_spaces(bytes, pos);
    if bytes.get(j) == Some(&b'(') {
        j = skip_spaces(bytes, j + 1);
    }
    let lit = match bytes.get(j) {
        Some(b'"') | Some(b'\'') => parse_quoted(bytes, j),
        Some(b'[') => parse_long_literal(bytes, j),
        _ => None,
    }?;
    push(lit.0, j);
    Some(lit.1)
}

fn parse_pcall_require(
    bytes: &[u8],
    pos: usize,
    push: &mut dyn FnMut(String, usize),
) -> Option<usize> {
    let n = bytes.len();
    let mut j = skip_spaces(bytes, pos);
    if bytes.get(j) != Some(&b'(') {
        return None;
    }
    j = skip_spaces(bytes, j + 1);
    if bytes.get(j..j + 7) != Some(b"require") {
        return None;
    }
    if j + 7 < n && is_ident_char(bytes[j + 7]) {
        return None;
    }
    j = skip_spaces(bytes, j + 7);
    if bytes.get(j) != Some(&b',') {
        return None;
    }
    j = skip_spaces(bytes, j + 1);
    let lit = match bytes.get(j) {
        Some(b'"') | Some(b'\'') => parse_quoted(bytes, j),
        Some(b'[') => parse_long_literal(bytes, j),
        _ => None,
    }?;
    push(lit.0, j);
    Some(lit.1)
}

fn extract_require_imports(source: &str) -> Vec<ImportRef> {
    let lines = util::LineIndex::new(source);
    let bytes = source.as_bytes();
    let n = bytes.len();
    let mut imports = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut modules: Vec<(String, usize)> = Vec::new();

    let mut i = 0;
    while i < n {
        let c = bytes[i];

        // Comments: long `--[[ ]]` / `--[=[ ]=]` first, else short `--` to EOL.
        if c == b'-' && bytes.get(i + 1) == Some(&b'-') {
            if bytes.get(i + 2) == Some(&b'[') {
                if let Some((equals, open_len)) = match_long_open(bytes, i + 2) {
                    if let Some(idx) = find_long_close(bytes, i + 2 + open_len, &equals) {
                        i = idx + equals.len() + 2;
                        continue;
                    }
                }
            }
            i = match bytes[i + 2..].iter().position(|&b| b == b'\n') {
                Some(rel) => i + 2 + rel + 1,
                None => n,
            };
            continue;
        }

        // Quoted strings are never code.
        if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            while j < n {
                let d = bytes[j];
                if d == b'\\' && j + 1 < n {
                    j += 2;
                    continue;
                }
                if d == c {
                    j += 1;
                    break;
                }
                if d == b'\n' || d == b'\r' {
                    break;
                }
                j += 1;
            }
            i = j;
            continue;
        }

        // Long-bracket strings are never code.
        if c == b'[' {
            if let Some((equals, open_len)) = match_long_open(bytes, i) {
                i = match find_long_close(bytes, i + open_len, &equals) {
                    Some(idx) => idx + equals.len() + 2,
                    None => i + open_len,
                };
                continue;
            }
        }

        // Words in code position.
        if is_ident_char(c) && (i == 0 || !is_ident_char(bytes[i - 1])) {
            let mut j = i;
            while j < n && is_ident_char(bytes[j]) {
                j += 1;
            }
            let word = &source[i..j];
            if word == "require" {
                let word_start = i;
                i = parse_require_call(bytes, j, &mut |m, lit_pos| {
                    modules.push((m, lit_pos.min(word_start)));
                })
                .unwrap_or(j);
                continue;
            }
            if word == "pcall" {
                let word_start = i;
                i = parse_pcall_require(bytes, j, &mut |m, _lit_pos| {
                    modules.push((m, word_start));
                })
                .unwrap_or(j);
                continue;
            }
            i = j;
            continue;
        }

        i += 1;
    }

    for (module, pos) in modules {
        let m = module.trim().to_string();
        if m.is_empty() || !seen.insert(m.clone()) {
            continue;
        }
        imports.push(ImportRef {
            specifier: m,
            line: lines.line_at(pos),
        });
    }
    imports
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        LuaPlugin.parse("src/main.lua", src).unwrap()
    }

    #[test]
    fn extracts_global_local_and_module_functions() {
        let parsed = parse(
            "local M = {}\nfunction greet(name)\n  print(name)\nend\nlocal function helper(x)\n  return x\nend\nfunction MyMod.init(self)\nend\nfunction MyMod:update(dt)\nend\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        assert!(by_id("src/main.lua::greet#function").is_some());
        let helper = by_id("src/main.lua::helper#function").expect("local helper");
        assert_eq!(helper.metadata, Some(json!({ "local": true })));
        let init = by_id("src/main.lua::MyMod.init#method").expect("init method");
        assert_eq!(init.name, "init");
        let update = by_id("src/main.lua::MyMod.update#method").expect("update method");
        assert_eq!(update.metadata, Some(json!({ "selfMethod": true })));
        let table = by_id("src/main.lua::M#variable").expect("local M");
        assert_eq!(table.kind, "variable");
    }

    #[test]
    fn extracts_table_field_function_assignments() {
        let parsed = parse("local M = {}\nM.run = function(x)\n  return x\nend\n");
        let run = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id == "src/main.lua::M.run#method")
            .expect("M.run");
        let m_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/main.lua::M#variable")
            .expect("M variable");
        assert_eq!(run.parent_index, Some(m_idx));
    }

    #[test]
    fn extracts_require_variants_and_ignores_comments_and_strings() {
        let parsed = parse(
            "local a = require(\"module.a\")\nlocal b = require 'module.b'\nlocal c = require \"module.c\"\nlocal ok, d = pcall(require, \"optional_mod\")\nlocal g = require [[module.g]]\n-- local ignored = require(\"ignored.one\")\n--[[ local ignored2 = require \"ignored.two\" ]]\nlocal marker = \"--not a comment\"; local real = require(\"real.mod\")\nlocal text = [[\nrequire(\"phantom.mod\")\n]]\nlocal ok2 = require(\"kept.mod\") -- trailing require(\"trailing.phantom\")\n",
        );
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        for expected in [
            "module.a",
            "module.b",
            "module.c",
            "optional_mod",
            "module.g",
            "real.mod",
            "kept.mod",
        ] {
            assert!(specs.contains(&expected), "missing {expected}: {specs:?}");
        }
        for absent in [
            "ignored.one",
            "ignored.two",
            "phantom.mod",
            "trailing.phantom",
        ] {
            assert!(
                !specs.contains(&absent),
                "should ignore {absent}: {specs:?}"
            );
        }
    }
}
