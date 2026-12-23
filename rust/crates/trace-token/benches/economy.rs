// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Criterion benchmarks for token estimation, snippet collapse, packing and
//! truncation. Fixtures are built once before timing and are deterministic.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use trace_token::{
    collapse_snippets, estimate_tokens, fit_text, pack_context, Citation, DedupeConfig,
    PackRequest, Section, SectionKind, Snippet, TokenBudget,
};

fn code_corpus(lines: usize) -> String {
    let mut out = String::new();
    for index in 0..lines {
        out.push_str(&format!(
            "pub fn handler_{index}(input: &str) -> Result<String, Error> {{\n    let trimmed = input.trim();\n    if trimmed.is_empty() {{ return Err(Error::empty()); }}\n    Ok(format!(\"{{}}:{{}}\", {index}, trimmed.len()))\n}}\n"
        ));
    }
    out
}

fn mixed_unicode_corpus(repeats: usize) -> String {
    let block = "функция 搜索处理结果 かな 한글 😀🚀 — résumé\n";
    block.repeat(repeats)
}

fn snippet_fixture() -> Vec<Snippet> {
    let mut snippets = Vec::with_capacity(400);
    for index in 0..400usize {
        let variant = index % 5;
        let text = match variant {
            0 => format!(
                "fn validate_token_{index}(token: &str) -> bool {{ !token.is_empty() && token.len() < 512 }}"
            ),
            1 => format!(
                "fn validate_token_{index}( token : &str ) -> bool {{ !token.is_empty() && token.len() < 512 }}"
            ),
            2 => format!(
                "The request handler validates the token, resolves the session and records an audit entry number {index}."
            ),
            3 => format!(
                "The request handler validates the token, resolves the session and records a metrics entry number {index}."
            ),
            _ => format!(
                "fn parse_config_{index}(path: &str) -> Config {{ Config::from_path(path).unwrap_or_default() }}"
            ),
        };
        let mut snippet = Snippet::new(format!("snippet-{index}"), text)
            .with_citation(Citation::new(format!("src/module_{}.rs", index % 80), 1, 5));
        if index % 17 == 0 {
            snippet = snippet.with_citation(Citation::line("src/shared.rs", (index % 400) as u32));
        }
        snippets.push(snippet);
    }
    snippets
}

fn pack_fixture() -> PackRequest {
    let mut request = PackRequest::new(TokenBudget::new(4000).unwrap())
        .with_section(
            Section::new(
                SectionKind::System,
                "system:base",
                "You are a precise code assistant. Cite files and lines when answering.",
            )
            .with_priority(255),
        )
        .with_section(
            Section::new(
                SectionKind::Instructions,
                "instructions:repo",
                "Prefer minimal patches. Run formatting and tests before reporting.",
            )
            .with_priority(230),
        );
    for index in 0..150usize {
        let key = format!("file:src/module_{index:03}.rs");
        let content = format!(
            "pub struct Module{index} {{ pub value: usize }}\n\nimpl Module{index} {{\n    pub fn run(&self) -> usize {{\n        self.value.saturating_mul(2).saturating_add({index})\n    }}\n}}\n"
        );
        request = request.with_section(
            Section::new(SectionKind::Files, key, content)
                .with_citation(Citation::new(
                    format!("src/module_{index:03}.rs"),
                    (index % 40) as u32 + 1,
                    (index % 40) as u32 + 8,
                ))
                .with_weight(1),
        );
    }
    for index in 0..40usize {
        let key = format!("evidence:hit_{index:03}");
        let content = format!(
            "Search hit {index}: handler validates token and dispatches request through middleware chain."
        );
        request = request.with_section(
            Section::new(SectionKind::Evidence, key, content)
                .with_citation(Citation::line(
                    format!("src/handlers/handler_{index:02}.rs"),
                    (index % 90) as u32 + 1,
                ))
                .with_priority(150),
        );
    }
    request.with_section(Section::new(
        SectionKind::Query,
        "query:current",
        "Which module validates tokens and how are errors handled?",
    ))
}

fn truncation_fixture() -> String {
    code_corpus(8_000)
}

fn benches(c: &mut Criterion) {
    let corpus = code_corpus(1_000);
    let unicode = mixed_unicode_corpus(4_000);
    let snippets = snippet_fixture();
    let request = pack_fixture();
    let long_text = truncation_fixture();
    let dedupe_config = DedupeConfig::default();

    c.bench_function("estimate_tokens/code_~90KB", |b| {
        b.iter(|| black_box(estimate_tokens(black_box(&corpus))));
    });
    c.bench_function("estimate_tokens/mixed_unicode_~180KB", |b| {
        b.iter(|| black_box(estimate_tokens(black_box(&unicode))));
    });

    c.bench_function("collapse_snippets/400_mixed_with_dupes", |b| {
        b.iter_batched(
            || snippets.clone(),
            |input| black_box(collapse_snippets(input, &dedupe_config)),
            BatchSize::SmallInput,
        );
    });

    c.bench_function("pack_context/193_sections_budget_4000", |b| {
        b.iter_batched(
            || request.clone(),
            |input| black_box(pack_context(input).unwrap()),
            BatchSize::SmallInput,
        );
    });

    c.bench_function("fit_text/1MB_budget_1000", |b| {
        b.iter(|| black_box(fit_text(black_box(&long_text), 1000)));
    });
}

criterion_group!(benches_group, benches);
criterion_main!(benches_group);
