// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Edge-case tests: empty inputs, invalid budgets, malformed keys, unicode
//! corner cases and large inputs.

use trace_token::{
    allocate_budget, collapse_snippets, estimate_tokens, fit_text, pack_context, split_text,
    truncate_response, AllocationRequest, BudgetError, Citation, DedupeConfig, PackError,
    PackRequest, Section, SectionKind, Snippet, SplitError, TokenBudget, TruncationBoundary,
};

#[test]
fn empty_inputs_are_handled_everywhere() {
    assert_eq!(estimate_tokens(""), 0);
    assert_eq!(fit_text("", 0).text, "");
    assert_eq!(split_text("", 1), Ok(vec![]));
    assert_eq!(
        truncate_response("", TokenBudget::new(1).unwrap()).tokens,
        0
    );

    let collapsed = collapse_snippets(Vec::new(), &DedupeConfig::default());
    assert!(collapsed.snippets.is_empty());
    assert_eq!(collapsed.stats, Default::default());

    let packed = pack_context(PackRequest::new(TokenBudget::new(1).unwrap())).unwrap();
    assert_eq!(packed.text, "");
    assert_eq!(packed.tokens, 0);
    assert!(packed.is_complete());
    assert!(packed.continuation.omitted_tokens == 0);
    assert!(packed.sections.is_empty());
    assert!(packed.dropped.is_empty());

    let plan = allocate_budget(TokenBudget::new(13).unwrap(), &[]).unwrap();
    assert_eq!(plan.unallocated, 13);
    assert_eq!(plan.total_allocated(), 0);
}

#[test]
fn invalid_budgets_are_rejected_or_saturated() {
    assert_eq!(TokenBudget::new(0), Err(BudgetError::ZeroLimit));

    let requests = vec![
        AllocationRequest::new("a", 1).with_min_tokens(5),
        AllocationRequest::new("b", 1).with_min_tokens(5),
    ];
    assert_eq!(
        allocate_budget(TokenBudget::new(1).unwrap(), &requests),
        Err(BudgetError::InsufficientBudget {
            required: 10,
            available: 1
        })
    );

    assert_eq!(split_text("anything", 0), Err(SplitError::ZeroBudget));
    assert_eq!(split_text("你好", 0), Err(SplitError::ZeroBudget));
    assert_eq!(
        split_text("😀", 1),
        Err(SplitError::BudgetTooSmall {
            required_tokens: 2,
            budget: 1
        })
    );

    // Unlimited budget behaves like plain text fitting.
    let huge = TokenBudget::new(usize::MAX).unwrap();
    let text = "complete text stays intact";
    let fitted = truncate_response(text, huge);
    assert_eq!(fitted.text, text);
    assert!(!fitted.truncated);
    assert_eq!(fitted.tokens, estimate_tokens(text));

    let packed = pack_context(PackRequest::new(huge).with_section(Section::new(
        SectionKind::Files,
        "f",
        text,
    )))
    .unwrap();
    assert_eq!(packed.tokens, estimate_tokens(&packed.text));
    assert!(packed.is_complete());
}

#[test]
fn minimum_budget_of_one_token_never_overflows_or_leaks_text() {
    for limit in 1..=6usize {
        let request = PackRequest::new(TokenBudget::new(limit).unwrap())
            .with_section(
                Section::new(SectionKind::Files, "a", "alpha beta gamma delta epsilon")
                    .with_citation(Citation::line("a.rs", 1)),
            )
            .with_section(Section::new(SectionKind::Query, "q", "why?"));
        let packed = pack_context(request).unwrap();
        assert!(packed.tokens <= limit);
        assert_eq!(packed.tokens, estimate_tokens(&packed.text));
        assert!(packed.receipt.sections_out + packed.receipt.sections_dropped == 2);
    }
}

#[test]
fn sections_with_only_citations_render_without_a_body() {
    let request = PackRequest::new(TokenBudget::new(100).unwrap()).with_section(
        Section::new(SectionKind::Evidence, "ev", "")
            .with_citation(Citation::new("src/x.rs", 4, 9)),
    );
    let packed = pack_context(request).unwrap();
    assert_eq!(packed.sections.len(), 1);
    assert_eq!(packed.text, "[evidence:ev]\ncite: src/x.rs:4-9\n");
    assert_eq!(packed.sections[0].content_tokens, 0);
    assert!(!packed.sections[0].truncated);
    assert_eq!(packed.sections[0].citations.len(), 1);
}

#[test]
fn invalid_keys_and_weights_are_reported_without_panicking() {
    for bad in ["", "line\nbreak", "tab\tkey", "nul\0key", "del\u{7f}"] {
        let error = pack_context(
            PackRequest::new(TokenBudget::new(50).unwrap()).with_section(Section::new(
                SectionKind::Files,
                bad,
                "content",
            )),
        )
        .unwrap_err();
        assert_eq!(
            error,
            PackError::InvalidKey {
                key: bad.to_string()
            }
        );
        assert!(!error.to_string().is_empty());
    }

    let duplicate = pack_context(
        PackRequest::new(TokenBudget::new(50).unwrap())
            .with_section(Section::new(SectionKind::Files, "same", "one"))
            .with_section(Section::new(SectionKind::Evidence, "same", "two")),
    );
    assert_eq!(duplicate, Err(PackError::DuplicateKey("same".into())));

    let zero_weight = pack_context(
        PackRequest::new(TokenBudget::new(50).unwrap())
            .with_section(Section::new(SectionKind::Files, "k", "one").with_weight(0)),
    );
    assert_eq!(zero_weight, Err(PackError::ZeroWeight { key: "k".into() }));

    let allocation = allocate_budget(
        TokenBudget::new(50).unwrap(),
        &[AllocationRequest::new("k", 0)],
    );
    assert_eq!(allocation, Err(BudgetError::ZeroWeight { index: 0 }));

    let bad_range = allocate_budget(
        TokenBudget::new(50).unwrap(),
        &[AllocationRequest::new("k", 1)
            .with_min_tokens(20)
            .with_max_tokens(19)],
    );
    assert_eq!(
        bad_range,
        Err(BudgetError::InvalidRange {
            index: 0,
            min_tokens: 20,
            max_tokens: 19
        })
    );

    let overflow = allocate_budget(
        TokenBudget::new(50).unwrap(),
        &[
            AllocationRequest::new("a", 1).with_min_tokens(usize::MAX),
            AllocationRequest::new("b", 1).with_min_tokens(1),
        ],
    );
    assert_eq!(overflow, Err(BudgetError::Overflow));
}

#[test]
fn unicode_keys_combining_marks_and_zwj_emoji_are_safe() {
    let keys = [
        "файл/тест.rs",
        "文件/索引.ts",
        "emoji-😀-key",
        "e\u{0301}clair",
    ];
    let mut request = PackRequest::new(TokenBudget::new(400).unwrap());
    for key in keys {
        request = request.with_section(
            Section::new(
                SectionKind::Files,
                key,
                "abc 你好 😀 e\u{0301} \u{200D} end",
            )
            .with_citation(Citation::line(key, 1)),
        );
    }
    let packed = pack_context(request).unwrap();
    assert_eq!(packed.sections.len(), keys.len());
    assert!(packed.is_complete());
    assert!(packed.tokens <= 400);
    assert!(packed.text.contains("[files:файл/тест.rs]"));
    assert!(packed.text.contains("cite: emoji-😀-key:1"));

    // Truncating inside multi-scalar graphemes still yields valid UTF-8.
    let text = "👨‍👩‍👧‍👦 \u{1F1FA}\u{1F1E6} e\u{0301}\u{0302} 界";
    for budget in 0..=30 {
        let fitted = fit_text(text, budget);
        assert!(fitted.tokens <= budget);
        assert!(text.starts_with(fitted.text));
        if let Some(continuation) = fitted.continuation {
            assert!(text.is_char_boundary(continuation.next_byte));
            assert_eq!(
                format!("{}{}", fitted.text, &text[continuation.next_byte..]),
                text
            );
        }
    }
}

#[test]
fn control_and_line_separator_characters_in_content_truncate_by_line() {
    let text = "first\r\nsecond\r\nthird\r\nfourth\r\nfifth";
    let fitted = fit_text(text, 5);
    assert_eq!(fitted.tokens, 5);
    assert!(fitted.truncated);
    assert_eq!(fitted.boundary, TruncationBoundary::Line);
    assert!(fitted.text.ends_with('\n'));
    assert!(text.starts_with(fitted.text));
}

#[test]
fn huge_input_estimation_split_and_pack_complete() {
    let line = "pub fn handler(input: &str) -> usize { input.trim().len().saturating_mul(2) }\n";
    let huge = line.repeat(40_000); // ~3.1 MB
    assert!(huge.len() > 3_000_000);

    let tokens = estimate_tokens(&huge);
    assert!(tokens > 500_000, "unexpectedly low estimate {tokens}");
    assert!(tokens < 3_000_000, "unexpectedly high estimate {tokens}");

    let chunks = split_text(&huge, 500).unwrap();
    assert_eq!(chunks.concat(), huge);
    assert!(chunks.len() > 1_000);
    assert!(chunks
        .iter()
        .all(|chunk| !chunk.is_empty() && estimate_tokens(chunk) <= 500));

    // A huge section is truncated to budget; the fitting cut stops at the
    // budget (the returned prefix stays tiny), while the continuation's
    // omitted totals are computed over the suffix in one linear pass.
    let fitted = fit_text(&huge, 120);
    assert!(fitted.tokens <= 120);
    assert!(fitted.text.len() < 4_096);
    assert!(fitted.truncated);
    let continuation = fitted.continuation.unwrap();
    assert_eq!(continuation.omitted_bytes, huge.len() - fitted.text.len());
    assert!(continuation.omitted_tokens > 500_000);

    let packed = pack_context(
        PackRequest::new(TokenBudget::new(300).unwrap())
            .with_section(Section::new(
                SectionKind::System,
                "sys",
                "stable system prompt",
            ))
            .with_section(
                Section::new(SectionKind::Files, "huge.rs", huge.clone())
                    .with_citation(Citation::line("huge.rs", 1)),
            )
            .with_section(Section::new(SectionKind::Query, "q", "summarize huge.rs")),
    )
    .unwrap();
    assert!(packed.tokens <= 300);
    assert_eq!(packed.tokens, estimate_tokens(&packed.text));
    assert_eq!(packed.continuation.truncated_sections, vec!["huge.rs"]);
    assert!(packed.continuation.omitted_tokens > 500_000);
    assert!(packed.text.contains("cite: huge.rs:1\n"));
}

#[test]
fn many_sections_pack_deterministically_under_pressure() {
    let mut sections = Vec::new();
    for index in 0..2_000usize {
        let kind = match index % 4 {
            0 => SectionKind::Files,
            1 => SectionKind::Evidence,
            2 => SectionKind::Other,
            _ => SectionKind::Instructions,
        };
        sections.push(
            Section::new(
                kind,
                format!("sec-{index:04}"),
                format!("content for section {index} with repeated filler words"),
            )
            .with_citation(Citation::line(format!("src/f{}.rs", index % 50), 1))
            .with_priority((index % 200) as u8),
        );
    }
    let budget = TokenBudget::new(5_000).unwrap();
    let first = pack_context(PackRequest::new(budget).with_sections(sections.clone())).unwrap();
    assert!(first.tokens <= 5_000);
    assert_eq!(first.sections.len() + first.dropped.len(), 2_000);
    assert!(first.continuation.has_more());
    assert_eq!(first.receipt.citations_omitted, first.dropped.len());

    let mut reversed = sections;
    reversed.reverse();
    let second = pack_context(PackRequest::new(budget).with_sections(reversed)).unwrap();
    assert_eq!(first.text, second.text);
    assert_eq!(first.receipt, second.receipt);
    assert_eq!(first.dropped, second.dropped);
}

#[test]
fn dedupe_config_boundaries_and_all_identical_inputs() {
    assert!(DedupeConfig::new(1, 1).is_ok());
    assert!(DedupeConfig::new(1000, 4096).is_ok());
    assert!(DedupeConfig::new(0, 128).is_err());
    assert!(DedupeConfig::new(1001, 128).is_err());
    assert!(DedupeConfig::new(850, 0).is_err());
    assert!(DedupeConfig::new(850, 4097).is_err());

    let identical: Vec<Snippet> = (0..50)
        .map(|index| {
            Snippet::new(format!("s{index}"), "the same repeated snippet body")
                .with_citation(Citation::line("src/same.rs", index as u32 + 1))
        })
        .collect();
    let result = collapse_snippets(identical, &DedupeConfig::new(1000, 1).unwrap());
    assert_eq!(result.snippets.len(), 1);
    assert_eq!(result.snippets[0].occurrences, 50);
    assert_eq!(result.snippets[0].snippet.citations.len(), 50);
    assert_eq!(result.stats.input_snippets, 50);
    assert_eq!(result.stats.kept_snippets, 1);
    assert_eq!(result.stats.collapsed_snippets, 49);
    assert_eq!(result.stats.citations_in, 50);
    assert_eq!(result.stats.citations_out, 50);
    assert_eq!(
        result.stats.estimated_tokens_saved,
        estimate_tokens("the same repeated snippet body") * 49
    );
}

#[test]
fn citation_ranges_and_extreme_line_numbers() {
    let reversed = Citation::new("src/x.rs", 30, 10);
    assert_eq!(reversed.start_line(), 10);
    assert_eq!(reversed.end_line(), 30);
    assert_eq!(reversed.render(), "src/x.rs:10-30");

    let huge = Citation::new("src/huge.rs", 0, u32::MAX);
    assert_eq!(huge.render(), "src/huge.rs:0-4294967295");

    let packed = pack_context(
        PackRequest::new(TokenBudget::new(200).unwrap()).with_section(
            Section::new(SectionKind::Files, "f", "body")
                .with_citation(huge.clone())
                .with_citation(Citation::line("a.rs", u32::MAX)),
        ),
    )
    .unwrap();
    assert!(packed
        .text
        .contains("cite: a.rs:4294967295, src/huge.rs:0-4294967295\n"));
    assert_eq!(packed.sections[0].citations.len(), 2);
}

#[test]
fn extreme_weights_do_not_overflow_allocation() {
    let requests = vec![
        AllocationRequest::new("heavy", u32::MAX),
        AllocationRequest::new("light", 1),
    ];
    let plan = allocate_budget(TokenBudget::new(1_000).unwrap(), &requests).unwrap();
    assert_eq!(plan.total_allocated(), 1_000);
    let heavy = plan.tokens_for("heavy").unwrap();
    let light = plan.tokens_for("light").unwrap();
    assert!(heavy > light);
    assert!(heavy + light == 1_000);
}

#[test]
fn weights_influence_section_share_inside_pack() {
    let request = PackRequest::new(TokenBudget::new(200).unwrap())
        .with_section(
            Section::new(SectionKind::Files, "small-weight", "x".repeat(2_000)).with_weight(1),
        )
        .with_section(
            Section::new(SectionKind::Files, "big-weight", "y".repeat(2_000)).with_weight(9),
        );
    let packed = pack_context(request).unwrap();
    let small = packed
        .sections
        .iter()
        .find(|section| section.key == "small-weight")
        .unwrap()
        .tokens;
    let big = packed
        .sections
        .iter()
        .find(|section| section.key == "big-weight")
        .unwrap()
        .tokens;
    assert!(big > small * 3, "big={big} small={small}");
    assert!(packed.tokens <= 200);
}
