// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

use std::path::Path;

/// Source language handled by a parser plugin.
///
/// The string form matches the `files.language` values stored by the
/// TypeScript implementation (`typescript`, `javascript`, `tsx`, `php`,
/// `java`, `kotlin`, `csharp`, `python`, `go`, `ruby`, `blade`, `vue`,
/// `svelte`, `html`, `markdown`, `ejs`, `astro`, `sql`, `swift`, `dart`,
/// `scala`, `lua`, `elixir`, `perl`, `haskell`, `c`, `cpp`, `rust`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    TypeScript,
    JavaScript,
    Tsx,
    Jsx,
    Php,
    Java,
    Kotlin,
    CSharp,
    Python,
    Go,
    Ruby,
    Blade,
    Vue,
    Svelte,
    Html,
    Markdown,
    Ejs,
    Astro,
    Sql,
    Swift,
    Dart,
    Scala,
    Lua,
    Elixir,
    Perl,
    Haskell,
    C,
    Cpp,
    Rust,
    GraphQL,
    Prisma,
}

impl Language {
    /// Detect a language from a file extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        // Two-part extension wins over the final suffix (`.blade.php` must not
        // be swallowed by the PHP plugin). Compared as bytes so the common
        // lowercase case never allocates a lowercased filename.
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            const BLADE_PHP: &[u8] = b".blade.php";
            let bytes = name.as_bytes();
            if bytes.len() >= BLADE_PHP.len()
                && bytes[bytes.len() - BLADE_PHP.len()..].eq_ignore_ascii_case(BLADE_PHP)
            {
                return Some(Language::Blade);
            }
        }
        let ext = path.extension()?.to_str()?;
        if ext.bytes().any(|b| b.is_ascii_uppercase()) {
            Self::from_extension_lower(&ext.to_ascii_lowercase())
        } else {
            Self::from_extension_lower(ext)
        }
    }

    fn from_extension_lower(ext: &str) -> Option<Self> {
        match ext {
            "ts" | "mts" | "cts" => Some(Language::TypeScript),
            "tsx" => Some(Language::Tsx),
            "js" | "mjs" | "cjs" => Some(Language::JavaScript),
            "jsx" => Some(Language::Jsx),
            "php" | "phtml" => Some(Language::Php),
            "java" => Some(Language::Java),
            "kt" | "kts" => Some(Language::Kotlin),
            "cs" => Some(Language::CSharp),
            "py" | "pyi" => Some(Language::Python),
            "go" => Some(Language::Go),
            "rb" | "rake" => Some(Language::Ruby),
            "vue" => Some(Language::Vue),
            "svelte" => Some(Language::Svelte),
            "html" | "htm" => Some(Language::Html),
            "md" | "mdx" | "markdown" | "qmd" => Some(Language::Markdown),
            "ejs" => Some(Language::Ejs),
            "astro" => Some(Language::Astro),
            "sql" => Some(Language::Sql),
            "swift" => Some(Language::Swift),
            "dart" => Some(Language::Dart),
            "scala" | "sc" => Some(Language::Scala),
            "lua" | "luau" => Some(Language::Lua),
            "ex" | "exs" => Some(Language::Elixir),
            "pl" | "pm" | "t" => Some(Language::Perl),
            "hs" | "lhs" => Some(Language::Haskell),
            "c" | "h" => Some(Language::C),
            // Mirrors `CppLanguagePlugin.supportedExtensions` in TS.
            "cpp" | "cxx" | "cc" | "hpp" | "hxx" | "hh" | "h++" | "ino" | "pde" => {
                Some(Language::Cpp)
            }
            "rs" => Some(Language::Rust),
            "graphql" | "gql" => Some(Language::GraphQL),
            "prisma" => Some(Language::Prisma),
            _ => None,
        }
    }

    /// Parse a language name as stored in the DB or passed to tools.
    pub fn from_name(name: &str) -> Option<Self> {
        if name.bytes().any(|b| b.is_ascii_uppercase()) {
            Self::from_name_lower(&name.to_ascii_lowercase())
        } else {
            Self::from_name_lower(name)
        }
    }

    fn from_name_lower(name: &str) -> Option<Self> {
        match name {
            "typescript" | "ts" => Some(Language::TypeScript),
            "javascript" | "js" => Some(Language::JavaScript),
            "tsx" => Some(Language::Tsx),
            "jsx" => Some(Language::Jsx),
            "php" => Some(Language::Php),
            "java" => Some(Language::Java),
            "kotlin" | "kt" | "kts" => Some(Language::Kotlin),
            "csharp" | "c#" | "cs" => Some(Language::CSharp),
            "python" | "py" => Some(Language::Python),
            "go" => Some(Language::Go),
            "ruby" | "rb" => Some(Language::Ruby),
            "blade" => Some(Language::Blade),
            "vue" => Some(Language::Vue),
            "svelte" => Some(Language::Svelte),
            "html" => Some(Language::Html),
            "markdown" | "md" => Some(Language::Markdown),
            "ejs" => Some(Language::Ejs),
            "astro" => Some(Language::Astro),
            "sql" => Some(Language::Sql),
            "swift" => Some(Language::Swift),
            "dart" => Some(Language::Dart),
            "scala" => Some(Language::Scala),
            "lua" => Some(Language::Lua),
            "elixir" | "ex" => Some(Language::Elixir),
            "perl" | "pl" => Some(Language::Perl),
            "haskell" | "hs" => Some(Language::Haskell),
            "c" => Some(Language::C),
            "cpp" | "c++" => Some(Language::Cpp),
            "rust" | "rs" => Some(Language::Rust),
            "graphql" | "gql" => Some(Language::GraphQL),
            "prisma" => Some(Language::Prisma),
            _ => None,
        }
    }

    /// Canonical `files.language` value (mirrors the TS contract).
    pub fn as_str(&self) -> &'static str {
        match self {
            Language::TypeScript => "typescript",
            Language::JavaScript => "javascript",
            Language::Tsx => "tsx",
            Language::Jsx => "jsx",
            Language::Php => "php",
            Language::Java => "java",
            Language::Kotlin => "kotlin",
            Language::CSharp => "csharp",
            Language::Python => "python",
            Language::Go => "go",
            Language::Ruby => "ruby",
            Language::Blade => "blade",
            Language::Vue => "vue",
            Language::Svelte => "svelte",
            Language::Html => "html",
            Language::Markdown => "markdown",
            Language::Ejs => "ejs",
            Language::Astro => "astro",
            Language::Sql => "sql",
            Language::Swift => "swift",
            Language::Dart => "dart",
            Language::Scala => "scala",
            Language::Lua => "lua",
            Language::Elixir => "elixir",
            Language::Perl => "perl",
            Language::Haskell => "haskell",
            Language::C => "c",
            Language::Cpp => "cpp",
            Language::Rust => "rust",
            Language::GraphQL => "graphql",
            Language::Prisma => "prisma",
        }
    }

    /// All languages known to the current scaffold.
    pub fn all() -> &'static [Language] {
        &[
            Language::TypeScript,
            Language::JavaScript,
            Language::Tsx,
            Language::Jsx,
            Language::Php,
            Language::Java,
            Language::Kotlin,
            Language::CSharp,
            Language::Python,
            Language::Go,
            Language::Ruby,
            Language::Blade,
            Language::Vue,
            Language::Svelte,
            Language::Html,
            Language::Markdown,
            Language::Ejs,
            Language::Astro,
            Language::Sql,
            Language::Swift,
            Language::Dart,
            Language::Scala,
            Language::Lua,
            Language::Elixir,
            Language::Perl,
            Language::Haskell,
            Language::C,
            Language::Cpp,
            Language::Rust,
            Language::GraphQL,
            Language::Prisma,
        ]
    }

    /// File extensions routed to this language.
    pub fn extensions(&self) -> &'static [&'static str] {
        match self {
            Language::TypeScript => &["ts", "mts", "cts"],
            Language::JavaScript => &["js", "mjs", "cjs"],
            Language::Tsx => &["tsx"],
            Language::Jsx => &["jsx"],
            Language::Php => &["php", "phtml"],
            Language::Java => &["java"],
            Language::Kotlin => &["kt", "kts"],
            Language::CSharp => &["cs"],
            Language::Python => &["py", "pyi"],
            Language::Go => &["go"],
            Language::Ruby => &["rb", "rake"],
            Language::Blade => &["blade.php"],
            Language::Vue => &["vue"],
            Language::Svelte => &["svelte"],
            Language::Html => &["html", "htm"],
            Language::Markdown => &["md", "mdx", "markdown", "qmd"],
            Language::Ejs => &["ejs"],
            Language::Astro => &["astro"],
            Language::Sql => &["sql"],
            Language::Swift => &["swift"],
            Language::Dart => &["dart"],
            Language::Scala => &["scala", "sc"],
            Language::Lua => &["lua", "luau"],
            Language::Elixir => &["ex", "exs"],
            Language::Perl => &["pl", "pm", "t"],
            Language::Haskell => &["hs", "lhs"],
            Language::C => &["c", "h"],
            Language::Cpp => &["cpp", "cxx", "cc", "hpp", "hxx", "hh", "h++", "ino", "pde"],
            Language::Rust => &["rs"],
            Language::GraphQL => &["graphql", "gql"],
            Language::Prisma => &["prisma"],
        }
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Language {
    type Err = crate::TraceError;

    /// Case-insensitive parse with an actionable error listing accepted names.
    fn from_str(value: &str) -> crate::Result<Self> {
        Self::from_name(value).ok_or_else(|| {
            let accepted = Self::all()
                .iter()
                .map(|language| language.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            crate::TraceError::invalid_input(format!(
                "unknown language '{value}' (expected one of: {accepted})"
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_language_from_extension() {
        assert_eq!(
            Language::from_path(Path::new("a/b.ts")),
            Some(Language::TypeScript)
        );
        assert_eq!(
            Language::from_path(Path::new("a/b.tsx")),
            Some(Language::Tsx)
        );
        assert_eq!(
            Language::from_path(Path::new("a/b.mjs")),
            Some(Language::JavaScript)
        );
        assert_eq!(
            Language::from_path(Path::new("a/b.php")),
            Some(Language::Php)
        );
        assert_eq!(Language::from_path(Path::new("a/b.c")), Some(Language::C));
        assert_eq!(Language::from_path(Path::new("a/b.h")), Some(Language::C));
        assert_eq!(
            Language::from_path(Path::new("a/b.cpp")),
            Some(Language::Cpp)
        );
        assert_eq!(
            Language::from_path(Path::new("a/b.hpp")),
            Some(Language::Cpp)
        );
        assert_eq!(
            Language::from_path(Path::new("a/b.rs")),
            Some(Language::Rust)
        );
        assert_eq!(Language::from_path(Path::new("a/b.xyz")), None);
    }

    #[test]
    fn names_match_ts_contract() {
        assert_eq!(Language::TypeScript.as_str(), "typescript");
        assert_eq!(Language::from_name("php"), Some(Language::Php));
        assert_eq!(Language::C.as_str(), "c");
        assert_eq!(Language::Cpp.as_str(), "cpp");
        assert_eq!(Language::from_name("c++"), Some(Language::Cpp));
        assert_eq!(Language::Rust.as_str(), "rust");
        assert_eq!(Language::from_name("rust"), Some(Language::Rust));
        // Case-insensitive aliases, no allocation for already-lowercase input.
        assert_eq!(
            Language::from_name("TypeScript"),
            Some(Language::TypeScript)
        );
        assert_eq!(Language::from_name("C#"), Some(Language::CSharp));
        assert_eq!(Language::from_name("unknown"), None);
    }

    #[test]
    fn every_language_round_trips_name_and_extension_registry() {
        use std::collections::HashSet;

        let mut seen_extensions = HashSet::new();
        for &language in Language::all() {
            let name = language.as_str();
            assert_eq!(Language::from_name(name), Some(language), "name {name}");
            assert_eq!(
                name.parse::<Language>().unwrap(),
                language,
                "FromStr {name}"
            );
            assert_eq!(language.to_string(), name);
            for ext in language.extensions() {
                assert!(
                    seen_extensions.insert(ext.to_ascii_lowercase()),
                    "extension {ext} registered for more than one language"
                );
                let path = Path::new("dir/file").with_extension(ext);
                assert_eq!(
                    Language::from_path(&path),
                    Some(language),
                    "extension {ext} of {name} ({})",
                    path.display()
                );
                // Uppercase/mixed-case paths follow the same registry.
                let upper = Path::new("dir/file").with_extension(ext.to_ascii_uppercase());
                assert_eq!(
                    Language::from_path(&upper),
                    Some(language),
                    "uppercase extension {ext} of {name}"
                );
            }
        }
    }

    #[test]
    fn blade_php_suffix_wins_and_parses_from_str_error_is_actionable() {
        assert_eq!(
            Language::from_path(Path::new("resources/views/home.blade.php")),
            Some(Language::Blade)
        );
        assert_eq!(
            Language::from_path(Path::new("resources/views/HOME.BLADE.PHP")),
            Some(Language::Blade)
        );
        assert_eq!(
            Language::from_path(Path::new("app/Models/User.php")),
            Some(Language::Php)
        );

        let err = "nope".parse::<Language>().expect_err("unknown language");
        assert_eq!(err.code(), "invalid_input");
        let message = err.to_string();
        assert!(message.contains("unknown language 'nope'"), "{message}");
        assert!(
            message.contains("rust"),
            "error should list accepted names: {message}"
        );
    }
}
