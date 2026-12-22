// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! EJS language plugin (regex/table based).
//!
//! Mirrors `src/indexer/plugins/language/ejs/index.ts`: function declarations
//! and const bindings inside `<% %>` scriptlet blocks, plus `include(...)`
//! import references.

use trace_core::{Language, ParsedFile, Result};

use crate::regex_base::{self, ImportPattern, SymbolPattern};
use crate::LanguagePlugin;

/// Regex plugin for EJS templates (`.ejs`).
pub struct EjsPlugin;

impl LanguagePlugin for EjsPlugin {
    fn name(&self) -> &'static str {
        "ejs"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Ejs]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let line_starts = regex_base::line_index(source);
        let patterns = [
            SymbolPattern {
                kind: "function",
                pattern: r"(?m)<%[=-]?\s*function\s+(\w+)",
                meta: None,
            },
            SymbolPattern {
                kind: "variable",
                pattern: r"(?m)<%[=-]?\s*const\s+(\w+)\s*=",
                meta: None,
            },
        ];
        let import_patterns = [ImportPattern {
            pattern: r#"(?m)include\s*\(\s*['"]([^'"]+)['"]\s*\)"#,
        }];
        let mut symbols = Vec::new();
        regex_base::collect_symbols(path, source, &line_starts, &patterns, &mut symbols)?;
        let mut imports = Vec::new();
        regex_base::collect_imports(source, &line_starts, &import_patterns, &mut imports)?;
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

    #[test]
    fn extracts_function_const_and_include() {
        let src = "<%- include('partials/header') %>\n<% function formatDate(d) {} %>\n<%= const title = 'Hello' %>\n";
        let parsed = EjsPlugin.parse("views/page.ejs", src).unwrap();
        let names: Vec<(&str, &str)> = parsed
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert_eq!(
            names,
            vec![("formatDate", "function"), ("title", "variable")]
        );
        assert_eq!(parsed.imports[0].specifier, "partials/header");
        assert_eq!(parsed.imports[0].line, 1);
    }
}
