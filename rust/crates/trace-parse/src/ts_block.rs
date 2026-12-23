// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared TypeScript/JavaScript block parsing for SFC plugins (Vue, Astro).
//!
//! Reuses the tree-sitter TypeScript plugin on a synthetic `.ts`/`.js` path,
//! then remaps symbol ids, byte offsets and line numbers into the enclosing
//! single-file component.

use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result};

use crate::LanguagePlugin;

pub struct BlockParse {
    /// Top-level symbols remapped to the real file path with absolute spans.
    pub symbols: Vec<ExtractedSymbol>,
    /// Calls attributed to top-level symbols, remapped to absolute lines and
    /// indices into `symbols`.
    pub calls: Vec<CallSite>,
    /// Calls at block/module level (caller_index is None).
    pub module_calls: Vec<CallSite>,
    pub imports: Vec<ImportRef>,
}

/// Parse a script/frontmatter block. `language` should be TypeScript
/// (`.ts`, also used for tsx per the TS plugins) or JavaScript (`.js`).
pub fn parse_block(
    file_path: &str,
    content: &str,
    language: Language,
    byte_offset: usize,
    line_offset: i64,
) -> Result<BlockParse> {
    let fake_path = match language {
        Language::JavaScript => "__block__.js",
        _ => "__block__.ts",
    };
    let parsed: ParsedFile = crate::typescript::TypeScriptPlugin.parse(fake_path, content)?;

    // Keep top-level symbols only; nested members would need parent remapping
    // and the TS Vue/Astro plugins only extract top-level declarations.
    let mut old_to_new: Vec<Option<usize>> = vec![None; parsed.symbols.len()];
    let mut symbols = Vec::with_capacity(parsed.symbols.len());
    for (old_idx, mut sym) in parsed.symbols.into_iter().enumerate() {
        if sym.parent_index.is_some() {
            continue;
        }
        if let Some(rest) = sym.symbol_id.strip_prefix(fake_path) {
            let mut symbol_id = String::with_capacity(file_path.len() + rest.len());
            symbol_id.push_str(file_path);
            symbol_id.push_str(rest);
            sym.symbol_id = symbol_id;
        }
        sym.byte_start += byte_offset;
        sym.byte_end += byte_offset;
        sym.line_start += line_offset;
        sym.line_end += line_offset;
        sym.parent_index = None;
        old_to_new[old_idx] = Some(symbols.len());
        symbols.push(sym);
    }

    let mut calls = Vec::with_capacity(parsed.calls.len());
    let mut module_calls = Vec::new();
    for mut call in parsed.calls {
        call.line += line_offset;
        match call.caller_index {
            None => module_calls.push(call),
            Some(old) => {
                if let Some(new_idx) = old_to_new.get(old).copied().flatten() {
                    call.caller_index = Some(new_idx);
                    calls.push(call);
                }
            }
        }
    }
    let mut imports = Vec::with_capacity(parsed.imports.len());
    for mut import in parsed.imports {
        import.line += line_offset;
        imports.push(import);
    }

    Ok(BlockParse {
        symbols,
        calls,
        module_calls,
        imports,
    })
}

/// Append a block's symbol-attributed calls with caller indices shifted by
/// `symbol_base` (the index where the block's symbols were appended).
pub fn append_block_calls(
    parse_calls: Vec<CallSite>,
    symbol_base: usize,
    calls: &mut Vec<CallSite>,
) {
    for mut call in parse_calls {
        if let Some(idx) = call.caller_index {
            call.caller_index = Some(symbol_base + idx);
        }
        calls.push(call);
    }
}
