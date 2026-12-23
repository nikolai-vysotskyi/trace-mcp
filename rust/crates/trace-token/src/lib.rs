// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! # trace-token
//!
//! Token-aware context economy for trace-mcp, with no runtime dependencies
//! beyond `std` and no network access.
//!
//! The crate provides a small pipeline for preparing LLM context under a
//! deterministic token budget:
//!
//! 1. [`estimate_tokens`] — deterministic fixed-point token estimation
//!    (see [`tokens`] for the method and its limits).
//! 2. [`collapse_snippets`] — exact and near-duplicate snippet collapse with
//!    citation retention (see [`dedupe`]).
//! 3. [`pack_context`] — canonical cache-friendly ordering, budget allocation
//!    across sections, stable compact rendering, truncation and continuation
//!    metadata (see [`pack`] and [`budget`]).
//! 4. [`truncate_response`] / [`split_text`] — token-bounded response
//!    truncation and chunking with continuation offsets (see [`truncate`]).
//! 5. [`UsageReceipt`] — input/cached/saved estimates and pack counters
//!    (see [`receipt`]).
//!
//! ## Determinism and cache-friendliness
//!
//! Every function is deterministic: no floating point, no randomized hashing,
//! no time or environment input. Sections render in canonical
//! `system → instructions → files → evidence → other → query` order with keys
//! as deterministic tie-breakers, and budget allocation is two-stage: the
//! cacheable group (`system`/`instructions`/`files`) receives a share based
//! only on the budget, section minimums and group weights, and volatile
//! sections (`evidence`/`other`/`query`) receive whatever remains. The stable
//! prefix is therefore invariant to input order and stays byte-identical (same
//! [`PackedContext::prefix_fingerprint`]) when only volatile bodies such as
//! the query change, even under budget pressure. [`UsageReceipt`] reports
//! cacheable prefix tokens.
//!
//! ## End-to-end example
//!
//! ```
//! use trace_token::{
//!     collapse_snippets, pack_context, Citation, DedupeConfig, PackRequest, Section, Snippet,
//!     TokenBudget,
//! };
//!
//! let snippets = vec![
//!     Snippet::new("hit-1", "fn login(user: &str) { validate(user); }")
//!         .with_citation(Citation::line("src/auth.rs", 10)),
//!     Snippet::new("hit-2", "fn login(user: &str) { validate(user); }")
//!         .with_citation(Citation::line("src/auth.rs", 42)),
//!     Snippet::new("hit-3", "fn logout() {}").with_citation(Citation::line("src/auth.rs", 80)),
//! ];
//! let collapsed = collapse_snippets(snippets, &DedupeConfig::default());
//! assert_eq!(collapsed.snippets.len(), 2);
//!
//! let mut request = PackRequest::new(TokenBudget::new(120).unwrap())
//!     .with_section(Section::new(
//!         trace_token::SectionKind::System,
//!         "base",
//!         "You are a precise code assistant.",
//!     ));
//! for collapsed_snippet in &collapsed.snippets {
//!     request = request.with_section(Section::from_snippet(collapsed_snippet.snippet.clone()));
//! }
//! request = request.with_section(Section::new(
//!     trace_token::SectionKind::Query,
//!     "q",
//!     "How does login validate users?",
//! ));
//! let packed = pack_context(request).unwrap();
//! assert!(packed.tokens <= 120);
//! assert!(packed.text.starts_with("[system:base]\n"));
//! assert_eq!(packed.receipt.packed_tokens, packed.tokens);
//! // Both citations from the collapsed duplicate survive on the representative.
//! assert_eq!(packed.sections[1].citations.len(), 2);
//! ```
//!
//! ## Limits and integration notes
//!
//! - Token counts are estimates (documented in [`tokens`]); leave headroom for
//!   strict provider limits.
//! - Near-duplicate detection uses bottom-k MinHash sketches of normalized
//!   character 4-grams; it is deterministic and bounded-memory, not a semantic
//!   equivalence oracle.
//! - Packing reserves a conservative separator token per content section, so
//!   rendered output may leave a few tokens unused.
//! - See `README.md` in the crate for method, limits, benchmarks and
//!   integration guidance.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod budget;
pub mod citation;
pub mod dedupe;
pub mod pack;
pub mod receipt;
pub mod tokens;
pub mod truncate;

pub use budget::{
    allocate_budget, AllocationPlan, AllocationRequest, BudgetError, SectionAllocation, TokenBudget,
};
pub use citation::{normalize_citations, Citation};
pub use dedupe::{
    collapse_snippets, CollapseResult, CollapseStats, CollapsedSnippet, DedupeConfig, DedupeError,
    Snippet, DEFAULT_SIMILARITY_MILLI, DEFAULT_SKETCH_SIZE, MAX_SKETCH_SIZE, MIN_SKETCH_SIZE,
};
pub use pack::{
    pack_context, DropReason, DroppedSection, PackContinuation, PackError, PackRequest,
    PackedContext, PackedSection, Section, SectionKind,
};
pub use receipt::UsageReceipt;
pub use tokens::{estimate_tokens, UNITS_PER_TOKEN};
pub use truncate::{
    fit_text, split_text, truncate_response, Continuation, SplitError, TruncatedText,
    TruncationBoundary,
};
