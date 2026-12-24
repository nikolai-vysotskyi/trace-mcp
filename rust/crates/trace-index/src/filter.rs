// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Index filter parity with the TS `collectFiles()` stack.
//!
//! Mirrors `src/utils/ignore-patterns.ts`, `src/utils/gitignore.ts`,
//! `src/utils/traceignore.ts`, `src/indexer/file-collector.ts` and the
//! include matcher in `src/indexer/pipeline.ts`:
//! - project `include` / `exclude` globs (brace expansion, `**`, `*`, `?`,
//!   rooted workspace re-anchoring and the deep rooted-pattern fallback),
//! - `ignore.directories` + traceignore skip dirs (segment-level skip),
//! - root `.traceignore` rules plus `ignore.patterns` (last matching rule
//!   wins; skip dirs are checked before rules and cannot be negated),
//! - root `.gitignore` only (`ignore.gitignore`), parsed with the same
//!   gitignore syntax and last-rule-wins precedence.
//!
//! Declared multi-root children (`config.children`) stay indexable even when
//! the container root's `.gitignore` ignores the nested checkout directory
//! (the children are separate projects in the container's index, and dropping
//! them would regress multi-root projects such as `thewed`). Only rules that
//! match the child root or an ancestor directory are exempt for that child;
//! other root `.gitignore` rules (for example `secrets/` or `*.pem`) still
//! apply inside it.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use regex::Regex;

/// Built-in directories skipped by `TraceignoreMatcher` in TS.
pub const TRACEIGNORE_SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "dist",
    "build",
    ".next",
    "__pycache__",
    ".venv",
    "vendor",
    ".trace-mcp",
    "coverage",
    ".turbo",
    ".claude",
    ".cursor",
    ".windsurf",
    ".codeium",
    ".aider",
    ".copilot",
    ".amp",
    ".factory",
    ".junie",
    ".codex",
];

/// Raw configuration for [`PathFilter::new`]. Built by the daemon / CLI from
/// the merged trace config.
#[derive(Debug, Clone, Default)]
pub struct PathFilterConfig {
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub ignore_directories: Vec<String>,
    pub ignore_patterns: Vec<String>,
    pub ignore_gitignore: bool,
    /// Declared multi-root children (absolute or root-relative paths).
    pub children: Vec<String>,
    /// Registered descendant roots under this project (TS
    /// `descendantExcludeGlobs`): their subtrees belong to the child project.
    /// Callers omit declared multi-root children from this list so they stay
    /// indexable.
    pub descendant_exclude: Vec<String>,
}

#[derive(Debug, Clone)]
struct IgnoreRule {
    pattern: Regex,
    negated: bool,
}

#[derive(Debug, Clone, Default)]
struct GlobMatcher {
    regexes: Vec<Regex>,
}

impl GlobMatcher {
    fn new(patterns: &[String]) -> Self {
        let mut regexes = Vec::new();
        for pattern in patterns {
            for expanded in expand_braces(pattern) {
                if let Ok(compiled) = Regex::new(&glob_to_regex(&expanded)) {
                    regexes.push(compiled);
                }
            }
        }
        Self { regexes }
    }

    fn is_match(&self, path: &str) -> bool {
        self.regexes.iter().any(|regex| regex.is_match(path))
    }

    fn is_empty(&self) -> bool {
        self.regexes.is_empty()
    }
}

/// Compiled index filter. Built once per walk/preflight and reused for every
/// path (no per-file rule parsing or stats).
#[derive(Debug, Clone)]
pub struct PathFilter {
    skip_dirs: HashSet<String>,
    traceignore: Vec<IgnoreRule>,
    traceignore_has_negation: bool,
    gitignore: Vec<IgnoreRule>,
    gitignore_has_negation: bool,
    exclude_positives: GlobMatcher,
    exclude_negatives: GlobMatcher,
    include_positives: GlobMatcher,
    include_negatives: GlobMatcher,
    include_rooted: GlobMatcher,
    include_workspace: GlobMatcher,
    include_deep: GlobMatcher,
    /// Rooted include patterns as written (for the "could this directory
    /// hide a rooted match?" pruning guard).
    rooted_patterns: Vec<String>,
    /// True when `include` was empty in config (Rust configs omit it by
    /// default): historical behavior indexes every eligible file.
    include_unrestricted: bool,
    /// Descendant-project excludes (not applied to declared workspaces).
    descendant_excludes: GlobMatcher,
    workspaces: Vec<String>,
}

impl Default for PathFilter {
    fn default() -> Self {
        Self {
            skip_dirs: HashSet::new(),
            traceignore: Vec::new(),
            traceignore_has_negation: false,
            gitignore: Vec::new(),
            gitignore_has_negation: false,
            exclude_positives: GlobMatcher::default(),
            exclude_negatives: GlobMatcher::default(),
            include_positives: GlobMatcher::default(),
            include_negatives: GlobMatcher::default(),
            include_rooted: GlobMatcher::default(),
            include_workspace: GlobMatcher::default(),
            include_deep: GlobMatcher::default(),
            rooted_patterns: Vec::new(),
            include_unrestricted: true,
            descendant_excludes: GlobMatcher::default(),
            workspaces: Vec::new(),
        }
    }
}

impl PathFilter {
    /// Build the filter for `root` from `config`, reading root `.gitignore`
    /// and `.traceignore` once.
    pub fn new(root: &Path, config: &PathFilterConfig) -> Self {
        let mut skip_dirs: HashSet<String> = TRACEIGNORE_SKIP_DIRS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        // TS `TraceignoreMatcher` adds configured directory names verbatim to
        // its skip set (no trimming/normalization).
        for dir in &config.ignore_directories {
            skip_dirs.insert(dir.clone());
        }

        let mut traceignore = Vec::new();
        if let Ok(content) = fs::read_to_string(root.join(".traceignore")) {
            load_ignore_rules(&content, &mut traceignore);
        }
        for line in &config.ignore_patterns {
            if let Some(rule) = parse_ignore_rule(line) {
                traceignore.push(rule);
            }
        }
        let traceignore_has_negation = traceignore.iter().any(|rule| rule.negated);

        let mut gitignore = Vec::new();
        if config.ignore_gitignore {
            if let Ok(content) = fs::read_to_string(root.join(".gitignore")) {
                load_ignore_rules(&content, &mut gitignore);
            }
        }
        let gitignore_has_negation = gitignore.iter().any(|rule| rule.negated);

        let mut exclude_pos = Vec::new();
        let mut exclude_neg = Vec::new();
        for pattern in &config.exclude {
            if let Some(rest) = pattern.strip_prefix('!') {
                exclude_neg.push(rest.to_string());
            } else {
                exclude_pos.push(pattern.clone());
            }
        }

        let is_include_negative =
            |pattern: &str| pattern.starts_with('!') && !pattern.starts_with("!(");
        let mut include_pos = Vec::new();
        let mut include_neg = Vec::new();
        for pattern in &config.include {
            if is_include_negative(pattern) {
                include_neg.push(pattern[1..].to_string());
            } else {
                include_pos.push(pattern.clone());
            }
        }

        let mut rooted = Vec::new();
        let mut deep = Vec::new();
        for pattern in &include_pos {
            if pattern.starts_with("**/") {
                continue;
            }
            let clean = pattern.trim_start_matches("./").trim_start_matches('/');
            if clean.is_empty() {
                continue;
            }
            rooted.push(clean.to_string());
            deep.push(format!("**/{clean}"));
        }

        let workspaces = workspace_rel_paths(root, &config.children);

        let mut workspace_include = Vec::new();
        for ws in &workspaces {
            for pattern in &rooted {
                workspace_include.push(format!("{ws}/{pattern}"));
            }
        }

        Self {
            skip_dirs,
            traceignore,
            traceignore_has_negation,
            gitignore,
            gitignore_has_negation,
            exclude_positives: GlobMatcher::new(&exclude_pos),
            exclude_negatives: GlobMatcher::new(&exclude_neg),
            include_positives: GlobMatcher::new(&include_pos),
            include_negatives: GlobMatcher::new(&include_neg),
            include_rooted: GlobMatcher::new(&rooted),
            include_workspace: GlobMatcher::new(&workspace_include),
            include_deep: GlobMatcher::new(&deep),
            rooted_patterns: rooted,
            include_unrestricted: config.include.is_empty(),
            descendant_excludes: GlobMatcher::new(&config.descendant_exclude),
            workspaces,
        }
    }

    /// Whether rooted include patterns exist (so the deep fallback could run).
    pub fn has_rooted_include(&self) -> bool {
        !self.include_rooted.is_empty()
    }

    /// Whether `rel` is the root of (or inside) a declared multi-root child.
    pub fn is_workspace_path(&self, rel: &str) -> bool {
        self.workspace_containing(rel).is_some()
    }

    /// Relative path of the declared multi-root child containing `rel`, if any.
    fn workspace_containing(&self, rel: &str) -> Option<&str> {
        self.workspaces
            .iter()
            .find(|ws| {
                rel == ws.as_str()
                    || rel
                        .strip_prefix(ws.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .map(String::as_str)
    }

    /// Whether `rel` is a directory ancestor of a declared child (e.g. root
    /// `.gitignore` ignores `/top100/` while a child lives at
    /// `top100/child`). Pruning the ancestor would hide the child, so the
    /// walker descends and lets rule matching decide per file instead.
    fn is_workspace_ancestor(&self, rel: &str) -> bool {
        !rel.is_empty()
            && self
                .workspaces
                .iter()
                .any(|ws| ws.strip_prefix(rel).is_some_and(|r| r.starts_with('/')))
    }

    fn path_has_skip_segment(&self, rel: &str) -> bool {
        rel.split('/')
            .any(|segment| self.skip_dirs.contains(segment))
    }

    /// Whether `rel` is owned by a registered descendant project rather than
    /// this root. The daemon omits declared multi-root children from
    /// `descendant_exclude` so they stay indexable, while a descendant
    /// registered inside a declared child is still excluded here.
    fn descendant_excluded(&self, rel: &str) -> bool {
        !self.descendant_excludes.is_empty() && self.descendant_excludes.is_match(rel)
    }

    /// Conservative check: could a file matching a rooted include pattern
    /// live under directory `rel`? Used to keep the post-collection
    /// `.gitignore`/`.traceignore` prune from hiding a rooted match that TS
    /// would have counted before post-filters (which decides the deep
    /// fallback). A `true` answer only costs some extra traversal.
    fn dir_may_contain_rooted_include(&self, rel: &str) -> bool {
        if self.rooted_patterns.is_empty() {
            return false;
        }
        let rel_parts: Vec<&str> = rel.split('/').filter(|part| !part.is_empty()).collect();
        for pattern in &self.rooted_patterns {
            let parts: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
            if parts.is_empty() {
                continue;
            }
            let wildcard = |part: &str| {
                part.contains('*')
                    || part.contains('?')
                    || part.contains('[')
                    || part.contains('{')
                    || part.contains('(')
            };
            let first_wild = parts.iter().position(|part| wildcard(part));
            match first_wild {
                None => {
                    // Exact path: only its directory ancestors can contain it
                    // (and the file itself is not a directory). A root-level
                    // file has no directory ancestors.
                    let dirs = &parts[..parts.len().saturating_sub(1)];
                    if dirs.is_empty() {
                        continue;
                    }
                    let common = rel_parts.len().min(dirs.len());
                    if rel_parts[..common] == dirs[..common] {
                        return true;
                    }
                }
                Some(0) => {
                    // A leading wildcard can match any top-level directory;
                    // a pattern with no slash only matches root-level files.
                    if pattern.contains('/') {
                        return true;
                    }
                }
                Some(k) => {
                    let common = rel_parts.len().min(k);
                    if rel_parts[..common] == parts[..common] {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn rules_ignored(rules: &[IgnoreRule], rel: &str) -> bool {
        let mut ignored = false;
        for rule in rules {
            if rule.pattern.is_match(rel) {
                ignored = !rule.negated;
            }
        }
        ignored
    }

    fn traceignore_ignored(&self, rel: &str) -> bool {
        Self::rules_ignored(&self.traceignore, rel)
    }

    fn gitignore_ignored(&self, rel: &str) -> bool {
        if let Some(ws) = self.workspace_containing(rel) {
            // Declared multi-root children stay exempt from container rules
            // that ignore the child root itself (or an ancestor directory,
            // which the directory-shaped rule also matches against `ws`).
            // Other root rules (`secrets/`, `*.pem`, ...) still apply.
            let mut ignored = false;
            for rule in &self.gitignore {
                if rule.pattern.is_match(ws) {
                    continue;
                }
                if rule.pattern.is_match(rel) {
                    ignored = !rule.negated;
                }
            }
            return ignored;
        }
        Self::rules_ignored(&self.gitignore, rel)
    }

    fn matches_dir_or_self(matcher: &GlobMatcher, rel: &str) -> bool {
        if matcher.is_empty() {
            return false;
        }
        if matcher.is_match(rel) {
            return true;
        }
        for (idx, _) in rel.match_indices('/') {
            if matcher.is_match(&rel[..idx]) {
                return true;
            }
        }
        false
    }

    fn exclude_matches(&self, rel: &str) -> bool {
        if self.descendant_excluded(rel) {
            return true;
        }
        if !self.exclude_negatives.is_empty() && self.exclude_negatives.is_match(rel) {
            return false;
        }
        Self::matches_dir_or_self(&self.exclude_positives, rel)
    }

    /// Whether a directory may be pruned for config exclusions. When negative
    /// exclude patterns exist a later `!` rule may re-include a descendant, so
    /// only registered descendant subtrees prune by rule (mirrors the
    /// `gitignore_has_negation` guard below).
    fn exclude_prunable(&self, rel: &str) -> bool {
        if self.descendant_excluded(rel) {
            return true;
        }
        self.exclude_negatives.is_empty() && Self::matches_dir_or_self(&self.exclude_positives, rel)
    }

    fn include_matches(&self, rel: &str, deep: bool) -> bool {
        if self.include_unrestricted {
            return true;
        }
        if self.include_negatives.is_match(rel) {
            return false;
        }
        if self.include_positives.is_match(rel) || self.include_workspace.is_match(rel) {
            return true;
        }
        if deep && self.include_deep.is_match(rel) && rel.split('/').count() <= 5 {
            return true;
        }
        false
    }

    /// True when a directory can be pruned for the deep-include root probe
    /// (TS primary fast-glob `ignore`): skip dirs + config exclude only, not
    /// post-collection `.gitignore`/`.traceignore` rules.
    pub fn should_prune_dir_for_rooted_probe(&self, rel: &str) -> bool {
        self.path_has_skip_segment(rel) || self.exclude_prunable(rel)
    }

    /// True when a directory can be pruned for every descendant. Conservative
    /// when negation rules exist: a later `!` rule could re-include a file
    /// inside an otherwise ignored directory, so only negation-free ignore
    /// files prune by rule (skip dirs always prune).
    pub fn should_prune_dir(&self, rel: &str) -> bool {
        if self.path_has_skip_segment(rel) {
            return true;
        }
        if self.exclude_prunable(rel) {
            return true;
        }
        if !self.traceignore_has_negation
            && self.traceignore_ignored(rel)
            && !self.dir_may_contain_rooted_include(rel)
        {
            return true;
        }
        if !self.is_workspace_ancestor(rel)
            && !self.gitignore_has_negation
            && self.gitignore_ignored(rel)
            && !self.dir_may_contain_rooted_include(rel)
        {
            return true;
        }
        false
    }

    /// Track whether any primary-walk entry matched a rooted include pattern
    /// or a workspace-anchored include pattern (decides whether the deep
    /// fallback runs, mirroring `collectFiles`). Post-filters (`.gitignore`,
    /// `.traceignore` patterns) are applied after the fallback decision in TS,
    /// so only exclude/skip-dir gates apply here.
    pub fn rooted_matched_before_postfilters(&self, rel: &str) -> bool {
        if self.path_has_skip_segment(rel) || self.exclude_matches(rel) {
            return false;
        }
        if self.include_negatives.is_match(rel) {
            return false;
        }
        self.include_rooted.is_match(rel) || self.include_workspace.is_match(rel)
    }

    /// Root-only variant used by `resolveDeepFallback`'s root-presence probe:
    /// TS streams only `rooted` patterns at the project root there — a
    /// workspace-anchored match must not suppress the deep fallback.
    pub fn rooted_matched_at_root_before_postfilters(&self, rel: &str) -> bool {
        if self.path_has_skip_segment(rel) || self.exclude_matches(rel) {
            return false;
        }
        if self.include_negatives.is_match(rel) {
            return false;
        }
        self.include_rooted.is_match(rel)
    }

    /// Full file eligibility. `include_deep` enables the rooted-pattern deep
    /// fallback (`**/<rooted>`, depth ≤ 5) for the second walk pass.
    pub fn allows_file_mode(&self, rel: &str, include_deep: bool) -> bool {
        if self.path_has_skip_segment(rel) {
            return false;
        }
        if self.traceignore_ignored(rel) {
            return false;
        }
        if self.exclude_matches(rel) {
            return false;
        }
        if !self.include_matches(rel, include_deep) {
            return false;
        }
        if self.gitignore_ignored(rel) {
            return false;
        }
        true
    }

    /// Stateless eligibility for incremental/dirty paths and the watcher.
    /// Deep rooted patterns are accepted when the filter has rooted include
    /// patterns; walk/preflight decide the fallback globally instead.
    pub fn allows_file(&self, rel: &str) -> bool {
        self.allows_file_mode(rel, self.has_rooted_include())
    }

    /// Eligibility with the primary include matcher only (no deep fallback).
    pub fn allows_file_direct(&self, rel: &str) -> bool {
        self.allows_file_mode(rel, false)
    }

    /// True for a path that is eligible only through the rooted-pattern deep
    /// fallback (`**/<rooted>`, depth ≤ 5). Callers must confirm no rooted
    /// pattern matched at the root before accepting it (TS
    /// `resolveDeepFallback`).
    pub fn is_deep_candidate(&self, rel: &str) -> bool {
        self.has_rooted_include()
            && !self.allows_file_mode(rel, false)
            && self.allows_file_mode(rel, true)
    }

    /// Paths under a declared child must not be dropped by the container
    /// root's `.gitignore` (see module docs).
    pub fn workspaces(&self) -> &[String] {
        &self.workspaces
    }
}

fn workspace_rel_paths(root: &Path, children: &[String]) -> Vec<String> {
    let normalized_root = trace_core::normalize_abs(root);
    let mut out = Vec::new();
    for child in children {
        let raw = Path::new(child);
        let absolute = if raw.is_absolute() {
            trace_core::normalize_abs(raw)
        } else {
            trace_core::normalize_abs(&normalized_root.join(raw))
        };
        let Ok(rel) = absolute.strip_prefix(&normalized_root) else {
            continue;
        };
        let mut rel_str = String::new();
        for component in rel.components() {
            let part = component.as_os_str().to_string_lossy();
            if part.is_empty() || part == "." {
                continue;
            }
            if !rel_str.is_empty() {
                rel_str.push('/');
            }
            rel_str.push_str(&part);
        }
        if !rel_str.is_empty() && !out.contains(&rel_str) {
            out.push(rel_str);
        }
    }
    out
}

fn load_ignore_rules(content: &str, out: &mut Vec<IgnoreRule>) {
    for line in content.split('\n') {
        if let Some(rule) = parse_ignore_rule(line) {
            out.push(rule);
        }
    }
}

/// Port of `parseIgnorePattern()` in `src/utils/ignore-patterns.ts`.
fn parse_ignore_rule(line: &str) -> Option<IgnoreRule> {
    let mut trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let negated = trimmed.starts_with('!');
    if negated {
        trimmed = &trimmed[1..];
    }
    // Remove trailing whitespace unless escaped (JS `(?<!\\)\s+$`).
    trimmed = trim_trailing_whitespace_unless_escaped(trimmed);
    if trimmed.is_empty() {
        return None;
    }
    let mut pattern = trimmed.to_string();
    if pattern.ends_with('/') {
        pattern.pop();
    }
    let anchored = pattern.contains('/');
    let chars: Vec<char> = pattern.chars().collect();
    let mut regex = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '*' {
            if chars.get(i + 1) == Some(&'*') {
                if chars.get(i + 2) == Some(&'/') {
                    regex.push_str("(?:.+/)?");
                    i += 3;
                    continue;
                }
                regex.push_str(".*");
                i += 2;
                continue;
            }
            regex.push_str("[^/]*");
        } else if ch == '?' {
            regex.push_str("[^/]");
        } else if ch == '/' {
            regex.push('/');
        } else if matches!(
            ch,
            '.' | '+' | '^' | '$' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '\\'
        ) {
            regex.push('\\');
            regex.push(ch);
        } else {
            regex.push(ch);
        }
        i += 1;
    }
    if !anchored {
        regex = format!("(?:^|.*/){regex}");
    } else {
        if regex.starts_with('/') {
            regex.remove(0);
        }
        regex = format!("^{regex}");
    }
    regex.push_str("(?:$|/.*)");
    Regex::new(&regex)
        .ok()
        .map(|pattern| IgnoreRule { pattern, negated })
}

fn trim_trailing_whitespace_unless_escaped(input: &str) -> &str {
    let trimmed_end = input.trim_end_matches(char::is_whitespace);
    if trimmed_end.len() == input.len() {
        return input;
    }
    if trimmed_end.ends_with('\\') {
        return input;
    }
    trimmed_end
}

fn expand_braces(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_string()];
    };
    let mut depth = 0usize;
    let mut close = None;
    let mut top_commas = Vec::new();
    for (idx, ch) in pattern.char_indices().skip_while(|(idx, _)| *idx < open) {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(idx);
                    break;
                }
            }
            ',' if depth == 1 => top_commas.push(idx),
            _ => {}
        }
    }
    let Some(close) = close else {
        return vec![pattern.to_string()];
    };
    if top_commas.is_empty() {
        return vec![pattern.to_string()];
    }
    let prefix = &pattern[..open];
    let suffix = &pattern[close + 1..];
    let mut out = Vec::new();
    let mut last = open + 1;
    for idx in top_commas {
        let alt = &pattern[last..idx];
        for expanded in expand_braces(&format!("{prefix}{alt}{suffix}")) {
            out.push(expanded);
        }
        last = idx + 1;
    }
    let alt = &pattern[last..close];
    for expanded in expand_braces(&format!("{prefix}{alt}{suffix}")) {
        out.push(expanded);
    }
    out
}

fn escape_regex_char(ch: char) -> String {
    if matches!(
        ch,
        '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
    ) {
        format!("\\{ch}")
    } else {
        ch.to_string()
    }
}

fn glob_to_regex(pattern: &str) -> String {
    let mut cleaned = pattern;
    if let Some(rest) = cleaned.strip_prefix("./") {
        cleaned = rest;
    }
    if let Some(rest) = cleaned.strip_prefix('/') {
        cleaned = rest;
    }
    let chars: Vec<char> = cleaned.chars().collect();
    let mut out = String::from("^");
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '/' && i + 2 < chars.len() && chars[i + 1] == '*' && chars[i + 2] == '*' {
            let trailing = i + 3 == chars.len();
            if trailing {
                out.push_str("(?:/.*)?");
                i += 3;
                continue;
            }
        }
        if ch == '*' {
            if chars.get(i + 1) == Some(&'*') {
                if chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:[^/]+/)*");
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
        } else if ch == '[' {
            if let Some(end) = chars[i + 1..].iter().position(|c| *c == ']') {
                let end = i + 1 + end;
                out.push('[');
                let mut j = i + 1;
                if j < end && (chars[j] == '!' || chars[j] == '^') {
                    out.push('^');
                    j += 1;
                }
                while j < end {
                    out.push_str(&escape_regex_char(chars[j]));
                    j += 1;
                }
                out.push(']');
                i = end + 1;
                continue;
            }
            out.push_str("\\[");
        } else if ch == '\\' {
            if let Some(next) = chars.get(i + 1) {
                out.push_str(&escape_regex_char(*next));
                i += 2;
                continue;
            }
            out.push_str("\\\\");
        } else {
            out.push_str(&escape_regex_char(ch));
        }
        i += 1;
    }
    out.push('$');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_pattern_parser_matches_ts_semantics() {
        // dir-only anchored
        let rule = parse_ignore_rule("/build/").unwrap();
        assert!(!rule.negated);
        assert!(rule.pattern.is_match("build"));
        assert!(rule.pattern.is_match("build/out.js"));
        assert!(!rule.pattern.is_match("src/build/out.js"));

        // unanchored name matches any depth
        let rule = parse_ignore_rule("node_modules").unwrap();
        assert!(rule.pattern.is_match("node_modules"));
        assert!(rule.pattern.is_match("a/b/node_modules/x.js"));

        // globstar prefix
        let rule = parse_ignore_rule("**/*.log").unwrap();
        assert!(rule.pattern.is_match("a.log"));
        assert!(rule.pattern.is_match("logs/a.log"));
        assert!(!rule.pattern.is_match("a.log.ts"));

        // negation flag
        let rule = parse_ignore_rule("!keep.ts").unwrap();
        assert!(rule.negated);
        assert!(rule.pattern.is_match("src/keep.ts"));

        // comments / empty skipped
        assert!(parse_ignore_rule("   ").is_none());
        assert!(parse_ignore_rule("# comment").is_none());
    }

    #[test]
    fn glob_matcher_expands_braces_and_globs() {
        let matcher = GlobMatcher::new(&["**/*.{ts,tsx}".to_string()]);
        assert!(matcher.is_match("a.ts"));
        assert!(matcher.is_match("src/a.tsx"));
        assert!(!matcher.is_match("src/a.js"));

        let matcher = GlobMatcher::new(&["thewed-front/app/**/*.{vue,ts}".to_string()]);
        assert!(matcher.is_match("thewed-front/app/app.vue"));
        assert!(matcher.is_match("thewed-front/app/pages/index.vue"));
        assert!(!matcher.is_match("thewed-front/components/x.vue"));
    }
}
