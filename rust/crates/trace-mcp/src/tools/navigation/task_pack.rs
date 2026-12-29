// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Deterministic task pack producer for `get_task_context(mode: "pack")`.
//!
//! Mirrors `src/tools/navigation/task-pack.ts` (v2, PR #2162): structural
//! summaries, low-value path filtering, BM25 + structured lexical ranking,
//! calibrated token estimation, dynamic outline reserve budget fitting,
//! rank-order emission and the plain-text model view.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

use trace_core::{FileRow, Result, SymbolRow, TraceError};
use trace_store::{RouteRow, Store};

use crate::tools::ToolContext;

use super::common::{self, estimate_tokens_calibrated_conservative, utf16_len};
use super::task_context::{
    classify_intent, compute_task_context, extract_task_hints, is_test_file_path, RouteHint,
};

// ── Pack constants ─────────────────────────────────────────────────────────

pub(super) const PACK_DEFAULT_TOKEN_BUDGET: i64 = 3000;
pub(super) const PACK_EXISTING_REPO_TOKEN_BUDGET: i64 = 16_000;
pub(super) const PACK_SOURCE_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "rs", "java", "kt", "rb", "php", "cs",
    "cpp", "c", "h", "swift", "scala", "vue", "svelte",
];
const PACK_MAX_EXTRA_FILES: usize = 4;
const PACK_MIN_TOKEN_BUDGET: i64 = 100;
pub(super) const PACK_MAX_TOKEN_BUDGET: i64 = 30_000;
pub(super) const PACK_DEFAULT_MAX_ATTEMPTS: i64 = 3;
pub(super) const PACK_MAX_FILES: usize = 20;
pub(super) const PACK_DEFAULT_CHECK_TIMEOUT_MS: i64 = 60_000;
pub(super) const PACK_MIN_CHECK_TIMEOUT_MS: i64 = 1000;
pub(super) const PACK_MAX_CHECK_TIMEOUT_MS: i64 = 180_000;
const PACK_GIT_TIMEOUT_MS: u64 = 5000;

/// Max share of the pack budget kept free for structural summaries.
const PACK_SUMMARY_RESERVE_RATIO: f64 = 0.25;
const PACK_SNIPPET_MIN_CHARS: usize = 160;
const PACK_SUMMARY_MAX_CHARS_FLOOR: usize = 12_000;
const PACK_SUMMARY_CHARS_PER_TOKEN: i64 = 4;
const PACK_SUMMARY_MAX_SYMBOLS: usize = 60;
const PACK_SUMMARY_MAX_IMPORT_LINES: usize = 12;
const PACK_SUMMARY_MAX_ROUTE_LINES: usize = 12;
const PACK_SUMMARY_LINE_MAX_CHARS: usize = 180;
const PACK_FULL_CONTEXT_MIN_SCORE: f64 = 0.4;
const PACK_CONTEXT_SUPPORT_MIN_SCORE: f64 = 0.25;
const PACK_LEXICAL_ONLY_MAX_FILES: usize = 4;
const PACK_MAX_RANK_FILE_BYTES: u64 = 300_000;
/// Overview-fallback context is centrality guess-work, not a task match.
const PACK_OVERVIEW_CONTEXT_WEIGHT: f64 = 0.25;
/// Weight for a file mentioned by a task word that collides with its stem.
const PACK_STEM_MENTION_SCORE: i64 = 120;
/// Route handlers outrank the route-definition file that points at them.
const PACK_ROUTE_HANDLER_SCORE: i64 = 450;
/// Route-definition files stay visible as summaries, not full-content slots.
const PACK_ROUTE_DEFINITION_SCORE: i64 = 60;
/// Behavior-defining test linked to task-relevant code gets a ranking boost.
const PACK_BEHAVIOR_TEST_SCORE: i64 = 140;
/// Max verbatim symbol bodies prioritized in a structural summary.
const PACK_SUMMARY_MAX_TARGET_SYMBOLS: usize = 3;
const PACK_TARGET_SYMBOL_MAX_CHARS: usize = 1400;
const PACK_TARGET_SYMBOL_HEAD_CHARS: usize = 800;
const PACK_TARGET_SYMBOL_TAIL_CHARS: usize = 600;
const PACK_TARGET_FALLBACK_HEAD_CHARS: usize = 700;
const PACK_TARGET_FALLBACK_TAIL_CHARS: usize = 400;

const LEXICAL_MIN_TOKEN_LEN: usize = 4;
const LEXICAL_PREFIX_LEN: usize = 5;
const LEXICAL_BM25_K1: f64 = 1.2;
const LEXICAL_BM25_B: f64 = 0.75;
const LEXICAL_STEM_BONUS: f64 = 2.0;
const LEXICAL_MAX_WEIGHT: f64 = 80.0;
const LEXICAL_STRUCTURED_MAX_WEIGHT: f64 = 25.0;

/// English function words plus stack/toolchain names that only name the stack.
const LEXICAL_EN_STOPWORDS: &[&str] = &[
    "a",
    "an",
    "the",
    "and",
    "or",
    "but",
    "if",
    "then",
    "else",
    "of",
    "to",
    "in",
    "on",
    "at",
    "by",
    "for",
    "with",
    "from",
    "as",
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "being",
    "this",
    "that",
    "these",
    "those",
    "it",
    "its",
    "also",
    "into",
    "over",
    "under",
    "about",
    "after",
    "before",
    "between",
    "during",
    "without",
    "within",
    "via",
    "not",
    "no",
    "nor",
    "so",
    "than",
    "too",
    "very",
    "can",
    "could",
    "should",
    "would",
    "will",
    "just",
    "do",
    "does",
    "did",
    "done",
    "has",
    "have",
    "had",
    "having",
    "i",
    "you",
    "he",
    "she",
    "we",
    "they",
    "them",
    "his",
    "her",
    "our",
    "your",
    "their",
    "what",
    "which",
    "who",
    "whom",
    "whose",
    "when",
    "where",
    "why",
    "how",
    "all",
    "any",
    "each",
    "every",
    "other",
    "some",
    "such",
    "only",
    "own",
    "same",
    "more",
    "most",
    "less",
    "least",
    "many",
    "much",
    "few",
    "both",
    "either",
    "neither",
    "because",
    "while",
    "whether",
    "until",
    "unless",
    "since",
    "although",
    "though",
    "even",
    "still",
    "yet",
    "ever",
    "never",
    "again",
    "once",
    "here",
    "there",
    "out",
    "off",
    "up",
    "down",
    "laravel",
    "php",
    "phpunit",
    "symfony",
    "wordpress",
    "drupal",
    "django",
    "flask",
    "rails",
    "react",
    "angular",
    "vue",
    "svelte",
    "nextjs",
    "nuxt",
    "express",
    "nestjs",
    "composer",
    "npm",
    "pnpm",
    "yarn",
    "webpack",
    "vite",
];

/// Russian function words.
const LEXICAL_RU_STOPWORDS: &[&str] = &[
    "и",
    "в",
    "во",
    "не",
    "что",
    "он",
    "на",
    "я",
    "с",
    "со",
    "как",
    "а",
    "то",
    "все",
    "она",
    "так",
    "его",
    "но",
    "да",
    "ты",
    "к",
    "у",
    "же",
    "вы",
    "за",
    "бы",
    "по",
    "только",
    "ее",
    "мне",
    "было",
    "вот",
    "от",
    "меня",
    "еще",
    "нет",
    "о",
    "из",
    "ему",
    "теперь",
    "когда",
    "даже",
    "ну",
    "вдруг",
    "ли",
    "если",
    "уже",
    "или",
    "ни",
    "быть",
    "был",
    "него",
    "до",
    "вас",
    "нибудь",
    "опять",
    "уж",
    "вам",
    "ведь",
    "там",
    "потом",
    "себя",
    "ничего",
    "ей",
    "может",
    "они",
    "тут",
    "где",
    "есть",
    "надо",
    "ней",
    "для",
    "мы",
    "те",
    "их",
    "чем",
    "была",
    "сам",
    "чтоб",
    "без",
    "будто",
    "чего",
    "раз",
    "тоже",
    "себе",
    "под",
    "будет",
    "ж",
    "тогда",
    "кто",
    "этот",
    "того",
    "потому",
    "этого",
    "какой",
    "совсем",
    "ним",
    "здесь",
    "эту",
    "сказать",
    "всех",
    "никогда",
    "сегодня",
    "можно",
    "при",
    "наконец",
    "два",
    "об",
    "другой",
    "хоть",
    "после",
    "над",
    "больше",
    "тот",
    "через",
    "эти",
    "нас",
    "про",
    "всего",
    "них",
    "какая",
    "много",
    "разве",
    "моя",
    "впрочем",
    "хорошо",
    "свою",
    "этой",
    "перед",
    "иногда",
    "лучше",
    "чуть",
    "том",
    "нельзя",
    "такой",
    "им",
    "более",
    "всегда",
    "конечно",
    "всю",
    "между",
    "это",
    "чтобы",
    "также",
];

/// Russian stems for generic prompt/instruction wording that would otherwise
/// match unrelated files. Domain terms (доступ, тикет, контакт, гейт, ...) stay.
const LEXICAL_RU_STOP_ROOTS: &[&str] = &[
    "мероп",
    "орган",
    "конкр",
    "укаж",
    "именн",
    "примен",
    "маршр",
    "ничег",
    "меня",
    "трога",
    "через",
    "измен",
    "синт",
    "услов",
];

const RU_NOUN_ENDINGS: &[&str] = &[
    "", "а", "я", "ы", "и", "у", "ю", "е", "о", "ом", "ем", "ой", "ей", "ам", "ям", "ах", "ях",
    "ов", "ев", "ами", "ями",
];

const RU_STOP_EXPLICIT: &[&str] = &[
    "который",
    "которая",
    "которое",
    "которые",
    "которого",
    "которой",
    "которому",
    "которую",
    "котором",
    "которых",
    "которым",
    "которыми",
    "открыть",
    "открыт",
    "открыта",
    "открыто",
    "открыты",
    "открывает",
    "открывают",
    "открывается",
    "открываться",
    "открывать",
    "открывая",
    "открытие",
    "открытия",
];

fn lexical_ru_stop_forms() -> &'static HashSet<String> {
    static FORMS: OnceLock<HashSet<String>> = OnceLock::new();
    FORMS.get_or_init(|| {
        let mut set = HashSet::new();
        set.insert("как".to_string());
        for ending in RU_NOUN_ENDINGS {
            set.insert(format!("файл{ending}"));
            set.insert(format!("класс{ending}"));
        }
        for ending in ["е", "я", "ю", "ем", "ях", "ей", "ям", "ями"] {
            set.insert(format!("пол{ending}"));
        }
        for ending in ["ь", "я", "ю", "ем", "е"] {
            set.insert(format!("контрол{ending}"));
        }
        for form in RU_STOP_EXPLICIT {
            set.insert((*form).to_string());
        }
        set
    })
}

const GREENFIELD_FILES: [&str; 3] = ["index.html", "style.css", "app.js"];
pub(super) const PACK_PATCH_CONTRACT_FILES: &str =
    "map path -> full new content (new file or full rewrite)";
pub(super) const PACK_PATCH_CONTRACT_EDITS: &str =
    "array of {file, old, new} exact unique string replacements";

/// Entry-point basenames get a small ranking boost (mirrors TS `ENTRY_BASENAMES`).
const PACK_ENTRY_BASENAMES: &[&str] = &[
    "index.html",
    "style.css",
    "app.js",
    "index.js",
    "index.ts",
    "index.tsx",
    "index.jsx",
    "index.mjs",
    "index.cjs",
    "main.js",
    "main.ts",
    "main.tsx",
    "main.py",
    "main.go",
    "main.rs",
    "main.c",
    "main.cpp",
    "app.ts",
    "app.tsx",
    "server.js",
    "server.ts",
    "cli.js",
    "cli.ts",
    "__init__.py",
    "mod.rs",
];

fn pack_create_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(create|scaffold|bootstrap|from scratch|new project|greenfield)\b")
            .expect("valid pack create regex")
    })
}

/// English "build ... (web) app/site/page/game/dashboard/tool/demo" prompts.
/// The captured span before the target noun is checked against edit/test
/// verbs in `matches_create_task` (mirrors TS `BUILD_CREATE_TASK_RE`).
fn pack_build_create_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\bbuild\b([^.!?\n]{0,120}?)\b(?:web\s+)?(?:app|application|site|website|page|game|dashboard|tool|demo)\b",
        )
        .expect("valid build create regex")
    })
}

fn pack_build_create_exclude_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:existing|tests?|testing|spec|specs|fix|fixes|fixed|bug|bugs|refactor|update|updates|modify|modifies|change|changes|edit|edits|patch|migrate|migration|deploy)\b",
        )
        .expect("valid build create exclude regex")
    })
}

fn matches_create_task(task: &str, docs_only: bool) -> bool {
    if pack_create_regex().is_match(task) {
        return true;
    }
    static NEW: OnceLock<Regex> = OnceLock::new();
    let new_word = NEW.get_or_init(|| Regex::new(r"(?i)\bnew\b").expect("valid new word regex"));
    for caps in pack_build_create_regex().captures_iter(task) {
        let between = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if !pack_build_create_exclude_regex().is_match(between)
            && (docs_only || new_word.is_match(between))
        {
            return true;
        }
    }
    false
}

pub(super) fn pack_clamp_budget(value: i64) -> i64 {
    value.clamp(PACK_MIN_TOKEN_BUDGET, PACK_MAX_TOKEN_BUDGET)
}

// ── Lexical tokenization / stopwords ───────────────────────────────────────

fn lexical_tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_lexical_stopword(token: &str) -> bool {
    if LEXICAL_EN_STOPWORDS.contains(&token) || LEXICAL_RU_STOPWORDS.contains(&token) {
        return true;
    }
    if lexical_ru_stop_forms().contains(token) {
        return true;
    }
    LEXICAL_RU_STOP_ROOTS
        .iter()
        .any(|root| token.starts_with(root))
}

fn lexical_terms(text: &str) -> Vec<String> {
    lexical_tokenize(text)
        .into_iter()
        .filter(|term| utf16_len(term) >= LEXICAL_MIN_TOKEN_LEN && !is_lexical_stopword(term))
        .collect()
}

fn lexical_prefix(token: &str) -> String {
    token.chars().take(LEXICAL_PREFIX_LEN).collect()
}

/// Query/document token variants: keep the original plus a simple singular
/// form so `tickets` matches `ticket`/`Ticket*` and vice versa. Mirrors TS
/// `lexicalTokenVariants`.
fn lexical_token_variants(token: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![token.to_string()];
    let chars: Vec<char> = token.chars().collect();
    if chars.len() >= 5 && token.ends_with("ies") {
        let singular: String = chars[..chars.len() - 3].iter().collect::<String>() + "y";
        if utf16_len(&singular) >= LEXICAL_MIN_TOKEN_LEN {
            out.push(singular);
        }
    } else if chars.len() >= 5 && token.ends_with('s') && !token.ends_with("ss") {
        let singular: String = chars[..chars.len() - 1].iter().collect();
        if utf16_len(&singular) >= LEXICAL_MIN_TOKEN_LEN {
            out.push(singular);
        }
    }
    out
}

fn lexical_prefix_variants(token: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for variant in lexical_token_variants(token) {
        let prefix = lexical_prefix(&variant);
        if !out.contains(&prefix) {
            out.push(prefix);
        }
    }
    out
}

fn structured_tokens(text: &str) -> Vec<String> {
    static CAMEL: OnceLock<Regex> = OnceLock::new();
    let camel = CAMEL.get_or_init(|| Regex::new(r"([a-z0-9])([A-Z])").expect("camel regex"));
    let spaced = camel.replace_all(text, "$1 $2");
    let mut out = Vec::new();
    for token in lexical_tokenize(&spaced) {
        if utf16_len(&token) >= LEXICAL_MIN_TOKEN_LEN && !is_lexical_stopword(&token) {
            out.push(token.clone());
        }
        if token.contains('_') {
            for part in token.split('_') {
                if utf16_len(part) >= LEXICAL_MIN_TOKEN_LEN && !is_lexical_stopword(part) {
                    out.push(part.to_string());
                }
            }
        }
    }
    out
}

// ── Path normalization and safety ──────────────────────────────────────────

pub(super) fn pack_clamp_timeout_ms(value: i64) -> i64 {
    value.clamp(PACK_MIN_CHECK_TIMEOUT_MS, PACK_MAX_CHECK_TIMEOUT_MS)
}

/// Normalize a pack path to a forward-slash relative path, or null when unsafe.
/// Mirrors TS `normalizePackRelPath`.
pub(super) fn normalize_pack_rel_path(raw: &str) -> Option<String> {
    if raw.is_empty() || utf16_len(raw) > 1024 {
        return None;
    }
    if raw.contains('\0') {
        return None;
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return None;
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    let slashed = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in slashed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

pub(super) fn pack_is_external(file_path: &str) -> bool {
    file_path.starts_with("__external__/") || file_path.contains("/__external__/")
}

/// Well-known credential basename patterns (mirrors TS `isSensitiveFile`).
const PACK_SENSITIVE_BASENAME_PATTERNS: &[&str] = &[
    ".env",
    ".env.*",
    "*.env",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.crt",
    "*.cer",
    "*.keystore",
    "*.jks",
    "*.credentials",
    "*.token",
    "*.secrets",
    "credentials.json",
    "service-account*.json",
    "id_rsa",
    "id_rsa.*",
    "id_ed25519",
    "id_ed25519.*",
    "id_dsa",
    "id_ecdsa",
    ".htpasswd",
    ".netrc",
    ".npmrc",
    ".pypirc",
];

const PACK_SECRET_STORE_DATA_EXTENSIONS: &[&str] = &[
    ".yaml",
    ".yml",
    ".json",
    ".toml",
    ".env",
    ".pem",
    ".key",
    ".crt",
    ".cer",
    ".p12",
    ".pfx",
    ".jks",
    ".keystore",
    ".credentials",
    ".token",
    ".secrets",
    ".tfvars",
    ".tfstate",
    ".ini",
    ".conf",
    ".config",
    ".properties",
];

fn pack_match_glob(name: &str, pattern: &str) -> bool {
    if name == pattern {
        return true;
    }
    if pattern == ".env.*" && name.starts_with(".env.") && name.len() > 5 {
        return true;
    }
    if pattern.ends_with(".*") && !pattern.starts_with('*') {
        let prefix = &pattern[..pattern.len() - 2];
        if name == prefix {
            return true;
        }
        if name.starts_with(prefix)
            && name[prefix.len()..].starts_with('.')
            && name.len() > prefix.len() + 1
        {
            return true;
        }
    }
    if pattern.starts_with("*.") && !pattern[1..].contains('*') {
        let ext = &pattern[1..];
        if name.ends_with(ext) {
            return true;
        }
    }
    if pattern.starts_with('*') && pattern.ends_with('*') && pattern.len() > 2 {
        let sub = &pattern[1..pattern.len() - 1];
        if name.contains(sub) {
            return true;
        }
    }
    if pattern.contains('*') && !pattern.starts_with('*') && !pattern.ends_with('*') {
        if let Some(idx) = pattern.find('*') {
            let prefix = &pattern[..idx];
            let suffix = &pattern[idx + 1..];
            if name.starts_with(prefix) && name.ends_with(suffix) {
                return true;
            }
        }
    }
    false
}

fn pack_extname_lower(basename: &str) -> &str {
    match basename.rfind('.') {
        Some(idx) if idx > 0 => &basename[idx..],
        _ => "",
    }
}

/// Sensitive credential path check ported from TS `src/utils/security.ts`.
pub(super) fn pack_is_sensitive_file(file_path: &str) -> bool {
    let base = pack_basename_lower(file_path);
    let ext = pack_extname_lower(&base);
    for pattern in PACK_SENSITIVE_BASENAME_PATTERNS {
        if pack_match_glob(&base, pattern) {
            return true;
        }
    }
    if base.contains("secret") && PACK_SECRET_STORE_DATA_EXTENSIONS.contains(&ext) {
        return true;
    }
    if PACK_SECRET_STORE_DATA_EXTENSIONS.contains(&ext) {
        let dir = match file_path.rfind('/') {
            Some(idx) => &file_path[..idx],
            None => "",
        };
        if dir
            .split(['/', '\\'])
            .filter(|seg| !seg.is_empty())
            .any(|seg| {
                let lower = seg.to_ascii_lowercase();
                lower == "secret" || lower == "secrets"
            })
        {
            return true;
        }
    }
    false
}

fn pack_is_env_path(rel_path: &str) -> bool {
    let base = pack_basename_lower(rel_path);
    base == ".env" || base.starts_with(".env.") || base.ends_with(".env")
}

pub(in crate::tools) fn pack_is_restricted_path(rel_path: &str) -> bool {
    pack_is_external(rel_path) || pack_is_sensitive_file(rel_path) || pack_is_env_path(rel_path)
}

// ── Check definition protection (mirrors TS check-paths.ts) ────────────────

const PACK_INERT_DOTFILES: &[&str] = &[
    ".gitignore",
    ".gitattributes",
    ".gitkeep",
    ".dockerignore",
    ".npmignore",
    ".editorconfig",
    ".nvmrc",
    ".prettierignore",
];

const PACK_CHECK_CONFIG_BASENAMES: &[&str] = &[
    "pytest.ini",
    "conftest.py",
    "build.rs",
    "makefile",
    "gnumakefile",
    "justfile",
    "tox.ini",
    "setup.cfg",
    "noxfile.py",
    "tsconfig.json",
    ".trace-mcp.json",
    ".trace.json",
];

const PACK_MANIFEST_BASENAMES: &[&str] = &[
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "pnpm-workspace.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "jsconfig.json",
    "composer.json",
    "composer.lock",
    "pyproject.toml",
    "requirements.txt",
    "cargo.toml",
    "cargo.lock",
    "go.mod",
    "go.sum",
    "pipfile",
    "pipfile.lock",
    "setup.py",
    "gemfile",
    "gemfile.lock",
    "mix.exs",
    "mix.lock",
    "package.swift",
    "pubspec.yaml",
    "pubspec.lock",
    "build.gradle",
    "build.gradle.kts",
    "pom.xml",
];

const PACK_SCAFFOLD_MANIFEST_BASENAMES: &[&str] = &[
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "jsconfig.json",
    "composer.json",
    "composer.lock",
    "pyproject.toml",
    "cargo.toml",
    "cargo.lock",
    "go.mod",
    "pipfile",
];

const PACK_EXTRA_TEST_DIRS: &[&str] = &["e2e", "cypress", "__mocks__"];
const PACK_HELPER_DIRS: &[&str] = &[
    "script", "scripts", "tool", "tools", "bin", "ci", "hack", "tasks", "task", "test", "tests",
    "@types", "fixtures", "fixture", "mocks", "mock", "helpers",
];
const PACK_HELPER_WORDS: &[&str] = &[
    "check",
    "checks",
    "verify",
    "validate",
    "lint",
    "test",
    "tests",
    "spec",
    "probe",
    "guard",
    "build",
    "setup",
    "fixture",
    "mock",
    "helper",
    "runner",
    "run",
    "preinstall",
    "postinstall",
    "prebuild",
    "postbuild",
    "prepare",
];
const PACK_PACKAGE_MANAGERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
const PACK_PACKAGE_NON_SCRIPTS: &[&str] = &[
    "install",
    "i",
    "add",
    "remove",
    "rm",
    "uninstall",
    "update",
    "up",
    "upgrade",
    "ci",
    "init",
    "create",
    "exec",
    "x",
    "dlx",
    "publish",
    "pack",
    "config",
    "link",
    "unlink",
    "prune",
    "audit",
    "outdated",
    "why",
    "list",
    "ls",
    "info",
    "view",
    "help",
    "cache",
    "store",
    "workspace",
    "workspaces",
    "set",
    "get",
    "login",
    "logout",
    "whoami",
    "version",
    "rebuild",
    "fund",
];

pub(in crate::tools) fn pack_is_automation_path(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    let parts: Vec<&str> = lower.split('/').collect();
    let base = parts.last().copied().unwrap_or("");
    if parts[..parts.len().saturating_sub(1)]
        .iter()
        .any(|part| part.starts_with('.'))
    {
        return true;
    }
    base.starts_with('.') && !PACK_INERT_DOTFILES.contains(&base)
}

fn pack_glob_to_regex(pattern: &str) -> Option<Regex> {
    let mut out = String::from("^");
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '*' {
            if i + 1 < chars.len() && chars[i + 1] == '*' {
                if i + 2 < chars.len() && chars[i + 2] == '/' {
                    out.push_str("(?:.*/)?");
                    i += 3;
                    continue;
                }
                out.push_str(".*");
                i += 2;
                continue;
            }
            out.push_str("[^/]*");
        } else if ch == '?' {
            out.push_str("[^/]");
        } else {
            out.push_str(&regex::escape(&ch.to_string()));
        }
        i += 1;
    }
    out.push('$');
    Regex::new(&out).ok()
}

pub(in crate::tools) fn pack_protected_entry_matches(rel_path: &str, entry: &str) -> bool {
    let raw = entry.trim().replace('\\', "/");
    if raw.is_empty() {
        return false;
    }
    if raw.contains('*') || raw.contains('?') {
        let pattern = raw
            .trim_start_matches("./")
            .trim_start_matches('/')
            .trim_end_matches('/');
        if pattern.is_empty() {
            return false;
        }
        return pack_glob_to_regex(pattern)
            .is_some_and(|re| re.is_match(rel_path) || re.is_match(&format!("{rel_path}/")));
    }
    let norm = raw.trim_end_matches('/');
    if norm.is_empty() {
        return false;
    }
    rel_path == norm || rel_path.starts_with(&format!("{norm}/"))
}

fn pack_is_helper_like_path(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    if segments[..segments.len().saturating_sub(1)]
        .iter()
        .any(|segment| PACK_HELPER_DIRS.contains(segment))
    {
        return true;
    }
    let base = segments.last().copied().unwrap_or("");
    let tokens: Vec<&str> = base
        .split(['-', '_', '.'])
        .filter(|t| !t.is_empty())
        .collect();
    tokens.iter().any(|token| PACK_HELPER_WORDS.contains(token))
}

/// `Some("check")` = never editable; `Some("manifest")` = protected when it
/// already exists (a greenfield create patch may scaffold it once).
pub(in crate::tools) fn pack_protected_check_kind(
    rel_path: &str,
    extra: &BTreeSet<String>,
) -> Option<&'static str> {
    if extra
        .iter()
        .any(|entry| pack_protected_entry_matches(rel_path, entry))
    {
        return Some("check");
    }
    if is_test_file_path(rel_path) {
        return Some("check");
    }
    let lower = rel_path.to_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    if segments[..segments.len().saturating_sub(1)]
        .iter()
        .any(|seg| PACK_EXTRA_TEST_DIRS.contains(seg))
    {
        return Some("check");
    }
    let base = segments.last().copied().unwrap_or("");
    if PACK_CHECK_CONFIG_BASENAMES.contains(&base) {
        return Some("check");
    }
    if base.contains(".config.") {
        let ext = pack_path_extension(rel_path);
        if matches!(
            ext.as_str(),
            "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "json"
        ) {
            return Some("check");
        }
    }
    if let Some(rest) = base.strip_prefix("tsconfig") {
        if rest.ends_with(".json") && (rest == ".json" || rest.starts_with('.')) {
            return Some("check");
        }
    }
    if PACK_MANIFEST_BASENAMES.contains(&base) || base.ends_with(".lock") {
        return Some(if PACK_SCAFFOLD_MANIFEST_BASENAMES.contains(&base) {
            "manifest"
        } else {
            "check"
        });
    }
    None
}

struct PackCommandToken {
    path: String,
    directory: bool,
    config_like: bool,
}

fn pack_split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in text.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            continue;
        }
        if ch.is_whitespace() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

fn pack_strip_command_token(raw: &str) -> String {
    let mut out = raw.trim().to_string();
    if out.starts_with('-') {
        if let Some(idx) = out.find('=') {
            if idx + 1 < out.len() {
                out = out[idx + 1..].to_string();
            }
        }
    }
    if let Some(idx) = out.find("::") {
        if idx > 0 {
            out.truncate(idx);
        }
    }
    // Strip `:line` / `:line:col` position suffixes.
    if let Some(colon) = out.rfind(':') {
        let suffix = &out[colon + 1..];
        if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
            let mut candidate = &out[..colon];
            if let Some(colon2) = candidate.rfind(':') {
                let suffix2 = &candidate[colon2 + 1..];
                if !suffix2.is_empty() && suffix2.chars().all(|c| c.is_ascii_digit()) {
                    candidate = &candidate[..colon2];
                }
            }
            out = candidate.to_string();
        }
    }
    out.trim_matches(|c| c == '"' || c == '\'')
        .trim_start_matches('(')
        .trim_end_matches([';', ')', ','])
        .to_string()
}

fn pack_path_like_token(token: &str) -> bool {
    if token.is_empty() || token == "." || token == ".." {
        return false;
    }
    let bytes = token.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    if token.starts_with('-')
        || token.starts_with('~')
        || token.starts_with('$')
        || token.chars().any(|c| ":|&;<>(){}[]*?#".contains(c))
    {
        return false;
    }
    // ENV=value assignment
    if let Some(eq) = token.find('=') {
        let name = &token[..eq];
        if !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            return false;
        }
    }
    let has_slash = token.contains('/') || token.contains('\\');
    let has_ext = token.rsplit('.').next().is_some_and(|ext| {
        !ext.is_empty() && ext != token && ext.chars().all(|c| c.is_ascii_alphanumeric())
    });
    if !has_slash && !has_ext {
        let lower = token.to_lowercase();
        return PACK_EXTRA_TEST_DIRS.contains(&lower.as_str())
            || PACK_HELPER_DIRS.contains(&lower.as_str())
            || ["test", "tests", "__tests__", "spec", "specs", "testing"]
                .contains(&lower.as_str());
    }
    true
}

fn pack_tokens_for_command(command: Option<&Value>) -> Vec<PackCommandToken> {
    let words: Vec<String> = match command {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::String(text)) => pack_split_words(text),
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut skip_program = true;
    let mut words = words;
    let mut i = 0;
    while i < words.len() {
        let word = words[i].clone();
        // `sh -c 'node tools/verify.js'`: expand the nested command word.
        if (word == "-c" || word == "/c")
            && i + 1 < words.len()
            && words[i + 1].chars().any(char::is_whitespace)
        {
            let nested = pack_split_words(&words[i + 1]);
            words.splice(i + 1..=i + 1, nested);
            skip_program = true;
            i += 1;
            continue;
        }
        if word == "&&" || word == "||" || word == ";" || word == "|" {
            skip_program = true;
            i += 1;
            continue;
        }
        if skip_program {
            if word
                .chars()
                .take_while(|c| *c != '=')
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
                && word.contains('=')
            {
                i += 1;
                continue;
            }
            skip_program = false;
            i += 1;
            continue;
        }
        if word.starts_with('-') && !word.contains('=') {
            i += 1;
            continue;
        }
        let token = pack_strip_command_token(&word);
        if !pack_path_like_token(&token) {
            i += 1;
            continue;
        }
        let directory = token.ends_with('/')
            || !token.rsplit('.').next().is_some_and(|ext| {
                !ext.is_empty() && ext != token && ext.chars().all(|c| c.is_ascii_alphanumeric())
            });
        let Some(normalized) = normalize_pack_rel_path(token.trim_end_matches('/')) else {
            i += 1;
            continue;
        };
        let ext = pack_path_extension(&normalized);
        let config_like = !PACK_SOURCE_EXTENSIONS.contains(&ext.as_str())
            && matches!(
                ext.as_str(),
                "json" | "jsonc" | "yaml" | "yml" | "toml" | "ini" | "xml" | "cfg" | "conf"
            );
        out.push(PackCommandToken {
            path: normalized,
            directory,
            config_like,
        });
        i += 1;
    }
    out
}

fn pack_should_protect_token(token: &PackCommandToken, pack_paths: &HashSet<String>) -> bool {
    if token.directory || token.config_like {
        return true;
    }
    if pack_is_helper_like_path(&token.path) {
        return true;
    }
    let empty = BTreeSet::new();
    if pack_protected_check_kind(&token.path, &empty).is_some() {
        return true;
    }
    !pack_paths.contains(&token.path)
}

fn pack_package_script_names(command: Option<&Value>) -> Vec<String> {
    let words: Vec<String> = match command {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        Some(Value::String(text)) => pack_split_words(text),
        _ => return Vec::new(),
    };
    let mut names = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let word = &words[i];
        if word == "&&" || word == "||" || word == ";" || word == "|" {
            i += 1;
            continue;
        }
        if word.contains('=')
            && word
                .chars()
                .take_while(|c| *c != '=')
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            i += 1;
            continue;
        }
        let program = word
            .replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or(word)
            .to_lowercase();
        if !PACK_PACKAGE_MANAGERS.contains(&program.as_str()) {
            i += 1;
            continue;
        }
        i += 1;
        while i < words.len() {
            let next = &words[i];
            if next == "&&" || next == "||" || next == ";" || next == "|" {
                break;
            }
            if next.starts_with('-') {
                i += 1;
                continue;
            }
            let lower = next.to_lowercase();
            if lower == "run" || lower == "run-script" {
                i += 1;
                continue;
            }
            if PACK_PACKAGE_NON_SCRIPTS.contains(&lower.as_str()) {
                break;
            }
            names.push(next.clone());
            break;
        }
    }
    names
}

fn pack_package_script_paths(
    root: &Path,
    commands: &[Value],
    pack_paths: &HashSet<String>,
) -> Vec<String> {
    let Ok(text) = fs::read_to_string(root.join("package.json")) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(scripts) = parsed.get("scripts").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut queue: Vec<String> = Vec::new();
    for command in commands {
        queue.extend(pack_package_script_names(Some(command)));
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    while !queue.is_empty() {
        let name = queue.remove(0);
        if !seen.insert(name.clone()) {
            continue;
        }
        for variant in [name.clone(), format!("pre{name}"), format!("post{name}")] {
            let Some(Value::String(script)) = scripts.get(&variant) else {
                continue;
            };
            let command_value = Value::String(script.clone());
            for token in pack_tokens_for_command(Some(&command_value)) {
                if pack_should_protect_token(&token, pack_paths) {
                    out.push(token.path);
                }
            }
            for nested in pack_package_script_names(Some(&command_value)) {
                if !seen.contains(&nested) {
                    queue.push(nested);
                }
            }
        }
    }
    out
}

pub(in crate::tools) fn pack_protected_check_paths(
    checks: &[Value],
    extra_commands: &[String],
    extra_protected: &[String],
    root: &Path,
    pack_paths: &HashSet<String>,
) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    let mut commands: Vec<Value> = Vec::new();
    for check in checks {
        if let Some(command) = check.get("command") {
            commands.push(command.clone());
        }
    }
    for command in extra_commands {
        commands.push(Value::String(command.clone()));
    }
    for command in &commands {
        for token in pack_tokens_for_command(Some(command)) {
            if pack_should_protect_token(&token, pack_paths) {
                out.insert(token.path);
            }
        }
    }
    for helper in pack_package_script_paths(root, &commands, pack_paths) {
        out.insert(helper);
    }
    for raw in extra_protected {
        let trimmed = raw.trim().replace('\\', "/");
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains('*') || trimmed.contains('?') {
            out.insert(trimmed);
        } else if let Some(norm) = normalize_pack_rel_path(trimmed.trim_end_matches('/')) {
            out.insert(norm);
        }
    }
    out
}

/// Reject sensitive/env paths and gitignored, env or external indexed rows.
fn pack_is_rejected_path(rel_path: &str, row: Option<&FileRow>) -> bool {
    if pack_is_restricted_path(rel_path) {
        return true;
    }
    match row {
        Some(row) => {
            row.gitignored != 0
                || row
                    .language
                    .as_deref()
                    .is_some_and(|lang| lang.eq_ignore_ascii_case("env"))
        }
        None => false,
    }
}

fn pack_path_present_on_disk(root: &Path, rel_path: &str) -> bool {
    fs::symlink_metadata(root.join(rel_path)).is_ok()
}

/// Absolute path for a readable existing pack file. Only a tracked,
/// non-gitignored, non-sensitive indexed regular file whose realpath stays
/// inside `root` may be read from disk.
fn pack_readable_existing_abs(
    root: &Path,
    rel_path: &str,
    row: Option<&FileRow>,
) -> Option<std::path::PathBuf> {
    if pack_is_rejected_path(rel_path, row) {
        return None;
    }
    // A file the index missed (a stale include list) is still readable when git
    // tracks it; untracked and ignored files stay out.
    if row.is_none() && !pack_git_tracked(root, rel_path) {
        return None;
    }
    let abs = root.join(rel_path);
    let meta = fs::symlink_metadata(&abs).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let real_root = fs::canonicalize(root).ok()?;
    let real_abs = fs::canonicalize(&abs).ok()?;
    if !real_abs.starts_with(&real_root) {
        return None;
    }
    Some(abs)
}

/// Content hash of a readable existing workspace file, or null when unavailable.
fn existing_content_sha(root: &Path, store: &Store, rel_path: &str) -> Option<String> {
    let row = store.get_file(rel_path).ok().flatten();
    let abs = pack_readable_existing_abs(root, rel_path, row.as_ref())?;
    let bytes = fs::read(abs).ok()?;
    Some(common::sha256_hex(&bytes))
}

#[derive(Debug, Clone)]
pub(super) struct PackFileState {
    optional: bool,
    path: String,
    status: &'static str,
    sha256: Option<String>,
    full_content: String,
    snippet_base: String,
    content: String,
    truncated: bool,
    summary: String,
    summary_outline: String,
    full_eligible: bool,
}

fn pack_file_state(
    root: &Path,
    rel_path: &str,
    row: Option<&FileRow>,
    snippet_base: String,
) -> Option<PackFileState> {
    if pack_is_rejected_path(rel_path, row) {
        return None;
    }
    if let Some(abs) = pack_readable_existing_abs(root, rel_path, row) {
        let bytes = fs::read(&abs).ok()?;
        let full_content = String::from_utf8_lossy(&bytes).into_owned();
        let sha = common::sha256_hex(full_content.as_bytes());
        return Some(PackFileState {
            optional: false,
            path: rel_path.to_string(),
            status: "existing",
            sha256: Some(sha),
            full_content,
            snippet_base,
            content: String::new(),
            truncated: false,
            summary: String::new(),
            summary_outline: String::new(),
            full_eligible: false,
        });
    }
    // Never label a path that already exists on disk (untracked/gitignored,
    // symlink, directory, ...) as `new`: verify_patch treats that as drift and
    // the file cannot be safely read.
    if pack_path_present_on_disk(root, rel_path) {
        return None;
    }
    Some(PackFileState {
        optional: false,
        path: rel_path.to_string(),
        status: "new",
        sha256: None,
        full_content: String::new(),
        snippet_base: String::new(),
        content: String::new(),
        truncated: false,
        summary: String::new(),
        summary_outline: String::new(),
        full_eligible: false,
    })
}

fn pack_basename_lower(file_path: &str) -> String {
    file_path
        .rsplit('/')
        .next()
        .unwrap_or(file_path)
        .to_lowercase()
}

fn pack_git_tracked(root: &Path, rel_path: &str) -> bool {
    // Source files only: a config or credential file must stay index-gated.
    let ext = rel_path.rsplit_once('.').map_or("", |(_, ext)| ext);
    if !PACK_SOURCE_EXTENSIONS.contains(&ext) {
        return false;
    }
    let args = [
        "--literal-pathspecs",
        "ls-files",
        "--error-unmatch",
        "--",
        rel_path,
    ]
    .map(String::from);
    common::run_git(root, &args, PACK_GIT_TIMEOUT_MS, 4096).is_ok()
}

fn pack_git_head(root: &Path) -> Option<String> {
    let args = vec!["rev-parse".to_string(), "HEAD".to_string()];
    let bytes = common::run_git(root, &args, PACK_GIT_TIMEOUT_MS, 4096).ok()?;
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    if text.len() == 40 && text.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(text.to_ascii_lowercase())
    } else {
        None
    }
}

pub(super) fn pack_mode_for(task: &str, indexed: &[FileRow]) -> &'static str {
    let intent = classify_intent(task);
    if indexed.is_empty() {
        return "create";
    }
    if intent == "bugfix" || intent == "refactor" {
        return "edit";
    }
    // Near-empty repo with only docs/config/instructions has no code to edit:
    // a build task is greenfield creation even without "create" wording.
    let docs_only = indexed.iter().all(|row| is_non_code_pack_path(&row.path));
    if matches_create_task(task, docs_only) {
        return "create";
    }
    if intent == "understand" {
        return "understand";
    }
    "edit"
}

// ── Verification checks ────────────────────────────────────────────────────

#[derive(Default, Debug, Clone)]
pub(super) struct PackVerifyCheck {
    pub(super) name: Option<String>,
    pub(super) command: Option<String>,
    pub(super) timeout_ms: Option<f64>,
}

#[derive(Debug, Clone)]
pub(super) struct PackVerifyConfig {
    pub(super) enabled: bool,
    pub(super) run_detected: bool,
    pub(super) timeout_ms: i64,
    pub(super) checks: Vec<PackVerifyCheck>,
    pub(super) protected_paths: Vec<String>,
}

impl Default for PackVerifyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            run_detected: true,
            timeout_ms: PACK_DEFAULT_CHECK_TIMEOUT_MS,
            checks: Vec::new(),
            protected_paths: Vec::new(),
        }
    }
}

pub(super) fn pack_timeout_from_f64(n: f64) -> i64 {
    if !n.is_finite() {
        return PACK_DEFAULT_CHECK_TIMEOUT_MS;
    }
    n.clamp(
        PACK_MIN_CHECK_TIMEOUT_MS as f64,
        PACK_MAX_CHECK_TIMEOUT_MS as f64,
    )
    .round() as i64
}

/// Read the `verify` section from the merged raw config (project override wins).
fn load_pack_verify_config(root: &Path) -> PackVerifyConfig {
    let paths = trace_config::paths::Paths::resolve();
    let cfg = match trace_config::config::load_config(&paths, Some(root)) {
        Ok(cfg) => cfg,
        Err(_) => return PackVerifyConfig::default(),
    };
    let Some(obj) = cfg.raw.get("verify").and_then(Value::as_object) else {
        return PackVerifyConfig::default();
    };
    let mut out = PackVerifyConfig::default();
    if let Some(b) = obj.get("enabled").and_then(Value::as_bool) {
        out.enabled = b;
    }
    if let Some(b) = obj.get("run_detected").and_then(Value::as_bool) {
        out.run_detected = b;
    }
    if let Some(n) = obj.get("timeout_ms").and_then(Value::as_f64) {
        out.timeout_ms = pack_timeout_from_f64(n);
    }
    if let Some(items) = obj.get("protected_paths").and_then(Value::as_array) {
        for item in items {
            if let Some(path) = item.as_str() {
                let trimmed = path.trim();
                if !trimmed.is_empty() {
                    out.protected_paths.push(trimmed.to_string());
                }
            }
        }
    }
    if let Some(checks) = obj.get("checks").and_then(Value::as_array) {
        for check in checks {
            let Some(map) = check.as_object() else {
                continue;
            };
            out.checks.push(PackVerifyCheck {
                name: map.get("name").and_then(Value::as_str).map(str::to_string),
                command: map
                    .get("command")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                timeout_ms: map
                    .get("timeout_ms")
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite()),
            });
        }
    }
    out
}

fn push_pack_check(
    out: &mut Vec<Value>,
    seen: &mut HashSet<String>,
    name: String,
    command: Value,
    timeout_ms: i64,
) {
    if !seen.insert(name.clone()) {
        return;
    }
    out.push(json!({
        "name": name,
        "command": command,
        "timeoutMs": timeout_ms,
    }));
}

fn pack_package_script_checks(root: &Path) -> Vec<(String, String)> {
    if !root.join("node_modules").exists() {
        return Vec::new();
    }
    let Ok(raw) = fs::read_to_string(root.join("package.json")) else {
        return Vec::new();
    };
    let Ok(pkg) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(scripts) = pkg.get("scripts").and_then(Value::as_object) else {
        return Vec::new();
    };
    let pm = if root.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if root.join("yarn.lock").exists() {
        "yarn"
    } else if root.join("bun.lock").exists() || root.join("bun.lockb").exists() {
        "bun"
    } else {
        "npm"
    };
    let mut out = Vec::new();
    for script in ["test", "lint", "typecheck", "build", "check"] {
        let Some(value) = scripts.get(script).and_then(Value::as_str) else {
            continue;
        };
        if value.trim().is_empty() {
            continue;
        }
        out.push((format!("{pm}-{script}"), format!("{pm} run {script}")));
    }
    out
}

fn build_pack_checks(mode: &str, root: &Path, cfg: &PackVerifyConfig) -> Vec<Value> {
    if mode == "understand" {
        return Vec::new();
    }
    if !cfg.enabled {
        return Vec::new();
    }
    let default_timeout = pack_clamp_timeout_ms(cfg.timeout_ms);
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (i, check) in cfg.checks.iter().enumerate() {
        let Some(command) = check
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        else {
            continue;
        };
        let name = check
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("check-{}", i + 1));
        let timeout = check
            .timeout_ms
            .map(pack_timeout_from_f64)
            .unwrap_or(default_timeout);
        push_pack_check(&mut out, &mut seen, name, json!(command), timeout);
    }

    if cfg.run_detected {
        // Per-file syntax checks are NOT baked into the pack: verify_patch
        // auto-detects them for the files a patch actually changes.
        for (name, command) in pack_package_script_checks(root) {
            push_pack_check(&mut out, &mut seen, name, json!(command), default_timeout);
        }
    }

    out.sort_by(|a, b| {
        let an = a.get("name").and_then(Value::as_str).unwrap_or("");
        let bn = b.get("name").and_then(Value::as_str).unwrap_or("");
        an.cmp(bn)
    });
    out
}

// ── Context snippets ───────────────────────────────────────────────────────

fn pack_snippets_by_file(context_result: Option<&Value>) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let Some(result) = context_result else {
        return out;
    };
    for key in ["primary", "dependencies", "callers", "tests", "types"] {
        let Some(items) = result
            .get("sections")
            .and_then(|s| s.get(key))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for item in items {
            let Some(file) = item.get("filePath").and_then(Value::as_str) else {
                continue;
            };
            let Some(content) = item.get("content").and_then(Value::as_str) else {
                continue;
            };
            if file.is_empty() || content.is_empty() {
                continue;
            }
            match out.get(file) {
                None => {
                    out.insert(file.to_string(), content.to_string());
                }
                Some(existing) => {
                    if !existing.split("\n\n").any(|part| part == content) {
                        let joined = format!("{existing}\n\n{content}");
                        out.insert(file.to_string(), joined);
                    }
                }
            }
        }
    }
    out
}

// ── Low-value path classification (selection filters) ──────────────────────

#[derive(Debug, Clone, Copy, Default)]
struct TaskMentionFlags {
    tests: bool,
    migrations: bool,
    config: bool,
    docs: bool,
    deps: bool,
    behavior: bool,
    controller: bool,
    service: bool,
    route: bool,
    gate: bool,
}

fn task_mention_flags(task: &str) -> TaskMentionFlags {
    static TEST_RE: OnceLock<Regex> = OnceLock::new();
    static MIGRATION_RE: OnceLock<Regex> = OnceLock::new();
    static CONFIG_RE: OnceLock<Regex> = OnceLock::new();
    static DOC_RE: OnceLock<Regex> = OnceLock::new();
    static DEPS_RE: OnceLock<Regex> = OnceLock::new();
    static BEHAVIOR_RE: OnceLock<Regex> = OnceLock::new();
    static CONTROLLER_RE: OnceLock<Regex> = OnceLock::new();
    static SERVICE_RE: OnceLock<Regex> = OnceLock::new();
    static ROUTE_RE: OnceLock<Regex> = OnceLock::new();
    static GATE_RE: OnceLock<Regex> = OnceLock::new();
    let test_re = TEST_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:test|tests|testing|spec|specs|phpunit|vitest|jest|pytest)\b|тест|спецификац",
        )
        .expect("test mention regex")
    });
    let migration_re = MIGRATION_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:migration|migrations|migrate)\b|миграц").expect("migration regex")
    });
    let config_re = CONFIG_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:config|configuration|settings?)\b|конфиг|настройк")
            .expect("config regex")
    });
    let doc_re = DOC_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:docs?|documentation|readme|markdown)\b|документац|описан")
            .expect("doc regex")
    });
    let deps_re = DEPS_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:dependenc(?:y|ies)|lockfile|lock file|package\.json|composer\.json)\b|зависимост")
            .expect("deps regex")
    });
    // Behavior/gating questions ("where/how is this implemented", conditions,
    // masking, routes applied, ...). Used in understand mode to keep
    // behavior-defining tests/code instead of only BM25-ranked filler.
    let behavior_re = BEHAVIOR_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:how|where|why|explain|understand|behavior|behaviour|logic|flow|condition|conditions|gate|guard|access|permission|permissions|policy|mask|masks|masked|hidden|visible|visibility|applies|applied|works?)\b|объясн|как\b|где\b|почему|поведен|логик|услови|гейт|доступ|проверк|маск|скрыт|видим|огранич|применя|правил",
        )
        .expect("behavior mention regex")
    });
    let controller_re = CONTROLLER_RE.get_or_init(|| {
        Regex::new(r"(?i)\bcontrollers?\b|контроллер").expect("controller mention regex")
    });
    let service_re = SERVICE_RE
        .get_or_init(|| Regex::new(r"(?i)\bservices?\b|сервис").expect("service mention regex"));
    let route_re = ROUTE_RE.get_or_init(|| {
        Regex::new(r"(?i)\broutes?\b|\bendpoints?\b|маршрут").expect("route regex")
    });
    let gate_re = GATE_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:gate|gates|guard|guards|middleware|polic(?:y|ies)|authoriz(?:e|ation)|permissions?|access\s+control)\b|гейт|политик|огранич",
        )
        .expect("gate mention regex")
    });
    TaskMentionFlags {
        tests: test_re.is_match(task),
        migrations: migration_re.is_match(task),
        config: config_re.is_match(task),
        docs: doc_re.is_match(task),
        deps: deps_re.is_match(task),
        behavior: behavior_re.is_match(task),
        controller: controller_re.is_match(task),
        service: service_re.is_match(task),
        route: route_re.is_match(task),
        gate: gate_re.is_match(task),
    }
}

const LOCK_BASENAMES: &[&str] = &[
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "composer.lock",
    "cargo.lock",
    "poetry.lock",
    "pipfile.lock",
    "gemfile.lock",
    "bun.lock",
    "bun.lockb",
];
const CONFIG_EXTENSIONS: &[&str] = &["json", "jsonc", "yaml", "yml", "toml", "ini", "xml"];
const DOC_EXTENSIONS: &[&str] = &["md", "mdx", "rst", "adoc", "txt"];

fn pack_path_base_lower(rel_path: &str) -> String {
    rel_path
        .rsplit('/')
        .next()
        .unwrap_or(rel_path)
        .to_lowercase()
}

fn pack_path_extension(rel_path: &str) -> String {
    let base = pack_path_base_lower(rel_path);
    match base.rfind('.') {
        Some(dot) => base[dot + 1..].to_string(),
        None => String::new(),
    }
}

fn is_migration_pack_path(rel_path: &str) -> bool {
    static MIG_DATE_A: OnceLock<Regex> = OnceLock::new();
    static MIG_DATE_B: OnceLock<Regex> = OnceLock::new();
    let lower = rel_path.to_lowercase();
    if lower
        .split('/')
        .any(|seg| seg == "migration" || seg == "migrations")
    {
        return true;
    }
    let base = pack_path_base_lower(rel_path);
    MIG_DATE_A
        .get_or_init(|| Regex::new(r"^\d{4}_\d{2}_\d{2}_").expect("migration date regex"))
        .is_match(&base)
        || MIG_DATE_B
            .get_or_init(|| Regex::new(r"^\d{10,}_").expect("migration timestamp regex"))
            .is_match(&base)
}

fn is_lock_pack_path(rel_path: &str) -> bool {
    let base = pack_path_base_lower(rel_path);
    LOCK_BASENAMES.contains(&base.as_str()) || base.ends_with(".lock")
}

fn is_config_pack_path(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    if lower
        .split('/')
        .any(|seg| matches!(seg, "config" | "configs" | "settings" | "conf"))
    {
        return true;
    }
    let base = pack_path_base_lower(rel_path);
    static CONFIG_BASE_RE: OnceLock<Regex> = OnceLock::new();
    if CONFIG_BASE_RE
        .get_or_init(|| Regex::new(r"\.config\.[cm]?[jt]sx?$").expect("config base regex"))
        .is_match(&base)
    {
        return true;
    }
    CONFIG_EXTENSIONS.contains(&pack_path_extension(rel_path).as_str())
}

fn is_doc_pack_path(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    if lower
        .split('/')
        .any(|seg| seg == "docs" || seg == "documentation")
    {
        return true;
    }
    DOC_EXTENSIONS.contains(&pack_path_extension(rel_path).as_str())
}

const NO_CODE_BASENAMES: &[&str] = &[
    "license",
    "licence",
    "readme",
    "changelog",
    "contributing",
    "authors",
    "notice",
    "copying",
    "agents",
    "claude",
    "codeowners",
];

/// Files that carry no application code: docs/instructions, configs,
/// lockfiles, dotfiles and bare README/LICENSE-style files.
fn is_non_code_pack_path(rel_path: &str) -> bool {
    let base = pack_path_base_lower(rel_path);
    if base.starts_with('.') {
        return true;
    }
    if DOC_EXTENSIONS.contains(&pack_path_extension(rel_path).as_str()) {
        return true;
    }
    if CONFIG_EXTENSIONS.contains(&pack_path_extension(rel_path).as_str()) {
        return true;
    }
    if is_lock_pack_path(rel_path) {
        return true;
    }
    let stem = match base.rfind('.') {
        Some(dot) => &base[..dot],
        None => base.as_str(),
    };
    NO_CODE_BASENAMES.contains(&base.as_str()) || NO_CODE_BASENAMES.contains(&stem)
}

/// Test basename stripped of extension and Test/Spec suffix, lowercased.
fn test_target_stem(rel_path: &str) -> String {
    let base = pack_path_base_lower(rel_path);
    let no_ext = match base.rfind('.') {
        Some(dot) => base[..dot].to_string(),
        None => base.clone(),
    };
    for sep in ['.', '_', '-'] {
        for suffix in ["tests", "specs", "test", "spec"] {
            let tail = format!("{sep}{suffix}");
            if let Some(rest) = no_ext.strip_suffix(&tail) {
                return rest.to_string();
            }
        }
    }
    if let Some(rest) = no_ext.strip_suffix("test") {
        return rest.to_string();
    }
    if let Some(rest) = no_ext.strip_suffix("spec") {
        return rest.to_string();
    }
    no_ext
}

fn file_stem_lower(rel_path: &str) -> String {
    let base = pack_path_base_lower(rel_path);
    match base.rfind('.') {
        Some(dot) => base[..dot].to_string(),
        None => base,
    }
}

fn hint_matches_pack_path(hints: &[String], rel_path: &str) -> bool {
    hints
        .iter()
        .any(|hint| rel_path == hint || rel_path.ends_with(&format!("/{hint}")))
}

fn task_explicitly_named_file(rel_path: &str, task_lower: &str, hints: &[String]) -> bool {
    if hint_matches_pack_path(hints, rel_path) {
        return true;
    }
    let base = pack_path_base_lower(rel_path);
    utf16_len(&base) >= 4 && task_lower.contains(&base)
}

fn should_drop_low_value_path(
    rel_path: &str,
    flags: TaskMentionFlags,
    mentioned: bool,
    context_relevant: bool,
    context_stems: &HashSet<String>,
    behavior_question: bool,
) -> bool {
    if mentioned {
        return false;
    }
    if is_test_file_path(rel_path) {
        return !(context_relevant
            || (flags.tests && context_stems.contains(&test_target_stem(rel_path)))
            || behavior_question);
    }
    if is_lock_pack_path(rel_path) {
        return !(flags.deps || context_relevant);
    }
    if is_migration_pack_path(rel_path) {
        return !(flags.migrations || context_relevant);
    }
    if is_config_pack_path(rel_path) {
        return !(flags.config || context_relevant);
    }
    if is_doc_pack_path(rel_path) {
        return !(flags.docs || context_relevant);
    }
    false
}

// ── Structured outline / summaries ─────────────────────────────────────────

const HASH_COMMENT_LANGUAGES: &[&str] = &[
    "python",
    "python3",
    "py",
    "ruby",
    "rb",
    "shell",
    "bash",
    "sh",
    "zsh",
    "fish",
    "perl",
    "r",
    "yaml",
    "yml",
    "toml",
    "powershell",
    "ps1",
    "php",
    "elixir",
    "ex",
    "exs",
    "crystal",
    "cr",
    "nim",
    "julia",
    "jl",
    "makefile",
    "make",
];
const DOC_LANGUAGES: &[&str] = &[
    "markdown", "md", "mdx", "text", "txt", "rst", "asciidoc", "adoc",
];

fn take_utf16(text: &str, units: usize) -> String {
    if units >= utf16_len(text) {
        return text.to_string();
    }
    let collected: Vec<u16> = text.encode_utf16().take(units).collect();
    String::from_utf16_lossy(&collected)
}

/// UTF-16 prefix of `text` up to `cut`, line-aligned when a late newline exists.
fn snippet_prefix(text: &str, cut: usize) -> String {
    let len = utf16_len(text);
    if cut >= len {
        return text.to_string();
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut c = cut;
    if c < units.len() {
        if let Some(nl) = units[..=c].iter().rposition(|&u| u == 10) {
            if nl as f64 > (c as f64) / 2.0 {
                c = nl;
            }
        }
    }
    String::from_utf16_lossy(&units[..c.min(units.len())])
}

fn is_comment_only_source_line(trimmed: &str, language: &str) -> bool {
    if trimmed.starts_with("//") {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("--") {
        if rest.is_empty() || rest.chars().next().is_some_and(|c| c.is_whitespace()) {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix('*') {
        if rest.is_empty()
            || rest.starts_with('/')
            || rest.chars().next().is_some_and(|c| c.is_whitespace())
        {
            return true;
        }
    }
    if let Some(rest) = trimmed.strip_prefix('#') {
        if rest.starts_with('[') {
            return false;
        }
        static HASH_DIRECTIVE: OnceLock<Regex> = OnceLock::new();
        if HASH_DIRECTIVE
            .get_or_init(|| {
                Regex::new(r"^#(?:include|import|define|pragma|if|ifdef|ifndef|elif|else|endif|undef|error|warning|line)\b")
                    .expect("hash directive regex")
            })
            .is_match(trimmed)
        {
            return false;
        }
        return HASH_COMMENT_LANGUAGES.contains(&language);
    }
    false
}

/// Drop comment-only and redundant blank lines while keeping every code line
/// verbatim (including indentation), so edits can still match source text.
fn compact_code_lines(content: &str, language: Option<&str>) -> String {
    let lang = language.unwrap_or("").to_lowercase();
    if DOC_LANGUAGES.contains(&lang.as_str()) {
        return content.to_string();
    }
    let mut out: Vec<String> = Vec::new();
    let mut block: Option<&str> = None;
    let mut previous_blank = false;
    for line in content.split('\n') {
        let trimmed = line.trim();
        if block == Some("c") {
            if trimmed.contains("*/") {
                block = None;
            }
            continue;
        }
        if block == Some("html") {
            if trimmed.contains("-->") {
                block = None;
            }
            continue;
        }
        if trimmed.is_empty() {
            if !previous_blank && !out.is_empty() {
                out.push(String::new());
            }
            previous_blank = true;
            continue;
        }
        previous_blank = false;
        if trimmed.starts_with("/*") {
            if !trimmed.contains("*/") {
                block = Some("c");
            }
            continue;
        }
        if trimmed.starts_with("<!--") {
            if !trimmed.contains("-->") {
                block = Some("html");
            }
            continue;
        }
        if is_comment_only_source_line(trimmed, &lang) {
            continue;
        }
        out.push(line.to_string());
    }
    while out.last().map(|line| line.is_empty()).unwrap_or(false) {
        out.pop();
    }
    if content.ends_with('\n') {
        out.push(String::new());
    }
    let compacted = out.join("\n");
    if compacted.is_empty() {
        content.to_string()
    } else {
        compacted
    }
}

fn route_ref(route: &RouteRow) -> String {
    if let Some(id) = route.controller_symbol_id {
        return id.to_string();
    }
    if let Some(handler) = &route.handler {
        let trimmed = handler.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(middleware) = &route.middleware {
        let trimmed = middleware.trim();
        if trimmed.starts_with('{') {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
                if let Some(Value::String(reference)) = map.get("controllerRef") {
                    let trimmed_ref = reference.trim();
                    if !trimmed_ref.is_empty() {
                        return trimmed_ref.to_string();
                    }
                }
            }
        }
    }
    String::new()
}

fn route_controller_class(route: &RouteRow) -> String {
    let reference = route_ref(route);
    if reference.is_empty() {
        return String::new();
    }
    let before_method = reference.split("::").next().unwrap_or("");
    let before_at = before_method.split('@').next().unwrap_or("");
    before_at
        .split(['\\', '/', '.'])
        .next_back()
        .unwrap_or("")
        .to_string()
}

fn route_handler_label(route: &RouteRow) -> String {
    let reference = route_ref(route);
    if reference.is_empty() {
        return String::new();
    }
    if reference.contains("::") {
        let mut parts = reference.split("::");
        let cls_part = parts.next().unwrap_or("");
        let method = parts.next().unwrap_or("");
        let cls = cls_part
            .split(['\\', '/', '.'])
            .next_back()
            .unwrap_or(cls_part);
        return if !method.is_empty() {
            format!("{cls}::{method}")
        } else {
            cls.to_string()
        };
    }
    if reference.contains('@') {
        let mut parts = reference.split('@');
        let cls_part = parts.next().unwrap_or("");
        let method = parts.next().unwrap_or("");
        let cls = cls_part
            .split(['\\', '/', '.'])
            .next_back()
            .unwrap_or(cls_part);
        return if !method.is_empty() {
            format!("{cls}@{method}")
        } else {
            cls.to_string()
        };
    }
    reference
}

#[derive(Debug, Clone)]
struct RouteHandlerTarget {
    file_path: String,
    symbol_name: String,
}

fn route_handler_target_symbol(
    store: &Store,
    out: &mut Vec<RouteHandlerTarget>,
    sym: Option<SymbolRow>,
) -> bool {
    let Some(sym) = sym else {
        return false;
    };
    let Ok(Some(file)) = store.get_file_by_id(sym.file_id) else {
        return false;
    };
    if pack_is_external(&file.path) {
        return false;
    }
    out.push(RouteHandlerTarget {
        file_path: file.path,
        symbol_name: sym.name,
    });
    true
}

/// Resolve the handler (controller/service) a route points at, using the
/// route's controller symbol id, handler, `Controller::method` ref or Laravel
/// `controllerRef` JSON. Mirrors task-context's route hint resolution.
fn route_handler_targets(store: &Store, route: &RouteRow) -> Vec<RouteHandlerTarget> {
    let reference = route_ref(route);
    if reference.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<RouteHandlerTarget> = Vec::new();
    let conn = store.connection();
    if reference.chars().all(|c| c.is_ascii_digit()) {
        if let Ok(id) = reference.parse::<i64>() {
            let sym = store.get_symbol_by_id(id).ok().flatten();
            route_handler_target_symbol(store, &mut out, sym);
        }
        return out;
    }
    let normalized = reference.replace('@', "::");
    let mut candidates: Vec<String> = vec![reference.clone()];
    if normalized != reference {
        candidates.push(normalized.clone());
    }
    for candidate in &candidates {
        if let Ok(sym) = store.get_symbol_by_fqn(candidate) {
            if route_handler_target_symbol(store, &mut out, sym) {
                return out;
            }
        }
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT s.name, s.file_id FROM symbols s JOIN files f ON f.id = s.file_id \
                 WHERE lower(s.fqn) = lower(?1) AND instr(f.path, '__external__') = 0 \
                 ORDER BY s.id LIMIT 1",
                rusqlite::params![candidate],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        if let Some((name, file_id)) = row {
            if let Ok(Some(file)) = store.get_file_by_id(file_id) {
                if !pack_is_external(&file.path) {
                    out.push(RouteHandlerTarget {
                        file_path: file.path,
                        symbol_name: name,
                    });
                    return out;
                }
            }
        }
    }
    let before_method = normalized.split("::").next().unwrap_or("").to_string();
    let method_name = if normalized.contains("::") {
        normalized.split("::").nth(1).unwrap_or("").to_string()
    } else {
        String::new()
    };
    let short_class = before_method
        .rsplit(['\\', '/', '.'])
        .find(|s| !s.is_empty())
        .unwrap_or(before_method.as_str())
        .to_string();
    let class_row: Option<(String, i64)> = conn
        .query_row(
            "SELECT s.name, s.file_id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE (lower(s.fqn) = lower(?1) OR lower(s.name) = lower(?2)) \
               AND s.kind IN ('class', 'interface', 'trait', 'enum') \
               AND instr(f.path, '__external__') = 0 \
             ORDER BY s.id LIMIT 1",
            rusqlite::params![before_method, short_class],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    if let Some((class_name, file_id)) = class_row {
        if let Ok(Some(file)) = store.get_file_by_id(file_id) {
            if !pack_is_external(&file.path) {
                out.push(RouteHandlerTarget {
                    file_path: file.path,
                    symbol_name: if method_name.is_empty() {
                        class_name
                    } else {
                        method_name
                    },
                });
            }
        }
    }
    out
}

fn route_summary_line(route: &RouteRow) -> String {
    let method = route.method.to_uppercase();
    if route.uri.is_empty() {
        return String::new();
    }
    let label = route_handler_label(route);
    let mut line = format!("{method} {}", route.uri);
    if !label.is_empty() {
        line.push_str(" -> ");
        line.push_str(&label);
    }
    line.trim().to_string()
}

fn routes_for_file_summary(
    all_routes: &[RouteRow],
    row: &FileRow,
    symbols: &[SymbolRow],
    preferred_route_lines: Option<&HashSet<String>>,
) -> Vec<String> {
    let top_names: HashSet<&str> = symbols
        .iter()
        .filter(|s| s.parent_id.is_none() && !s.name.is_empty())
        .map(|s| s.name.as_str())
        .collect();
    let mut preferred: Vec<String> = Vec::new();
    let mut rest: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for route in all_routes {
        let cls = route_controller_class(route);
        if route.file_id != Some(row.id) && !(!cls.is_empty() && top_names.contains(cls.as_str())) {
            continue;
        }
        let line = route_summary_line(route);
        if line.is_empty() || !seen.insert(line.clone()) {
            continue;
        }
        if preferred_route_lines.is_some_and(|set| set.contains(&line)) {
            preferred.push(line);
        } else {
            rest.push(line);
        }
    }
    preferred.extend(rest);
    preferred
}

struct StructuralOutlineParts {
    outline: String,
    header: String,
    rest: String,
}

fn push_outline_line(lines: &mut Vec<String>, seen: &mut HashSet<String>, raw: &str) {
    let line = if utf16_len(raw) > PACK_SUMMARY_LINE_MAX_CHARS {
        format!("{}...", take_utf16(raw, PACK_SUMMARY_LINE_MAX_CHARS - 3))
    } else {
        raw.to_string()
    };
    if line.is_empty() || seen.contains(&line) {
        return;
    }
    seen.insert(line.clone());
    lines.push(line);
}

fn is_route_definition_path(rel_path: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(?:^|/)routes?/").expect("route path regex"))
        .is_match(rel_path)
}

/// Structured outline: total size, imports, symbol signatures with line ranges, routes.
fn build_structural_outline_parts(
    store: &Store,
    row: Option<&FileRow>,
    full_content: &str,
    all_routes: &[RouteRow],
    preferred_route_lines: Option<&HashSet<String>>,
) -> StructuralOutlineParts {
    let mut lines: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let raw_lines: Vec<&str> = full_content.split('\n').collect();
    let line_count = if !raw_lines.is_empty() && raw_lines[raw_lines.len() - 1].is_empty() {
        raw_lines.len() - 1
    } else {
        raw_lines.len()
    };
    push_outline_line(
        &mut lines,
        &mut seen,
        &format!(
            "[file {line_count} lines, {} chars]",
            utf16_len(full_content)
        ),
    );

    static IMPORT_RE: OnceLock<Regex> = OnceLock::new();
    let import_re = IMPORT_RE.get_or_init(|| {
        Regex::new(
            r"^\s*(?:use\s+[^;]+;|import\s+.+|from\s+\S+\s+import\s+.+|require(?:_once)?\s*\(.+?\)?\s*;?|include(?:_once)?\s+.+|namespace\s+.+|package\s+[\w.]+;?|#include\s+.+|export\s+default\s+.+|module\.exports\s*=.*|export\s*=.*)$",
        )
        .expect("import outline regex")
    });
    let mut import_count = 0usize;
    for line in full_content.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() || !import_re.is_match(trimmed) {
            continue;
        }
        if import_count >= PACK_SUMMARY_MAX_IMPORT_LINES {
            push_outline_line(&mut lines, &mut seen, "... +imports omitted");
            break;
        }
        push_outline_line(&mut lines, &mut seen, trimmed);
        import_count += 1;
    }
    let header_line_count = lines.len();

    let symbols: Vec<SymbolRow> = if let Some(row) = row {
        store.get_symbols_by_file(row.id).unwrap_or_default()
    } else {
        Vec::new()
    };
    let line_of = |s: &SymbolRow| -> i64 {
        match s.line_start {
            Some(line) if line > 0 => line,
            _ => i64::MAX,
        }
    };
    let mut usable: Vec<&SymbolRow> = symbols
        .iter()
        .filter(|s| {
            if s.name.is_empty() || s.name == "<module>" || s.name.starts_with("__module__") {
                return false;
            }
            let kind = s.kind.to_lowercase();
            !matches!(
                kind.as_str(),
                "file" | "module" | "import" | "parameter" | "local"
            )
        })
        .collect();
    usable.sort_by(|a, b| {
        line_of(a)
            .cmp(&line_of(b))
            .then_with(|| a.byte_start.cmp(&b.byte_start))
            .then_with(|| a.symbol_id.cmp(&b.symbol_id))
    });
    let mut shown = 0usize;
    for s in &usable {
        if shown >= PACK_SUMMARY_MAX_SYMBOLS {
            push_outline_line(
                &mut lines,
                &mut seen,
                &format!("... +{} more symbols", usable.len() - shown),
            );
            break;
        }
        let sig_raw = match &s.signature {
            Some(sig) if !sig.trim().is_empty() => sig.clone(),
            _ => format!("{} {}", s.kind, s.name),
        };
        static WS_RE: OnceLock<Regex> = OnceLock::new();
        let sig = WS_RE
            .get_or_init(|| Regex::new(r"\s+").expect("whitespace regex"))
            .replace_all(&sig_raw, " ")
            .trim()
            .to_string();
        if sig.is_empty() {
            continue;
        }
        let range = match s.line_start {
            Some(start) if start > 0 => {
                let mut range = format!("L{start}");
                if let Some(end) = s.line_end {
                    if end > start {
                        range.push_str(&format!("-{end}"));
                    }
                }
                Some(range)
            }
            _ => None,
        };
        let indent = if s.parent_id.is_none() { "" } else { "  " };
        match range {
            Some(range) => {
                push_outline_line(&mut lines, &mut seen, &format!("{indent}{sig} ({range})"))
            }
            None => push_outline_line(&mut lines, &mut seen, &format!("{indent}{sig}")),
        }
        shown += 1;
    }

    if let Some(row) = row {
        let routes = routes_for_file_summary(all_routes, row, &symbols, preferred_route_lines);
        for route in routes.iter().take(PACK_SUMMARY_MAX_ROUTE_LINES) {
            push_outline_line(&mut lines, &mut seen, route);
        }
        if routes.len() > PACK_SUMMARY_MAX_ROUTE_LINES {
            push_outline_line(
                &mut lines,
                &mut seen,
                &format!(
                    "... +{} more routes",
                    routes.len() - PACK_SUMMARY_MAX_ROUTE_LINES
                ),
            );
        }
    }
    let outline = lines.join("\n");
    let split = header_line_count.min(lines.len());
    let header = lines[..split].join("\n");
    let rest = lines[split..].join("\n");
    StructuralOutlineParts {
        outline,
        header,
        rest,
    }
}

struct SummaryTargetContext {
    /// Set for edit packs: editable files keep their comments, because a patch
    /// `old` string copied from a stripped body never matches the file.
    edit_mode: bool,
    query_prefixes: HashSet<String>,
    preferred_symbols_by_file: HashMap<String, Vec<String>>,
    preferred_route_lines: HashSet<String>,
    identifier_hints: Vec<String>,
}

/// Include an attached doc/comment block above a symbol for relevance scoring;
/// code output is comment-stripped anyway.
fn summary_symbol_start_line(lines: &[&str], start_line: usize, end_line: usize) -> usize {
    if start_line == 0 {
        return end_line.min(start_line);
    }
    let mut start = start_line;
    let mut look: i64 = start_line as i64 - 2;
    let mut guard = 0;
    while look >= 0 && guard < 30 {
        let trimmed = lines
            .get(look as usize)
            .map(|line| line.trim())
            .unwrap_or("");
        if trimmed.is_empty()
            || trimmed.starts_with('*')
            || trimmed.starts_with("/**")
            || trimmed.contains("*/")
            || trimmed.starts_with("//")
            || trimmed.starts_with('#')
            || trimmed.starts_with("/*")
        {
            if !trimmed.is_empty() {
                start = look as usize + 1;
            }
            look -= 1;
            guard += 1;
            continue;
        }
        break;
    }
    start.min(end_line)
}

/// UTF-16 suffix of `text` up to `max_chars`, starting after the first newline
/// once past the cut when one exists.
fn target_suffix(text: &str, max_chars: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if max_chars >= units.len() {
        return text.to_string();
    }
    let start = units.len().saturating_sub(max_chars);
    match units[start..].iter().position(|&u| u == 10) {
        Some(offset) => {
            let newline = start + offset;
            if newline + 1 < units.len() {
                String::from_utf16_lossy(&units[newline + 1..])
            } else {
                String::from_utf16_lossy(&units[start..])
            }
        }
        None => String::from_utf16_lossy(&units[start..]),
    }
}

fn head_tail_body_snippet(
    text: &str,
    max_chars: usize,
    head_chars: usize,
    tail_chars: usize,
) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max_chars {
        return text.to_string();
    }
    let head = snippet_prefix(text, head_chars.min(units.len()));
    let head_len = utf16_len(&head);
    let tail_max = tail_chars.min(units.len().saturating_sub(head_len + 1));
    let tail = target_suffix(text, tail_max);
    let tail_len = utf16_len(&tail);
    let slice_start = head_len.min(units.len());
    let slice_end = slice_start.max(units.len().saturating_sub(tail_len));
    let slice = if slice_end > slice_start {
        String::from_utf16_lossy(&units[slice_start..slice_end])
    } else {
        String::new()
    };
    let omitted = slice.split('\n').count().saturating_sub(1).max(1);
    format!("{head}\n... [{omitted} lines omitted] ...\n{tail}")
}

fn join_source_lines(lines: &[&str], start_line: usize, end_line: usize) -> String {
    if start_line == 0 || end_line < start_line {
        return String::new();
    }
    let lo = (start_line - 1).min(lines.len());
    let hi = end_line.min(lines.len());
    if lo >= hi {
        return String::new();
    }
    lines[lo..hi].join("\n")
}

fn target_fallback_body(full_content: &str, language: Option<&str>) -> String {
    let compacted = compact_code_lines(full_content, language);
    let trimmed = compacted.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    head_tail_body_snippet(
        trimmed,
        PACK_TARGET_FALLBACK_HEAD_CHARS + PACK_TARGET_FALLBACK_TAIL_CHARS,
        PACK_TARGET_FALLBACK_HEAD_CHARS,
        PACK_TARGET_FALLBACK_TAIL_CHARS,
    )
}

/// Verbatim method/function bodies for task-matched symbols. Summary layout
/// places this block before the long outline/full compacted form so tight
/// budgets keep real source lines for `edits` instead of ending at signatures.
fn build_target_symbol_snippets(
    store: &Store,
    row: Option<&FileRow>,
    full_content: &str,
    target_ctx: &SummaryTargetContext,
    full_eligible: bool,
) -> String {
    let Some(row) = row else {
        return String::new();
    };
    if full_content.is_empty() {
        return String::new();
    }
    // "markdown" is never compacted.
    let language = if target_ctx.edit_mode && full_eligible {
        Some("markdown")
    } else {
        row.language.as_deref()
    };
    let lines: Vec<&str> = full_content.split('\n').collect();
    let symbols: Vec<SymbolRow> = store.get_symbols_by_file(row.id).unwrap_or_default();
    if symbols.is_empty() {
        return if full_eligible {
            target_fallback_body(full_content, language)
        } else {
            String::new()
        };
    }
    let empty: Vec<String> = Vec::new();
    let preferred = target_ctx
        .preferred_symbols_by_file
        .get(&row.path)
        .unwrap_or(&empty);
    let mut preferred_index: HashMap<String, usize> = HashMap::new();
    for (i, name) in preferred.iter().enumerate() {
        preferred_index.entry(name.to_lowercase()).or_insert(i);
    }
    let identifier_hints_lower: Vec<String> = target_ctx
        .identifier_hints
        .iter()
        .map(|hint| hint.to_lowercase())
        .collect();

    struct TargetCandidate {
        symbol_id: String,
        name: String,
        start_line: usize,
        end_line: usize,
        preferred_rank: usize,
        identifier_rank: usize,
        score: i64,
    }

    let mut candidates: Vec<TargetCandidate> = Vec::new();
    for sym in &symbols {
        if sym.name.is_empty() || sym.name == "<module>" || sym.name.starts_with("__module__") {
            continue;
        }
        let kind = sym.kind.to_lowercase();
        if matches!(
            kind.as_str(),
            "class"
                | "interface"
                | "trait"
                | "enum"
                | "file"
                | "module"
                | "import"
                | "parameter"
                | "local"
        ) {
            continue;
        }
        let (Some(start_line), Some(end_line)) = (sym.line_start, sym.line_end) else {
            continue;
        };
        if start_line <= 0 || end_line < start_line {
            continue;
        }
        let start_line = start_line as usize;
        let end_line = end_line as usize;
        let lower_name = sym.name.to_lowercase();
        let pref = preferred_index.get(&lower_name).copied();
        let mut identifier_rank = usize::MAX;
        for (i, hint) in identifier_hints_lower.iter().enumerate() {
            let hint_flat: String = hint
                .chars()
                .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            let name_flat: String = lower_name.chars().filter(|c| *c != '_').collect();
            if *hint == lower_name || hint_flat == name_flat {
                identifier_rank = i;
                break;
            }
        }
        let start = summary_symbol_start_line(&lines, start_line, end_line);
        let slice = join_source_lines(&lines, start, end_line);
        let mut term_prefixes: HashSet<String> = HashSet::new();
        for term in lexical_terms(&slice) {
            term_prefixes.insert(lexical_prefix(&term));
        }
        let sig_text = format!("{} {}", sym.name, sym.signature.clone().unwrap_or_default());
        for term in structured_tokens(&sig_text) {
            term_prefixes.insert(lexical_prefix(&term));
        }
        let mut score = 0i64;
        for q in &target_ctx.query_prefixes {
            if term_prefixes.contains(q) {
                score += 1;
            }
        }
        if pref.is_some() {
            score += 50;
        }
        if identifier_rank != usize::MAX {
            score += 40;
        }
        candidates.push(TargetCandidate {
            symbol_id: sym.symbol_id.clone(),
            name: sym.name.clone(),
            start_line,
            end_line,
            preferred_rank: pref.unwrap_or(usize::MAX),
            identifier_rank,
            score,
        });
    }
    if candidates.is_empty() {
        return if full_eligible {
            target_fallback_body(full_content, language)
        } else {
            String::new()
        };
    }
    let has_task_match = candidates
        .iter()
        .any(|c| c.preferred_rank != usize::MAX || c.identifier_rank != usize::MAX || c.score > 0);
    if !has_task_match && !full_eligible {
        return String::new();
    }
    let sort_candidates = |list: &mut Vec<TargetCandidate>| {
        list.sort_by(|a, b| {
            a.preferred_rank
                .cmp(&b.preferred_rank)
                .then_with(|| a.identifier_rank.cmp(&b.identifier_rank))
                .then_with(|| b.score.cmp(&a.score))
                .then_with(|| a.start_line.cmp(&b.start_line))
                .then_with(|| a.symbol_id.cmp(&b.symbol_id))
        });
    };
    sort_candidates(&mut candidates);
    if !candidates.is_empty() {
        let primary_slice =
            join_source_lines(&lines, candidates[0].start_line, candidates[0].end_line);
        for candidate in candidates.iter_mut().skip(1) {
            if utf16_len(&candidate.name) < 5 {
                continue;
            }
            if primary_slice.contains(&candidate.name) {
                candidate.score += 30;
            }
        }
        sort_candidates(&mut candidates);
    }
    let mut selected: Vec<&TargetCandidate> = Vec::new();
    for candidate in &candidates {
        if candidate.preferred_rank == usize::MAX
            && candidate.identifier_rank == usize::MAX
            && candidate.score == 0
            && !selected.is_empty()
        {
            if selected.len() >= PACK_SUMMARY_MAX_TARGET_SYMBOLS {
                break;
            }
            if !full_eligible {
                continue;
            }
        }
        selected.push(candidate);
        if selected.len() >= PACK_SUMMARY_MAX_TARGET_SYMBOLS {
            break;
        }
    }
    let body_of = |candidate: &TargetCandidate| {
        let raw = join_source_lines(&lines, candidate.start_line, candidate.end_line);
        compact_code_lines(&raw, language).trim().to_string()
    };
    let mut emitted: HashSet<&str> = HashSet::new();
    let mut bodies: Vec<String> = Vec::new();
    for candidate in selected {
        let body = body_of(candidate);
        if body.is_empty() {
            continue;
        }
        if emitted.insert(&candidate.symbol_id) {
            bodies.push(head_tail_body_snippet(
                &body,
                PACK_TARGET_SYMBOL_MAX_CHARS,
                PACK_TARGET_SYMBOL_HEAD_CHARS,
                PACK_TARGET_SYMBOL_TAIL_CHARS,
            ));
        }
        if !target_ctx.edit_mode {
            continue;
        }
        // Small same-file helpers go right after their caller, so the summary cut
        // does not drop them. shortcut: textual `name(` match, one level; use call
        // edges if namesakes on other objects start to matter.
        for callee in &candidates {
            if emitted.contains(callee.symbol_id.as_str()) || !calls_name(&body, &callee.name) {
                continue;
            }
            let callee_body = body_of(callee);
            if !callee_body.is_empty() && utf16_len(&callee_body) <= PACK_TARGET_SYMBOL_HEAD_CHARS {
                emitted.insert(&callee.symbol_id);
                bodies.push(callee_body);
            }
        }
    }
    bodies.join("\n")
}

fn calls_name(body: &str, name: &str) -> bool {
    body.match_indices(name).any(|(at, _)| {
        body[at + name.len()..].starts_with('(')
            && !body[..at]
                .chars()
                .next_back()
                .is_some_and(is_source_ident_char)
    })
}

/// Alternative representation for a non-full pack file: structural outline +
/// prioritized verbatim task-matched method bodies + optional task-context
/// snippet + comment-stripped code.
fn build_structural_summary(
    state: &PackFileState,
    store: &Store,
    row: Option<&FileRow>,
    include_context_snippet: bool,
    max_chars: usize,
    all_routes: &[RouteRow],
    target_ctx: &SummaryTargetContext,
) -> (String, String) {
    let full = &state.full_content;
    if full.is_empty() {
        return (String::new(), String::new());
    }
    let StructuralOutlineParts {
        outline,
        header,
        rest,
    } = build_structural_outline_parts(
        store,
        row,
        full,
        all_routes,
        Some(&target_ctx.preferred_route_lines),
    );
    let language = row.and_then(|r| r.language.as_deref());
    let compacted = compact_code_lines(full, language);
    let raw_snippet = if include_context_snippet {
        state.snippet_base.trim()
    } else {
        ""
    };
    let snippet = if !raw_snippet.is_empty() {
        compact_code_lines(raw_snippet, language).trim().to_string()
    } else {
        String::new()
    };
    let route_outline = !target_ctx.preferred_route_lines.is_empty()
        && row.is_some_and(|r| is_route_definition_path(&r.path));
    if compacted == *full && snippet.is_empty() && utf16_len(full) <= max_chars && !route_outline {
        return (outline, full.clone());
    }
    let target_bodies =
        build_target_symbol_snippets(store, row, full, target_ctx, state.full_eligible);
    let mut pieces: Vec<&str> = Vec::new();
    if !header.is_empty() {
        pieces.push(&header);
    }
    if !target_bodies.is_empty() {
        pieces.push(&target_bodies);
    }
    if !rest.is_empty() {
        pieces.push(&rest);
    }
    if !snippet.is_empty() && target_bodies.is_empty() {
        pieces.push(&snippet);
    }
    if !compacted.is_empty() {
        pieces.push(&compacted);
    }
    let mut summary = pieces.join("\n");
    if utf16_len(&summary) > max_chars {
        summary = snippet_prefix(&summary, max_chars);
    }
    (outline, summary)
}

// ── Lexical + structured ranking ───────────────────────────────────────────

fn pack_add_score(scores: &mut HashMap<String, i64>, path: &str, delta: i64) {
    *scores.entry(path.to_string()).or_insert(0) += delta;
}

fn structured_add_field(
    out: &mut HashMap<String, HashMap<String, i64>>,
    file_path: &str,
    text: Option<&str>,
    weight: i64,
) {
    let Some(text) = text else { return };
    if text.is_empty() {
        return;
    }
    let field = out.entry(file_path.to_string()).or_default();
    for token in structured_tokens(text) {
        for prefix in lexical_prefix_variants(&token) {
            *field.entry(prefix).or_insert(0) += weight;
        }
    }
}

/// Weighted structured terms per file from indexed symbols, routes and path
/// segments — no disk reads.
fn build_structured_field_map(
    rows: &[&FileRow],
    store: &Store,
) -> HashMap<String, HashMap<String, i64>> {
    let mut out: HashMap<String, HashMap<String, i64>> = HashMap::new();
    let file_ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let mut symbols_by_file: HashMap<i64, Vec<SymbolRow>> = HashMap::new();
    for symbol in store.get_symbols_by_file_ids(&file_ids).unwrap_or_default() {
        symbols_by_file
            .entry(symbol.file_id)
            .or_default()
            .push(symbol);
    }
    let mut routes_by_file: HashMap<i64, Vec<RouteRow>> = HashMap::new();
    for route in store.get_all_routes().unwrap_or_default() {
        if let Some(file_id) = route.file_id {
            routes_by_file.entry(file_id).or_default().push(route);
        }
    }
    for row in rows {
        let segments: Vec<&str> = row.path.split('/').collect();
        let joined = segments.join(" ");
        structured_add_field(&mut out, &row.path, Some(&joined), 1);
        structured_add_field(&mut out, &row.path, segments.last().copied(), 1);
        if let Some(symbols) = symbols_by_file.get(&row.id) {
            for symbol in symbols {
                structured_add_field(&mut out, &row.path, Some(&symbol.name), 3);
                structured_add_field(&mut out, &row.path, symbol.signature.as_deref(), 2);
                structured_add_field(&mut out, &row.path, symbol.summary.as_deref(), 1);
                structured_add_field(&mut out, &row.path, Some(&symbol.kind), 1);
            }
        }
        if let Some(routes) = routes_by_file.get(&row.id) {
            for route in routes {
                structured_add_field(&mut out, &row.path, Some(&route.uri), 2);
                structured_add_field(&mut out, &row.path, Some(&route.method), 1);
                let reference = route_ref(route);
                structured_add_field(&mut out, &row.path, Some(&reference), 2);
            }
        }
    }
    out
}

/// Add BM25 lexical scores from task terms over eligible file contents plus a
/// bounded structured-signal boost. Mirrors TS `addLexicalRanking`.
fn add_lexical_ranking(
    root: &Path,
    store: &Store,
    rows: &[&FileRow],
    task: &str,
    scores: &mut HashMap<String, i64>,
) {
    let mut query: Vec<String> = Vec::new();
    let mut query_seen: HashSet<String> = HashSet::new();
    for term in lexical_terms(task) {
        for prefix in lexical_prefix_variants(&term) {
            if query_seen.insert(prefix.clone()) {
                query.push(prefix);
            }
        }
    }
    if query.is_empty() {
        return;
    }

    struct LexicalDoc {
        tf: HashMap<String, i64>,
        len: i64,
    }
    let mut docs: HashMap<String, LexicalDoc> = HashMap::new();
    for row in rows {
        let Some(abs) = pack_readable_existing_abs(root, &row.path, Some(row)) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&abs) else {
            continue;
        };
        if meta.len() > PACK_MAX_RANK_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&abs) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let terms = lexical_terms(&text);
        if terms.is_empty() {
            continue;
        }
        let mut tf: HashMap<String, i64> = HashMap::new();
        for term in &terms {
            for prefix in lexical_prefix_variants(term) {
                *tf.entry(prefix).or_insert(0) += 1;
            }
        }
        docs.insert(
            row.path.clone(),
            LexicalDoc {
                tf,
                len: terms.len() as i64,
            },
        );
    }

    let mut content_normalized: HashMap<String, f64> = HashMap::new();
    if !docs.is_empty() {
        let n = docs.len() as f64;
        let total_len: i64 = docs.values().map(|doc| doc.len).sum();
        let avgdl = total_len as f64 / n;
        let mut df: HashMap<&str, i64> = HashMap::new();
        for q in &query {
            let count = docs.values().filter(|doc| doc.tf.contains_key(q)).count() as i64;
            df.insert(q.as_str(), count);
        }
        static STEM_SEP_RE: OnceLock<Regex> = OnceLock::new();
        let stem_sep = STEM_SEP_RE.get_or_init(|| Regex::new(r"[_.-]+").expect("stem sep regex"));
        let mut max_raw = 0.0_f64;
        for (file_path, doc) in &docs {
            let mut score = 0.0_f64;
            for q in &query {
                let dfq = df.get(q.as_str()).copied().unwrap_or(0) as f64;
                if dfq == 0.0 {
                    continue;
                }
                let tf = doc.tf.get(q).copied().unwrap_or(0) as f64;
                if tf == 0.0 {
                    continue;
                }
                let idf = (1.0 + (n - dfq + 0.5) / (dfq + 0.5)).ln();
                let denom = tf
                    + LEXICAL_BM25_K1
                        * (1.0 - LEXICAL_BM25_B + LEXICAL_BM25_B * doc.len as f64 / avgdl);
                score += idf * (tf * (LEXICAL_BM25_K1 + 1.0)) / denom;
            }
            if score <= 0.0 {
                continue;
            }
            let base = pack_basename_lower(file_path);
            let stem = match base.rfind('.') {
                Some(i) => &base[..i],
                None => base.as_str(),
            };
            let stem_spaced = stem_sep.replace_all(stem, " ");
            for stem_term in lexical_terms(&stem_spaced) {
                if lexical_prefix_variants(&stem_term)
                    .iter()
                    .any(|prefix| query.contains(prefix))
                {
                    score += LEXICAL_STEM_BONUS;
                }
            }
            if score <= 0.0 {
                continue;
            }
            content_normalized.insert(file_path.clone(), score);
            if score > max_raw {
                max_raw = score;
            }
        }
        if max_raw > 0.0 {
            for value in content_normalized.values_mut() {
                *value /= max_raw;
            }
        } else {
            content_normalized.clear();
        }
    }

    let structured = build_structured_field_map(rows, store);
    let mut structured_normalized: HashMap<String, f64> = HashMap::new();
    let mut max_structured = 0.0_f64;
    for (file_path, field) in &structured {
        let mut score = 0.0_f64;
        for q in &query {
            if let Some(hit) = field.get(q) {
                score += *hit as f64;
            }
        }
        if score <= 0.0 {
            continue;
        }
        structured_normalized.insert(file_path.clone(), score);
        if score > max_structured {
            max_structured = score;
        }
    }

    let mut matched_paths: Vec<String> = Vec::new();
    let mut matched_seen: HashSet<String> = HashSet::new();
    for file_path in content_normalized
        .keys()
        .chain(structured_normalized.keys())
    {
        if matched_seen.insert(file_path.clone()) {
            matched_paths.push(file_path.clone());
        }
    }
    for file_path in matched_paths {
        let content_part =
            content_normalized.get(&file_path).copied().unwrap_or(0.0) * LEXICAL_MAX_WEIGHT;
        let structured_ratio = if max_structured > 0.0 {
            structured_normalized
                .get(&file_path)
                .copied()
                .unwrap_or(0.0)
                / max_structured
        } else {
            0.0
        };
        let scaled =
            (content_part + structured_ratio * LEXICAL_STRUCTURED_MAX_WEIGHT).round() as i64;
        if scaled > 0 {
            pack_add_score(scores, &file_path, scaled.max(1));
        }
    }
}

/// Normalize a route hint or indexed URI: trim, strip sentence punctuation
/// captured from prose (`GET /api/my/tickets.`), collapse trailing slash and
/// lowercase. Mirrors TS `normalizeRouteHintPath`.
fn normalize_route_hint_path(value: &str) -> String {
    let trimmed = value
        .trim()
        .trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let mut out = trimmed.to_string();
    while utf16_len(&out) > 1 && out.ends_with('/') {
        out.pop();
    }
    out.to_lowercase()
}

fn route_hint_matches_uri(hint_path: &str, uri: &str) -> bool {
    let h = normalize_route_hint_path(hint_path);
    let u = normalize_route_hint_path(uri);
    if h.is_empty() || u.is_empty() {
        return false;
    }
    if h == u {
        return true;
    }
    if u.starts_with('/') && u.len() > 1 && h.ends_with(&u) {
        return true;
    }
    h.starts_with('/') && h.len() > 1 && u.ends_with(&h)
}

/// Routes matched by task route hints: URI match, narrowed to the named HTTP
/// method (or `ANY`) when the task names one, falling back to all URI matches
/// if no route uses that method. Mirrors task-context's resolveTaskHints.
fn route_ids_matching_route_hints(
    all_routes: &[RouteRow],
    route_hints: &[RouteHint],
) -> HashSet<i64> {
    let mut selected: HashSet<i64> = HashSet::new();
    for hint in route_hints {
        let by_uri: Vec<&RouteRow> = all_routes
            .iter()
            .filter(|route| route_hint_matches_uri(&hint.path, &route.uri))
            .collect();
        if by_uri.is_empty() {
            continue;
        }
        let wanted = hint
            .method
            .as_deref()
            .map(str::trim)
            .filter(|method| !method.is_empty())
            .map(str::to_uppercase);
        if let Some(wanted) = wanted {
            let by_method: Vec<&RouteRow> = by_uri
                .iter()
                .copied()
                .filter(|route| {
                    let actual = route.method.trim().to_uppercase();
                    actual == wanted || actual == "ANY"
                })
                .collect();
            if !by_method.is_empty() {
                for route in by_method {
                    selected.insert(route.id);
                }
                continue;
            }
        }
        for route in by_uri {
            selected.insert(route.id);
        }
    }
    selected
}

/// True when `content` references the type `name` in code (not a comment).
fn is_source_ident_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'
}

fn source_references_type(content: &str, name: &str) -> bool {
    let find_with_boundary = |needle: &str, check_after: bool| -> bool {
        let mut from = 0usize;
        while from + needle.len() <= content.len() {
            let Some(offset) = content[from..].find(needle) else {
                return false;
            };
            let pos = from + offset;
            let before_ok = content[..pos]
                .chars()
                .next_back()
                .is_none_or(|ch| !is_source_ident_char(ch));
            let end = pos + needle.len();
            let after_ok = !check_after
                || content[end..]
                    .chars()
                    .next()
                    .is_none_or(|ch| !is_source_ident_char(ch));
            if before_ok && after_ok {
                return true;
            }
            from = pos + 1;
        }
        false
    };
    let attached = format!("{name}::");
    if find_with_boundary(&attached, false) {
        return true;
    }
    for keyword in ["new", "extends", "implements"] {
        let needle = format!("{keyword} {name}");
        if find_with_boundary(&needle, true) {
            return true;
        }
    }
    let import_needle = format!("\\{name};");
    match content.find(&import_needle) {
        Some(pos) => content[..pos]
            .chars()
            .next_back()
            .is_none_or(|ch| ch != '\\' && ch != '$'),
        None => false,
    }
}

/// In an understand/behavior question, tests that exercise task-relevant code
/// (graph calls/references into files matched by hints/context/lexical ranking,
/// or source references to their top-level types when the graph has no
/// cross-file edges from tests) are behavior-defining evidence. Mirrors the
/// TS helper.
fn behavior_linked_test_paths(
    root: &Path,
    store: &Store,
    pool: &[&FileRow],
    relevant_paths: &HashSet<String>,
) -> Vec<String> {
    let test_rows: Vec<&FileRow> = pool
        .iter()
        .copied()
        .filter(|row| is_test_file_path(&row.path))
        .collect();
    if test_rows.is_empty() {
        return Vec::new();
    }
    let mut linked: HashSet<String> = HashSet::new();
    let test_path_by_file_id: HashMap<i64, String> = test_rows
        .iter()
        .map(|row| (row.id, row.path.clone()))
        .collect();
    let test_file_ids: Vec<i64> = test_rows.iter().map(|row| row.id).collect();
    let symbols = store
        .get_symbols_by_file_ids(&test_file_ids)
        .unwrap_or_default();
    let conn = store.connection();
    if !symbols.is_empty() {
        let symbol_ids: Vec<i64> = symbols.iter().map(|sym| sym.id).collect();
        let node_map = trace_store::search::get_node_ids_batch(conn, "symbol", &symbol_ids)
            .unwrap_or_default();
        let mut node_to_test_path: HashMap<i64, String> = HashMap::new();
        for sym in &symbols {
            let Some(node_id) = node_map.get(&sym.id).copied() else {
                continue;
            };
            let Some(path) = test_path_by_file_id.get(&sym.file_id) else {
                continue;
            };
            node_to_test_path.insert(node_id, path.clone());
        }
        if !node_to_test_path.is_empty() {
            let test_node_ids: HashSet<i64> = node_to_test_path.keys().copied().collect();
            let test_node_list: Vec<i64> = test_node_ids.iter().copied().collect();
            let edges =
                super::store::get_edges_for_nodes_batch(conn, &test_node_list).unwrap_or_default();
            let mut other_node_ids: HashSet<i64> = HashSet::new();
            for edge in &edges {
                let source_is_test = test_node_ids.contains(&edge.edge.source_node_id);
                let target_is_test = test_node_ids.contains(&edge.edge.target_node_id);
                if source_is_test && !target_is_test {
                    other_node_ids.insert(edge.edge.target_node_id);
                } else if target_is_test && !source_is_test {
                    other_node_ids.insert(edge.edge.source_node_id);
                }
            }
            if !other_node_ids.is_empty() {
                let other_list: Vec<i64> = other_node_ids.into_iter().collect();
                let refs = super::store::get_node_refs_rows(conn, &other_list).unwrap_or_default();
                let mut node_to_symbol_id: HashMap<i64, i64> = HashMap::new();
                let mut other_symbol_ids: Vec<i64> = Vec::new();
                for row in &refs {
                    if row.node_type != "symbol" {
                        continue;
                    }
                    node_to_symbol_id.insert(row.id, row.ref_id);
                    other_symbol_ids.push(row.ref_id);
                }
                if !other_symbol_ids.is_empty() {
                    let other_symbols: HashMap<i64, SymbolRow> =
                        super::store::get_symbols_by_ids(conn, &other_symbol_ids)
                            .unwrap_or_default()
                            .into_iter()
                            .map(|sym| (sym.id, sym))
                            .collect();
                    let mut other_file_ids: Vec<i64> =
                        other_symbols.values().map(|sym| sym.file_id).collect();
                    other_file_ids.sort_unstable();
                    other_file_ids.dedup();
                    let other_files: HashMap<i64, FileRow> =
                        super::store::get_files_by_ids(conn, &other_file_ids)
                            .unwrap_or_default()
                            .into_iter()
                            .map(|file| (file.id, file))
                            .collect();
                    let mut node_to_file_path: HashMap<i64, String> = HashMap::new();
                    for (node_id, symbol_id) in &node_to_symbol_id {
                        let Some(sym) = other_symbols.get(symbol_id) else {
                            continue;
                        };
                        let Some(file) = other_files.get(&sym.file_id) else {
                            continue;
                        };
                        node_to_file_path.insert(*node_id, file.path.clone());
                    }
                    for edge in &edges {
                        let source_is_test = test_node_ids.contains(&edge.edge.source_node_id);
                        let target_is_test = test_node_ids.contains(&edge.edge.target_node_id);
                        if source_is_test == target_is_test {
                            continue;
                        }
                        let test_node = if source_is_test {
                            edge.edge.source_node_id
                        } else {
                            edge.edge.target_node_id
                        };
                        let other_node = if source_is_test {
                            edge.edge.target_node_id
                        } else {
                            edge.edge.source_node_id
                        };
                        let Some(test_path) = node_to_test_path.get(&test_node) else {
                            continue;
                        };
                        let Some(other_path) = node_to_file_path.get(&other_node) else {
                            continue;
                        };
                        if other_path != test_path && relevant_paths.contains(other_path) {
                            linked.insert(test_path.clone());
                        }
                    }
                }
            }
        }
    }

    // Graph fallback: languages whose call graph has no cross-file edges from
    // test symbols still reference the relevant class by name in source.
    let mut type_names: Vec<String> = Vec::new();
    let mut relevant_sorted: Vec<&String> = relevant_paths.iter().collect();
    relevant_sorted.sort();
    for rel_path in relevant_sorted {
        if is_test_file_path(rel_path) {
            continue;
        }
        let Ok(Some(row)) = store.get_file(rel_path) else {
            continue;
        };
        for sym in store.get_symbols_by_file(row.id).unwrap_or_default() {
            if sym.parent_id.is_some() || utf16_len(&sym.name) < 4 {
                continue;
            }
            if !matches!(
                sym.kind.to_lowercase().as_str(),
                "class" | "interface" | "trait" | "enum"
            ) {
                continue;
            }
            if !type_names.contains(&sym.name) {
                type_names.push(sym.name);
            }
        }
    }
    if !type_names.is_empty() {
        for test_row in &test_rows {
            if linked.contains(&test_row.path) {
                continue;
            }
            let Some(abs) = pack_readable_existing_abs(root, &test_row.path, Some(test_row)) else {
                continue;
            };
            let Ok(bytes) = fs::read(&abs) else {
                continue;
            };
            let content = String::from_utf8_lossy(&bytes);
            for name in &type_names {
                if source_references_type(&content, name) {
                    linked.insert(test_row.path.clone());
                    break;
                }
            }
        }
    }

    let mut out: Vec<String> = linked.into_iter().collect();
    out.sort();
    out
}

#[derive(Debug, Clone)]
struct RankedCandidate {
    path: String,
    full_eligible: bool,
    priority: bool,
}

struct ScoredCandidate {
    path: String,
    score: i64,
    hinted: bool,
    priority: bool,
    context_score: f64,
    full_eligible: bool,
}

fn is_gate_policy_middleware_path(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    if lower.split('/').any(|seg| {
        matches!(
            seg,
            "policies" | "policy" | "middleware" | "guards" | "gates"
        )
    }) {
        return true;
    }
    static GATE_BASE_RE: OnceLock<Regex> = OnceLock::new();
    let base = pack_path_base_lower(rel_path);
    GATE_BASE_RE
        .get_or_init(|| {
            Regex::new(r"gate|guard|policy|policies|middleware|permission|authoriz")
                .expect("gate base regex")
        })
        .is_match(&base)
}

fn path_mention_tokens(rel_path: &str) -> Vec<String> {
    let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let stem = match base.rfind('.') {
        Some(dot) => &base[..dot],
        None => base,
    };
    static CAMEL: OnceLock<Regex> = OnceLock::new();
    let camel = CAMEL.get_or_init(|| Regex::new(r"([a-z0-9])([A-Z])").expect("camel regex"));
    let spaced = camel.replace_all(stem, "$1 $2");
    lexical_tokenize(&spaced)
        .into_iter()
        .filter(|token| utf16_len(token) >= LEXICAL_MIN_TOKEN_LEN)
        .collect()
}

fn path_task_match_count(rel_path: &str, task_terms: &HashSet<String>) -> usize {
    let mut matched: HashSet<String> = HashSet::new();
    for token in path_mention_tokens(rel_path) {
        for variant in lexical_token_variants(&token) {
            if task_terms.contains(&variant) {
                matched.insert(variant);
            }
        }
    }
    matched.len()
}

#[allow(clippy::too_many_arguments)]
fn pack_rank_candidates(
    root: &Path,
    store: &Store,
    task: &str,
    hints: &[String],
    indexed: &[FileRow],
    context_result: Option<&Value>,
    route_hints: &[RouteHint],
    mode: &str,
) -> Vec<RankedCandidate> {
    let eligible: Vec<&FileRow> = indexed
        .iter()
        .filter(|f| !pack_is_rejected_path(&f.path, Some(f)))
        .collect();
    let task_lower = task.to_lowercase();
    let task_tokens: HashSet<&str> = task_lower
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
        .filter(|s| !s.is_empty())
        .collect();
    let flags = task_mention_flags(task);
    let mut task_mention_terms: HashSet<String> = HashSet::new();
    for term in lexical_terms(task) {
        for variant in lexical_token_variants(&term) {
            task_mention_terms.insert(variant);
        }
    }
    let behavior_question = mode == "understand" && flags.behavior;
    let edit_mode = mode == "edit";

    let mut context_relevant: HashSet<String> = HashSet::new();
    let mut context_stems: HashSet<String> = HashSet::new();
    if let Some(result) = context_result {
        for key in ["primary", "dependencies", "callers", "tests", "types"] {
            let Some(items) = result
                .get("sections")
                .and_then(|s| s.get(key))
                .and_then(Value::as_array)
            else {
                continue;
            };
            for item in items {
                let Some(file) = item.get("filePath").and_then(Value::as_str) else {
                    continue;
                };
                if file.is_empty() {
                    continue;
                }
                context_relevant.insert(file.to_string());
                context_stems.insert(file_stem_lower(file));
            }
        }
    }

    let mut pool: Vec<&FileRow> = eligible
        .iter()
        .copied()
        .filter(|row| {
            let mentioned = task_explicitly_named_file(&row.path, &task_lower, hints);
            !should_drop_low_value_path(
                &row.path,
                flags,
                mentioned,
                context_relevant.contains(&row.path),
                &context_stems,
                behavior_question,
            )
        })
        .collect();
    if pool.is_empty() {
        pool = eligible.clone();
    }
    let pool_paths: Vec<&str> = pool.iter().map(|f| f.path.as_str()).collect();
    let pool_set: HashSet<&str> = pool_paths.iter().copied().collect();
    let mut scores: HashMap<String, i64> = HashMap::new();
    let mut max_context_score: HashMap<String, f64> = HashMap::new();

    // Explicit file mentions in the task.
    for hint in hints {
        let hint_row = store.get_file(hint).ok().flatten();
        if pack_is_rejected_path(hint, hint_row.as_ref()) {
            continue;
        }
        if pool_set.contains(hint.as_str()) {
            pack_add_score(&mut scores, hint, 1000);
            continue;
        }
        let suffix = format!("/{hint}");
        let suffix_matches: Vec<&str> = pool_paths
            .iter()
            .copied()
            .filter(|p| p.ends_with(&suffix))
            .collect();
        if suffix_matches.len() == 1 {
            pack_add_score(&mut scores, suffix_matches[0], 1000);
            continue;
        }
        if suffix_matches.len() > 1 {
            for matched in suffix_matches {
                pack_add_score(&mut scores, matched, 900);
            }
            continue;
        }
        let exists = pack_readable_existing_abs(root, hint, hint_row.as_ref()).is_some();
        pack_add_score(&mut scores, hint, if exists { 1000 } else { 800 });
    }

    // Route hints resolve to the handler/controller (full-content priority),
    // not to the route-definition file. The route file only stays visible as a
    // lower-ranked summary candidate; if the handler cannot be resolved (e.g.
    // framework-inferred refs or a pure route question), fall back to boosting
    // the route-definition file itself.
    let mut route_hinted_paths: HashSet<String> = HashSet::new();
    let mut route_handler_hinted_paths: HashSet<String> = HashSet::new();
    let mut route_handler_paths_for_context: HashSet<String> = HashSet::new();
    let mut route_hinted_files_seen: HashSet<String> = HashSet::new();
    if !route_hints.is_empty() {
        let all_routes = store.get_all_routes().unwrap_or_default();
        let matching_route_ids = route_ids_matching_route_hints(&all_routes, route_hints);
        for route in all_routes {
            if !matching_route_ids.contains(&route.id) {
                continue;
            }
            let handler_targets = route_handler_targets(store, &route);
            let resolved_handlers: Vec<&RouteHandlerTarget> = handler_targets
                .iter()
                .filter(|target| pool_set.contains(target.file_path.as_str()))
                .collect();
            let route_path: Option<String> = route
                .file_id
                .and_then(|id| store.get_file_by_id(id).ok().flatten())
                .filter(|file| pool_set.contains(file.path.as_str()))
                .map(|file| file.path);
            if !resolved_handlers.is_empty() {
                for handler in resolved_handlers {
                    route_handler_paths_for_context.insert(handler.file_path.clone());
                    if route_handler_hinted_paths.insert(handler.file_path.clone()) {
                        pack_add_score(&mut scores, &handler.file_path, PACK_ROUTE_HANDLER_SCORE);
                    }
                }
                if let Some(route_path) = route_path {
                    if route_hinted_files_seen.insert(route_path.clone()) {
                        pack_add_score(&mut scores, &route_path, PACK_ROUTE_DEFINITION_SCORE);
                    }
                }
            } else if let Some(route_path) = route_path {
                if route_hinted_paths.insert(route_path.clone()) {
                    pack_add_score(&mut scores, &route_path, 400);
                }
            }
        }
    }

    static CONTROLLER_PATH_RE: OnceLock<Regex> = OnceLock::new();
    static SERVICE_PATH_RE: OnceLock<Regex> = OnceLock::new();
    static ROUTE_PATH_RE: OnceLock<Regex> = OnceLock::new();
    let mut gate_policy_matches: HashMap<String, usize> = HashMap::new();
    for entry in &pool {
        let base = pack_basename_lower(&entry.path);
        let stem = match base.rfind('.') {
            Some(i) => &base[..i],
            None => base.as_str(),
        };
        if !base.is_empty() && task_lower.contains(&base) {
            pack_add_score(&mut scores, &entry.path, 500);
        } else if utf16_len(stem) >= 4 && task_tokens.contains(stem) {
            pack_add_score(&mut scores, &entry.path, PACK_STEM_MENTION_SCORE);
        }
        if PACK_ENTRY_BASENAMES.contains(&base.as_str()) {
            pack_add_score(&mut scores, &entry.path, 20);
        }
        if flags.controller
            && CONTROLLER_PATH_RE
                .get_or_init(|| Regex::new(r"(?i)(?:^|/)controllers?/").expect("controller path"))
                .is_match(&entry.path)
        {
            pack_add_score(&mut scores, &entry.path, 20);
        }
        if flags.service
            && SERVICE_PATH_RE
                .get_or_init(|| Regex::new(r"(?i)(?:^|/)services?/").expect("service path"))
                .is_match(&entry.path)
        {
            pack_add_score(&mut scores, &entry.path, 15);
        }
        if edit_mode
            && flags.route
            && ROUTE_PATH_RE
                .get_or_init(|| Regex::new(r"(?i)(?:^|/)routes?/").expect("route path"))
                .is_match(&entry.path)
        {
            pack_add_score(&mut scores, &entry.path, 25);
        }
        if edit_mode && flags.gate && is_gate_policy_middleware_path(&entry.path) {
            pack_add_score(&mut scores, &entry.path, 40);
            let matches = path_task_match_count(&entry.path, &task_mention_terms);
            if matches > 0 {
                gate_policy_matches.insert(entry.path.clone(), matches);
                pack_add_score(&mut scores, &entry.path, 80 + 30 * (matches.min(3) as i64));
            }
        }
    }
    let mut gate_policy_hinted_paths: HashSet<String> = HashSet::new();
    let mut gate_ranked: Vec<(String, usize)> = gate_policy_matches.into_iter().collect();
    gate_ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (path, _) in gate_ranked.into_iter().take(3) {
        gate_policy_hinted_paths.insert(path);
    }

    let mut explicit_priority_paths: HashSet<String> = HashSet::new();
    for hint in hints {
        if pool_set.contains(hint.as_str()) {
            explicit_priority_paths.insert(hint.clone());
        }
        let suffix = format!("/{hint}");
        for candidate in &pool_paths {
            if candidate.ends_with(&suffix) {
                explicit_priority_paths.insert((*candidate).to_string());
            }
        }
    }
    for path in &route_hinted_paths {
        explicit_priority_paths.insert(path.clone());
    }
    for path in &route_handler_hinted_paths {
        explicit_priority_paths.insert(path.clone());
    }
    for path in &route_hinted_files_seen {
        explicit_priority_paths.insert(path.clone());
    }
    for path in &gate_policy_hinted_paths {
        explicit_priority_paths.insert(path.clone());
    }

    add_lexical_ranking(root, store, &pool, task, &mut scores);

    let mut behavior_priority_paths: HashSet<String> = HashSet::new();
    if behavior_question {
        // Only link tests to behaviour-defining source files that actually
        // carry strong task signal (hints/route handlers or top
        // lexical/structured matches); overview-fallback centrality alone is
        // not a task match.
        let context_is_overview = match context_result {
            Some(result) => {
                let section_empty = |key: &str| {
                    result
                        .get("sections")
                        .and_then(|s| s.get(key))
                        .and_then(Value::as_array)
                        .map(|items| items.is_empty())
                        .unwrap_or(true)
                };
                let explored = result
                    .get("graphNodesExplored")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let seeds = result.get("seedCount").and_then(Value::as_i64).unwrap_or(0);
                explored <= seeds
                    && section_empty("dependencies")
                    && section_empty("callers")
                    && section_empty("tests")
                    && section_empty("types")
            }
            None => false,
        };
        let mut max_source_score = 0i64;
        for (file_path, score) in &scores {
            if is_test_file_path(file_path) {
                continue;
            }
            if *score > max_source_score {
                max_source_score = *score;
            }
        }
        let min_linked_score = 20i64.max((max_source_score + 1) / 2);
        let mut strong_source_paths: HashSet<String> = HashSet::new();
        if !context_is_overview {
            strong_source_paths.extend(context_relevant.iter().cloned());
        }
        strong_source_paths.extend(route_handler_paths_for_context.iter().cloned());
        for (file_path, score) in &scores {
            if !is_test_file_path(file_path) && *score >= min_linked_score {
                strong_source_paths.insert(file_path.clone());
            }
        }
        let linked_tests = behavior_linked_test_paths(root, store, &pool, &strong_source_paths);
        for test_path in linked_tests {
            if !pool_set.contains(test_path.as_str()) {
                continue;
            }
            behavior_priority_paths.insert(test_path.clone());
            pack_add_score(&mut scores, &test_path, PACK_BEHAVIOR_TEST_SCORE);
        }
    }

    let mut overview_context = false;
    let mut context_min_score = PACK_FULL_CONTEXT_MIN_SCORE;
    if let Some(result) = context_result {
        let sections: [(&str, i64); 5] = [
            ("primary", 120),
            ("dependencies", 60),
            ("callers", 50),
            ("tests", 40),
            ("types", 40),
        ];
        let section_items = |key: &str| -> &[Value] {
            result
                .get("sections")
                .and_then(|s| s.get(key))
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        };
        overview_context = result
            .get("graphNodesExplored")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            <= result.get("seedCount").and_then(Value::as_i64).unwrap_or(0)
            && section_items("dependencies").is_empty()
            && section_items("callers").is_empty()
            && section_items("tests").is_empty()
            && section_items("types").is_empty();
        context_min_score = if overview_context {
            PACK_FULL_CONTEXT_MIN_SCORE
        } else {
            PACK_CONTEXT_SUPPORT_MIN_SCORE
        };
        let context_weight_scale = if overview_context {
            PACK_OVERVIEW_CONTEXT_WEIGHT
        } else {
            1.0
        };
        let has_strong_context_item = sections.iter().any(|(key, _)| {
            section_items(key).iter().any(|item| {
                item.get("score")
                    .and_then(Value::as_f64)
                    .is_some_and(|score| score.is_finite() && score >= context_min_score)
            })
        });
        for (key, weight) in sections {
            let mut seen_in_section: HashSet<String> = HashSet::new();
            for item in section_items(key) {
                let Some(file) = item.get("filePath").and_then(Value::as_str) else {
                    continue;
                };
                if file.is_empty() || pack_is_external(file) {
                    continue;
                }
                let row = store.get_file(file).ok().flatten();
                if pack_is_rejected_path(file, row.as_ref()) {
                    continue;
                }
                if !pool_set.contains(file) || seen_in_section.contains(file) {
                    continue;
                }
                let raw_score = match item.get("score") {
                    Some(Value::Number(n)) => n.as_f64().filter(|v| v.is_finite()).unwrap_or(0.2),
                    _ => 0.2,
                };
                if overview_context && has_strong_context_item && raw_score < context_min_score {
                    continue;
                }
                seen_in_section.insert(file.to_string());
                let entry = max_context_score.entry(file.to_string()).or_insert(0.0);
                if raw_score > *entry {
                    *entry = raw_score;
                }
                let factor = 1.0_f64.min(0.2_f64.max(raw_score));
                pack_add_score(
                    &mut scores,
                    file,
                    ((weight as f64 * factor * context_weight_scale).round() as i64).max(1),
                );
            }
        }
    }

    let mut ranked: Vec<ScoredCandidate> = scores
        .into_iter()
        .filter(|(_, score)| *score > 0)
        .map(|(path, score)| {
            let hinted = route_hinted_paths.contains(&path)
                || route_handler_hinted_paths.contains(&path)
                || task_explicitly_named_file(&path, &task_lower, hints);
            let explicitly_named = task_explicitly_named_file(&path, &task_lower, hints);
            let priority = explicit_priority_paths.contains(&path) || explicitly_named;
            let context_score = max_context_score.get(&path).copied().unwrap_or(0.0);
            ScoredCandidate {
                path,
                score,
                hinted,
                priority,
                context_score,
                full_eligible: false,
            }
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| a.path.cmp(&b.path))
    });

    let has_strong_signal = ranked.iter().any(|c| {
        c.hinted
            || c.priority
            || behavior_priority_paths.contains(&c.path)
            || (!overview_context && c.context_score >= context_min_score)
    });
    let mut pool_ranked: Vec<ScoredCandidate> = Vec::new();
    if has_strong_signal {
        let mut lexical_only_kept = 0usize;
        for candidate in ranked {
            if candidate.hinted
                || candidate.priority
                || behavior_priority_paths.contains(&candidate.path)
                || candidate.context_score > 0.0
            {
                pool_ranked.push(candidate);
                continue;
            }
            if lexical_only_kept < PACK_LEXICAL_ONLY_MAX_FILES {
                pool_ranked.push(candidate);
                lexical_only_kept += 1;
            }
        }
    } else {
        pool_ranked = ranked;
    }
    for (i, candidate) in pool_ranked.iter_mut().enumerate() {
        let route_definition = route_hinted_files_seen.contains(&candidate.path)
            && !task_explicitly_named_file(&candidate.path, &task_lower, hints);
        candidate.full_eligible = !route_definition
            && (candidate.hinted
                || behavior_priority_paths.contains(&candidate.path)
                || (!overview_context && candidate.context_score >= context_min_score)
                || ((overview_context || !has_strong_signal) && i < 3));
    }

    let mut selected: Vec<RankedCandidate> = Vec::new();
    let mut seen_hashes: HashSet<String> = HashSet::new();
    // With known targets, every extra file costs them budget in headers and
    // outlines, so only a few unrelated ones ride along.
    let has_targets = pool_ranked.iter().any(|c| c.priority);
    let mut extras = 0usize;
    for candidate in &pool_ranked {
        if selected.len() >= PACK_MAX_FILES {
            break;
        }
        if has_targets && !candidate.priority && !candidate.hinted {
            if extras >= PACK_MAX_EXTRA_FILES {
                continue;
            }
            extras += 1;
        }
        let hash = existing_content_sha(root, store, &candidate.path);
        if let Some(hash) = hash {
            if seen_hashes.contains(&hash) && !candidate.hinted && !candidate.priority {
                continue;
            }
            seen_hashes.insert(hash);
        }
        selected.push(RankedCandidate {
            path: candidate.path.clone(),
            full_eligible: candidate.full_eligible,
            priority: candidate.priority,
        });
    }
    if !selected.is_empty() {
        return selected;
    }

    // No task signal at all: prefer entry points, then path order.
    let fallback_pool: &Vec<&FileRow> = if !pool.is_empty() { &pool } else { &eligible };
    let mut fallback: Vec<String> = fallback_pool.iter().map(|f| f.path.clone()).collect();
    fallback.sort_by(|a, b| {
        let a_base = pack_basename_lower(a);
        let b_base = pack_basename_lower(b);
        let a_entry = if PACK_ENTRY_BASENAMES.contains(&a_base.as_str()) {
            0
        } else {
            1
        };
        let b_entry = if PACK_ENTRY_BASENAMES.contains(&b_base.as_str()) {
            0
        } else {
            1
        };
        a_entry.cmp(&b_entry).then_with(|| a.cmp(b))
    });
    fallback.truncate(3usize.min(PACK_MAX_FILES));
    fallback
        .into_iter()
        .map(|path| RankedCandidate {
            path,
            full_eligible: true,
            priority: false,
        })
        .collect()
}

// ── Envelope assembly & budget fitting ─────────────────────────────────────

fn assemble_pack(ctx: &PackFitContext, states: &[PackFileState], order: &[usize]) -> Value {
    let files: Vec<Value> = order
        .iter()
        .map(|&idx| {
            let state = &states[idx];
            let mut map = Map::new();
            map.insert("path".into(), json!(state.path));
            if state.status == "new" {
                map.insert("status".into(), json!("new"));
                map.insert("content".into(), json!(""));
                if state.optional {
                    map.insert("optional".into(), json!(true));
                }
            } else {
                map.insert("status".into(), json!("existing"));
                let sha = state
                    .sha256
                    .clone()
                    .unwrap_or_else(|| common::sha256_hex(state.full_content.as_bytes()));
                map.insert("sha256".into(), json!(sha));
                map.insert("content".into(), json!(state.content));
                if state.truncated {
                    map.insert("truncated".into(), json!(true));
                }
            }
            Value::Object(map)
        })
        .collect();
    let mut allowed: Vec<String> = order
        .iter()
        .filter_map(|&idx| {
            let path = &states[idx].path;
            if pack_is_automation_path(path)
                || pack_protected_check_kind(path, ctx.protected_paths).is_some()
            {
                None
            } else {
                Some(path.clone())
            }
        })
        .collect();
    if ctx.mode == "create" {
        allowed.insert(0, "*".to_string());
    }
    let mut obj = Map::new();
    obj.insert("packId".into(), json!(ctx.pack_id));
    obj.insert(
        "verificationEnabled".into(),
        json!(ctx.verification_enabled),
    );
    obj.insert("task".into(), json!(ctx.task));
    obj.insert("mode".into(), json!(ctx.mode));
    obj.insert("root".into(), json!(ctx.root));
    obj.insert(
        "base".into(),
        match ctx.base {
            Some(sha) => json!(sha),
            None => Value::Null,
        },
    );
    obj.insert("files".into(), Value::Array(files));
    obj.insert("checks".into(), Value::Array(ctx.checks.to_vec()));
    obj.insert("maxAttempts".into(), json!(PACK_DEFAULT_MAX_ATTEMPTS));
    obj.insert(
        "patchContract".into(),
        json!({
            "files": PACK_PATCH_CONTRACT_FILES,
            "edits": PACK_PATCH_CONTRACT_EDITS,
        }),
    );
    obj.insert("tokenBudget".into(), json!(ctx.token_budget));
    obj.insert("estimatedTokens".into(), json!(0));
    obj.insert("allowedPaths".into(), json!(allowed));
    obj.insert("attempts".into(), json!(0));
    if !ctx.check_sources.is_empty() {
        obj.insert(
            "checkSources".into(),
            Value::Object(ctx.check_sources.clone()),
        );
    }
    Value::Object(obj)
}

fn estimate_pack_tokens(pack: &Value) -> i64 {
    match serde_json::to_string(pack) {
        Ok(text) => estimate_tokens_calibrated_conservative(&text),
        Err(_) => 0,
    }
}

fn finalize_pack_estimated_tokens(pack: &mut Value) {
    if let Some(obj) = pack.as_object_mut() {
        obj.insert("estimatedTokens".into(), json!(0));
    }
    let mut previous: i64 = -1;
    for _ in 0..12 {
        let current = estimate_pack_tokens(pack);
        if current == previous {
            break;
        }
        if let Some(obj) = pack.as_object_mut() {
            obj.insert("estimatedTokens".into(), json!(current));
        }
        previous = current;
    }
}

fn estimate_file_entry_tokens(content: &str, path_name: &str, sha: &str) -> i64 {
    let mut map = Map::new();
    map.insert("path".into(), json!(path_name));
    map.insert("status".into(), json!("existing"));
    map.insert("sha256".into(), json!(sha));
    map.insert("content".into(), json!(content));
    map.insert("truncated".into(), json!(true));
    let text = serde_json::to_string(&Value::Object(map)).unwrap_or_default();
    estimate_tokens_calibrated_conservative(&text) + 1
}

fn minimal_summary_content(state: &PackFileState) -> String {
    let base = if !state.summary_outline.is_empty() {
        state.summary_outline.as_str()
    } else {
        state.summary.as_str()
    };
    take_utf16(base, PACK_SNIPPET_MIN_CHARS)
}

struct PackFitContext<'a> {
    pack_id: &'a str,
    task: &'a str,
    mode: &'a str,
    root: &'a str,
    base: Option<&'a str>,
    checks: &'a [Value],
    protected_paths: &'a BTreeSet<String>,
    check_sources: &'a Map<String, Value>,
    verification_enabled: bool,
    token_budget: i64,
}

fn estimate_with(
    states: &mut [PackFileState],
    order: &[usize],
    ctx: &PackFitContext,
    idx: usize,
    content: &str,
    truncated: bool,
) -> i64 {
    let prev_content = std::mem::replace(&mut states[idx].content, content.to_string());
    let prev_truncated = std::mem::replace(&mut states[idx].truncated, truncated);
    let estimate = estimate_pack_tokens(&assemble_pack(ctx, states, order));
    states[idx].content = prev_content;
    states[idx].truncated = prev_truncated;
    estimate
}

fn estimate_current(states: &[PackFileState], order: &[usize], ctx: &PackFitContext) -> i64 {
    estimate_pack_tokens(&assemble_pack(ctx, states, order))
}

fn fit_content_within_budget(
    ctx: &PackFitContext,
    states: &mut [PackFileState],
    ranked_order: &[String],
    priority_paths: &HashSet<String>,
) -> Value {
    // Reserve room for the digits of `tokenBudget` in `estimatedTokens`.
    let digits = ctx.token_budget.to_string().chars().count() as i64;
    let fit_limit = (ctx.token_budget - digits.max(2)).max(0);
    for state in states.iter_mut() {
        state.content.clear();
        state.truncated = false;
    }
    let index_by_path: HashMap<String, usize> = states
        .iter()
        .enumerate()
        .map(|(i, s)| (s.path.clone(), i))
        .collect();

    let mut order: Vec<usize> = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    for path in ranked_order {
        if let Some(&idx) = index_by_path.get(path) {
            if seen.insert(idx) {
                order.push(idx);
            }
        }
    }
    for idx in 0..states.len() {
        if seen.insert(idx) {
            order.push(idx);
        }
    }
    let existing_ordered: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&idx| states[idx].status == "existing")
        .collect();

    // Reserve only what lower-ranked files actually need for their outlines,
    // capped at a share of the budget.
    let outline_cost: Vec<i64> = existing_ordered
        .iter()
        .map(|&idx| {
            let state = &states[idx];
            let sha = state.sha256.as_deref().unwrap_or("");
            estimate_file_entry_tokens(&minimal_summary_content(state), &state.path, sha).max(8)
        })
        .collect();
    let mut suffix_reserve: Vec<i64> = vec![0; existing_ordered.len() + 1];
    for i in (0..existing_ordered.len()).rev() {
        suffix_reserve[i] = suffix_reserve[i + 1] + outline_cost[i];
    }
    let reserve_cap = (fit_limit as f64 * PACK_SUMMARY_RESERVE_RATIO).floor() as i64;

    // Phase 1: give task-relevant files their FULL content in rank order while
    // leaving enough budget for lower-ranked outlines. When task-named/hinted
    // priority targets exist, only they may claim full bodies here.
    let mut full_paths: HashSet<usize> = HashSet::new();
    for (i, &idx) in existing_ordered.iter().enumerate() {
        if !priority_paths.is_empty() && !priority_paths.contains(&states[idx].path) {
            continue;
        }
        let full_eligible = states[idx].full_eligible;
        let full_content = states[idx].full_content.clone();
        if !full_eligible || full_content.is_empty() {
            continue;
        }
        let reserve_after = reserve_cap.min(suffix_reserve[i + 1]);
        let full_limit = fit_limit - reserve_after;
        if estimate_with(states, &order, ctx, idx, &full_content, false) <= full_limit {
            states[idx].content = full_content;
            states[idx].truncated = false;
            full_paths.insert(idx);
        } else {
            break;
        }
    }

    // Phase 2: structural summaries for every remaining existing file.
    // Priority targets are allocated first from their reserved share (leaving
    // room for generic outlines), then generic files share the remainder.
    // Full-body promotion for a skipped full-eligible file happens in phase 3.
    let remaining: Vec<usize> = existing_ordered
        .iter()
        .copied()
        .filter(|idx| !full_paths.contains(idx))
        .collect();
    let priority_remaining: Vec<usize> = remaining
        .iter()
        .copied()
        .filter(|&idx| priority_paths.contains(&states[idx].path))
        .collect();
    let generic_remaining: Vec<usize> = remaining
        .iter()
        .copied()
        .filter(|&idx| !priority_paths.contains(&states[idx].path))
        .collect();
    let generic_outline_reserve: i64 = generic_remaining
        .iter()
        .map(|&idx| {
            let state = &states[idx];
            let sha = state.sha256.as_deref().unwrap_or("");
            estimate_file_entry_tokens(&minimal_summary_content(state), &state.path, sha).max(8)
        })
        .sum::<i64>()
        .min(reserve_cap);
    let priority_limit = (fit_limit - generic_outline_reserve).max(0);
    let allocate_summaries = |group: &[usize],
                              group_limit: i64,
                              states: &mut [PackFileState],
                              order: &[usize]| {
        let mut group_remaining = group.len();
        for &idx in group {
            let summary = states[idx].summary.clone();
            let full_content = states[idx].full_content.clone();
            let desired = if !summary.is_empty() {
                summary
            } else {
                full_content.clone()
            };
            group_remaining -= 1;
            if desired.is_empty() {
                continue;
            }
            let current = estimate_current(states, order, ctx);
            let available = (group_limit - current).max(0);
            let total_remaining = group_remaining + 1;
            let weight_total = (total_remaining * (total_remaining + 1)) / 2;
            let share_tokens = (available as f64 * total_remaining as f64) / weight_total as f64;
            let share = (share_tokens.floor() as i64).max(1);
            let share_limit = group_limit.min(current + share);

            if desired == full_content
                && estimate_with(states, order, ctx, idx, &full_content, false) <= share_limit
            {
                states[idx].content = full_content;
                states[idx].truncated = false;
                continue;
            }

            let max_cut = utf16_len(&desired);
            let mut lo = 0usize;
            let mut hi = max_cut;
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                let snippet = snippet_prefix(&desired, mid);
                if estimate_with(states, order, ctx, idx, &snippet, true) <= share_limit {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            if lo > 0 {
                states[idx].content = snippet_prefix(&desired, lo);
            } else {
                states[idx].content = snippet_prefix(&desired, max_cut.min(PACK_SNIPPET_MIN_CHARS));
            }
            states[idx].truncated = states[idx].content != states[idx].full_content;
        }
    };
    allocate_summaries(&priority_remaining, priority_limit, states, &order);
    allocate_summaries(&generic_remaining, fit_limit, states, &order);

    // Phase 3: top up remaining budget in rank order. Shares in phase 2 are
    // fair-share estimates; if lower-ranked summaries are small they leave
    // budget idle, and the highest-ranked task-relevant/incomplete file should
    // claim it first — full content when it fits, otherwise its richer summary
    // — before lower-relevance files get full-body space.
    for &idx in &existing_ordered {
        if !states[idx].truncated && states[idx].content == states[idx].full_content {
            continue;
        }
        let summary = states[idx].summary.clone();
        let full_content = states[idx].full_content.clone();
        let summary_target = if !summary.is_empty() {
            summary
        } else {
            full_content.clone()
        };
        let full_target_fits = states[idx].full_eligible
            && !full_content.is_empty()
            && estimate_with(states, &order, ctx, idx, &full_content, false) <= fit_limit;
        let target = if full_target_fits {
            full_content.clone()
        } else {
            summary_target
        };
        // Skip only when this exact target is already in place: a phase-2
        // summary can be longer than the file itself, and a skipped
        // full-eligible file must still be promoted to full content when it
        // fits.
        if target.is_empty() || states[idx].content == target {
            continue;
        }
        if estimate_current(states, &order, ctx) >= fit_limit {
            break;
        }
        if estimate_with(states, &order, ctx, idx, &target, target != full_content) <= fit_limit {
            states[idx].content = target;
            states[idx].truncated = states[idx].content != states[idx].full_content;
            continue;
        }
        let target_len = utf16_len(&target);
        let mut lo = 0usize;
        let mut hi = target_len;
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let snippet = snippet_prefix(&target, mid);
            if estimate_with(states, &order, ctx, idx, &snippet, true) <= fit_limit {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let top = snippet_prefix(&target, lo);
        if utf16_len(&top) > utf16_len(&states[idx].content) {
            states[idx].content = top;
            states[idx].truncated = states[idx].content != states[idx].full_content;
        }
    }

    let mut pack = assemble_pack(ctx, states, &order);
    finalize_pack_estimated_tokens(&mut pack);
    pack
}

fn write_task_pack(pack_id: &str, pack: &Value, data_dir: &Path) -> Result<()> {
    let path = data_dir.join("task_packs").join(format!("{pack_id}.json"));
    trace_config::paths::atomic_write_json(&path, pack, None)?;
    Ok(())
}

fn add_preferred_symbol(
    map: &mut HashMap<String, Vec<String>>,
    file_path: &str,
    symbol_name: &str,
) {
    if file_path.is_empty() || symbol_name.is_empty() {
        return;
    }
    let list = map.entry(file_path.to_string()).or_default();
    let lower = symbol_name.to_lowercase();
    if !list.iter().any(|name| name.to_lowercase() == lower) {
        list.push(symbol_name.to_string());
    }
}

fn build_summary_target_context(
    store: &Store,
    task: &str,
    context_result: Option<&Value>,
    all_routes: &[RouteRow],
    route_hints: &[RouteHint],
    identifier_hints: &[String],
) -> SummaryTargetContext {
    let mut preferred_symbols_by_file: HashMap<String, Vec<String>> = HashMap::new();
    let mut preferred_route_lines: HashSet<String> = HashSet::new();
    if !route_hints.is_empty() {
        let matching_route_ids = route_ids_matching_route_hints(all_routes, route_hints);
        for route in all_routes {
            if !matching_route_ids.contains(&route.id) {
                continue;
            }
            let route_line = route_summary_line(route);
            if !route_line.is_empty() {
                preferred_route_lines.insert(route_line);
            }
            let route_file = route
                .file_id
                .and_then(|id| store.get_file_by_id(id).ok().flatten());
            for target in route_handler_targets(store, route) {
                add_preferred_symbol(
                    &mut preferred_symbols_by_file,
                    &target.file_path,
                    &target.symbol_name,
                );
                if let Some(route_file) = route_file.as_ref() {
                    add_preferred_symbol(
                        &mut preferred_symbols_by_file,
                        &route_file.path,
                        &target.symbol_name,
                    );
                }
            }
        }
    }
    if let Some(result) = context_result {
        for key in ["primary", "dependencies", "callers", "tests", "types"] {
            let Some(items) = result
                .get("sections")
                .and_then(|s| s.get(key))
                .and_then(Value::as_array)
            else {
                continue;
            };
            for item in items {
                let file_path = item.get("filePath").and_then(Value::as_str).unwrap_or("");
                let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                add_preferred_symbol(&mut preferred_symbols_by_file, file_path, name);
            }
        }
    }
    let query_prefixes: HashSet<String> = lexical_terms(task)
        .iter()
        .flat_map(|term| lexical_prefix_variants(term))
        .collect();
    SummaryTargetContext {
        edit_mode: false,
        query_prefixes,
        preferred_symbols_by_file,
        preferred_route_lines,
        identifier_hints: identifier_hints.to_vec(),
    }
}

pub(super) fn compute_task_pack(
    ctx: &ToolContext,
    task: &str,
    token_budget: i64,
    explicit_files: Option<&[String]>,
    pagerank: &HashMap<i64, f64>,
) -> Result<Value> {
    let verify_cfg = load_pack_verify_config(ctx.project_root.as_path());
    let data_dir = trace_core::data_dir();
    compute_task_pack_with(
        ctx,
        task,
        token_budget,
        explicit_files,
        pagerank,
        &verify_cfg,
        &data_dir,
    )
}

pub(super) fn compute_task_pack_with(
    ctx: &ToolContext,
    task: &str,
    token_budget: i64,
    explicit_files: Option<&[String]>,
    pagerank: &HashMap<i64, f64>,
    verify_cfg: &PackVerifyConfig,
    data_dir: &Path,
) -> Result<Value> {
    let root_path = ctx.project_root.as_path();
    let root = root_path.to_string_lossy().into_owned();
    let indexed: Vec<FileRow> = ctx
        .store
        .list_files()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| !pack_is_external(&f.path))
        .collect();
    let mode = pack_mode_for(task, &indexed);

    let extracted = extract_task_hints(task);
    let hints: Vec<String> = extracted
        .file_paths
        .iter()
        .filter_map(|p| normalize_pack_rel_path(p))
        .collect();
    let identifier_hints = extracted.identifier_texts();
    let route_hints = extracted.routes;

    let mut explicit: Vec<String> = Vec::new();
    if let Some(files) = explicit_files {
        if !files.is_empty() {
            let mut unique: HashSet<String> = HashSet::new();
            for raw in files {
                let Some(normalized) = normalize_pack_rel_path(raw) else {
                    return Err(TraceError::InvalidInput(format!(
                        "invalid files entry: {raw}"
                    )));
                };
                if unique.insert(normalized.clone()) {
                    explicit.push(normalized);
                }
            }
        }
    }

    let mut states: Vec<PackFileState> = Vec::new();
    let mut priority_paths: HashSet<String> = HashSet::new();
    let mut pack_context_result: Option<Value> = None;
    if mode == "create" {
        let optional = explicit.is_empty() && hints.is_empty();
        let mut chosen: Vec<String> = if !explicit.is_empty() {
            let mut list = explicit.clone();
            list.sort();
            list
        } else if !hints.is_empty() {
            let mut unique: Vec<String> = Vec::new();
            let mut seen: HashSet<String> = HashSet::new();
            for hint in &hints {
                if seen.insert(hint.clone()) {
                    unique.push(hint.clone());
                }
            }
            unique.sort();
            unique
        } else {
            let mut list: Vec<String> = GREENFIELD_FILES.iter().map(|s| (*s).to_string()).collect();
            list.sort();
            list
        };
        if explicit.is_empty() {
            chosen.truncate(PACK_MAX_FILES);
        }
        for path in chosen {
            let row = ctx.store.get_file(&path).ok().flatten();
            if let Some(mut state) = pack_file_state(root_path, &path, row.as_ref(), String::new())
            {
                state.full_eligible = state.status == "existing";
                state.optional = optional;
                states.push(state);
            }
        }
    } else {
        let conn = ctx.store.connection();
        let context_result = if explicit.is_empty() || mode == "understand" {
            compute_task_context(conn, pagerank, root_path, task, 8000.0, "broad", true).ok()
        } else {
            None
        };
        pack_context_result = context_result.clone();
        let snippets = pack_snippets_by_file(context_result.as_ref());
        let candidates: Vec<RankedCandidate> = if !explicit.is_empty() {
            let mut list = explicit.clone();
            list.sort();
            list.into_iter()
                .map(|path| RankedCandidate {
                    path,
                    full_eligible: true,
                    priority: true,
                })
                .collect()
        } else {
            pack_rank_candidates(
                root_path,
                &ctx.store,
                task,
                &hints,
                &indexed,
                context_result.as_ref(),
                &route_hints,
                mode,
            )
        };
        for candidate in candidates {
            let row = ctx.store.get_file(&candidate.path).ok().flatten();
            let snippet = snippets.get(&candidate.path).cloned().unwrap_or_default();
            if let Some(mut state) =
                pack_file_state(root_path, &candidate.path, row.as_ref(), snippet)
            {
                state.full_eligible = candidate.full_eligible;
                states.push(state);
                if candidate.priority {
                    priority_paths.insert(candidate.path.clone());
                }
            }
        }
    }

    if !verify_cfg.protected_paths.is_empty() {
        states.retain(|state| {
            !verify_cfg
                .protected_paths
                .iter()
                .any(|entry| pack_protected_entry_matches(&state.path, entry))
        });
    }

    let summary_max_chars = (token_budget.saturating_mul(PACK_SUMMARY_CHARS_PER_TOKEN))
        .max(PACK_SUMMARY_MAX_CHARS_FLOOR as i64) as usize;
    let all_routes = ctx.store.get_all_routes().unwrap_or_default();
    let mut summary_target_ctx = build_summary_target_context(
        &ctx.store,
        task,
        pack_context_result.as_ref(),
        &all_routes,
        &route_hints,
        &identifier_hints,
    );
    summary_target_ctx.edit_mode = mode == "edit";
    for state in states.iter_mut() {
        if state.status != "existing" {
            continue;
        }
        let row = ctx.store.get_file(&state.path).ok().flatten();
        let include_context_snippet = !state.snippet_base.trim().is_empty();
        let (outline, summary) = build_structural_summary(
            state,
            &ctx.store,
            row.as_ref(),
            include_context_snippet,
            summary_max_chars,
            &all_routes,
            &summary_target_ctx,
        );
        state.summary_outline = outline;
        state.summary = summary;
    }

    let checks = build_pack_checks(mode, root_path, verify_cfg);
    let pack_paths: HashSet<String> = states.iter().map(|state| state.path.clone()).collect();
    let extra_commands: Vec<String> = verify_cfg
        .checks
        .iter()
        .filter_map(|check| check.command.clone())
        .collect();
    let protected_paths = pack_protected_check_paths(
        &checks,
        &extra_commands,
        &verify_cfg.protected_paths,
        root_path,
        &pack_paths,
    );
    let mut check_sources = Map::new();
    // Understand packs never run verify_patch; leave their token budget to files.
    if mode != "understand" {
        let mut hash_candidates: BTreeSet<String> = BTreeSet::new();
        for entry in &protected_paths {
            if !entry.contains('*') && !entry.contains('?') {
                if let Some(norm) = normalize_pack_rel_path(entry.trim_end_matches('/')) {
                    hash_candidates.insert(norm);
                }
            }
        }
        for state in &states {
            if state.status == "existing" {
                let empty = BTreeSet::new();
                if protected_paths.contains(&state.path)
                    || pack_protected_check_kind(&state.path, &empty).is_some()
                {
                    hash_candidates.insert(state.path.clone());
                }
            }
        }
        for candidate in [
            "package.json",
            "package-lock.json",
            "pnpm-lock.yaml",
            "yarn.lock",
            "bun.lock",
            "bun.lockb",
            "tsconfig.json",
            "jsconfig.json",
            "pytest.ini",
            "conftest.py",
            "build.rs",
            "Cargo.toml",
            "Cargo.lock",
            "pyproject.toml",
            "composer.json",
            "composer.lock",
            "go.mod",
            "go.sum",
            "Makefile",
            ".trace-mcp.json",
            ".trace.json",
        ] {
            hash_candidates.insert(candidate.to_string());
        }
        for rel in hash_candidates {
            let mut abs = root_path.to_path_buf();
            for part in rel.split('/') {
                abs.push(part);
            }
            if !abs.is_file() {
                continue;
            }
            if let Ok(bytes) = fs::read(&abs) {
                // Match the TS snapshot: hash the UTF-8 text, not raw bytes.
                let text = String::from_utf8_lossy(&bytes);
                check_sources.insert(rel, Value::String(common::sha256_hex(text.as_bytes())));
            }
        }
    }

    let base = pack_git_head(root_path);
    let mut sha_source: Vec<(String, String, String)> = states
        .iter()
        .map(|s| {
            (
                s.path.clone(),
                s.status.to_string(),
                if s.status == "new" {
                    String::new()
                } else {
                    s.sha256.clone().unwrap_or_default()
                },
            )
        })
        .collect();
    sha_source.sort_by(|a, b| a.0.cmp(&b.0));
    let canonical = serde_json::to_string(&json!([
        task,
        root,
        base.clone().unwrap_or_default(),
        sha_source
            .iter()
            .map(|(path, status, sha)| json!([path, status, sha]))
            .collect::<Vec<_>>(),
    ]))
    .unwrap_or_default();
    let digest = common::sha256_hex(canonical.as_bytes());
    let pack_id = digest[..16.min(digest.len())].to_string();

    let ranked_order: Vec<String> = if mode == "create" {
        Vec::new()
    } else {
        states.iter().map(|s| s.path.clone()).collect()
    };
    let ordered: Vec<String> = if !ranked_order.is_empty() {
        ranked_order.clone()
    } else {
        states.iter().map(|s| s.path.clone()).collect()
    };
    let fit_ctx = PackFitContext {
        pack_id: &pack_id,
        task,
        mode,
        root: &root,
        base: base.as_deref(),
        checks: &checks,
        protected_paths: &protected_paths,
        check_sources: &check_sources,
        verification_enabled: verify_cfg.enabled,
        token_budget,
    };
    let pack = fit_content_within_budget(&fit_ctx, &mut states, &ordered, &priority_paths);
    write_task_pack(&pack_id, &pack, data_dir)?;
    Ok(pack)
}

// ── Model-facing plain-text view ───────────────────────────────────────────

/// Render a task pack as a plain-text, model-facing document. Mirrors TS
/// `formatPackForModel` (no JSON escaping, no verifier-only fields).
pub fn format_pack_for_model(pack: &Value) -> String {
    let mut out: Vec<String> = Vec::new();
    let task = pack
        .get("task")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_end();
    out.push("# Task".to_string());
    out.push(task.to_string());
    out.push(String::new());
    let mode = pack.get("mode").and_then(Value::as_str).unwrap_or("");
    let mut meta: Vec<String> = vec![format!("Mode: {mode}")];
    if mode == "create" {
        meta.push(
            "Create mode: you may create new files under the project root; existing listed files are for edits only."
                .to_string(),
        );
    }
    let check_names: Vec<&str> = pack
        .get("checks")
        .and_then(Value::as_array)
        .map(|checks| {
            checks
                .iter()
                .filter_map(|c| c.get("name").and_then(Value::as_str))
                .filter(|name| !name.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if !check_names.is_empty() {
        meta.push(format!("Checks: {}", check_names.join(", ")));
    }
    out.push(meta.join("\n"));
    out.push(String::new());
    let files: &[Value] = pack
        .get("files")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    out.push(format!("Files ({}, in priority order):", files.len()));
    out.push(String::new());

    let mut longest_run = 0usize;
    for file in files {
        let content = file.get("content").and_then(Value::as_str).unwrap_or("");
        let mut run = 0usize;
        for ch in content.chars() {
            if ch == '`' {
                run += 1;
                if run > longest_run {
                    longest_run = run;
                }
            } else {
                run = 0;
            }
        }
    }
    let fence = "`".repeat((longest_run + 1).max(3));
    for file in files {
        let path = file.get("path").and_then(Value::as_str).unwrap_or("");
        let status = file.get("status").and_then(Value::as_str).unwrap_or("");
        let mut flags: Vec<&str> = vec![status];
        if file.get("truncated").and_then(Value::as_bool) == Some(true) {
            flags.push("truncated");
        }
        if file.get("optional").and_then(Value::as_bool) == Some(true) {
            flags.push("optional");
        }
        out.push(format!("## {path} ({})", flags.join(", ")));
        let content = file.get("content").and_then(Value::as_str).unwrap_or("");
        if !content.is_empty() {
            out.push(fence.clone());
            out.push(content.strip_suffix('\n').unwrap_or(content).to_string());
            out.push(fence.clone());
        }
        out.push(String::new());
    }
    let joined = out.join("\n");
    format!("{}\n", joined.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    use serde_json::json;
    use trace_store::RawRoute;
    use trace_testkit::{write_file, TempDir};

    use crate::tools::ToolContext;

    fn pack_store(files: &[(&str, &str)]) -> Store {
        let store = Store::open_in_memory().expect("open in-memory store");
        for (path, content) in files {
            store
                .insert_file(
                    path,
                    Some("typescript"),
                    None,
                    Some(content.len() as i64),
                    None,
                    None,
                )
                .expect("insert file");
        }
        store
    }

    fn compute(root: &TempDir, store: Store, task: &str, budget: i64) -> Value {
        let ctx = ToolContext::new(root.path(), store);
        let data = TempDir::new("task-pack-unit-data");
        let cfg = PackVerifyConfig::default();
        compute_task_pack_with(&ctx, task, budget, None, &HashMap::new(), &cfg, data.path())
            .unwrap()
    }

    #[test]
    fn pack_reports_project_verification_setting() {
        let root = TempDir::new("task-pack-verification-setting");
        let data = TempDir::new("task-pack-verification-data");
        let ctx = ToolContext::new(root.path(), pack_store(&[]));
        for enabled in [true, false] {
            write_file(
                root.path(),
                ".trace.json",
                &json!({ "verify": { "enabled": enabled } }).to_string(),
            );
            let config = load_pack_verify_config(root.path());
            let pack = compute_task_pack_with(
                &ctx,
                "create a landing page",
                3000,
                None,
                &HashMap::new(),
                &config,
                data.path(),
            )
            .unwrap();
            assert_eq!(pack["verificationEnabled"], json!(enabled));
        }
    }

    fn file_paths(pack: &Value) -> Vec<String> {
        pack["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn structural_summary_outline_imports_routes_and_compact_code() {
        let mut lines: Vec<String> = vec![
            "import { Service } from './service';".to_string(),
            "import type { User } from './user';".to_string(),
            String::new(),
        ];
        for i in 0..220 {
            lines.push(format!(
                "// filler comment {i}: do not keep this padding in summaries"
            ));
        }
        lines.push("export class ThingService {".to_string());
        lines.push("  loadThing(id: string): Thing {".to_string());
        lines.push("    const thing = this.repo.find(id);".to_string());
        lines.push("    return thing ?? throwMissing(id);".to_string());
        lines.push("  }".to_string());
        lines.push("  saveThing(thing: Thing): void {".to_string());
        lines.push("    this.repo.save(thing);".to_string());
        lines.push("  }".to_string());
        lines.push("}".to_string());
        let source = format!("{}\n", lines.join("\n"));
        let line_index = |needle: &str| -> i64 {
            lines
                .iter()
                .position(|line| line.contains(needle))
                .map(|idx| idx as i64 + 1)
                .unwrap()
        };

        let root = TempDir::new("task-pack-structure");
        write_file(root.path(), "src/thing.service.ts", &source);
        let store = pack_store(&[("src/thing.service.ts", &source)]);
        let file_id = store.get_file("src/thing.service.ts").unwrap().unwrap().id;
        let class_symbol_id = store
            .insert_symbol(
                file_id,
                trace_store::store::RawSymbol {
                    symbol_id: Some("src/thing.service.ts::ThingService#class".to_string()),
                    name: "ThingService".to_string(),
                    kind: "class".to_string(),
                    fqn: Some("ThingService".to_string()),
                    byte_start: Some(0),
                    byte_end: Some(source.len() as i64),
                    line_start: Some(line_index("export class ThingService")),
                    line_end: Some(lines.len() as i64),
                    signature: Some("export class ThingService".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .insert_symbol(
                file_id,
                trace_store::store::RawSymbol {
                    symbol_id: Some(
                        "src/thing.service.ts::ThingService::loadThing#method".to_string(),
                    ),
                    name: "loadThing".to_string(),
                    kind: "method".to_string(),
                    fqn: Some("ThingService.loadThing".to_string()),
                    byte_start: Some(0),
                    byte_end: Some(source.len() as i64),
                    line_start: Some(line_index("loadThing(id: string)")),
                    line_end: Some(line_index("loadThing(id: string)") + 3),
                    signature: Some("loadThing(id: string): Thing".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .insert_symbol(
                file_id,
                trace_store::store::RawSymbol {
                    symbol_id: Some(
                        "src/thing.service.ts::ThingService::saveThing#method".to_string(),
                    ),
                    name: "saveThing".to_string(),
                    kind: "method".to_string(),
                    fqn: Some("ThingService.saveThing".to_string()),
                    byte_start: Some(0),
                    byte_end: Some(source.len() as i64),
                    line_start: Some(line_index("saveThing(thing: Thing)")),
                    line_end: Some(line_index("saveThing(thing: Thing)") + 2),
                    signature: Some("saveThing(thing: Thing): void".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .insert_route(
                file_id,
                &RawRoute {
                    uri: "/things/:id".to_string(),
                    method: "GET".to_string(),
                    controller_symbol_id: Some("ThingController@show".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .insert_route(
                file_id,
                &RawRoute {
                    uri: "/things/numeric".to_string(),
                    method: "POST".to_string(),
                    controller_symbol_id: Some(class_symbol_id.to_string()),
                    ..Default::default()
                },
            )
            .unwrap();

        let pack = compute(
            &root,
            store,
            "fix the bug in src/thing.service.ts where loadThing fails",
            900,
        );
        let file = pack["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "src/thing.service.ts")
            .expect("file in pack");
        assert_eq!(file["status"], "existing");
        assert_eq!(file["truncated"], true);
        assert_eq!(file["sha256"], common::sha256_hex(source.as_bytes()));
        let content = file["content"].as_str().unwrap();
        assert!(!content.is_empty());
        assert!(content.len() < source.len());
        assert!(!content.contains("filler comment"), "{content}");
        assert!(content.contains("[file 232 lines,"), "{content}");
        assert!(
            content.contains("import { Service } from './service';"),
            "{content}"
        );
        assert!(
            content.contains("export class ThingService (L224-232)"),
            "{content}"
        );
        assert!(
            content.contains("loadThing(id: string): Thing (L225-228)"),
            "{content}"
        );
        assert!(
            content.contains("saveThing(thing: Thing): void (L229-231)"),
            "{content}"
        );
        assert!(
            content.contains("GET /things/:id -> ThingController@show"),
            "{content}"
        );
        assert!(
            content.contains(&format!("POST /things/numeric -> {class_symbol_id}")),
            "{content}"
        );
        assert!(
            content.contains("const thing = this.repo.find(id);"),
            "{content}"
        );
        assert!(content.contains("this.repo.save(thing);"), "{content}");
        let serialized = serde_json::to_string(&pack).unwrap();
        let expected = common::estimate_tokens_calibrated_conservative(&serialized);
        assert_eq!(pack["estimatedTokens"], expected);
        assert!(pack["estimatedTokens"].as_i64().unwrap() <= 900);
    }

    #[test]
    fn selection_filters_low_value_paths_and_dedups_exact_content() {
        let files: [(&str, &str); 7] = [
            (
                "src/feature.ts",
                "export function charge() {\n  return subscription;\n}\n",
            ),
            (
                "tests/feature.test.ts",
                "export function testSubscriptionCharge() {\n  return subscription;\n}\n",
            ),
            (
                "tests/unrelated.test.ts",
                "export function testSubscriptionUnrelated() {\n  return subscription;\n}\n",
            ),
            (
                "database/migrations/2026_01_01_add_subscription.ts",
                "export const migration = \"subscription\";\n",
            ),
            (
                "config/subscription.ts",
                "export const subscription = true;\n",
            ),
            (
                "src/dup-a.ts",
                "export const duplicateSubscription = true;\nexport function handleSubscription() {\n  return duplicateSubscription;\n}\n",
            ),
            (
                "src/dup-b.ts",
                "export const duplicateSubscription = true;\nexport function handleSubscription() {\n  return duplicateSubscription;\n}\n",
            ),
        ];
        let root = TempDir::new("task-pack-selection");
        for (rel, content) in files {
            write_file(root.path(), rel, content);
        }
        let store = pack_store(&files);
        let pack = compute(
            &root,
            store,
            "fix the bug in src/feature.ts so subscription handling works and update tests/feature.test.ts",
            4000,
        );
        let paths = file_paths(&pack);
        assert!(paths.contains(&"src/feature.ts".to_string()), "{paths:?}");
        assert!(
            paths.contains(&"tests/feature.test.ts".to_string()),
            "{paths:?}"
        );
        assert!(paths.contains(&"src/dup-a.ts".to_string()), "{paths:?}");
        assert!(!paths.contains(&"src/dup-b.ts".to_string()), "{paths:?}");
        assert!(
            !paths.contains(&"tests/unrelated.test.ts".to_string()),
            "{paths:?}"
        );
        assert!(
            !paths.contains(&"database/migrations/2026_01_01_add_subscription.ts".to_string()),
            "{paths:?}"
        );
        assert!(
            !paths.contains(&"config/subscription.ts".to_string()),
            "{paths:?}"
        );

        let store = pack_store(&files);
        let named = compute(
            &root,
            store,
            "fix the bug in database/migrations/2026_01_01_add_subscription.ts and config/subscription.ts",
            4000,
        );
        let named_paths = file_paths(&named);
        assert!(
            named_paths.contains(&"database/migrations/2026_01_01_add_subscription.ts".to_string()),
            "{named_paths:?}"
        );
        assert!(
            named_paths.contains(&"config/subscription.ts".to_string()),
            "{named_paths:?}"
        );
        assert!(
            !named_paths.contains(&"tests/unrelated.test.ts".to_string()),
            "{named_paths:?}"
        );
    }

    #[test]
    fn rank_order_and_budget_top_up_use_remaining_budget() {
        let mut key_lines: Vec<String> = vec![
            "import { x } from './x';".to_string(),
            "export class KeyService {".to_string(),
        ];
        for i in 0..400 {
            key_lines.push(format!("  method{i}(value: number): number {{"));
            key_lines.push(format!("    return value + {i};"));
            key_lines.push("  }".to_string());
        }
        key_lines.push("  criticalFix(): number {".to_string());
        key_lines.push("    return 42;".to_string());
        key_lines.push("  }".to_string());
        key_lines.push("}".to_string());
        let key_source = format!("{}\n", key_lines.join("\n"));
        let helper_source = "export const wrong = 1;\n";
        let root = TempDir::new("task-pack-rank-budget");
        write_file(root.path(), "z-key.ts", &key_source);
        write_file(root.path(), "a-helper.ts", helper_source);
        let store = pack_store(&[("z-key.ts", &key_source), ("a-helper.ts", helper_source)]);
        let key_id = store.get_file("z-key.ts").unwrap().unwrap().id;
        store
            .insert_symbol(
                key_id,
                trace_store::store::RawSymbol {
                    symbol_id: Some("z-key.ts::KeyService#class".to_string()),
                    name: "KeyService".to_string(),
                    kind: "class".to_string(),
                    fqn: Some("KeyService".to_string()),
                    byte_start: Some(0),
                    byte_end: Some(key_source.len() as i64),
                    line_start: Some(2),
                    line_end: Some(key_lines.len() as i64),
                    signature: Some("export class KeyService".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .insert_symbol(
                key_id,
                trace_store::store::RawSymbol {
                    symbol_id: Some("z-key.ts::KeyService::criticalFix#method".to_string()),
                    name: "criticalFix".to_string(),
                    kind: "method".to_string(),
                    fqn: Some("KeyService.criticalFix".to_string()),
                    byte_start: Some(0),
                    byte_end: Some(key_source.len() as i64),
                    line_start: Some(key_lines.len() as i64 - 3),
                    line_end: Some(key_lines.len() as i64 - 1),
                    signature: Some("criticalFix(): number".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();

        let task = "fix the bug in z-key.ts where criticalFix returns the wrong value; z-key.ts needs care";
        let pack = compute(&root, store, task, 700);
        let paths = file_paths(&pack);
        assert_eq!(paths[0], "z-key.ts");
        assert!(paths.contains(&"a-helper.ts".to_string()), "{paths:?}");
        assert_eq!(pack["allowedPaths"], json!(paths));
        let key = pack["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "z-key.ts")
            .unwrap();
        assert_eq!(key["truncated"], true);
        let key_content = key["content"].as_str().unwrap();
        assert!(!key_content.is_empty());
        assert!(key_content.starts_with("[file "), "{key_content}");
        assert!(
            key_content.contains("export class KeyService (L2-"),
            "{key_content}"
        );
        assert!(
            key_content.contains("criticalFix(): number"),
            "{key_content}"
        );
        let estimated = pack["estimatedTokens"].as_i64().unwrap();
        assert!(estimated <= 700, "{estimated}");
        assert!(estimated >= 560, "top-up left budget idle: {estimated}");
        let helper = pack["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "a-helper.ts")
            .unwrap();
        assert!(
            key_content.len() > helper["content"].as_str().unwrap().len(),
            "key summary should be larger than helper"
        );
    }

    #[test]
    fn structured_ranking_and_russian_stopwords() {
        let root = TempDir::new("task-pack-ranking");
        let files = [
            ("src/target.ts", "export const x = 1;\n"),
            ("src/plain.ts", "export const plain = 1;\n"),
            ("routes/web.ts", "export const routes = [];\n"),
        ];
        for (rel, content) in files {
            write_file(root.path(), rel, content);
        }
        let store = pack_store(&files);
        let target_id = store.get_file("src/target.ts").unwrap().unwrap().id;
        let routes_id = store.get_file("routes/web.ts").unwrap().unwrap().id;
        store
            .insert_symbol(
                target_id,
                trace_store::store::RawSymbol {
                    symbol_id: Some("src/target.ts::calculateSubscriptionTax#function".to_string()),
                    name: "calculateSubscriptionTax".to_string(),
                    kind: "function".to_string(),
                    fqn: Some("calculateSubscriptionTax".to_string()),
                    byte_start: Some(0),
                    byte_end: Some(18),
                    line_start: Some(1),
                    line_end: Some(1),
                    signature: Some(
                        "function calculateSubscriptionTax(amount: number): number".to_string(),
                    ),
                    ..Default::default()
                },
            )
            .unwrap();
        store
            .insert_route(
                routes_id,
                &RawRoute {
                    uri: "/api/subscription-tax".to_string(),
                    method: "GET".to_string(),
                    controller_symbol_id: Some("TaxController@show".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        let store2 = {
            // duplicate fixture store for second pack (first was consumed)
            let s = pack_store(&files);
            let target_id = s.get_file("src/target.ts").unwrap().unwrap().id;
            let routes_id = s.get_file("routes/web.ts").unwrap().unwrap().id;
            s.insert_symbol(
                target_id,
                trace_store::store::RawSymbol {
                    symbol_id: Some("src/target.ts::calculateSubscriptionTax#function".to_string()),
                    name: "calculateSubscriptionTax".to_string(),
                    kind: "function".to_string(),
                    fqn: Some("calculateSubscriptionTax".to_string()),
                    byte_start: Some(0),
                    byte_end: Some(18),
                    line_start: Some(1),
                    line_end: Some(1),
                    signature: Some(
                        "function calculateSubscriptionTax(amount: number): number".to_string(),
                    ),
                    ..Default::default()
                },
            )
            .unwrap();
            s.insert_route(
                routes_id,
                &RawRoute {
                    uri: "/api/subscription-tax".to_string(),
                    method: "GET".to_string(),
                    controller_symbol_id: Some("TaxController@show".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
            s
        };
        let symbol_pack = compute(
            &root,
            store,
            "fix calculateSubscriptionTax rounding",
            16_000,
        );
        assert_eq!(symbol_pack["files"][0]["path"], "src/target.ts");
        let route_pack = compute(
            &root,
            store2,
            "explain how subscription-tax is handled",
            16_000,
        );
        let route_paths = file_paths(&route_pack);
        assert!(
            route_paths.contains(&"routes/web.ts".to_string()),
            "{route_paths:?}"
        );

        let ru_root = TempDir::new("task-pack-ru");
        let ru_files = [
            ("a-noise.ts", "export const n = 1;\n"),
            ("b-noise.ts", "export const n = 2;\n"),
            ("c-noise.ts", "export const n = 3;\n"),
            ("z-file-shaped.ts", "export const note = 'файловый';\n"),
            (
                "z-classification.ts",
                "export const note = 'классификация';\n",
            ),
        ];
        for (rel, content) in ru_files {
            write_file(ru_root.path(), rel, content);
        }
        let file_pack = compute(&ru_root, pack_store(&ru_files), "Опиши файловый гейт", 3000);
        let fp = file_paths(&file_pack);
        assert!(fp.contains(&"z-file-shaped.ts".to_string()), "{fp:?}");
        let class_pack = compute(&ru_root, pack_store(&ru_files), "Опиши классификацию", 3000);
        let cp = file_paths(&class_pack);
        assert!(cp.contains(&"z-classification.ts".to_string()), "{cp:?}");
    }

    #[test]
    fn model_view_plain_text_without_verifier_fields_and_adaptive_fence() {
        let a_source =
            "export function greet(name: string) {\n  const template = `hello ${name}`;\n  return template;\n}\n";
        let b_source = format!(
            "{}\n",
            [
                "export function formatValue(value: string) {".to_string(),
                "  const fence = \"````\";".to_string(),
                "  return fence + value;".to_string(),
                "}".to_string(),
            ]
            .into_iter()
            .chain((0..220).map(|_| "export const padding = 1;".to_string()))
            .collect::<Vec<_>>()
            .join("\n")
        );
        let root = TempDir::new("task-pack-model-view");
        write_file(root.path(), "src/a.ts", a_source);
        write_file(root.path(), "src/b.ts", &b_source);
        let store = pack_store(&[("src/a.ts", a_source), ("src/b.ts", &b_source)]);
        let ctx = ToolContext::new(root.path(), store);
        let data = TempDir::new("task-pack-model-view-data");
        let cfg = PackVerifyConfig {
            enabled: true,
            run_detected: false,
            timeout_ms: PACK_DEFAULT_CHECK_TIMEOUT_MS,
            protected_paths: Vec::new(),
            checks: vec![PackVerifyCheck {
                name: Some("lint".to_string()),
                command: Some("echo SECRET-COMMAND".to_string()),
                timeout_ms: None,
            }],
        };
        let task = "fix the bug in src/a.ts and src/b.ts\nkeep the change minimal";
        let pack =
            compute_task_pack_with(&ctx, task, 500, None, &HashMap::new(), &cfg, data.path())
                .unwrap();
        assert_eq!(file_paths(&pack), vec!["src/a.ts", "src/b.ts"]);
        let truncated = pack["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "src/b.ts")
            .unwrap();
        assert_eq!(truncated["truncated"], true);
        let before = serde_json::to_string(&pack).unwrap();
        let text = format_pack_for_model(&pack);
        assert_eq!(serde_json::to_string(&pack).unwrap(), before);
        assert_eq!(format_pack_for_model(&pack), text);
        assert!(text.contains(task), "{text}");
        assert!(text.contains("Mode: edit"), "{text}");
        assert!(text.contains("Checks: lint"), "{text}");
        assert!(text.contains("## src/a.ts (existing)"), "{text}");
        assert!(text.contains("## src/b.ts (existing, truncated)"), "{text}");
        assert!(
            text.find("## src/a.ts").unwrap() < text.find("## src/b.ts").unwrap(),
            "rank order not preserved"
        );
        assert!(text.contains(a_source.trim_end()), "{text}");
        assert!(!text.contains("\\n"), "JSON-escaped newline leaked");
        assert!(!text.contains("\\\""), "JSON-escaped quote leaked");
        assert!(text.contains("\"````\""), "{text}");
        assert!(text.contains("\n`````\n"), "{text}");
        assert!(!text.contains("SECRET-COMMAND"));
        assert!(!text.contains(pack["packId"].as_str().unwrap()));
        assert!(!text.contains(pack["root"].as_str().unwrap()));
        assert!(!text.contains(pack["files"][0]["sha256"].as_str().unwrap()));
        for omitted in [
            "sha256",
            "allowedPaths",
            "tokenBudget",
            "estimatedTokens",
            "patchContract",
            "maxAttempts",
            "attempts",
            "packId",
        ] {
            assert!(!text.contains(omitted), "{omitted} leaked in model view");
        }
        let json_tokens = common::estimate_tokens_calibrated_conservative(&before);
        let model_tokens = common::estimate_tokens_calibrated_conservative(&text);
        assert!(model_tokens < json_tokens);
        assert!(
            (json_tokens - model_tokens) as f64 / json_tokens as f64 >= 0.1,
            "model view saving too small: json={json_tokens}, model={model_tokens}"
        );
    }

    #[test]
    fn protected_check_paths_cover_nested_shell_commands_and_mts_configs() {
        let empty = BTreeSet::new();
        for config in ["vitest.config.mts", "vitest.config.cts", "vite.config.ts"] {
            assert_eq!(
                pack_protected_check_kind(config, &empty),
                Some("check"),
                "{config}"
            );
        }
        let pack_paths = HashSet::from(["app.js".to_string(), "tools/verify.js".to_string()]);
        let out = pack_protected_check_paths(
            &[json!({ "command": "sh -c 'node tools/verify.js';" })],
            &[],
            &[],
            Path::new("."),
            &pack_paths,
        );
        assert!(out.contains("tools/verify.js"), "{out:?}");
        let out = pack_protected_check_paths(
            &[json!({ "command": "(node tools/verify.js);" })],
            &[],
            &[],
            Path::new("."),
            &pack_paths,
        );
        assert!(out.contains("tools/verify.js"), "{out:?}");
    }
}
