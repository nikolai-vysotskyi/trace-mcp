// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Svelte language plugin (regex/table based).
//!
//! Mirrors `src/indexer/plugins/language/svelte/index.ts`: script-level
//! exports, component props (`export let` and Svelte 5 `$props()`
//! destructuring), reactive declarations, stores, runes, snippets, imports.

use serde_json::json;
use trace_core::{ExtractedSymbol, Language, ParsedFile, Result, TraceError};

use crate::regex_base::{self, ImportPattern, SymbolPattern};
use crate::LanguagePlugin;

/// Regex plugin for Svelte single-file components (`.svelte`).
pub struct SveltePlugin;

impl LanguagePlugin for SveltePlugin {
    fn name(&self) -> &'static str {
        "svelte"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Svelte]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let line_starts = regex_base::line_index(source);
        let patterns = [
            SymbolPattern {
                kind: "property",
                pattern: r"(?m)^\s*export\s+let\s+(\w+)",
                meta: Some(json!({ "prop": true })),
            },
            SymbolPattern {
                kind: "constant",
                pattern: r"(?m)^\s*export\s+const\s+(\w+)",
                meta: None,
            },
            SymbolPattern {
                kind: "function",
                pattern: r"(?m)^\s*export\s+(?:async\s+)?function\s+(\w+)",
                meta: None,
            },
            SymbolPattern {
                kind: "variable",
                pattern: r"(?m)^\s*\$:\s+(\w+)\s*=",
                meta: Some(json!({ "reactive": true })),
            },
            SymbolPattern {
                kind: "variable",
                pattern: r"(?m)^\s*(?:let|const)\s+(\w+)\s*=\s*\$(?:state|derived|effect)",
                meta: Some(json!({ "rune": true })),
            },
            SymbolPattern {
                kind: "function",
                pattern: r"(?m)^\s*(?:async\s+)?function\s+(\w+)",
                meta: None,
            },
            SymbolPattern {
                kind: "variable",
                pattern: r"(?m)^\s*(?:const|let)\s+(\w+)\s*=",
                meta: None,
            },
            SymbolPattern {
                kind: "variable",
                pattern: r"(?m)\{#snippet\s+(\w+)",
                meta: Some(json!({ "snippet": true })),
            },
        ];
        let import_patterns = [
            ImportPattern {
                pattern: r#"(?m)import\s+.*?\s+from\s+['"]([^'"]+)['"]"#,
            },
            ImportPattern {
                pattern: r#"(?m)import\s+['"]([^'"]+)['"]"#,
            },
        ];
        let mut symbols = Vec::new();
        regex_base::collect_symbols(path, source, &line_starts, &patterns, &mut symbols)?;
        extract_rune_props(path, source, &line_starts, &mut symbols)?;
        let mut imports = Vec::new();
        regex_base::collect_imports(source, &line_starts, &import_patterns, &mut imports)?;
        Ok(ParsedFile {
            symbols,
            calls: Vec::new(),
            imports,
        })
    }
}

fn split_top_level(source: &str) -> Vec<(&str, usize)> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut start = 0usize;
    let mut prev_escape = false;
    for (idx, ch) in source.char_indices() {
        if let Some(q) = quote {
            if ch == q && !prev_escape {
                quote = None;
            }
            prev_escape = ch == '\\' && !prev_escape;
            continue;
        }
        match ch {
            '"' | '\'' | '`' => quote = Some(ch),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push((&source[start..idx], start));
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
        prev_escape = false;
    }
    parts.push((&source[start..], start));
    parts
}

fn binding_name(part: &str) -> Option<std::borrow::Cow<'_, str>> {
    // Drop the default value; `=>` inside a default must not be mistaken for it.
    let mut head = part;
    let bytes = part.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'=' && bytes.get(i + 1) != Some(&b'>') {
            head = &part[..i];
            break;
        }
    }
    let name = head.rsplit(':').next().unwrap_or(head);
    if let Some(idx) = name.find("...") {
        let without = format!("{}{}", &name[..idx], &name[idx + 3..]);
        return valid_binding_name(without.trim())
            .map(|name| std::borrow::Cow::Owned(name.to_string()));
    }
    valid_binding_name(name.trim()).map(std::borrow::Cow::Borrowed)
}

fn valid_binding_name(name: &str) -> Option<&str> {
    if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        Some(name)
    } else {
        None
    }
}

fn extract_rune_props(
    path: &str,
    source: &str,
    line_starts: &[usize],
    symbols: &mut Vec<ExtractedSymbol>,
) -> Result<()> {
    let re =
        regex_base::static_regex(r"(?m)(?:let|const)\s*\{([^}]*)\}\s*(?::[^=]*?)?=\s*\$props\s*\(")
            .map_err(|e| TraceError::Parse(format!("svelte props regex: {e}")))?;
    let mut seen: std::collections::HashSet<String> =
        symbols.iter().map(|s| s.symbol_id.clone()).collect();
    let mut out = Vec::new();
    for caps in re.captures_iter(source) {
        let whole = caps.get(0).expect("capture 0");
        let body = caps.get(1).expect("capture 1").as_str();
        let block_offset = whole.start() + whole.as_str().find('{').map(|i| i + 1).unwrap_or(0);
        for (text, offset) in split_top_level(body) {
            let Some(name) = binding_name(text) else {
                continue;
            };
            let name = name.as_ref();
            let symbol_id = trace_core::make_symbol_id(path, name, "property");
            if !seen.insert(symbol_id.clone()) {
                continue;
            }
            let name_offset =
                block_offset + offset + text.find(name).expect("binding name is in its part");
            let line = regex_base::line_at(line_starts, name_offset);
            out.push(ExtractedSymbol {
                symbol_id,
                name: name.to_string(),
                kind: "property".to_string(),
                fqn: Some(name.to_string()),
                parent_index: None,
                signature: Some(text.trim().to_string()),
                byte_start: name_offset,
                byte_end: name_offset + name.len(),
                line_start: line,
                line_end: line,
                metadata: Some(json!({ "prop": true, "rune": true })),
            });
        }
    }
    symbols.extend(out);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        SveltePlugin.parse("src/Component.svelte", src).unwrap()
    }

    #[test]
    fn extracts_svelte4_props_reactives_imports() {
        let src = "<script>\n  import Button from './Button.svelte';\n  import './styles.css';\n  export let title;\n  export const VERSION = 2;\n  export function focus() {}\n  $: upper = title.toUpperCase();\n</script>\n<h1>{upper}</h1>";
        let parsed = parse(src);
        let names: Vec<(&str, &str)> = parsed
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert!(names.contains(&("title", "property")));
        assert!(names.contains(&("VERSION", "constant")));
        assert!(names.contains(&("focus", "function")));
        assert!(names.contains(&("upper", "variable")));
        assert_eq!(
            parsed
                .symbols
                .iter()
                .find(|s| s.name == "title")
                .unwrap()
                .metadata
                .as_ref()
                .unwrap()["prop"],
            json!(true)
        );
        let modules: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(modules, vec!["./Button.svelte", "./styles.css"]);
    }

    #[test]
    fn extracts_svelte5_rune_props_and_snippets() {
        let src = "<script lang=\"ts\">\n\tlet {\n\t\tdisabled = false,\n\t\tclass: className,\n\t\tonselect = (a, b) => a + b,\n\t\tchildren,\n\t\t...restProps\n\t}: Props = $props();\n\tconst uid = $props.id();\n\tlet count = $state(0);\n\tconst doubled = $derived(count * 2);\n</script>\n{#snippet row(item)}<li>{item}</li>{/snippet}";
        let parsed = parse(src);
        for name in [
            "disabled",
            "className",
            "onselect",
            "children",
            "restProps",
            "uid",
            "count",
            "doubled",
            "row",
        ] {
            assert!(
                parsed.symbols.iter().any(|s| s.name == name),
                "missing {name}: {:?}",
                parsed.symbols.iter().map(|s| &s.name).collect::<Vec<_>>()
            );
        }
        assert!(!parsed.symbols.iter().any(|s| s.name == "class"));
        let tabindex = parse(
            "<script>\n\n\n\n\n\n\n\n\n\n\n\nlet {\n\ttabindex = 0,\n}: Props = $props();\n</script>",
        )
        .symbols
        .into_iter()
        .find(|s| s.name == "tabindex")
        .unwrap();
        assert_eq!(tabindex.line_start, 14);
        assert!(tabindex.metadata.unwrap()["prop"].as_bool().unwrap());
    }
}
