---
title: "TokenSave Alternative: trace-mcp vs TokenSave for AI agents"
description: "TokenSave offers 11 core tools + a meta-tool in Rust under MIT. trace-mcp adds 91 framework integrations, AST refactoring, and OWASP taint analysis."
category: vs-comparisons
updated: 2026-12-24
---

# TokenSave alternative: trace-mcp vs TokenSave

<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@graph": [
    {
      "@type": "TechArticle",
      "headline": {{ page.title | jsonify }},
      "description": {{ page.description | jsonify }},
      "url": "https://trace-mcp.com/vs/tokensave.html",
      "datePublished": "2026-09-08",
      "dateModified": {{ page.updated | jsonify }},
      "author": {
        "@type": "Person",
        "name": "Nikolai Vysotskyi",
        "url": "https://github.com/nikolai-vysotskyi"
      },
      "publisher": {
        "@type": "Person",
        "name": "Nikolai Vysotskyi",
        "url": "https://github.com/nikolai-vysotskyi"
      },
      "mainEntityOfPage": {
        "@type": "WebPage",
        "@id": "https://trace-mcp.com/vs/tokensave.html"
      }
    },
    {
      "@type": "FAQPage",
      "mainEntity": [
        {
          "@type": "Question",
          "name": "What is the core difference between TokenSave and trace-mcp?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "TokenSave is a Rust-based MCP server providing a symbol graph over an embedded libSQL database with tree-sitter AST parsing across 50+ languages, and lists 11 core tools plus a meta-tool by default. trace-mcp is a Node.js/TypeScript code intelligence engine providing a persistent 5-tier code graph, deep semantic edges across {{ site.data.counts.frameworks }} frameworks, AST-native refactoring write tools, and OWASP Top-10 taint analysis."
          }
        },
        {
          "@type": "Question",
          "name": "How do their MCP tool surfaces compare?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "TokenSave's current README lists 11 core tools plus a tokensave_more meta-tool by default, with deferred schema loading where the host supports it (its earlier 85+ advertised-tools reading is stale). trace-mcp ships a default minimal preset of 19 tools (~4.8K tokens), provides task-tailored presets (review, architecture, dev), and escalates dynamically via load_tools without bloating the prompt."
          }
        },
        {
          "@type": "Question",
          "name": "Does TokenSave support web framework semantics?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "TokenSave extracts structural syntax (functions, structs, classes, call sites, imports) across 50+ languages, but models zero framework semantics. trace-mcp builds typed semantic edges across {{ site.data.counts.frameworks }} frameworks, connecting HTTP routes to handlers, controllers to UI templates, and ORM models to database tables."
          }
        },
        {
          "@type": "Question",
          "name": "How does refactoring and code modification compare?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "TokenSave provides string replacement and insertion primitives (tokensave_str_replace, tokensave_insert_at) alongside optional ast-grep rewrites. trace-mcp provides semantic AST refactoring tools (refactor_rename, refactor_extract, refactor_move, codemods) that perform scope-aware symbol updates across files, including import graph rewrites."
          }
        },
        {
          "@type": "Question",
          "name": "How do their session memory architectures compare?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "TokenSave records text decisions and code areas with 14-day exponential recency decay, summarizing past decisions on session start. trace-mcp binds architectural decisions directly to symbol IDs and file nodes, actively verifying code staleness before returning past context to the agent."
          }
        }
      ]
    }
  ]
}
</script>

**TL;DR.** TokenSave is a Rust-based code intelligence MCP server that indexes code into an embedded libSQL (SQLite) database with tree-sitter parsers across 50+ languages. Its current README lists 11 core tools plus a meta-tool by default, with subprocess-isolated grammar extraction, multi-branch indexing, git blame integration, and text replacement editing primitives. It is now developed at `tokensave-dev/tokensave-cli`; readings that quote "86 tools / 85+ advertised" come from the older repository.

The core architectural differences center on prompt surface, framework awareness, refactoring safety, and security. TokenSave's default surface is smaller than the older 85-tool figure suggested — 11 core tools plus `tokensave_more` — while trace-mcp ships a 19-tool `minimal` preset and escalates via `load_tools`. TokenSave extracts language syntax without resolving framework connections; trace-mcp builds semantic graph edges across {{ site.data.counts.frameworks }} frameworks (routes, controllers, templates, ORM models). TokenSave edits code via string-replacement primitives; trace-mcp executes scope-aware AST refactorings with cross-file import rewrites and includes OWASP Top-10 taint analysis with SARIF output.

Pick TokenSave if you want a Rust binary indexing broad syntax across 50+ languages (including shaders, Basic dialects, and mainframe languages) with multi-branch database isolation. Pick trace-mcp if you develop web applications in modern frameworks, require compiler-calibrated 5-tier call graphs, need safe AST refactoring write tools, and want zero-setup distribution via npm.

## Head-to-head

| Capability | trace-mcp | TokenSave |
|---|:---:|:---:|
| **GitHub stars** | {{ site.data.competitors.trace_mcp.stars }} | {{ site.data.competitors.tokensave.stars }} |
| License | **MIT** (permissive open-source) | **MIT** (permissive open-source) |
| Written in | TypeScript (Node.js) | Rust (edition 2021) |
| Installation / Distribution | `npx -y trace-mcp@latest` (npm registry) | `cargo binstall tokensave` / Homebrew tap / Scoop / prebuilt binary |
| Underlying storage | Embedded SQLite + FTS5 + local ONNX | Embedded libSQL (SQLite fork) + FTS5 + ONNX runtime (`ort`) |
| Languages (AST parsing) | **{{ site.data.counts.languages }}** (tree-sitter WASM) | 50+ (tree-sitter native, lite/medium/full tiers) |
| Framework integrations | **{{ site.data.counts.frameworks }}** semantic integrations | ✗ (syntax AST only, no framework semantics) |
| Framework-aware edges | ✓ route → handler, middleware, template, ORM | ✗ |
| MCP tools defined | {{ site.data.counts.tools }} | 80+ tools (11 core + `tokensave_more` listed by default) |
| Default advertised tools | **19** (~4.8K tok, task presets) | **11 core + `tokensave_more`** (current README) |
| Tool surface management | Task presets (`minimal`, `review`, `architecture`, `dev`) + `load_tools` | 11 core + `tokensave_more`; deferred schema loading where the host supports it |
| Call graph resolution | 5-tier resolution (`compiler_verified` to `fuzzy`) with calibrated confidence | Graph traversal (`callers`, `callees`, `call_chain`) over AST call sites |
| Refactoring capability | ✓ AST-native safe transforms (rename, extract, move, codemods) | String replacement primitives (`str_replace`, `multi_str_replace`, `insert_at`) |
| Security scanning | ✓ OWASP Top-10 taint analysis, SARIF 2.1.0 | ✗ (`tokensave_unsafe_patterns` syntactic grep only) |
| Session memory | ✓ code-linked decision graph with staleness checks | Text decisions with 14-day recency decay (`tokensave_record_decision`) |
| Extraction crash safety | WASM sandbox (memory-safe, crash-isolated by runtime) | Subprocess worker pool (`extraction_worker.rs`) |
| Multi-branch indexing | Git-aware commit/file tracking in unified SQLite WAL | Opt-in separate libSQL database per git branch |

Verified on September 8, 2026 against TokenSave's repository at `master` (v7.11.1, {{ site.data.competitors.tokensave.stars }} stars); surface counts refreshed December 25, 2026 against the current README at `tokensave-dev/tokensave-cli` (benchmark v7.19.1, 2026-12-06). Tool definitions from `src/mcp/tools/definitions.rs`, server dispatch from `src/mcp/server.rs`, memory architecture from `src/tokensave/memory.rs`, storage and extraction from `src/db/` and `src/extraction/`.

## Key architectural differences

### 1. Tool Surface Management: 11 Core Tools + Meta-Tool vs. 19-Tool Minimal Preset

The number of tools an MCP server exposes directly impacts agent performance. Every tool definition consumes prompt tokens in the initial `tools/list` response, and large tool lists increase parameter hallucination and tool mis-selection rates (dispatch dilution).

TokenSave's current README (at `tokensave-dev/tokensave-cli`, benchmark v7.19.1, December 2026) lists **11 core tools plus `tokensave_more`** by default, with deferred schema loading where the host supports it. Our September 8, 2026 source read of v7.11.1 counted 86 tools defined and 85+ returned on `tools/list` (five tagged `anthropic/alwaysLoad`); those figures are stale and this page no longer compares against them. The remaining surface question is structural: TokenSave's meta-tool is a single escape hatch, while trace-mcp's presets curate the working set per task and `load_tools` returns full schemas for anything deferred.

Its published retrieval savings — **96.0–98.5%** across 4 pinned repositories (TokenSave CLI, FastAPI, ripgrep, Vue; v7.19.1, 2026-12-06) — are measured against the **full content of every file** the context comes from, not grep-top-3, and its own docs state it does not run an agent or check answers. Its separate end-to-end agent pilot (December 20–24, 2026; n=20 per arm) publishes every arm, confidence intervals and failures, including a Sonnet cell that is worse (cost ×1.10, input tokens ×1.56) beside big winners — the honest half of its benchmark story.

trace-mcp addresses context overhead architecturally through **Adaptive Task Presets**:
- **19-tool `minimal` default**: Advertised by default (~4.8K tokens), providing search, navigation, outlines, and change impact without prompt bloat.
- **Workflow-tailored presets**: Dedicated presets for `review` (33 tools), `architecture` (42 tools), or `dev` (44 tools).
- **Dynamic runtime escalation**: Any deferred tool can be loaded on demand in the live session via `load_tools` without server restarts or meta-tool indirection.

### 2. Pure Syntax Parsing vs. 90 Framework Semantic Integrations

Both trace-mcp and TokenSave parse source code using tree-sitter grammars. Where they diverge is how structural syntax is translated into architectural comprehension.

TokenSave is language-broad: it includes tree-sitter grammars for 50+ languages across three compilation tiers (`lite` with 11 core languages, `medium` with 9, and `full` adding 40+ including GLSL/HLSL/Metal shaders, CUDA, Fortran, Cobol, and Basic dialects). However, its extractors capture purely syntactic constructs: functions, classes, structs, methods, import statements, and call expressions. It contains no framework-specific extractors:
- It knows an Express or FastAPI file has a function call named `app.get()`, but creates no route-to-handler relationship in the graph.
- It cannot connect a backend controller to a React/Vue/Svelte frontend component or Blade/Jinja template.
- It cannot link an ORM model (Prisma, TypeORM, Drizzle, SQLAlchemy, Django ORM) to database schema migrations.

trace-mcp builds a true semantic code graph across {{ site.data.counts.frameworks }} frameworks:
- **HTTP Routing & Middleware**: Explicit directed edges connect route definitions to handler functions, parameter schemas, and authentication middleware chains across Express, Fastify, NestJS, Next.js, Django, Flask, FastAPI, Rails, Spring Boot, Gin, Actix, and Axum.
- **Component & View Hierarchies**: Resolves relationships between backend controllers, API endpoints, and UI view layers.
- **Data Layer & ORM Models**: Connects models directly to database tables, migration files, and query callsites.

When an agent asks "what breaks if I change this endpoint parameter?", trace-mcp traverses typed framework edges. In TokenSave, the agent must trace raw call sites and manually infer route bindings.

### 3. Code Modification: String Replacement Primitives vs. AST-Verified Refactoring

AI agents frequently introduce syntax errors or broken imports when editing code. The two tools approach code modification with fundamentally different primitives.

TokenSave provides string-level and regex-anchored editing tools:
- `tokensave_str_replace`: Uniquely anchored find-and-replace for string blocks.
- `tokensave_multi_str_replace`: Applies an array of string replacements atomically.
- `tokensave_insert_at`: Inserts text before or after a matched anchor string.
- `tokensave_ast_grep_rewrite`: Optional structural pattern replacement via ast-grep CLI.

While anchored string replacement is safer than raw shell sed commands, it operates on text slices rather than semantic symbols. If a symbol is renamed across a project, string replacement cannot update importing files or adjust lexical scopes.

trace-mcp provides a complete suite of **AST-native refactoring write tools**:
- `refactor_rename`: Performs scope-aware symbol renames across all referencing files, updating import statements and call sites while verifying syntax integrity.
- `refactor_extract`: Extracts code blocks into new functions with inferred arguments and return signatures.
- `refactor_move`: Relocates functions or classes across module boundaries with automatic import resolution.
- `refactor_codemod`: Applies structural AST transformation patterns with compiler-level validation.

### 4. Memory Models: Text Recency Decay vs. Symbol-Bound Staleness Verification

Both tools provide persistent memory across agent sessions, recognizing that agents should not re-learn project architectural decisions from scratch on every turn.

TokenSave implements decision and code area memory (`src/tokensave/memory.rs`):
- `tokensave_record_decision`: Saves title, rationale, and consequences into libSQL.
- `tokensave_record_code_area`: Records high-interest file paths and architectural components.
- **Exponential recency decay**: Decisions have a 14-day half-life (`RECALL_DECAY_HALF_LIFE_SECS = 14 days`), gently lowering older decisions in search rank without expiring them.
- **Session start delta**: Summarizes the top 5 recent decisions and code areas on session startup.

However, TokenSave's decisions are stored as free-form text and path strings. If a referenced function is deleted, renamed, or refactored, the decision remains in the database and continues to be recalled.

trace-mcp implements **Symbol-Bound Decision Memory**:
- Decisions are bound directly to symbol IDs (`src/db/connection.ts::Pool#class`) and file nodes in the code graph.
- When `get_change_impact` is run on a symbol, linked decisions appear directly in the output.
- **Staleness verification**: At recall time, trace-mcp verifies that referenced symbols and files still exist in the current index. If code was removed, stale decisions are suppressed rather than misleading the agent.

### 5. Security & Quality Gates: General Intelligence vs. OWASP Top-10 Taint Analysis in CI

trace-mcp integrates static application security testing directly into the MCP server:
- **OWASP Top-10 Taint Analysis**: Tracks data flows from untrusted inputs (HTTP parameters, request bodies) to sensitive sinks (SQL queries, shell execution, HTML output) with type-aware pruning.
- **OASIS SARIF 2.1.0 Export**: Generates standardized vulnerability reports for GitHub Code Scanning, GitLab CI, and Azure DevOps.
- **Configurable Quality Gates**: Enforces architectural boundaries, dependency cycles, and dead-code thresholds in CI.

TokenSave includes `tokensave_unsafe_patterns`, which performs regex/AST pattern matching for known hazardous constructs (such as `eval` or `unsafe` blocks in Rust), but provides no cross-file taint analysis, no source-to-sink data flow tracking, and no SARIF report generation.

## Measured in Benchmark Lab

Tool counts describe the advertised surface; the Benchmark Lab measures what answers cost. On {{ site.data.benchmark_lab.generated_at | date: "%-d %B %Y" }}, at trace-mcp {{ site.data.benchmark_lab.measured_build.version }} (`{{ site.data.benchmark_lab.measured_build.commit }}`){% if site.data.measurements.benchmark_lab.historical %} — a result from that build, not a claim about the current one{% endif %}, the in-app Lab ran its pinned battery — {{ site.data.benchmark_lab.battery.fixture_count }} recall fixtures, battery sha `{{ site.data.benchmark_lab.battery.fixtures_sha }}` — over three arms, priced at {{ site.data.benchmark_lab.model.name }} (${{ site.data.benchmark_lab.model.input_usd_per_mtok }}/Mtok input). Tokens are exact (o200k_base), not estimated:

| arm | tokens | calls | success | vs file-reading | cost (USD) |
|-----|-------:|------:|--------:|----------------:|----------:|
| file-reading (control) | {{ site.data.benchmark_lab.arms[0].total_tokens }} | {{ site.data.benchmark_lab.arms[0].total_calls }} | {{ site.data.benchmark_lab.arms[0].success_count }}/{{ site.data.benchmark_lab.arms[0].fixtures }} | — | ${{ site.data.benchmark_lab.arms[0].cost_usd }} |
| minimal | {{ site.data.benchmark_lab.arms[1].total_tokens }} | {{ site.data.benchmark_lab.arms[1].total_calls }} | {{ site.data.benchmark_lab.arms[1].success_count }}/{{ site.data.benchmark_lab.arms[1].fixtures }} | −{{ site.data.benchmark_lab.arms[1].savings_vs_baseline_pct }}% | ${{ site.data.benchmark_lab.arms[1].cost_usd }} |
| standard | {{ site.data.benchmark_lab.arms[2].total_tokens }} | {{ site.data.benchmark_lab.arms[2].total_calls }} | {{ site.data.benchmark_lab.arms[2].success_count }}/{{ site.data.benchmark_lab.arms[2].fixtures }} | −{{ site.data.benchmark_lab.arms[2].savings_vs_baseline_pct }}% | ${{ site.data.benchmark_lab.arms[2].cost_usd }} |

<figure>
  <img src="/images/benchmark-lab-tokens.svg" alt="Bar chart of exact tokens per Benchmark Lab arm over {{ site.data.benchmark_lab.battery.fixture_count }} pinned fixtures: file reading {{ site.data.benchmark_lab.arms[0].total_tokens }} tokens, minimal preset {{ site.data.benchmark_lab.arms[1].total_tokens }}, standard preset {{ site.data.benchmark_lab.arms[2].total_tokens }}" width="720" height="252" loading="lazy" />
  <figcaption>Benchmark Lab, {{ site.data.benchmark_lab.generated_at | date: "%-d %B %Y" }}: the file-reading control bar dwarfs both index arms; the minimal arm answers {{ site.data.benchmark_lab.arms[1].success_count }} of {{ site.data.benchmark_lab.arms[1].fixtures }} fixtures, the standard arm all {{ site.data.benchmark_lab.arms[2].fixtures }}. Re-run with <code>tsx scripts/bench-lab.ts</code>; the <a href="/perf/prereg-benchmark-lab/">preregistration</a> binds the next run.</figcaption>
</figure>

The control arm reads the raw files that answer each fixture — no index, the price of answering without trace-mcp. The minimal arm's one miss is `06-context-pipeline`: raw `search_text` for "IndexingPipeline" does not rank `src/indexer/pipeline.ts` in its top 10 (too many files mention the class), while the standard arm's packed envelope does — a real measurement of that strategy's limits, published rather than re-run until it passes. Per-fixture rows, the battery hash and the re-run command live in [`benchmark_lab.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/docs/_data/benchmark_lab.json); run it yourself from the Benchmark Lab tab in the app.

## When to choose TokenSave

- **Polyglot codebases with niche or shader languages**: Your repository contains GLSL/HLSL/Metal shaders, CUDA, Fortran, Cobol, Pascal, or QuickBasic alongside general-purpose code.
- **Independent multi-branch index databases**: You work in multiple active git worktrees and prefer completely separate libSQL databases per branch.
- **Git blame and commit archaeology**: You want native blame-graph metrics (`tokensave_blame`, `tokensave_log`, `tokensave_diff`) built into your MCP queries.
- **You prefer a compiled Rust native binary**: You want a self-contained single binary installed via `cargo binstall` or Homebrew rather than running Node.js.

## When to choose trace-mcp

- **Modern web and backend frameworks**: You build with Next.js, React, Vue, Express, Fastify, Django, FastAPI, Rails, Spring Boot, or Laravel, and need semantic edges between routes, middleware, templates, and ORM models.
- **Prompt budget efficiency**: You want a lean 19-tool `minimal` preset (~4.8K tokens) that protects the model's context window on every turn, with dynamic escalation via `load_tools`.
- **Safe, automated AST refactoring**: You want your AI agent to perform atomic renames, extractions, and file moves with syntax validation and import graph updates.
- **High-confidence impact analysis**: You need a 5-tier call graph that explicitly distinguishes compiler-verified relationships from heuristic inferences.
- **Integrated CI security & quality gates**: You want OWASP Top-10 taint analysis and SARIF reporting built into your code graph workflow.
- **Zero-setup npm distribution**: You want instant execution via `npx -y trace-mcp@latest` with embedded SQLite and bundled ONNX embeddings.

## Next steps

- Learn how a persistent code graph reduces token costs on every turn: [Code graph MCP server](/code-graph-mcp.html).
- Full field: [how trace-mcp compares](/comparisons.html) against 20+ code-graph and memory MCP servers.
- The other head-to-heads: [vs Repomix](/vs/repomix.html) · [vs Serena](/vs/serena.html) · [vs codebase-memory-mcp](/vs/codebase-memory-mcp.html) · [vs codegraph](/vs/codegraph.html) · [vs CodeGraphContext](/vs/codegraphcontext.html) · [vs SocratiCode](/vs/socraticode.html) · [vs jCodeMunch](/vs/jcodemunch.html) · [vs GitNexus](/vs/gitnexus.html) · [vs Context Mode](/vs/context-mode.html) · [vs code-review-graph](/vs/code-review-graph.html) · [vs Narsil-MCP](/vs/narsil-mcp.html)
- Explore measured token savings and quality results across 60 open-source pull requests: [PR context benchmark](/pr-context-benchmark.html).
- Explore all MCP tools in the [tools reference](/tools-reference.html).
- Read the [architecture](/architecture.html) guide to see how embedded SQLite and tree-sitter WASM work together.
- Install trace-mcp: `npm i -g trace-mcp && trace-mcp init`.
