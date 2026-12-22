// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Astro SFC language plugin — self-contained `.astro` frontmatter/template
//! splitter with TypeScript block parsing (no extra grammar crate).
//!
//! Mirrors `src/indexer/plugins/language/astro/{index,helpers}.ts`:
//! - one component `class` symbol per file
//! - frontmatter (`---` fences) parsed as TypeScript: top-level symbols,
//!   imports, and a synthetic `__module___frontmatter` namespace symbol
//! - template custom component tags + `id` constant symbols
//! - `<script>` blocks parsed for imports + `__module___script`
//! - `<style>` block langs in metadata
//! - fail-soft on BOM, CRLF, unclosed fences and malformed input

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result, TraceError};

use crate::markup::{is_astro_builtin, is_html_element, is_svg_element};
use crate::regex_base::static_regex;
use crate::ts_block;
use crate::LanguagePlugin;

/// Astro single-file component plugin (`.astro`).
pub struct AstroPlugin;

impl LanguagePlugin for AstroPlugin {
    fn name(&self) -> &'static str {
        "astro"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Astro]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let sections = split_astro_sections(source);
        let component_name = component_name_from_path(path);

        let total_lines = if sections.frontmatter.is_some() {
            sections.template_line_start + sections.template.split('\n').count() as i64 - 1
        } else {
            sections.template.split('\n').count() as i64
        };

        let mut component_meta = Map::new();
        component_meta.insert("framework".into(), json!("astro"));
        component_meta.insert("sfc".into(), json!(true));

        let mut symbols: Vec<ExtractedSymbol> = vec![ExtractedSymbol {
            symbol_id: trace_core::make_symbol_id(path, &component_name, "class"),
            name: component_name.clone(),
            kind: "class".to_string(),
            fqn: Some(component_name.clone()),
            parent_index: None,
            signature: None,
            byte_start: 0,
            byte_end: source.len(),
            line_start: 1,
            line_end: total_lines,
            metadata: None,
        }];
        let mut calls: Vec<CallSite> = Vec::new();
        let mut imports: Vec<ImportRef> = Vec::new();

        // ── Frontmatter ──────────────────────────────────────────────────────
        if let Some(fm_content) = sections.frontmatter {
            let line_offset = sections.frontmatter_line_start - 1;
            let block = ts_block::parse_block(
                path,
                fm_content,
                Language::TypeScript,
                sections.frontmatter_offset,
                line_offset,
            )?;
            imports.extend(block.imports);
            let symbol_base = symbols.len();
            symbols.extend(block.symbols);
            ts_block::append_block_calls(block.calls, symbol_base, &mut calls);
            if !block.module_calls.is_empty() {
                let module_index = symbols.len();
                symbols.push(module_symbol(
                    path,
                    &component_name,
                    "_frontmatter",
                    fm_content,
                    sections.frontmatter_offset,
                    line_offset,
                    "astro frontmatter",
                ));
                for mut call in block.module_calls {
                    call.caller_index = Some(module_index);
                    calls.push(call);
                }
            }
        }

        // ── Template ─────────────────────────────────────────────────────────
        let template = sections.template;
        let template_line_offset = sections.template_line_start - 1;
        let template_byte_offset = sections.template_offset;

        let template_components = extract_template_components(template);
        if !template_components.is_empty() {
            component_meta.insert("templateComponents".into(), json!(template_components));
        }

        for (value, offset) in extract_id_constants(template) {
            let abs_offset = template_byte_offset + offset;
            let line_start = template_line_offset + count_newlines(&template[..offset]) + 1;
            symbols.push(ExtractedSymbol {
                symbol_id: trace_core::make_symbol_id(path, &value, "constant"),
                name: value.clone(),
                kind: "constant".to_string(),
                fqn: Some(value.clone()),
                parent_index: None,
                signature: None,
                byte_start: abs_offset,
                byte_end: abs_offset + value.len(),
                line_start,
                line_end: line_start,
                metadata: Some(json!({ "htmlId": true })),
            });
        }

        let script_tags = compile(r#"(?is)<script([^>]*)>(.*?)</script>"#)?;
        let type_re = compile(r#"(?i)type\s*=\s*["']([^"']+)["']"#)?;
        let inline_re = compile(r"(?i)\bis:inline\b")?;
        let lang_re = compile(r#"(?i)lang\s*=\s*["']([^"']+)["']"#)?;
        let mut script_count = 0usize;
        for caps in script_tags.captures_iter(template) {
            let whole = caps.get(0).expect("capture 0");
            let attrs = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let content = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            let content_offset = whole.start() + "<script".len() + attrs.len() + 1;

            if let Some(type_caps) = type_re.captures(attrs) {
                let ty = type_caps
                    .get(1)
                    .map(|m| m.as_str().to_ascii_lowercase())
                    .unwrap_or_default();
                if ty.contains("json") || ty == "module/json" {
                    continue;
                }
                if !ty.contains("javascript") && !ty.contains("module") && !ty.contains("text") {
                    continue;
                }
            }

            let is_inline = inline_re.is_match(attrs);
            let lang = match lang_re
                .captures(attrs)
                .and_then(|c| c.get(1).map(|m| m.as_str().to_ascii_lowercase()))
            {
                Some(l) if l == "js" || l == "jsx" => Language::JavaScript,
                _ => Language::TypeScript,
            };
            script_count += 1;
            if is_inline {
                continue;
            }

            let line_offset = template_line_offset + count_newlines(&template[..content_offset]);
            let block = ts_block::parse_block(
                path,
                content,
                lang,
                template_byte_offset + content_offset,
                line_offset,
            )?;
            imports.extend(block.imports);
            if !block.module_calls.is_empty() {
                let module_index = symbols.len();
                symbols.push(module_symbol(
                    path,
                    &component_name,
                    "_script",
                    content,
                    template_byte_offset + content_offset,
                    line_offset,
                    "astro script",
                ));
                for mut call in block.module_calls {
                    call.caller_index = Some(module_index);
                    calls.push(call);
                }
            }
        }

        let style_tags = compile(r#"(?is)<style([^>]*)>.*?</style>"#)?;
        let mut style_langs: Vec<String> = Vec::new();
        for caps in style_tags.captures_iter(template) {
            let attrs = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let lang = lang_re
                .captures(attrs)
                .and_then(|c| c.get(1).map(|m| m.as_str().to_ascii_lowercase()))
                .unwrap_or_else(|| "css".to_string());
            if !style_langs.contains(&lang) {
                style_langs.push(lang);
            }
        }
        if !style_langs.is_empty() {
            component_meta.insert("styleLangs".into(), json!(style_langs));
        }
        if script_count > 0 {
            component_meta.insert("hasClientScripts".into(), json!(true));
        }
        symbols[0].metadata = Some(Value::Object(component_meta));

        Ok(ParsedFile {
            symbols,
            calls,
            imports,
        })
    }
}

fn compile(pattern: &'static str) -> Result<&'static Regex> {
    static_regex(pattern).map_err(|e| TraceError::Parse(format!("astro regex {pattern:?}: {e}")))
}

fn component_name_from_path(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.strip_suffix(".astro").unwrap_or(file).to_string()
}

fn count_newlines(text: &str) -> i64 {
    text.bytes().filter(|b| *b == b'\n').count() as i64
}

struct AstroSections<'a> {
    frontmatter: Option<&'a str>,
    frontmatter_offset: usize,
    frontmatter_line_start: i64,
    template: &'a str,
    template_offset: usize,
    template_line_start: i64,
}

fn split_astro_sections(raw_source: &str) -> AstroSections<'_> {
    let no_frontmatter = || AstroSections {
        frontmatter: None,
        frontmatter_offset: 0,
        frontmatter_line_start: 1,
        template: raw_source,
        template_offset: 0,
        template_line_start: 1,
    };
    // Strip the BOM only for fence detection; every returned slice and offset
    // stays in original file byte coordinates (BOM bytes included), so symbol
    // byte ranges line up with the on-disk file.
    let bom_len = if raw_source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let body = &raw_source[bom_len..];
    let first_line_end = body.find('\n');
    let first_line = match first_line_end {
        Some(end) => &body[..end],
        None => body,
    };
    if first_line.trim() != "---" {
        return no_frontmatter();
    }
    let Some(first_line_end) = first_line_end else {
        return no_frontmatter();
    };
    let fm_content_start = bom_len + first_line_end + 1;
    let Ok(closing_re) = static_regex(r"(?m)^---[ \t\r]*$") else {
        return no_frontmatter();
    };
    let rest = &raw_source[fm_content_start..];
    let Some(closing) = closing_re.find(rest) else {
        return no_frontmatter();
    };
    let frontmatter = &raw_source[fm_content_start..fm_content_start + closing.start()];
    let mut template_start = fm_content_start + closing.end();
    if template_start < raw_source.len() && raw_source.as_bytes()[template_start] == b'\n' {
        template_start += 1;
    }
    let template_line_start = count_newlines(&raw_source[..template_start]) + 1;
    let template = &raw_source[template_start..];
    AstroSections {
        frontmatter: Some(frontmatter),
        frontmatter_offset: fm_content_start,
        frontmatter_line_start: 2,
        template,
        template_offset: template_start,
        template_line_start,
    }
}

#[allow(clippy::too_many_arguments)]
fn module_symbol(
    path: &str,
    component_name: &str,
    suffix: &str,
    script_content: &str,
    byte_offset: usize,
    line_offset: i64,
    kind_label: &str,
) -> ExtractedSymbol {
    let tag = format!("__module__{suffix}");
    ExtractedSymbol {
        symbol_id: trace_core::make_symbol_id(path, &tag, "namespace"),
        name: format!("{tag}:{component_name}"),
        kind: "namespace".to_string(),
        fqn: Some(tag),
        parent_index: None,
        signature: Some(format!("({kind_label} body) {path}")),
        byte_start: byte_offset,
        byte_end: byte_offset + script_content.len(),
        line_start: line_offset + 1,
        line_end: line_offset + script_content.split('\n').count() as i64,
        metadata: Some(json!({ "synthetic": true, "moduleBody": true })),
    }
}

fn extract_template_components(template: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let Ok(re) = static_regex(r"<([A-Za-z][A-Za-z0-9]*(?:[-.][A-Za-z0-9]+)*)") else {
        return tags;
    };
    for caps in re.captures_iter(template) {
        let Some(tag) = caps.get(1) else { continue };
        let tag = tag.as_str();
        if is_custom_astro_component(tag) && !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_string());
        }
    }
    tags
}

fn is_custom_astro_component(tag: &str) -> bool {
    if is_astro_builtin(tag) {
        return false;
    }
    if tag.starts_with(|c: char| c.is_ascii_uppercase()) {
        return true;
    }
    if is_html_element(tag) || is_svg_element(tag) {
        return false;
    }
    tag.contains('-')
}

fn extract_id_constants(template: &str) -> Vec<(String, usize)> {
    let mut ids = Vec::new();
    let Ok(re) = static_regex(r#"\bid\s*=\s*["']([^"']+)["']"#) else {
        return ids;
    };
    for caps in re.captures_iter(template) {
        let whole = caps.get(0).expect("capture 0");
        if let Some(value) = caps.get(1) {
            ids.push((value.as_str().to_string(), whole.start()));
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        AstroPlugin.parse("src/pages/index.astro", src).unwrap()
    }

    #[test]
    fn splits_sections_with_bom_crlf_and_unclosed_fence() {
        let src = "\u{feff}---\r\nimport Foo from './Foo.astro';\r\nconst title = 'Hello';\r\n---\r\n<html><body><h1>{title}</h1></body></html>";
        let parsed = parse(src);
        let component = &parsed.symbols[0];
        assert_eq!(component.name, "index");
        let meta = component.metadata.as_ref().unwrap();
        assert_eq!(meta["framework"], "astro");
        assert_eq!(
            parsed
                .imports
                .iter()
                .map(|i| i.specifier.as_str())
                .collect::<Vec<_>>(),
            vec!["./Foo.astro"]
        );
        assert!(parsed.symbols.iter().any(|s| s.name == "title"));

        let no_fm = parse("<html><body><MyWidget /></body></html>");
        assert_eq!(
            no_fm.symbols[0].metadata.as_ref().unwrap()["templateComponents"],
            json!(["MyWidget"])
        );

        let unclosed = parse("---\nconst x = 1;\n<div>oops");
        assert!(!unclosed
            .symbols
            .iter()
            .any(|s| s.name.starts_with("__module__")));
        assert_eq!(unclosed.symbols.len(), 1);
    }

    #[test]
    fn extracts_frontmatter_symbols_ids_scripts_and_styles() {
        let src = "---\nimport Layout from '../layouts/Layout.astro';\nimport { getEntry } from 'astro:content';\n\nconst post = await getEntry('blog', slug);\nfunction greet(name: string): string {\n  return name;\n}\ninterface PageProps {\n  title: string;\n}\n---\n<Layout title={title}>\n  <main id=\"main-content\"><Button /><el-card /></main>\n</Layout>\n<script is:inline>window.x = 1;</script>\n<script lang=\"js\">\n  import { createStore } from './store.js';\n  const store = createStore();\n</script>\n<style lang=\"scss\">main { color: red; }</style>\n";
        let parsed = parse(src);
        let meta = parsed.symbols[0].metadata.as_ref().unwrap();
        assert_eq!(
            meta["templateComponents"],
            json!(["Layout", "Button", "el-card"])
        );
        assert_eq!(meta["styleLangs"], json!(["scss"]));
        assert_eq!(meta["hasClientScripts"], json!(true));
        assert_eq!(parsed.symbols[0].line_start, 1);
        assert!(
            parsed
                .symbols
                .iter()
                .any(|s| s.name == "greet" && s.kind == "function" && s.line_start == 6),
            "{:?}",
            parsed
                .symbols
                .iter()
                .map(|s| (&s.name, &s.kind, s.line_start))
                .collect::<Vec<_>>()
        );
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.name == "PageProps" && s.kind == "interface"));
        let id_symbol = parsed
            .symbols
            .iter()
            .find(|s| s.name == "main-content")
            .unwrap();
        assert_eq!(id_symbol.kind, "constant");
        assert_eq!(id_symbol.metadata.as_ref().unwrap()["htmlId"], true);
        let modules: Vec<&str> = parsed
            .imports
            .iter()
            .map(|i| i.specifier.as_str())
            .collect();
        assert_eq!(
            modules,
            vec!["../layouts/Layout.astro", "astro:content", "./store.js"]
        );
        assert!(parsed.calls.iter().any(|c| c.callee == "getEntry"));
        assert!(parsed
            .symbols
            .iter()
            .any(|s| s.name.starts_with("__module___frontmatter")));
    }

    #[test]
    fn offsets_stay_in_original_coordinates_with_bom_and_crlf() {
        let src = "\u{feff}---\r\nconst before = 1;\r\nfunction greet(name: string) {\r\n  return name;\r\n}\r\n---\r\n<main id=\"hero\">\r\n  <Widget />\r\n</main>\r\n<script>\r\nimport x from './x.js';\r\nconst y = make(x);\r\n</script>\r\n";
        let parsed = parse(src);
        let greet = parsed
            .symbols
            .iter()
            .find(|s| s.name == "greet")
            .expect("greet symbol");
        assert_eq!(greet.line_start, 3);
        let greet_slice = &src[greet.byte_start..greet.byte_end];
        assert!(
            greet_slice.starts_with("function greet"),
            "greet slice: {greet_slice:?}"
        );
        assert!(greet_slice.contains("return name;"));

        let id_symbol = parsed
            .symbols
            .iter()
            .find(|s| s.name == "hero")
            .expect("id constant");
        assert!(
            src[id_symbol.byte_start..].starts_with("id=\"hero\""),
            "id offset points at {:?}",
            &src[id_symbol.byte_start..id_symbol.byte_start.saturating_add(12)]
        );

        let module = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id.ends_with("__module___script#namespace"))
            .expect("script module symbol");
        let module_slice = &src[module.byte_start..module.byte_end];
        assert!(module_slice.starts_with("\r\nimport x"), "{module_slice:?}");
        assert!(module_slice.contains("const y = make(x);"));
        assert!(module_slice.ends_with("\r\n"));
    }

    #[test]
    fn empty_and_malformed_inputs_never_fail() {
        assert_eq!(parse("").symbols.len(), 1);
        assert_eq!(parse("some garbage <not a tag").symbols.len(), 1);
    }
}
