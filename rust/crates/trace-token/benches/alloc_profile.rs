// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Dependency-free benchmark/profile harness that reports both wall-clock
//! throughput and global-allocator counts per operation.
//!
//! Run with `cargo bench -p trace-token --bench alloc_profile` (or
//! `cargo run --release --bench alloc_profile`). Fixture construction and
//! request cloning happen before timing; a pool of owned inputs is prepared so
//! consumed-by-value APIs (`collapse_snippets`, `pack_context`) do not charge
//! fixture cloning to the measured operation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use trace_token::{
    collapse_snippets, estimate_tokens, fit_text, pack_context, split_text, Citation, DedupeConfig,
    PackRequest, Section, SectionKind, Snippet, TokenBudget,
};

struct CountingAllocator;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        ALLOCATED_BYTES.fetch_add(new_size, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

struct Report {
    name: &'static str,
    iterations: usize,
    elapsed_ns: u128,
    allocations: usize,
    bytes: usize,
}

impl Report {
    fn print(&self) {
        let per_op = self.elapsed_ns as f64 / self.iterations as f64;
        let allocs = self.allocations as f64 / self.iterations as f64;
        let bytes = self.bytes as f64 / self.iterations as f64;
        println!(
            "{:<42} iters={:<5} ns/op={:<12.0} allocs/op={:<7.2} bytes/op={:<10.0}",
            self.name, self.iterations, per_op, allocs, bytes
        );
    }
}

fn measure(name: &'static str, iterations: usize, mut operation: impl FnMut()) -> Report {
    // Warm up caches and lazy code paths without recording.
    operation();

    ALLOCATIONS.store(0, Ordering::Relaxed);
    ALLOCATED_BYTES.store(0, Ordering::Relaxed);
    let start = Instant::now();
    for _ in 0..iterations {
        operation();
    }
    let elapsed_ns = start.elapsed().as_nanos();
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);
    let bytes = ALLOCATED_BYTES.load(Ordering::Relaxed);
    Report {
        name,
        iterations,
        elapsed_ns,
        allocations,
        bytes,
    }
}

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
    "функция 搜索处理结果 かな 한글 😀🚀 — résumé\n".repeat(repeats)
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

fn main() {
    let code = code_corpus(1_000);
    let unicode = mixed_unicode_corpus(4_000);
    let long_text = code_corpus(8_000);
    let dedupe_config = DedupeConfig::default();

    println!("trace-token allocation/speed profile (release build; deterministic fixtures)");
    println!(
        "fixture sizes: code={} bytes, unicode={} bytes, long={} bytes",
        code.len(),
        unicode.len(),
        long_text.len()
    );

    let mut reports = Vec::new();

    reports.push(measure("estimate_tokens/code_~90KB", 500, || {
        black_box(estimate_tokens(black_box(&code)));
    }));
    reports.push(measure("estimate_tokens/unicode_~180KB", 300, || {
        black_box(estimate_tokens(black_box(&unicode)));
    }));
    reports.push(measure("fit_text/7MB_budget_1000", 100, || {
        black_box(fit_text(black_box(&long_text), 1000));
    }));
    reports.push(measure("split_text/7MB_budget_1000", 50, || {
        black_box(split_text(black_box(&long_text), 1000).unwrap());
    }));

    // Pools hold one warm-up input plus one per measured iteration.
    let mut snippet_pool: Vec<Vec<Snippet>> = (0..64).map(|_| snippet_fixture()).collect();
    reports.push(measure("collapse_snippets/400_mixed", 50, || {
        let input = snippet_pool.pop().expect("prepared snippet pool");
        black_box(collapse_snippets(input, &dedupe_config));
    }));

    let mut pack_pool: Vec<PackRequest> = (0..128).map(|_| pack_fixture()).collect();
    reports.push(measure("pack_context/193_sections_b4000", 100, || {
        let input = pack_pool.pop().expect("prepared pack pool");
        black_box(pack_context(input).unwrap());
    }));

    println!(
        "{:<42} {:<11} {:<18} {:<16} {:<12}",
        "operation", "iters", "ns/op", "allocs/op", "bytes/op"
    );
    for report in &reports {
        report.print();
    }

    let pack_sample = pack_context(pack_fixture()).unwrap();
    let collapse_sample = collapse_snippets(snippet_fixture(), &dedupe_config);
    println!(
        "sanity: collapse {} -> {} snippets, saved~{} tokens; pack {} tokens of {} budget, {} sections, complete={}",
        collapse_sample.stats.input_snippets,
        collapse_sample.stats.kept_snippets,
        collapse_sample.stats.estimated_tokens_saved,
        pack_sample.tokens,
        pack_sample.budget,
        pack_sample.sections.len(),
        pack_sample.is_complete()
    );
    println!("receipt: {}", pack_sample.receipt);
}
