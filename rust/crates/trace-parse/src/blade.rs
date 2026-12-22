// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Blade language plugin (regex/table based).
//!
//! Mirrors `src/indexer/plugins/language/blade/index.ts`: sections/components/
//! push/slot symbols (kind `property`, metadata `directive`) and
//! extends/include/livewire import references.
//!
//! Extension resolution: `.blade.php` is routed here by longest-suffix match
//! (the TS registry's last-dot lookup resolves it to `.php`, which is the
//! documented unreachable-plugin pitfall; the Rust registry fixes this).

use serde_json::json;
use trace_core::{Language, ParsedFile, Result};

use crate::regex_base::{self, ImportPattern, SymbolPattern};
use crate::LanguagePlugin;

const SYMBOL_PATTERNS: &[(&str, &str)] = &[
    ("section", r"(?m)@section\s*\(\s*'([^']+)'\s*\)"),
    ("component", r"(?m)@component\s*\(\s*'([^']+)'\s*\)"),
    ("push", r"(?m)@push\s*\(\s*'([^']+)'\s*\)"),
    ("slot", r"(?m)@slot\s*\(\s*'([^']+)'\s*\)"),
];

const IMPORT_PATTERNS: &[&str] = &[
    r"(?m)@extends\s*\(\s*'([^']+)'\s*\)",
    r"(?m)@include\s*\(\s*'([^']+)'\s*\)",
    r"(?m)@livewire\s*\(\s*'([^']+)'\s*\)",
];

/// Regex plugin for Laravel Blade templates (`.blade.php`).
pub struct BladePlugin;

impl LanguagePlugin for BladePlugin {
    fn name(&self) -> &'static str {
        "blade"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Blade]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let line_starts = regex_base::line_index(source);
        let patterns: Vec<SymbolPattern<'_>> = SYMBOL_PATTERNS
            .iter()
            .map(|(directive, pattern)| SymbolPattern {
                kind: "property",
                pattern,
                meta: Some(json!({ "directive": directive })),
            })
            .collect();
        let imports_patterns: Vec<ImportPattern<'_>> = IMPORT_PATTERNS
            .iter()
            .map(|pattern| ImportPattern { pattern })
            .collect();

        let mut symbols = Vec::new();
        regex_base::collect_symbols(path, source, &line_starts, &patterns, &mut symbols)?;
        let mut imports = Vec::new();
        regex_base::collect_imports(source, &line_starts, &imports_patterns, &mut imports)?;
        Ok(ParsedFile {
            symbols,
            calls: Vec::new(),
            imports,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        BladePlugin
            .parse("resources/views/users/index.blade.php", src)
            .unwrap()
    }

    #[test]
    fn extracts_directive_symbols_and_imports() {
        let parsed = parse(
            "@extends('layouts.app')\n@section('content')\n@component('alert')\n@push('scripts')\n@slot('footer')\n@include('partials.header')\n@livewire('counter')\n",
        );
        let props: Vec<(&str, &str)> = parsed
            .symbols
            .iter()
            .map(|s| {
                (
                    s.name.as_str(),
                    s.metadata.as_ref().unwrap()["directive"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            props,
            vec![
                ("content", "section"),
                ("alert", "component"),
                ("scripts", "push"),
                ("footer", "slot"),
            ]
        );
        assert!(parsed.symbols.iter().all(|s| s.kind == "property"));
        assert_eq!(
            parsed.symbols[0].symbol_id,
            "resources/views/users/index.blade.php::content#property"
        );
        assert_eq!(parsed.symbols[0].line_start, 2);
        let modules: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(modules, vec!["layouts.app", "partials.header", "counter"]);
    }
}
