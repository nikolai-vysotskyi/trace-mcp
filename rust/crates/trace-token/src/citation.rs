// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Evidence citations and deterministic citation rendering.
//!
//! Citations are the provenance metadata that must survive dedupe, packing and
//! truncation: even when snippet bodies are collapsed or content is trimmed,
//! the file/line evidence attached to the snippet is retained and merged.

use std::fmt;

/// A file/line-range citation (1-based, inclusive line numbers).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Citation {
    /// Path or stable identifier of the cited source.
    pub path: String,
    /// First cited line (1-based, inclusive).
    pub start_line: u32,
    /// Last cited line (1-based, inclusive); always `>= start_line`.
    pub end_line: u32,
}

impl Citation {
    /// Creates a citation, normalizing reversed line ranges so that
    /// `end_line >= start_line`.
    pub fn new(path: impl Into<String>, start_line: u32, end_line: u32) -> Self {
        let (start_line, end_line) = if end_line < start_line {
            (end_line, start_line)
        } else {
            (start_line, end_line)
        };
        Self {
            path: path.into(),
            start_line,
            end_line,
        }
    }

    /// Creates a single-line citation.
    pub fn line(path: impl Into<String>, line: u32) -> Self {
        Self::new(path, line, line)
    }

    /// Compact textual form: `path:line` or `path:start-end`.
    pub fn render(&self) -> String {
        if self.start_line == self.end_line {
            format!("{}:{}", self.path, self.start_line)
        } else {
            format!("{}:{}-{}", self.path, self.start_line, self.end_line)
        }
    }

    /// Renders a citation list sorted by `(path, start_line, end_line)` with
    /// exact duplicates removed, joined by `, `.
    pub fn render_list(citations: &[Citation]) -> String {
        let mut sorted: Vec<&Citation> = citations.iter().collect();
        sorted.sort();
        sorted.dedup();
        let mut out = String::new();
        for (index, citation) in sorted.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            if citation.start_line == citation.end_line {
                // Avoid an extra temporary String per citation.
                out.push_str(&citation.path);
                out.push(':');
                out.push_str(&citation.start_line.to_string());
            } else {
                out.push_str(&citation.path);
                out.push(':');
                out.push_str(&citation.start_line.to_string());
                out.push('-');
                out.push_str(&citation.end_line.to_string());
            }
        }
        out
    }
}

impl fmt::Display for Citation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.start_line == self.end_line {
            write!(f, "{}:{}", self.path, self.start_line)
        } else {
            write!(f, "{}:{}-{}", self.path, self.start_line, self.end_line)
        }
    }
}

/// Sorts citations deterministically and removes exact duplicates in place.
pub fn normalize_citations(citations: &mut Vec<Citation>) {
    citations.sort();
    citations.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_single_and_range_citations() {
        assert_eq!(Citation::line("src/a.rs", 7).render(), "src/a.rs:7");
        assert_eq!(Citation::new("src/a.rs", 7, 12).render(), "src/a.rs:7-12");
        assert_eq!(Citation::new("src/a.rs", 12, 7).render(), "src/a.rs:7-12");
    }

    #[test]
    fn render_list_sorts_and_dedupes() {
        let citations = vec![
            Citation::line("b.ts", 3),
            Citation::new("a.ts", 10, 12),
            Citation::line("a.ts", 2),
            Citation::new("a.ts", 10, 12),
        ];
        assert_eq!(
            Citation::render_list(&citations),
            "a.ts:2, a.ts:10-12, b.ts:3"
        );
    }

    #[test]
    fn normalize_is_idempotent() {
        let mut citations = vec![
            Citation::line("z", 1),
            Citation::line("a", 2),
            Citation::line("a", 2),
        ];
        normalize_citations(&mut citations);
        assert_eq!(
            citations,
            vec![Citation::line("a", 2), Citation::line("z", 1)]
        );
        let once = citations.clone();
        normalize_citations(&mut citations);
        assert_eq!(citations, once);
    }

    #[test]
    fn empty_list_renders_empty() {
        assert_eq!(Citation::render_list(&[]), "");
    }
}
