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
    let mut kept: Vec<usize> = Vec::new();
    let mut symbols = Vec::new();
    for (old_idx, sym) in parsed.symbols.iter().enumerate() {
        if sym.parent_index.is_some() {
            continue;
        }
        kept.push(old_idx);
        let mut next = sym.clone();
        if let Some(rest) = sym.symbol_id.strip_prefix(fake_path) {
            next.symbol_id = format!("{file_path}{rest}");
        }
        next.byte_start += byte_offset;
        next.byte_end += byte_offset;
        next.line_start += line_offset;
        next.line_end += line_offset;
        next.parent_index = None;
        symbols.push(next);
    }

    let old_to_new = |old: usize| -> Option<usize> { kept.iter().position(|&i| i == old) };
    let mut calls = Vec::new();
    let mut module_calls = Vec::new();
    for call in &parsed.calls {
        let mut next = call.clone();
        next.line += line_offset;
        match call.caller_index {
            None => module_calls.push(next),
            Some(old) => {
                if let Some(new_idx) = old_to_new(old) {
                    next.caller_index = Some(new_idx);
                    calls.push(next);
                }
            }
        }
    }
    let imports = parsed
        .imports
        .into_iter()
        .map(|mut import| {
            import.line += line_offset;
            import
        })
        .collect();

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
