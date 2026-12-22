// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Minimal Vue SFC language plugin — mirrors the extraction contract of
//! `src/indexer/plugins/language/vue/index.ts` that the web framework
//! integrations (Vue / Nuxt) depend on:
//!
//! - one component symbol `path::Name#class` (`metadata.framework = "vue"`,
//!   `metadata.sfc = true`) carrying `templateComponents`, `composables`,
//!   `props`, `emits`, `exposed`;
//! - `<script setup>` synthetic module symbol `path::__module___setup#namespace`;
//! - `<script>` top-level symbols parsed with the TypeScript plugin;
//! - import references from both script blocks (consumed by the pipeline's
//!   relative import resolver).

use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::{ImportRef, Language, ParsedFile, Result};

use crate::integrations::web::scan;
use crate::typescript::TypeScriptPlugin;
use crate::LanguagePlugin;

const VUE_BUILTINS: &[&str] = &[
    "component",
    "transition",
    "transition-group",
    "keep-alive",
    "teleport",
    "suspense",
    "Transition",
    "TransitionGroup",
    "KeepAlive",
    "Teleport",
    "Suspense",
    "Component",
    "RouterView",
    "RouterLink",
    "router-view",
    "router-link",
];

const HTML_ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

const SVG_ELEMENTS: &[&str] = &[
    "svg",
    "circle",
    "clipPath",
    "defs",
    "desc",
    "ellipse",
    "feBlend",
    "feColorMatrix",
    "feComponentTransfer",
    "feComposite",
    "feConvolveMatrix",
    "feDiffuseLighting",
    "feDisplacementMap",
    "feFlood",
    "feFuncA",
    "feFuncB",
    "feFuncG",
    "feFuncR",
    "feGaussianBlur",
    "feImage",
    "feMerge",
    "feMergeNode",
    "feMorphology",
    "feOffset",
    "feSpecularLighting",
    "feTile",
    "feTurbulence",
    "filter",
    "foreignObject",
    "g",
    "image",
    "line",
    "linearGradient",
    "marker",
    "mask",
    "path",
    "pattern",
    "polygon",
    "polyline",
    "radialGradient",
    "rect",
    "stop",
    "switch",
    "symbol",
    "text",
    "textPath",
    "tspan",
    "use",
    "view",
];

struct SfcBlocks {
    template: Option<(String, usize)>,
    script_setup: Option<(String, usize)>,
    script: Option<(String, usize)>,
}

struct RawBlock {
    content: String,
    content_offset: usize,
}

fn find_tag_block(source: &str, tag: &str) -> Option<RawBlock> {
    let open_needle = format!("<{tag}");
    let close_needle = format!("</{tag}>");

    // Locate the first valid opening tag not inside an HTML comment.
    let mut search_from = 0usize;
    let mut open_start = None;
    while let Some(rel) = source[search_from..].find(&open_needle) {
        let cand = search_from + rel;
        let after = cand + open_needle.len();
        let next = source[after..].chars().next();
        let valid = matches!(
            next,
            Some(' ') | Some('\t') | Some('\n') | Some('\r') | Some('>') | Some('/')
        );
        let in_comment = {
            let before = &source[..cand];
            let last_open = before.rfind("<!--");
            let last_close = before.rfind("-->");
            match (last_open, last_close) {
                (Some(s), Some(e)) => s > e,
                (Some(_), None) => true,
                _ => false,
            }
        };
        if valid && !in_comment {
            open_start = Some(cand);
            break;
        }
        search_from = after;
    }
    let open_start = open_start?;
    let after = open_start + open_needle.len();
    let tag_end_rel = source[after..].find('>')?;
    let attrs = &source[after..after + tag_end_rel];
    let content_start = after + tag_end_rel + 1;
    if attrs.trim_end().ends_with('/') {
        return Some(RawBlock {
            content: String::new(),
            content_offset: content_start,
        });
    }

    // Scan for the matching close, tracking nested same-name tags.
    let mut depth = 1usize;
    let mut cursor = content_start;
    loop {
        let next_close = source[cursor..].find(&close_needle).map(|r| cursor + r);
        let mut next_open = None;
        let mut sf = cursor;
        while let Some(rel) = source[sf..].find(&open_needle) {
            let cand = sf + rel;
            if let Some(c) = next_close {
                if cand >= c {
                    break;
                }
            }
            let a = cand + open_needle.len();
            let n = source[a..].chars().next();
            let valid = matches!(
                n,
                Some(' ') | Some('\t') | Some('\n') | Some('\r') | Some('>')
            );
            if valid {
                next_open = Some(cand);
                break;
            }
            sf = a;
        }
        match (next_open, next_close) {
            (Some(o), Some(c)) if o < c => {
                depth += 1;
                cursor = o + open_needle.len();
            }
            (_, Some(c)) => {
                depth -= 1;
                if depth == 0 {
                    return Some(RawBlock {
                        content: source[content_start..c].to_string(),
                        content_offset: content_start,
                    });
                }
                cursor = c + close_needle.len();
            }
            _ => return None,
        }
    }
}

fn parse_blocks(source: &str) -> SfcBlocks {
    let template = find_tag_block(source, "template").map(|b| (b.content, b.content_offset));
    let mut script_setup = None;
    let mut script = None;
    let mut cursor = 0usize;
    // Scan all <script> blocks; the first without `setup` is the regular
    // Options API script, the first with `setup` is `<script setup>`.
    let mut seen_setup = false;
    let mut seen_plain = false;
    while let Some(rel) = source[cursor..].find("<script") {
        let start = cursor + rel;
        let after = start + "<script".len();
        let Some(gt) = source[after..].find('>') else {
            break;
        };
        let attrs = &source[after..after + gt];
        let content_start = after + gt + 1;
        let Some(close_rel) = source[content_start..].find("</script>") else {
            break;
        };
        let content = source[content_start..content_start + close_rel].to_string();
        let is_setup = attrs.split_whitespace().any(|a| a == "setup");
        if is_setup && !seen_setup {
            script_setup = Some((content, content_start));
            seen_setup = true;
        } else if !is_setup && !seen_plain {
            script = Some((content, content_start));
            seen_plain = true;
        }
        cursor = content_start + close_rel + "</script>".len();
        if seen_setup && seen_plain {
            break;
        }
    }
    SfcBlocks {
        template,
        script_setup,
        script,
    }
}

pub fn component_name_from_path(path: &str) -> String {
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".vue")
        .to_string()
}

fn is_custom_component(tag: &str) -> bool {
    if VUE_BUILTINS.contains(&tag) {
        return false;
    }
    if tag.starts_with(|c: char| c.is_ascii_uppercase()) {
        return true;
    }
    let lower = tag.to_ascii_lowercase();
    if HTML_ELEMENTS.contains(&lower.as_str()) {
        return false;
    }
    if SVG_ELEMENTS.contains(&tag) {
        return false;
    }
    tag.contains('-')
}

pub fn template_components(template: &str) -> Vec<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE
        .get_or_init(|| Regex::new(r"<([A-Z][A-Za-z0-9]*|[a-z][a-z0-9]*(?:-[a-z0-9]+)+)").unwrap());
    let mut seen = Vec::new();
    for cap in re.captures_iter(template) {
        let tag = &cap[1];
        if is_custom_component(tag) && !seen.iter().any(|s| s == tag) {
            seen.push(tag.to_string());
        }
    }
    seen
}

fn dedup(v: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in v {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

pub fn extract_props(script: &str) -> Vec<String> {
    let mut props = Vec::new();
    // Type-based: defineProps<{ prop: type; ... }>()
    let type_re = Regex::new(r"(?s)defineProps\s*<\s*\{([^}]+)\}\s*>").unwrap();
    if let Some(cap) = type_re.captures(script) {
        let name_re = Regex::new(r"(\w+)\s*[?]?\s*:").unwrap();
        for m in name_re.captures_iter(&cap[1]) {
            props.push(m[1].to_string());
        }
        return dedup(props);
    }
    let array_re = Regex::new(r"defineProps\s*\(\s*\[([^\]]+)\]").unwrap();
    if let Some(cap) = array_re.captures(script) {
        let item_re = Regex::new(r#"['"](\w+)['"]"#).unwrap();
        for m in item_re.captures_iter(&cap[1]) {
            props.push(m[1].to_string());
        }
        return dedup(props);
    }
    let obj_re = Regex::new(r"defineProps\s*\(\s*\{([^)]+)\}").unwrap();
    if let Some(cap) = obj_re.captures(script) {
        let name_re = Regex::new(r"(\w+)\s*:").unwrap();
        for m in name_re.captures_iter(&cap[1]) {
            let name = &m[1];
            if !["type", "default", "required", "validator"].contains(&name) {
                props.push(name.to_string());
            }
        }
        return dedup(props);
    }
    props
}

pub fn extract_emits(script: &str) -> Vec<String> {
    let type_re = Regex::new(r"(?s)defineEmits\s*<\s*\{([^}]+)\}\s*>").unwrap();
    if let Some(cap) = type_re.captures(script) {
        let name_re = Regex::new(r#"['"](\w+)['"]"#).unwrap();
        return name_re
            .captures_iter(&cap[1])
            .map(|m| m[1].to_string())
            .collect();
    }
    let array_re = Regex::new(r"defineEmits\s*\(\s*\[([^\]]+)\]").unwrap();
    if let Some(cap) = array_re.captures(script) {
        let name_re = Regex::new(r#"['"](\w+)['"]"#).unwrap();
        return name_re
            .captures_iter(&cap[1])
            .map(|m| m[1].to_string())
            .collect();
    }
    Vec::new()
}

pub fn extract_exposed(script: &str) -> Vec<String> {
    let re = Regex::new(r"defineExpose\s*\(\s*\{([^}]+)\}").unwrap();
    let Some(cap) = re.captures(script) else {
        return Vec::new();
    };
    let prop_re = Regex::new(r"(\w+)\s*(?:,|$|\s*:)").unwrap();
    prop_re
        .captures_iter(&cap[1])
        .map(|m| m[1].to_string())
        .collect()
}

pub fn extract_composables(script: &str) -> Vec<String> {
    let re = Regex::new(r"\buse[A-Z]\w+").unwrap();
    dedup(
        re.find_iter(script)
            .map(|m| m.as_str().to_string())
            .collect(),
    )
}

pub struct VuePlugin;

impl LanguagePlugin for VuePlugin {
    fn name(&self) -> &'static str {
        "vue-language"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Vue]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        let blocks = parse_blocks(source);
        let component_name = component_name_from_path(path);

        let mut parsed = ParsedFile::default();
        let mut meta = Map::new();
        meta.insert("framework".into(), json!("vue"));
        meta.insert("sfc".into(), json!(true));

        let mut props = Vec::new();
        let mut emits = Vec::new();
        let mut exposed = Vec::new();
        let mut composables = Vec::new();

        // Component symbol (always first).
        let mut component = trace_core::ExtractedSymbol::new(
            path,
            &component_name,
            "class",
            None,
            None,
            None,
            0,
            source.len(),
            1,
            scan::line_count(source),
        );
        component.symbol_id = format!("{path}::{component_name}#class");
        let component_idx = parsed.symbols.len();
        parsed.symbols.push(component);

        if let Some((setup_content, setup_offset)) = &blocks.script_setup {
            props = extract_props(setup_content);
            emits = extract_emits(setup_content);
            exposed = extract_exposed(setup_content);
            composables = extract_composables(setup_content);
            let setup_line_shift =
                scan::line_count(&source[..(*setup_offset).min(source.len())]) - 1;
            let mut setup_calls: Vec<trace_core::CallSite> = Vec::new();

            // Imports from setup content via the TypeScript plugin (parse via
            // a synthetic .ts path, then remap symbol ids back to the .vue
            // path).
            if let Ok(script_parsed) = parse_ts_block(path, setup_content) {
                append_imports(
                    &mut parsed.imports,
                    script_parsed.imports,
                    setup_content,
                    *setup_offset,
                    source,
                );
                setup_calls = script_parsed.calls;
            }

            // Synthetic module pseudo-symbol. The whole `<script setup>` body
            // is module-level, so every call site found in that block is
            // attributed to this module symbol rather than discarded.
            let tag = "__module___setup";
            let mut module_sym = trace_core::ExtractedSymbol::new(
                path,
                format!("{tag}:{component_name}"),
                "namespace",
                None,
                None,
                Some(format!("(sfc setup body) {path}")),
                0,
                setup_content.len(),
                1,
                scan::line_count(setup_content),
            );
            module_sym.symbol_id = format!("{path}::{tag}#namespace");
            module_sym.metadata = Some(json!({ "synthetic": true, "moduleBody": true }));
            let setup_module_idx = parsed.symbols.len();
            parsed.symbols.push(module_sym);
            for mut call in setup_calls {
                call.caller_index = Some(setup_module_idx);
                call.line += setup_line_shift;
                parsed.calls.push(call);
            }
        }

        if let Some((script_content, script_offset)) = &blocks.script {
            if let Ok(script_parsed) = parse_ts_block(path, script_content) {
                let line_shift =
                    scan::line_count(&source[..(*script_offset).min(source.len())]) - 1;
                let symbol_offset = parsed.symbols.len();
                for mut sym in script_parsed.symbols {
                    sym.byte_start += *script_offset;
                    sym.byte_end += *script_offset;
                    sym.line_start += line_shift;
                    sym.line_end += line_shift;
                    if let Some(p) = sym.parent_index {
                        sym.parent_index = Some(p + symbol_offset);
                    }
                    parsed.symbols.push(sym);
                }
                for mut call in script_parsed.calls {
                    if let Some(idx) = call.caller_index {
                        call.caller_index = Some(idx + symbol_offset);
                    }
                    call.line += line_shift;
                    parsed.calls.push(call);
                }
                append_imports(
                    &mut parsed.imports,
                    script_parsed.imports,
                    script_content,
                    *script_offset,
                    source,
                );
            }

            let tag = "__module___script";
            let mut module_sym = trace_core::ExtractedSymbol::new(
                path,
                format!("{tag}:{component_name}"),
                "namespace",
                None,
                None,
                Some(format!("(sfc script body) {path}")),
                0,
                script_content.len(),
                1,
                scan::line_count(script_content),
            );
            module_sym.symbol_id = format!("{path}::{tag}#namespace");
            module_sym.metadata = Some(json!({ "synthetic": true, "moduleBody": true }));
            parsed.symbols.push(module_sym);
        }

        let template_tags = blocks
            .template
            .as_ref()
            .map(|(content, _)| template_components(content))
            .unwrap_or_default();

        if !template_tags.is_empty() {
            meta.insert("templateComponents".into(), json!(template_tags));
        }
        if !composables.is_empty() {
            meta.insert("composables".into(), json!(composables));
        }
        if !props.is_empty() {
            meta.insert("props".into(), json!(props));
        }
        if !emits.is_empty() {
            meta.insert("emits".into(), json!(emits));
        }
        if !exposed.is_empty() {
            meta.insert("exposed".into(), json!(exposed));
        }
        parsed.symbols[component_idx].metadata = Some(Value::Object(meta));
        parsed.symbols[component_idx].parent_index = None;

        Ok(parsed)
    }
}

fn append_imports(
    out: &mut Vec<ImportRef>,
    imports: Vec<ImportRef>,
    block_content: &str,
    block_offset: usize,
    full_source: &str,
) {
    let base_line = scan::line_count(&full_source[..block_offset.min(full_source.len())]) - 1;
    // ImportRef::line from TypeScriptPlugin is 1-based relative to the block.
    let _ = block_content;
    for mut imp in imports {
        imp.line += base_line;
        out.push(imp);
    }
}

/// Parse a `<script>` block with the TypeScript plugin under a synthetic
/// `.ts` path, then rewrite symbol ids back to the Vue path.
fn parse_ts_block(path: &str, content: &str) -> Result<ParsedFile> {
    let synthetic = format!("{path}.ts");
    let mut parsed = TypeScriptPlugin.parse(&synthetic, content)?;
    let prefix = format!("{synthetic}::");
    let replacement = format!("{path}::");
    for sym in &mut parsed.symbols {
        if let Some(rest) = sym.symbol_id.strip_prefix(&prefix) {
            sym.symbol_id = format!("{replacement}{rest}");
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_script_calls_remap_caller_index() {
        let source = "<template><div/></template>\n<script lang=\"ts\">\nfunction alpha() { beta(); }\nfunction beta() { return 1; }\n</script>\n";
        let parsed = VuePlugin.parse("src/App.vue", source).unwrap();
        let alpha_idx = parsed
            .symbols
            .iter()
            .position(|s| s.name == "alpha")
            .expect("alpha symbol");
        let beta_idx = parsed
            .symbols
            .iter()
            .position(|s| s.name == "beta")
            .expect("beta symbol");
        assert!(alpha_idx > 0, "component symbol occupies index 0");
        let call = parsed
            .calls
            .iter()
            .find(|c| c.callee == "beta")
            .expect("beta call site");
        assert_eq!(call.caller_index, Some(alpha_idx));
        assert_ne!(call.caller_index, Some(beta_idx));
        assert_eq!(call.line, 3);
    }

    #[test]
    fn setup_calls_attribute_to_setup_module_symbol() {
        let source = "<template><div/></template>\n<script setup lang=\"ts\">\nconst value = useThing();\n</script>\n";
        let parsed = VuePlugin.parse("src/App.vue", source).unwrap();
        let module_idx = parsed
            .symbols
            .iter()
            .position(|s| s.symbol_id == "src/App.vue::__module___setup#namespace")
            .expect("setup module symbol");
        let call = parsed
            .calls
            .iter()
            .find(|c| c.callee == "useThing")
            .expect("useThing call site");
        assert_eq!(call.caller_index, Some(module_idx));
        assert_eq!(call.line, 3);
    }
}
