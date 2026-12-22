// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Perl language plugin (regex-based).
//!
//! Mirrors `src/indexer/plugins/language/perl/index.ts` (regex-base config):
//! - `package Name;` → namespace
//! - `sub name` → function
//! - `use Module` / `require Module` → imports

use std::sync::OnceLock;

use regex::Regex;
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result};

use crate::util;
use crate::LanguagePlugin;

fn package_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)^\s*package\s+([a-zA-Z_][a-zA-Z0-9_:]*)\s*;").expect("perl package regex")
    })
}

fn sub_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)^\s*sub\s+([a-zA-Z_][a-zA-Z0-9_]*)\b").expect("perl sub regex")
    })
}

fn use_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)^\s*use\s+([a-zA-Z_][a-zA-Z0-9_:]*)").expect("perl use regex")
    })
}

fn require_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?m)^\s*require\s+["']?([a-zA-Z_][a-zA-Z0-9_/.:]*)"#)
            .expect("perl require regex")
    })
}

/// Regex-based plugin for Perl (`.pl`, `.pm`, `.t`).
pub struct PerlPlugin;

impl LanguagePlugin for PerlPlugin {
    fn name(&self) -> &'static str {
        "perl"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Perl]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let lines = util::LineIndex::new(source);
        let mut symbols = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for (re, kind) in [(package_re(), "namespace"), (sub_re(), "function")] {
            for caps in re.captures_iter(source) {
                let Some(m) = caps.get(1) else { continue };
                let name = m.as_str();
                let full = caps.get(0).expect("full match");
                let symbol_id = trace_core::make_symbol_id(path, name, kind);
                if !seen.insert(symbol_id.clone()) {
                    continue;
                }
                let mut sym = ExtractedSymbol::new(
                    path,
                    name,
                    kind,
                    Some(name.to_string()),
                    None,
                    util::regex_signature(full.as_str(), 120),
                    full.start(),
                    full.end(),
                    lines.line_at(full.start()),
                    lines.line_at(full.end()),
                );
                sym.symbol_id = symbol_id;
                symbols.push(sym);
            }
        }

        let mut imports = Vec::new();
        for re in [use_re(), require_re()] {
            for caps in re.captures_iter(source) {
                let Some(m) = caps.get(1) else { continue };
                let full = caps.get(0).expect("full match");
                imports.push(ImportRef {
                    specifier: m.as_str().to_string(),
                    line: lines.line_at(full.start()),
                });
            }
        }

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
        PerlPlugin.parse("lib/Module.pm", src).unwrap()
    }

    #[test]
    fn extracts_package_and_sub() {
        let parsed = parse(
            "package My::Module;\n\nsub process_data {\n  my ($arg) = @_;\n  return $arg;\n}\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

        let pkg = by_id("lib/Module.pm::My::Module#namespace").expect("package");
        assert_eq!(pkg.kind, "namespace");
        assert_eq!(pkg.signature.as_deref(), Some("package My::Module;"));
        let sub = by_id("lib/Module.pm::process_data#function").expect("sub");
        assert_eq!(sub.kind, "function");
        // `^\s*` in the regex-base pattern can consume the preceding blank
        // line, mirroring the TS behavior.
        assert!(sub.signature.is_none());
        assert_eq!(sub.line_start, 2);
    }

    #[test]
    fn extracts_use_and_require_imports() {
        let parsed = parse("use strict;\nuse My::Module;\nrequire \"lib/helper.pl\";\n");
        let specs: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(specs, vec!["strict", "My::Module", "lib/helper.pl"]);
        assert_eq!(parsed.imports[1].line, 2);
    }
}
