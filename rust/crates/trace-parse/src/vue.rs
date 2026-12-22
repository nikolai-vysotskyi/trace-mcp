// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Vue SFC language plugin — self-contained `.vue` block splitter + TS block
//! parsing (no `@vue/compiler-sfc` dependency).
//!
//! Mirrors `src/indexer/plugins/language/vue/{index,helpers}.ts`:
//! - one component `class` symbol per file
//! - `<script setup>` props/emits/exposed/composables + imports + `__module__`
//!   pseudo-symbol (no individual setup declarations)
//! - regular `<script>` top-level symbols + imports + `__module__`
//! - `<template>` custom component tags
//!
//! Pitfall handled: nested `<template>` tags are balanced when locating the
//! top-level template block, and `<script>` content is never scanned for HTML
//! tags; top-level SFC blocks are located with quote-aware tag attribute
//! parsing.

use serde_json::{json, Map, Value};
use trace_core::{CallSite, ExtractedSymbol, ImportRef, Language, ParsedFile, Result};

use crate::markup::{is_html_element, is_svg_element, is_vue_builtin};
use crate::ts_block;
use crate::LanguagePlugin;

/// Vue single-file component plugin (`.vue`).
pub struct VuePlugin;

impl LanguagePlugin for VuePlugin {
    fn name(&self) -> &'static str {
        "vue"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Vue]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let component_name = component_name_from_path(path);
        let total_lines = source.split('\n').count() as i64;

        let mut component_meta = Map::new();
        component_meta.insert("framework".into(), json!("vue"));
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
        let mut props: Vec<String> = Vec::new();
        let mut emits: Vec<String> = Vec::new();
        let mut exposed: Vec<String> = Vec::new();
        let mut composables: Vec<String> = Vec::new();
        let mut template_components: Vec<String> = Vec::new();

        let blocks = top_level_blocks(source);

        if let Some(setup) = blocks
            .iter()
            .find(|b| b.name == "script" && b.has_attr("setup"))
        {
            props = extract_props(setup.content);
            emits = extract_emits(setup.content);
            exposed = extract_exposed(setup.content);
            composables = extract_composables(setup.content);
            let line_offset = line_offset_at(source, setup.content_start);
            let block = ts_block::parse_block(
                path,
                setup.content,
                Language::TypeScript,
                setup.content_start,
                line_offset,
            )?;
            imports.extend(block.imports);
            if !block.module_calls.is_empty() {
                let module_index = symbols.len();
                symbols.push(module_symbol(
                    path,
                    &component_name,
                    "_setup",
                    setup.content,
                    setup.content_start,
                    line_offset,
                ));
                for mut call in block.module_calls {
                    call.caller_index = Some(module_index);
                    calls.push(call);
                }
            }
            // Calls attributed to block top-level symbols are not emitted from
            // <script setup> (no individual setup symbols are surfaced).
        }

        if let Some(script) = blocks
            .iter()
            .find(|b| b.name == "script" && !b.has_attr("setup"))
        {
            let line_offset = line_offset_at(source, script.content_start);
            let block = ts_block::parse_block(
                path,
                script.content,
                Language::TypeScript,
                script.content_start,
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
                    "_script",
                    script.content,
                    script.content_start,
                    line_offset,
                ));
                for mut call in block.module_calls {
                    call.caller_index = Some(module_index);
                    calls.push(call);
                }
            }
        }

        if let Some(template) = blocks.iter().find(|b| b.name == "template") {
            template_components = extract_template_components(template.content);
        }

        if !template_components.is_empty() {
            component_meta.insert("templateComponents".into(), json!(template_components));
        }
        if !composables.is_empty() {
            component_meta.insert("composables".into(), json!(composables));
        }
        if !props.is_empty() {
            component_meta.insert("props".into(), json!(props));
        }
        if !emits.is_empty() {
            component_meta.insert("emits".into(), json!(emits));
        }
        if !exposed.is_empty() {
            component_meta.insert("exposed".into(), json!(exposed));
        }
        symbols[0].metadata = Some(Value::Object(component_meta));

        Ok(ParsedFile {
            symbols,
            calls,
            imports,
        })
    }
}

fn component_name_from_path(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.strip_suffix(".vue").unwrap_or(file).to_string()
}

fn line_offset_at(source: &str, offset: usize) -> i64 {
    source[..offset.min(source.len())]
        .bytes()
        .filter(|b| *b == b'\n')
        .count() as i64
}

fn module_symbol(
    path: &str,
    component_name: &str,
    suffix: &str,
    script_content: &str,
    byte_offset: usize,
    line_offset: i64,
) -> ExtractedSymbol {
    let tag = format!("__module__{suffix}");
    ExtractedSymbol {
        symbol_id: trace_core::make_symbol_id(path, &tag, "namespace"),
        name: format!("{tag}:{component_name}"),
        kind: "namespace".to_string(),
        fqn: Some(tag),
        parent_index: None,
        signature: Some(format!("(sfc {suffix} body) {path}")),
        byte_start: byte_offset,
        byte_end: byte_offset + script_content.len(),
        line_start: line_offset + 1,
        line_end: line_offset + script_content.split('\n').count() as i64,
        metadata: Some(json!({ "synthetic": true, "moduleBody": true })),
    }
}

struct RawBlock<'a> {
    name: String,
    attrs: Vec<(String, Option<String>)>,
    content: &'a str,
    content_start: usize,
}

impl RawBlock<'_> {
    fn has_attr(&self, name: &str) -> bool {
        self.attrs.iter().any(|(k, v)| k == name && v.is_none())
    }
}

fn top_level_blocks(source: &str) -> Vec<RawBlock<'_>> {
    let bytes = source.as_bytes();
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'<' if source[i..].starts_with("<!--") => {
                i = match source[i + 4..].find("-->") {
                    Some(rel) => i + 4 + rel + 3,
                    None => bytes.len(),
                };
                continue;
            }
            b'<' => {}
            _ => {
                i += 1;
                continue;
            }
        }
        if bytes.get(i + 1) == Some(&b'!') || bytes.get(i + 1) == Some(&b'?') {
            i = match source[i..].find('>') {
                Some(rel) => i + rel + 1,
                None => bytes.len(),
            };
            continue;
        }
        let Some((name, attrs, tag_end, self_closing)) = parse_open_tag(source, i) else {
            i += 1;
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !matches!(lower.as_str(), "script" | "style" | "template") {
            i = tag_end;
            continue;
        }
        let (content_end, block_end) = if self_closing {
            (tag_end, tag_end)
        } else if lower == "template" {
            find_matching_template(source, tag_end)
        } else {
            find_raw_close(source, tag_end, &lower)
        };
        blocks.push(RawBlock {
            name: lower,
            attrs,
            content: &source[tag_end..content_end],
            content_start: tag_end,
        });
        i = block_end.max(tag_end);
        if i == 0 {
            break;
        }
    }
    blocks
}

/// Parsed opening tag: `(name, attributes, tag_end, self_closing)`.
type OpenTag = (String, Vec<(String, Option<String>)>, usize, bool);

/// Parse an opening tag at `start` (`<`); returns (name, attrs, tag_end, self_closing).
fn parse_open_tag(source: &str, start: usize) -> Option<OpenTag> {
    let bytes = source.as_bytes();
    let mut i = start + 1;
    if bytes.get(i) == Some(&b'/') {
        return None;
    }
    let name_start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b':')
    {
        i += 1;
    }
    if i == name_start || !bytes[name_start].is_ascii_alphabetic() {
        return None;
    }
    let name = source[name_start..i].to_string();
    let mut attrs = Vec::new();
    let mut self_closing = false;
    let mut end = bytes.len();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'>' {
            i += 1;
            end = i;
            break;
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'>') {
            i += 2;
            self_closing = true;
            end = i;
            break;
        }
        if bytes[i] == b'/' {
            i += 1;
            continue;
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
        let attr_name = source[attr_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = None;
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
                    value = Some(source[val_start..i].to_string());
                    if i < bytes.len() {
                        i += 1;
                    }
                } else {
                    let val_start = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                        i += 1;
                    }
                    value = Some(source[val_start..i].to_string());
                }
            }
        }
        attrs.push((attr_name, value));
    }
    Some((name, attrs, end, self_closing))
}

fn scan_tag_end(source: &str, start: usize) -> Option<(String, bool, usize)> {
    // Lightweight scan of any tag at `<` returning (lowercase name, closing, tag_end).
    let bytes = source.as_bytes();
    let mut i = start + 1;
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b':')
    {
        i += 1;
    }
    if i == name_start {
        return None;
    }
    let name = source[name_start..i].to_ascii_lowercase();
    while i < bytes.len() {
        if bytes[i] == b'>' {
            i += 1;
            return Some((name, closing, i));
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'>') {
            i += 2;
            return Some((name, closing, i));
        }
        i += 1;
    }
    None
}

/// Find the matching `</template>` for a top-level `<template>` block,
/// balancing nested `<template>` tags. Returns (content_end, block_end).
fn find_matching_template(source: &str, from: usize) -> (usize, usize) {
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
        let Some((name, closing, tag_end)) = scan_tag_end(source, i) else {
            i += 1;
            continue;
        };
        if name == "template" {
            if closing {
                depth -= 1;
                if depth == 0 {
                    return (i, tag_end);
                }
            } else {
                // self-closing nested <template /> should not open a depth.
                let self_closing = tag_end >= 2 && bytes[tag_end - 2] == b'/';
                if !self_closing {
                    depth += 1;
                }
            }
        }
        i = tag_end;
    }
    (bytes.len(), bytes.len())
}

/// Find `</name>` for a script/style block; returns (content_end, block_end).
fn find_raw_close(source: &str, from: usize, name: &str) -> (usize, usize) {
    let bytes = source.as_bytes();
    let needle = format!("</{name}");
    let lower = source[from..].to_ascii_lowercase();
    let mut search = 0usize;
    while let Some(rel) = lower[search..].find(&needle) {
        let idx = from + search + rel;
        let after = idx + needle.len();
        if after < bytes.len() {
            let next = bytes[after];
            if next.is_ascii_whitespace() || next == b'>' {
                if let Some(gt) = source[after..].find('>') {
                    return (idx, after + gt + 1);
                }
            }
        }
        search += rel + 1;
        if search >= lower.len() {
            break;
        }
    }
    (bytes.len(), bytes.len())
}

fn extract_props(script: &str) -> Vec<String> {
    let mut props = Vec::new();
    if let Ok(re) = regex::Regex::new(r"defineProps\s*<\s*\{([^}]+)\}\s*>") {
        if let Some(caps) = re.captures(script) {
            let body = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if let Ok(name_re) = regex::Regex::new(r"([A-Za-z_][A-Za-z0-9_]*)\s*\??\s*:") {
                for m in name_re.captures_iter(body) {
                    if let Some(name) = m.get(1) {
                        props.push(name.as_str().to_string());
                    }
                }
            }
            return props;
        }
    }
    if let Ok(re) = regex::Regex::new(r"defineProps\s*\(\s*\[([^\]]+)\]") {
        if let Some(caps) = re.captures(script) {
            let body = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if let Ok(item_re) = regex::Regex::new(r#"['"]([A-Za-z0-9_]+)['"]"#) {
                for m in item_re.captures_iter(body) {
                    if let Some(name) = m.get(1) {
                        props.push(name.as_str().to_string());
                    }
                }
            }
            return props;
        }
    }
    if let Ok(re) = regex::Regex::new(r"defineProps\s*\(\s*\{([^)]+)\}") {
        if let Some(caps) = re.captures(script) {
            let body = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if let Ok(name_re) = regex::Regex::new(r"([A-Za-z_][A-Za-z0-9_]*)\s*:") {
                for m in name_re.captures_iter(body) {
                    if let Some(name) = m.get(1) {
                        let name = name.as_str();
                        if !["type", "default", "required", "validator"].contains(&name) {
                            props.push(name.to_string());
                        }
                    }
                }
            }
        }
    }
    props
}

fn extract_emits(script: &str) -> Vec<String> {
    let mut emits = Vec::new();
    if let Ok(re) = regex::Regex::new(r"defineEmits\s*<\s*\{([^}]+)\}\s*>") {
        if let Some(caps) = re.captures(script) {
            let body = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if let Ok(name_re) = regex::Regex::new(r#"['"]([A-Za-z0-9_]+)['"]"#) {
                for m in name_re.captures_iter(body) {
                    if let Some(name) = m.get(1) {
                        emits.push(name.as_str().to_string());
                    }
                }
            }
            return emits;
        }
    }
    if let Ok(re) = regex::Regex::new(r"defineEmits\s*\(\s*\[([^\]]+)\]") {
        if let Some(caps) = re.captures(script) {
            let body = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if let Ok(name_re) = regex::Regex::new(r#"['"]([A-Za-z0-9_]+)['"]"#) {
                for m in name_re.captures_iter(body) {
                    if let Some(name) = m.get(1) {
                        emits.push(name.as_str().to_string());
                    }
                }
            }
        }
    }
    emits
}

fn extract_exposed(script: &str) -> Vec<String> {
    let mut keys = Vec::new();
    if let Ok(re) = regex::Regex::new(r"defineExpose\s*\(\s*\{([^}]+)\}") {
        if let Some(caps) = re.captures(script) {
            let body = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if let Ok(key_re) = regex::Regex::new(r"([A-Za-z_][A-Za-z0-9_]*)\s*(?:,|$|\s*:)") {
                for m in key_re.captures_iter(body) {
                    if let Some(name) = m.get(1) {
                        keys.push(name.as_str().to_string());
                    }
                }
            }
        }
    }
    keys
}

fn extract_composables(script: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(re) = regex::Regex::new(r"\buse[A-Z][A-Za-z0-9_]*") {
        for m in re.find_iter(script) {
            let name = m.as_str().to_string();
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

fn extract_template_components(template: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let Ok(re) = regex::Regex::new(r"<([A-Z][A-Za-z0-9]*|[a-z][a-z0-9]*(?:-[a-z0-9]+)+)") else {
        return tags;
    };
    for caps in re.captures_iter(template) {
        let Some(tag) = caps.get(1) else { continue };
        let tag = tag.as_str();
        if is_custom_component(tag) && !tags.iter().any(|t| t == tag) {
            tags.push(tag.to_string());
        }
    }
    tags
}

fn is_custom_component(tag: &str) -> bool {
    if is_vue_builtin(tag) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str, path: &str) -> ParsedFile {
        VuePlugin.parse(path, src).unwrap()
    }

    #[test]
    fn extracts_setup_props_emits_exposed_composables_and_template_components() {
        let src = r#"<script setup lang="ts">
import { ref } from 'vue'
import UserCard from './UserCard.vue'
import { useAuth } from '@/composables/auth'

defineProps<{ users: User[], title: string }>()
defineEmits<{ (e: 'select', id: number): void }>()
defineExpose({ refresh })

const count = ref(0)
const { user } = useAuth()
</script>

<template>
  <div>
    <UserCard v-for="user in users" :key="user.id" :user="user" />
    <el-button @click="count++">{{ title }}</el-button>
    <template v-if="user"><span>Nested template</span></template>
  </div>
</template>"#;
        let parsed = parse(src, "src/components/UserList.vue");
        let component = &parsed.symbols[0];
        assert_eq!(component.name, "UserList");
        assert_eq!(component.kind, "class");
        assert_eq!(
            component.symbol_id,
            "src/components/UserList.vue::UserList#class"
        );
        let meta = component.metadata.as_ref().unwrap();
        assert_eq!(meta["framework"], "vue");
        assert_eq!(meta["props"], json!(["users", "title"]));
        assert_eq!(meta["emits"], json!(["select"]));
        assert_eq!(meta["exposed"], json!(["refresh"]));
        assert_eq!(meta["composables"], json!(["useAuth"]));
        assert_eq!(meta["templateComponents"], json!(["UserCard", "el-button"]));
        let module = parsed
            .symbols
            .iter()
            .find(|s| s.name.starts_with("__module___setup"))
            .expect("setup module symbol");
        assert_eq!(module.kind, "namespace");
        assert_eq!(
            parsed
                .imports
                .iter()
                .map(|i| i.specifier.as_str())
                .collect::<Vec<_>>(),
            vec!["vue", "./UserCard.vue", "@/composables/auth"]
        );
        assert!(parsed.calls.iter().any(|c| c.callee == "ref"));
    }

    #[test]
    fn extracts_options_script_and_handles_empty_and_broken_sfc() {
        let parsed = parse("", "empty.vue");
        assert_eq!(parsed.symbols.len(), 1);
        assert_eq!(parsed.symbols[0].name, "empty");

        let broken = parse("<<<not valid at all>>>", "broken.vue");
        assert_eq!(broken.symbols.len(), 1);

        let src = "<script lang=\"ts\">\nexport default {\n  name: 'MyComponent',\n}\n</script>\n<template><MyWidget /></template>";
        let parsed = parse(src, "src/components/MyComponent.vue");
        assert_eq!(parsed.symbols[0].name, "MyComponent");
        let meta = parsed.symbols[0].metadata.as_ref().unwrap();
        assert_eq!(meta["templateComponents"], json!(["MyWidget"]));
        assert!(parsed.imports.is_empty());
    }

    #[test]
    fn extracts_array_props_emits() {
        let src = "<script setup>\ndefineProps(['name', 'age', 'active'])\ndefineEmits(['click', 'submit'])\n</script>";
        let parsed = parse(src, "Array.vue");
        let meta = parsed.symbols[0].metadata.as_ref().unwrap();
        assert_eq!(meta["props"], json!(["name", "age", "active"]));
        assert_eq!(meta["emits"], json!(["click", "submit"]));
    }

    #[test]
    fn module_symbol_uses_absolute_span_in_template_first_sfc() {
        let src = "<template>\n  <div><Child /></div>\n</template>\n\n<script setup lang=\"ts\">\nimport { ref } from 'vue'\nconst count = ref(0)\n</script>\n";
        let parsed = parse(src, "src/components/TemplateFirst.vue");
        let module = parsed
            .symbols
            .iter()
            .find(|s| s.symbol_id.ends_with("__module___setup#namespace"))
            .expect("setup module symbol");
        let tag_end =
            src.find("<script setup lang=\"ts\">").unwrap() + "<script setup lang=\"ts\">".len();
        let content_end = src.find("</script>").unwrap();
        assert_eq!(module.byte_start, tag_end);
        assert_eq!(module.byte_end, content_end);
        assert_eq!(
            &src[module.byte_start..module.byte_end],
            &src[tag_end..content_end]
        );
        assert!(src[module.byte_start..module.byte_end].contains("const count"));
        assert_eq!(module.line_start, 5);
    }
}
