// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Determinism and snapshot tests for trace-token outputs.
//!
//! The expected strings below are pinned deliberately: any change to the
//! compact rendering format, receipt format, truncation boundary preference or
//! token weighting is a contract change and should be reviewed explicitly.

use trace_token::{
    collapse_snippets, estimate_tokens, fit_text, pack_context, split_text, truncate_response,
    Citation, DedupeConfig, PackRequest, Section, SectionKind, Snippet, TokenBudget,
    TruncationBoundary,
};

#[test]
fn token_estimator_snapshot_weights() {
    let cases = [
        ("", 0),
        ("a", 1),
        ("hello world", 3),
        ("fn main() {}", 4),
        ("The quick brown fox jumps over the lazy dog", 10),
        ("let x = 42;", 3),
        ("你好世界", 4),
        ("😀", 2),
        ("😀😀😀", 6),
        ("e\u{0301}", 1),
        ("héllo wörld", 4),
        ("if (a && b) { return c; }", 7),
    ];
    for (text, expected) in cases {
        assert_eq!(estimate_tokens(text), expected, "for {text:?}");
    }
}

#[test]
fn fit_text_snapshot_line_whitespace_char_boundaries() {
    let text = "alpha beta gamma\ndelta epsilon zeta\neta theta iota";

    // Budget 8: the last fitting prefix reaches 126 units but the preceding
    // line break sits at only 62 units (< half), so the cut falls back to the
    // whitespace after "epsilon" (114 units), keeping the full 8 tokens.
    let word = fit_text(text, 8);
    assert_eq!(word.boundary, TruncationBoundary::Whitespace);
    assert_eq!(word.text, "alpha beta gamma\ndelta epsilon ");
    assert_eq!(word.tokens, 8);
    let continuation = word.continuation.unwrap();
    assert_eq!(continuation.next_byte, word.text.len());
    assert_eq!(continuation.boundary, TruncationBoundary::Whitespace);
    assert_eq!(continuation.omitted_bytes, text.len() - word.text.len());
    assert_eq!(
        continuation.omitted_tokens,
        estimate_tokens("zeta\neta theta iota")
    );
    assert_eq!(
        format!("{}{}", word.text, continuation.resume(text).unwrap()),
        text
    );

    // Budget 10: the newline after "zeta" retains 126 of 126 fitting units, so
    // the line boundary wins.
    let line = fit_text(text, 10);
    assert_eq!(line.boundary, TruncationBoundary::Line);
    assert_eq!(line.text, "alpha beta gamma\ndelta epsilon zeta\n");
    assert_eq!(line.tokens, 9);
    let continuation = line.continuation.unwrap();
    assert_eq!(continuation.next_byte, line.text.len());
    assert_eq!(continuation.boundary, TruncationBoundary::Line);
    assert_eq!(continuation.resume(text), Some("eta theta iota"));

    let spaced = fit_text("alpha beta gamma delta epsilon", 5);
    assert_eq!(spaced.boundary, TruncationBoundary::Whitespace);
    assert_eq!(spaced.text, "alpha beta gamma ");
    assert_eq!(spaced.tokens, 4);

    let scalar = fit_text("abcdefghijklmnopqrstuvwxyz", 2);
    assert_eq!(scalar.boundary, TruncationBoundary::Char);
    assert_eq!(scalar.text, "abcdefgh");

    let unchanged = fit_text("short", 100);
    assert_eq!(unchanged.text, "short");
    assert_eq!(unchanged.tokens, 2);
    assert!(!unchanged.truncated);
    assert!(unchanged.continuation.is_none());
}

#[test]
fn truncate_response_is_fit_text_with_budget() {
    let text = "first line here\nsecond line here\nthird line here";
    let fitted = truncate_response(text, TokenBudget::new(6).unwrap());
    assert_eq!(fitted, fit_text(text, 6));
    assert!(fitted.truncated);
    assert!(fitted.tokens <= 6);
}

#[test]
fn split_text_snapshot_chunks() {
    let text = "alpha beta gamma delta epsilon zeta eta theta";
    let chunks = split_text(text, 6).unwrap();
    assert_eq!(
        chunks,
        vec!["alpha beta gamma delta ", "epsilon zeta eta theta"]
    );
    assert_eq!(chunks.concat(), text);
    assert!(chunks.iter().all(|chunk| estimate_tokens(chunk) <= 6));
}

#[test]
fn pack_context_snapshot_compact_stable_render() {
    let request = PackRequest::new(TokenBudget::new(120).unwrap())
        .with_section(
            Section::new(SectionKind::Query, "q", "Where is login validated?").with_priority(60),
        )
        .with_section(
            Section::new(
                SectionKind::System,
                "base",
                "You are a precise code assistant.",
            )
            .with_priority(250),
        )
        .with_section(
            Section::new(
                SectionKind::Files,
                "src/auth.rs",
                "pub fn login(user: &str) -> bool {\n    validate(user)\n}",
            )
            .with_citation(Citation::new("src/auth.rs", 10, 13))
            .with_citation(Citation::line("src/auth.rs", 10)),
        )
        .with_section(
            Section::new(SectionKind::Instructions, "repo", "Prefer minimal diffs.")
                .with_priority(230),
        );

    let packed = pack_context(request).unwrap();
    assert!(packed.is_complete());
    assert_eq!(
        packed.text,
        "[system:base]\nYou are a precise code assistant.\n\
         [instructions:repo]\nPrefer minimal diffs.\n\
         [files:src/auth.rs]\npub fn login(user: &str) -> bool {\n    validate(user)\n}\ncite: src/auth.rs:10, src/auth.rs:10-13\n\
         [query:q]\nWhere is login validated?\n"
    );
    assert_eq!(
        packed.section_keys().collect::<Vec<_>>(),
        vec!["base", "repo", "src/auth.rs", "q"]
    );
    assert_eq!(packed.sections[2].citations.len(), 2);
    assert_eq!(packed.receipt.sections_in, 4);
    assert_eq!(packed.receipt.sections_out, 4);
    assert_eq!(packed.receipt.sections_dropped, 0);
    assert_eq!(packed.receipt.sections_truncated, 0);
    assert_eq!(packed.receipt.citations_in, 2);
    assert_eq!(packed.receipt.citations_kept, 2);
    assert_eq!(packed.receipt.citations_omitted, 0);
    let section_token_sum: usize = packed.sections.iter().map(|section| section.tokens).sum();
    assert_eq!(packed.receipt.input_tokens, section_token_sum);
    assert!(packed.receipt.input_tokens >= packed.tokens);
    assert_eq!(
        packed.receipt.saved_tokens(),
        packed.receipt.input_tokens - packed.tokens
    );
    let prefix_len = packed.text.find("[query:q]").unwrap();
    assert_eq!(
        packed.receipt.cached_prefix_tokens,
        estimate_tokens(&packed.text[..prefix_len])
    );
    let uncached_tokens = packed.tokens - packed.receipt.cached_prefix_tokens;
    assert_eq!(
        packed.receipt.render(),
        format!(
            "input={} packed={} saved={} ratio_permille={} cached={} uncached={} dedupe_saved=0 sections=4/4 dropped=0 truncated=0 citations=2/2 citations_omitted=0 ratio_cached_permille={} prefix={:016x}",
            packed.receipt.input_tokens,
            packed.tokens,
            packed.receipt.saved_tokens(),
            packed.receipt.saved_ratio_permille(),
            packed.receipt.cached_prefix_tokens,
            uncached_tokens,
            packed.receipt.cache_hit_ratio_permille(),
            packed.prefix_fingerprint(),
        )
    );
}

#[test]
fn packed_output_is_byte_stable_across_runs() {
    let build = |query: &str| {
        PackRequest::new(TokenBudget::new(90).unwrap())
            .with_section(Section::new(
                SectionKind::System,
                "sys",
                "system prompt here",
            ))
            .with_section(Section::new(
                SectionKind::Files,
                "src/lib.rs",
                "fn alpha() {}\nfn beta() {}\n",
            ))
            .with_section(Section::new(SectionKind::Query, "q", query))
    };
    let first = pack_context(build("what does alpha do?")).unwrap();
    let second = pack_context(build("what does alpha do?")).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.text, second.text);
    assert_eq!(first.prefix_fingerprint(), second.prefix_fingerprint());

    // Cacheable prefix is unchanged when only the volatile query changes.
    let requery = pack_context(build("a much longer different question about beta")).unwrap();
    let prefix_len = first.text.find("[query:q]").unwrap();
    let requery_len = requery.text.find("[query:q]").unwrap();
    assert_eq!(&first.text[..prefix_len], &requery.text[..requery_len]);
    assert_eq!(first.prefix_fingerprint(), requery.prefix_fingerprint());
}

#[test]
fn collapse_snippet_snapshot_is_stable() {
    let snippets = vec![
        Snippet::new("a", "fn login() { validate(); }")
            .with_citation(Citation::line("src/auth.rs", 10)),
        Snippet::new("b", "fn login() { validate(); }")
            .with_citation(Citation::line("src/auth.rs", 42)),
        Snippet::new("c", "fn logout() { clear(); }").with_citation(Citation::new(
            "src/auth.rs",
            80,
            84,
        )),
    ];
    let result = collapse_snippets(snippets, &DedupeConfig::default());
    assert_eq!(result.snippets.len(), 2);
    assert_eq!(
        result.snippets[0]
            .snippet
            .citations
            .iter()
            .map(Citation::render)
            .collect::<Vec<_>>(),
        vec!["src/auth.rs:10", "src/auth.rs:42"]
    );
    assert_eq!(result.snippets[0].merged_ids, vec!["b"]);
    assert_eq!(result.snippets[1].snippet.id, "c");
    assert_eq!(result.stats.kept_snippets, 2);
    assert_eq!(result.stats.collapsed_snippets, 1);
    assert_eq!(result.stats.citations_in, 3);
    assert_eq!(result.stats.citations_out, 3);
    assert_eq!(
        result.stats.estimated_tokens_saved,
        estimate_tokens("fn login() { validate(); }")
    );

    let again = collapse_snippets(
        vec![
            Snippet::new("a", "fn login() { validate(); }")
                .with_citation(Citation::line("src/auth.rs", 10)),
            Snippet::new("b", "fn login() { validate(); }")
                .with_citation(Citation::line("src/auth.rs", 42)),
            Snippet::new("c", "fn logout() { clear(); }").with_citation(Citation::new(
                "src/auth.rs",
                80,
                84,
            )),
        ],
        &DedupeConfig::default(),
    );
    assert_eq!(result, again);
}
