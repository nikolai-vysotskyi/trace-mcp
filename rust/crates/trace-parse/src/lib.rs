// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Parser plugin registry and shared tree-sitter helpers.

pub mod astro;
pub mod blade;
pub mod c;
pub mod cpp;
pub mod csharp;
pub mod dart;
pub mod ejs;
pub mod elixir;
pub mod go;
pub mod haskell;
pub mod html;
pub mod integrations;
pub mod java;
pub mod kotlin;
pub mod lua;
pub mod markdown;
pub mod markup;
pub mod perl;
pub mod php;
pub mod python;
pub mod regex_base;
pub mod ruby;
pub mod rust_lang;
pub mod scala;
pub mod sql;
pub mod svelte;
pub mod swift;
pub mod ts_block;
pub mod typescript;
pub mod util;
pub mod vue;

use trace_core::{ExtractedFile, Language, ParsedFile, Result};

/// A language plugin extracts symbols, call sites and imports from one file.
///
/// Implementations must be stateless/Send/Sync so the registry can be shared
/// across indexing threads (the Rust replacement for the JS language plugins
/// under `src/indexer/plugins/language/`).
pub trait LanguagePlugin: Send + Sync {
    /// Stable plugin name (e.g. `typescript`, `php`).
    fn name(&self) -> &'static str;
    /// Languages this plugin handles.
    fn languages(&self) -> &'static [Language];
    /// Extract symbols/calls/imports from `source`.
    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile>;
}

/// Registry routing a file to the first plugin that supports its language.
pub struct ParserRegistry {
    plugins: Vec<Box<dyn LanguagePlugin>>,
}

impl Default for ParserRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ParserRegistry {
    /// Registry with all built-in language plugins (TypeScript/JS/TSX/JSX,
    /// PHP, Java, Kotlin, C#, Python, Go, Ruby, C, C++, Rust, and the
    /// template/SQL/extra-language batches).
    pub fn new() -> Self {
        Self {
            plugins: vec![
                Box::new(typescript::TypeScriptPlugin),
                Box::new(php::PhpPlugin),
                Box::new(java::JavaPlugin),
                Box::new(kotlin::KotlinPlugin),
                Box::new(csharp::CSharpPlugin),
                Box::new(python::PythonPlugin),
                Box::new(go::GoPlugin),
                Box::new(ruby::RubyPlugin),
                Box::new(blade::BladePlugin),
                Box::new(vue::VuePlugin),
                Box::new(svelte::SveltePlugin),
                Box::new(html::HtmlPlugin),
                Box::new(markdown::MarkdownPlugin),
                Box::new(ejs::EjsPlugin),
                Box::new(astro::AstroPlugin),
                Box::new(sql::SqlPlugin),
                Box::new(swift::SwiftPlugin),
                Box::new(dart::DartPlugin),
                Box::new(scala::ScalaPlugin),
                Box::new(lua::LuaPlugin),
                Box::new(elixir::ElixirPlugin),
                Box::new(perl::PerlPlugin),
                Box::new(haskell::HaskellPlugin),
                Box::new(c::CPlugin),
                Box::new(cpp::CppPlugin),
                Box::new(rust_lang::RustPlugin),
                Box::new(integrations::web::graphql::GraphQLLanguagePlugin),
                Box::new(integrations::web::prisma::PrismaLanguagePlugin),
            ],
        }
    }

    /// Register an additional plugin (higher priority than built-ins? no:
    /// appended, so built-ins win for overlapping languages). Useful in tests
    /// and for adding a language without touching the registry.
    pub fn register(&mut self, plugin: Box<dyn LanguagePlugin>) {
        self.plugins.push(plugin);
    }

    /// Plugins in registration order.
    pub fn plugins(&self) -> &[Box<dyn LanguagePlugin>] {
        &self.plugins
    }

    /// Find the plugin handling `language`.
    pub fn plugin_for(&self, language: Language) -> Option<&dyn LanguagePlugin> {
        self.plugins
            .iter()
            .find(|p| p.languages().contains(&language))
            .map(|p| p.as_ref())
    }

    /// True when a plugin can parse `path`'s language.
    pub fn supports(&self, path: &str) -> bool {
        util::language_from_path(path)
            .and_then(|lang| self.plugin_for(lang))
            .is_some()
    }

    /// Parse one file: detect language, run the plugin and attach file-level
    /// metadata (language, size, SHA-256 hash of `source`).
    ///
    /// Returns `Ok(None)` when no plugin supports the file extension.
    pub fn parse_file(&self, path: &str, source: &str) -> Result<Option<ExtractedFile>> {
        let content_hash = util::sha256_hex(source.as_bytes());
        self.parse_file_with_meta(path, source, content_hash, source.len())
    }

    /// Like [`parse_file`], but with the content hash and byte length already
    /// computed from the raw file bytes by the caller (the indexer). This
    /// guarantees the stored hash/length describe the bytes on disk and are
    /// not recomputed from a possibly lossy text conversion.
    pub fn parse_file_with_meta(
        &self,
        path: &str,
        source: &str,
        content_hash: String,
        byte_length: usize,
    ) -> Result<Option<ExtractedFile>> {
        let Some(language) = util::language_from_path(path) else {
            return Ok(None);
        };
        let Some(plugin) = self.plugin_for(language) else {
            return Ok(None);
        };
        let parsed = plugin.parse(path, source)?;
        Ok(Some(ExtractedFile {
            path: normalize_path_separators(path),
            language,
            content_hash,
            byte_length,
            symbols: parsed.symbols,
            calls: parsed.calls,
            imports: parsed.imports,
        }))
    }
}

/// Normalize a path to forward slashes only when it actually contains a
/// backslash. Walked/indexed paths already use `/`, so the common case copies
/// the path directly instead of running the replacement scan.
fn normalize_path_separators(path: &str) -> String {
    if path.as_bytes().contains(&b'\\') {
        path.replace('\\', "/")
    } else {
        path.to_string()
    }
}

/// Supported extensions across all registered plugins (documentation helper).
pub fn supported_extensions() -> Vec<&'static str> {
    let mut all: Vec<&'static str> = Vec::new();
    for lang in Language::all() {
        for ext in lang.extensions() {
            if !all.contains(ext) {
                all.push(ext);
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_routes_known_languages() {
        let registry = ParserRegistry::new();
        assert!(registry.supports("src/a.ts"));
        assert!(registry.supports("src/a.tsx"));
        assert!(registry.supports("src/a.js"));
        assert!(registry.supports("app/Models/User.php"));
        assert!(registry.supports("src/main/java/App.java"));
        assert!(registry.supports("src/Main.kt"));
        assert!(registry.supports("scripts/build.kts"));
        assert!(registry.supports("src/Program.cs"));
        assert!(registry.supports("resources/views/home.blade.php"));
        assert!(registry.supports("src/App.vue"));
        assert!(registry.supports("src/App.svelte"));
        assert!(registry.supports("public/index.html"));
        assert!(registry.supports("docs/guide.md"));
        assert!(registry.supports("views/page.ejs"));
        assert!(registry.supports("src/pages/index.astro"));
        assert!(registry.supports("src/main.c"));
        assert!(registry.supports("src/main.h"));
        assert!(registry.supports("src/main.cpp"));
        assert!(registry.supports("src/main.hpp"));
        assert!(registry.supports("src/main.rs"));
        assert!(!registry.supports("notes.xyz"));
    }

    #[test]
    fn parse_file_returns_none_for_unknown_extension() {
        let registry = ParserRegistry::new();
        assert!(registry
            .parse_file("notes.xyz", "plain text")
            .unwrap()
            .is_none());
    }

    #[test]
    fn parse_file_attaches_hash_and_size() {
        let registry = ParserRegistry::new();
        let src = "export function hello(name: string) { return name; }\n";
        let file = registry.parse_file("src/hello.ts", src).unwrap().unwrap();
        assert_eq!(file.language, Language::TypeScript);
        assert_eq!(file.byte_length, src.len());
        assert_eq!(file.content_hash.len(), 64);
        assert!(file.symbols.iter().any(|s| s.name == "hello"));
    }

    #[test]
    fn parse_file_keeps_forward_slashes_and_normalizes_backslashes() {
        let registry = ParserRegistry::new();
        let src = "export function hello(name: string) { return name; }\n";
        let plain = registry.parse_file("src/hello.ts", src).unwrap().unwrap();
        assert_eq!(plain.path, "src/hello.ts");

        let windows = registry
            .parse_file("src\\nested\\hello.ts", src)
            .unwrap()
            .unwrap();
        assert_eq!(windows.path, "src/nested/hello.ts");
        // Unicode content/labels keep the same forward-slash path.
        let unicode_src = "// café 😀\nexport function greet() { return 'héllo'; }\n";
        let unicode = registry
            .parse_file("src\\café\\greet.ts", unicode_src)
            .unwrap()
            .unwrap();
        assert_eq!(unicode.path, "src/café/greet.ts");
        assert!(unicode.symbols.iter().any(|s| s.name == "greet"));
    }
}
