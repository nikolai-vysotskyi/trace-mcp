// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Security scanner — Rust port of `src/tools/quality/security-scan.ts`.
//!
//! Pattern-based OWASP/CWE detection with the same rule catalog, false-positive
//! filters, comment stripping, template-interpolation classification and
//! safe-shape downgrades as the TypeScript implementation. Powers
//! `GET /api/projects/security`.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::Serialize;

use trace_store::Store;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct SecurityFinding {
    pub rule_id: String,
    pub rule_name: String,
    pub severity: String,
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub snippet: String,
    pub fix: String,
    pub confidence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interpolation_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SeveritySummary {
    pub critical: usize,
    pub high: usize,
    pub medium: usize,
    pub low: usize,
}

impl SeveritySummary {
    fn increment(&mut self, severity: &str) {
        match severity {
            "critical" => self.critical += 1,
            "high" => self.high += 1,
            "medium" => self.medium += 1,
            "low" => self.low += 1,
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SecurityScanResult {
    pub files_scanned: usize,
    pub findings: Vec<SecurityFinding>,
    pub summary: SeveritySummary,
    pub suppressed_low_confidence: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LangSet {
    All,
    JsTs,
    Py,
    Php,
    Ruby,
    Java,
    Go,
}

const ALL_LANGUAGE_NAMES: &[&str] = &[
    "typescript",
    "javascript",
    "python",
    "php",
    "ruby",
    "java",
    "csharp",
    "go",
    "rust",
    "kotlin",
    "scala",
    "swift",
];

impl LangSet {
    fn contains(self, language: &str) -> bool {
        match self {
            LangSet::All => ALL_LANGUAGE_NAMES.contains(&language),
            LangSet::JsTs => matches!(language, "typescript" | "javascript"),
            LangSet::Py => language == "python",
            LangSet::Php => language == "php",
            LangSet::Ruby => language == "ruby",
            LangSet::Java => matches!(language, "java" | "kotlin" | "scala"),
            LangSet::Go => language == "go",
        }
    }
}

struct SecurityPattern {
    regex: Regex,
    languages: LangSet,
    /// Original regex source contains a backtick (used by command_injection PHP check).
    has_backtick: bool,
}

struct SecurityRule {
    id: &'static str,
    name: &'static str,
    key: &'static str,
    severity: &'static str,
    patterns: Vec<SecurityPattern>,
    false_positive_filters: Vec<Regex>,
    fix: &'static str,
}

fn pat(regex: &str, languages: LangSet) -> SecurityPattern {
    let has_backtick = regex.contains('`');
    SecurityPattern {
        regex: Regex::new(regex).expect("valid security rule regex"),
        languages,
        has_backtick,
    }
}

fn fp(regex: &str) -> Regex {
    Regex::new(regex).expect("valid security false-positive regex")
}

fn rules() -> &'static Vec<SecurityRule> {
    static RULES: OnceLock<Vec<SecurityRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        vec![
            // CWE-89: SQL Injection
            SecurityRule {
                id: "CWE-89",
                name: "SQL Injection",
                key: "sql_injection",
                severity: "critical",
                patterns: vec![
                    pat(r"\.(query|exec|execute|raw|rawQuery)\s*\(\s*`[^`]*\$\{", LangSet::JsTs),
                    pat(r#"\.(query|exec|execute|raw)\s*\(\s*['"][^'"]*['"]\s*\+"#, LangSet::JsTs),
                    pat(r#"\.(execute|executemany|executescript)\s*\(\s*f["']"#, LangSet::Py),
                    pat(r#"\.(execute|executemany)\s*\(\s*["'][^"']*["']\s*\.format\s*\("#, LangSet::Py),
                    pat(r#"\.(execute|executemany)\s*\(\s*["'][^"']*%s[^"']*["']\s*%"#, LangSet::Py),
                    pat(r#"->query\s*\(\s*["'][^"']*\$[a-zA-Z_]"#, LangSet::Php),
                    pat(r#"->query\s*\(\s*["'].*\.\s*\$"#, LangSet::Php),
                    pat(r#"\.(execute|query|select_all|find_by_sql)\s*\(\s*["'][^"']*#\{"#, LangSet::Ruby),
                    pat(r#"\.(executeQuery|executeUpdate|prepareStatement)\s*\(\s*["'][^"']*["']\s*\+"#, LangSet::Java),
                    pat(r"\.(Query|Exec|QueryRow)\s*\(\s*fmt\.Sprintf\s*\(", LangSet::Go),
                ],
                false_positive_filters: vec![
                    fp(r"(?i)parameterized|placeholder|\?\s*,|%s.*prepared"),
                    fp(r"(?i)prepared\s*statement"),
                    fp(r"\.test\.|\.spec\.|__tests__|test_|_test\."),
                ],
                fix: "Use parameterized queries instead of string interpolation.",
            },
            // CWE-79: Cross-Site Scripting (XSS)
            SecurityRule {
                id: "CWE-79",
                name: "Cross-Site Scripting (XSS)",
                key: "xss",
                severity: "high",
                patterns: vec![
                    // Negative lookahead handled in `find_first_match`.
                    pat(r"\.innerHTML\s*=\s*", LangSet::JsTs),
                    pat(r"dangerouslySetInnerHTML\s*=\s*\{\s*\{\s*__html\s*:", LangSet::JsTs),
                    pat(r"document\.write\s*\([^)]*(?:\+|`|\$\{)", LangSet::JsTs),
                    pat(r#"v-html\s*=\s*["'][^"']+["']"#, LangSet::JsTs),
                    // Negative lookahead handled in `find_first_match`.
                    pat(r"<\?=\s*\$", LangSet::Php),
                    pat(r"\{!!\s*\$[^}]+!!\}", LangSet::Php),
                    pat(r"<%=\s*raw\s+", LangSet::Ruby),
                    pat(r"\{\{\s*[^}]+\|\s*safe\s*\}\}", LangSet::Py),
                    pat(r"mark_safe\s*\(", LangSet::Py),
                ],
                false_positive_filters: vec![
                    fp(r"(?i)DOMPurify|sanitize|escape|htmlspecialchars|strip_tags|bleach"),
                    fp(r"\.test\.|\.spec\.|__tests__"),
                ],
                fix: "Sanitize output using DOMPurify, htmlspecialchars(), or framework escape helpers.",
            },
            // CWE-78: Command Injection
            SecurityRule {
                id: "CWE-78",
                name: "Command Injection",
                key: "command_injection",
                severity: "critical",
                patterns: vec![
                    pat(r#"(?:exec|execSync|spawnSync)\s*\(\s*`[^`]*\$\{"#, LangSet::JsTs),
                    pat(r#"(?:exec|execSync)\s*\(\s*['"][^'"]*['"]\s*\+"#, LangSet::JsTs),
                    pat(r#"os\.(?:system|popen)\s*\(\s*f["']"#, LangSet::Py),
                    pat(r"subprocess\.(?:call|run|Popen)\s*\([^)]*shell\s*=\s*True", LangSet::Py),
                    pat(r#"(?:exec|system|passthru|shell_exec|popen|proc_open)\s*\(\s*\$[a-zA-Z_]"#, LangSet::Php),
                    pat(r"`[^`]*\$[a-zA-Z_][^`]*`", LangSet::Php),
                    pat(r#"(?:system|exec|%x)\s*(?:\(?\s*)?["'][^"']*#\{"#, LangSet::Ruby),
                    pat(r"exec\.Command\s*\(\s*(?:fmt\.Sprintf|[a-z])", LangSet::Go),
                ],
                false_positive_filters: vec![
                    fp(r"(?i)execFile|spawn\s*\("),
                    fp(r"\.test\.|\.spec\.|__tests__"),
                    fp(r"(?i)shlex\.quote|escapeshellarg|shellescape"),
                    fp(r"(?i)\bdb\s*\.\s*exec\s*\("),
                ],
                fix: "Use execFile() with argument arrays, or sanitize/escape shell arguments.",
            },
            // CWE-22: Path Traversal
            SecurityRule {
                id: "CWE-22",
                name: "Path Traversal",
                key: "path_traversal",
                severity: "high",
                patterns: vec![
                    pat(r"path\.(?:join|resolve)\s*\([^)]*(?:req\.|params\.|query\.|body\.)", LangSet::JsTs),
                    pat(r"fs\.(?:readFile|writeFile|unlink|readdir|stat|access)(?:Sync)?\s*\(\s*`[^`]*\$\{", LangSet::JsTs),
                    pat(r#"open\s*\(\s*(?:request\.|f["']|os\.path\.join.*request)"#, LangSet::Py),
                    pat(r#"(?:file_get_contents|fopen|readfile|include|require)\s*\(\s*\$_(?:GET|POST|REQUEST)"#, LangSet::Php),
                ],
                false_positive_filters: vec![
                    fp(r"(?i)realpath|normalize|sanitize|validate.*path"),
                    fp(r"\.test\.|\.spec\.|__tests__"),
                ],
                fix: "Validate and normalize paths; ensure they stay within the expected directory.",
            },
            // CWE-798: Hardcoded Secrets
            SecurityRule {
                id: "CWE-798",
                name: "Hardcoded Secret",
                key: "hardcoded_secrets",
                severity: "high",
                patterns: vec![
                    pat(r#"(?i)(?:api[_-]?key|apikey|api[_-]?secret)\s*[:=]\s*['"][a-zA-Z0-9_-]{20,}['"]"#, LangSet::All),
                    pat(r#"['"]AKIA[0-9A-Z]{16}['"]"#, LangSet::All),
                    pat(r"-----BEGIN (?:RSA |EC |DSA )?PRIVATE KEY-----", LangSet::All),
                    pat(r#"(?i)(?:password|passwd|pwd)\s*[:=]\s*['"][^'"]{8,}['"]"#, LangSet::All),
                    pat(r#"['"](?:eyJ[a-zA-Z0-9_-]{10,}\.eyJ[a-zA-Z0-9_-]{10,})['"]"#, LangSet::All),
                    pat(r#"['"]sk_live_[a-zA-Z0-9]{20,}['"]"#, LangSet::All),
                    pat(r#"(?i)(?:secret|token)\s*[:=]\s*['"][a-zA-Z0-9_\-/+=]{20,}['"]"#, LangSet::All),
                ],
                false_positive_filters: vec![
                    fp(r"(?i)process\.env|os\.environ|ENV\[|getenv|env\(|config\("),
                    fp(r"(?i)placeholder|example|changeme|xxx|your[_-]?key|replace[_-]?me|todo"),
                    fp(r"(?i)\.test\.|\.spec\.|__tests__|fixture|mock|fake|dummy"),
                    fp(r"(?i)\.env\.|\.example|\.sample|\.template"),
                ],
                fix: "Move secrets to environment variables or a secrets manager.",
            },
            // CWE-327: Insecure Cryptography
            SecurityRule {
                id: "CWE-327",
                name: "Insecure Cryptography",
                key: "insecure_crypto",
                severity: "medium",
                patterns: vec![
                    pat(r#"(?i)(?:createHash|MessageDigest\.getInstance|hashlib\.)\s*\(\s*['"]md5['"]"#, LangSet::All),
                    pat(r#"(?i)(?:createHash|MessageDigest\.getInstance|hashlib\.)\s*\(\s*['"]sha1?['"]"#, LangSet::All),
                    pat(r#"(?i)(?:createCipher|Cipher\.getInstance)\s*\(\s*['"](?:des|des-ede|rc4)['"]"#, LangSet::All),
                    pat(r"(?i)Math\.random\s*\(\s*\).*(?:token|key|secret|password|nonce|salt)", LangSet::JsTs),
                    pat(r"(?i)random\.(?:random|randint|choice)\s*\(.*(?:token|key|secret|password)", LangSet::Py),
                ],
                false_positive_filters: vec![
                    fp(r"(?i)checksum|etag|cache|hash.*file|content.?hash|fingerprint"),
                    fp(r"\.test\.|\.spec\.|__tests__"),
                ],
                fix: "Use SHA-256+ for hashing, AES-256-GCM for encryption, and crypto.randomBytes for randomness.",
            },
            // CWE-601: Open Redirect
            SecurityRule {
                id: "CWE-601",
                name: "Open Redirect",
                key: "open_redirect",
                severity: "medium",
                patterns: vec![
                    pat(r"(?:res\.redirect|redirect|location\.href|window\.location)\s*(?:=|\()\s*(?:req\.|params\.|query\.)", LangSet::JsTs),
                    pat(r"redirect\s*\(\s*request\.(?:GET|POST|args|form)\s*(?:\.|\.get\()", LangSet::Py),
                    pat(r#"header\s*\(\s*['"]Location:\s*['"]\s*\.\s*\$_(?:GET|POST|REQUEST)"#, LangSet::Php),
                ],
                false_positive_filters: vec![
                    fp(r#"(?i)allowedUrls|whitelist|safelist|validateUrl|isRelative|startsWith\s*\(\s*['"]/['"]\)"#),
                    fp(r"\.test\.|\.spec\.|__tests__"),
                ],
                fix: "Validate redirect URLs against a whitelist or ensure they are relative paths.",
            },
            // CWE-918: Server-Side Request Forgery (SSRF)
            SecurityRule {
                id: "CWE-918",
                name: "Server-Side Request Forgery (SSRF)",
                key: "ssrf",
                severity: "high",
                patterns: vec![
                    pat(r#"(?:fetch|axios\.get|axios\.post|got|request)\s*\(\s*(?:req\.|params\.|query\.|body\.|`[^`]*\$\{)"#, LangSet::JsTs),
                    pat(r#"requests\.(?:get|post|put|delete|patch)\s*\(\s*(?:request\.|f["'])"#, LangSet::Py),
                    pat(r#"(?:file_get_contents|curl_init)\s*\(\s*\$_(?:GET|POST|REQUEST)"#, LangSet::Php),
                    pat(r"new\s+URL\s*\(\s*(?:request\.getParameter|params\.get)", LangSet::Java),
                ],
                false_positive_filters: vec![
                    fp(r"(?i)allowedHosts|whitelist|validateUrl|isAllowed"),
                    fp(r"\.test\.|\.spec\.|__tests__"),
                ],
                fix: "Validate and restrict target URLs; use allowlists for permitted hosts.",
            },
        ]
    })
}

// ---------------------------------------------------------------------------
// Basic regex predicates (compiled once)
// ---------------------------------------------------------------------------

fn re_guard_window() -> usize {
    40
}

const BLOCK_OPENER_DISALLOWED: &[&str] = &["if", "for", "while", "switch", "catch", "do", "return"];

fn block_opener_re_simple() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\bfunction\b|=>\s*\{|^\s*(?:async\s+)?def\s+[A-Za-z_]\w*\s*\(|^\s*class\s+[A-Za-z_]\w*",
        )
        .unwrap()
    })
}

fn block_opener_re_brace() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^\s*(?:(?:export|public|private|protected|static|async|readonly)\s+)*([A-Za-z_$][\w$]*)\s*\([^)]*\)\s*(?::[^={]*)?\{\s*$",
        )
        .unwrap()
    })
}

fn is_block_opener(line: &str) -> bool {
    if block_opener_re_simple().is_match(line) {
        return true;
    }
    if let Some(caps) = block_opener_re_brace().captures(line) {
        let name = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        return !BLOCK_OPENER_DISALLOWED.contains(&name);
    }
    false
}

fn assert_call_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b(?:assert|invariant|ensure|require|validate|check)[A-Za-z_$]*\s*\(").unwrap()
    })
}

fn exit_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(?:return|throw|continue|process\.exit)\b").unwrap())
}

fn if_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bif\s*\(").unwrap())
}

fn escape_regex(s: &str) -> String {
    regex::escape(s)
}

// ---------------------------------------------------------------------------
// Light reaching-defs
// ---------------------------------------------------------------------------

fn resolve_string_binding_in_file(lines: &[&str], ident: &str, from_line: usize) -> Option<String> {
    let escaped_ident = escape_regex(ident);
    let local_assign_re = format!(
        r#"^\s*(?:(?:const|let|var)\s+)?{escaped_ident}\s*(?::[^=]+)?=\s*(?:'([^'"`\n]*)'|"([^'"`\n]*)"|`([^'"`\n]*)`)\s*;?\s*$"#
    );
    let local_assign = Regex::new(&local_assign_re).unwrap();
    let local_non_const_re = format!(r"^\s*(?:(?:const|let|var)\s+)?{escaped_ident}\s*[:=]");
    let local_non_const = Regex::new(&local_non_const_re).unwrap();

    let stop = from_line.saturating_sub(re_guard_window());
    let mut i = from_line as isize - 1;
    while i >= stop as isize {
        let line = lines.get(i as usize).copied().unwrap_or("");
        if let Some(caps) = local_assign.captures(line) {
            let value = caps
                .get(1)
                .or_else(|| caps.get(2))
                .or_else(|| caps.get(3))
                .map(|m| m.as_str().to_string());
            let mut clean = true;
            for k in (i as usize + 1)..from_line {
                if local_non_const.is_match(lines.get(k).copied().unwrap_or("")) {
                    clean = false;
                    break;
                }
            }
            return if clean { value } else { None };
        }
        if local_non_const.is_match(line) {
            return None;
        }
        if is_block_opener(line) {
            let param_re =
                Regex::new(&format!(r"(?:\(|,)\s*{escaped_ident}\s*(?:[,:=)]|$)")).unwrap();
            if param_re.is_match(line) {
                return None;
            }
            break;
        }
        i -= 1;
    }

    // Module-level (top-level) constant binding.
    let top_const_re = format!(
        r#"^(?:(?:export\s+)?(?:const|let|var)\s+|){escaped_ident}\s*(?::[^=]+)?=\s*(?:'([^'"`\n]*)'|"([^'"`\n]*)"|`([^'"`\n]*)`)\s*;?\s*$"#
    );
    let top_const = Regex::new(&top_const_re).unwrap();
    let top_non_const_re =
        format!(r"^(?:(?:export\s+)?(?:const|let|var)\s+|){escaped_ident}\s*[:=].*[\$\{{\+]");
    let top_non_const = Regex::new(&top_non_const_re).unwrap();

    for (idx, line) in lines.iter().enumerate() {
        if line.starts_with(char::is_whitespace) {
            continue;
        }
        if let Some(caps) = top_const.captures(line) {
            for (j, other) in lines.iter().enumerate() {
                if j != idx
                    && !other.starts_with(char::is_whitespace)
                    && top_non_const.is_match(other)
                {
                    return None;
                }
            }
            return caps
                .get(1)
                .or_else(|| caps.get(2))
                .or_else(|| caps.get(3))
                .map(|m| m.as_str().to_string());
        }
    }
    None
}

// ---------------------------------------------------------------------------
// String literal / concatenation helpers
// ---------------------------------------------------------------------------

fn string_literal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^(?:'(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*"|`(?:[^`$\\]|\\.)*`)$"#).unwrap()
    })
}

fn escaper_call_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:[A-Za-z_$][\w$]*\.)*(?:esc|escape|escapeHtml|escapeHTML|htmlEscape|sanitize|sanitise|sanitizeHtml|DOMPurify|encodeURI|encodeURIComponent|htmlspecialchars)[A-Za-z_$]*\s*\(",
        )
        .unwrap()
    })
}

fn split_top_level_concat(expr: &str) -> Vec<String> {
    let chars: Vec<char> = expr.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut depth: i32 = 0;
    let mut delim: Option<char> = None;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(d) = delim {
            if ch == '\\' {
                i += 1;
            } else if ch == d {
                delim = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '"' | '\'' | '`' => delim = Some(ch),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '+' if depth == 0 => {
                parts.push(
                    chars[start..i]
                        .iter()
                        .collect::<String>()
                        .trim()
                        .to_string(),
                );
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(chars[start..].iter().collect::<String>().trim().to_string());
    parts.retain(|p| !p.is_empty());
    parts
}

fn split_ternary_branches(tail: &str) -> Option<(String, String)> {
    let chars: Vec<char> = tail.chars().collect();
    let mut depth: i32 = 0;
    let mut delim: Option<char> = None;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(d) = delim {
            if ch == '\\' {
                i += 1;
            } else if ch == d {
                delim = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '"' | '\'' | '`' => delim = Some(ch),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ':' if depth == 0 => {
                let left: String = chars[..i].iter().collect();
                let right: String = chars[i + 1..].iter().collect();
                return Some((left, right));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_fully_escaped_concat(expr: &str) -> bool {
    let parts = split_top_level_concat(expr);
    if parts.is_empty() {
        return false;
    }
    for part in parts {
        if string_literal_re().is_match(&part) {
            continue;
        }
        if escaper_call_re().is_match(&part) {
            continue;
        }
        if part.starts_with('(') && part.ends_with(')') {
            let inner = &part[1..part.len() - 1];
            if let Some(q) = inner.find('?') {
                let branches = &inner[q + 1..];
                if let Some((a, b)) = split_ternary_branches(branches) {
                    if is_fully_escaped_concat(a.trim()) && is_fully_escaped_concat(b.trim()) {
                        continue;
                    }
                }
            }
        }
        return false;
    }
    true
}

fn classify_inner_html_assignment(line: &str, lines: &[&str], from_line: usize) -> bool {
    static RHS_RE: OnceLock<Regex> = OnceLock::new();
    let rhs_re = RHS_RE.get_or_init(|| Regex::new(r"\.innerHTML\s*=\s*(.+?);?\s*$").unwrap());
    let Some(caps) = rhs_re.captures(line) else {
        return false;
    };
    let mut rhs = caps
        .get(1)
        .map(|m| m.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !line.trim_end().ends_with(';') {
        let end = (from_line + 15).min(lines.len());
        for cont in lines.iter().take(end).skip(from_line + 1) {
            let trimmed = cont.trim();
            let stripped = trimmed.trim_end_matches(';').trim_end();
            rhs.push(' ');
            rhs.push_str(stripped);
            if trimmed.ends_with(';') {
                break;
            }
            if trimmed.is_empty() || trimmed.starts_with('}') {
                break;
            }
        }
        rhs = rhs.trim().to_string();
    }
    if is_fully_escaped_concat(&rhs) {
        return true;
    }
    if string_literal_re().is_match(&rhs) {
        return true;
    }
    static SANITIZER_RE: OnceLock<Regex> = OnceLock::new();
    let sanitizer_re = SANITIZER_RE.get_or_init(|| {
        Regex::new(r"^(?:[A-Za-z_$][\w$]*\.)*(?:esc|sanitize|DOMPurify|escapeHtml|encodeURI|encodeURIComponent)\s*\(")
            .unwrap()
    });
    sanitizer_re.is_match(&rhs)
}

fn classify_path_resolve(line: &str) -> Option<bool> {
    // Some(downgrade) when path.join/resolve is anchored to a known root.
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"path\.(?:join|resolve)\s*\(\s*([A-Za-z_$][\w$]*)\s*,").unwrap()
    });
    let caps = re.captures(line)?;
    let first = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    const ANCHORS: &[&str] = &[
        "projectRoot",
        "projectDir",
        "absRoot",
        "workspaceRoot",
        "cwd",
        "__dirname",
        "baseDir",
        "rootDir",
    ];
    Some(ANCHORS.contains(&first))
}

// ---------------------------------------------------------------------------
// Interpolation extraction / classification
// ---------------------------------------------------------------------------

fn extract_interpolated_exprs(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut exprs = Vec::new();
    let mut i = 0usize;
    while i + 1 < chars.len() {
        if chars[i] != '$' || chars[i + 1] != '{' {
            i += 1;
            continue;
        }
        let mut depth = 1i32;
        let mut j = i + 2;
        while j < chars.len() && depth > 0 {
            if chars[j] == '{' {
                depth += 1;
            } else if chars[j] == '}' {
                depth -= 1;
            }
            if depth == 0 {
                break;
            }
            j += 1;
        }
        if depth != 0 {
            let tail: String = chars[i + 2..].iter().collect();
            let trimmed = tail.trim();
            exprs.push(if trimmed.is_empty() {
                "<unclosed>".to_string()
            } else {
                trimmed.to_string()
            });
            break;
        }
        let expr: String = chars[i + 2..j].iter().collect();
        exprs.push(expr.trim().to_string());
        i = j + 1;
    }
    exprs
}

fn extract_python_fstring_exprs(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut exprs = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '{' && i + 1 < chars.len() && chars[i + 1] == '{' {
            i += 2;
            continue;
        }
        if chars[i] == '}' {
            if i + 1 < chars.len() && chars[i + 1] == '}' {
                i += 1;
            }
            i += 1;
            continue;
        }
        if chars[i] == '{' {
            let mut depth = 1i32;
            let mut j = i + 1;
            while j < chars.len() && depth > 0 {
                if chars[j] == '{' {
                    depth += 1;
                } else if chars[j] == '}' {
                    depth -= 1;
                }
                if depth == 0 {
                    break;
                }
                j += 1;
            }
            if depth == 0 {
                let raw: String = chars[i + 1..j].iter().collect();
                let mut expr = raw.trim().to_string();
                let colon_idx = expr.find(':');
                if let Some(ci) = colon_idx {
                    if !expr.contains('(') && !expr.contains('{') {
                        expr = expr[..ci].trim().to_string();
                    }
                }
                if !expr.is_empty() {
                    exprs.push(expr);
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    exprs
}

fn build_time_ident_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:__dirname|__filename|__file__|import\.meta\.(?:dirname|filename|url))$")
            .unwrap()
    })
}

fn call_re_join() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?s)^(?:path\.)?(?:join|resolve|normalize)\s*\((.*)\)$").unwrap()
    })
}

fn ident_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z_$][\w$]*)$").unwrap())
}

fn nested_call_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[A-Za-z_$][\w$.]*\s*\(").unwrap())
}

fn is_compile_time_constant(expr: &str, lines: &[&str], from_line: usize) -> bool {
    let e = expr.trim();
    if string_literal_re().is_match(e) {
        return true;
    }
    if build_time_ident_re().is_match(e) {
        return true;
    }
    if let Some(caps) = call_re_join().captures(e) {
        let args = caps.get(1).map(|m| m.as_str()).unwrap_or("").trim();
        if args.is_empty() {
            return true;
        }
        if nested_call_re().is_match(args) {
            return false;
        }
        return args
            .split(',')
            .all(|arg| is_compile_time_constant(arg, lines, from_line));
    }
    let Some(head) = ident_re().captures(e) else {
        return false;
    };
    let ident = head.get(1).map(|m| m.as_str()).unwrap_or("");
    resolve_string_binding_in_file(lines, ident, from_line).is_some()
}

fn classify_interpolation(line: &str, lines: &[&str], from_line: usize) -> bool {
    // true = constant
    let exprs = extract_interpolated_exprs(line);
    if exprs.is_empty() {
        return false;
    }
    exprs
        .iter()
        .all(|expr| is_compile_time_constant(expr, lines, from_line))
}

fn classify_python_interpolation(line: &str, lines: &[&str], from_line: usize) -> bool {
    let exprs = extract_python_fstring_exprs(line);
    if exprs.is_empty() {
        return false;
    }
    exprs
        .iter()
        .all(|expr| is_compile_time_constant(expr, lines, from_line))
}

fn is_weak_hash_security_context(file_path: &str, context_window: &str) -> Option<&'static str> {
    static PATH_RE: OnceLock<Regex> = OnceLock::new();
    let path_re = PATH_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:auth|password|token|signing|signature|hmac|secret|login|credential|jwt|session|cookie|cipher|encrypt|decrypt)")
            .unwrap()
    });
    static USAGE_RE: OnceLock<Regex> = OnceLock::new();
    let usage_re = USAGE_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:compare|equals|timingSafeEqual|verify|validate|authenticate)\s*\(")
            .unwrap()
    });
    if path_re.is_match(file_path) {
        return Some("file path matches security keyword");
    }
    if usage_re.is_match(context_window) {
        return Some("hash output used in equality/verify call");
    }
    None
}

// ---------------------------------------------------------------------------
// Comment stripper (lossy on comments, preserves strings + line count)
// ---------------------------------------------------------------------------

fn regex_preceding_keyword_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?:^|[^\w$.])(?:return|typeof|case|in|of|do|else|yield|await|new|delete|void|instanceof)\s*$",
        )
        .unwrap()
    })
}

fn scan_regex_literal(chars: &[char], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut in_class = false;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\n' {
            return None;
        }
        if ch == '\\' {
            i += 2;
            continue;
        }
        if in_class {
            if ch == ']' {
                in_class = false;
            }
        } else if ch == '[' {
            in_class = true;
        } else if ch == '/' {
            i += 1;
            while i < chars.len() && chars[i].is_ascii_lowercase() {
                i += 1;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

fn strip_comments_keep_strings(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let len = chars.len();
    let mut out: Vec<char> = vec![' '; len];
    let mut i = 0usize;
    let mut in_line = false;
    let mut in_block = false;
    let mut string_delim: Option<char> = None;
    let mut prev: char = '\0';
    let mut prev_idx: isize = -1;

    while i < len {
        let ch = chars[i];
        let next = chars.get(i + 1).copied().unwrap_or('\0');

        if in_line {
            out[i] = if ch == '\n' { '\n' } else { ' ' };
            if ch == '\n' {
                in_line = false;
            }
            i += 1;
            continue;
        }
        if in_block {
            if ch == '*' && next == '/' {
                out[i] = ' ';
                out[i + 1] = ' ';
                i += 2;
                in_block = false;
                continue;
            }
            out[i] = if ch == '\n' { '\n' } else { ' ' };
            i += 1;
            continue;
        }
        if let Some(delim) = string_delim {
            out[i] = ch;
            if ch == '\\' && i + 1 < len {
                out[i + 1] = chars[i + 1];
                i += 2;
                continue;
            }
            if ch == delim {
                string_delim = None;
            }
            i += 1;
            continue;
        }

        if ch == '/' && next == '/' {
            out[i] = ' ';
            out[i + 1] = ' ';
            i += 2;
            in_line = true;
            continue;
        }
        if ch == '/' && next == '*' {
            out[i] = ' ';
            out[i + 1] = ' ';
            i += 2;
            in_block = true;
            continue;
        }
        if ch == '"' || ch == '\'' || ch == '`' {
            string_delim = Some(ch);
            out[i] = ch;
            prev = ch;
            prev_idx = i as isize;
            i += 1;
            continue;
        }
        if ch == '/' {
            let is_regex_start = prev_idx == -1 || "(,=:[!&|?{};+-*%~^<>".contains(prev) || {
                let start = (prev_idx - 12).max(0) as usize;
                let end = (prev_idx as usize + 1).min(chars.len());
                let snippet: String = chars[start..end].iter().collect();
                regex_preceding_keyword_re().is_match(&snippet)
            };
            if is_regex_start {
                if let Some(end) = scan_regex_literal(&chars, i) {
                    out[i..end].copy_from_slice(&chars[i..end]);
                    prev = '/';
                    prev_idx = end as isize - 1;
                    i = end;
                    continue;
                }
            }
        }
        out[i] = ch;
        if !ch.is_whitespace() {
            prev = ch;
            prev_idx = i as isize;
        }
        i += 1;
    }
    out.into_iter().collect()
}

// ---------------------------------------------------------------------------
// Escape / guard helpers
// ---------------------------------------------------------------------------

fn ssrf_host_safelist() -> &'static [&'static str] {
    &[
        "localhost",
        "127.0.0.1",
        "0.0.0.0",
        "::1",
        "api.anthropic.com",
        "api.openai.com",
        "api.cohere.ai",
        "api.voyageai.com",
        "api.mistral.ai",
        "api.groq.com",
        "generativelanguage.googleapis.com",
    ]
}

fn extract_host_from_url(url: &str) -> Option<String> {
    static PROTO_RE: OnceLock<Regex> = OnceLock::new();
    let proto_re = PROTO_RE.get_or_init(|| Regex::new(r"(?i)^https?://").unwrap());
    let stripped = proto_re.replace(url, "");
    let slash = stripped.find('/').map(|i| i as isize).unwrap_or(-1);
    let port = stripped.find(':').map(|i| i as isize).unwrap_or(-1);
    let mut end: isize = -1;
    for idx in [slash, port] {
        if idx >= 0 && (end == -1 || idx < end) {
            end = idx;
        }
    }
    let host = if end >= 0 {
        &stripped[..end as usize]
    } else {
        &stripped[..]
    };
    let host = host.trim().to_lowercase();
    if host.is_empty() || host.contains("${") || host.contains("$_") {
        return None;
    }
    Some(host)
}

fn build_resolved_url(line: &str, lines: &[&str], from_line: usize) -> Option<String> {
    static TICK_RE: OnceLock<Regex> = OnceLock::new();
    let tick_re = TICK_RE.get_or_init(|| Regex::new(r"`([^`]*)`").unwrap());
    let caps = tick_re.captures(line)?;
    let tick = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let chars: Vec<char> = tick.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            let end = chars[i + 2..].iter().position(|c| *c == '}')? + i + 2;
            let expr: String = chars[i + 2..end].iter().collect();
            let expr = expr.trim();
            if !ident_re().is_match(expr) {
                return None;
            }
            let resolved = resolve_string_binding_in_file(lines, expr, from_line)?;
            out.push_str(&resolved);
            i = end + 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    Some(out)
}

fn has_php_escaped_shell_assignment(lines: &[&str], from_line: usize, var_name: &str) -> bool {
    let stop = from_line.saturating_sub(re_guard_window());
    let assign_re = Regex::new(&format!(r"^\s*{}\s*=", escape_regex(var_name))).unwrap();
    let escaped_re = Regex::new(r"(?i)escapeshellarg|escapeshellcmd").unwrap();
    let mut i = from_line as isize - 1;
    while i >= stop as isize {
        let line = lines.get(i as usize).copied().unwrap_or("");
        if assign_re.is_match(line) {
            let end = ((i as usize) + 10).min(lines.len());
            let stmt = lines[i as usize..end].join("\n");
            if escaped_re.is_match(&stmt) {
                return true;
            }
        }
        if is_block_opener(line) {
            break;
        }
        i -= 1;
    }
    false
}

fn is_qualified_table_binding(lines: &[&str], ident: &str, from_line: usize) -> bool {
    static IDENT_RE: OnceLock<Regex> = OnceLock::new();
    let ident_re = IDENT_RE.get_or_init(|| Regex::new(r"^[A-Za-z_$][\w$]*$").unwrap());
    if !ident_re.is_match(ident) {
        return false;
    }
    let re = Regex::new(&format!(
        r"^\s*{}\s*=\s*qualified_table\s*\(",
        escape_regex(ident)
    ))
    .unwrap();
    let stop = from_line.saturating_sub(re_guard_window());
    let mut i = from_line as isize - 1;
    while i >= stop as isize {
        let line = lines.get(i as usize).copied().unwrap_or("");
        if re.is_match(line) {
            return true;
        }
        if is_block_opener(line) {
            break;
        }
        i -= 1;
    }
    false
}

fn contains_ident_mention(line: &str, ident: &str) -> bool {
    let bytes = line.as_bytes();
    let needle = ident.as_bytes();
    if needle.is_empty() {
        return false;
    }
    let is_word_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let mut from = 0usize;
    while let Some(pos) = line[from..].find(ident) {
        let start = from + pos;
        let end = start + needle.len();
        let prev_ok = if start == 0 {
            true
        } else {
            let b = bytes[start - 1];
            !(is_word_byte(b) || b == b'.')
        };
        // Following char must not be [\w$] and must be a char boundary.
        let next_ok = if end >= bytes.len() {
            true
        } else {
            !is_word_byte(bytes[end])
        };
        if prev_ok && next_ok {
            return true;
        }
        from = start + 1;
        if from >= line.len() {
            break;
        }
    }
    false
}

fn has_guard_above(lines: &[&str], from_line: usize, expr: &str) -> bool {
    static EXPR_RE: OnceLock<Regex> = OnceLock::new();
    let expr_re = EXPR_RE.get_or_init(|| Regex::new(r"^[A-Za-z_$][\w$]*(?:\.[\w$]+)*$").unwrap());
    if !expr_re.is_match(expr) {
        return false;
    }
    let stop = from_line.saturating_sub(re_guard_window());
    let mut i = from_line as isize - 1;
    while i >= stop as isize {
        let line = lines.get(i as usize).copied().unwrap_or("");
        if contains_ident_mention(line, expr) {
            if assert_call_re().is_match(line) {
                return true;
            }
            if if_re().is_match(line) {
                let end = ((i as usize) + 3).min(lines.len());
                let tail = lines[i as usize..end].join("\n");
                if exit_re().is_match(&tail) {
                    return true;
                }
            }
        }
        if is_block_opener(line) {
            break;
        }
        i -= 1;
    }
    false
}

// ---------------------------------------------------------------------------
// Origin classification
// ---------------------------------------------------------------------------

fn config_root_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^(?:this\.|self\.)?(?:cfg|config|settings|options|opts|env|process)\b")
            .unwrap()
    })
}

fn untrusted_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b(?:req|request|body|params|query|argv|stdin|payload|incoming)\b").unwrap()
    })
}

fn is_config_derived_call(expr: &str) -> bool {
    static CALL_RE: OnceLock<Regex> = OnceLock::new();
    let call_re = CALL_RE
        .get_or_init(|| Regex::new(r"(?s)^[A-Za-z_$][\w$]*(?:\.[\w$]+)*\s*\((.*)\)$").unwrap());
    let Some(caps) = call_re.captures(expr) else {
        return false;
    };
    let args = caps.get(1).map(|m| m.as_str()).unwrap_or("").trim();
    if args.is_empty() {
        return true;
    }
    if args.contains('(') || args.contains(')') {
        return false;
    }
    args.split(',').all(|raw| {
        let arg = raw.trim();
        let quoted = (arg.starts_with('\'') && arg.ends_with('\'') && arg.len() >= 2)
            || (arg.starts_with('"') && arg.ends_with('"') && arg.len() >= 2)
            || (arg.starts_with('`') && arg.ends_with('`') && arg.len() >= 2);
        if quoted {
            return true;
        }
        if untrusted_token_re().is_match(arg) {
            return false;
        }
        config_root_re().is_match(arg) || Regex::new(r"^this\.[\w$.]+$").unwrap().is_match(arg)
    })
}

fn is_local_loop_variable(lines: &[&str], from_line: usize, expr: &str) -> bool {
    static IDENT_RE: OnceLock<Regex> = OnceLock::new();
    let ident_re = IDENT_RE.get_or_init(|| Regex::new(r"^[A-Za-z_$][\w$]*$").unwrap());
    if !ident_re.is_match(expr) {
        return false;
    }
    let loop_re = Regex::new(&format!(
        r"for\s*\(\s*(?:const|let|var)\s+{}\s+of\s+([A-Za-z_$][\w$.]*)",
        escape_regex(expr)
    ))
    .unwrap();
    let stop = from_line.saturating_sub(re_guard_window());
    let mut i = from_line as isize;
    while i >= stop as isize {
        let line = lines.get(i as usize).copied().unwrap_or("");
        if let Some(caps) = loop_re.captures(line) {
            let arr_expr = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            let arr = arr_expr.split('.').next().unwrap_or("");
            if untrusted_token_re().is_match(arr_expr) {
                return false;
            }
            let decl_re = Regex::new(&format!(
                r"(?:const|let|var)\s+{}\s*(?::[^=]+)?=(.*)$",
                escape_regex(arr)
            ))
            .unwrap();
            for other in lines {
                if let Some(caps) = decl_re.captures(other) {
                    let rhs = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                    return !untrusted_token_re().is_match(rhs);
                }
            }
            return false;
        }
        i -= 1;
    }
    false
}

// ---------------------------------------------------------------------------
// Call / f-string helpers
// ---------------------------------------------------------------------------

fn extract_call_text(line: &str, start_index: usize) -> String {
    // `start_index` is a byte offset (regex match start); work in char indices
    // so the paren balancing is correct for non-ASCII lines.
    let start_char = line[..start_index.min(line.len())].chars().count();
    let chars: Vec<char> = line.chars().collect();
    let Some(open_rel) = chars[start_char..].iter().position(|c| *c == '(') else {
        return chars[start_char..].iter().collect();
    };
    let open_idx = start_char + open_rel;
    let mut depth = 0i32;
    let mut i = open_idx;
    while i < chars.len() {
        if chars[i] == '(' {
            depth += 1;
        } else if chars[i] == ')' {
            depth -= 1;
            if depth == 0 {
                i += 1;
                break;
            }
        }
        i += 1;
    }
    chars[start_char..i.min(chars.len())].iter().collect()
}

fn extract_first_call_arg(call_text: &str) -> Option<String> {
    let chars: Vec<char> = call_text.chars().collect();
    let open_idx = chars.iter().position(|c| *c == '(')?;
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let start = open_idx + 1;
    let mut i = open_idx;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            if ch == '\\' {
                i += 1;
            } else if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let arg: String = chars[start..i].iter().collect();
                    let trimmed = arg.trim().to_string();
                    return if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    };
                }
            }
            ',' if depth == 1 => {
                let arg: String = chars[start..i].iter().collect();
                let trimmed = arg.trim().to_string();
                return if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                };
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_bare_f_string(arg_text: &str) -> bool {
    let chars: Vec<char> = arg_text.chars().collect();
    if chars.len() < 2 || chars[0] != 'f' || (chars[1] != '\'' && chars[1] != '"') {
        return false;
    }
    let quote = chars[1];
    let mut i = 2usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' {
            i += 2;
            continue;
        }
        if ch == quote {
            i += 1;
            break;
        }
        if ch == '{' {
            let mut depth = 1i32;
            i += 1;
            while i < chars.len() && depth > 0 {
                if chars[i] == '{' {
                    depth += 1;
                } else if chars[i] == '}' {
                    depth -= 1;
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    i == chars.len()
}

fn is_os_bound_to_module(lines: &[&str]) -> bool {
    let imports = lines.iter().filter(|l| **l == "import os").count();
    if imports != 1 {
        return false;
    }
    let source = lines
        .iter()
        .filter(|l| **l != "import os")
        .copied()
        .collect::<Vec<_>>()
        .join("\n");
    static DANGER_RE: OnceLock<Regex> = OnceLock::new();
    let danger = DANGER_RE
        .get_or_init(|| Regex::new(r"\b(?:exec|eval|globals|locals)\s*\(|\bimport\s+\*").unwrap());
    if danger.is_match(&source) {
        return false;
    }
    static PID_RE: OnceLock<Regex> = OnceLock::new();
    let pid_re = PID_RE.get_or_init(|| Regex::new(r"\bos\.get(?:p)?pid\(\)").unwrap());
    let other = pid_re.replace_all(&source, "");
    static OS_RE: OnceLock<Regex> = OnceLock::new();
    let os_re = OS_RE.get_or_init(|| Regex::new(r"\bos\b").unwrap());
    !os_re.is_match(&other)
}

fn py_self_pid_expr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^os\.(?:getpid|getppid)\(\)$").unwrap())
}

fn open_fstring_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"open\s*\(\s*f["']"#).unwrap())
}

fn is_python_proc_self_pid_open(call_text: &str, lines: &[&str]) -> bool {
    if !open_fstring_re().is_match(call_text) {
        return false;
    }
    let Some(first_arg) = extract_first_call_arg(call_text) else {
        return false;
    };
    if !is_bare_f_string(&first_arg) {
        return false;
    }
    let exprs = extract_python_fstring_exprs(&first_arg);
    !exprs.is_empty()
        && exprs
            .iter()
            .all(|e| py_self_pid_expr_re().is_match(e.trim()))
        && is_os_bound_to_module(lines)
}

fn ssrf_base_ident_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:BASE|API|URL|BASE_URL|API_BASE|baseUrl|apiBase|apiUrl|apiEndpoint|endpoint|daemonUrl|url|base|api)$",
        )
        .unwrap()
    })
}

fn local_url_literal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^https?://(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\])(?::\d+)?").unwrap()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SsrfClass {
    Local,
    FixedAuthority,
    Config,
    Downgrade,
}

fn classify_ssrf_template(line: &str, lines: &[&str], from_line: usize) -> Option<SsrfClass> {
    if has_fixed_authority(line, lines, from_line) {
        return Some(SsrfClass::FixedAuthority);
    }
    let exprs = extract_interpolated_exprs(line);
    static IDENT_CAPTURE_RE: OnceLock<Regex> = OnceLock::new();
    let ident_capture =
        IDENT_CAPTURE_RE.get_or_init(|| Regex::new(r"\$\{\s*([A-Za-z_$][\w$]*)\s*\}").unwrap());
    if let Some(caps) = ident_capture.captures(line) {
        let ident = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if let Some(resolved) = resolve_string_binding_in_file(lines, ident, from_line) {
            if local_url_literal_re().is_match(&resolved) {
                return Some(SsrfClass::Local);
            }
        }
        if ssrf_base_ident_re().is_match(ident) {
            return Some(SsrfClass::Downgrade);
        }
    }
    if !exprs.is_empty()
        && exprs
            .iter()
            .all(|e| is_config_derived_call(e) || config_root_re().is_match(e))
    {
        return Some(SsrfClass::Config);
    }
    None
}

fn scheme_host_slash_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^https?://[^${\s/?#]+[/?#]").unwrap())
}

fn scheme_authority_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^https?://[^/]+").unwrap())
}

fn ident_only_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z_$][\w$]*$").unwrap())
}

fn has_fixed_authority(line: &str, lines: &[&str], from_line: usize) -> bool {
    static TICK_RE: OnceLock<Regex> = OnceLock::new();
    let tick_re = TICK_RE.get_or_init(|| Regex::new(r"`([^`]*)`").unwrap());
    let Some(caps) = tick_re.captures(line) else {
        return false;
    };
    let tpl = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let Some(first) = tpl.find("${") else {
        return false;
    };
    // Case 1: literal scheme://host/ prefix before the first interpolation.
    let prefix_end_char = tpl[..first].chars().count() + 2;
    let prefix: String = tpl.chars().take(prefix_end_char).collect();
    if scheme_host_slash_re().is_match(&prefix) {
        return true;
    }
    // Case 2: ${IDENT} bound to a URL literal, followed by authority terminator.
    if first != 0 {
        return false;
    }
    let Some(close) = tpl.find('}') else {
        return false;
    };
    let ident = tpl[2..close].trim();
    if !ident_only_re().is_match(ident) {
        return false;
    }
    let Some(resolved) = resolve_string_binding_in_file(lines, ident, from_line) else {
        return false;
    };
    if !scheme_authority_re().is_match(&resolved) {
        return false;
    }
    let after = tpl[close + 1..].chars().next();
    resolved.ends_with('/') || matches!(after, Some('/') | Some('?') | Some('#') | None)
}

// ---------------------------------------------------------------------------
// Command injection safe shapes
// ---------------------------------------------------------------------------

fn is_safe_call_tail(tail: &str) -> bool {
    let trimmed = tail.trim();
    if trimmed.is_empty() {
        return true;
    }
    static MATCH_RE: OnceLock<Regex> = OnceLock::new();
    let match_re = MATCH_RE.get_or_init(|| Regex::new(r"^\s*,\s*\{([^}]*)\}\s*$").unwrap());
    let Some(caps) = match_re.captures(trimmed) else {
        return false;
    };
    if trimmed.contains("...")
        || trimmed.contains('[')
        || trimmed.contains('\\')
        || trimmed.contains("${")
    {
        return false;
    }
    static SHELL_ENV_RE: OnceLock<Regex> = OnceLock::new();
    let shell_env = SHELL_ENV_RE.get_or_init(|| Regex::new(r"(?i)\b(?:shell|env)\b").unwrap());
    if shell_env.is_match(trimmed) {
        return false;
    }
    let inner = caps.get(1).map(|m| m.as_str()).unwrap_or("").trim();
    if inner.is_empty() {
        return true;
    }
    static KEY_RE: OnceLock<Regex> = OnceLock::new();
    let key_re =
        KEY_RE.get_or_init(|| Regex::new(r#"^[a-zA-Z_$][\w$]*$|^'[^']*'$|^"[^"]*"$"#).unwrap());
    static STR_RE: OnceLock<Regex> = OnceLock::new();
    let str_re = STR_RE.get_or_init(|| Regex::new(r#"^'[^']*'$|^"[^"]*"$"#).unwrap());
    static NUM_RE: OnceLock<Regex> = OnceLock::new();
    let num_re = NUM_RE.get_or_init(|| Regex::new(r"^-?\d+(?:\.\d+)?$").unwrap());
    static BOOL_RE: OnceLock<Regex> = OnceLock::new();
    let bool_re = BOOL_RE.get_or_init(|| Regex::new(r"^(?:true|false)$").unwrap());
    static NULL_RE: OnceLock<Regex> = OnceLock::new();
    let null_re = NULL_RE.get_or_init(|| Regex::new(r"^(?:null|undefined)$").unwrap());

    for entry in inner.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let Some(colon) = entry.find(':') else {
            return false;
        };
        let key = entry[..colon].trim();
        let val = entry[colon + 1..].trim();
        if !key_re.is_match(key) {
            return false;
        }
        if shell_env.is_match(key) {
            return false;
        }
        if !(str_re.is_match(val)
            || num_re.is_match(val)
            || bool_re.is_match(val)
            || null_re.is_match(val))
        {
            return false;
        }
    }
    true
}

fn boundary_preceding_ok(line: &str, start: usize) -> bool {
    if start == 0 {
        return true;
    }
    let prev = line[..start].chars().next_back().unwrap_or('\0');
    !(prev.is_ascii_alphanumeric() || prev == '_' || prev == '$')
}

fn classify_command_injection(line: &str) -> Option<&'static str> {
    static SINK_RE: OnceLock<Regex> = OnceLock::new();
    let sink_re = SINK_RE
        .get_or_init(|| Regex::new(r"(?:exec|execSync|spawnSync)\s*(?:\?\.)?\s*\(").unwrap());
    if sink_re.find_iter(line).count() > 1 {
        return None;
    }
    let cases: [(&str, &'static str); 3] = [
        (
            r#"(?:exec|execSync|spawnSync)\s*\(\s*`which\s+\$\{\s*['"][a-zA-Z0-9_.-]+['"]\s*\}`([^;)]*)\)"#,
            "which",
        ),
        (
            r#"(?:exec|execSync|spawnSync)\s*\(\s*`taskkill\s+[^`$]*/(?:PID|pid)\s+\$\{(?:process\.pid|-?\d+)\}[^`$]*`([^;)]*)\)"#,
            "taskkill",
        ),
        (
            r#"(?:exec|execSync|spawnSync)\s*\(\s*`ps\s+[^`$]*(?:-p|--pid)\s+\$\{(?:process\.pid|-?\d+)\}[^`$]*`([^;)]*)\)"#,
            "ps",
        ),
    ];
    // The open pattern allows spaces between the verb and the rest (template literal).
    let open_re = Regex::new(
        r#"(?:exec|execSync|spawnSync)\s*\(\s*`(?:open|xdg-open|start "")\s+[^`]*`([^;)]*)\)"#,
    )
    .unwrap();
    let open_caps = open_re.captures_iter(line).find_map(|caps| {
        let full = caps.get(0).unwrap();
        if !boundary_preceding_ok(line, full.start()) {
            return None;
        }
        let tail = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if is_safe_call_tail(tail) {
            Some(())
        } else {
            None
        }
    });
    if open_caps.is_some() {
        return Some("open");
    }
    for (pattern, name) in cases.iter() {
        let re = Regex::new(pattern).unwrap();
        for caps in re.captures_iter(line) {
            let full = caps.get(0).unwrap();
            if !boundary_preceding_ok(line, full.start()) {
                continue;
            }
            let tail = caps.get(1).map(|m| m.as_str()).unwrap_or("");
            if is_safe_call_tail(tail) {
                return Some(name);
            }
        }
    }
    None
}

fn is_php_backtick_in_string(content: &str, target_line: usize, target_col_utf16: usize) -> bool {
    // Compute UTF-16 offset of (target_line, target_col) in content.
    let mut line = 0usize;
    let mut col = 0usize;
    let mut target_offset: Option<usize> = None; // char index in Vec<char>
    let chars: Vec<char> = content.chars().collect();
    for (idx, ch) in chars.iter().enumerate() {
        if line == target_line && col >= target_col_utf16 {
            target_offset = Some(idx);
            break;
        }
        if *ch == '\n' {
            line += 1;
            col = 0;
        } else {
            col += ch.len_utf16();
        }
    }
    let Some(target) = target_offset else {
        return false;
    };
    let mut in_string: Option<char> = None;
    let mut in_backtick = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut i = 0usize;
    while i < target {
        let ch = chars[i];
        let next = chars.get(i + 1).copied().unwrap_or('\0');
        if in_line_comment {
            if ch == '\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if in_block_comment {
            if ch == '*' && next == '/' {
                in_block_comment = false;
                i += 1;
            }
            i += 1;
            continue;
        }
        if let Some(q) = in_string {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == q {
                in_string = None;
            }
            i += 1;
            continue;
        }
        if in_backtick {
            if ch == '\\' {
                i += 2;
                continue;
            }
            if ch == '`' {
                in_backtick = false;
            }
            i += 1;
            continue;
        }
        if ch == '/' && next == '/' {
            in_line_comment = true;
            i += 1;
            i += 1;
            continue;
        }
        if ch == '#' {
            in_line_comment = true;
            i += 1;
            continue;
        }
        if ch == '/' && next == '*' {
            in_block_comment = true;
            i += 2;
            continue;
        }
        if ch == '\'' || ch == '"' {
            in_string = Some(ch);
            i += 1;
            continue;
        }
        if ch == '`' {
            in_backtick = true;
            i += 1;
            continue;
        }
        i += 1;
    }
    in_string.is_some()
}

fn downgrade_severity(s: &str) -> &'static str {
    match s {
        "critical" => "high",
        "high" => "medium",
        "medium" => "low",
        _ => "low",
    }
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "critical" => 4,
        "high" => 3,
        "medium" => 2,
        _ => 1,
    }
}

// ---------------------------------------------------------------------------
// Scanner
// ---------------------------------------------------------------------------

fn resolve_rules(rule_names: &[String]) -> Vec<&'static SecurityRule> {
    if rule_names.iter().any(|name| name == "all") {
        return rules().iter().collect();
    }
    let mut result: Vec<&'static SecurityRule> = Vec::new();
    let mut seen: HashSet<&'static str> = HashSet::new();
    for name in rule_names {
        for rule in rules().iter().filter(|r| r.key == name) {
            if seen.insert(rule.id) {
                result.push(rule);
            }
        }
    }
    result
}

fn next_char_boundary(line: &str, start: usize) -> usize {
    line[start..]
        .chars()
        .next()
        .map(|ch| start + ch.len_utf8())
        .unwrap_or(start + 1)
}

fn find_first_match(
    rule_key: &str,
    pattern_idx: usize,
    line: &str,
    regex: &Regex,
) -> Option<(usize, usize)> {
    if rule_key == "xss" && pattern_idx == 0 {
        // TS: /\.innerHTML\s*=\s*(?!['"]<\/?(?:div|span|p|br)\s*\/?>['"])/g
        static SAFE_TAG_RE: OnceLock<Regex> = OnceLock::new();
        let safe_tag = SAFE_TAG_RE
            .get_or_init(|| Regex::new(r#"^['"]</?(?:div|span|p|br)\s*/?>['"]"#).unwrap());
        let mut from = 0usize;
        while from <= line.len() {
            let m = regex.find_at(line, from)?;
            let tail = &line[m.end()..];
            if safe_tag.is_match(tail) {
                from = next_char_boundary(line, m.start());
                continue;
            }
            return Some((m.start(), m.end()));
        }
        return None;
    }
    if rule_key == "xss" && pattern_idx == 4 {
        // TS: /<\?=\s*\$(?!_SERVER\['REQUEST_METHOD)/g
        let mut from = 0usize;
        while from <= line.len() {
            let m = regex.find_at(line, from)?;
            let tail = &line[m.end()..];
            if tail.starts_with("_SERVER['REQUEST_METHOD") {
                from = next_char_boundary(line, m.start());
                continue;
            }
            return Some((m.start(), m.end()));
        }
        return None;
    }
    regex.find(line).map(|m| (m.start(), m.end()))
}

fn truncate_utf16(s: &str, max: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    if units.len() <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut count = 0usize;
    for ch in s.chars() {
        let len = ch.len_utf16();
        if count + len > max {
            break;
        }
        out.push(ch);
        count += len;
    }
    out.push_str("...");
    out
}

fn has_interpolation_template(line: &str, is_py_fstring: bool) -> bool {
    line.contains("${") || is_py_fstring
}

fn line_matches_fstring(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"f["']"#).unwrap())
        .is_match(line)
}

fn line_matches_sha_or_md5(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)sha1?|md5").unwrap())
        .is_match(line)
}

fn line_matches_inner_html(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\.innerHTML\s*=").unwrap())
        .is_match(line)
}

fn line_matches_path_join(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"path\.(?:join|resolve)").unwrap())
        .is_match(line)
}

fn line_matches_placeholder_params(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\$\d+|\?").unwrap())
        .is_match(line)
}

fn line_contains_php_shell_sink(line: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:exec|system|passthru|shell_exec|popen|proc_open)\s*\(\s*(\$[a-zA-Z_]\w*)")
            .unwrap()
    })
    .is_match(line)
}

fn php_shell_sink_var(line: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?:exec|system|passthru|shell_exec|popen|proc_open)\s*\(\s*(\$[a-zA-Z_]\w*)")
            .unwrap()
    });
    re.captures(line)
        .and_then(|caps| caps.get(1).map(|m| m.as_str().to_string()))
}

fn host_literal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)https?://([A-Za-z0-9_.-]+)").unwrap())
}

/// Scan indexed files for security findings.
///
/// Returns `Err("[object Object]")` when the caller passed rules that resolved
/// to nothing — matching TS `String(result.error)` on a validation error.
pub fn scan_security(
    store: &Store,
    project_root: &Path,
    rule_names: &[String],
    severity_threshold: Option<&str>,
    include_low_confidence: bool,
) -> Result<SecurityScanResult, String> {
    let active_rules = resolve_rules(rule_names);
    if active_rules.is_empty() {
        return Err("[object Object]".to_string());
    }

    let threshold_rank = severity_rank(severity_threshold.unwrap_or("low"));
    let conn = store.connection();

    let files: Vec<(String, Option<String>)> = {
        let mut stmt = conn
            .prepare("SELECT path, language FROM files WHERE status = 'ok' OR status IS NULL")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.filter_map(|r| r.ok()).collect()
    };

    let mut findings: Vec<SecurityFinding> = Vec::new();
    let mut scanned = 0usize;

    static TEST_PATH_RE: OnceLock<Regex> = OnceLock::new();
    let test_path_re = TEST_PATH_RE
        .get_or_init(|| Regex::new(r"(?i)\.(?:test|spec)\.|__tests__|/tests?/").unwrap());
    let strip_language = |lang: &str| {
        matches!(
            lang,
            "typescript"
                | "javascript"
                | "java"
                | "kotlin"
                | "scala"
                | "csharp"
                | "go"
                | "rust"
                | "swift"
                | "php"
        )
    };

    for (file_path, language_opt) in &files {
        if test_path_re.is_match(file_path) {
            continue;
        }
        let abs_path = project_root.join(file_path);
        let Ok(bytes) = fs::read(&abs_path) else {
            continue;
        };
        if bytes.len() > 512 * 1024 {
            continue;
        }
        let content = String::from_utf8_lossy(&bytes).into_owned();
        scanned += 1;

        let raw_lines: Vec<&str> = content.split('\n').collect();
        let language = language_opt.as_deref().unwrap_or("");
        let stripped;
        let lines: Vec<&str> = if strip_language(language) {
            stripped = strip_comments_keep_strings(&content);
            stripped.split('\n').collect()
        } else {
            raw_lines.clone()
        };

        for rule in &active_rules {
            if severity_rank(rule.severity) < threshold_rank {
                continue;
            }
            for (pattern_idx, pattern) in rule.patterns.iter().enumerate() {
                if !pattern.languages.contains(language) {
                    continue;
                }
                for (line_idx, line) in lines.iter().enumerate() {
                    if line.trim().is_empty() {
                        continue;
                    }
                    let Some((match_start, match_end)) =
                        find_first_match(rule.key, pattern_idx, line, &pattern.regex)
                    else {
                        continue;
                    };
                    let mut active_match = Some((match_start, match_end));

                    if rule.key == "command_injection" && language == "php" && pattern.has_backtick
                    {
                        let mut current = active_match;
                        while let Some((s, e)) = current {
                            let col = line[..s].encode_utf16().count();
                            if !is_php_backtick_in_string(&content, line_idx, col) {
                                active_match = Some((s, e));
                                break;
                            }
                            let next_from = e.max(s + 1);
                            current = if next_from >= line.len() {
                                None
                            } else {
                                pattern
                                    .regex
                                    .find_at(line, next_from)
                                    .map(|m| (m.start(), m.end()))
                            };
                        }
                        if current.is_none() {
                            continue;
                        }
                    }
                    let Some((match_start, _match_end)) = active_match else {
                        continue;
                    };
                    let column = line[..match_start].encode_utf16().count() + 1;

                    let snippet = raw_lines
                        .get(line_idx)
                        .copied()
                        .unwrap_or(line)
                        .trim()
                        .to_string();

                    let ctx_start = line_idx.saturating_sub(2);
                    let ctx_end = (line_idx + 3).min(lines.len());
                    let context_window = lines[ctx_start..ctx_end].join("\n");

                    let mut is_false_positive = rule
                        .false_positive_filters
                        .iter()
                        .any(|fp| fp.is_match(&context_window) || fp.is_match(file_path));
                    if !is_false_positive && rule.key == "command_injection" && language == "php" {
                        if let Some(var) = php_shell_sink_var(line) {
                            if has_php_escaped_shell_assignment(&lines, line_idx, &var) {
                                is_false_positive = true;
                            }
                        }
                    }
                    if is_false_positive {
                        continue;
                    }

                    let mut interpolation_source: Option<String> = None;
                    let is_py_fstring = language == "python" && line_matches_fstring(line);
                    let uses_template = has_interpolation_template(line, is_py_fstring);

                    if uses_template
                        && matches!(
                            rule.key,
                            "sql_injection" | "path_traversal" | "command_injection" | "ssrf"
                        )
                    {
                        let exprs = if is_py_fstring {
                            extract_python_fstring_exprs(line)
                        } else {
                            extract_interpolated_exprs(line)
                        };
                        if !exprs.is_empty()
                            && exprs.iter().all(|e| has_guard_above(&lines, line_idx, e))
                        {
                            continue;
                        }
                    }

                    if uses_template
                        && matches!(rule.key, "command_injection" | "sql_injection" | "ssrf")
                    {
                        let class = if is_py_fstring {
                            classify_python_interpolation(line, &lines, line_idx)
                        } else {
                            classify_interpolation(line, &lines, line_idx)
                        };
                        if class {
                            continue;
                        }
                        interpolation_source = Some("non_constant".to_string());
                    }

                    if rule.key == "ssrf" && uses_template {
                        if let Some(resolved) = build_resolved_url(line, &lines, line_idx) {
                            if let Some(host) = extract_host_from_url(&resolved) {
                                if ssrf_host_safelist().contains(&host.as_str()) {
                                    continue;
                                }
                            }
                        }
                        if let Some(caps) = host_literal_re().captures(line) {
                            let host = caps
                                .get(1)
                                .map(|m| m.as_str().to_lowercase())
                                .unwrap_or_default();
                            if ssrf_host_safelist().contains(&host.as_str()) {
                                continue;
                            }
                        }
                    }

                    let mut evidence: Option<String> = None;
                    if rule.key == "insecure_crypto" && line_matches_sha_or_md5(line) {
                        match is_weak_hash_security_context(file_path, &context_window) {
                            Some(ev) => evidence = Some(ev.to_string()),
                            None => continue,
                        }
                    }

                    let mut severity: &'static str = rule.severity;
                    let mut confidence: &'static str = "high";
                    let mut fix_override: Option<&'static str> = None;

                    if rule.key == "xss"
                        && line_matches_inner_html(line)
                        && classify_inner_html_assignment(line, &lines, line_idx)
                    {
                        continue;
                    }

                    if rule.key == "sql_injection" && uses_template {
                        let exprs = if is_py_fstring {
                            extract_python_fstring_exprs(line)
                        } else {
                            extract_interpolated_exprs(line)
                        };
                        if !exprs.is_empty()
                            && exprs
                                .iter()
                                .all(|e| is_local_loop_variable(&lines, line_idx, e))
                        {
                            confidence = "low";
                            if evidence.is_none() {
                                evidence =
                                    Some("value iterated from a locally derived array".to_string());
                            }
                        } else if !exprs.is_empty()
                            && line_matches_placeholder_params(line)
                            && exprs.iter().all(|e| {
                                is_compile_time_constant(e, &lines, line_idx)
                                    || is_qualified_table_binding(&lines, e, line_idx)
                            })
                        {
                            confidence = "low";
                            if evidence.is_none() {
                                evidence = Some(
                                    "table identifier resolved via qualified_table helper with parameterized query"
                                        .to_string(),
                                );
                            }
                        }
                    }

                    if rule.key == "path_traversal" && line_matches_path_join(line) {
                        // TS classifyPathResolve never returns {drop:true}.
                        if let Some(true) = classify_path_resolve(line) {
                            severity = "low";
                            confidence = "low";
                            if evidence.is_none() {
                                evidence = Some(
                                    "path.resolve anchored to known root directory".to_string(),
                                );
                            }
                        }
                    }

                    if rule.key == "path_traversal"
                        && language == "python"
                        && is_python_proc_self_pid_open(
                            &extract_call_text(line, match_start),
                            &lines,
                        )
                    {
                        severity = "low";
                        confidence = "low";
                        if evidence.is_none() {
                            evidence = Some(
                                "path built from os.getpid()/os.getppid(), not attacker-controlled"
                                    .to_string(),
                            );
                        }
                    }

                    if rule.key == "ssrf" && uses_template {
                        match classify_ssrf_template(line, &lines, line_idx) {
                            Some(SsrfClass::Local) | Some(SsrfClass::FixedAuthority) => continue,
                            Some(SsrfClass::Config) => {
                                confidence = "low";
                                if evidence.is_none() {
                                    evidence = Some(
                                        "request URL built from operator configuration".to_string(),
                                    );
                                }
                            }
                            Some(SsrfClass::Downgrade) => {
                                severity = downgrade_severity(severity);
                                confidence = "low";
                                if evidence.is_none() {
                                    evidence = Some(
                                        "fetch base bound to a localhost-shaped identifier"
                                            .to_string(),
                                    );
                                }
                            }
                            None => {}
                        }
                    }

                    if rule.key == "command_injection" && pattern.has_backtick {
                        match classify_command_injection(line) {
                            Some("open") => {
                                severity = "medium";
                                confidence = "medium";
                                fix_override = Some(
                                    "GUI file-open with a path our process produced; ensure the path is not attacker-controlled.",
                                );
                            }
                            Some("which") => {
                                severity = "low";
                                confidence = "low";
                                fix_override = Some(
                                    "`which X` only looks up a binary by name and does not execute it; prefer a hardcoded allowlist of valid command names.",
                                );
                            }
                            Some("taskkill") => {
                                severity = "low";
                                confidence = "low";
                                fix_override = Some(
                                    "`taskkill /PID X` argument bound to a known numeric PID; verify the source of the PID.",
                                );
                            }
                            Some("ps") => {
                                severity = "low";
                                confidence = "low";
                                fix_override = Some(
                                    "`ps -p X` argument bound to a known numeric PID; verify the source of the PID.",
                                );
                            }
                            _ => {}
                        }
                    }

                    if rule.key == "command_injection" && language == "php" {
                        fix_override = Some(
                            "Escape shell arguments with escapeshellarg()/escapeshellcmd(), or avoid the shell entirely.",
                        );
                    }

                    if (severity == "critical" || severity == "high") && confidence == "low" {
                        severity = downgrade_severity(severity);
                        if evidence.is_none() {
                            evidence = Some("weak".to_string());
                        }
                    }

                    if severity_rank(severity) < threshold_rank {
                        continue;
                    }

                    findings.push(SecurityFinding {
                        rule_id: rule.id.to_string(),
                        rule_name: rule.name.to_string(),
                        severity: severity.to_string(),
                        file: file_path.clone(),
                        line: line_idx + 1,
                        column,
                        snippet: truncate_utf16(&snippet, 200),
                        fix: fix_override.unwrap_or(rule.fix).to_string(),
                        confidence: confidence.to_string(),
                        interpolation_source,
                        evidence,
                    });
                }
            }
        }
    }

    let mut suppressed_low = 0usize;
    let mut reported = findings;
    if !include_low_confidence {
        let before = reported.len();
        reported.retain(|f| f.confidence != "low");
        suppressed_low = before - reported.len();
    }

    reported.sort_by_key(|finding| std::cmp::Reverse(severity_rank(&finding.severity)));

    let mut summary = SeveritySummary::default();
    for finding in &reported {
        summary.increment(&finding.severity);
    }

    Ok(SecurityScanResult {
        files_scanned: scanned,
        findings: reported,
        summary,
        suppressed_low_confidence: suppressed_low,
    })
}

// Keep the unused helpers referenced so they are not flagged as dead code if we
// later add tests for them.
#[allow(dead_code)]
fn _unused_helpers() {
    let _ = line_matches_placeholder_params("");
    let _ = line_contains_php_shell_sink("");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_but_preserves_strings_and_lines() {
        let src = "const a = 'x'; // TODO\n/* block */\nconst b = /foo\\/bar/;\n";
        let stripped = strip_comments_keep_strings(src);
        let lines: Vec<&str> = stripped.split('\n').collect();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains("'x'"));
        assert!(!lines[0].contains("TODO"));
        assert!(lines[2].contains("/foo\\/bar/"));
    }

    #[test]
    fn classify_safe_concat_and_inner_html() {
        assert!(classify_inner_html_assignment("el.innerHTML = '';", &[], 0));
        assert!(classify_inner_html_assignment(
            "el.innerHTML = '<b>' + esc(x) + '</b>';",
            &[],
            0
        ));
        assert!(!classify_inner_html_assignment(
            "el.innerHTML = '<b>' + x + '</b>';",
            &[],
            0
        ));
    }

    #[test]
    fn resolves_local_and_module_constants() {
        let lines = [
            "const API = 'http://localhost:3000';",
            "function f(x) {",
            "  const id = 'abc';",
            "  run(`/tmp/${id}`);",
            "}",
        ];
        assert_eq!(
            resolve_string_binding_in_file(&lines[2..], "id", 2),
            Some("abc".to_string())
        );
        assert_eq!(
            resolve_string_binding_in_file(&lines, "API", 4),
            Some("http://localhost:3000".to_string())
        );
    }
}
