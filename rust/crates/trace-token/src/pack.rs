// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Cache-friendly, token-budgeted context pack rendering.
//!
//! Packing is a deterministic pipeline:
//!
//! 1. **Validate** sections (unique non-empty keys, no control characters,
//!    non-zero weights) and normalize citations (sorted, deduplicated).
//! 2. **Canonicalize order** by `(kind rank, key)`. `System` sections come
//!    first, then `Instructions`, `Files`, `Evidence`, `Other`, and volatile
//!    `Query` last. Because keys break ties, the output is invariant to input
//!    order: stable system/instructions/files content forms a reproducible
//!    prefix suitable for prompt caching, while changing queries only affect
//!    the tail.
//! 3. **Reserve fixed overhead** (section header, citation line, and a
//!    conservative separator token) as per-section minimums. If even minimums
//!    do not fit, drop lowest-priority sections first (ties: latest canonical
//!    section), recording their citations and metadata in
//!    [`PackedContext::dropped`].
//! 4. **Allocate** the remainder in two stages so the stable prefix never
//!    depends on volatile content. The cacheable group (`System`,
//!    `Instructions`, `Files`) first receives a group share proportional to
//!    the summed group weights (`W_stable / (W_stable + W_volatile)`), split
//!    among its sections by [`crate::allocate_budget`]. The volatile group
//!    (`Evidence`, `Other`, `Query`) then receives whatever budget the stable
//!    group did not use. Changing a volatile body (for example the query)
//!    therefore cannot alter the stable prefix or its fingerprint, even when
//!    the volatile section hits its cap and leaves budget unused. Each section
//!    body is fitted with [`crate::fit_text`], preferring line/word
//!    boundaries; citations are rendered after the body and are retained even
//!    when the body is truncated.
//! 5. **Receipt** the result with [`UsageReceipt`] and expose continuation
//!    metadata (dropped sections, truncated sections, omitted token estimate).
//!
//! The rendered estimate is guaranteed to be `<= budget`. Section headers are
//! a single compact line `[kind:key]`; citation footers are `cite: a:1, b:2-4`.
//!
//! ```
//! use trace_token::{
//!     pack_context, Citation, PackRequest, Section, SectionKind, TokenBudget,
//! };
//!
//! let request = PackRequest::new(TokenBudget::new(80).unwrap())
//!     .with_section(
//!         Section::new(SectionKind::Files, "src/lib.rs", "pub fn add(a: i32, b: i32) -> i32 { a + b }")
//!             .with_citation(Citation::new("src/lib.rs", 10, 12)),
//!     )
//!     .with_section(Section::new(SectionKind::System, "base", "You are a precise code assistant."));
//! let packed = pack_context(request).unwrap();
//! assert!(packed.tokens <= 80);
//! assert!(packed.text.starts_with("[system:base]\n"));
//! assert!(packed.is_complete());
//! ```

use std::collections::BTreeSet;
use std::fmt;

use crate::budget::{allocate_budget, AllocationRequest, BudgetError, TokenBudget};
use crate::citation::{normalize_citations, Citation};
use crate::dedupe::Snippet;
use crate::receipt::UsageReceipt;
use crate::tokens::{estimate_tokens, fnv1a64};
use crate::truncate::fit_text;

/// Semantic class of a context section. The declaration order is the stable
/// render order: stable prefix material first, volatile query last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SectionKind {
    /// System prompt / role instructions. Most cache-stable.
    System,
    /// Repository or task instructions.
    Instructions,
    /// Source files, outlines and code snippets.
    Files,
    /// Supporting evidence (search hits, logs, tool observations).
    Evidence,
    /// Other context.
    Other,
    /// The current user query or volatile tail. Rendered last.
    Query,
}

impl SectionKind {
    /// Canonical sort rank (`System` = 0 … `Query` = 5).
    pub const fn rank(self) -> u8 {
        match self {
            Self::System => 0,
            Self::Instructions => 1,
            Self::Files => 2,
            Self::Evidence => 3,
            Self::Other => 4,
            Self::Query => 5,
        }
    }

    /// Stable lowercase label used in section headers.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Instructions => "instructions",
            Self::Files => "files",
            Self::Evidence => "evidence",
            Self::Other => "other",
            Self::Query => "query",
        }
    }

    /// Whether sections of this kind belong to the cacheable stable prefix.
    ///
    /// `System`, `Instructions` and `Files` are considered stable prefix
    /// material; `Evidence`, `Other` and `Query` are volatile.
    pub const fn cacheable(self) -> bool {
        self.rank() <= Self::Files.rank()
    }

    /// Default drop priority (higher survives longer).
    pub const fn default_priority(self) -> u8 {
        match self {
            Self::System => 250,
            Self::Instructions => 230,
            Self::Files => 200,
            Self::Evidence => 160,
            Self::Other => 128,
            Self::Query => 64,
        }
    }
}

impl fmt::Display for SectionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One input section for [`pack_context`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Semantic kind controlling canonical order and cacheability.
    pub kind: SectionKind,
    /// Stable unique identifier (for example `src/lib.rs` or `system:base`).
    /// Must be non-empty and contain no control characters.
    pub key: String,
    /// Section body. Trailing whitespace is trimmed when rendered.
    pub content: String,
    /// Evidence citations rendered after the body.
    pub citations: Vec<Citation>,
    /// Share weight used when allocating remaining budget (`>= 1`).
    pub weight: u32,
    /// Drop priority; lower-priority sections are dropped first under
    /// pressure, ties break towards the later canonical section.
    pub priority: u8,
}

impl Section {
    /// Creates a section with default weight `1` and the kind's default
    /// priority.
    pub fn new(kind: SectionKind, key: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            kind,
            key: key.into(),
            content: content.into(),
            citations: Vec::new(),
            weight: 1,
            priority: kind.default_priority(),
        }
    }

    /// Replaces the section citations (normalized during packing).
    pub fn with_citations(mut self, citations: impl IntoIterator<Item = Citation>) -> Self {
        self.citations = citations.into_iter().collect();
        self
    }

    /// Appends one citation.
    pub fn with_citation(mut self, citation: Citation) -> Self {
        self.citations.push(citation);
        self
    }

    /// Sets the allocation weight.
    pub fn with_weight(mut self, weight: u32) -> Self {
        self.weight = weight;
        self
    }

    /// Sets the drop priority.
    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }

    /// Converts a (possibly collapsed) snippet into an `Evidence` section.
    pub fn from_snippet(snippet: Snippet) -> Self {
        let Snippet {
            id,
            text,
            citations,
        } = snippet;
        Self {
            kind: SectionKind::Evidence,
            key: id,
            content: text,
            citations,
            weight: 1,
            priority: SectionKind::Evidence.default_priority(),
        }
    }
}

/// Input to [`pack_context`].
#[derive(Debug, Clone)]
pub struct PackRequest {
    /// Total estimated token budget (validated non-zero).
    pub budget: TokenBudget,
    /// Sections to order, allocate, truncate and render.
    pub sections: Vec<Section>,
}

impl PackRequest {
    /// Starts an empty request with the given budget.
    pub fn new(budget: TokenBudget) -> Self {
        Self {
            budget,
            sections: Vec::new(),
        }
    }

    /// Appends one section.
    pub fn with_section(mut self, section: Section) -> Self {
        self.sections.push(section);
        self
    }

    /// Appends several sections.
    pub fn with_sections(mut self, sections: impl IntoIterator<Item = Section>) -> Self {
        self.sections.extend(sections);
        self
    }
}

/// Errors produced by [`pack_context`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackError {
    /// A section key was empty or contained a control character.
    InvalidKey {
        /// Rejected key.
        key: String,
    },
    /// Two sections used the same key.
    DuplicateKey(String),
    /// A section had `weight == 0`.
    ZeroWeight {
        /// Offending section key.
        key: String,
    },
    /// Underlying allocation error.
    Budget(BudgetError),
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey { key } => write!(f, "invalid section key {key:?}"),
            Self::DuplicateKey(key) => write!(f, "duplicate section key {key:?}"),
            Self::ZeroWeight { key } => write!(f, "section {key:?} has zero weight"),
            Self::Budget(error) => write!(f, "budget error: {error}"),
        }
    }
}

impl std::error::Error for PackError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Budget(error) => Some(error),
            _ => None,
        }
    }
}

impl From<BudgetError> for PackError {
    fn from(error: BudgetError) -> Self {
        Self::Budget(error)
    }
}

/// Why a section was not rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DropReason {
    /// The section had neither body content nor citations.
    Empty,
    /// The section could not fit its header/citations or minimum content.
    Budget,
}

/// A rendered section in canonical order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedSection {
    /// Section kind.
    pub kind: SectionKind,
    /// Stable key.
    pub key: String,
    /// Estimated tokens of the rendered section (header + body + footer).
    pub tokens: usize,
    /// Estimated tokens of the fitted body only.
    pub content_tokens: usize,
    /// Whether the body was truncated to fit.
    pub truncated: bool,
    /// Citations retained and rendered for this section (sorted, deduped).
    pub citations: Vec<Citation>,
}

/// A section that was not rendered, with its retained metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedSection {
    /// Section kind.
    pub kind: SectionKind,
    /// Stable key.
    pub key: String,
    /// Why it was dropped.
    pub reason: DropReason,
    /// Estimated tokens of the complete section if it had been rendered.
    pub tokens: usize,
    /// Citations retained in metadata even though not rendered.
    pub citations: Vec<Citation>,
}

/// Continuation metadata describing what was left out of a packed context.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackContinuation {
    /// Estimated tokens omitted from bodies of truncated sections plus complete
    /// dropped sections.
    pub omitted_tokens: usize,
    /// Keys of sections dropped for budget, in canonical order.
    pub dropped_sections: Vec<String>,
    /// Keys of rendered sections whose body was truncated, in canonical order.
    pub truncated_sections: Vec<String>,
}

impl PackContinuation {
    /// True when nothing was dropped for budget and nothing was truncated.
    ///
    /// Sections filtered as `DropReason::Empty` (no trimmed content and no
    /// citations) do not count as incomplete; they are still listed in
    /// [`PackedContext::dropped`].
    pub fn is_complete(&self) -> bool {
        self.dropped_sections.is_empty() && self.truncated_sections.is_empty()
    }

    /// True when context was dropped for budget or truncated, i.e. more
    /// context remains to be fetched or requested.
    pub fn has_more(&self) -> bool {
        !self.is_complete()
    }
}

/// Result of [`pack_context`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedContext {
    /// Rendered compact text (never exceeds the requested token budget).
    pub text: String,
    /// Estimated tokens of [`text`](Self::text).
    pub tokens: usize,
    /// Budget limit that was requested.
    pub budget: usize,
    /// Rendered sections in canonical order.
    pub sections: Vec<PackedSection>,
    /// Sections filtered or dropped, in canonical order.
    pub dropped: Vec<DroppedSection>,
    /// Continuation metadata.
    pub continuation: PackContinuation,
    /// Usage and savings estimates.
    pub receipt: UsageReceipt,
}

impl PackedContext {
    /// FNV-1a fingerprint of the cacheable prefix (system/instructions/files).
    pub fn prefix_fingerprint(&self) -> u64 {
        self.receipt.prefix_fingerprint
    }

    /// True when every section with non-empty trimmed content or citations was
    /// fully rendered (nothing was dropped for budget or truncated).
    ///
    /// Note that whitespace-only sections are filtered as
    /// [`DropReason::Empty`] and still appear in [`dropped`](Self::dropped)
    /// without making the pack incomplete.
    pub fn is_complete(&self) -> bool {
        self.continuation.is_complete()
    }

    /// Rendered section keys in canonical order.
    pub fn section_keys(&self) -> impl Iterator<Item = &str> {
        self.sections.iter().map(|section| section.key.as_str())
    }
}

struct PreparedSection {
    kind: SectionKind,
    key: String,
    content: String,
    citations: Vec<Citation>,
    weight: u32,
    priority: u8,
    cite_line: String,
    overhead_tokens: usize,
    min_tokens: usize,
    max_tokens: usize,
    full_tokens: usize,
}

/// Packs sections into a compact, deterministic, cache-friendly context.
///
/// # Errors
///
/// Returns [`PackError`] for invalid/duplicate keys, zero weights, or an
/// internal allocation failure (bubbled as [`PackError::Budget`]).
pub fn pack_context(request: PackRequest) -> Result<PackedContext, PackError> {
    let PackRequest { budget, sections } = request;
    let limit = budget.limit();
    let total_input_sections = sections.len();

    let mut prepared: Vec<PreparedSection> = Vec::new();
    let mut dropped: Vec<DroppedSection> = Vec::new();
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();
    let mut input_tokens = 0usize;
    let mut citations_in = 0usize;

    for mut section in sections {
        if section.key.is_empty() || section.key.chars().any(char::is_control) {
            return Err(PackError::InvalidKey { key: section.key });
        }
        if !seen_keys.insert(section.key.clone()) {
            return Err(PackError::DuplicateKey(section.key));
        }
        if section.weight == 0 {
            return Err(PackError::ZeroWeight { key: section.key });
        }

        citations_in = citations_in.saturating_add(section.citations.len());
        normalize_citations(&mut section.citations);
        let content = section.content.trim_end().to_string();
        if content.is_empty() && section.citations.is_empty() {
            dropped.push(DroppedSection {
                kind: section.kind,
                key: section.key,
                reason: DropReason::Empty,
                tokens: 0,
                citations: Vec::new(),
            });
            continue;
        }

        let cite_line = render_cite_line(&section.citations);
        let header = format!("[{}:{}]\n", section.kind.as_str(), section.key);
        let header_tokens = estimate_tokens(&header);
        let cite_tokens = estimate_tokens(&cite_line);
        let has_content = !content.is_empty();
        let separator_allowance = usize::from(has_content);
        let overhead_tokens = header_tokens
            .saturating_add(cite_tokens)
            .saturating_add(separator_allowance);
        let content_tokens = estimate_tokens(&content);
        let min_tokens = overhead_tokens.saturating_add(usize::from(has_content));
        let max_tokens = overhead_tokens.saturating_add(content_tokens);

        let full_render = render_section(section.kind, &section.key, &content, &cite_line);
        let full_tokens = estimate_tokens(&full_render);
        input_tokens = input_tokens.saturating_add(full_tokens);

        prepared.push(PreparedSection {
            kind: section.kind,
            key: section.key,
            content,
            citations: section.citations,
            weight: section.weight,
            priority: section.priority,
            cite_line,
            overhead_tokens,
            min_tokens,
            max_tokens,
            full_tokens,
        });
    }

    // Canonical stable order; keys are unique, so this is a total order.
    prepared.sort_by(|left, right| {
        (left.kind.rank(), left.key.as_str()).cmp(&(right.kind.rank(), right.key.as_str()))
    });

    let mut kept = prepared;
    loop {
        let mut required = 0usize;
        let mut overflow = false;
        for item in &kept {
            match required.checked_add(item.min_tokens) {
                Some(next) => required = next,
                None => {
                    overflow = true;
                    break;
                }
            }
        }
        if overflow {
            return Err(PackError::Budget(BudgetError::Overflow));
        }
        if required <= limit {
            break;
        }
        let Some(victim_index) = kept
            .iter()
            .enumerate()
            .min_by(|(left_index, left), (right_index, right)| {
                left.priority
                    .cmp(&right.priority)
                    .then_with(|| right_index.cmp(left_index))
            })
            .map(|(index, _)| index)
        else {
            break;
        };
        let victim = kept.remove(victim_index);
        dropped.push(DroppedSection {
            kind: victim.kind,
            key: victim.key,
            reason: DropReason::Budget,
            tokens: victim.full_tokens,
            citations: victim.citations,
        });
    }

    // Cache-stable two-stage allocation.
    //
    // The cacheable stable group (`system`/`instructions`/`files`) is
    // allocated first from a group share that depends only on the budget, the
    // section minimums and the weights — never on volatile bodies or their
    // caps. Volatile sections then receive whatever budget remains. This keeps
    // the rendered stable prefix byte-identical (and its fingerprint
    // unchanged) when only volatile content such as the query changes, even
    // under budget pressure.
    let stable_count = kept.iter().take_while(|item| item.kind.cacheable()).count();
    let required: usize = kept
        .iter()
        .try_fold(0usize, |total, item| total.checked_add(item.min_tokens))
        .ok_or(PackError::Budget(BudgetError::Overflow))?;
    let remainder = limit - required;
    let stable_weight: u128 = kept[..stable_count]
        .iter()
        .map(|item| u128::from(item.weight))
        .sum();
    let volatile_weight: u128 = kept[stable_count..]
        .iter()
        .map(|item| u128::from(item.weight))
        .sum();
    let stable_share = stable_group_share(remainder, stable_weight, volatile_weight);

    let mut allocations: Vec<usize> = Vec::with_capacity(kept.len());
    let mut stable_extra_used = 0usize;
    if stable_count > 0 {
        let stable_min_total: usize = kept[..stable_count]
            .iter()
            .map(|item| item.min_tokens)
            .sum();
        let group_budget = TokenBudget::new(stable_min_total + stable_share)?;
        let plan = allocate_budget(group_budget, &allocation_requests(&kept[..stable_count]))?;
        let used = plan.total_allocated();
        stable_extra_used = used - stable_min_total;
        allocations.extend(
            plan.allocations
                .into_iter()
                .map(|allocation| allocation.tokens),
        );
    }
    if stable_count < kept.len() {
        let volatile_min_total: usize = kept[stable_count..]
            .iter()
            .map(|item| item.min_tokens)
            .sum();
        // Volatile sections get everything the stable group did not use. That
        // amount depends only on stable inputs, so volatile content can never
        // change the stable prefix.
        let volatile_extra = remainder - stable_extra_used;
        let group_budget = TokenBudget::new(volatile_min_total + volatile_extra)?;
        let plan = allocate_budget(group_budget, &allocation_requests(&kept[stable_count..]))?;
        allocations.extend(
            plan.allocations
                .into_iter()
                .map(|allocation| allocation.tokens),
        );
    }

    let mut out = String::new();
    let mut rendered_sections: Vec<PackedSection> = Vec::new();
    let mut cacheable_prefix_end = 0usize;
    let mut truncated_omitted_tokens = 0usize;
    let mut citations_kept = 0usize;

    for (item, allocated_tokens) in kept.into_iter().zip(allocations) {
        let allowance = allocated_tokens.saturating_sub(item.overhead_tokens);
        let fitted = fit_text(&item.content, allowance);

        if fitted.text.is_empty() && item.citations.is_empty() && !item.content.is_empty() {
            dropped.push(DroppedSection {
                kind: item.kind,
                key: item.key,
                reason: DropReason::Budget,
                tokens: item.full_tokens,
                citations: item.citations,
            });
            continue;
        }

        let rendered = render_section(item.kind, &item.key, fitted.text, &item.cite_line);
        let rendered_tokens = estimate_tokens(&rendered);
        debug_assert!(
            rendered_tokens <= allocated_tokens,
            "rendered section {} exceeded allocation {}",
            item.key,
            allocated_tokens
        );

        if fitted.truncated {
            if let Some(continuation) = fitted.continuation {
                truncated_omitted_tokens =
                    truncated_omitted_tokens.saturating_add(continuation.omitted_tokens);
            }
        }
        citations_kept = citations_kept.saturating_add(item.citations.len());

        let packed_section = PackedSection {
            kind: item.kind,
            key: item.key,
            tokens: rendered_tokens,
            content_tokens: fitted.tokens,
            truncated: fitted.truncated,
            citations: item.citations,
        };

        out.push_str(&rendered);
        if packed_section.kind.cacheable() {
            cacheable_prefix_end = out.len();
        }
        rendered_sections.push(packed_section);
    }

    dropped.sort_by(|left, right| {
        (left.kind.rank(), left.key.as_str()).cmp(&(right.kind.rank(), right.key.as_str()))
    });

    let dropped_sections: Vec<String> = dropped
        .iter()
        .filter(|section| section.reason == DropReason::Budget)
        .map(|section| section.key.clone())
        .collect();
    let truncated_sections: Vec<String> = rendered_sections
        .iter()
        .filter(|section| section.truncated)
        .map(|section| section.key.clone())
        .collect();
    let dropped_omitted_tokens = dropped
        .iter()
        .filter(|section| section.reason == DropReason::Budget)
        .fold(0usize, |total, section| {
            total.saturating_add(section.tokens)
        });
    let continuation = PackContinuation {
        omitted_tokens: dropped_omitted_tokens.saturating_add(truncated_omitted_tokens),
        dropped_sections,
        truncated_sections,
    };

    let packed_tokens = estimate_tokens(&out);
    debug_assert!(
        packed_tokens <= limit,
        "packed tokens {packed_tokens} exceeded budget {limit}"
    );

    let prefix = &out[..cacheable_prefix_end];
    let cached_prefix_tokens = estimate_tokens(prefix);
    let prefix_fingerprint = fnv1a64(prefix.as_bytes());
    let citations_omitted = dropped.iter().fold(0usize, |total, section| {
        total.saturating_add(section.citations.len())
    });

    let mut receipt = UsageReceipt::new(input_tokens, packed_tokens)
        .with_cached_prefix_tokens(cached_prefix_tokens)
        .with_prefix_fingerprint(prefix_fingerprint);
    receipt.sections_in = total_input_sections;
    receipt.sections_out = rendered_sections.len();
    receipt.sections_dropped = dropped.len();
    receipt.sections_truncated = rendered_sections
        .iter()
        .filter(|section| section.truncated)
        .count();
    receipt.citations_in = citations_in;
    receipt.citations_kept = citations_kept;
    receipt.citations_omitted = citations_omitted;

    Ok(PackedContext {
        text: out,
        tokens: packed_tokens,
        budget: limit,
        sections: rendered_sections,
        dropped,
        continuation,
        receipt,
    })
}

fn allocation_requests(items: &[PreparedSection]) -> Vec<AllocationRequest> {
    items
        .iter()
        .map(|item| {
            AllocationRequest::new(item.key.clone(), item.weight)
                .with_min_tokens(item.min_tokens)
                .with_max_tokens(item.max_tokens)
        })
        .collect()
}

/// Extra budget granted to the cacheable stable group out of `remainder`.
///
/// Proportional to the summed group weights using two-group largest-remainder
/// rounding; ties favour the stable group. Depends only on the remainder and
/// the group weights, never on any section body or cap.
fn stable_group_share(remainder: usize, stable_weight: u128, volatile_weight: u128) -> usize {
    if remainder == 0 || stable_weight == 0 {
        return 0;
    }
    if volatile_weight == 0 {
        return remainder;
    }
    let total_weight = stable_weight.saturating_add(volatile_weight);
    let stable_numerator = remainder as u128 * stable_weight;
    let volatile_numerator = remainder as u128 * volatile_weight;
    let stable_floor = stable_numerator / total_weight;
    let volatile_floor = volatile_numerator / total_weight;
    let mut share = usize::try_from(stable_floor).unwrap_or(usize::MAX);
    if (remainder as u128) - stable_floor - volatile_floor == 1
        && stable_numerator % total_weight >= volatile_numerator % total_weight
    {
        share = share.saturating_add(1);
    }
    share.min(remainder)
}

fn render_section(kind: SectionKind, key: &str, content: &str, cite_line: &str) -> String {
    let mut out = String::with_capacity(key.len() + content.len() + cite_line.len() + 24);
    out.push('[');
    out.push_str(kind.as_str());
    out.push(':');
    out.push_str(key);
    out.push_str("]\n");
    out.push_str(content);
    if !content.is_empty() && !content.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(cite_line);
    out
}

fn render_cite_line(citations: &[Citation]) -> String {
    if citations.is_empty() {
        return String::new();
    }
    let rendered = Citation::render_list(citations);
    format!("cite: {rendered}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(limit: usize) -> TokenBudget {
        TokenBudget::new(limit).unwrap()
    }

    #[test]
    fn empty_request_renders_nothing() {
        let packed = pack_context(PackRequest::new(budget(100))).unwrap();
        assert_eq!(packed.text, "");
        assert_eq!(packed.tokens, 0);
        assert!(packed.sections.is_empty());
        assert!(packed.is_complete());
        assert_eq!(packed.receipt.input_tokens, 0);
        assert_eq!(packed.receipt.packed_tokens, 0);
        assert_eq!(packed.receipt.saved_ratio_permille(), 0);
    }

    #[test]
    fn canonical_order_is_cache_friendly() {
        let request = PackRequest::new(budget(1000))
            .with_section(Section::new(
                SectionKind::Query,
                "q",
                "how does login work?",
            ))
            .with_section(Section::new(
                SectionKind::Files,
                "src/b.ts",
                "export const b = 2;",
            ))
            .with_section(Section::new(
                SectionKind::Instructions,
                "repo",
                "Prefer small diffs.",
            ))
            .with_section(Section::new(
                SectionKind::System,
                "base",
                "You are a code assistant.",
            ))
            .with_section(Section::new(
                SectionKind::Files,
                "src/a.ts",
                "export const a = 1;",
            ));
        let packed = pack_context(request).unwrap();
        assert_eq!(
            packed.section_keys().collect::<Vec<_>>(),
            vec!["base", "repo", "src/a.ts", "src/b.ts", "q"]
        );
        assert!(packed.is_complete());
        assert!(packed.text.starts_with("[system:base]\n"));
        assert!(packed.text.ends_with("[query:q]\nhow does login work?\n"));
    }

    #[test]
    fn input_order_does_not_change_output() {
        let sections = vec![
            Section::new(SectionKind::Files, "b.rs", "fn b() {}"),
            Section::new(SectionKind::System, "sys", "system"),
            Section::new(SectionKind::Files, "a.rs", "fn a() {}"),
            Section::new(SectionKind::Query, "q", "query"),
            Section::new(SectionKind::Instructions, "ins", "instructions"),
        ];
        let mut reversed = sections.clone();
        reversed.reverse();
        let first =
            pack_context(PackRequest::new(budget(500)).with_sections(sections.clone())).unwrap();
        let second = pack_context(PackRequest::new(budget(500)).with_sections(reversed)).unwrap();
        assert_eq!(first.text, second.text);
        assert_eq!(first, second);
    }

    #[test]
    fn citations_are_retained_sorted_deduped_and_rendered() {
        let section = Section::new(SectionKind::Files, "src/a.ts", "fn a() {}")
            .with_citation(Citation::line("src/a.ts", 9))
            .with_citation(Citation::line("src/a.ts", 2))
            .with_citation(Citation::line("src/a.ts", 9));
        let packed = pack_context(PackRequest::new(budget(200)).with_section(section)).unwrap();
        assert_eq!(
            packed.sections[0].citations,
            vec![Citation::line("src/a.ts", 2), Citation::line("src/a.ts", 9)]
        );
        assert!(packed.text.contains("cite: src/a.ts:2, src/a.ts:9\n"));
        assert_eq!(packed.receipt.citations_in, 3);
        assert_eq!(packed.receipt.citations_kept, 2);
        assert_eq!(packed.receipt.citations_omitted, 0);
    }

    #[test]
    fn citations_survive_body_truncation() {
        let content = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
        let section = Section::new(SectionKind::Evidence, "ev", content)
            .with_citation(Citation::new("src/ev.rs", 4, 8));
        let packed = pack_context(PackRequest::new(budget(12)).with_section(section)).unwrap();
        assert_eq!(packed.sections.len(), 1);
        assert!(packed.sections[0].truncated);
        assert_eq!(
            packed.sections[0].citations,
            vec![Citation::new("src/ev.rs", 4, 8)]
        );
        assert!(packed.text.contains("cite: src/ev.rs:4-8\n"));
        assert!(packed.tokens <= 12);
        assert!(!packed.is_complete());
        assert_eq!(
            packed.continuation.truncated_sections,
            vec!["ev".to_string()]
        );
        assert!(packed.continuation.omitted_tokens > 0);
    }

    #[test]
    fn budget_is_never_exceeded_across_a_range() {
        let sections = vec![
            Section::new(
                SectionKind::System,
                "sys",
                "You are a precise coding assistant.",
            )
            .with_priority(250),
            Section::new(
                SectionKind::Instructions,
                "ins",
                "Follow repository conventions carefully.",
            )
            .with_priority(230),
            Section::new(
                SectionKind::Files,
                "src/a.rs",
                "fn alpha() -> u32 { 1 }\nfn beta() -> u32 { 2 }",
            )
            .with_citation(Citation::new("src/a.rs", 1, 2)),
            Section::new(
                SectionKind::Evidence,
                "ev",
                "found login handler in auth module",
            )
            .with_citation(Citation::line("src/auth.rs", 17)),
            Section::new(SectionKind::Query, "q", "Where is login validated?"),
        ];
        for limit in 1..=300 {
            let packed =
                pack_context(PackRequest::new(budget(limit)).with_sections(sections.clone()))
                    .unwrap();
            assert!(packed.tokens <= limit, "limit {limit}");
            assert_eq!(packed.tokens, estimate_tokens(&packed.text));
            assert_eq!(packed.receipt.packed_tokens, packed.tokens);
            assert_eq!(packed.sections.len() + packed.dropped.len(), sections.len());
        }
    }

    #[test]
    fn dropped_sections_retain_citations_and_metadata() {
        let request = PackRequest::new(budget(8))
            .with_section(
                Section::new(
                    SectionKind::Files,
                    "big.rs",
                    "alpha beta gamma delta epsilon zeta",
                )
                .with_citation(Citation::line("big.rs", 3)),
            )
            .with_section(Section::new(SectionKind::Query, "q", "why?"));
        let packed = pack_context(request).unwrap();
        assert!(packed.tokens <= 8);
        assert!(!packed.dropped.is_empty());
        let dropped = packed
            .dropped
            .iter()
            .find(|section| section.key == "big.rs")
            .or_else(|| packed.dropped.iter().find(|section| section.key == "q"));
        assert!(dropped.is_some());
        assert!(packed.continuation.has_more());
        assert_eq!(packed.receipt.sections_dropped, packed.dropped.len());
    }

    #[test]
    fn empty_sections_are_filtered_as_empty() {
        let request = PackRequest::new(budget(100))
            .with_section(Section::new(SectionKind::Files, "blank", "   \n\t "))
            .with_section(Section::new(SectionKind::Files, "real", "content"));
        let packed = pack_context(request).unwrap();
        assert_eq!(packed.sections.len(), 1);
        assert_eq!(packed.sections[0].key, "real");
        assert_eq!(packed.dropped.len(), 1);
        assert_eq!(packed.dropped[0].reason, DropReason::Empty);
        assert_eq!(packed.dropped[0].tokens, 0);
        assert!(packed.is_complete());
        assert_eq!(packed.receipt.sections_in, 2);
        assert_eq!(packed.receipt.sections_out, 1);
        assert_eq!(packed.receipt.sections_dropped, 1);
    }

    #[test]
    fn invalid_sections_are_rejected() {
        assert_eq!(
            pack_context(PackRequest::new(budget(10)).with_section(Section::new(
                SectionKind::Files,
                "",
                "x"
            ))),
            Err(PackError::InvalidKey { key: String::new() })
        );
        assert_eq!(
            pack_context(PackRequest::new(budget(10)).with_section(Section::new(
                SectionKind::Files,
                "a\nb",
                "x"
            ))),
            Err(PackError::InvalidKey { key: "a\nb".into() })
        );
        assert_eq!(
            pack_context(
                PackRequest::new(budget(10))
                    .with_section(Section::new(SectionKind::Files, "a", "x"))
                    .with_section(Section::new(SectionKind::Files, "a", "y"))
            ),
            Err(PackError::DuplicateKey("a".into()))
        );
        assert_eq!(
            pack_context(
                PackRequest::new(budget(10))
                    .with_section(Section::new(SectionKind::Files, "a", "x").with_weight(0))
            ),
            Err(PackError::ZeroWeight { key: "a".into() })
        );
    }

    #[test]
    fn query_changes_leave_stable_prefix_and_fingerprint_identical() {
        let base_sections = vec![
            Section::new(SectionKind::System, "base", "You are a code assistant."),
            Section::new(SectionKind::Instructions, "repo", "Prefer tests."),
            Section::new(SectionKind::Files, "src/a.rs", "fn a() {}")
                .with_citation(Citation::line("src/a.rs", 1)),
        ];
        let first = pack_context(
            PackRequest::new(budget(300))
                .with_sections(base_sections.clone())
                .with_section(Section::new(SectionKind::Query, "q", "first question")),
        )
        .unwrap();
        let second = pack_context(
            PackRequest::new(budget(300))
                .with_sections(base_sections)
                .with_section(Section::new(
                    SectionKind::Query,
                    "q",
                    "a completely different and much longer question",
                )),
        )
        .unwrap();
        let prefix_end = first.text.find("[query:q]").unwrap();
        assert_eq!(first.text[..prefix_end], second.text[..prefix_end]);
        assert_eq!(first.prefix_fingerprint(), second.prefix_fingerprint());
        assert_eq!(
            first.receipt.cached_prefix_tokens,
            second.receipt.cached_prefix_tokens
        );
        assert!(first.receipt.cached_prefix_tokens > 0);
        assert!(first.receipt.cached_prefix_tokens <= first.tokens);
    }

    #[test]
    fn query_changes_do_not_change_stable_prefix_under_budget_pressure() {
        let long_file: String = (0..60)
            .map(|index| format!("pub fn line_{index}() -> usize {{ {index} }}\n"))
            .collect();
        let build = |query: &str| {
            PackRequest::new(budget(100))
                .with_section(Section::new(
                    SectionKind::System,
                    "sys",
                    "system prompt here",
                ))
                .with_section(Section::new(
                    SectionKind::Files,
                    "src/lib.rs",
                    long_file.clone(),
                ))
                .with_section(Section::new(
                    SectionKind::Evidence,
                    "ev",
                    "an evidence snippet",
                ))
                .with_section(Section::new(SectionKind::Query, "q", query))
        };
        let short = pack_context(build("why?")).unwrap();
        let long = pack_context(build(
            &"why is this happening and what should we do? ".repeat(4),
        ))
        .unwrap();

        assert!(short.tokens <= 100);
        assert!(long.tokens <= 100);
        // Under pressure the file section must be truncated, otherwise this
        // would not be exercising cap redistribution.
        let short_file = short
            .sections
            .iter()
            .find(|section| section.key == "src/lib.rs")
            .unwrap();
        let long_file_section = long
            .sections
            .iter()
            .find(|section| section.key == "src/lib.rs")
            .unwrap();
        assert!(short_file.truncated);
        assert_eq!(short_file.tokens, long_file_section.tokens);

        let short_prefix_end = short.text.find("[evidence:ev]").unwrap();
        let long_prefix_end = long.text.find("[evidence:ev]").unwrap();
        assert_eq!(
            &short.text[..short_prefix_end],
            &long.text[..long_prefix_end]
        );
        assert_eq!(short.prefix_fingerprint(), long.prefix_fingerprint());
        assert_eq!(
            short.receipt.cached_prefix_tokens,
            long.receipt.cached_prefix_tokens
        );
    }

    #[test]
    fn from_snippet_preserves_citations() {
        let snippet =
            Snippet::new("snip-1", "evidence body").with_citation(Citation::new("src/x.rs", 3, 5));
        let section = Section::from_snippet(snippet);
        assert_eq!(section.kind, SectionKind::Evidence);
        assert_eq!(section.key, "snip-1");
        assert_eq!(section.citations.len(), 1);
    }

    #[test]
    fn equal_weights_share_remaining_budget() {
        let request = PackRequest::new(budget(120))
            .with_section(Section::new(SectionKind::Files, "a", "a".repeat(400)))
            .with_section(Section::new(SectionKind::Files, "b", "b".repeat(400)));
        let packed = pack_context(request).unwrap();
        assert_eq!(packed.sections.len(), 2);
        let left = packed.sections[0].tokens;
        let right = packed.sections[1].tokens;
        assert!(left.abs_diff(right) <= 2, "left={left} right={right}");
        assert!(packed.tokens <= 120);
    }
}
