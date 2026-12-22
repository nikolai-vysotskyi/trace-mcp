// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Vue SFC view pass: component facts + render/composable edges, ported from
//! `src/indexer/plugins/language/vue/helpers.ts` + the Vue integration's
//! `resolveEdges` (`src/indexer/plugins/integration/view/vue/index.ts`).
//!
//! The scaffold has no Vue language plugin yet (WP-B), so component props /
//! emits / composables come from `<script setup>` text scanning and edges are
//! anchored to the component file; the edge types (`renders_component`,
//! `uses_composable`) and metadata match TS.

use serde_json::{json, Map, Value};

use super::{Endpoint, IntegrationEdge, IntegrationOutput, RawComponent};
use crate::regex_base::static_regex;

/// True for Vue single-file components.
pub fn is_vue_file(path: &str) -> bool {
    path.ends_with(".vue")
}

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

pub fn component_name_from_path(path: &str) -> String {
    let file_name = path.split('/').next_back().unwrap_or(path);
    file_name.trim_end_matches(".vue").to_string()
}

pub fn to_kebab_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &ch) in chars.iter().enumerate() {
        if ch.is_uppercase() && i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).map(|c| c.is_lowercase()).unwrap_or(false);
            if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                out.push('-');
            }
        }
        out.extend(ch.to_lowercase());
    }
    out
}

pub fn to_pascal_case(name: &str) -> String {
    name.split('-')
        .map(|segment| {
            let mut chars = segment.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect()
}

/// Extract Vue component facts and render/composable edges from an SFC.
pub fn extract(path: &str, source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("vue");
    let component_name = component_name_from_path(path);

    // Split `<script setup>` vs `<script>` blocks.
    let script_re = static_regex(r"<script\b([^>]*)>([\s\S]*?)</script>").expect("script regex");
    let setup_attr_re = static_regex(r"\bsetup\b").expect("setup regex");
    let mut setup_content: Option<String> = None;
    for m in script_re.captures_iter(source) {
        let attrs = &m[1];
        let body = m[2].to_string();
        let is_setup = setup_attr_re.is_match(attrs);
        if is_setup {
            setup_content = Some(body);
        }
    }

    let mut props: Vec<String> = Vec::new();
    let mut emits: Vec<String> = Vec::new();
    let mut composables: Vec<String> = Vec::new();
    if let Some(setup) = &setup_content {
        props = extract_props(setup);
        emits = extract_emits(setup);
        composables = extract_composables(setup);
    }

    let template = extract_template(source);
    let template_components = template
        .as_deref()
        .map(extract_template_components)
        .unwrap_or_default();

    let props_value = if props.is_empty() {
        None
    } else {
        let mut map = Map::new();
        for p in &props {
            map.insert(p.clone(), json!({ "type": "unknown" }));
        }
        Some(Value::Object(map))
    };

    if !template_components.is_empty() {
        out.framework_role = None;
    }

    out.components.push(RawComponent {
        name: component_name,
        kind: "component".to_string(),
        props: props_value,
        emits: if emits.is_empty() {
            None
        } else {
            Some(emits.clone())
        },
        slots: None,
        composables: if composables.is_empty() {
            None
        } else {
            Some(composables.clone())
        },
        framework: "vue".to_string(),
    });

    for tag in &template_components {
        out.edges.push(IntegrationEdge {
            source: Endpoint::CurrentFile,
            target: Endpoint::ComponentName(tag.clone()),
            edge_type: "renders_component".to_string(),
            metadata: Some(json!({ "tag": tag })),
        });
    }
    for composable in &composables {
        out.edges.push(IntegrationEdge {
            source: Endpoint::CurrentFile,
            target: Endpoint::SymbolName {
                name: composable.clone(),
                kind: Some("function".to_string()),
            },
            edge_type: "uses_composable".to_string(),
            metadata: Some(json!({ "composable": composable })),
        });
    }

    out
}

/// Extract the top-level `<template>` block with simple nesting support.
fn extract_template(source: &str) -> Option<String> {
    let open_re = static_regex(r"<template\b[^>]*>").expect("template open regex");
    let start_match = open_re.find(source)?;
    let body_start = start_match.end();
    let tag_re = static_regex(r"</?template\b").expect("template tag regex");
    let mut depth = 1i32;
    for m in tag_re.find_iter(source) {
        if m.start() < body_start {
            continue;
        }
        let is_close = source[m.start()..].starts_with("</");
        if is_close {
            depth -= 1;
            if depth == 0 {
                return Some(source[body_start..m.start()].to_string());
            }
        } else {
            depth += 1;
        }
    }
    None
}

fn is_custom_component(tag: &str) -> bool {
    if VUE_BUILTINS.contains(&tag) {
        return false;
    }
    if tag.starts_with(|c: char| c.is_uppercase()) {
        return true;
    }
    if HTML_ELEMENTS.contains(&tag.to_ascii_lowercase().as_str()) {
        return false;
    }
    if SVG_ELEMENTS.contains(&tag) {
        return false;
    }
    tag.contains('-')
}

fn extract_template_components(template: &str) -> Vec<String> {
    let tag_re =
        static_regex(r"<([A-Z][A-Za-z0-9]*|[a-z][a-z0-9]*(?:-[a-z0-9]+)+)").expect("tag regex");
    let mut seen: Vec<String> = Vec::new();
    for m in tag_re.captures_iter(template) {
        let tag = &m[1];
        if is_custom_component(tag) && !seen.iter().any(|s| s == tag) {
            seen.push(tag.to_string());
        }
    }
    seen
}

fn extract_props(script: &str) -> Vec<String> {
    let mut props = Vec::new();
    if let Some(m) = static_regex(r"defineProps\s*<\s*\{([^}]+)\}\s*>")
        .expect("props type regex")
        .captures(script)
    {
        let name_re = static_regex(r"(\w+)\s*\??\s*:").expect("prop name regex");
        for pm in name_re.captures_iter(&m[1]) {
            props.push(pm[1].to_string());
        }
        return props;
    }
    if let Some(m) = static_regex(r"defineProps\s*\(\s*\[([^\]]+)\]")
        .expect("props array regex")
        .captures(script)
    {
        let str_re = static_regex(r#"['"](\w+)['"]"#).expect("prop string regex");
        for sm in str_re.captures_iter(&m[1]) {
            props.push(sm[1].to_string());
        }
        return props;
    }
    if let Some(m) = static_regex(r"defineProps\s*\(\s*\{([^)]+)\}")
        .expect("props object regex")
        .captures(script)
    {
        let key_re = static_regex(r"(\w+)\s*:").expect("prop key regex");
        for km in key_re.captures_iter(&m[1]) {
            let name = &km[1];
            if !["type", "default", "required", "validator"].contains(&name) {
                props.push(name.to_string());
            }
        }
    }
    props
}

fn extract_emits(script: &str) -> Vec<String> {
    let mut emits = Vec::new();
    let str_re = static_regex(r#"['"](\w+)['"]"#).expect("emit string regex");
    if let Some(m) = static_regex(r"defineEmits\s*<\s*\{([^}]+)\}\s*>")
        .expect("emits type regex")
        .captures(script)
    {
        for sm in str_re.captures_iter(&m[1]) {
            emits.push(sm[1].to_string());
        }
        return emits;
    }
    if let Some(m) = static_regex(r"defineEmits\s*\(\s*\[([^\]]+)\]")
        .expect("emits array regex")
        .captures(script)
    {
        for sm in str_re.captures_iter(&m[1]) {
            emits.push(sm[1].to_string());
        }
    }
    emits
}

fn extract_composables(script: &str) -> Vec<String> {
    let re = static_regex(r"\buse[A-Z]\w*").expect("composable regex");
    let mut seen: Vec<String> = Vec::new();
    for m in re.find_iter(script) {
        let name = m.as_str().to_string();
        if !seen.contains(&name) {
            seen.push(name);
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    const SFC: &str = r#"<script setup lang="ts">
import { useUser } from './composables/useUser';
const props = defineProps<{ title: string; count?: number }>();
const emit = defineEmits<{ (e: 'save'): void }>();
const user = useUser(props.title);
</script>

<template>
  <div class="card">
    <h2>{{ props.title }}</h2>
    <UserCard :user="user" />
    <user-badge :count="props.count" />
  </div>
</template>
"#;

    #[test]
    fn extracts_component_props_emits_composables_and_render_edges() {
        let out = extract("src/components/ProfileCard.vue", SFC);
        assert_eq!(out.components.len(), 1);
        let comp = &out.components[0];
        assert_eq!(comp.name, "ProfileCard");
        assert_eq!(comp.kind, "component");
        assert_eq!(comp.framework, "vue");
        assert_eq!(
            comp.props.as_ref().unwrap()["title"],
            json!({ "type": "unknown" })
        );
        assert!(comp.props.as_ref().unwrap().get("count").is_some());
        assert_eq!(comp.emits.as_ref().unwrap(), &vec!["save".to_string()]);
        assert_eq!(
            comp.composables.as_ref().unwrap(),
            &vec!["useUser".to_string()]
        );

        let renders: Vec<&IntegrationEdge> = out
            .edges
            .iter()
            .filter(|e| e.edge_type == "renders_component")
            .collect();
        assert_eq!(renders.len(), 2);
        assert_eq!(
            renders[0].target,
            Endpoint::ComponentName("UserCard".to_string())
        );
        assert_eq!(
            renders[1].target,
            Endpoint::ComponentName("user-badge".to_string())
        );
        let uses: Vec<&IntegrationEdge> = out
            .edges
            .iter()
            .filter(|e| e.edge_type == "uses_composable")
            .collect();
        assert_eq!(uses.len(), 1);
        assert_eq!(
            uses[0].target,
            Endpoint::SymbolName {
                name: "useUser".to_string(),
                kind: Some("function".to_string())
            }
        );
    }

    #[test]
    fn maps_between_pascal_and_kebab() {
        assert_eq!(to_kebab_case("UserCard"), "user-card");
        assert_eq!(to_kebab_case("user-badge"), "user-badge");
        assert_eq!(to_pascal_case("user-card"), "UserCard");
    }

    #[test]
    fn excludes_html_and_builtin_tags() {
        let src = "<template><div><span>{{ x }}</span><RouterLink to=\"/\">home</RouterLink><MyWidget/></div></template>";
        let out = extract("src/Widget.vue", src);
        let renders: Vec<&str> = out
            .edges
            .iter()
            .filter(|e| e.edge_type == "renders_component")
            .filter_map(|e| match &e.target {
                Endpoint::ComponentName(n) => Some(n.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(renders, vec!["MyWidget"]);
    }
}
