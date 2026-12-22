// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Markdown language plugin — knowledge-graph vault extraction.
//!
//! Mirrors `src/indexer/plugins/language/markdown/index.ts`:
//! one `note` namespace symbol per file, nested heading symbols, tag symbols
//! (kind `tag`), YAML frontmatter metadata, wikilinks, markdown links, block
//! references and word count.

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::{ExtractedSymbol, Language, ParsedFile, Result, TraceError};

use crate::regex_base::{self, line_index};
use crate::LanguagePlugin;

pub const NOTE_FQN_PREFIX: &str = "note:";
pub const TAG_FQN_PREFIX: &str = "tag:";

/// Markdown plugin (`.md`, `.mdx`, `.markdown`, `.qmd`).
pub struct MarkdownPlugin;

impl LanguagePlugin for MarkdownPlugin {
    fn name(&self) -> &'static str {
        "markdown"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Markdown]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let line_starts = line_index(source);
        let basename = markdown_basename(path);

        let frontmatter_re = Regex::new(r"(?s)\A---\r?\n(.*?)\r?\n---\r?\n")
            .map_err(|e| TraceError::Parse(format!("frontmatter regex: {e}")))?;
        let (frontmatter, body_offset, body) = match frontmatter_re.captures(source) {
            Some(caps) => {
                let raw = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                let body_offset = caps.get(0).expect("capture 0").end();
                let fm = parse_yaml_frontmatter(raw);
                (fm, body_offset, &source[body_offset..])
            }
            None => (None, 0usize, source),
        };
        let scan_body = mask_code_blocks(body);

        let fm_tags = collect_frontmatter_tags(frontmatter.as_ref());
        let aliases = collect_frontmatter_aliases(frontmatter.as_ref());

        let tag_re = compile(r"(^|[\s(])#([A-Za-z][A-Za-z0-9_/-]*)")?;
        let mut inline_tags: Vec<String> = Vec::new();
        for caps in tag_re.captures_iter(&scan_body) {
            if let Some(tag) = caps.get(2) {
                if !inline_tags.iter().any(|t| t == tag.as_str()) {
                    inline_tags.push(tag.as_str().to_string());
                }
            }
        }
        let mut all_tags = fm_tags.clone();
        for tag in &inline_tags {
            if !all_tags.contains(tag) {
                all_tags.push(tag.clone());
            }
        }

        let wikilink_re = compile(r"(!?)\[\[([^\]\n|#]+)(?:#([^\]\n|]+))?(?:\|([^\]\n]+))?\]\]")?;
        let mut wikilinks = Vec::new();
        for caps in wikilink_re.captures_iter(&scan_body) {
            let whole = caps.get(0).expect("capture 0");
            let is_embed = caps.get(1).map(|m| m.as_str()) == Some("!");
            let target = caps.get(2).map(|m| m.as_str().trim()).unwrap_or("");
            if target.is_empty() {
                continue;
            }
            let raw_section = caps
                .get(3)
                .map(|m| m.as_str().trim())
                .filter(|s| !s.is_empty());
            let alias = caps
                .get(4)
                .map(|m| m.as_str().trim())
                .filter(|s| !s.is_empty());
            let mut section: Option<&str> = None;
            let mut block_ref: Option<&str> = None;
            if let Some(raw_section) = raw_section {
                if let Some(rest) = raw_section.strip_prefix('^') {
                    block_ref = Some(rest);
                } else {
                    section = Some(raw_section);
                }
            }
            let mut item = Map::new();
            item.insert("target".into(), json!(target));
            if let Some(alias) = alias {
                item.insert("alias".into(), json!(alias));
            }
            if let Some(section) = section {
                item.insert("section".into(), json!(section));
            }
            if let Some(block_ref) = block_ref {
                item.insert("blockRef".into(), json!(block_ref));
            }
            if is_embed {
                item.insert("embed".into(), json!(true));
            }
            item.insert(
                "line".into(),
                json!(regex_base::line_at(
                    &line_starts,
                    body_offset + whole.start()
                )),
            );
            item.insert("raw".into(), json!(whole.as_str()));
            wikilinks.push(Value::Object(item));
        }

        let block_ref_re = compile(r"(?m)(?:^|\s)\^([A-Za-z0-9][A-Za-z0-9_-]*)[ \t]*$")?;
        let mut block_refs: Vec<String> = Vec::new();
        for caps in block_ref_re.captures_iter(&scan_body) {
            if let Some(id) = caps.get(1) {
                let id = id.as_str().to_string();
                if !block_refs.contains(&id) {
                    block_refs.push(id);
                }
            }
        }

        // Rust `regex` has no lookbehind; filter image syntax `![...]` manually.
        let md_link_re = compile(r#"\[([^\]\n]+)\]\(([^)\s]+)(?:\s+"[^"]*")?\)"#)?;
        let mut md_links = Vec::new();
        for caps in md_link_re.captures_iter(&scan_body) {
            let whole = caps.get(0).expect("capture 0");
            if whole.start() > 0 && scan_body.as_bytes()[whole.start() - 1] == b'!' {
                continue;
            }
            let text = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let target = caps.get(2).map(|m| m.as_str()).unwrap_or("");
            let mut item = Map::new();
            item.insert("text".into(), json!(text));
            item.insert("target".into(), json!(target));
            item.insert(
                "line".into(),
                json!(regex_base::line_at(
                    &line_starts,
                    body_offset + whole.start()
                )),
            );
            md_links.push(Value::Object(item));
        }

        let word_count = scan_body.split_whitespace().count();
        let note_symbol_id = format!("{path}::{basename}#namespace");
        let note_fqn = format!("{NOTE_FQN_PREFIX}{basename}");

        let mut note_meta = Map::new();
        note_meta.insert("note".into(), json!(true));
        if let Some(fm) = &frontmatter {
            note_meta.insert("frontmatter".into(), fm.clone());
        }
        if !aliases.is_empty() {
            note_meta.insert("aliases".into(), json!(aliases));
        }
        if !all_tags.is_empty() {
            note_meta.insert("tags".into(), json!(all_tags));
        }
        if !wikilinks.is_empty() {
            note_meta.insert("wikilinks".into(), Value::Array(wikilinks));
        }
        if !md_links.is_empty() {
            note_meta.insert("mdLinks".into(), Value::Array(md_links));
        }
        if !block_refs.is_empty() {
            note_meta.insert("blockRefs".into(), json!(block_refs));
        }
        note_meta.insert("wordCount".into(), json!(word_count));

        let mut symbols = vec![ExtractedSymbol {
            symbol_id: note_symbol_id.clone(),
            name: basename.clone(),
            kind: "namespace".to_string(),
            fqn: Some(note_fqn.clone()),
            parent_index: None,
            signature: Some(derive_signature(frontmatter.as_ref(), body)),
            byte_start: 0,
            byte_end: source.len(),
            line_start: 1,
            line_end: line_starts.len() as i64,
            metadata: Some(Value::Object(note_meta)),
        }];

        let heading_re = compile(r"(?m)^(#{1,6})[ \t]+(.+?)[ \t]*#*[ \t]*$")?;
        let mut headings: Vec<(usize, String, usize)> = Vec::new();
        for caps in heading_re.captures_iter(&scan_body) {
            let whole = caps.get(0).expect("capture 0");
            let level = caps.get(1).map(|m| m.as_str().len()).unwrap_or(1);
            let name = caps
                .get(2)
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
            if !name.is_empty() {
                headings.push((level, name, body_offset + whole.start()));
            }
        }
        let mut seen_sections: Vec<String> = Vec::new();
        for i in 0..headings.len() {
            let (level, name, offset) = &headings[i];
            let section_end = headings
                .get(i + 1)
                .map(|(_, _, off)| *off)
                .unwrap_or(source.len());
            let dedupe_key = name.to_lowercase();
            if seen_sections.contains(&dedupe_key) {
                continue;
            }
            seen_sections.push(dedupe_key);
            symbols.push(ExtractedSymbol {
                symbol_id: format!("{path}::{basename}#{name}#class"),
                name: name.clone(),
                kind: "heading".to_string(),
                fqn: Some(format!("{note_fqn}#{name}")),
                parent_index: Some(0),
                signature: Some(format!("{} {}", "#".repeat(*level), name)),
                byte_start: *offset,
                byte_end: section_end,
                line_start: regex_base::line_at(&line_starts, *offset),
                line_end: regex_base::line_at(&line_starts, section_end),
                metadata: Some(json!({ "heading": true, "level": level })),
            });
        }

        for tag in &all_tags {
            let source_kind = if fm_tags.contains(tag) {
                "frontmatter"
            } else {
                "inline"
            };
            symbols.push(ExtractedSymbol {
                symbol_id: format!("{path}::{basename}::tag::{tag}#constant"),
                name: tag.clone(),
                kind: "tag".to_string(),
                fqn: Some(format!("{TAG_FQN_PREFIX}{tag}")),
                parent_index: Some(0),
                signature: Some(format!("#{tag}")),
                byte_start: 0,
                byte_end: 0,
                line_start: 1,
                line_end: 1,
                metadata: Some(json!({ "tag": true, "source": source_kind })),
            });
        }

        Ok(ParsedFile {
            symbols,
            calls: Vec::new(),
            imports: Vec::new(),
        })
    }
}

fn compile(pattern: &str) -> Result<Regex> {
    Regex::new(pattern).map_err(|e| TraceError::Parse(format!("markdown regex {pattern:?}: {e}")))
}

fn markdown_basename(path: &str) -> String {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match file.rfind('.') {
        Some(idx) if idx > 0 => file[..idx].to_string(),
        _ => file.to_string(),
    }
}

fn mask_code_blocks(source: &str) -> String {
    let Ok(re) = Regex::new(r"(?ms)^```.*?^```") else {
        return source.to_string();
    };
    let mut bytes = source.as_bytes().to_vec();
    for m in re.find_iter(source) {
        for b in &mut bytes[m.start()..m.end()] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| source.to_string())
}

fn parse_yaml_frontmatter(raw: &str) -> Option<Value> {
    let mut map = Map::new();
    let lines: Vec<&str> = raw.lines().collect();
    let mut idx = 0usize;
    while idx < lines.len() {
        let line = lines[idx];
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            idx += 1;
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            return None;
        }
        let colon = line.find(':')?;
        let key = line[..colon].trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return None;
        }
        let rest = line[colon + 1..].trim();
        if rest.is_empty() {
            idx += 1;
            let mut items = Vec::new();
            while idx < lines.len() {
                let l = lines[idx];
                if l.trim().is_empty() {
                    idx += 1;
                    continue;
                }
                if !(l.starts_with(' ') || l.starts_with('\t')) {
                    break;
                }
                let trimmed = l.trim_start();
                let item = trimmed.strip_prefix('-')?;
                items.push(parse_yaml_scalar(item.trim())?);
                idx += 1;
            }
            map.insert(key.to_string(), Value::Array(items));
        } else {
            map.insert(key.to_string(), parse_yaml_scalar(rest)?);
            idx += 1;
        }
    }
    Some(Value::Object(map))
}

fn parse_yaml_scalar(raw: &str) -> Option<Value> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(inner) = raw.strip_prefix('[') {
        let inner = inner.strip_suffix(']')?;
        let mut items = Vec::new();
        if inner.trim().is_empty() {
            return Some(Value::Array(items));
        }
        for part in split_inline_list(inner)? {
            items.push(parse_yaml_atom(part.trim())?);
        }
        return Some(Value::Array(items));
    }
    parse_yaml_atom(raw)
}

fn parse_yaml_atom(raw: &str) -> Option<Value> {
    if raw.starts_with('"') {
        if raw.len() < 2 || !raw.ends_with('"') {
            return None;
        }
        return Some(Value::String(raw[1..raw.len() - 1].to_string()));
    }
    if raw.starts_with('\'') {
        if raw.len() < 2 || !raw.ends_with('\'') {
            return None;
        }
        return Some(Value::String(raw[1..raw.len() - 1].to_string()));
    }
    if raw.contains(": ") || raw.ends_with(':') {
        return None;
    }
    if raw == "true" {
        return Some(Value::Bool(true));
    }
    if raw == "false" {
        return Some(Value::Bool(false));
    }
    if raw == "null" || raw == "~" {
        return Some(Value::Null);
    }
    if let Ok(n) = raw.parse::<i64>() {
        return Some(json!(n));
    }
    if let Ok(n) = raw.parse::<f64>() {
        if raw.contains('.') {
            return Some(json!(n));
        }
    }
    Some(Value::String(raw.to_string()))
}

fn split_inline_list(inner: &str) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut quote: Option<char> = None;
    for (idx, ch) in inner.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' | '{' => return None,
            ',' => {
                parts.push(&inner[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if quote.is_some() {
        return None;
    }
    parts.push(&inner[start..]);
    Some(parts)
}

fn collect_frontmatter_tags(fm: Option<&Value>) -> Vec<String> {
    let Some(Value::Object(map)) = fm else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match map.get("tags") {
        Some(Value::String(s)) => {
            for part in s.split(|c: char| c.is_whitespace() || c == ',') {
                let trimmed = part.trim().trim_start_matches('#');
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(s) = item.as_str() {
                    out.push(s.trim_start_matches('#').to_string());
                }
            }
        }
        _ => {}
    }
    out
}

fn collect_frontmatter_aliases(fm: Option<&Value>) -> Vec<String> {
    let Some(Value::Object(map)) = fm else {
        return Vec::new();
    };
    let value = map.get("aliases").or_else(|| map.get("alias"));
    let mut out = Vec::new();
    match value {
        Some(Value::String(s)) => out.push(s.clone()),
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(s) = item.as_str() {
                    out.push(s.to_string());
                }
            }
        }
        _ => {}
    }
    out.into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn derive_signature(fm: Option<&Value>, body: &str) -> String {
    if let Some(Value::Object(map)) = fm {
        if let Some(title) = map.get("title").and_then(|v| v.as_str()) {
            return title.chars().take(200).collect();
        }
    }
    if let Ok(re) = Regex::new(r"(?m)^#[ \t]+(.+)") {
        if let Some(caps) = re.captures(body) {
            if let Some(heading) = caps.get(1) {
                return heading.as_str().trim().chars().take(200).collect();
            }
        }
    }
    let first_para = Regex::new(r"\n{2,}")
        .ok()
        .and_then(|re| re.split(body.trim()).next().map(|s| s.trim().to_string()))
        .unwrap_or_default();
    let collapsed = Regex::new(r"\s+")
        .map(|re| re.replace_all(&first_para, " ").to_string())
        .unwrap_or(first_para);
    collapsed.chars().take(160).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> ParsedFile {
        MarkdownPlugin.parse("vault/note.md", src).unwrap()
    }

    #[test]
    fn emits_note_headings_tags_and_links() {
        let src = "---\ntitle: From FM\ntags: [foo, bar]\naliases: [Foo, Bar Baz]\n---\n# H1\ntext [[Other|alias]] [[X#H2]] ![[Diagram]] See [link](other.md) and [ext](https://example.com). ^blk-1\n## H1\n#tag";
        let parsed = parse(src);
        let note = &parsed.symbols[0];
        assert_eq!(note.name, "note");
        assert_eq!(note.kind, "namespace");
        assert_eq!(note.fqn.as_deref(), Some("note:note"));
        assert_eq!(note.signature.as_deref(), Some("From FM"));
        let meta = note.metadata.as_ref().unwrap();
        assert_eq!(meta["frontmatter"]["title"], "From FM");
        assert_eq!(meta["aliases"], json!(["Foo", "Bar Baz"]));
        assert_eq!(meta["blockRefs"], json!(["blk-1"]));
        assert_eq!(meta["wikilinks"][0]["alias"], "alias");
        assert_eq!(meta["wikilinks"][1]["section"], "H2");
        assert_eq!(meta["wikilinks"][2]["embed"], true);
        assert_eq!(meta["mdLinks"][0]["target"], "other.md");
        assert_eq!(meta["mdLinks"][1]["target"], "https://example.com");

        let headings: Vec<&str> = parsed
            .symbols
            .iter()
            .filter(|s| s.kind == "heading")
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(headings, vec!["H1"]);
        let tags: Vec<&str> = parsed
            .symbols
            .iter()
            .filter(|s| s.kind == "tag")
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(tags, vec!["foo", "bar", "tag"]);
        assert_eq!(note.metadata.as_ref().unwrap()["wordCount"], json!(14));
    }

    #[test]
    fn masks_code_blocks_and_tolerates_bad_yaml() {
        let parsed = parse("```ts\nconst x = \"[[NotALink]]\"; // #notATag\n```\n[[Real]] #real");
        let meta = parsed.symbols[0].metadata.as_ref().unwrap();
        assert_eq!(meta["wikilinks"].as_array().unwrap().len(), 1);
        assert_eq!(meta["wikilinks"][0]["target"], "Real");
        assert_eq!(meta["tags"], json!(["real"]));

        let bad = parse("---\nthis: is: bad\n  : yaml\n---\nbody");
        let bad_meta = bad.symbols[0].metadata.as_ref().unwrap();
        assert!(bad_meta.get("frontmatter").is_none());
    }

    #[test]
    fn derives_signature_fallbacks() {
        assert_eq!(
            parse("# From Heading\n\nbody").symbols[0]
                .signature
                .as_deref(),
            Some("From Heading")
        );
        assert_eq!(
            parse("first paragraph here\n\nsecond para").symbols[0]
                .signature
                .as_deref(),
            Some("first paragraph here")
        );
        let odd = MarkdownPlugin.parse("a/b/My Note.md", "# x").unwrap();
        assert_eq!(odd.symbols[0].name, "My Note");
    }
}
