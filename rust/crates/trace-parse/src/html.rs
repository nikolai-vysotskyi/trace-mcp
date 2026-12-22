// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! HTML language plugin — self-contained tag scanner (no extra grammar crate).
//!
//! Mirrors the extraction semantics of `src/indexer/plugins/language/html/index.ts`:
//! - `<script src>` / `<link href>` / `<img src>` → import references
//! - inline `<script>` blocks → `inline-script` variable symbol
//! - `<meta name|property>` → `meta:<name>` variable symbol
//! - form controls with `name` → `form:<name>` variable symbol
//! - any `id` attribute → `#<id>` variable symbol
//! - custom elements (tag with `-`) → `<tag>` variable symbol (deduped)

use serde_json::json;
use trace_core::{ExtractedSymbol, ImportRef, Language, ParsedFile, Result};

use crate::regex_base::{self, line_index};
use crate::LanguagePlugin;

const FORM_TAGS: &[&str] = &["input", "select", "textarea", "button"];
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Regex/scanner plugin for HTML documents (`.html`, `.htm`).
pub struct HtmlPlugin;

impl LanguagePlugin for HtmlPlugin {
    fn name(&self) -> &'static str {
        "html"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Html]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let line_starts = line_index(source);
        let mut symbols = Vec::new();
        let mut imports = Vec::new();
        let mut seen_custom: Vec<String> = Vec::new();
        let bytes = source.as_bytes();
        let mut i = 0usize;

        while i < bytes.len() {
            if bytes[i] != b'<' {
                i += 1;
                continue;
            }
            if source[i..].starts_with("<!--") {
                i = match source[i + 4..].find("-->") {
                    Some(rel) => i + 4 + rel + 3,
                    None => source.len(),
                };
                continue;
            }
            if source[i..].starts_with("<!") || source[i..].starts_with("<?") {
                i = match source[i..].find('>') {
                    Some(rel) => i + rel + 1,
                    None => source.len(),
                };
                continue;
            }
            let Some(tag) = parse_tag(source, i) else {
                i += 1;
                continue;
            };
            if tag.closing {
                i = tag.end;
                continue;
            }
            let name = tag.name.to_ascii_lowercase();

            if name == "script" {
                let (content_end, block_end) = find_first_closing_tag(source, tag.end, "script");
                let raw_content = &source[tag.end..content_end];
                let src = tag.attr("src");
                if let Some(src) = src {
                    imports.push(ImportRef {
                        specifier: src.to_string(),
                        line: regex_base::line_at(&line_starts, tag.start),
                    });
                } else if !raw_content.trim().is_empty() {
                    let script_type = tag.attr("type").unwrap_or("text/javascript");
                    symbols.push(ExtractedSymbol {
                        symbol_id: format!("{path}::inline-script@{}#variable", tag.start),
                        name: "inline-script".to_string(),
                        kind: "variable".to_string(),
                        fqn: Some("inline-script".to_string()),
                        parent_index: None,
                        signature: None,
                        byte_start: tag.start,
                        byte_end: block_end,
                        line_start: regex_base::line_at(&line_starts, tag.start),
                        line_end: regex_base::line_at(&line_starts, block_end),
                        metadata: Some(json!({ "inline": true, "type": script_type })),
                    });
                }
                i = block_end;
                continue;
            }
            if name == "style" {
                let (_, block_end) = find_first_closing_tag(source, tag.end, "style");
                i = block_end;
                continue;
            }
            if name == "link" {
                if let Some(href) = tag.attr("href") {
                    imports.push(ImportRef {
                        specifier: href.to_string(),
                        line: regex_base::line_at(&line_starts, tag.start),
                    });
                }
                i = tag.end;
                continue;
            }
            if name == "meta" {
                let meta_name = tag.attr("name").or_else(|| tag.attr("property"));
                if let Some(meta_name) = meta_name {
                    let line = regex_base::line_at(&line_starts, tag.start);
                    let mut meta = serde_json::Map::new();
                    meta.insert("metaName".into(), json!(meta_name));
                    if let Some(content) = tag.attr("content") {
                        meta.insert("metaContent".into(), json!(content));
                    }
                    symbols.push(ExtractedSymbol {
                        symbol_id: format!("{path}::meta:{meta_name}#variable"),
                        name: format!("meta:{meta_name}"),
                        kind: "variable".to_string(),
                        fqn: Some(format!("meta:{meta_name}")),
                        parent_index: None,
                        signature: None,
                        byte_start: tag.start,
                        byte_end: tag.end,
                        line_start: line,
                        line_end: regex_base::line_at(&line_starts, tag.end),
                        metadata: Some(serde_json::Value::Object(meta)),
                    });
                }
                i = tag.end;
                continue;
            }
            if name == "img" {
                if let Some(src) = tag.attr("src") {
                    imports.push(ImportRef {
                        specifier: src.to_string(),
                        line: regex_base::line_at(&line_starts, tag.start),
                    });
                }
            }
            if FORM_TAGS.contains(&name.as_str()) {
                if let Some(form_name) = tag.attr("name") {
                    let element_end = if tag.self_closing || VOID_TAGS.contains(&name.as_str()) {
                        tag.end
                    } else {
                        find_element_end(source, &tag, &name)
                    };
                    symbols.push(ExtractedSymbol {
                        symbol_id: format!("{path}::form:{form_name}#variable"),
                        name: format!("form:{form_name}"),
                        kind: "variable".to_string(),
                        fqn: Some(format!("form:{form_name}")),
                        parent_index: None,
                        signature: None,
                        byte_start: tag.start,
                        byte_end: element_end,
                        line_start: regex_base::line_at(&line_starts, tag.start),
                        line_end: regex_base::line_at(&line_starts, element_end),
                        metadata: Some(json!({
                            "formElement": name,
                            "formName": form_name,
                        })),
                    });
                }
            }
            if let Some(id) = tag.attr("id") {
                symbols.push(ExtractedSymbol {
                    symbol_id: format!("{path}::#{id}#variable"),
                    name: format!("#{id}"),
                    kind: "variable".to_string(),
                    fqn: Some(format!("#{id}")),
                    parent_index: None,
                    signature: None,
                    byte_start: tag.start,
                    byte_end: tag.end,
                    line_start: regex_base::line_at(&line_starts, tag.start),
                    line_end: regex_base::line_at(&line_starts, tag.end),
                    metadata: Some(json!({ "htmlId": id })),
                });
            }
            if name.contains('-')
                && name
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_lowercase())
                    .unwrap_or(false)
                && !seen_custom.contains(&name)
            {
                seen_custom.push(name.clone());
                symbols.push(ExtractedSymbol {
                    symbol_id: format!("{path}::<{name}>#variable"),
                    name: format!("<{name}>"),
                    kind: "variable".to_string(),
                    fqn: Some(format!("<{name}>")),
                    parent_index: None,
                    signature: None,
                    byte_start: tag.name_start,
                    byte_end: tag.name_end,
                    line_start: regex_base::line_at(&line_starts, tag.name_start),
                    line_end: regex_base::line_at(&line_starts, tag.name_end),
                    metadata: Some(json!({ "customElement": true })),
                });
            }
            i = tag.end;
        }

        Ok(ParsedFile {
            symbols,
            calls: Vec::new(),
            imports,
        })
    }
}

struct Tag<'a> {
    name: &'a str,
    name_start: usize,
    name_end: usize,
    start: usize,
    end: usize,
    attrs: Vec<(&'a str, &'a str)>,
    closing: bool,
    self_closing: bool,
}

impl<'a> Tag<'a> {
    fn attr(&self, name: &str) -> Option<&'a str> {
        self.attrs
            .iter()
            .find(|(k, v)| k.eq_ignore_ascii_case(name) && !v.is_empty())
            .map(|(_, v)| *v)
    }
}

fn parse_tag<'a>(source: &'a str, start: usize) -> Option<Tag<'a>> {
    let bytes = source.as_bytes();
    let mut i = start + 1;
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric()
            || bytes[i] == b'-'
            || bytes[i] == b':'
            || bytes[i] == b'_')
    {
        i += 1;
    }
    if i == name_start || !bytes[name_start].is_ascii_alphabetic() {
        return None;
    }
    let name_end = i;
    let name = &source[name_start..name_end];
    let mut attrs = Vec::new();
    let mut self_closing = false;
    let mut end = source.len();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        match bytes[i] {
            b'>' => {
                i += 1;
                end = i;
                break;
            }
            b'/' if bytes.get(i + 1) == Some(&b'>') => {
                i += 2;
                self_closing = true;
                end = i;
                break;
            }
            b'/' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let attr_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == attr_start {
            i += 1;
            continue;
        }
        let attr_name = &source[attr_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = "";
        if bytes.get(i) == Some(&b'=') {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if let Some(&q) = bytes.get(i) {
                if q == b'"' || q == b'\'' {
                    i += 1;
                    let val_start = i;
                    while i < bytes.len() && bytes[i] != q {
                        i += 1;
                    }
                    value = &source[val_start..i];
                    if i < bytes.len() {
                        i += 1;
                    }
                } else {
                    let val_start = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                        i += 1;
                    }
                    value = &source[val_start..i];
                }
            }
        }
        attrs.push((attr_name, value));
    }
    Some(Tag {
        name,
        name_start,
        name_end,
        start,
        end,
        attrs,
        closing,
        self_closing,
    })
}

/// Find the first `</name>` for raw-text elements (`script`, `style`).
/// HTML raw-text content is not parsed for nested tags, so this must not
/// balance same-name openers inside the raw text (e.g. `document.write('<script…')`).
fn find_first_closing_tag(source: &str, from: usize, name: &str) -> (usize, usize) {
    let bytes = source.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let Some(tag) = parse_tag(source, i) else {
            i += 1;
            continue;
        };
        if tag.closing && tag.name.eq_ignore_ascii_case(name) {
            return (tag.start, tag.end);
        }
        i = tag.end;
    }
    (source.len(), source.len())
}

/// Find the matching `</name>` (balanced for nested same-name tags) and return
/// `(inner_content_end, block_end)`; falls back to EOF when unclosed.
fn find_closing_tag(source: &str, from: usize, name: &str) -> (usize, usize) {
    let bytes = source.as_bytes();
    let mut i = from;
    let mut depth = 1usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if source[i..].starts_with("<!--") {
            i = match source[i + 4..].find("-->") {
                Some(rel) => i + 4 + rel + 3,
                None => break,
            };
            continue;
        }
        let Some(tag) = parse_tag(source, i) else {
            i += 1;
            continue;
        };
        if tag.name.eq_ignore_ascii_case(name) {
            if tag.closing {
                depth -= 1;
                if depth == 0 {
                    return (tag.start, tag.end);
                }
            } else if !tag.self_closing {
                depth += 1;
            }
        }
        i = tag.end;
    }
    (source.len(), source.len())
}

/// End offset of an element (matching closing tag) for non-void tags.
fn find_element_end(source: &str, tag: &Tag<'_>, name: &str) -> usize {
    if tag.self_closing || VOID_TAGS.contains(&name) {
        return tag.end;
    }
    let (_, block_end) = find_closing_tag(source, tag.end, name);
    block_end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        HtmlPlugin.parse("index.html", src).unwrap()
    }

    #[test]
    fn extracts_scripts_links_and_inline_blocks() {
        let parsed = parse(
            "<script src=\"app.js\"></script><link rel=\"stylesheet\" href=\"style.css\"><script>console.log(\"hi\")</script>",
        );
        assert_eq!(
            parsed
                .imports
                .iter()
                .map(|i| i.specifier.as_str())
                .collect::<Vec<_>>(),
            vec!["app.js", "style.css"]
        );
        let inline = parsed
            .symbols
            .iter()
            .find(|s| s.name == "inline-script")
            .expect("inline script");
        assert_eq!(inline.symbol_id, "index.html::inline-script@70#variable");
        assert_eq!(inline.metadata.as_ref().unwrap()["type"], "text/javascript");
    }

    #[test]
    fn extracts_ids_meta_forms_images_and_custom_elements() {
        let parsed = parse(
            "<div id=\"app\"></div><meta name=\"description\" content=\"Hello\"><input name=\"email\" type=\"text\"><img src=\"logo.png\"><my-component></my-component><my-component></my-component>",
        );
        let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["#app", "meta:description", "form:email", "<my-component>"]
        );
        assert_eq!(
            parsed.symbols[1].metadata.as_ref().unwrap()["metaContent"],
            "Hello"
        );
        assert_eq!(parsed.imports[0].specifier, "logo.png");
        let custom = parsed
            .symbols
            .iter()
            .filter(|s| s.name == "<my-component>")
            .count();
        assert_eq!(custom, 1);
    }

    #[test]
    fn skips_comments_and_script_contents() {
        let parsed = parse(
            "<!-- <div id=\"hidden\"></div> --><script>const id = \"<div id='fake'>\";</script>",
        );
        assert!(!parsed.symbols.iter().any(|s| s.name == "#hidden"));
        assert!(!parsed.symbols.iter().any(|s| s.name == "#fake"));
        assert!(parsed.symbols.iter().any(|s| s.name == "inline-script"));
    }

    #[test]
    fn raw_text_script_ends_at_first_closing_tag() {
        let src = "<script>window.jQuery || document.write('<script src=\"x\"><\\/script>')</script><div id=\"after\"></div><img src=\"after.png\">";
        let parsed = parse(src);
        let inline = parsed
            .symbols
            .iter()
            .find(|s| s.name == "inline-script")
            .expect("inline script");
        assert_eq!(
            &src[inline.byte_start..inline.byte_end],
            "<script>window.jQuery || document.write('<script src=\"x\"><\\/script>')</script>"
        );
        assert!(parsed.symbols.iter().any(|s| s.name == "#after"));
        assert_eq!(parsed.imports[0].specifier, "after.png");
    }

    #[test]
    fn ignores_empty_attribute_values() {
        let parsed = parse(
            "<input name=\"\"><div id=\"\"></div><meta name=\"\" content=\"x\"><script src=\"\"></script><link href=\"\"><img src=\"\"><span id=\"ok\"></span>",
        );
        let names: Vec<&str> = parsed.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["#ok"]);
        assert!(parsed.imports.is_empty(), "imports: {:?}", parsed.imports);
        // Empty src must not suppress inline script extraction.
        let with_inline = parse("<script src=\"\">console.log(1)</script>");
        assert!(with_inline
            .symbols
            .iter()
            .any(|s| s.name == "inline-script"));
    }
}
