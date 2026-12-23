// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Token-bounded truncation, splitting and continuation metadata.
//!
//! Truncation always returns a valid UTF-8 prefix whose deterministic token
//! estimate fits the allowance. When space runs out the cut prefers, in order:
//!
//! 1. a line boundary (`\n`), if it keeps at least half of the fixed-point
//!    units that would have fit otherwise;
//! 2. a whitespace boundary, under the same retention rule;
//! 3. an exact Unicode scalar boundary.
//!
//! Retention is compared on fixed-point units (`1/16` token), not on rounded
//! tokens; see the [module docs](crate::tokens) for the weighting.
//!
//! Cuts never split a scalar value, and reported continuation offsets are
//! byte offsets that can be used to resume from the original text.

use std::fmt;

use crate::budget::TokenBudget;
use crate::tokens::{total_units, units_for_char, units_to_tokens, UNITS_PER_TOKEN};

/// Kind of boundary at which a truncated text ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TruncationBoundary {
    /// The text was not truncated.
    None,
    /// The cut is immediately after a newline.
    Line,
    /// The cut is immediately after whitespace other than a newline. A cut
    /// after a newline is always reported as [`Line`](Self::Line), because a
    /// newline only reaches this branch when it is the last whitespace before
    /// the cut and fails the line retention rule (which the whitespace rule
    /// then fails too).
    Whitespace,
    /// The cut is directly on a Unicode scalar boundary.
    Char,
}

impl TruncationBoundary {
    /// Short stable label used in diagnostics.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Line => "line",
            Self::Whitespace => "whitespace",
            Self::Char => "char",
        }
    }
}

impl fmt::Display for TruncationBoundary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where to resume after a truncated response and what was left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Continuation {
    /// Byte offset into the original text where the omitted suffix starts.
    pub next_byte: usize,
    /// Number of omitted bytes.
    pub omitted_bytes: usize,
    /// Estimated tokens in the omitted suffix.
    pub omitted_tokens: usize,
    /// Boundary kind selected for the cut.
    pub boundary: TruncationBoundary,
}

impl Continuation {
    /// Returns the omitted suffix of `original`, or `None` if `next_byte` is
    /// out of range or not a char boundary.
    ///
    /// ```
    /// use trace_token::{truncate_response, TokenBudget};
    ///
    /// let original = "one two three four five six seven eight";
    /// let result = truncate_response(original, TokenBudget::new(4).unwrap());
    /// let rest = result.continuation.unwrap().resume(original).unwrap();
    /// assert_eq!(format!("{}{}", result.text, rest), original);
    /// ```
    pub fn resume<'a>(&self, original: &'a str) -> Option<&'a str> {
        original.get(self.next_byte..)
    }

    /// Whether anything was omitted.
    pub const fn has_more(&self) -> bool {
        self.omitted_bytes > 0
    }
}

/// Result of fitting or truncating text to a token allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TruncatedText<'a> {
    /// UTF-8 prefix of the input that fits the allowance.
    pub text: &'a str,
    /// Estimated tokens in [`text`](Self::text).
    pub tokens: usize,
    /// Whether any suffix was omitted.
    pub truncated: bool,
    /// Boundary kind at the cut (`None` when not truncated).
    pub boundary: TruncationBoundary,
    /// Present exactly when `truncated` is true.
    pub continuation: Option<Continuation>,
}

/// Fits the longest sensible prefix of `text` into `max_tokens`.
///
/// A zero allowance is valid and yields an empty prefix (marked truncated when
/// `text` is non-empty). Prefer line, then whitespace, then scalar boundaries
/// as documented in the [module docs](crate::truncate). Token estimates are
/// guaranteed not to exceed `max_tokens`, and `text` is always a valid UTF-8
/// prefix of the input.
///
/// The fitting cut stops as soon as the budget is exhausted, but computing the
/// exact `omitted_tokens` in [`Continuation`] walks the omitted suffix once,
/// so a truncated call is O(n) in the full input length.
pub fn fit_text(text: &str, max_tokens: usize) -> TruncatedText<'_> {
    let scan = scan_fit(text, max_tokens);
    let kept = &text[..scan.cut];
    let tokens = units_to_tokens(scan.kept_units);
    if !scan.truncated {
        return TruncatedText {
            text: kept,
            tokens,
            truncated: false,
            boundary: TruncationBoundary::None,
            continuation: None,
        };
    }
    let omitted = &text[scan.cut..];
    let omitted_tokens = units_to_tokens(total_units(omitted));
    let continuation = Continuation {
        next_byte: scan.cut,
        omitted_bytes: omitted.len(),
        omitted_tokens,
        boundary: scan.boundary,
    };
    TruncatedText {
        text: kept,
        tokens,
        truncated: true,
        boundary: scan.boundary,
        continuation: Some(continuation),
    }
}

/// Truncates a response to a validated [`TokenBudget`], returning continuation
/// metadata for the omitted suffix.
///
/// Equivalent to [`fit_text`] with `budget.limit()`.
pub fn truncate_response<'a>(text: &'a str, budget: TokenBudget) -> TruncatedText<'a> {
    fit_text(text, budget.limit())
}

/// Errors produced by [`split_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitError {
    /// `max_tokens` was zero.
    ZeroBudget,
    /// A Unicode scalar encountered during chunking costs more than
    /// `max_tokens`, so no chunk can hold it.
    BudgetTooSmall {
        /// Estimated tokens of that scalar (usually the first scalar of the
        /// chunk that could not be emitted, which need not be the first
        /// scalar of the input).
        required_tokens: usize,
        /// Requested per-chunk allowance.
        budget: usize,
    },
}

impl fmt::Display for SplitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroBudget => write!(f, "split budget must be greater than zero"),
            Self::BudgetTooSmall {
                required_tokens,
                budget,
            } => write!(
                f,
                "split budget {budget} cannot fit a scalar ({required_tokens} tokens)"
            ),
        }
    }
}

impl std::error::Error for SplitError {}

/// Splits `text` into contiguous chunks, each estimated at `<= max_tokens`.
///
/// Concatenating the returned slices reproduces `text` exactly. Chunks prefer
/// line/whitespace boundaries via [`fit_text`]'s rules. Empty input returns an
/// empty vector.
///
/// # Errors
///
/// Returns [`SplitError::ZeroBudget`] when `max_tokens == 0`. Returns
/// [`SplitError::BudgetTooSmall`] if any Unicode scalar cost exceeds
/// `max_tokens`: the call is all-or-nothing, so earlier chunks are discarded
/// and `required_tokens` describes the first scalar that could not fit (which
/// can be later in the text than the first scalar). Runs in O(n) time over the
/// input once a split succeeds.
pub fn split_text(text: &str, max_tokens: usize) -> Result<Vec<&str>, SplitError> {
    if max_tokens == 0 {
        return Err(SplitError::ZeroBudget);
    }
    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let scan = scan_fit(rest, max_tokens);
        if scan.cut == 0 {
            let first_units = rest
                .chars()
                .next()
                .map(|c| u128::from(units_for_char(c)))
                .unwrap_or(0);
            return Err(SplitError::BudgetTooSmall {
                required_tokens: units_to_tokens(first_units),
                budget: max_tokens,
            });
        }
        chunks.push(&rest[..scan.cut]);
        rest = &rest[scan.cut..];
    }
    Ok(chunks)
}

struct Scan {
    cut: usize,
    kept_units: u128,
    boundary: TruncationBoundary,
    truncated: bool,
}

/// Single-pass scan for the longest fitting prefix and its preferred cut.
fn scan_fit(text: &str, max_tokens: usize) -> Scan {
    let max_units = (max_tokens as u128) * u128::from(UNITS_PER_TOKEN);
    let mut units: u128 = 0;
    let mut cut = 0usize;
    let mut kept_units: u128 = 0;
    let mut last_line: Option<(usize, u128)> = None;
    let mut last_whitespace: Option<(usize, u128)> = None;
    let mut truncated = false;

    for (index, c) in text.char_indices() {
        let add = u128::from(units_for_char(c));
        if units + add > max_units {
            truncated = true;
            break;
        }
        units += add;
        let after = index + c.len_utf8();
        cut = after;
        kept_units = units;
        if c == '\n' {
            last_line = Some((after, units));
        }
        if c.is_whitespace() {
            last_whitespace = Some((after, units));
        }
    }

    if !truncated {
        return Scan {
            cut: text.len(),
            kept_units: units,
            boundary: TruncationBoundary::None,
            truncated: false,
        };
    }

    let mut final_cut = cut;
    let mut final_units = kept_units;
    let mut boundary = TruncationBoundary::Char;

    if kept_units > 0 {
        let retained = |candidate: u128| candidate * 2 >= kept_units;
        if let Some((position, candidate_units)) = last_line.filter(|&(_, u)| retained(u)) {
            final_cut = position;
            final_units = candidate_units;
            boundary = TruncationBoundary::Line;
        } else if let Some((position, candidate_units)) =
            last_whitespace.filter(|&(_, u)| retained(u))
        {
            final_cut = position;
            final_units = candidate_units;
            boundary = TruncationBoundary::Whitespace;
        }
    }

    Scan {
        cut: final_cut,
        kept_units: final_units,
        boundary,
        truncated: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::estimate_tokens;

    #[test]
    fn empty_text_fits_any_allowance() {
        let fitted = fit_text("", 0);
        assert_eq!(fitted.text, "");
        assert_eq!(fitted.tokens, 0);
        assert!(!fitted.truncated);
        assert_eq!(fitted.boundary, TruncationBoundary::None);
        assert!(fitted.continuation.is_none());
    }

    #[test]
    fn zero_allowance_truncates_non_empty_text() {
        let fitted = fit_text("hello", 0);
        assert_eq!(fitted.text, "");
        assert_eq!(fitted.tokens, 0);
        assert!(fitted.truncated);
        assert_eq!(fitted.boundary, TruncationBoundary::Char);
        let continuation = fitted.continuation.unwrap();
        assert_eq!(continuation.next_byte, 0);
        assert_eq!(continuation.omitted_bytes, 5);
        assert_eq!(continuation.omitted_tokens, estimate_tokens("hello"));
        assert_eq!(continuation.resume("hello"), Some("hello"));
    }

    #[test]
    fn text_that_fits_is_returned_unchanged() {
        let text = "hello world";
        let fitted = fit_text(text, estimate_tokens(text));
        assert_eq!(fitted.text, text);
        assert!(!fitted.truncated);
        assert_eq!(fitted.tokens, estimate_tokens(text));
        assert!(fitted.continuation.is_none());
    }

    #[test]
    fn prefers_line_boundary_when_it_retains_half() {
        let text = "alpha beta gamma\ndelta epsilon zeta\neta theta";
        let fitted = fit_text(text, 5);
        assert!(fitted.truncated);
        assert_eq!(fitted.boundary, TruncationBoundary::Line);
        assert!(fitted.text.ends_with('\n'));
        assert!(fitted.tokens <= 5);
    }

    #[test]
    fn falls_back_to_whitespace_boundary() {
        let text = "alpha beta gamma delta epsilon zeta";
        let fitted = fit_text(text, 4);
        assert!(fitted.truncated);
        assert_eq!(fitted.boundary, TruncationBoundary::Whitespace);
        assert!(fitted.text.ends_with(' '));
        assert!(fitted.tokens <= 4);
    }

    #[test]
    fn cuts_at_scalar_boundary_for_unbroken_text() {
        let fitted = fit_text("abcdefghijklmnopqrstuvwxyz", 2);
        assert!(fitted.truncated);
        assert_eq!(fitted.boundary, TruncationBoundary::Char);
        assert_eq!(fitted.tokens, 2);
        assert_eq!(fitted.text, "abcdefgh");
    }

    #[test]
    fn never_splits_multibyte_scalars() {
        let text = "😀😀😀😀"; // 2 tokens each
        for budget in 0..=10 {
            let fitted = fit_text(text, budget);
            assert!(text.starts_with(fitted.text));
            assert_eq!(
                fitted.text.chars().filter(|&c| c == '😀').count() * 2,
                fitted.tokens
            );
            assert!(fitted.tokens <= budget);
            if let Some(continuation) = fitted.continuation {
                assert!(text.is_char_boundary(continuation.next_byte));
            }
        }
    }

    #[test]
    fn truncation_continuation_splits_text_exactly() {
        let text = "line one is here\nline two is longer\n世界 😀 tail";
        for budget in 1..=20 {
            if let Ok(chunks) = split_text(text, budget) {
                assert_eq!(chunks.concat(), text);
                for chunk in chunks {
                    assert!(!chunk.is_empty());
                    assert!(estimate_tokens(chunk) <= budget);
                }
            }
        }
    }

    #[test]
    fn split_text_rejects_zero_and_too_small_budgets() {
        assert_eq!(split_text("abc", 0), Err(SplitError::ZeroBudget));
        assert_eq!(
            split_text("😀abc", 1),
            Err(SplitError::BudgetTooSmall {
                required_tokens: 2,
                budget: 1
            })
        );
    }

    #[test]
    fn split_text_empty_input_is_empty_vec() {
        assert_eq!(split_text("", 5), Ok(vec![]));
    }

    #[test]
    fn small_emoji_budget_yields_empty_prefix_not_invalid_utf8() {
        let fitted = fit_text("😀abc", 1);
        assert_eq!(fitted.text, "");
        assert!(fitted.truncated);
        assert_eq!(fitted.tokens, 0);
    }
}
