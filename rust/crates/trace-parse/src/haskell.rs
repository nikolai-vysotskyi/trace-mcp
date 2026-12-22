// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Haskell language plugin (regex-based).
//!
//! Mirrors `src/indexer/plugins/language/haskell/index.ts` (regex-base config):
//! modules, data/newtype/type aliases, type classes, instances, top-level type
//! signatures, data constructors, and `import` edges.

use std::sync::OnceLock;

use regex::Regex;
use serde_json::json;
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result};

use crate::util;
use crate::LanguagePlugin;

struct PatternSpec {
    kind: &'static str,
    re: &'static Regex,
    meta: Option<serde_json::Value>,
    /// Drop a match when the captured name equals this token (replaces a
    /// negative lookahead unsupported by the Rust regex crate).
    reject_capture: Option<&'static str>,
}

macro_rules! pattern {
    ($fn_name:ident, $re:literal) => {
        fn $fn_name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new($re).expect("haskell symbol regex"))
        }
    };
}

pattern!(module_re, r"(?m)^\s*module\s+([A-Za-z0-9_.]+)");
pattern!(data_re, r"(?m)^\s*data\s+([A-Za-z0-9_]+)");
pattern!(newtype_re, r"(?m)^\s*newtype\s+([A-Za-z0-9_]+)");
pattern!(type_alias_re, r"(?m)^\s*type\s+([A-Za-z0-9_]+)");
pattern!(type_family_re, r"(?m)^\s*type\s+family\s+([A-Za-z0-9_]+)");
pattern!(class_re, r"(?m)^\s*class\s+(?:.*=>\s*)?([A-Za-z0-9_]+)");
pattern!(
    instance_re,
    r"(?m)^\s*instance\s+(?:.*=>\s*)?([A-Za-z0-9_]+)"
);
pattern!(signature_re, r"(?m)^([a-z_][A-Za-z0-9_]*)\s*::\s*.+");
pattern!(
    constructor_re,
    r"(?m)^\s*data\s+[A-Za-z0-9_]+[^=]*=\s*([A-Z][A-Za-z0-9_]*)"
);
pattern!(
    import_re,
    r"(?m)^\s*import\s+(?:qualified\s+)?([A-Za-z0-9_.]+)"
);

fn symbol_patterns() -> Vec<PatternSpec> {
    vec![
        PatternSpec {
            kind: "namespace",
            re: module_re(),
            meta: None,
            reject_capture: None,
        },
        PatternSpec {
            kind: "type",
            re: data_re(),
            meta: Some(json!({ "dataType": true })),
            reject_capture: None,
        },
        PatternSpec {
            kind: "type",
            re: newtype_re(),
            meta: Some(json!({ "newtype": true })),
            reject_capture: None,
        },
        PatternSpec {
            kind: "type",
            re: type_alias_re(),
            meta: Some(json!({ "typeAlias": true })),
            // `type family Foo` is handled by its own pattern below; the alias
            // pattern's `(?!family\b)` is emulated by rejecting `family`.
            reject_capture: Some("family"),
        },
        PatternSpec {
            kind: "type",
            re: type_family_re(),
            meta: Some(json!({ "typeFamily": true })),
            reject_capture: None,
        },
        PatternSpec {
            kind: "interface",
            re: class_re(),
            meta: Some(json!({ "typeClass": true })),
            reject_capture: None,
        },
        PatternSpec {
            kind: "class",
            re: instance_re(),
            meta: Some(json!({ "instance": true })),
            reject_capture: None,
        },
        PatternSpec {
            kind: "function",
            re: signature_re(),
            meta: None,
            reject_capture: None,
        },
        PatternSpec {
            kind: "enum_case",
            re: constructor_re(),
            meta: Some(json!({ "constructor": true })),
            reject_capture: None,
        },
    ]
}

/// Regex-based plugin for Haskell (`.hs`, `.lhs`).
pub struct HaskellPlugin;

impl LanguagePlugin for HaskellPlugin {
    fn name(&self) -> &'static str {
        "haskell"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Haskell]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let lines = util::LineIndex::new(source);
        let mut symbols = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for spec in symbol_patterns() {
            for caps in spec.re.captures_iter(source) {
                let Some(m) = caps.get(1) else { continue };
                let name = m.as_str();
                if spec.reject_capture == Some(name) {
                    continue;
                }
                let full = caps.get(0).expect("full match");
                let symbol_id = trace_core::make_symbol_id(path, name, spec.kind);
                if !seen.insert(symbol_id.clone()) {
                    continue;
                }
                let mut sym = ExtractedSymbol::new(
                    path,
                    name,
                    spec.kind,
                    Some(name.to_string()),
                    None,
                    util::regex_signature(full.as_str(), 120),
                    full.start(),
                    full.end(),
                    lines.line_at(full.start()),
                    lines.line_at(full.end()),
                );
                sym.symbol_id = symbol_id;
                sym.metadata = spec.meta.clone();
                symbols.push(sym);
            }
        }

        let mut imports = Vec::new();
        for caps in import_re().captures_iter(source) {
            let Some(m) = caps.get(1) else { continue };
            let full = caps.get(0).expect("full match");
            imports.push(ImportRef {
                specifier: m.as_str().to_string(),
                line: lines.line_at(full.start()),
            });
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
        HaskellPlugin.parse("src/Main.hs", src).unwrap()
    }

    #[test]
    fn extracts_module_types_classes_and_signatures() {
        let parsed = parse(
            "module Data.Sample where\n\
             import Data.Map\n\
             data Maybe a = Nothing | Just a\n\
             newtype UserId = UserId Int\n\
             type Name = String\n\
             type family Elem c\n\
             class Eq a where\n\
               (==) :: a -> a -> Bool\n\
             instance Show a => Show (Foo a)\n\
             main :: IO ()\n\
             main = putStrLn \"hello\"\n",
        );
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        assert!(by_id("src/Main.hs::Data.Sample#namespace").is_some());
        let data = by_id("src/Main.hs::Maybe#type").expect("data type");
        assert_eq!(data.metadata, Some(json!({ "dataType": true })));
        assert!(by_id("src/Main.hs::UserId#type").is_some());
        assert!(by_id("src/Main.hs::Name#type").is_some());
        assert!(by_id("src/Main.hs::Elem#type").is_some());
        let class = by_id("src/Main.hs::Eq#interface").expect("class");
        assert_eq!(class.metadata, Some(json!({ "typeClass": true })));
        assert!(by_id("src/Main.hs::main#function").is_some());
        let case = by_id("src/Main.hs::Nothing#enum_case").expect("constructor");
        assert_eq!(case.metadata, Some(json!({ "constructor": true })));
        assert!(parsed
            .imports
            .iter()
            .any(|i| i.specifier == "Data.Map" && i.line == 2));
    }
}
