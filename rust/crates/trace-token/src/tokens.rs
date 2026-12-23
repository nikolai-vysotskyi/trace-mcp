// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Deterministic, allocation-free token estimation.
//!
//! # Method
//!
//! Exact BPE tokenization requires a model vocabulary (a multi-megabyte table
//! plus runtime code, and often a network download). This crate deliberately
//! avoids that: [`estimate_tokens`] is a fixed-point, rule-based estimator that
//! is stable across platforms, Rust versions and runs.
//!
//! The text is walked once over Unicode scalar values (`char`s) and each
//! scalar is assigned a weight in units of `1/16` token (see
//! [`UNITS_PER_TOKEN`]):
//!
//! | class | examples | units | nominal tokens |
//! |-------|----------|-------|----------------|
//! | ASCII word | `a-z A-Z 0-9 _` | 4 | 1/4 (≈4 chars/token) |
//! | ASCII whitespace | space, tab, `\r`, `\n` | 2 | 1/8 |
//! | ASCII punctuation / other | `{}()[];:.,"'-=+*/` | 6 | 3/8 |
//! | combining mark / joiner | U+0300..U+036F, ZWJ, variation selectors | 2 | 1/8 |
//! | non-CJK letter or symbol | Cyrillic, Greek, Arabic, emoji-adjacent | 8 | 1/2 |
//! | CJK / Hangul / kana / full-width | 汉字, 한글, かな, 全角 | 16 | 1 |
//! | emoji | 😀, 🚀, flags, pictographs | 32 | 2 |
//!
//! The total is rounded **up** to whole tokens (`ceil(units / 16)`). Empty
//! text is always `0`; every non-empty string estimates to at least `1`.
//!
//! ## Properties
//!
//! - **Deterministic**: pure function of the UTF-8 string; no floats, no hash
//!   iteration order, no global state, no configuration.
//! - **Monotonic**: appending text never decreases the estimate, because every
//!   scalar has a strictly positive weight.
//! - **Subadditive**: `estimate(a + b) <= estimate(a) + estimate(b)` because
//!   `ceil` is subadditive. Packing can therefore bound a rendered document by
//!   summing per-part estimates.
//! - **O(n) time, O(1) memory**: no allocation, no tables, no external crates.
//!
//! ## Limits
//!
//! This is an **estimate**, not a tokenizer. Calibrated against common
//! cl100k/o200k-like behaviour on mixed English prose and source code, typical
//! error is roughly ±20–30%, with larger drift for:
//!
//! - pathological text: minified JSON, base64/hex blobs, long digit strings,
//!   repeated punctuation runs, deeply indented code;
//! - scripts with cheap merges (CJK is counted as 1 token per character even
//!   though some models merge common bigrams);
//! - emoji ZWJ sequences and skin-tone modifiers, where each code point is
//!   billed separately;
//! - tokenizer-specific vocabulary (identifier splitting, camelCase, etc.).
//!
//! For hard provider limits keep a safety margin (e.g. pack to 90–95% of the
//! provider ceiling). Estimates are intended for *relative* budgeting,
//! section allocation, truncation and receipts, where deterministic and
//! dependency-free behaviour matters more than exact BPE parity.

/// Number of fixed-point units that make up one estimated token.
///
/// Weights are integers in these units so that estimates are exact and
/// platform-independent.
pub const UNITS_PER_TOKEN: u64 = 16;

const UNITS_ASCII_WORD: u64 = 4;
const UNITS_ASCII_WHITESPACE: u64 = 2;
const UNITS_ASCII_PUNCT: u64 = 6;
const UNITS_COMBINING: u64 = 2;
const UNITS_NON_ASCII: u64 = 8;
const UNITS_CJK: u64 = 16;
const UNITS_EMOJI: u64 = 32;

/// FNV-1a 64-bit offset basis.
pub(crate) const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64-bit prime.
pub(crate) const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Deterministic FNV-1a 64-bit hash over bytes.
///
/// Used for stable prefix fingerprints and similarity shingles. Not
/// cryptographic; collision resistance is sufficient for cache keys and
/// near-duplicate sketches, never for security.
pub(crate) fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = FNV_OFFSET_BASIS;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Estimates the number of tokens in `text` using the documented fixed-point
/// heuristic.
///
/// Deterministic, monotonic, subadditive, O(n) time and O(1) memory. See the
/// [module documentation](crate::tokens) for the weighting table and limits.
///
/// # Examples
///
/// ```
/// use trace_token::estimate_tokens;
///
/// assert_eq!(estimate_tokens(""), 0);
/// assert_eq!(estimate_tokens("hello world"), 3);
/// assert!(estimate_tokens("fn main() {}") >= 1);
/// // Appending text never lowers the estimate.
/// assert!(estimate_tokens("hello") <= estimate_tokens("hello world"));
/// ```
pub fn estimate_tokens(text: &str) -> usize {
    units_to_tokens(total_units(text))
}

/// Weight of one Unicode scalar in `1/16`-token units.
pub(crate) fn units_for_char(c: char) -> u64 {
    if c.is_ascii() {
        if c.is_ascii_alphanumeric() || c == '_' {
            UNITS_ASCII_WORD
        } else if matches!(c, ' ' | '\t' | '\n' | '\r') {
            UNITS_ASCII_WHITESPACE
        } else {
            UNITS_ASCII_PUNCT
        }
    } else if is_combining(c) {
        UNITS_COMBINING
    } else if is_cjk(c) {
        UNITS_CJK
    } else if is_emoji(c) {
        UNITS_EMOJI
    } else {
        UNITS_NON_ASCII
    }
}

/// Total weight of `text` in `1/16`-token units.
pub(crate) fn total_units(text: &str) -> u128 {
    text.chars().map(|c| u128::from(units_for_char(c))).sum()
}

/// Converts `1/16`-token units to whole estimated tokens, rounding up.
pub(crate) fn units_to_tokens(units: u128) -> usize {
    let tokens = units.div_ceil(u128::from(UNITS_PER_TOKEN));
    if tokens > usize::MAX as u128 {
        usize::MAX
    } else {
        tokens as usize
    }
}

fn is_combining(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200D
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
    )
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2FA1F
    )
}

fn is_emoji(c: char) -> bool {
    matches!(
        c as u32,
        0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x2300..=0x23FF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_zero_tokens() {
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn non_empty_text_is_at_least_one_token() {
        for sample in ["a", " ", "\n", "😀", "\u{0301}"] {
            assert!(estimate_tokens(sample) >= 1, "{sample:?}");
        }
    }

    #[test]
    fn ascii_word_chars_are_quarter_token_each() {
        // 16 word chars -> 64 units -> 4 tokens.
        assert_eq!(estimate_tokens("abcdefghijklmnop"), 4);
        assert_eq!(estimate_tokens("a"), 1);
    }

    #[test]
    fn whitespace_is_cheaper_than_punctuation() {
        assert!(estimate_tokens("        ") < estimate_tokens("!!!!!!!!"));
    }

    #[test]
    fn cjk_is_one_token_per_character() {
        let text = "你好世界";
        assert_eq!(text.chars().count(), 4);
        assert_eq!(estimate_tokens(text), 4);
    }

    #[test]
    fn emoji_costs_more_than_ascii_letters() {
        assert_eq!(estimate_tokens("😀"), 2);
        assert_eq!(estimate_tokens("aaaa"), 1);
    }

    #[test]
    fn combining_marks_are_cheap() {
        // 'e' + combining acute = 4 + 2 = 6 units -> 1 token.
        assert_eq!(estimate_tokens("e\u{0301}"), 1);
    }

    #[test]
    fn monotonic_when_appending() {
        let mut text = String::new();
        let mut previous = 0;
        for c in "Hello, 世界! 😀\n\tfn x() { 42 }".chars() {
            text.push(c);
            let current = estimate_tokens(&text);
            assert!(current >= previous, "decreased at {text:?}");
            previous = current;
        }
    }

    #[test]
    fn subadditive_for_concatenation() {
        let parts = ["abc", "世界", " ", "😀", "fn main() {}"];
        let mut joined = String::new();
        let mut sum = 0;
        for part in parts {
            joined.push_str(part);
            sum += estimate_tokens(part);
        }
        assert!(estimate_tokens(&joined) <= sum);
    }

    #[test]
    fn saturating_conversion_never_panics() {
        assert_eq!(units_to_tokens(0), 0);
        assert_eq!(units_to_tokens(1), 1);
        assert_eq!(units_to_tokens(16), 1);
        assert_eq!(units_to_tokens(17), 2);
        assert_eq!(units_to_tokens(u128::MAX), usize::MAX);
    }

    #[test]
    fn fnv_is_deterministic_and_sensitive() {
        assert_eq!(fnv1a64(b""), FNV_OFFSET_BASIS);
        assert_ne!(fnv1a64(b"abc"), fnv1a64(b"abd"));
        assert_eq!(fnv1a64(b"abc"), fnv1a64(b"abc"));
    }
}
