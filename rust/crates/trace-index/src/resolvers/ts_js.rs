// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! TypeScript/JavaScript module resolution.
//!
//! Ported from the scaffold's relative resolver and extended with
//! `tsconfig.json` `baseUrl`/`paths` aliases (the slice of the TS
//! `EsModuleResolver` needed by the P0 fixtures).

use std::collections::HashSet;

use serde_json::Value;

use super::scratch::{normalize_into, normalize_push, with_scratch, Scratch};
use super::FileLookup;

/// TS/JS source extensions tried in order.
const TS_EXTENSIONS: &[&str] = &[
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".vue",
];

/// `tsconfig.json` / `jsconfig.json` resolution options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TsConfig {
    /// Repo-relative base directory for non-relative specifiers.
    pub base_url: Option<String>,
    /// `paths` aliases: pattern (may contain `*`) → repo-relative targets.
    pub paths: Vec<(String, Vec<String>)>,
}

/// Parse a tsconfig/jsconfig JSON document (comments and trailing commas
/// tolerated). `config_dir` is the repo-relative directory holding the config.
pub fn parse_tsconfig(json_text: &str, config_dir: &str) -> TsConfig {
    let cleaned = strip_jsonc(json_text);
    let Ok(value) = serde_json::from_str::<Value>(&cleaned) else {
        return TsConfig::default();
    };
    let Some(options) = value.get("compilerOptions").and_then(|v| v.as_object()) else {
        return TsConfig::default();
    };
    let declared_base = options.get("baseUrl").and_then(|v| v.as_str());
    let base_url = declared_base.map(|b| {
        let joined = join_path(config_dir, b);
        normalize_relative_path(&joined).unwrap_or_default()
    });

    let mut paths = Vec::new();
    if let Some(paths_obj) = options.get("paths").and_then(|v| v.as_object()) {
        for (pattern, targets) in paths_obj {
            let mut resolved_targets = Vec::new();
            if let Some(arr) = targets.as_array() {
                for target in arr.iter().filter_map(|t| t.as_str()) {
                    let base = base_url
                        .clone()
                        .unwrap_or_else(|| config_dir.trim_matches('/').to_string());
                    let joined = if base.is_empty() {
                        target.to_string()
                    } else {
                        format!("{base}/{target}")
                    };
                    resolved_targets.push(joined);
                }
            }
            if !resolved_targets.is_empty() {
                paths.push((pattern.clone(), resolved_targets));
            }
        }
        // Match TypeScript/oxc-resolver specificity: longest prefix before the
        // wildcard first (exact patterns have the longest prefix), then
        // deterministic alphabetical tie-break.
        let prefix_len = |pattern: &str| pattern.find('*').unwrap_or(pattern.len());
        paths.sort_by(|a, b| {
            prefix_len(&b.0)
                .cmp(&prefix_len(&a.0))
                .then_with(|| a.0.cmp(&b.0))
        });
    }

    TsConfig { base_url, paths }
}

/// Strip `//`/`/* */` comments and trailing commas from JSONC text.
pub fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut quote: u8 = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if b == b'\\' && i + 1 < bytes.len() {
                out.push(b as char);
                let next = input[i + 1..].chars().next().unwrap();
                out.push(next);
                i += 1 + next.len_utf8();
                continue;
            }
            if b == quote {
                in_string = false;
            }
            if b.is_ascii() {
                out.push(b as char);
                i += 1;
            } else {
                let ch = input[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }
        match b {
            b'"' => {
                in_string = true;
                quote = b;
                out.push('"');
                i += 1;
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            _ => {
                // Copy UTF-8 sequences byte-wise only for ASCII; for non-ASCII
                // preserve original char.
                if b.is_ascii() {
                    out.push(b as char);
                    i += 1;
                } else {
                    let ch = input[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
        }
    }
    // Remove trailing commas before `}` or `]`.
    let mut result = String::with_capacity(out.len());
    let chars: Vec<char> = out.chars().collect();
    let mut j = 0;
    while j < chars.len() {
        let ch = chars[j];
        if ch == ',' {
            let mut k = j + 1;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            if k < chars.len() && (chars[k] == '}' || chars[k] == ']') {
                j += 1;
                continue;
            }
        }
        result.push(ch);
        j += 1;
    }
    result
}

fn join_path(dir: &str, relative: &str) -> String {
    let dir = dir.trim_matches('/');
    let relative = relative.trim_start_matches('/');
    if dir.is_empty() {
        relative.to_string()
    } else if relative.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}/{relative}")
    }
}

/// Resolve a relative import specifier (`.`/`..`) from `from_path` to an
/// indexed repo-relative file path. Tries the exact path, common language
/// extensions, TypeScript ESM `.js → .ts` remaps, and `/index.*` files.
pub fn resolve_relative_import(
    from_path: &str,
    specifier: &str,
    files: &HashSet<String>,
) -> Option<String> {
    with_scratch(|scratch| resolve_relative_import_with(from_path, specifier, files, scratch))
}

pub(crate) fn resolve_relative_import_with<F: FileLookup + ?Sized>(
    from_path: &str,
    specifier: &str,
    files: &F,
    scratch: &mut Scratch,
) -> Option<String> {
    let Scratch {
        path, candidate, ..
    } = scratch;
    let dir = from_path.rfind('/').map(|i| &from_path[..i]).unwrap_or("");
    path.clear();
    if !normalize_push(path, dir) || !normalize_push(path, specifier) {
        return None;
    }
    if path.is_empty() {
        return None;
    }
    resolve_path_with_extensions(path, files, candidate)
}

/// Resolve a non-relative TS/JS specifier via `tsconfig` `paths` / `baseUrl`.
pub fn resolve_ts_import(
    from_path: &str,
    specifier: &str,
    files: &HashSet<String>,
    ts_config: &TsConfig,
) -> Option<String> {
    with_scratch(|scratch| resolve_ts_import_with(from_path, specifier, files, ts_config, scratch))
}

pub(crate) fn resolve_ts_import_with<F: FileLookup + ?Sized>(
    from_path: &str,
    specifier: &str,
    files: &F,
    ts_config: &TsConfig,
    scratch: &mut Scratch,
) -> Option<String> {
    if specifier.starts_with('.') {
        return resolve_relative_import_with(from_path, specifier, files, scratch);
    }
    if specifier.starts_with('/') {
        // Root-relative import (bundler-style) — try from repo root.
        let Scratch {
            path, candidate, ..
        } = scratch;
        if !normalize_into(path, specifier) {
            return None;
        }
        return resolve_path_with_extensions(path, files, candidate);
    }

    // tsconfig `paths` aliases.
    let Scratch {
        path,
        candidate,
        text,
        ..
    } = scratch;
    for (pattern, targets) in &ts_config.paths {
        if let Some(wildcard) = match_path_pattern(pattern, specifier) {
            for target in targets {
                replace_star_into(text, target, wildcard);
                if !normalize_into(path, text) {
                    continue;
                }
                if let Some(hit) = resolve_path_with_extensions(path, files, candidate) {
                    return Some(hit);
                }
            }
        }
    }

    // `baseUrl` resolves bare specifiers relative to that directory.
    if let Some(base_url) = &ts_config.base_url {
        path.clear();
        if !normalize_push(path, base_url) || !normalize_push(path, specifier) {
            return None;
        }
        if let Some(hit) = resolve_path_with_extensions(path, files, candidate) {
            return Some(hit);
        }
    }

    None
}

/// Match `specifier` against a `paths` pattern (`@/*` or exact `@app`).
fn match_path_pattern<'a>(pattern: &str, specifier: &'a str) -> Option<&'a str> {
    match pattern.find('*') {
        None => (pattern == specifier).then_some(""),
        Some(star) => {
            let prefix = &pattern[..star];
            let suffix = &pattern[star + 1..];
            if specifier.len() < prefix.len() + suffix.len() {
                return None;
            }
            if specifier.starts_with(prefix) && specifier.ends_with(suffix) {
                let end = specifier.len() - suffix.len();
                Some(&specifier[prefix.len()..end])
            } else {
                None
            }
        }
    }
}

/// Write `target.replace('*', wildcard)` into `out` without allocating.
fn replace_star_into(out: &mut String, target: &str, wildcard: &str) {
    out.clear();
    let mut parts = target.split('*');
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for part in parts {
        out.push_str(wildcard);
        out.push_str(part);
    }
}

fn resolve_path_with_extensions<F: FileLookup + ?Sized>(
    base: &str,
    files: &F,
    candidate: &mut String,
) -> Option<String> {
    // Exact path plus plain extensions.
    if files.contains(base) {
        return Some(base.to_string());
    }
    candidate.clear();
    candidate.push_str(base);
    let base_len = candidate.len();
    for ext in TS_EXTENSIONS {
        candidate.truncate(base_len);
        candidate.push_str(ext);
        if files.contains(candidate.as_str()) {
            return Some(candidate.clone());
        }
    }

    // NodeNext-style suffix aliases: `.mjs` prefers `.mts` and `.cjs`
    // prefers `.cts` before the generic TS extension list.
    for (suffix, preferred) in [(".mjs", ".mts"), (".cjs", ".cts")] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            candidate.clear();
            candidate.push_str(stripped);
            candidate.push_str(preferred);
            if files.contains(candidate.as_str()) {
                return Some(candidate.clone());
            }
        }
    }

    // TypeScript ESM style: `import './foo.js'` resolves to `foo.ts`.
    for suffix in [".js", ".jsx", ".mjs", ".cjs"] {
        let Some(stripped) = base.strip_suffix(suffix) else {
            continue;
        };
        candidate.clear();
        candidate.push_str(stripped);
        let stripped_len = candidate.len();
        for ext in TS_EXTENSIONS {
            // The exact path and the NodeNext alias above were already probed;
            // skip those duplicate candidates without touching the set.
            if *ext == suffix
                || (suffix == ".mjs" && *ext == ".mts")
                || (suffix == ".cjs" && *ext == ".cts")
            {
                continue;
            }
            candidate.truncate(stripped_len);
            candidate.push_str(ext);
            if files.contains(candidate.as_str()) {
                return Some(candidate.clone());
            }
        }
    }

    // Directory index files.
    candidate.clear();
    candidate.push_str(base);
    candidate.push_str("/index");
    let index_len = candidate.len();
    for ext in TS_EXTENSIONS {
        candidate.truncate(index_len);
        candidate.push_str(ext);
        if files.contains(candidate.as_str()) {
            return Some(candidate.clone());
        }
    }
    None
}

/// Normalise a repo-relative path, resolving `.` and `..`. Returns `None`
/// when the path escapes above the repository root.
pub fn normalize_relative_path(path: &str) -> Option<String> {
    let mut out = String::new();
    normalize_into(&mut out, path).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> HashSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn normalizes_relative_paths() {
        assert_eq!(
            normalize_relative_path("src/utils/../auth").as_deref(),
            Some("src/auth")
        );
        assert_eq!(
            normalize_relative_path("./src/./a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(normalize_relative_path("../escape"), None);
    }

    #[test]
    fn resolves_relative_import_variants() {
        let set = files(&[
            "src/auth.ts",
            "src/utils/index.ts",
            "src/helper.ts",
            "src/component.tsx",
            "src/View.vue",
        ]);
        assert_eq!(
            resolve_relative_import("src/app.ts", "./auth", &set).as_deref(),
            Some("src/auth.ts")
        );
        assert_eq!(
            resolve_relative_import("src/app.ts", "./utils", &set).as_deref(),
            Some("src/utils/index.ts")
        );
        assert_eq!(
            resolve_relative_import("src/app.ts", "./helper.js", &set).as_deref(),
            Some("src/helper.ts")
        );
        assert_eq!(
            resolve_relative_import("src/nested/deep.ts", "../component", &set).as_deref(),
            Some("src/component.tsx")
        );
        assert_eq!(
            resolve_relative_import("src/app.ts", "./View", &set).as_deref(),
            Some("src/View.vue")
        );
        assert_eq!(resolve_relative_import("src/app.ts", "react", &set), None);
    }

    #[test]
    fn resolves_tsconfig_paths_and_base_url() {
        let config = r#"{
            // comment
            "compilerOptions": {
                "baseUrl": ".",
                "paths": {
                    "@/*": ["src/*"],
                    "@components/*": ["src/components/*", "src/ui/*"],
                    "@app": ["src/app.ts"],
                },
            },
        }"#;
        let ts = parse_tsconfig(config, "web");
        assert_eq!(ts.base_url.as_deref(), Some("web"));
        let set = files(&[
            "web/src/utils/format.ts",
            "web/src/ui/Button.tsx",
            "web/src/app.ts",
            "web/src/components/Card.tsx",
        ]);
        assert_eq!(
            resolve_ts_import("web/src/main.ts", "@/utils/format", &set, &ts).as_deref(),
            Some("web/src/utils/format.ts")
        );
        assert_eq!(
            resolve_ts_import("web/src/main.ts", "@components/Card", &set, &ts).as_deref(),
            Some("web/src/components/Card.tsx")
        );
        assert_eq!(
            resolve_ts_import("web/src/main.ts", "@components/Button", &set, &ts).as_deref(),
            Some("web/src/ui/Button.tsx")
        );
        assert_eq!(
            resolve_ts_import("web/src/main.ts", "@app", &set, &ts).as_deref(),
            Some("web/src/app.ts")
        );
        // baseUrl fallback for a bare specifier.
        assert_eq!(
            resolve_ts_import("web/src/main.ts", "src/utils/format", &set, &ts).as_deref(),
            Some("web/src/utils/format.ts")
        );
        // External packages are not resolved to a file.
        assert_eq!(
            resolve_ts_import("web/src/main.ts", "react", &set, &ts),
            None
        );
    }

    #[test]
    fn strips_jsonc_comments_and_trailing_commas() {
        let text = "{\n // hi\n \"a\": [1, 2,],\n /* block */ \"b\": \"x // not comment\",\n}";
        let stripped = strip_jsonc(text);
        let v: Value = serde_json::from_str(&stripped).unwrap();
        assert_eq!(v["a"][1], 2);
        assert_eq!(v["b"], "x // not comment");
    }

    #[test]
    fn prefers_longest_tsconfig_path_prefix() {
        let config = r#"{
            "compilerOptions": {
                "baseUrl": ".",
                "paths": {
                    "@/*": ["src/*"],
                    "@/app/*": ["lib/*"]
                }
            }
        }"#;
        let ts = parse_tsconfig(config, "");
        let set = files(&["src/app/x.ts", "lib/x.ts"]);
        assert_eq!(
            resolve_ts_import("main.ts", "@/app/x", &set, &ts).as_deref(),
            Some("lib/x.ts")
        );
        assert_eq!(resolve_ts_import("main.ts", "@/other/y", &set, &ts), None);
    }

    #[test]
    fn remaps_mjs_to_mts_and_cjs_to_cts_before_generic_extensions() {
        let set = files(&[
            "src/foo.mts",
            "src/foo.ts",
            "src/bar.cts",
            "src/bar.ts",
            "src/plain.js",
        ]);
        assert_eq!(
            resolve_relative_import("src/main.ts", "./foo.mjs", &set).as_deref(),
            Some("src/foo.mts")
        );
        assert_eq!(
            resolve_relative_import("src/main.ts", "./bar.cjs", &set).as_deref(),
            Some("src/bar.cts")
        );
        assert_eq!(
            resolve_relative_import("src/main.ts", "./plain.js", &set).as_deref(),
            Some("src/plain.js")
        );
    }

    #[test]
    fn extension_probe_order_is_preserved_with_deduplicated_candidates() {
        let set = files(&[
            "src/foo.js",
            "src/foo.ts",
            "src/bar.js.ts",
            "src/bar.ts",
            "src/only.ts",
        ]);
        // Exact path wins over the `.js -> .ts` remap.
        assert_eq!(
            resolve_relative_import("src/main.ts", "./foo.js", &set).as_deref(),
            Some("src/foo.js")
        );
        // Plain `base + ext` probing runs before the suffix remap.
        assert_eq!(
            resolve_relative_import("src/main.ts", "./bar.js", &set).as_deref(),
            Some("src/bar.js.ts")
        );
        // Remap still resolves when only the mapped source file exists.
        assert_eq!(
            resolve_relative_import("src/main.ts", "./only.js", &set).as_deref(),
            Some("src/only.ts")
        );
    }
}
