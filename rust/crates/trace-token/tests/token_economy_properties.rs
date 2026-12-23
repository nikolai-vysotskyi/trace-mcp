// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Deterministic property tests for trace-token.
//!
//! No external property-testing crate is used: a fixed-seed SplitMix64
//! generator produces reproducible inputs, so failures are always replayable
//! and CI stays offline.

use std::collections::BTreeSet;

use trace_token::{
    allocate_budget, collapse_snippets, estimate_tokens, fit_text, pack_context, split_text,
    AllocationRequest, BudgetError, Citation, DedupeConfig, PackRequest, Section, SectionKind,
    Snippet, SplitError, TokenBudget,
};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        (self.next_u64() % bound as u64) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    fn bool(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }
}

const CHAR_POOL: &[char] = &[
    'a', 'b', 'z', 'A', 'Z', '0', '9', '_', ' ', '\t', '\n', '\r', '{', '}', '(', ')', ';', ':',
    '.', ',', '"', '\'', '-', '=', '+', '/', '*', '\\', 'é', 'ф', 'ж', 'ñ', 'α', 'β', '你', '好',
    '世', '界', 'か', 'な', '한', '글', '😀', '🚀', '🎉', '—', '…', '\u{0301}', '\u{200D}',
    '\u{FE0F}',
];

fn random_text(rng: &mut Rng, max_len: usize) -> String {
    let len = rng.below(max_len + 1);
    let mut out = String::new();
    for _ in 0..len {
        out.push(*rng.pick(CHAR_POOL));
    }
    out
}

#[test]
fn estimate_is_deterministic_over_random_unicode() {
    let mut rng = Rng::new(0xC0FFEE);
    for _ in 0..500 {
        let text = random_text(&mut rng, 80);
        let first = estimate_tokens(&text);
        let second = estimate_tokens(&text.clone());
        assert_eq!(first, second);
        if text.is_empty() {
            assert_eq!(first, 0);
        } else {
            assert!(first >= 1);
        }
        // O(n) bound sanity: an estimate cannot exceed code points * 2 tokens.
        let upper = text.chars().count() * 2;
        assert!(first <= upper.max(1), "{first} > {upper} for {text:?}");
    }
}

#[test]
fn estimate_is_monotonic_and_subadditive() {
    let mut rng = Rng::new(0x1234_5678);
    for _ in 0..300 {
        let left = random_text(&mut rng, 40);
        let right = random_text(&mut rng, 40);
        let mut joined = left.clone();
        let left_tokens = estimate_tokens(&left);
        joined.push_str(&right);
        let joined_tokens = estimate_tokens(&joined);
        assert!(joined_tokens >= left_tokens);
        assert!(joined_tokens <= left_tokens + estimate_tokens(&right));
        assert!(estimate_tokens(&right) <= joined_tokens);
    }
}

#[test]
fn fit_text_always_bounded_and_prefix_and_resumable() {
    let mut rng = Rng::new(0xABCD_EF01);
    for _ in 0..500 {
        let text = random_text(&mut rng, 120);
        let budget = rng.below(40);
        let fitted = fit_text(&text, budget);
        assert!(fitted.tokens <= budget);
        assert_eq!(fitted.tokens, estimate_tokens(fitted.text));
        assert!(text.starts_with(fitted.text));
        match fitted.continuation {
            Some(continuation) => {
                assert!(fitted.truncated);
                assert!(continuation.has_more());
                assert!(text.is_char_boundary(continuation.next_byte));
                let rest = continuation.resume(&text).unwrap();
                assert_eq!(format!("{}{}", fitted.text, rest), text);
                assert_eq!(rest.len(), continuation.omitted_bytes);
                assert_eq!(estimate_tokens(rest), continuation.omitted_tokens);
                assert_eq!(continuation.boundary, fitted.boundary);
            }
            None => {
                assert!(!fitted.truncated);
                assert_eq!(fitted.text, text);
            }
        }
    }
}

#[test]
fn split_text_round_trips_for_random_inputs() {
    let mut rng = Rng::new(0x0BAD_F00D);
    for _ in 0..300 {
        let text = random_text(&mut rng, 200);
        let budget = 1 + rng.below(30);
        match split_text(&text, budget) {
            Ok(chunks) => {
                assert_eq!(chunks.concat(), text);
                for chunk in &chunks {
                    assert!(!chunk.is_empty());
                    assert!(estimate_tokens(chunk) <= budget);
                }
                if text.is_empty() {
                    assert!(chunks.is_empty());
                }
            }
            Err(SplitError::BudgetTooSmall {
                required_tokens,
                budget: reported,
            }) => {
                assert_eq!(reported, budget);
                assert!(required_tokens > budget);
                // A too-small budget fails on the first chunk whose leading
                // scalar cannot fit, which may be later in the text.
                assert!(
                    text.chars()
                        .any(|c| estimate_tokens(c.to_string().as_str()) > budget),
                    "no scalar in {text:?} exceeds budget {budget}"
                );
                let first = text.chars().next().expect("non-empty text");
                assert!(estimate_tokens(first.to_string().as_str()) >= 1);
            }
            Err(other) => panic!("unexpected split error: {other}"),
        }
    }
}

#[test]
fn allocate_budget_never_overspends_and_is_order_stable() {
    let mut rng = Rng::new(0x5555_AAAA);
    for _ in 0..400 {
        let count = rng.below(8);
        let mut requests = Vec::with_capacity(count);
        for index in 0..count {
            let min_tokens = rng.below(20);
            let max_tokens = min_tokens + rng.below(80);
            requests.push(
                AllocationRequest::new(format!("s{index}"), (1 + rng.below(9)) as u32)
                    .with_min_tokens(min_tokens)
                    .with_max_tokens(max_tokens),
            );
        }
        let limit = 1 + rng.below(400);
        let budget = TokenBudget::new(limit).unwrap();
        match allocate_budget(budget, &requests) {
            Ok(plan) => {
                assert!(plan.total_allocated() <= limit);
                assert_eq!(plan.unallocated, limit - plan.total_allocated());
                for (request, allocation) in requests.iter().zip(plan.allocations.iter()) {
                    assert_eq!(request.key, allocation.key);
                    assert!(allocation.tokens >= request.min_tokens);
                    assert!(allocation.tokens <= request.max_tokens);
                }
                let again = allocate_budget(budget, &requests).unwrap();
                assert_eq!(plan, again);
            }
            Err(BudgetError::InsufficientBudget {
                required,
                available,
            }) => {
                assert!(required > available);
                assert_eq!(available, limit);
                assert_eq!(
                    required,
                    requests.iter().map(|r| r.min_tokens).sum::<usize>()
                );
            }
            Err(other) => panic!("unexpected allocation error: {other}"),
        }
    }
}

const KINDS: &[SectionKind] = &[
    SectionKind::System,
    SectionKind::Instructions,
    SectionKind::Files,
    SectionKind::Evidence,
    SectionKind::Other,
    SectionKind::Query,
];

fn random_sections(rng: &mut Rng) -> Vec<Section> {
    let count = rng.below(14);
    let mut sections = Vec::with_capacity(count);
    for index in 0..count {
        let kind = *rng.pick(KINDS);
        let mut section = Section::new(
            kind,
            format!("key-{index:02}-{}", rng.below(5)),
            random_text(rng, 160),
        )
        .with_weight((1 + rng.below(6)) as u32)
        .with_priority(rng.below(256) as u8);
        if rng.bool() {
            let citations = rng.below(4);
            for _ in 0..citations {
                section = section.with_citation(Citation::new(
                    format!("src/file_{}.rs", rng.below(6)),
                    rng.below(40) as u32 + 1,
                    rng.below(50) as u32 + 1,
                ));
            }
        }
        sections.push(section);
    }
    sections
}

#[test]
fn pack_respects_budget_and_conserves_sections() {
    let mut rng = Rng::new(0xDEAD_BEEF);
    for _ in 0..250 {
        let sections = random_sections(&mut rng);
        let limit = 1 + rng.below(600);
        let budget = TokenBudget::new(limit).unwrap();
        let packed = pack_context(PackRequest::new(budget).with_sections(sections.clone()))
            .expect("valid random request");

        assert!(packed.tokens <= limit, "tokens {} > {limit}", packed.tokens);
        assert_eq!(packed.tokens, estimate_tokens(&packed.text));
        assert_eq!(packed.budget, limit);
        assert!(packed.receipt.cached_prefix_tokens <= packed.tokens);
        assert!(packed.receipt.sections_out + packed.receipt.sections_dropped == sections.len());
        assert_eq!(packed.sections.len() + packed.dropped.len(), sections.len());
        let section_token_sum: usize = packed.sections.iter().map(|s| s.tokens).sum();
        // Per-section estimates round up independently, so their sum bounds
        // the whole-text estimate from above and overshoots by < one token per
        // section.
        assert!(packed.tokens <= section_token_sum);
        assert!(section_token_sum <= packed.tokens + packed.sections.len());
        assert!(packed
            .sections
            .iter()
            .all(|section| section.tokens <= limit));

        // Canonical order: kinds non-decreasing, keys ascending within a kind.
        let order: Vec<(u8, &str)> = packed
            .sections
            .iter()
            .map(|section| (section.kind.rank(), section.key.as_str()))
            .collect();
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(order, sorted);

        // Every dropped budget section is reported for continuation.
        let budget_dropped: Vec<&str> = packed
            .dropped
            .iter()
            .filter(|section| section.reason == trace_token::DropReason::Budget)
            .map(|section| section.key.as_str())
            .collect();
        assert_eq!(budget_dropped, packed.continuation.dropped_sections);

        // Deterministic on repeat.
        let again = pack_context(PackRequest::new(budget).with_sections(sections)).unwrap();
        assert_eq!(packed, again);
    }
}

#[test]
fn pack_output_is_invariant_to_section_input_order() {
    let mut rng = Rng::new(0x77AA_33CC);
    for _ in 0..120 {
        let sections = random_sections(&mut rng);
        let mut shuffled = sections.clone();
        for index in (1..shuffled.len()).rev() {
            let swap = rng.below(index + 1);
            shuffled.swap(index, swap);
        }
        let limit = 1 + rng.below(600);
        let budget = TokenBudget::new(limit).unwrap();
        let first = pack_context(PackRequest::new(budget).with_sections(sections.clone())).unwrap();
        let second = pack_context(PackRequest::new(budget).with_sections(shuffled)).unwrap();
        assert_eq!(first.text, second.text);
        assert_eq!(first.sections, second.sections);
        assert_eq!(first.dropped, second.dropped);
        assert_eq!(first.receipt, second.receipt);
        assert_eq!(first.continuation, second.continuation);
    }
}

#[test]
fn collapse_is_deterministic_and_retains_every_citation() {
    let mut rng = Rng::new(0x2468_ACE0);
    let config = DedupeConfig::default();
    for _ in 0..120 {
        let count = rng.below(12);
        let mut snippets = Vec::with_capacity(count);
        let mut bodies: Vec<String> = Vec::new();
        for index in 0..count {
            let body = if !bodies.is_empty() && rng.bool() {
                bodies[rng.below(bodies.len())].clone()
            } else {
                let generated = random_text(&mut rng, 90);
                bodies.push(generated.clone());
                generated
            };
            let mut snippet = Snippet::new(format!("snip-{index}"), body);
            let citations = rng.below(3);
            for _ in 0..citations {
                snippet = snippet.with_citation(Citation::line(
                    format!("src/f{}.rs", rng.below(4)),
                    rng.below(50) as u32 + 1,
                ));
            }
            snippets.push(snippet);
        }

        let mut expected_citations: BTreeSet<(String, u32, u32)> = BTreeSet::new();
        let mut expected_ids: BTreeSet<String> = BTreeSet::new();
        for snippet in &snippets {
            expected_ids.insert(snippet.id.clone());
            for citation in &snippet.citations {
                expected_citations.insert((
                    citation.path().to_string(),
                    citation.start_line(),
                    citation.end_line(),
                ));
            }
        }

        let result = collapse_snippets(snippets.clone(), &config);
        let again = collapse_snippets(snippets, &config);
        assert_eq!(result, again);

        let mut actual_citations = BTreeSet::new();
        let mut actual_ids = BTreeSet::new();
        let mut total_occurrences = 0usize;
        for collapsed in &result.snippets {
            actual_ids.insert(collapsed.snippet.id.clone());
            for merged in &collapsed.merged_ids {
                assert!(actual_ids.insert(merged.clone()), "duplicate id {merged}");
            }
            total_occurrences += collapsed.occurrences;
            assert_eq!(collapsed.occurrences, 1 + collapsed.merged_ids.len());
            for citation in &collapsed.snippet.citations {
                // Duplicates within one representative are already ruled out
                // by the sorted/deduped check below; different representatives
                // may legitimately share a citation.
                actual_citations.insert((
                    citation.path().to_string(),
                    citation.start_line(),
                    citation.end_line(),
                ));
            }
            // Representative citations are sorted.
            let mut sorted = collapsed.snippet.citations.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted, collapsed.snippet.citations);
        }
        assert_eq!(actual_citations, expected_citations);
        assert_eq!(actual_ids, expected_ids);
        assert_eq!(total_occurrences, result.stats.input_snippets);
        assert_eq!(
            result.stats.kept_snippets + result.stats.collapsed_snippets,
            result.stats.input_snippets
        );
    }
}

#[test]
fn receipt_ratios_stay_in_range_for_random_packs() {
    let mut rng = Rng::new(0x1357_9BDF);
    for _ in 0..100 {
        let sections = random_sections(&mut rng);
        let budget = TokenBudget::new(1 + rng.below(500)).unwrap();
        let packed = pack_context(PackRequest::new(budget).with_sections(sections)).unwrap();
        assert!(packed.receipt.saved_ratio_permille() <= 1000);
        assert!(packed.receipt.cache_hit_ratio_permille() <= 1000);
        assert_eq!(
            packed.receipt.uncached_tokens() + packed.receipt.cached_prefix_tokens,
            packed.receipt.packed_tokens
        );
        assert_eq!(
            packed.receipt.saved_tokens(),
            packed
                .receipt
                .input_tokens
                .saturating_sub(packed.receipt.packed_tokens)
        );
    }
}
