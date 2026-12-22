use std::path::Path;

/// Source language handled by a parser plugin.
///
/// The string form matches the `files.language` values stored by the
/// TypeScript implementation (`typescript`, `javascript`, `tsx`, `php`,
/// `java`, `kotlin`, `csharp`).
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
}

impl Language {
    /// Detect a language from a file extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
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
            _ => None,
        }
    }

    /// Parse a language name as stored in the DB or passed to tools.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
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
        }
    }
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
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
        assert_eq!(Language::from_path(Path::new("a/b.rs")), None);
    }

    #[test]
    fn names_match_ts_contract() {
        assert_eq!(Language::TypeScript.as_str(), "typescript");
        assert_eq!(Language::from_name("php"), Some(Language::Php));
    }
}
