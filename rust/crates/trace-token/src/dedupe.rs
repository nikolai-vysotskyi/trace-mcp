// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Exact and near-duplicate snippet collapse with citation retention.
//!
//! Snippets are normalized (Unicode lowercase alphanumeric runs separated by a
//! single space) and represented by a deterministic bottom-k MinHash sketch of
//! character 4-gram shingles hashed with FNV-1a. Bottom-k sketches use fixed
//! memory per snippet regardless of snippet length, are exact when a snippet
//! has at most `sketch_size` distinct shingles, and approximate Jaccard
//! similarity otherwise.
//!
//! Collapse is first-wins: each snippet is compared against existing
//! representatives in input order (ties broken by representative order) and
//! merged into the first representative whose sketch similarity meets the
//! configured threshold. Merged snippets never disappear silently: their
//! citations are merged onto the representative, their ids are recorded in
//! [`CollapsedSnippet::merged_ids`], and all citations are sorted and
//! deduplicated deterministically. Content tokens avoided by dropping
//! duplicate bodies are reported in [`CollapseStats::estimated_tokens_saved`].
//!
//! ## Limits
//!
//! Normalization keeps only lowercase alphanumeric runs, so whitespace, case
//! and punctuation differences are ignored. This is intended for repeated
//! search hits, but it means code snippets that differ only in operators or
//! punctuation can merge (e.g. `a < b` and `a > b`); only the first body is
//! rendered, although every citation is retained on the representative. Raise
//! [`DedupeConfig::with_similarity_milli`] or pre-filter snippets when
//! operator-level differences matter. Similar sketches are probabilistic
//! similarity, not semantic equivalence, and short texts with one changed word
//! can fall below the default 0.85 threshold.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::citation::{normalize_citations, Citation};
use crate::tokens::{estimate_tokens, FNV_OFFSET_BASIS, FNV_PRIME};

/// Default similarity threshold in per-mille (`850` = 0.85 Jaccard).
pub const DEFAULT_SIMILARITY_MILLI: u16 = 850;
/// Default bottom-k sketch size.
pub const DEFAULT_SKETCH_SIZE: usize = 128;
/// Minimum accepted sketch size.
pub const MIN_SKETCH_SIZE: usize = 1;
/// Maximum accepted sketch size (bounds per-snippet memory).
pub const MAX_SKETCH_SIZE: usize = 4_096;

const SHINGLE_CHARS: usize = 4;

/// Configuration for [`collapse_snippets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DedupeConfig {
    similarity_milli: u16,
    sketch_size: usize,
}

impl Default for DedupeConfig {
    fn default() -> Self {
        Self {
            similarity_milli: DEFAULT_SIMILARITY_MILLI,
            sketch_size: DEFAULT_SKETCH_SIZE,
        }
    }
}

impl DedupeConfig {
    /// Validates a configuration.
    ///
    /// `similarity_milli` must be in `1..=1000`; `sketch_size` must be in
    /// `1..=4096`.
    ///
    /// # Errors
    ///
    /// Returns [`DedupeError::InvalidThreshold`] or
    /// [`DedupeError::InvalidSketchSize`] for out-of-range values.
    pub fn new(similarity_milli: u16, sketch_size: usize) -> Result<Self, DedupeError> {
        if !(1..=1000).contains(&similarity_milli) {
            return Err(DedupeError::InvalidThreshold {
                milli: similarity_milli,
            });
        }
        if !(MIN_SKETCH_SIZE..=MAX_SKETCH_SIZE).contains(&sketch_size) {
            return Err(DedupeError::InvalidSketchSize { size: sketch_size });
        }
        Ok(Self {
            similarity_milli,
            sketch_size,
        })
    }

    /// Similarity threshold in per-mille (`1..=1000`).
    pub const fn similarity_milli(self) -> u16 {
        self.similarity_milli
    }

    /// Maximum number of shingle hashes retained per snippet.
    pub const fn sketch_size(self) -> usize {
        self.sketch_size
    }

    /// Returns a copy with a different similarity threshold.
    ///
    /// # Errors
    ///
    /// Validates the new threshold as in [`DedupeConfig::new`].
    pub fn with_similarity_milli(self, similarity_milli: u16) -> Result<Self, DedupeError> {
        Self::new(similarity_milli, self.sketch_size)
    }

    /// Returns a copy with a different sketch size.
    ///
    /// # Errors
    ///
    /// Validates the new sketch size as in [`DedupeConfig::new`].
    pub fn with_sketch_size(self, sketch_size: usize) -> Result<Self, DedupeError> {
        Self::new(self.similarity_milli, sketch_size)
    }
}

/// Errors produced while configuring dedupe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DedupeError {
    /// Similarity threshold outside `1..=1000` per-mille.
    InvalidThreshold {
        /// Rejected threshold.
        milli: u16,
    },
    /// Sketch size outside `1..=4096`.
    InvalidSketchSize {
        /// Rejected size.
        size: usize,
    },
}

impl fmt::Display for DedupeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidThreshold { milli } => {
                write!(f, "dedupe similarity threshold {milli} is not in 1..=1000")
            }
            Self::InvalidSketchSize { size } => {
                write!(f, "dedupe sketch size {size} is not in 1..=4096")
            }
        }
    }
}

impl std::error::Error for DedupeError {}

/// A source snippet with its evidence citations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    /// Stable identifier of this snippet occurrence.
    pub id: String,
    /// Snippet body used for similarity and token accounting.
    pub text: String,
    /// Evidence citations attached to the snippet.
    pub citations: Vec<Citation>,
}

impl Snippet {
    /// Creates a snippet without citations.
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            citations: Vec::new(),
        }
    }

    /// Adds one citation.
    pub fn with_citation(mut self, citation: Citation) -> Self {
        self.citations.push(citation);
        self
    }

    /// Adds several citations.
    pub fn with_citations(mut self, citations: impl IntoIterator<Item = Citation>) -> Self {
        self.citations.extend(citations);
        self
    }
}

/// A surviving snippet after collapse, with merged origins and citations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollapsedSnippet {
    /// Representative snippet. Its citations are the sorted, deduplicated
    /// union of all occurrences merged into it.
    pub snippet: Snippet,
    /// Ids of duplicates merged into this representative, in input order.
    pub merged_ids: Vec<String>,
    /// Total occurrences represented (`1 + merged_ids.len()`).
    pub occurrences: usize,
}

impl CollapsedSnippet {
    /// Whether at least one duplicate was merged into this snippet.
    pub fn is_merged(&self) -> bool {
        !self.merged_ids.is_empty()
    }
}

/// Aggregate statistics for one collapse pass.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CollapseStats {
    /// Input snippets examined.
    pub input_snippets: usize,
    /// Representative snippets kept.
    pub kept_snippets: usize,
    /// Input snippets merged into representatives.
    pub collapsed_snippets: usize,
    /// Citations attached to input snippets (raw count).
    pub citations_in: usize,
    /// Citations retained on representatives after sorting and deduplication.
    pub citations_out: usize,
    /// Estimated tokens of duplicate bodies removed from the pack.
    pub estimated_tokens_saved: usize,
}

/// Result of [`collapse_snippets`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollapseResult {
    /// Retained representatives in first-occurrence order.
    pub snippets: Vec<CollapsedSnippet>,
    /// Aggregate counters and estimated savings.
    pub stats: CollapseStats,
}

/// Collapses exact and near-duplicate snippets, retaining all citations.
///
/// Deterministic and independent of hash-map iteration order. Each snippet is
/// normalized and sketched in O(length) time; candidate representatives come
/// from an inverted sketch index and are checked in representative order with
/// integer Jaccard comparison. Near-duplicate bodies are dropped, but their
/// citations are merged into the representative and their ids recorded.
pub fn collapse_snippets(snippets: Vec<Snippet>, config: &DedupeConfig) -> CollapseResult {
    let threshold = u32::from(config.similarity_milli());
    let sketch_size = config.sketch_size();

    let mut representatives: Vec<CollapsedSnippet> = Vec::new();
    let mut sketches: Vec<Vec<u64>> = Vec::new();
    let mut inverted: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    let mut empty_representative: Option<usize> = None;
    let mut stats = CollapseStats::default();

    for snippet in snippets {
        stats.input_snippets += 1;
        stats.citations_in += snippet.citations.len();
        let Snippet {
            id,
            text,
            mut citations,
        } = snippet;
        let sketch = build_sketch(&text, sketch_size);

        let matched = if sketch.is_empty() {
            empty_representative
        } else {
            let mut candidates = BTreeSet::new();
            for hash in &sketch {
                if let Some(indices) = inverted.get(hash) {
                    candidates.extend(indices.iter().copied());
                }
            }
            candidates
                .into_iter()
                .find(|&index| similarity_milli(&sketches[index], &sketch) >= threshold)
        };

        if let Some(index) = matched {
            let representative = &mut representatives[index];
            representative.snippet.citations.append(&mut citations);
            representative.merged_ids.push(id);
            representative.occurrences += 1;
            stats.collapsed_snippets += 1;
            stats.estimated_tokens_saved = stats
                .estimated_tokens_saved
                .saturating_add(estimate_tokens(&text));
        } else {
            let index = representatives.len();
            if sketch.is_empty() {
                empty_representative = Some(index);
            } else {
                for hash in &sketch {
                    inverted.entry(*hash).or_default().push(index);
                }
            }
            sketches.push(sketch);
            representatives.push(CollapsedSnippet {
                snippet: Snippet {
                    id,
                    text,
                    citations,
                },
                merged_ids: Vec::new(),
                occurrences: 1,
            });
        }
    }

    for representative in &mut representatives {
        normalize_citations(&mut representative.snippet.citations);
    }

    stats.kept_snippets = representatives.len();
    stats.citations_out = representatives
        .iter()
        .map(|representative| representative.snippet.citations.len())
        .sum();

    CollapseResult {
        snippets: representatives,
        stats,
    }
}

fn build_sketch(text: &str, sketch_size: usize) -> Vec<u64> {
    let mut set: BTreeSet<u64> = BTreeSet::new();
    let mut window = [' '; SHINGLE_CHARS];
    let mut len = 0usize;
    let mut normalized_len = 0usize;

    for_each_normalized_char(text, |c| {
        normalized_len += 1;
        if len < SHINGLE_CHARS {
            window[len] = c;
            len += 1;
            if len == SHINGLE_CHARS {
                offer(&mut set, hash_window(&window), sketch_size);
            }
        } else {
            window.rotate_left(1);
            window[SHINGLE_CHARS - 1] = c;
            offer(&mut set, hash_window(&window), sketch_size);
        }
    });

    if normalized_len > 0 && normalized_len < SHINGLE_CHARS {
        offer(&mut set, hash_window(&window[..len]), sketch_size);
    }

    set.into_iter().collect()
}

fn hash_window(window: &[char]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    let mut buffer = [0u8; 4];
    for &c in window {
        let encoded = c.encode_utf8(&mut buffer);
        for &byte in encoded.as_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }
    hash
}

fn offer(set: &mut BTreeSet<u64>, hash: u64, sketch_size: usize) {
    if set.contains(&hash) {
        return;
    }
    if set.len() < sketch_size {
        set.insert(hash);
    } else if let Some(&largest) = set.last() {
        if hash < largest {
            set.insert(hash);
            set.pop_last();
        }
    }
}

fn for_each_normalized_char(text: &str, mut emit: impl FnMut(char)) {
    let mut pending_space = false;
    let mut emitted = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if pending_space && emitted {
                emit(' ');
            }
            pending_space = false;
            emitted = true;
            for lower in c.to_lowercase() {
                emit(lower);
            }
        } else {
            pending_space = true;
        }
    }
}

fn similarity_milli(left: &[u64], right: &[u64]) -> u32 {
    if left.is_empty() && right.is_empty() {
        return 1000;
    }
    if left.is_empty() || right.is_empty() {
        return 0;
    }
    let mut left_index = 0usize;
    let mut right_index = 0usize;
    let mut intersection = 0usize;
    while left_index < left.len() && right_index < right.len() {
        match left[left_index].cmp(&right[right_index]) {
            Ordering::Less => left_index += 1,
            Ordering::Greater => right_index += 1,
            Ordering::Equal => {
                intersection += 1;
                left_index += 1;
                right_index += 1;
            }
        }
    }
    let union = left.len() + right.len() - intersection;
    ((intersection as u64 * 1000) / union as u64) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> DedupeConfig {
        DedupeConfig::new(850, 128).unwrap()
    }

    #[test]
    fn config_validation_rejects_invalid_values() {
        assert_eq!(
            DedupeConfig::new(0, 128),
            Err(DedupeError::InvalidThreshold { milli: 0 })
        );
        assert_eq!(
            DedupeConfig::new(1001, 128),
            Err(DedupeError::InvalidThreshold { milli: 1001 })
        );
        assert_eq!(
            DedupeConfig::new(850, 0),
            Err(DedupeError::InvalidSketchSize { size: 0 })
        );
        assert_eq!(
            DedupeConfig::new(850, MAX_SKETCH_SIZE + 1),
            Err(DedupeError::InvalidSketchSize {
                size: MAX_SKETCH_SIZE + 1
            })
        );
        assert!(DedupeConfig::new(1, 1).is_ok());
        assert!(DedupeConfig::new(1000, MAX_SKETCH_SIZE).is_ok());
        assert_eq!(
            DedupeConfig::default().with_similarity_milli(0),
            Err(DedupeError::InvalidThreshold { milli: 0 })
        );
        assert_eq!(
            DedupeConfig::default().with_sketch_size(MAX_SKETCH_SIZE + 1),
            Err(DedupeError::InvalidSketchSize {
                size: MAX_SKETCH_SIZE + 1
            })
        );
    }

    #[test]
    fn exact_duplicates_collapse_and_keep_all_citations() {
        let snippets = vec![
            Snippet::new("a", "fn login() { validate(); }")
                .with_citation(Citation::line("src/auth.rs", 10)),
            Snippet::new("b", "fn login() { validate(); }")
                .with_citation(Citation::line("src/auth.rs", 42)),
            Snippet::new("c", "fn logout() { clear(); }")
                .with_citation(Citation::line("src/auth.rs", 80)),
        ];
        let result = collapse_snippets(snippets, &config());
        assert_eq!(result.snippets.len(), 2);
        assert_eq!(result.snippets[0].snippet.id, "a");
        assert_eq!(result.snippets[0].merged_ids, vec!["b"]);
        assert_eq!(result.snippets[0].occurrences, 2);
        assert_eq!(
            result.snippets[0].snippet.citations,
            vec![
                Citation::line("src/auth.rs", 10),
                Citation::line("src/auth.rs", 42)
            ]
        );
        assert_eq!(result.stats.kept_snippets, 2);
        assert_eq!(result.stats.collapsed_snippets, 1);
        assert_eq!(result.stats.citations_in, 3);
        assert_eq!(result.stats.citations_out, 3);
        assert!(result.stats.estimated_tokens_saved > 0);
    }

    #[test]
    fn whitespace_case_and_punctuation_variants_are_duplicates() {
        let snippets = vec![
            Snippet::new("a", "const value = compute(alpha, beta);"),
            Snippet::new("b", "CONST   value=compute( alpha , beta )"),
        ];
        let result = collapse_snippets(snippets, &config());
        assert_eq!(result.snippets.len(), 1);
        assert_eq!(result.snippets[0].merged_ids, vec!["b"]);
    }

    #[test]
    fn near_duplicate_with_small_edit_collapses_at_default_threshold() {
        // Long enough that one changed word touches a small share of shingles
        // (a short sentence with one word swapped can legitimately fall below
        // the 0.85 default and stay separate).
        let base =
            "The quick brown fox jumps over the lazy dog and keeps running through the field \
                    while the handler validates the token, resolves the session and records a \
                    deterministic audit entry for the request before returning the response";
        let edited =
            "The quick brown fox jumps over the lazy cat and keeps running through the field \
                      while the handler validates the token, resolves the session and records a \
                      deterministic audit entry for the request before returning the response";
        let snippets = vec![Snippet::new("a", base), Snippet::new("b", edited)];
        let result = collapse_snippets(snippets, &config());
        assert_eq!(result.snippets.len(), 1);
        assert_eq!(result.snippets[0].merged_ids, vec!["b"]);
    }

    #[test]
    fn short_sentence_with_word_swap_stays_separate_at_default_threshold() {
        let base =
            "The quick brown fox jumps over the lazy dog and keeps running through the field";
        let edited =
            "The quick brown fox jumps over the lazy cat and keeps running through the field";
        let strict = collapse_snippets(
            vec![Snippet::new("a", base), Snippet::new("b", edited)],
            &config(),
        );
        assert_eq!(strict.snippets.len(), 2);
        let relaxed = collapse_snippets(
            vec![Snippet::new("a", base), Snippet::new("b", edited)],
            &DedupeConfig::new(750, 128).unwrap(),
        );
        assert_eq!(relaxed.snippets.len(), 1);
    }

    #[test]
    fn dissimilar_snippets_stay_separate() {
        let snippets = vec![
            Snippet::new("a", "database connection pool initialization"),
            Snippet::new("b", "kubernetes deployment manifest for worker"),
        ];
        let result = collapse_snippets(snippets, &config());
        assert_eq!(result.snippets.len(), 2);
        assert!(result.snippets.iter().all(|s| !s.is_merged()));
        assert_eq!(result.stats.estimated_tokens_saved, 0);
    }

    #[test]
    fn empty_and_punctuation_only_snippets_collapse_by_exact_emptiness() {
        let snippets = vec![
            Snippet::new("a", ""),
            Snippet::new("b", "   ... "),
            Snippet::new("c", "has content"),
        ];
        let result = collapse_snippets(snippets, &config());
        assert_eq!(result.snippets.len(), 2);
        assert_eq!(result.snippets[0].merged_ids, vec!["b"]);
        assert!(result.snippets[0].snippet.citations.is_empty());
    }

    #[test]
    fn empty_snippet_does_not_collapse_with_non_empty() {
        let snippets = vec![Snippet::new("a", ""), Snippet::new("b", "x")];
        let result = collapse_snippets(snippets, &config());
        assert_eq!(result.snippets.len(), 2);
    }

    #[test]
    fn citations_are_merged_sorted_and_deduplicated() {
        let snippets = vec![
            Snippet::new("a", "same body here")
                .with_citation(Citation::line("z.rs", 9))
                .with_citation(Citation::line("a.rs", 1)),
            Snippet::new("b", "same body here")
                .with_citation(Citation::line("a.rs", 1))
                .with_citation(Citation::line("m.rs", 5)),
        ];
        let result = collapse_snippets(snippets, &config());
        assert_eq!(
            result.snippets[0].snippet.citations,
            vec![
                Citation::line("a.rs", 1),
                Citation::line("m.rs", 5),
                Citation::line("z.rs", 9),
            ]
        );
        assert_eq!(result.stats.citations_in, 4);
        assert_eq!(result.stats.citations_out, 3);
    }

    #[test]
    fn first_snippet_wins_order_and_ids() {
        let snippets = vec![
            Snippet::new("first", "alpha beta gamma delta epsilon"),
            Snippet::new("second", "alpha beta gamma delta epsilon"),
            Snippet::new("third", "unrelated content goes here now"),
        ];
        let result = collapse_snippets(snippets, &config());
        assert_eq!(
            result
                .snippets
                .iter()
                .map(|s| s.snippet.id.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "third"]
        );
        assert_eq!(result.snippets[0].merged_ids, vec!["second"]);
    }

    #[test]
    fn sketch_is_deterministic_and_bounded() {
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
        let first = build_sketch(text, 16);
        let second = build_sketch(text, 16);
        assert_eq!(first, second);
        assert!(first.len() <= 16);
        assert!(first.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn sketch_handles_short_and_unicode_text() {
        assert_eq!(build_sketch("", 8), Vec::<u64>::new());
        assert_eq!(build_sketch("a", 8).len(), 1);
        assert_eq!(build_sketch("abc", 8).len(), 1);
        assert!(!build_sketch("你好世界😀", 8).is_empty());
    }

    #[test]
    fn similarity_of_identical_sketches_is_full() {
        let sketch = build_sketch("the same text entirely", 64);
        assert_eq!(similarity_milli(&sketch, &sketch), 1000);
        assert_eq!(similarity_milli(&[], &[]), 1000);
        assert_eq!(similarity_milli(&sketch, &[]), 0);
    }
}
