// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Usage and savings receipts for packed context.
//!
//! A [`UsageReceipt`] records estimates for what went in, what was rendered,
//! how much of the rendered text sits in the cache-friendly stable prefix,
//! and how much was saved by packing/dedupe. All figures are deterministic
//! token estimates from [`crate::estimate_tokens`], not provider billing.

use std::fmt;

use crate::dedupe::CollapseStats;

/// Estimated token usage and economy metrics for one packed response.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsageReceipt {
    /// Estimated tokens of the raw sections before packing.
    pub input_tokens: usize,
    /// Estimated tokens of the rendered packed text.
    pub packed_tokens: usize,
    /// Estimated tokens in the leading cache-stable prefix
    /// (system/instructions/files sections).
    pub cached_prefix_tokens: usize,
    /// Estimated tokens saved by snippet dedupe, when reported by a caller.
    /// This is informational and is not included in [`saved_tokens`].
    ///
    /// [`saved_tokens`]: Self::saved_tokens
    pub dedupe_saved_tokens: usize,
    /// Input sections, including empty and dropped sections.
    pub sections_in: usize,
    /// Sections present in the rendered pack.
    pub sections_out: usize,
    /// Sections omitted (empty or dropped for budget).
    pub sections_dropped: usize,
    /// Rendered sections whose content was truncated.
    pub sections_truncated: usize,
    /// Citations attached to input sections (raw count).
    pub citations_in: usize,
    /// Citations rendered in the pack.
    pub citations_kept: usize,
    /// Citations on dropped sections, retained only in drop metadata.
    pub citations_omitted: usize,
    /// FNV-1a 64-bit fingerprint of the cache-stable prefix text.
    pub prefix_fingerprint: u64,
}

impl UsageReceipt {
    /// Creates a receipt from input and rendered token estimates.
    pub fn new(input_tokens: usize, packed_tokens: usize) -> Self {
        Self {
            input_tokens,
            packed_tokens,
            prefix_fingerprint: crate::tokens::FNV_OFFSET_BASIS,
            ..Self::default()
        }
    }

    /// Sets the cacheable prefix token estimate.
    pub fn with_cached_prefix_tokens(mut self, cached_prefix_tokens: usize) -> Self {
        self.cached_prefix_tokens = cached_prefix_tokens;
        self
    }

    /// Sets the dedupe savings estimate.
    pub fn with_dedupe_saved_tokens(mut self, dedupe_saved_tokens: usize) -> Self {
        self.dedupe_saved_tokens = dedupe_saved_tokens;
        self
    }

    /// Sets the stable-prefix fingerprint.
    pub fn with_prefix_fingerprint(mut self, prefix_fingerprint: u64) -> Self {
        self.prefix_fingerprint = prefix_fingerprint;
        self
    }

    /// Estimated tokens outside the cacheable prefix.
    pub fn uncached_tokens(&self) -> usize {
        self.packed_tokens
            .saturating_sub(self.cached_prefix_tokens.min(self.packed_tokens))
    }

    /// Estimated tokens saved by packing: `input_tokens - packed_tokens`,
    /// saturating at zero.
    pub fn saved_tokens(&self) -> usize {
        self.input_tokens.saturating_sub(self.packed_tokens)
    }

    /// Saved fraction in integer per-mille (`0..=1000`); `0` when input is
    /// empty.
    pub fn saved_ratio_permille(&self) -> u32 {
        if self.input_tokens == 0 {
            return 0;
        }
        let saved = self.saved_tokens() as u128;
        let permille = saved * 1000 / self.input_tokens as u128;
        u32::try_from(permille).unwrap_or(1000).min(1000)
    }

    /// Cacheable prefix share in integer per-mille (`0..=1000`); `0` when
    /// packed tokens is zero.
    pub fn cache_hit_ratio_permille(&self) -> u32 {
        if self.packed_tokens == 0 {
            return 0;
        }
        let cached = self.cached_prefix_tokens.min(self.packed_tokens) as u128;
        let permille = cached * 1000 / self.packed_tokens as u128;
        u32::try_from(permille).unwrap_or(1000).min(1000)
    }

    /// Returns a copy with dedupe savings recorded from collapse statistics.
    ///
    /// Use this with the [`CollapseStats`] returned by
    /// [`crate::collapse_snippets`]; the stats already carry exactly the
    /// estimated tokens of duplicate bodies that were removed. Passing raw
    /// input or surviving snippet bodies here would over-report savings.
    pub fn with_dedupe_stats(mut self, stats: &CollapseStats) -> Self {
        self.dedupe_saved_tokens = self
            .dedupe_saved_tokens
            .saturating_add(stats.estimated_tokens_saved);
        self
    }

    /// One-line deterministic human-readable receipt.
    pub fn render(&self) -> String {
        format!(
            "input={} packed={} saved={} ratio_permille={} cached={} uncached={} dedupe_saved={} sections={}/{} dropped={} truncated={} citations={}/{} citations_omitted={} ratio_cached_permille={} prefix={:016x}",
            self.input_tokens,
            self.packed_tokens,
            self.saved_tokens(),
            self.saved_ratio_permille(),
            self.cached_prefix_tokens.min(self.packed_tokens),
            self.uncached_tokens(),
            self.dedupe_saved_tokens,
            self.sections_out,
            self.sections_in,
            self.sections_dropped,
            self.sections_truncated,
            self.citations_kept,
            self.citations_in,
            self.citations_omitted,
            self.cache_hit_ratio_permille(),
            self.prefix_fingerprint,
        )
    }
}

impl fmt::Display for UsageReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dedupe::{collapse_snippets, DedupeConfig, Snippet};
    use crate::tokens::estimate_tokens;

    #[test]
    fn derives_saved_and_uncached_tokens() {
        let receipt = UsageReceipt::new(1200, 800)
            .with_cached_prefix_tokens(600)
            .with_dedupe_saved_tokens(50);
        assert_eq!(receipt.saved_tokens(), 400);
        assert_eq!(receipt.uncached_tokens(), 200);
        assert_eq!(receipt.saved_ratio_permille(), 333);
        assert_eq!(receipt.cache_hit_ratio_permille(), 750);
        assert_eq!(receipt.dedupe_saved_tokens, 50);
    }

    #[test]
    fn saturates_when_packed_exceeds_input_or_cache_exceeds_packed() {
        let receipt = UsageReceipt::new(100, 150).with_cached_prefix_tokens(500);
        assert_eq!(receipt.saved_tokens(), 0);
        assert_eq!(receipt.uncached_tokens(), 0);
        assert_eq!(receipt.saved_ratio_permille(), 0);
        assert_eq!(receipt.cache_hit_ratio_permille(), 1000);
    }

    #[test]
    fn empty_receipt_has_zero_ratios() {
        let receipt = UsageReceipt::default();
        assert_eq!(receipt.saved_ratio_permille(), 0);
        assert_eq!(receipt.cache_hit_ratio_permille(), 0);
        assert!(receipt.render().contains("input=0 packed=0"));
    }

    #[test]
    fn with_dedupe_stats_records_removed_duplicate_tokens_only() {
        let snippets = vec![
            Snippet::new("a", "hello world snippet"),
            Snippet::new("b", "hello world snippet"),
            Snippet::new("c", "second unique snippet"),
        ];
        let collapsed = collapse_snippets(snippets, &DedupeConfig::default());
        let receipt = UsageReceipt::new(1000, 500).with_dedupe_stats(&collapsed.stats);
        // Only the removed duplicate body is counted, not raw inputs or
        // surviving representatives.
        assert_eq!(
            receipt.dedupe_saved_tokens,
            estimate_tokens("hello world snippet")
        );
        assert_eq!(
            receipt.dedupe_saved_tokens,
            collapsed.stats.estimated_tokens_saved
        );
        assert_eq!(receipt.saved_tokens(), 500);
    }

    #[test]
    fn render_is_stable() {
        let receipt = UsageReceipt::new(1000, 400)
            .with_cached_prefix_tokens(250)
            .with_prefix_fingerprint(0x0123_4567_89ab_cdef);
        assert_eq!(
            receipt.render(),
            "input=1000 packed=400 saved=600 ratio_permille=600 cached=250 uncached=150 dedupe_saved=0 sections=0/0 dropped=0 truncated=0 citations=0/0 citations_omitted=0 ratio_cached_permille=625 prefix=0123456789abcdef"
        );
    }
}
