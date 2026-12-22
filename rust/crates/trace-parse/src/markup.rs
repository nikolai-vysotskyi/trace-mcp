// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared HTML/SVG tag tables used by the template language plugins
//! (`html`, `vue`, `astro`, displaced from `vue/helpers.ts` and
//! `astro/helpers.ts` in the TS implementation).

/// Standard HTML elements (lowercase). Mirrors `HTML_ELEMENTS` in the TS
/// Vue/Astro helpers.
pub const HTML_ELEMENTS: &[&str] = &[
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

/// SVG elements (case as written in markup). Mirrors `SVG_ELEMENTS`.
pub const SVG_ELEMENTS: &[&str] = &[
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

/// True when `tag` (any case) is a standard HTML element.
pub fn is_html_element(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    HTML_ELEMENTS.contains(&lower.as_str())
}

/// True when `tag` matches a known SVG element name.
pub fn is_svg_element(tag: &str) -> bool {
    SVG_ELEMENTS.contains(&tag)
}

/// True for a Vue built-in component tag (`<component>`, `<Transition>`, ...).
pub fn is_vue_builtin(tag: &str) -> bool {
    matches!(
        tag,
        "component"
            | "transition"
            | "transition-group"
            | "keep-alive"
            | "teleport"
            | "suspense"
            | "Transition"
            | "TransitionGroup"
            | "KeepAlive"
            | "Teleport"
            | "Suspense"
            | "Component"
            | "RouterView"
            | "RouterLink"
            | "router-view"
            | "router-link"
    )
}

/// True for Astro built-ins excluded from component usage extraction.
pub fn is_astro_builtin(tag: &str) -> bool {
    matches!(tag, "Fragment" | "slot" | "Slot" | "Content" | "Debug")
}
