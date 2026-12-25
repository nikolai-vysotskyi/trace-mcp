---
title: "MCP Code-Graph Tools Compared: Serena, Repomix + 20 More"
description: "Compare 20+ MCP code-graph tools head-to-head: token costs, 81 languages, 91 frameworks, GitHub stars. Pick the one that fits your stack."
category: vs-comparisons
updated: 2026-12-25
schema: comparisons
---

# Serena, Repomix and 20+ code graph MCP servers compared

Most MCP servers in this space do one of three things: **pack** a repository into a prompt (Repomix), **proxy** a live language server (Serena), or build a persistent [**code graph MCP server**](/code-graph-mcp.html) (codegraph, codebase-memory-mcp, trace-mcp). trace-mcp is in the third group, and adds framework-aware edges, an AST write path and code-linked memory on top of the graph.

**Short answer:** pick trace-mcp when the same large or polyglot codebase gets structural questions repeatedly — who calls this, what breaks if I change it, which route reaches this handler — and you want edits, security scans and code-linked decisions in the same local MCP server. Pick a peer when the job is narrower: Repomix when the repo fits in a prompt, Serena for one language with a first-class language server, codegraph for the smallest advertised surface, codebase-memory-mcp for language breadth and supply-chain hardening, Context Mode/RTK/Headroom when your tokens go to tool output. The cards below say who each one is for; the tables and collapsed per-competitor detail are the evidence.

<div class="stat-grid" markdown="1">

<div class="stat-card" markdown="1">
<span class="stat-value">{{ site.data.pr_context_bench.median_savings_pct }}%</span>
<span class="stat-label">fewer input tokens to review a PR</span>
<span class="stat-detail">median across {{ site.data.pr_context_bench.pr_count }} merged PRs in {{ site.data.pr_context_bench.repo_count }} open-source repositories nobody here maintains</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">{{ site.data.pr_context_quality.trace_understood }}</span>
<span class="stat-label">comprehension · naive {{ site.data.pr_context_quality.baseline_understood }}</span>
<span class="stat-detail">{{ site.data.pr_context_quality.trace_false_positives }} vs {{ site.data.pr_context_quality.baseline_false_positives }} false positives per PR — parity at this sample size</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">96.23%</span>
<span class="stat-label">fewer tokens · Nokia 3310 from scratch (n=3)</span>
<span class="stat-detail">74,306.33 mean vs 1,972,823 WITHOUT · 97.35% vs archived baseline · median 75,314</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">89.36%</span>
<span class="stat-label">fewer tokens · existing Laravel app, both tasks (16k pack)</span>
<span class="stat-detail">14,077.00 vs 132,312.5 WITHOUT · derived from task means · 89.65% with 8k pack</span>
</div>

</div>

The first two cards are from the [PR review context benchmark](/pr-context-benchmark.html); the token-savings cards are from [Token benchmarks — one-shot runner](/benchmarks.html) (current 26 Dec rerun on master `f3dc3e38f`, post-#2193; earlier rc.10 data kept there as reference; same model and paired baselines; caveats, methodology and per-run records on that page).

<details markdown="1">
<summary>The evidence behind the claim — what is measured vs asserted</summary>

**Before the tables: a capability table is the cheapest kind of evidence.** Every ✓ below, ours included, is a feature claim. The one claim on this page that was measured rather than asserted is the token cost: [a median {{ site.data.pr_context_bench.median_savings_pct }}% fewer input tokens to assemble code-review context](/pr-context-benchmark.html), over {{ site.data.pr_context_bench.pr_count }} merged pull requests in {{ site.data.pr_context_bench.repo_count }} open-source repositories nobody here maintains. Cheaper context is only worth having if the review written from it holds up, so the same {{ site.data.pr_context_quality.pr_count }} pull requests were reviewed twice — once from each context — and scored blind by a judge against the PR's own diff: trace-mcp's arm understood the change {{ site.data.pr_context_quality.trace_understood }} of the time against naive file loading's {{ site.data.pr_context_quality.baseline_understood }}, at {{ site.data.pr_context_quality.trace_false_positives }} false positives per PR against {{ site.data.pr_context_quality.baseline_false_positives }} — parity on a corpus this size, and inside the [bar preregistered before the calls were made](/perf/prereg-pr-quality/). We publish that half because a saving quoted without it is the asymmetry this page exists to refuse. Two peers below publish token benchmarks of their own — codebase-memory-mcp's arXiv preprint (10× fewer tokens across 31 repos, which we have not reproduced) and codegraph's self-run August 2026 measurement (62% fewer tokens across seven repos, the most transparent self-benchmark in this field). What separates ours is not that it exists: it is that the base and head SHAs, the losing cases, and the single command that re-runs the whole thing all ship inside the repository.

**The second measured claim is end-to-end task cost.** [Token benchmarks — one-shot runner](/benchmarks.html) reports the headless runner (`trace-mcp oneshot`, 26 Dec rerun on master `f3dc3e38f`, post-#2193) against paired `WITHOUT trace-mcp` baselines on the same model: **96.23%** fewer total tokens on Nokia 3310 from scratch (n=3; mean 74,306.33, median 75,314; 97.35% vs the archived baseline), **86.46% / 91.07%** on an existing Laravel app's original two tasks at 16k (n=3 per task; derived both-task mean 89.36%, 89.65% with the 8k pack), and **59.68% / 57.43%** on two new one-file tasks (review-comment edit and pricing-bug fix; n=3 WITH vs n=2 WITHOUT). The agentic WITH-MCP rc.6 loop reported beside it is pre-fix; a post-fix agent + MCP number is measured separately. All four original Laravel task × pack combinations passed 3/3 static eval, Nokia passed a behavioural Playwright gate 3/3, and the two one-file tasks passed executable PHP gates 3/3 vs 2/2. The Nokia rerun mean is +16.48% above rc.10's on this sample (all three runs now finish under the 600 s timeout), and the Nokia 3310 — Zodchi-style prompt is not reported (rc.10 0/2 upstream 300 s model timeouts; rc.8 prior 44,367 mean, n=2). Sample sizes, task-specific quality gates, per-run records and the differences that make Zodchi's published numbers not directly comparable are all on that page.

</details>

## Who should pick what

<div class="pick-grid" markdown="1">

<div class="pick-card" markdown="1">
<span class="pick-title">Pick trace-mcp if</span>
You want one local graph that answers structure questions across a large or polyglot repo *and* the follow-up work: {{ site.data.counts.frameworks }} framework integrations (route → handler, controller → template, model → table), AST refactoring (`refactor_rename`, `refactor_extract`, `refactor_move`, `refactor_codemod`), OWASP Top-10 taint with SARIF 2.1.0 output, and decisions bound to symbols and checked for staleness. MIT, local, 19-tool `minimal` default at ~4.8K tokens.
</div>

<div class="pick-card" markdown="1">
<span class="pick-title">Pick Repomix if</span>
The repository fits in one prompt and you want it serialised as a single file, with optional tree-sitter `--compress` that keeps signatures and drops bodies. No index, no daemon, no config. → [trace-mcp vs Repomix](/vs/repomix.html)
</div>

<div class="pick-card" markdown="1">
<span class="pick-title">Pick Serena if</span>
You work mainly in one language with a first-class language server, or need live LSP precision and the JetBrains debugger bridge. It proxies LSP and keeps no graph or call edges. → [trace-mcp vs Serena](/vs/serena.html)
</div>

<div class="pick-card" markdown="1">
<span class="pick-title">Pick codegraph if</span>
Orientation in an unfamiliar codebase is the whole job and session-start cost is tight: it advertises one tool (~1,900 tokens) and keeps the other seven behind an allowlist. → [trace-mcp vs codegraph](/vs/codegraph.html)
</div>

<div class="pick-card" markdown="1">
<span class="pick-title">Pick codebase-memory-mcp if</span>
You want the widest language coverage (165) and 17 tools, or SLSA Level 3 / VirusTotal-verified releases decide it. It is read-only and does not model controller → template or model → table edges. → [trace-mcp vs codebase-memory-mcp](/vs/codebase-memory-mcp.html)
</div>

<div class="pick-card" markdown="1">
<span class="pick-title">Pick jCodeMunch or code-review-graph if</span>
You want a read-only index with a published retrieval benchmark: jCodeMunch for grep-top-3 token lookups with a CI replay gate, code-review-graph for Python PR blast radius and multi-repo daemons. → [vs jCodeMunch](/vs/jcodemunch.html), [vs code-review-graph](/vs/code-review-graph.html)
</div>

<div class="pick-card" markdown="1">
<span class="pick-title">Pick Context Mode, RTK or Headroom if</span>
Your token bill is dominated by tool *output* — logs, test runs, browser snapshots, large API responses — not by reading code. They compress output bytes and compose with a code graph. → [trace-mcp vs Context Mode](/vs/context-mode.html)
</div>

<div class="pick-card" markdown="1">
<span class="pick-title">Pick ast-grep or Aider if</span>
You want shape-based rewrites and CI lint without an index (ast-grep), or a terminal pair-programmer with a repo map and auto-commits (Aider). → [trace-mcp vs ast-grep](/vs/ast-grep.html), [trace-mcp vs Aider](/vs/aider.html)
</div>

<div class="pick-card" markdown="1">
<span class="pick-title">Pick general memory or RAG if</span>
You need session memory beyond code (MemPalace, mem0, claude-mem) or embedding search and generated docs (DeepContext, smart-coding-mcp) — separate lanes with their own tables below.
</div>

</div>

**Where we are not first:** codegraph advertises a smaller surface (~1,900 tokens vs our ~4.8K), jCodeMunch and code-review-graph ship explicit absence/degraded verdicts further ahead of ours, and codebase-memory-mcp has the wider language count and stronger supply-chain posture. The full list, including what is still open, is in [Honest assessment](#honest-assessment-where-competitors-lead). Across the field, the [public comparison of each project's own benchmark](#does-anyone-here-measure-quality-or-only-tokens) finds none that publishes a baseline-versus-tool result grading the answer.

## Comparison at a glance

The ten tools readers compare most often; the long tail and the full feature grids follow under [All comparison tables](#all-comparison-tables). Feature and cost claims are those checked in the current pass — see [Verification methodology](#verification-methodology) for the date each was read.

| Tool | Kind | Pick it when | Framework edges | Writes code | Session memory | Default surface |
|---|---|---|---|---|---|---|
| **trace-mcp** | Local code graph + memory | repeated structural Q&A, impact, refactors, security gates | ✓ {{ site.data.counts.frameworks }} integrations | ✓ rename/extract/move/codemod | ✓ code-linked decisions | 19 tools, ~4.8K (`minimal` default) |
| **Serena** | Live LSP proxy | one language with a first-class language server, or JetBrains debugging | ✗ | ✓ rename/safe-delete (move/inline via JetBrains bridge only) | notes, not code-linked | 29 default (52 defined) |
| **codegraph** | Local code graph | orientation on the smallest possible surface | 17 frameworks (route → handler only) | ✗ | ✗ | 1 tool (~1,900 tok) |
| **codebase-memory-mcp** | Local code graph | widest language coverage or supply-chain hardening | partial (REST routes) | ✗ | ✓ persistent graph / ADR docs | 17 all / 11 `analysis` / 7 `scout` (~7K schema) |
| **Repomix** | Repository packer | the repo fits in one prompt | ✗ | ✗ | ✗ | 8 MCP tools |
| **jCodeMunch** | Symbol index | cheap symbol lookups over grep-top-3 | ~13 regex route profiles (no edges) | ✗ (dead-code detect only) | index persistence | 3–6 meta-tools over 90+ tools |
| **code-review-graph** | Incremental graph | Python PR blast radius, multi-repo daemon | ✗ (Python entry points only) | ✗ | ✗ | 30 tools, all advertised |
| **Context Mode** | Tool-output compression | your tokens go to logs, browser snapshots and large outputs | ✗ no parser | ✗ | ✓ SQLite FTS5 journal | 9 MCP tools, all advertised |
| **ast-grep** | AST search/rewrite CLI | shape-based codemods and CI lint | ✗ | ✓ pattern rewrite | ✗ | CLI, no MCP server |
| **Aider** | Terminal coding agent | you want an edit loop with a repo map | ✗ | ✓ edits | ✗ | agent, not an MCP server |

## All comparison tables

Four feature matrices, one per lane. Capability marks are claims read from each project's source on the date in [Verification methodology](#verification-methodology); each table's measured numbers are linked under it.

### vs. token-efficient code exploration

Tools that help AI agents read code with fewer tokens — AST parsing, outlines, context packing.

| Capability | trace-mcp | Repomix | Context Mode | code-review-graph | jCodeMunch | codebase-memory-mcp | cymbal |
|---|:---:|:---:|:---:|:---:|:---:|:---:|:---:|
| **GitHub stars** | {{ site.data.competitors.trace_mcp.stars }} | {{ site.data.competitors.repomix.stars }} | {{ site.data.competitors.context_mode.stars }} | {{ site.data.competitors.code_review_graph.stars }} | {{ site.data.competitors.jcodemunch.stars }} | {{ site.data.competitors.codebase_memory_mcp.stars }} | 165 |
| Tree-sitter AST parsing | ✓ {{ site.data.counts.languages }} languages | ✓ compress only (~20) | ✗ no code parsing | ✓ 23 langs + Jupyter | ✓ 81 languages | ✓ 165 languages | ✓ 22 languages |
| Token-efficient symbol lookup | ✓ outlines, symbols, bundles | ✗ packs entire files | ✗ no symbol index — compresses tool *output* instead | ✓ | ✓ (96.3% fewer tokens/lookup vs grep-top-3, vendor-run) | ✓ | ✓ outline/show/context |
| Cross-file dependency graph | ✓ directed edge graph | ✗ | ✗ | ✓ incremental knowledge graph | ✓ import graph | ✓ knowledge graph | ✓ refs/importers |
| Framework-aware edges | ✓ {{ site.data.counts.frameworks }} integrations | ✗ | ✗ | ✗ | ~13 regex route profiles (no edges) | partial (REST routes) | ✗ |
| Impact analysis | ✓ reverse dep traversal + decorator filter | ✗ | ✗ | ✓ blast-radius + Leiden communities | ✓ blast radius + decorator filter | ✓ detect_changes | ✓ impact command |
| Call graph | ✓ bidirectional, graph-based | ✗ | ✗ | ✓ graph-based | ✓ AST-based, bidirectional | ✓ trace_call_path | ✓ refs/importers |
| Refactoring tools | ✓ rename, extract, dead code, codemod | ✗ | ✗ | ✗ | ✗ (dead code detect only) | ✗ | ✗ |
| Security scanning | ✓ OWASP Top-10, taint | ✓ Secretlint | ✗ | ✗ | ✗ | ✗ | ✗ |
| Multi-repo subprojects | ✓ cross-repo API linking | ✓ remote repos | ✗ | ✓ multi-repo daemon | ✓ GitHub repos | ✓ cross-service HTTP linking | ✗ |
| IaC as graph nodes | ✗ | ✗ | ✗ | ✗ | ✗ | ✓ K8s/Kustomize/HCL/Docker | ✗ |
| Session memory | ✓ built-in | ✗ | ✓ SQLite FTS5 journal | ✗ | ✓ index persistence | ✓ persistent graph | ✗ |
| Written in | TypeScript | TypeScript | TypeScript | Python | Python | C | Go |

<details markdown="1">
<summary>New entrants and lane notes (since April 2026)</summary>

_New entrants since April 2026 (local code-graph / packing lane, worth tracking): **Repomix** ships an official MCP server (`--mcp`) + tree-sitter `--compress` (signatures kept, bodies dropped); **tokensave** ({{ site.data.competitors.tokensave.stars }} stars, 11 core tools + `tokensave_more` by default, 50+ langs, Rust/libSQL — moved to `tokensave-dev/tokensave-cli`; see [vs tokensave](/vs/tokensave.html)); **token-savior** (Mibayy/token-savior, 1.1K stars, 75 tools, Python — AST navigation, git symbol diff, and type-checker diagnostics mapped to enclosing symbols); **RTK** (rtk-ai/rtk, 79.5K stars, Rust — CLI proxy intercepting shell commands to compress stdout by 60–90%, adjacent shell proxy lane complementing code graphs); **codegraph** (colbymchenry — function-level dep graph, tree-sitter→SQLite, auto-sync; went viral this cycle, now {{ site.data.competitors.codegraph.stars }} stars; its August 2026 re-measurement claims 62% fewer tokens / 88% fewer tool calls / 44% lower cost across seven repos, with model, queries, run count and a correction to its own earlier harness disclosed — self-run, not third-party reproduced, and the most transparent self-benchmark in this field; see [vs codegraph](/vs/codegraph.html)); **Headroom** (headroomlabs-ai/headroom, renamed from `chopratejas/headroom`; 69.2K stars — not a code-graph tool, a generic reversible compression layer for tool outputs/JSON/logs/RAG chunks, deployable as library/proxy/MCP server; its `CodeCompressor` is AST-aware for 7 languages but purely for shrinking output bytes, with no graph, no symbol index, no cross-file edges — complements rather than competes with token-efficient *symbol* lookup); **repo-context-mcp** (nduc99911, 103 stars, TypeScript — three tools: `repo_map` directory tree + entrypoint detection, `search_code` substring grep, `pack_context` token-budgeted markdown pack; no AST parsing, no symbol index, no dependency graph — a lighter-weight cousin of Repomix, not a code-graph competitor). `cymbal` could not be re-verified in June 2026 — possibly renamed or inactive. `Context Mode` **is** active and got its source deep-dive on August 30, 2026 (mksglu/context-mode, {{ site.data.competitors.context_mode.stars }} stars): nine MCP tools in its current README (eleven at the August read), all advertised, and **no code parser at all** — its eight runtime dependencies contain no tree-sitter, and none of its tools resolves a symbol, an import edge or a call edge. Its "12 languages" are subprocess runtimes for *executing* agent-written scripts, not grammars for parsing your code, and its current 99.4% figure measures output **bytes** kept out across 36 rows of ≥10 KB raw output (median of 5 runs), not tokens and not task success. It also ships under the Elastic License 2.0 rather than an OSI licence. It compresses what tools return; we make questions about code cheap to ask — adjacent lanes that compose rather than compete. See [vs Context Mode](/vs/context-mode.html). The June "could not verify" note was wrong and is retracted here._

**codebase-memory-mcp's stars more than doubled over two revisions (18.1K → 41.0K verified via GitHub API) — the fastest single-project jump we've tracked in this doc.** Its authors also published a vendor-authored, not-peer-reviewed preprint (arXiv 2603.27277: "Codebase-Memory: Tree-Sitter-Based Knowledge Graphs for LLM Code Exploration via MCP") reporting 10× fewer tokens, 2.1× fewer tool calls **and 83% answer quality versus 92%** for a file-exploration agent across 31 real-world repos — the file-exploration baseline answers better. We have not independently reproduced it. This doesn't change our positioning (see "Honest assessment" below) but is worth flagging: a fast-growing peer with a real benchmark paper is a sharper competitive signal than a star count alone.

</details>

### ClickHouse Loom and its shared code index

[ClickHouse Loom](https://github.com/ClickHouse/loom) is a self-hosted service that combines a shared code index, agent memory and document search over MCP, HTTP and SDKs. Its [released code tools](https://github.com/ClickHouse/loom/blob/v1.3.0/docs/features/code-index/overview.md) provide code search, definitions, callers and change impact. [Code-linked memories](https://github.com/ClickHouse/loom/blob/v1.3.0/docs/use-cases/memory-linked-to-code.md) can accompany those results and report when their referenced code moves, changes or disappears. Code workers must be enabled for configured repositories; the index follows committed branch history, so uncommitted edits require local reads.

### vs. AI session memory

Tools that persist context across AI agent sessions — activity logs, knowledge graphs, memory compression.

| Capability | trace-mcp | Kage | MemPalace | claude-mem | mem0 / OpenMemory | engram | ConPort |
|---|:---:|:---:|:---:|:---:|:---:|:---:|:---:|
| **GitHub stars** | {{ site.data.competitors.trace_mcp.stars }} | new (2026) | ~56.7K | 93.5K | ~64.3K | ~6.4K | 765 |
| Cross-session context carryover | ✓ `get_wake_up { scope: "resume" }` + decisions | ✓ git-committed packets | ✓ wings/rooms | ✓ core focus | ✓ multi-level (User/Session/Agent) | ✓ branch-scoped handoffs | ✓ |
| Cross-session content search | ✓ `search_sessions` FTS5 | partial (JSON packets) | ✓ vector+keyword+temporal (+optional rerank), 96.6% R@5 LongMemEval | ✓ SQLite + Chroma hybrid | ✓ hierarchical, ≤7K tok/retrieval (94.4 LongMemEval) | ✓ local ONNX embeddings | ✓ vector semantic |
| Decision knowledge graph | ✓ temporal, code-linked | ✓ temporal, code-linked | ✓ temporal + "Closets" storage | ✗ | ✓ temporal + state-key supersession | ✗ | ✓ project-level |
| Code-graph-aware memory | ✓ decisions → symbols & files | ✓ **+ citation verification (staleness check)** | ✗ text-only | ✗ text-only | ✗ text-only | ✗ text-only | ✗ text-only |
| Auto-extraction from sessions | ✓ pattern-based (0 LLM calls); hybrid LLM opt-in | ✗ agent-written | ✗ verbatim, zero extraction | ✓ AI-compressed + citations | ✓ single-pass hierarchical LLM | ✗ | ✗ |
| Wake-up context | ✓ ~300 tok (code-linked decisions) | — | ✓ ~170 tok (AAAK) | ✓ progressive disclosure (~10×) + Endless Mode | ✗ | ✗ | ✗ |
| Decision enrichment in tools | ✓ impact/plan_turn/resume | ✗ | ✗ standalone | ✗ | ✗ | ✗ | ✗ |
| Service/subproject scoping | ✓ decisions per service | ✗ | ✓ wings per project | ✗ | ✗ | ✓ per branch | ✓ per workspace |
| Published retrieval benchmark | ✗ | ✗ | ✓ LongMemEval / LoCoMo / MemBench | ✗ | ✓ LoCoMo / LongMemEval / BEAM | ✗ | ✗ |
| Code intelligence included | ✓ {{ site.data.counts.tools }} tools, 180+ edge types | ✗ | ✗ | ✗ | ✗ | ✗ | ✗ |
| Works as standalone memory | ✗ code-focused | ✓ git-native, code-focused | ✓ general-purpose | ✗ Claude-specific | ✓ agent-agnostic | ✓ agent-agnostic | ✓ project-scoped |
| Written in | TypeScript | — | Python | TypeScript | TS + Python | Go / Rust | Python |

> **Key difference:** MemPalace stores "decided to use PostgreSQL" as text in ChromaDB. trace-mcp stores the same decision **linked to `src/db/connection.ts::Pool#class`** — and when you run `get_change_impact` on that symbol, the decision shows up in `linked_decisions`. General-purpose memory tools remember *what you said*. trace-mcp remembers *what you said* AND *which code it's about*.
>
> **Where the field moved (April → June 2026):** (1) Retrieval became a *published number* — mem0 (94.4 LongMemEval, ≤7K tok/retrieval) and MemPalace (96.6% R@5) both ship benchmarks; trace-mcp's decision recall is still FTS5-only with no published figure. (2) **Kage** is the first peer to share trace-mcp's code-linked-memory premise *and* add what trace-mcp lacks: it verifies each memory's cited code at recall and diff time, withholding decisions whose code was renamed/deleted (claimed 0% stale-served). (3) mem0 added search-time temporal decay (1.5× recency / 0.3× stale) and state-key supersession — close analogs to trace-mcp's `order_by:"heat"` and `invalidate_decision`, but automatic.

### vs. documentation generation & RAG

Tools that generate docs from code or provide embedding-based code search for AI retrieval.

| Capability | trace-mcp | Repomix | DeepContext | smart-coding-mcp | mcp-local-rag¹ | knowledge-rag¹ |
|---|:---:|:---:|:---:|:---:|:---:|:---:|
| **GitHub stars** | {{ site.data.competitors.trace_mcp.stars }} | {{ site.data.competitors.repomix.stars }} | ~300 | ~200 | ~200 | ~60 |
| Real-time code understanding | ✓ live graph, always current | ✗ snapshot at pack time | ✗ manual reindex | partial (opt-in watcher) | ✗ | partial (file watcher) |
| Auto-generated project docs | ✓ `generate_docs` from graph | ✗ raw file dump | ✗ | ✗ | ✗ | ✗ |
| Semantic code search | ✓ `search` + `query_by_intent` | ✗ no search | ✓ Jina embeddings | ✓ nomic embeddings | ✓ vector search | ✓ hybrid + reranking |
| Framework-aware context | ✓ routes, models, components | ✗ | ✗ | ✗ | ✗ | ✗ |
| Task-focused context | ✓ `get_task_context` — code subgraph | ✗ packs everything | ✗ | ✗ | ✗ | ✗ |
| No doc maintenance needed | ✓ derived from code | ✓ repacks on demand | ✗ manual reindex | partial (auto on startup) | ✗ manual ingest | partial (auto-reindex) |
| Works offline, no API keys | ✓ graph + FTS5 + bundled ONNX embeddings | ✓ | ✗ requires cloud API | ✗ requires local embeddings | ✗ requires local embeddings | ✗ requires local embeddings |
| Incremental updates | ✓ file watcher, content hash | ✗ full repack | ✓ SHA-256 hashing | ✓ file hash + opt-in watcher | ✗ | ✓ mtime + dedup |
| Written in | TypeScript | TypeScript | TypeScript | JavaScript | TypeScript | Python |

_¹ mcp-local-rag and knowledge-rag are document RAG tools (PDF, DOCX, Markdown) — not code-specific. Included for comparison as they occupy adjacent mindshare._

> **Key difference:** RAG tools answer "find code similar to this query." trace-mcp answers "show me the execution path, the dependencies, and the tests for this feature." Graph traversal finds structurally relevant code that embedding similarity misses — and never returns stale results because the graph updates incrementally with every file save. (Independent evidence: the *CodeCompass* study, arXiv 2602.20048, reports +23.2 pp on hidden-dependency tasks from graph navigation over grep-style retrieval.)

### vs. code graph MCP servers

| Capability | trace-mcp | Serena | code-review-graph | codebase-memory-mcp | SocratiCode | Narsil-MCP | Roam-Code |
|---|:---:|:---:|:---:|:---:|:---:|:---:|:---:|
| **GitHub stars** | {{ site.data.competitors.trace_mcp.stars }} | {{ site.data.competitors.serena.stars }} | {{ site.data.competitors.code_review_graph.stars }} | {{ site.data.competitors.codebase_memory_mcp.stars }} | {{ site.data.competitors.socraticode.stars }} | {{ site.data.competitors.narsil_mcp.stars }} | ~510 |
| Languages | {{ site.data.counts.languages }} | 40+ (73 LSP backends) | 23 + Jupyter | 165 | 19 | 32 | 28 |
| Framework integrations | {{ site.data.counts.frameworks }} | ✗ | ✗ (Python entry points only) | ✗ | ✗ | ✗ | ~15 (ORM N+1 / API drift only) |
| Cross-language edges | ✓ | ✗ | ✗ | ✓ cross-service HTTP | ✓ polyglot dep graph | ✗ | ✓ PHP↔TS API drift |
| MCP tools advertised (default) | 19 `minimal` (~4.8K tok², default); 62 `standard` (~14.5K tok); {{ site.data.counts.tools }} `full` (~38K) | 29 default (52 defined) | 30 (all advertised) | 17 all / 11 `analysis` / 7 `scout` (~7K tok, schema only) | 25 (~5.2K tok) | 90 | 246 defined / 17 default `core` (8 presets) |
| Session memory | ✓ | ✓ (notes, not code-linked) | ✗ | ✓ | partial (context artifacts, not code-linked) | ✗ | ✗ |
| CI/PR reports | ✓ | ✗ | ✓ blast-radius GitHub Action | ✗ | ✗ | ✗ | ✓ SARIF 2.1.0 + GH/GL/Azure |
| Multi-repo subprojects | ✓ | partial (`query_project`, optional, no cross-repo edges) | ✓ multi-repo daemon | ✓ cross-service | ✓ cross-project search | ✗ | ✗ |
| Control-flow / data-flow | ✓ CFG w/ basic blocks + loop back-edges + dataflow | ✗ | ✗ | ✗ | ✓ `codebase_flow` (call flow) | ✓ CFG w/ basic blocks + loop edges; type-aware taint | ✗ |
| Security scanning | ✓ OWASP/taint, type-aware pruning | ✗ | ✗ | ✗ | ✗ | ✓ 147 rules (taint/OWASP/CWE) + SBOM + OSV/supply-chain | ✗ |
| IaC as graph nodes | ✓ K8s/Kustomize/HCL/Docker, cross-file resolved to real nodes | ✗ | ✗ | ✓ K8s/Kustomize/HCL/Docker | ✗ | ✗ | ✗ |
| Compiler-grade precision | ✓ opt-in LSP + offline SCIP ingestion (`scip_resolved` tier) | ✓ live LSP (rename/refs/diagnostics) | ✗ | ✗ | ✗ | ✗ | ✗ |
| SARIF / CI-scanning output | ✓ 2.1.0, OASIS-schema-validated | ✗ | ✓ blast-radius GitHub Action | ✗ | ✗ | ✗ | ✓ SARIF 2.1.0 + GH/GL/Azure |
| Graph visualization | ✓ desktop app (cosmos.gl) | ✗ | ✗ | ✓ 3D web UI | ✓ interactive HTML | ✓ SPA frontend | ✗ |
| Knowledge graph queries | ✓ `graph_query` | ✗ | ✗ | ✓ Cypher-like | ✗ | ✓ SPARQL / RDF | ✗ |
| Refactoring tools | ✓ rename/move/signature/codemod/extract¹ | ✓ rename/safe-delete; move/inline via JetBrains bridge only | ✗ | ✗ | ✗ | ✗ | ✗ |
| Antipatterns / clone detection | ✓ 11 antipatterns + 4 code smells (debug artifacts across 10 langs) + AST Type-2 subtree hashing + name/signature duplication | ✗ | ✗ | ✓ MinHash near-clone + Louvain communities | ✗ | ✗ | ✓ 23 patterns + AST Type-2 subtree hashing |
| Architecture governance | ✓ | ✗ | ✓ Leiden communities | ✓ Louvain communities | ✗ | ✗ | ✓ change-safety gates |
| Token savings tracking | ✓ | ✗ | ✓ (~63× median claimed vs whole-codebase read; 6.65× vs grep-top-3) | ✓ | ✓ (~61% claimed) | ✗ | ✓ (−80% input tokens claimed on a 41-cell A/B, labelled measured-at-an-older-kernel) |
| Written in | TypeScript | Python | Python | C | TypeScript | Rust | Python |

_² Our token figures are the **whole session-start cost**: `tools/list` schema plus the server-instructions block, because that is what a client actually pays before asking anything. The schema-only split is in the measurement table under "Deep dive" below (`minimal` is ~4.3k schema + ~0.56K instructions). Peer figures are quoted on whatever basis their own source supports and labelled where it differs._

_¹ `apply_codemod` now rewrites on `@ast-grep/napi` (true AST pattern matching, metavariable substitution, no false matches in strings/comments) with automatic regex fallback for non-AST languages; the native binding loads lazily and degrades to regex instead of crashing if missing. `extract_function` is re-enabled with AST free-variable analysis — it detects genuine multi-return-value slices and rejects them with a structured error rather than silently dropping a binding, and lowers `confidence` on shadowed-variable cases instead of misreporting them as clean (see "where competitors lead" below for what deep validation found)._

<details markdown="1">
<summary>New entrants and adjacent projects (direct code-graph peers)</summary>

_New entrants since April 2026 (direct code-graph MCP peers): **grafel** (Rust, multi-repo daemon, cross-repo + IaC topology, watcher-driven, FlatBuffer in-memory graph); **GitNexus** (MCP-native KG, Leiden communities with cohesion scores); **Code Pathfinder** (5-pass AST indexing, NL queries, dataflow); **CodeGraphContext** (tree-sitter **+ optional SCIP indexers** → property graph — profiled at source on September 4, 2026; see [its summary below](#vs-codegraphcontext)); **Graphify** (Python, 112.4K stars — deterministic tree-sitter AST → knowledge graph over 13 languages plus docs/SQL schemas/configs/PDFs/images, no vector store, `/graphify` Claude Code skill or standalone `--mcp` server, `--neo4j` Cypher export, `--wiki` crawlable markdown output; 3-tier edge provenance (`EXTRACTED`/`INFERRED`/`AMBIGUOUS`) is coarser than trace-mcp's 4-tier `resolution_tier`, and it has no refactoring tools, security scanning, or framework-aware edges). Serena's "debugger tool", noted here in an earlier revision as a native feature, is on a re-read of the source an **optional beta bridge into a running JetBrains IDE** (`JetBrainsDebugTool`, alongside twelve other `JetBrains*` tools that proxy to their plugin) — it is not a debugger Serena implements, and it is off by default._

_**depgraph.ai** (archview-ai, closed source, hosted) is the one peer on this SERP that is not in the table above, because it is not the same product: it indexes **third-party packages, not your repository**. Verified on its own site September 6, 2026 — it publishes one curated remote MCP endpoint per public package (`https://mcp.archcontext.ai/github_<owner>_<repo>_branch_<branch>/mcp`, e.g. `github_shadcn-ui_ui_branch_main`), advertising find / trace / prove over that package's functions, classes and files across 20+ languages. There is nothing to run locally and nothing to point at your own code. Pricing is per user per month with quota measured in MCP-delivered context: Free 20 MB, Pro $15 / 100 MB, Max $75 / 400 MB. Its pricing page links a community repository at `github.com/archview-ai/depgraph-community`; that URL returned 404 on September 6, 2026, and the `archview-ai` account has one unrelated public repo, so there is no source to read and no star count to quote — which is why it is absent from `docs/_data/competitors.yml`, whose every entry must name a checkable repository. **Take:** complementary, not competing. Understanding a dependency you did not write and navigating the code you did write are different questions; a reader comparing the two should know they can hold both._

</details>

> **Why framework awareness matters:** A graph that knows `UserController` exists but doesn't know it renders `Users/Show.vue` via Inertia is missing the edges that matter most. Framework integrations turn a syntax graph into a **semantic** graph — the agent sees the same connections a developer sees.

## trace-mcp vs the main alternatives

The tables above cover the whole field. This section covers the projects people actually evaluate against trace-mcp, in enough depth to decide from. Each major peer has a dedicated head-to-head page with a focused table, an honest "when to pick theirs" section, and an FAQ. Where the tables quote an advertised tool surface, that surface is a config knob as much as an architecture — [tool presets](/configuration.html) decide what a session pays up front.

_Every star count, licence and tool-surface figure in this section was re-read from the GitHub API and from each project's own source on **September 3, 2026** (CodeGraphContext on **September 4, 2026**), not carried over from the head-to-head pages. These summaries are written for the hub and rewritten on each pass — never pasted from a spoke, so the hub and its deep-dive pages stay distinct documents rather than drifting into near-duplicates._

<details markdown="1" class="competitor">
<summary>trace-mcp vs Repomix — packing a repository vs indexing it</summary>

[Repomix](https://github.com/yamadashy/repomix) (yamadashy/repomix, {{ site.data.competitors.repomix.stars }} stars, TypeScript, MIT, v1.18.0) turns a repository into one prompt-shaped file. It ships an official MCP server (`--mcp`) and a tree-sitter `--compress` mode that keeps imports, classes, functions and signatures and drops the implementation bodies. It is the shortest path from "here is a repository" to "the model has read it": no index build, no daemon, no config, and `repomix --remote owner/name` does the same for a codebase you do not own in seconds. For a small repo, a one-shot question, or pasting context into a web chat with no MCP client at all, that is the right shape of tool, and it is roughly 275× more popular than trace-mcp, which means far more third-party recipes when you need an answer at 2am.

What a pack cannot contain is an edge. `--compress` is lossy summarisation *per file*, so no compression level yields "who calls this" or "what breaks if I change this signature" — a pack holds the bytes that would answer those questions but computes nothing. A pack is also a fixed cost re-paid on every regeneration, and stale from the first edit after it is written (`--watch` re-packs the entire output after a 300 ms debounce, local directories only). trace-mcp pays the indexing cost once and amortises it across every query in the session, reindexes incrementally per changed file, resolves framework edges — route → handler, controller → template, model → table — through {{ site.data.counts.frameworks }} integrations, and has a write path Repomix does not: rename across files, symbol moves, signature changes, AST codemods, verified dead-code removal. Pick Repomix when the repo fits in context; pick a graph when it does not, or when the question is structural. → [trace-mcp vs Repomix](/vs/repomix.html)

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs Serena — a live LSP proxy vs a precomputed graph</summary>

[Serena](https://github.com/oraios/serena) (oraios/serena, {{ site.data.competitors.serena.stars }} stars, Python, MIT) drives real language servers rather than parsing code itself: its README claims support for over 40 programming languages through LSP, plus an optional bridge into a running JetBrains IDE. That is a genuine precision lead in the cases AST heuristics get wrong — overloads, re-exports, generics, dynamic dispatch through interfaces — and it is on by default for Serena where it is opt-in for us. It is also the only peer that shapes its tool surface along two axes at once: fifteen client-specific contexts (Claude Code, Codex, Cursor-style IDE, ChatGPT, JetBrains and more) crossed with nine modes (`planning`, `editing`, `one-shot`, `no-memories`, …). Counted from source today, 52 tool classes are defined, 23 of them optional, leaving **29 enabled by default** — against our 19-name `minimal` default theirs is the larger surface by count (29 vs 19), not the smaller; the name count favors us, though what costs tokens is the schema.

The structural difference is edges and durability. Serena is not stateless — `SolidLanguageServer` persists two pickled per-file document-symbol caches under `.serena/cache/`, so warm symbol lookups survive a restart — but it keeps no graph: no import graph, no call graph, no impact traversal. `callHierarchy/incomingCalls` exists in its LSP client layer and no tool class exposes it, so an agent cannot ask Serena for a call graph at all. Its memories are markdown files under `.serena/memories` with topic namespacing and cross-reference integrity checking, which is more than "notes" — but nothing ties a memory to a symbol and nothing rechecks it against the code at recall time, where trace-mcp's decisions bind to symbol IDs, are verified as non-stale before they are served, and surface inside `get_change_impact`. Pick Serena for one mainstream language with a first-class language server, or if you need agent-driven debugging in JetBrains (something we deliberately do not chase — a static graph is the wrong tool for a running process). Pick trace-mcp for polyglot repositories, framework edges no language server models, transitive impact analysis, and the work that comes after navigation. → [trace-mcp vs Serena](/vs/serena.html)

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs jCodeMunch — the most careful cost benchmark, and what it excludes</summary>

[jCodeMunch](https://github.com/jgravelle/jcodemunch-mcp) (jgravelle/jcodemunch-mcp, {{ site.data.competitors.jcodemunch.stars }} stars, Python, Dual-Use License v1.1 — free for non-commercial use, commercial use paid) is the peer with the most rigorous **token-cost** benchmark in this field, and its own methodology is candid about the boundary. On 15 queries across 3 pinned repositories it reports **96.3% fewer tokens per lookup than grep-top-3** (40.1× pooled, 11.3×–132.5× per query), counted with tiktoken `cl100k_base` — while stating that it measures neither answer quality, latency, nor end-to-end task completion. Its baseline opens the top three whole files, so the multiple depends on that baseline; an independent `sverklo-bench` (n=120, JS-heavy corpus, read via jCodeMunch's FIELD.md, not primary) puts it first on definition lookup and last on references and file dependencies (F1 0.32). jCodeMunch also ships MUNCH, a compact wire format that reports a median **45.5% bytes** saved across 6 representative tools and is applied by `format=auto` only when savings reach ≥15% (bytes, not tokens), and runs a replay quality gate wired into CI: pinned `(query, expected ids)` fixtures scored on nDCG@k/MRR@k/Recall@k that fail on a >2% relative drop. Its front door is 3–6 meta-tools (`menu`, `order`, `route`, plus guide/announce/tier tools; `tool_surface: "counter"` collapses to 3) over 90+ tools. Its anonymous savings counter is disclosed and opt-out — not, as far as we could substantiate, undisclosed telemetry.

Where trace-mcp differs: **MIT** against a commercial-use-prohibited licence; 91 framework semantic edges against ~13 regex route providers that compute no edges; an AST write path (rename/move/extract/codemod) against text find-and-replace plans; OWASP taint analysis with SARIF output; and a **baseline-vs-tool, answer-level** quality benchmark with a published MISS, which jCodeMunch's methodology explicitly does not attempt. Where jCodeMunch leads: compact encoding is automatic at a break-even threshold (`format=auto` by default; our `output_format: "auto"` selects TOON at the same 15% byte threshold but is opt-in per call and the default stays `json`), absence/degraded verdicts are explicit, and its advertised surface defaults smaller. Our replay gate is now even — jCodeMunch shipped one first; ours was wired into CI on December 25, 2026 (`pnpm replay:check` in `.github/workflows/replay.yml`: 44 pinned lexical queries, nDCG@10 / MRR / Recall@10, fail on a >2% relative drop). Its per-query spread and "what this does not measure" section are the reporting template our cost pages follow. → [trace-mcp vs jCodeMunch](/vs/jcodemunch.html)

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs codebase-memory-mcp — the closest peer, opposite bet</summary>

[codebase-memory-mcp](https://github.com/DeusData/codebase-memory-mcp) (DeusData/codebase-memory-mcp, {{ site.data.competitors.codebase_memory_mcp.stars }} stars, C, MIT) is the peer with the same premise as ours — a persistent tree-sitter knowledge graph of functions, classes, call chains, HTTP routes and cross-service links, served over MCP, fully local, no API key — and the opposite bet on how to spend the effort. It goes wide: **165 vendored grammars** compiled into a single binary (against trace-mcp's {{ site.data.counts.languages }}), with Hybrid LSP semantic type resolution layered on about a dozen of them, 48 client integrations, and **17 MCP tools at roughly 7K tokens of schema** against our ~4.8K — trimmed further by positive allowlists, `--tool-profile scout` exposing seven tools and `analysis` eleven. That ~1.5× advertised-surface gap is the clearest place any competitor beats us, and this page is not going to pretend otherwise. Its supply-chain posture — SLSA Level 3 provenance, VirusTotal-scanned reproducible release candidates, OpenSSF Scorecard — is stronger than ours and can be the whole decision in a regulated shop. Its authors also published a vendor-authored, not-peer-reviewed preprint (arXiv 2603.27277, 31 repositories) reporting ~10× fewer tokens and 2.1× fewer tool calls but **83% answer quality against 92% for a file-exploration agent** — the file-exploration baseline answers better; we have not reproduced it.

Where it stops is depth and writes. A language-agnostic parser produces no framework edges: it knows `UserController` exists, not that it renders `Users/Show.vue` through Inertia. It is read-only — no rename with import rewriting, no symbol moves, no signature changes, no AST codemods, no dead-code removal. Its memory primitive, `manage_adr`, writes flat markdown documents rather than code-linked decisions, so nothing stops a decision about a deleted function from being replayed as if it still held. And it has no code-security analysis — no taint analysis, no SARIF output, no CI quality gates. trace-mcp's OWASP taint analysis with type-aware pruning, configurable quality gates and SARIF 2.1.0 output make its graph a participant in CI rather than a chat aid. (Their supply-chain posture, above, is a different axis and a stronger one than ours.) One thing it has that we do not: `ingest_traces` folds observed runtime caller/callee counts into the graph — dynamic edges static analysis cannot see. → [trace-mcp vs codebase-memory-mcp](/vs/codebase-memory-mcp.html)

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs codegraph — one advertised tool, tuned for orientation</summary>

[codegraph](https://github.com/colbymchenry/codegraph) (colbymchenry/codegraph, {{ site.data.competitors.codegraph.stars }} stars, MIT, v1.6.0 — TypeScript over a native Rust extraction kernel with vendored C grammars) is the largest peer by stars and the sharpest single idea in this field. It defines eight MCP tools — search, callers, callees, impact, node, explore, status, files — and by default **advertises exactly one**. Re-verified in its source at the current commit: `DEFAULT_MCP_TOOLS` is the single-element set `{explore}`, the other seven stay fully implemented and re-enablable through a `CODEGRAPH_MCP_TOOLS` allowlist, and the stated reason in their own comment is that every other tool is a narrower slice of `explore` and *presence itself steers mis-picks*. The whole advertised surface costs roughly **1,900 tokens** against our ~4.8K — about 6× cheaper, real money paid on every session. Its self-run August 2026 benchmark reports 88% fewer tool calls, 62% fewer tokens, 44% lower cost and 53% faster across seven repositories, disclosing the model, the queries, four runs per arm, and a correction to an earlier version of its own harness. It is not third-party reproduced, and it is still the most transparent self-benchmark here.

Two things it is honest about, which we repeat rather than quietly exploit: its README reports that its answers leave roughly 80% *more* retrieval context resident at the end of a multi-turn session than a file-reading agent's do (67K tokens against 18K on VS Code) — fewer tokens processed and a larger persistent footprint are both true at once. And its scope stops at navigation by its own README's account: no rename, no move, no codemod, no taint analysis, no SARIF, no dead-code removal, and no session memory of any kind. Its framework work links URL patterns to handlers across 17 frameworks and does it well, but does not model controller → template or model → table; it parses 34 languages against our {{ site.data.counts.languages }}. Pick codegraph when orientation in an unfamiliar codebase is the whole job and the advertised-surface budget is tight. Pick trace-mcp when the job continues past reading. → [trace-mcp vs codegraph](/vs/codegraph.html)

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs Context Mode — the adjacent lane, not a rival</summary>

[Context Mode](https://github.com/mksglu/context-mode) (mksglu/context-mode, {{ site.data.competitors.context_mode.stars }} stars, TypeScript, v1.0.169) is the one entry here that is regularly mistaken for a competitor and is not one. Read at its source: its advertised tools (nine in the current README; eleven at our August 30 read, among them `ctx_execute`, `ctx_execute_file`, `ctx_index`, `ctx_search`, `ctx_fetch_and_index`, `ctx_batch_execute`, `ctx_stats`, `ctx_doctor`, `ctx_upgrade`, `ctx_purge`, `ctx_insight`) sit on eight runtime dependencies that contain **no code parser at all** — no tree-sitter, and nothing that resolves a symbol, an import edge or a call edge. Its "12 languages" are subprocess runtimes for *executing* scripts the agent writes, not grammars for parsing your code; reading that number as comparable to our {{ site.data.counts.languages }} is the single easiest mistake to make about these two tools. Its headline **99.4% median** figure (build 2.0.0-next.23, 2026-11-01, median of 5 runs) measures **tool-output bytes** kept out across 36 rows of ≥10 KB raw output — Context7 docs, Playwright snapshots, vitest and tsc output, an nginx log, a 500-row CSV — not tokens and not task success; the set is deliberately large-output-only, and its `BENCHMARK.md` ships the fixtures, which is more than most claims in this field do. A separate hosted Gateway reports −37.6% mean dollars per long session (3 pairs, Claude Opus 5.5) and −24.5% on six short tasks.

So the two products solve different halves of the same budget. Context Mode compresses what tools *return* — browser automation, logs, big API responses — and routes the agent toward computing over data instead of reading it; trace-mcp makes questions about *code* cheap to ask. Neither substitutes for the other, and running both is a reasonable setup, with the honest caveat that you then pay both advertised surfaces at session start (Context Mode's tools are always fully loaded; there is no preset system and no deferred loading). Two practical notes before you adopt it: it ships under the **Elastic License 2.0**, not an OSI licence, which is a policy question at many companies before anyone reads a feature table; and its session-continuity coverage is uneven across hosts — full on Claude Code, OpenCode and KiloCode, partial on Cursor, Codex CLI and Kiro, absent on Antigravity IDE and Zed. → [trace-mcp vs Context Mode](/vs/context-mode.html)

</details>

<a id="vs-codegraphcontext"></a>
<details markdown="1" class="competitor">
<summary>trace-mcp vs CodeGraphContext — the peer that drives the most SCIP indexers</summary>

[CodeGraphContext](https://github.com/CodeGraphContext/CodeGraphContext) (CodeGraphContext/CodeGraphContext, started by Shashankss1205, {{ site.data.competitors.codegraphcontext.stars }} stars, Python, MIT, v0.6.13 — self-classified `Development Status :: 3 - Alpha`, last pushed September 2, 2026) goes further on compiler-grade references than anyone else here, ourselves included. Read at source today: tree-sitter parsers for the 23 languages its README lists, plus an opt-in SCIP path (`SCIP_INDEXER=true` in `~/.codegraphcontext/.env`) that shells out to **eleven** Sourcegraph indexer families — scip-python, scip-typescript, scip-go, scip-rust, scip-java, scip-clang, scip-dotnet, scip-php, scip-ruby, scip-swift and scip-ctags, covering more than twenty file extensions (nine at the September 4 reading; scip-rust and scip-swift landed since) — folds their symbol data into the same property graph, and supplements with tree-sitter for the files SCIP did not cover. We ship SCIP too and the table above says so, but our bridge auto-runs **three** (scip-typescript, scip-python, rust-analyzer) and otherwise ingests a `.scip` index you produced yourself, so their coverage of the driven-indexer path is three times ours. Both sides are opt-in and both cost the same thing: every language needs its indexer binary installed first, and C/C++ additionally need a `compile_commands.json` compilation database or CodeGraphContext logs a warning and falls back to tree-sitter for that repo. It also ships two things nobody else here has. **Bundles** are portable `.cgc` pre-indexed graph snapshots — exportable, importable, and downloadable from a public registry hosted as a Hugging Face dataset (`cgc bundle load flask`) — so you can skip indexing a dependency by fetching someone else's graph of it; no other peer, ours included, offers that. And its datasource ingesters pull **MySQL, Redis and Cassandra** structure into the graph alongside the code.

Where it differs from us is surface, storage and scope. Its `tool_definitions.py` defines **29 tools and advertises all 29** — about 3.7K tokens of schema against our ~4.3k of schema, ~4.8K once the server-instructions block we also pay at session start is counted — with an `mcp.json` `disabledTools` **denylist** as the only trimming knob, the exact opposite of codegraph's one-tool opt-in allowlist and of our presets. Storage is a decision you have to make rather than a detail you never see: six backend options (FalkorDB Lite, FalkorDB Remote, KuzuDB, LadybugDB, Neo4j, Nornic DB), defaulting to FalkorDB Lite on Unix with Python 3.12+ and documented with unusual honesty — their own dependency comments record that Kùzu was archived upstream in October 2025 and that redis-py is pinned to 5.x to keep FalkorDB Lite's Unix-socket path working. trace-mcp ships one embedded SQLite+FTS5 store and no backend question at all. Framework awareness stops at two hardcoded Java Spring tools (`find_java_spring_endpoints`, `find_java_spring_beans`) rather than {{ site.data.counts.frameworks }} integrations resolving route → handler, controller → template and model → table. And it reads and analyses rather than writes: `find_dead_code`, cyclomatic complexity and `simulate_architectural_change` all report — no refactoring, codemods, taint analysis, SARIF output or code-linked decision memory. One thing it has that our fixed tool set does not: `execute_cypher_query`, a raw graph query escape hatch, if you are willing to write Cypher.

Pick CodeGraphContext when compiler-grade references on a mainstream language justify installing an indexer toolchain, or when a pre-built bundle saves you an index you would otherwise build. If you are looking for a CodeGraphContext alternative, pick trace-mcp when you want one embedded store, framework edges and a write path. The full head-to-head, including where their reference resolution beats ours: [trace-mcp vs CodeGraphContext](/vs/codegraphcontext.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs SocratiCode — hybrid vector search vs zero-setup code intelligence</summary>

{: #vs-socraticode}

[SocratiCode](https://github.com/giancarloerra/SocratiCode) (giancarloerra/SocratiCode, {{ site.data.competitors.socraticode.stars }} stars, TypeScript, AGPL-3.0-only / commercial dual license, v1.13.0) pairs Qdrant vector search with ast-grep AST syntax parsing across 19 languages. It delivers hybrid dense-vector plus keyword search via Reciprocal Rank Fusion (RRF), manages cross-agent concurrency locks for multi-agent workflows, and generates an interactive in-browser HTML graph visualization with Vis.js (`codebase_graph_visualize`).

Where it differs is infrastructure and semantics. SocratiCode requires Docker running local Qdrant and Ollama containers (or external API keys), advertises all 25 tools unconditionally without preset filtering, parses syntax without resolving framework connections, and ships under copyleft AGPL-3.0. trace-mcp runs locally with zero external infrastructure (your code and index stay on your machine — see [privacy](/privacy.html))—single `npx trace-mcp` with embedded SQLite+FTS5 and local ONNX embeddings—under permissive MIT, with {{ site.data.counts.languages }} languages, {{ site.data.counts.frameworks }} framework integrations, and active refactoring tools. Full head-to-head: [trace-mcp vs SocratiCode](/vs/socraticode.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs TokenSave — 11 core tools plus a meta-tool vs framework-aware graph depth</summary>

{: #vs-tokensave}

[TokenSave](https://github.com/tokensave-dev/tokensave-cli) (tokensave-dev/tokensave-cli, moved from `aovestdipaperino/tokensave`; {{ site.data.competitors.tokensave.stars }} stars on the active repo, Rust, MIT, benchmark v7.19.1, 2026-12-06) builds a code knowledge graph stored in embedded libSQL (a SQLite fork) with tree-sitter AST parsing across 50+ languages. Its current README lists **11 core tools plus `tokensave_more`** by default — the "86 tools / 85+ advertised" figures from our September read are stale — and it isolates grammar parsing in subprocess worker pools, supports opt-in per-branch index databases, and provides string-replacement edit primitives.

Its published retrieval savings — **96.0–98.5%** across 4 pinned repositories (TokenSave CLI, FastAPI, ripgrep, Vue; v7.19.1, 2026-12-06) — are measured against the **full content of every file** the context comes from, not grep-top-3, and its own docs state it does not run an agent or check answers: do not compare that percentage directly with jCodeMunch's grep-top-3 figure or ours. Its separate end-to-end agent pilot (December 20–24, 2026; n=20 per arm) is the more honest artefact: it publishes every arm, confidence intervals and failures, including cells where it shows no difference and a Sonnet cell that is **worse** (cost ×1.10, input tokens ×1.56) beside big winners (cost ×0.28, input tokens ×0.20).

Where it differs from us: framework depth, refactoring semantics and output accounting. Its extractors capture syntax with zero framework route/controller/model awareness, and its edit tools operate on text slices rather than AST-verified nodes. trace-mcp ships a lean 19-tool `minimal` default (~4.8K tokens), constructs typed semantic edges across {{ site.data.counts.frameworks }} frameworks, provides AST refactoring tools (`refactor_rename`, `refactor_extract`, `refactor_move`), and runs OWASP Top-10 taint analysis. Full head-to-head: [trace-mcp vs TokenSave](/vs/tokensave.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs Narsil-MCP — 4-layer RDF graph vs framework-aware code intelligence</summary>

{: #vs-narsil-mcp}

[Narsil-MCP](https://github.com/postrv/narsil-mcp) (postrv/narsil-mcp, {{ site.data.competitors.narsil_mcp.stars }} stars, Rust, MIT OR Apache-2.0, v1.7.0) models repositories according to the Code Context Graph (CCG) v0.2 specification, storing symbols and dependencies as RDF triples in an `oxigraph` SPARQL triple store with `tantivy` LZ4 search. It exposes 90 MCP tools across four presets (`minimal`, `balanced`, `full`, `security-focused`), an embedded Axum HTTP server with a React visualization SPA, and 147 syntactic security rules.

Where it differs is query ergonomics, framework depth, and code modification. Narsil-MCP exposes raw SPARQL querying over RDF triples, which introduces substantial prompt and URI hallucination overhead for AI models; trace-mcp exposes deterministic typed MCP primitives (`get_callers`, `get_change_impact`, `find_usages`). Narsil-MCP extracts syntax for 32 languages without framework route/controller/model awareness; trace-mcp constructs semantic edges across {{ site.data.counts.frameworks }} frameworks. Crucially, Narsil-MCP is strictly read-only with zero refactoring write tools and zero session memory; trace-mcp executes atomic AST refactorings (`refactor_rename`, `refactor_extract`, `refactor_move`, `refactor_codemod`) and maintains code-linked decision memory with staleness verification. Full head-to-head: [trace-mcp vs Narsil-MCP](/vs/narsil-mcp.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs GitNexus — permissive graph intelligence vs proprietary PolyForm clustering</summary>

{: #vs-gitnexus}

[GitNexus](https://github.com/abhigyanpatwari/GitNexus) (abhigyanpatwari/GitNexus, {{ site.data.competitors.gitnexus.stars }} stars, TypeScript / Node.js, PolyForm-Noncommercial-1.0.0, v1.6.11) is one of the largest code knowledge graph tools by stars. It pairs native C++ Tree-sitter grammars across 10 languages with embedded LadybugDB (a Kùzu fork) and in-memory Leiden community detection (`graphology-communities-leiden`) computing modularity cohesion scores (`calculateCohesion`). It exposes 17 MCP tools, including Program Dependence Graph analysis (`analyze --pdg`) with control dependence (CDG) and reaching definitions (REACHING_DEF), and an escape hatch for raw Cypher queries (`cypher`).

Where it differs is licensing, prompt efficiency, framework semantics, and write capabilities. GitNexus is distributed under PolyForm Noncommercial 1.0.0, which strictly forbids commercial and enterprise usage without a proprietary commercial license, whereas trace-mcp is 100% permissive open-source under MIT. Its raw Cypher querying tool shifts query formulation onto the LLM, inviting prompt overhead and syntax hallucinations, while trace-mcp serves typed, schema-validated MCP tools. GitNexus requires native C++ Tree-sitter builds via `node-gyp-build`, whereas trace-mcp runs anywhere via WASM-sandboxed `web-tree-sitter`. Its own vendor-run DeepSWE benchmark (Akon Labs, 3,471 trials, GPT-5.6-terra) reports **68.4% pass vs 37.0% bare** at $0.6008 vs $0.6631 per trial — a task-success result, but vendor-run, not independently reproduced, under a noncommercial licence. GitNexus extracts syntax without deep framework semantics, whereas trace-mcp maps {{ site.data.counts.frameworks }} frameworks (route-to-handler, controller-to-template, ORM-to-table) and provides atomic AST refactoring write tools (`refactor_rename`, `refactor_extract`, `refactor_move`, `refactor_codemod`) and OWASP Top-10 taint analysis. Full head-to-head: [trace-mcp vs GitNexus](/vs/gitnexus.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs ast-grep — pattern search vs a persistent graph</summary>

{: #vs-ast-grep}

[ast-grep](https://github.com/ast-grep/ast-grep) (ast-grep/ast-grep, {{ site.data.competitors.ast_grep.stars }} stars, Rust, MIT) is structural `grep`: patterns written as ordinary code with `$METAVAR` wildcards, matched against tree-sitter ASTs, rewritten in place, linted from YAML rules — multi-core, zero daemon, packaged on every installer. It is the sharpest tool in this field for shape-based rewrites ("every `x && x()` becomes `x?.()`"), and it wins that job outright against anything graph-shaped. What it has no answer for is the edge: no stored call graph, no transitive impact, no framework relations, no MCP surface — per-invocation scans rather than an index an agent queries across forty turns. Pick ast-grep for codemods and CI lint; pick the graph when the question is structural or the session is long. Full head-to-head: [trace-mcp vs ast-grep](/vs/ast-grep.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs Continue — the agent vs the index it queries</summary>

{: #vs-continue}

[Continue](https://github.com/continuedev/continue) (continuedev/continue, {{ site.data.competitors.continue_dev.stars }} stars, TypeScript, Apache-2.0) is the pioneering open-source coding agent: VS Code extension, JetBrains plugin and CLI with bring-your-own-model configuration. Read its maintenance notice before adopting — the README states the repository is read-only after its final 2.0.0 release. The comparison is barely a rivalry: Continue is the loop you talk to, trace-mcp is the persistent graph ({{ site.data.counts.languages }} languages, {{ site.data.counts.frameworks }} framework integrations, SQLite + FTS5) that any agent queries for scoped structural answers instead of re-reading files. If you run a maintained agent today, the graph composes with that one instead. Full head-to-head: [trace-mcp vs Continue](/vs/continue.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs Aider — the terminal loop vs the graph beside it</summary>

{: #vs-aider}

[Aider](https://github.com/Aider-AI/aider) (Aider-AI/aider, {{ site.data.competitors.aider.stars }} stars, Python, Apache-2.0) is the terminal pair programmer everything else is measured against: repo map into the prompt, edit, lint/test retries, auto-commit with sensible messages, against almost any model including local ones. The map is the best "just give the model context" mechanism here, and on repos that fit in context it is simpler and often cheaper than any graph. Where it stops is edges and persistence: the map is rebuilt per session and the model re-derives structure from text, while the graph stores callers, impact and framework wiring as queryable edges with code-linked memory across sessions. Run the loop for edits; query the graph for the structural question before each one. Full head-to-head: [trace-mcp vs Aider](/vs/aider.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs Cody — enterprise cloud search vs a local graph</summary>

{: #vs-cody}

Cody was Sourcegraph's AI assistant on hosted code search — and the status notice comes first: Free, Pro and Starter ended July 23, 2025, the `sourcegraph/cody` repository is a 404, and only Cody Enterprise for existing customers plus an archived snapshot ({{ site.data.competitors.cody.stars }} stars) remain. What Cody Enterprise still owns is org-wide search over local and remote repos with someone else operating the infrastructure — the one thing a local-first tool cannot offer. What trace-mcp offers instead is the index living with the code: no account, no per-seat meter, no code leaving the machine, with framework edges and cross-session memory the hosted assistant does not keep. Full head-to-head: [trace-mcp vs Cody](/vs/cody.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs ripwire — the per-call map vs the stored graph</summary>

{: #vs-ripwire}

[ripwire](https://github.com/redhat-et/ripwire) (redhat-et/ripwire, {{ site.data.competitors.ripwire.stars }} stars, C++, Apache-2.0) is the ripgrep of AI context: a zero-dependency offline binary rendering a ranked map — signatures, callers, blast radius, tests-to-run, quality deltas — per invocation, with the MCP server deliberately optional because schemas cost context. It is also the best-argued peer here: published evals with the defeats named, per-edge honesty labels, verdict-style outputs for orchestrators. The gap is the narrowest on this site — per-call map versus persistent index, CLI pipe versus MCP core product, syntax-and-calls versus {{ site.data.counts.frameworks }} framework edges with an AST write path. Full head-to-head: [trace-mcp vs ripwire](/vs/ripwire.html).

</details>

<details markdown="1" class="competitor">
<summary>trace-mcp vs IDE context — authored guidance vs derived structure</summary>

{: #vs-ide-context}

Cursor rules (`.cursor/rules`, team rules, `AGENTS.md`) and Copilot instructions (repo-wide file plus path-specific instruction files) are markdown guidance telling the agent how to work here — versioned, glob-scoped, team-enforceable, nearly free. No instruction file holds an edge: "check callers before editing" still sends the agent searching, while the graph answers in one call. Rules carry team judgement the code cannot contain; the graph carries resolved structure the rules cannot contain. Keep the rules; add the graph underneath. Full head-to-head: [trace-mcp vs IDE context](/vs/ide-context.html).

</details>

<details markdown="1" class="competitor">
<summary>If you are comparing two of the alternatives to each other</summary>

Not every reader arrives having already picked us. [Repomix vs codegraph](/vs/repomix-vs-codegraph.html) puts those two head-to-head on their own terms — packing versus indexing — with where each is honestly weak (Repomix computes nothing; codegraph leaves a larger context footprint and says so; neither one writes code; neither benchmark is third-party) and where trace-mcp sits between them.

</details>

## Deep dive: how the two largest peers shape their tool surface

Both of the biggest projects in this space (by stars) made the same product call, independently, and it is the one place they are clearly ahead of trace-mcp today. Verified by reading their source on August 28, 2026, not their READMEs.

**The {{ site.data.competitors.codegraph.stars }}-star entrant (colbymchenry/codegraph, v1.6.0, TypeScript with a Rust kernel)** defines eight MCP tools — search, callers, callees, impact, node, explore, status, files — and by default **advertises exactly one of them**. `DEFAULT_MCP_TOOLS` is the single-element set `{explore}`; the rest stay fully implemented and re-enablable through a `CODEGRAPH_MCP_TOOLS` allowlist env var, but are not listed to agents. The stated reason, in a source comment: every other tool is a narrower slice of what `explore` already does, and *presence itself steers mis-picks*. Their whole advertised surface costs roughly **1,900 tokens** (~390 tokens of schema plus a ~5.8K-character server-instructions block). Two further mechanisms are worth noting: (1) `explore` carries a per-project **adaptive output budget** — total output cap, default file count, per-file cap and clustering threshold all tier on indexed file count, explicitly kept under the host's ~25K-char inline tool-result cap so the result is never externalised to a file the agent has to read back; (2) their file-reading tool deliberately mirrors the host's native Read contract byte-for-byte (`offset`/`limit`, `<n>\t<line>` output, "safe to Edit from") so it can be substituted for Read rather than competing with it.

**The {{ site.data.competitors.codebase_memory_mcp.stars }}-star entrant (DeusData/codebase-memory-mcp, pure C)** ships 17 MCP tools (~7K tokens of schema; 15 at our September 3 read) and adds **tool profiles**: `--tool-profile=scout` exposes 7, `--tool-profile=analysis` exposes 11, default exposes all 17. Re-verified September 3, 2026: 162 languages (up from 161) — 165 in the December 25, 2026 snapshot, with 48 client integrations — Hybrid LSP semantic type resolution across 12 languages, and two tools we had not catalogued — `manage_adr` (create/replace an Architecture Decision Record document) and `ingest_traces` (ingest runtime caller/callee counts to enrich the graph). Supply-chain posture is a deliberate selling point: SLSA Level 3, VirusTotal scanning of three behaviourally identical release candidates, OpenSSF Scorecard.

**Take:** `manage_adr` is a flat markdown document with get/update/sections modes — not code-linked memory, and no reason to copy it; trace-mcp's decisions already bind to symbol IDs and surface inside `get_change_impact`. `ingest_traces` is a genuinely missing capability (runtime-observed dynamic call edges that static analysis cannot see) but is a three-field payload — a thin veneer, worth revisiting only if users ask. The 161-language race stays out of lane, as before.

**What we took — and where it landed.** The August 2026 pass recorded a *default* tool surface small enough to be honest about as the thing to fix, and named a specific bug: the preset gate was silently bypassed on the default daemon-backed path, pinning every session at the full surface. **That is now shipped and closed.** Re-measured on August 30, 2026 with a real `initialize` + `tools/list` round-trip against the built server, reading the wire payload rather than counting names:

| Configuration | Tools | `tools/list` wire | Server instructions |
|---|---:|---:|---:|
| `preset: "minimal"` (shipped default) | 19 | ~4.3k tok | ~0.56K tok |
| `preset: "standard"` | 55 | ~14.2k tok | ~0.75K tok |
| `preset: "full"` (explicit opt-in) | 166 | ~37.0K tok | ~0.8K tok |
| `standard` + `description_verbosity: "none"` | 55 | ~8.4K tok | 0 |

The tool counts in that table are what *this* repo serves, not the preset's ceiling: registration is gated on detected frameworks, so `minimal` (19 tools) hits its ceiling here while `standard` (62 tools) serves 57 of its 62 and `full` ({{ site.data.counts.tools }} tools) serves 166. Quote the ceilings when comparing on paper and the live numbers when comparing session cost — the comparison table above quotes ceilings, so it stays checkable in CI. Measure the live surface on a cold index and you will read low: framework-gated registration only settles once the first index pass completes (a cold run measured 24 / 54 / 165).

So the honest default is **~4.8K tokens, not the ~51K this page used to quote** — a ~10.6× correction in our own favour, caused by five landed changes (preset honoured on the daemon path, seven deprecated aliases retired, `compact_schemas` extended to the whole surface, the default preset moved to `minimal` once `load_tools` made everything outside it one call away, and the 2026-12-24 surface trim to 19 tools with tightened descriptions) that this page had not caught up with. Re-measured on the wire December 24, 2026: 19 tools, 18,438 serialized chars / 4,286 o200k tokens of `tools/list` plus 559 tokens of server instructions.

<details markdown="1">
<summary>Three more mechanisms read at source: SDL-MCP, Serena and code-review-graph</summary>

**A third mechanism worth reading, from the budget-policy peer (GlitterKill/SDL-MCP, 467 stars, TypeScript; source read August 29, 2026, not its README).** It solves the same problem *losslessly* rather than by dropping tools. `src/gateway/index.ts` registers **four** namespace tools — `sdl.query`, `sdl.code`, `sdl.repo`, `sdl.agent` — each of whose wire schema is a `oneOf` over per-action envelopes (`buildGatewayWireSchema` in `src/gateway/thin-schemas.ts`), with the 29 flat tool names kept only as deprecated aliases behind `emitLegacyTools`. `src/gateway/compact-schema.ts` then flattens the union and deduplicates repeated sub-schemas into `$defs`/`$ref` before the schema ever reaches `tools/list`. Two further pieces sit on top: `src/mcp/response-projection/budgets.ts` quantises every tool *result* into eight fixed budget classes (120 / 200 / 500 / 1K / 2K / 8K tokens) rather than accepting an arbitrary caller number, with `Math.min(class, callerCap, 8K)` as the rule; and a result that overflows its class is returned as an opaque **handle** (`responseMode: "handle"`, recovered in 8 KiB pages) instead of being truncated, so nothing is silently lost. Their stated reason for fixed classes is that a size that varies per call makes responses prompt-cache-unstable — the same reasoning drives an explicit ban on timestamps, durations, session IDs, counters and machine paths in default responses.

**Take, with numbers rather than admiration:**
- **Namespace projection: not now.** It would take our 55-tool `standard` surface toward a handful of advertised entries, but it is a breaking change to every tool name, and it moves tool selection from the model's native tool-picker into a `oneOf` discriminator — a real accuracy risk we would be trading blind. Revisit only if the default surface stops shrinking by other means.
- **`$defs`/`$ref` deduplication: measured and rejected.** MCP gives every tool its own `inputSchema`, so `$ref` cannot be shared across tools — only within one. Measured on our own full surface, *all* duplicated property definitions across 165 tools total ~7.5 KB (~2.1K tokens, 4% of the wire), and the top offenders are already small (`output_format` ×10 = 2.6 KB, `detail_level` ×5 = 1.2 KB). Deduplication only pays after gateway consolidation puts many actions under one schema. Filed nothing; this closes the idea.
- **Handles instead of truncation: worth taking**, and independent of the two above.
- **Fixed budget classes: worth taking**, same reason.

**A fourth mechanism, from the largest LSP-native peer (oraios/serena, {{ site.data.competitors.serena.stars }} stars, Python; source read August 30, 2026 at commit `7fcbca7e`, not its README).** It is the only peer that shapes its tool surface along *two* axes instead of one, and the axes are not the one we use.

Serena has no persistent code *graph*: its `solidlsp` layer drives 73 language-server backends live (the README's "over 40 languages" counts languages, not backends), so there is no incremental index, no impact analysis, no PageRank, no co-change. It is not stateless, though — an earlier revision of this page said "every symbol query is an LSP round-trip", and a second source read (August 30, 2026, commit `43ae021`) found two pickled per-file document-symbol caches under `.serena/cache/<language>/`, versioned and keyed by content hash, loaded at startup. Warm symbol lookups survive a restart; what is never stored is edges. The rest of the comparison is about tool-surface shaping, which is where it is genuinely ahead.

The two axes are **context** (who is calling) and **mode** (what phase the work is in). Sixteen context files under `src/serena/resources/config/contexts/` — `claude-code.yml`, `codex.yml`, `vscode.yml`, `chatgpt.yml`, `desktop-app.yml` and so on — each carry an `excluded_tools` list and a per-client `prompt`. Ten mode files (`planning`, `editing`, `one-shot`, `no-memories`, …) carry a second `excluded_tools` list plus phase-specific instructions. `ToolSet.apply()` in `src/serena/agent.py` composes them as ordered set operations over a default-enabled registry, with `included_optional_tools` re-adding, `fixed_tools` overriding wholesale, and a `LEGACY_TOOL_NAME_MAPPING` so renames don't break configs.

Three details are worth recording precisely, because they are the reasoning and not just the shape:

1. **A host's native tools are treated as capability already present, not as competition.** The `claude-code` context excludes `read_file`, `create_text_file`, `find_file`, `list_dir`, `search_for_pattern` and `execute_shell_command` — six tools, deleted from the wire, on the stated grounds that a CLI agent already has them. The `codex` context excludes a slightly different set (it keeps `search_for_pattern`, drops `replace_content`). The suppression list is a per-host claim, and it is data in a YAML file rather than a branch in code.
2. **The prompt names the agent's rationalizations and pre-refutes them.** The `claude-code` prompt does not stop at a routing table; it carries an explicit "Disallowed reasoning" block listing the three excuses agents use for falling back to a native read — "I already know the path", "one Read call is faster than three Serena calls", "the built-in tool description says to use Read for known paths" — and instructs that catching yourself on one of them *is* the signal to switch. This is the same enforcement goal the budget-policy peer pursues by generating client-side hook files, solved in-band for the cost of a few hundred tokens and no files written to the user's repo.
3. **Per-host wire quirks are configuration too.** `structured_tool_output: false` in the `claude-code` context exists because that host does not unpack structured tool output and re-escapes it; `single_project: true` drops project-switching tools entirely whenever a project is given at startup, rather than advertising a switcher that cannot be used.

**Take, with the boundary drawn:**
- **Client-aware tool suppression: taking it.** We read `clientInfo` at `initialize` and currently discard it. Our preset answers "how much capability", which is the right coarse knob and stays; what it cannot express is "this host already has a file reader". The two compose — profile filters after preset — and unlike every other remaining lever on advertised cost, this one gives up no capability, because a tool the host already provides was never ours to lose. Filed as a scoped issue with a per-profile wire measurement required before merge.
- **Rationalization-refuting instructions: taking it,** and separately, because it is a prompt change that can land on its own. Our block routes but does not persuade; the evidence that routing alone is insufficient is in our own repo, where the development instructions needed a pre-tool hook to stop the fallback the routing table had already forbidden. Budget is the constraint: net-neutral or cheaper against the current ~0.56K, measured on the wire, with the behavioural ratio measured rather than assumed.
- **Modes (phase-scoped tool sets): passing for now.** Contexts are inferable — the host tells us who it is. A mode is not: it needs the user to declare "I am planning" versus "I am editing", and a knob nobody sets is a knob that costs documentation and delivers nothing. Revisit only if a host ever surfaces its own phase.
- **`fixed_tools` / wholesale override: already covered** by `load_tools` plus explicit preset config; adding a third override path would be strictly more surface for the same outcome.

**A fifth mechanism, from the incremental-graph peer (tirth8205/code-review-graph, {{ site.data.competitors.code_review_graph.stars }} stars, Python; source read September 2, 2026 at commit `b58668751ab0`, not its README).** It is not a tool-surface idea at all — on that axis this peer is the furthest behind, registering 29 `@mcp.tool()` handlers in `code_review_graph/main.py` at the September read (30 in the December 25 snapshot) and advertising every one of them by default; its own docstring puts the cost at "~8k description tokens per LLM turn" and offers only a manual opt-in allowlist (`serve --tools ...` / `CRG_TOOLS=`) to trim it. The idea worth taking is somewhere else entirely: `code_review_graph/uncertainty.py` treats **an empty result as a first-class answer that owes the caller a reason**.

The reasoning in that file's own module docstring is the part that generalises. A bare `result_count: 0` is ambiguous between "the code really has no such relationship" and "this graph cannot see that relationship" — the target was never indexed, the graph is behind the working tree, or the language has a known static-analysis blind spot. An agent reads the first meaning, then either draws a wrong conclusion or abandons the graph and scans the whole repository by hand. So a single capped sentence on the empty case is a token *saving*, not a cost: roughly thirty tokens of honesty in place of a multi-thousand-token fallback. The implementation keeps that trade honest — a hard `MAX_CONFIDENCE_CHARS = 140` budget, attached only when the result list is empty, so every response that carries results stays byte-identical.

What makes it more than a nice message is that the blind spots are **data keyed by (language, query pattern)**, not scattered conditionals: a `LanguageGap` table pairs a language set with the exact query patterns the gap can affect, so a container-resolution caveat lands on `callers_of` and `tests_for` and never on a file summary, whose empty result has nothing to do with call resolution.

**Take, with the boundary drawn:**
- **Empty-result confidence markers: taking it.** Zero-result answers on our navigation and impact tools should say whether the zero is real or a known limit, under a hard character cap, and only when the result set is empty.
- **A hand-maintained gap table: passing, and we can do better.** Their table is written by hand and has to be pruned by hand as gaps get fixed (the docstring says exactly that). We already store a `resolution_tier` on every edge (`scip_resolved` > `lsp_resolved` > `ast_resolved` > `ast_inferred` > `text_matched`), so the same note can be *derived* from the actual resolved-edge share for that language in the indexed repository, and it goes stale on its own when the numbers move. Their edge model carries only two values here — `EXTRACTED` and `INFERRED`, with `INFERRED` written by the scoped resolver on rewrite — which is why they cannot derive it and we can.
- **Their headline token figure: passing on the framing.** The current README claims **63× median** per-question reduction against the whole codebase across six repositories (36×–376×, re-captured 2026-08-02), and **6.65× median against an agent that greps and reads the top 3 files** — the more honest comparison point — against a whole-corpus baseline that the same README concedes "no real agent pays". Our own comparable figure comes from real merged pull requests rather than a synthetic upper bound, and we should keep it that way.

Their storage model is otherwise conventional and holds no surprise for us: a single SQLite file with `nodes` / `edges` / `metadata` tables, qualified-name strings rather than ids as edge endpoints, tree-sitter via `tree-sitter-language-pack`, networkx for traversal, igraph only as an optional extra for communities. → [trace-mcp vs code-review-graph](/vs/code-review-graph.html)

</details>

## Does anyone here measure quality, or only tokens?

Every project on this page that publishes a number publishes a *cost* number.
This section asks the other question — whether the tool changes how well the
agent does the job — and answers it by reading each project's own benchmark
tree rather than its headline. Read September 7, 2026 through the GitHub API;
refreshed December 25, 2026 from vendor documents and source snapshots; nothing
was cloned or executed.

The axis that matters is not "is there a benchmark". It is **what is being
graded, against what ground truth, and next to what baseline.** Retrieval
metrics grade the ranked list. Capability inventories grade whether a tool can
answer at all. Only an answer-level arm grades the thing a user actually cares
about: did the agent get it right.

| Project | What its published benchmark grades | Baseline arm | Ground truth | Published a result against itself |
|---|---|---|---|---|
| **trace-mcp** | Answer level — did the review understand the change | Naive file loading | The PR's own diff, judged blind | Yes |
| jCodeMunch | Tokens; separately nDCG@k / MRR@k / Recall@k | grep-top-3 and read-all | Pinned `(query, expected ids)` fixtures | Yes, repeatedly |
| code-review-graph | Impact precision/recall, search quality | grep-top-3 | Git co-change, plus a circular mode labelled as one | Yes |
| LeanKG | Context precision/recall/F1 and tokens | No-tool arm | Committed `ground_truth.json` | Yes |
| codegraph | Retrieval recall and MRR | Per-benchmark A/B | Expected symbol lists | Per-experiment |
| Serena | Capability delta over built-in tools | Built-in tools, same tasks | None — the agent judges itself | Yes, qualitatively |
| codebase-memory-mcp | `BENCHMARK.md` capability inventory; arXiv paper: answer quality | File-exploration agent (92%, paper); none in `BENCHMARK.md` | Hand-graded PASS/PARTIAL/FAIL | Per-language scores; 83% vs 92% in paper |
| TokenSave | Retrieval tokens; separately an end-to-end agent pilot | Full-file content (retrieval); guided vs baseline arm (pilot) | Task checks per repo | Yes — publishes no-difference and losing cells |
| GitNexus | Task pass rate (DeepSWE, vendor-run) | Bare agent (37.0%) | Task tests | Yes — vendor-run, not reproduced |
| Roam-Code | Tokens and turns | Vanilla agent | Preregistered targets | Yes — publishes MISSED |
| Context Mode | Tool-output bytes | Uncompressed output | Committed fixtures | No |
| CodeGraphContext, SocratiCode, CodeGraph (codegraph-ai) | No quality benchmark — parser micro-benchmarks or one perf script | — | — | — |

<details markdown="1">
<summary>Project by project: what each published benchmark actually grades</summary>

What that table means, project by project, in the places where the summary line
is doing too much work:

- **[jCodeMunch alternative](/vs/jcodemunch.html) is the most careful token benchmark in this field, and it says
  so about its own limits first.** `benchmarks/METHODOLOGY.md` states in its
  scope section that the benchmark "does **not** measure answer quality,
  latency, or end-to-end task completion". Its published lookup figure is
  **96.3% fewer tokens than grep-top-3** across 15 queries on three pinned
  repositories (tiktoken `cl100k_base`; 40.1× pooled, 11.3×–132.5× per query),
  with the read-all result (338.5×) explicitly labelled a ceiling nobody pays.
  Every modelling choice in its
  realistic baseline is documented as made *against* itself — grep costed at
  `rg -l` paths only, with a note that costing matched lines instead would move
  its own headline from ~28× to ~49×. It also ships the retrieval-quality **CI gate** this page's audit took as its
  template: a replay harness of pinned query fixtures scoring aggregate
  nDCG/MRR/Recall, wired to a workflow that exits non-zero if any metric drops
  more than 2% relative to a committed golden baseline. Our equivalent joined
  CI on December 25, 2026 (`.github/workflows/replay.yml`, `pnpm replay:check`).
- **code-review-graph runs the honest-ground-truth argument in source.** Its
  impact benchmark emits two ground-truth modes side by side and names the first
  one `"graph-derived (circular — upper bound)"` in a string constant, with a
  docstring explaining that recall in that mode is an upper bound by
  construction. The second mode seeds one changed file and grades against the
  *other* files the author touched in the same commit. A second docstring
  records that a thrown analysis used to fall back to `predicted = set(changed)`,
  "guaranteeing a fake recall of 1.0" — a self-inflicted defect published rather
  than quietly fixed.
- **Serena is the only peer measuring anything at the workflow level, and it
  argues explicitly against ground truth.** Its evaluation is one prompt, ~20
  tasks run twice — once with its tools, once with built-ins — across five
  agent/codebase pairs, with the agent acting as both executor and judge. The
  methodology page devotes a section to why fixed-answer benchmarks are a poor
  fit for an augmentation layer. The reports do carry negative deltas honestly
  (small edits ~4.5× cheaper with built-ins). What they cannot carry is a
  correctness rate: there is nothing to be correct against.
- **codebase-memory-mcp's `BENCHMARK.md` has no baseline arm; its paper does, and the
  baseline answers better.** The published `docs/BENCHMARK.md` grades whether its
  own tools answer 12 questions per language, with up to five retry strategies
  per question — a capability inventory, not a delta. Its vendor-authored arXiv
  preprint (2603.27277, 31 repositories, not peer-reviewed and not reproduced)
  does compare against a file-exploration agent: 10× fewer tokens and 2.1×
  fewer calls, but **83% answer quality against 92%** for exploration. That
  quality deficit is the number to read next to the savings. The design that
  *would* be a delta in the repo itself, a blind LLM-judge A/B against a
  Grep/Glob/Read arm with randomized labels and a position-bias check, is
  unexecuted: `docs/EVALUATION_PLAN.md` opens by stating it "is a **plan, not a
  result set**" and "contains no scores".
- **TokenSave's agent pilot publishes its losses.** The Dec 20–24, 2026 pilot
  (n=20 per arm, Haiku 4.5 and Sonnet 5.6, runs not pooled) reports pass
  counts, cost ratios and confidence intervals for every cell — big wins (cost
  ×0.28, input tokens ×0.20), cells with no difference shown, and one Sonnet
  cell that is **worse** (cost ×1.10, input tokens ×1.56). Its retrieval
  figure (96.0–98.5%) is against full-file content and explicitly checks no
  answers; the pilot is the honest half.
- **Roam-Code's preregistration is still the best method move anyone here has
  made**, and we adopted it. Its agent-eval matrix (4 agents × 3 modes × 5
  build tasks) would be an answer-quality measurement if it ran; the tree holds
  prompts and scoring scripts with no result set, and its score is computed by
  the product's own health command — the tool under test grading its own effect.

</details>

**So the position, stated plainly: measuring the cost of context is normal here,
and measuring what the context does to the answer is not.** Four projects grade
retrieval — which list came back — and one grades the agent's own opinion of the
workflow. None publishes a baseline-versus-tool comparison of whether the agent
got the task right. That is the arm this project runs: the same
{{ site.data.pr_context_quality.pr_count }} merged pull requests reviewed twice,
scored blind against each PR's own diff, at
{{ site.data.pr_context_quality.trace_understood }} understood against naive file
loading's {{ site.data.pr_context_quality.baseline_understood }} and
{{ site.data.pr_context_quality.trace_false_positives }} false positives per PR
against {{ site.data.pr_context_quality.baseline_false_positives }}. It is one
task, one packing strategy and one judge, and it is not offered as proof of
anything wider. Its credential is the run before this one: on September 6, 2026
the same harness published **MISSED** on both preregistered bars — 50%
understood against the naive arm's 65%, a 15-point loss — and that verdict
stayed on [the preregistration page](/perf/prereg-pr-quality/) while the defect
behind it was found and fixed. A bar you can fail is the only kind worth
declaring.

**The retrieval-replay gate we were behind on is now wired.** A
retrieval-quality regression gate is deterministic and costs no model calls:
frozen query fixtures, aggregate rank and recall metrics, a committed golden
baseline, a build that fails on a relative drop. We had the harness —
`benchmarks/replay/` holds the fixtures and `scripts/replay-eval.ts` scores
them against `benchmarks/replay/baseline.json` — but no workflow ran it, and
the committed baseline was dated April 30, 2026 at a flat 1.0 on every metric.
On December 25, 2026 (#2167) `.github/workflows/replay.yml` wired it into CI:
`pnpm replay:check` runs on pushes to master, pull requests, `merge_group` and
manual dispatch, indexing the repo in a fresh temporary `TRACE_MCP_HOME` with
no daemon and `semantic: "off"` (no embeddings, no network). It scores **44**
pinned lexical queries — TypeScript sources plus 22 fixture languages — on
nDCG@10, MRR and Recall@10 against a committed baseline (0.9703 / 0.9602 /
1.0, commit `a24a5ccd`), and fails when any aggregate metric drops more than
**2% relative**. It is a separate workflow, not part of `ci-gate`. The harness
sat unwired for four months; that is the part worth remembering.

<details markdown="1">
<summary>Six practices across the credible benchmark programs</summary>

**What the strongest benchmark programs here do — and where each of us stands.**
Six practices recur across the credible programs: commit the fixtures and raw
per-query results (jCodeMunch, TokenSave, Context Mode, and our PR benchmark
that keeps its losing cases); put the caveat in the same document as the
headline (jCodeMunch's METHODOLOGY, code-review-graph's limitations, TokenSave's
losing cell, our MISS); stamp the build, commit and date (ours does); wire a
deterministic replay gate into CI (jCodeMunch does; ours shipped in
`.github/workflows/replay.yml` on December 25, 2026); score cost and
correctness (our PR review benchmark, GitNexus's
DeepSWE, TokenSave's agent pilot); and never quote a percentage without its
baseline and unit (grep-top-3, full-file, output bytes, whole codebase — each
answers a different question). jCodeMunch's METHODOLOGY and TokenSave's agent
pilot are the two most useful templates we did not write ourselves.

</details>

**What we claim, and what we do not.** trace-mcp's differentiator is not a
headline token percentage: it is a **baseline-versus-tool, answer-level**
quality result, preregistered and judged blind, that publishes a **MISS** and
keeps its losing case — plus local-first operation with an anonymous, opt-out
daily usage ping and an MIT licence. We do **not** claim the smallest default tool surface (codegraph ships
one advertised tool at ~1,900 tokens; codebase-memory-mcp 17 at ~7K; our
19-tool `minimal` default is ~4.8K, and our 10-tool `router` preset at ~1.3K
is opt-in), automatic compact wire output by default (we added per-call
`output_format: "auto"` on December 25, 2026 — TOON when it is ≤85% of compact
JSON bytes, the same 15% break-even as MUNCH — but `auto` is opt-in on the 13
tools that declare `output_format` and the default stays `json`; jCodeMunch's
`format=auto` applies by default), or uniform absence/degraded verdicts (we
have fragments in `plan_turn` and empty-result notes; jCodeMunch's degraded
contract and code-review-graph's `uncertainty.py` are further ahead). Those
three gaps — default surface, compact-output-by-default, absence verdicts — are
stated here rather than left to inference. The fourth gap this page used to
list — a wired retrieval replay gate — closed on December 25, 2026 (#2167).

## Honest assessment: where competitors lead

No tool is uniformly ahead. trace-mcp is the only one combining framework-aware code intelligence + a refactoring engine + code-linked session memory in a single local MCP server — but on individual axes, specialists go deeper. As of July 2026, six of the seven gaps identified in the June re-verification have shipped and gone through an adversarial deep-validation pass (not just unit tests — a second pass that tried specifically to break each feature). That pass surfaced real bugs, which is itself worth being transparent about:

<details markdown="1">
<summary>Shipped and adversarially validated — and what the validation found</summary>

**Shipped and adversarially validated:**

- **AST-based rewrite engine.** `apply_codemod` now runs on `@ast-grep/napi` (true AST pattern matching, metavariable substitution, no false matches in strings/comments), auto-falling back to the regex engine for non-AST languages. `extract_function` is re-enabled with AST free-variable analysis. Deep validation found and fixed a real crash risk: the native `.node` binding can be silently dropped by npm's known optional-dependency bug (npm/cli#4828), and the codemod/extract modules did static top-level imports of it — meaning a missing binding **crashed the whole MCP server at startup**. Fixed with lazy loading and graceful degradation (verified via a real fresh `npm install` reproducing the drop). Also found and fixed: a shadowed-variable slice could reference the wrong out-of-scope binding in the generated `return`; a genuine multi-return-value slice silently dropped the second binding instead of being rejected; a zero-match codemod returned a hard tool-call error for the normal "nothing to change" outcome.
- **Compiler-grade reference precision via SCIP.** A new `scip_resolved` edge tier (above `lsp_resolved`) ingests precomputed `.scip` indexes (scip-typescript / scip-python / rust-analyzer→SCIP) offline — no live language-server process needed. Deep validation ran a **real `scip-typescript` indexer** end-to-end (not just synthetic protobuf bytes) and found the subsystem produced **zero `scip_resolved` edges on any real input, ever** — two decoder bugs (a length-field evaluation-order bug that corrupted every subsequent read; range fields decoded as zig-zag instead of plain varint, corrupting every position) had passed the original synthetic tests only because the hand-written test fixture shared the same wrong assumptions as the buggy decoder. Both fixed and locked in with a permanent captured-`.scip` regression fixture.
- **Staleness verification of code-linked memory.** `query_decisions`/`get_wake_up` now verify a decision's linked `symbol_id` still resolves and its source is unchanged since `created_at` before serving it — the Kage-style guarantee. Deep validation found the "fail open" contract (never hide a decision just because verification itself errored) was not actually enforced — an internal Store error propagated uncaught, and the recall-timeout fallback then silently returned an *empty* list, i.e. fail-closed data loss disguised as fail-open. Fixed. Also found and fixed a performance issue: verifying 100 decisions could take ~3.1s (synchronous git subprocess spawns per decision); memoized to ~95ms for the common case of decisions clustered on a handful of files (the fully-scattered worst case is unchanged and remains open, see below).
- **Decision-retrieval quality + a tracked benchmark.** `query_decisions` now fuses FTS5 + embedding similarity (reusing the existing Signal Fusion engine) with FTS5 as the zero-dependency fallback, plus a tracked recall@k/MRR benchmark. Deep validation found the benchmark *script* itself was broken (pointed at a build path that doesn't exist under this repo's bundled output) and had silently drifted from the tracked fixture it was supposed to measure. Fixed to run against the real fixture; corrected numbers: recall@1=0.594, recall@3=recall@5=0.969, MRR=0.823.
- **SARIF 2.1.0 output.** `scan_security` / `detect_antipatterns` / `check_quality_gates` now support `output_format: "sarif"`. Deep validation installed a JSON-schema validator and checked real generated payloads against the actual OASIS SARIF 2.1.0 schema (not just eyeballed the shape) — all required fields validated across all three finding shapes. Also found and fixed: the embedded `$schema` URL pointed at a moved/dead (404) location; corrected to the canonical OASIS URL.
- **Real CFG with loop back-edges.** `get_control_flow` now emits loop back-edges, loop-exit edges, and try/catch/finally merge nodes instead of a branch-only tree. Deep validation found and fixed a real pre-existing bug independent of the back-edge feature: the do-while detector matched *any* identifier starting with "do" (`doOuter()`, `document.write()`, `download(x)`) as a loop, injecting phantom back-edges and corrupting cyclomatic complexity on ordinary code. Verified separately: nested loops get correctly independent back-edges, `break` doesn't create a false back-edge, `continue` is modeled distinctly, switch/case fallthrough is branches not a flattened block.
- **Type-aware SAST.** `taint_analysis` now prunes flows that provably terminate at a non-string value (numeric/boolean coercion). Deep validation focused on the highest-risk failure mode for a security tool — silent false negatives from over-pruning — and found two real ones: a variable narrowed to numeric at one point but reassigned to attacker-controlled string input *before* the sink was still (wrongly) pruned; string concatenation and template-literal taint propagation (`s = '' + id`, `` `p-${id}` ``) wasn't tracked at all, producing zero flows for classic injection shapes. Both fixed; verified the fixes don't regress the pruning itself (`String(x)` casts and non-sanitizing look-alike wrappers still flag correctly).
- **IaC as first-class graph nodes.** K8s manifests, Kustomize overlays, and docker-compose→Dockerfile links are now `Resource`/`Module` graph nodes with `imports` edges, not just `get_artifacts` discoveries. Deep validation found the cross-file resolution was worse than "not wired": Kustomize/compose import edges were persisting as **useless source→source self-loops**, and a second bug meant multiple resource references (`resources: [a.yaml, b.yaml]`) silently collapsed into a single edge because they shared one SQLite `INSERT OR IGNORE` key. Fixed with a real post-pass resolver (modeled on the existing wikilink resolver) that now correctly traverses Kustomize Module → Resource and compose service → Dockerfile. Also found Terraform/HCL module→source edges were fully implemented but silently dropped at persist time for lack of a source symbol — fixed.

**Closed the same day it was found (September 5, 2026).** The September 5 profiling pass found one project in this table doing something none of the rest do, us included: it commits a preregistration *before* it measures — question, metric formula, frozen corpus, a pass bar declared unadjustable after seeing data, a recorded prediction — then publishes a **MISS** against its own bar together with a control showing the bar had been calibrated against a corpus nobody can obtain. Our numbers were measured but neither preregistered nor stamped with the build they came from. Both figures on public surfaces now carry a preregistration ([PR review context](/perf/prereg-pr-context/), [aggregate response tokens](/perf/prereg-response-tokens/)), each labelled retrospective because the bars were written after the results were known, and each carries the version and commit it was measured at. The response-token figure publishes as **MISSED**, twice and on opposite halves of its bar. The first run cleared 25% at 29.3% but covered only 88.4% of recorded call volume against a declared 90%. Measuring the tail took coverage to 97.2% and the figure down to 21.1% — the unmeasured calls held the worst per-call ratios in the product, plus 1,731 calls to mutating tools that had been credited a `Read`/`Grep` baseline they never had. So the second run clears coverage and misses the headline. The bar was declared unadjustable and was not adjusted; the figure stays on the storefront at 21% with the miss stated next to it. `tests/docs/savings-claims.test.ts` fails CI on a published figure without a stamp or a preregistration.

</details>

**Still genuinely open (honest, not closed by the validation pass):**

- **Advertised tool-surface cost — narrowed ~10.6×, behind only the cheapest peer.** Re-measured December 24, 2026: the shipped default is the `minimal` preset at 19 tools / ~4.3k tokens of `tools/list` plus ~0.56K tokens of server instructions — ~4.8K in total, down from ~11.6K in August and the ~51K this page quoted before that. (`standard`, an explicit opt-in, has a 62-tool ceiling and serves 57 of them here, for ~14.4k.) The preset-bypass bug behind that number is fixed and closed. What remains is codegraph at ~1,900 tokens, ~2.5× below our default, by shipping a one-tool *capability* surface, and codebase-memory-mcp's 17 tools at ~7K of schema, above our ~4.8K. We defer 164 tools out of the default and keep them one `load_tools` call away. What is still ours to fix is that ~54% of the wire is *descriptions* — measured on the 55-tool `standard` surface, 37.1 KB of the 67.2 KB payload, of which 22.4 KB is tool descriptions and 14.7 KB parameter descriptions. (The earlier "~57% / 22.5 KB of 67.7 KB" reading on this page mixed the two: the KB figure was tool descriptions alone, the percentage was both.) `description_verbosity: "none"` cuts that same surface to 29.4 KB — roughly halving whichever preset you run — but at a cost to tool-selection accuracy nobody has measured. The middle setting is **not** unexplored: `description_verbosity: "minimal"` (first sentence plus the routing sentence for tool-family members, parameter prose stripped) and `instructions_verbosity: "minimal"` (a short key-tools block) are already implemented in `src/server/tool-gate-helpers.ts`, `src/server/instructions.ts` and `src/config.ts`. What remains unmeasured is their effect on tool selection before either becomes the default; the opt-in `router` preset — 10 meta-tools, ~1.3k tokens measured December 24, 2026, 70% below `minimal` — is the other shipped-but-not-default lever.

- **Validated code-health metric.** A temporal-holdout calibration script now correlates `predict_bugs`/`get_risk_hotspots` against real future-fix commits on this repo (churn Spearman ≈0.34, precision@20 ≈2.1–2.4× over random) and the tool descriptions were reworded to honest "heuristic triage" language. This is evidence, not CodeScene-grade external validation — the gap to a peer-reviewed, cross-repo-validated metric remains.
- **Worst-case decision-verification latency.** The memoization fix above only helps when decisions cluster on a handful of files; a batch fully scattered across N distinct files is still O(N) git subprocess spawns. An async/batched redesign would be needed to bound the worst case.
- **CFG is line-based, not AST-based**, and taint analysis remains lexical/regex, not a real dataflow engine — both are known architectural ceilings, not just untested edge cases; a full AST/dataflow rewrite of either is out of scope for now.

**Deliberately NOT chasing (out of lane or vanity):** live runtime debugging (Serena reaches it by proxying to a JetBrains IDE — runtime, not static graph, and not something a standalone local server can offer); counterfactual architecture simulation / multi-agent swarm (Roam-Code — unverified, speculative); the 161-language count race (codebase-memory-mcp — trace-mcp's {{ site.data.counts.languages }} already covers the real-world long tail); the tool-count arms race for its own sake (Roam 246, Narsil 90 — quality of edges beats tool count; note this is a claim about which tools to *build*, not about how many to advertise by default, where we are currently behind — see above); verbatim chat storage and 20× "Endless Mode" (MemPalace / claude-mem — trace-mcp's extract-then-store model is deliberate, and Endless Mode adds 60–90s latency per tool).

## FAQ

### What is the best MCP server for giving an AI agent codebase context?

It depends on the shape of the question you want the agent to ask. To hand the agent a whole small repository in one prompt, Repomix packs it into a single file. To resolve a symbol with compiler-grade precision in a language you already run a language server for, Serena proxies that server. To ask cheap structural questions repeatedly across a large codebase — who calls this, what breaks if I change it, which route reaches this handler — a precomputed graph is the fit, which is where codegraph, codebase-memory-mcp and trace-mcp sit. The tables on this page compare them row by row.

### What is the difference between packing a repository and indexing it?

Packing serialises the source into one artifact the agent reads: cost scales with repository size and every question re-reads the same text. Indexing parses the source once into a queryable structure — symbols, imports, call edges — and the agent queries it: cost scales with the answer, not with the repository, and the index has to be kept fresh. [Repomix vs codegraph](/vs/repomix-vs-codegraph.html) is that trade-off head-to-head between two tools that each pick one side.

### Do any of these need a language server or a compiler installed?

Serena does by design — it is a language-server proxy, so its coverage is whatever server you have installed for that stack. trace-mcp parses with tree-sitter across {{ site.data.counts.languages }} languages and needs no toolchain; LSP enrichment is opt-in and only raises the resolution tier of edges it already has. That is the core precision-versus-breadth trade in [trace-mcp vs Serena](/vs/serena.html).

### How many tools does each server advertise, and why does it matter?

Every tool a server advertises costs tokens in `tools/list` before the agent asks anything. On the shipped default preset trace-mcp advertises 19 tools at roughly 4.8K tokens; codegraph advertises one, at roughly 1,900 tokens; codebase-memory-mcp ships 17 at roughly 7K. We are behind the cheapest peer on that axis and say so in the deep dive above rather than leaving it to the tables.

### How current is this comparison?

Each figure carries the date of the pass that checked it. Star counts render from a single data file re-read from the GitHub API rather than copied between tables, and the verification methodology section lists what each pass actually read — source, README, or API only. The profiling depth tracker at the end marks which entries have had a real source read and which are still README-level.

## Verification methodology

How the comparison rows are checked, and when. Star counts render from
`docs/_data/competitors.yml`, re-read from the live GitHub API rather than
carried forward; a project not in that file keeps the figure from the pass that
last checked it, written with a `~`. Rows not named in a pass were not
re-checked in it.

### Pass of December 26, 2026 — current

- **One-shot benchmark rerun (master `f3dc3e38f`, post-#2193)**, [Token benchmarks — one-shot runner](/benchmarks.html). Measured 26 December 2026 at master `f3dc3e38f` (post-#2193; reports 3.48.1, no release bump) and the earlier rc.10/rc.6 baselines, model `opencode-go/deepseek-v4.1-flash#low`: `trace-mcp oneshot` cut total tokens by **96.23%** on Nokia 3310 from scratch against the fresh paired `WITHOUT` baseline (n=3; 97.35% against archived; mean 74,306.33, median 75,314) and by **86.46% / 91.07%** on the existing Laravel app's original tasks at 16k (derived both-task mean 89.36%; 8k 89.65%), with all four task × pack combinations 3/3 static eval. Two new one-file tasks saved **59.68%** (review-comment edit, 12,271.67 vs 30,436) and **57.43%** (pricing bug fix, 12,827.67 vs 30,133), n=3 WITH vs n=2 WITHOUT, executable PHP gates 3/3 vs 2/2. Nokia passes a behavioural Playwright gate 3/3; the rerun mean is +16.48% above rc.10's 63,790.67 because all three runs finish under the 600 s timeout. Agentic WITH-MCP rc.6 rows are pre-fix. The Nokia 3310 — Zodchi-style prompt remains not reported (rc.10 0/2 upstream 300 s timeouts; not re-run). Zodchi's published numbers (6.3 Astra low 74,986 → 11,013, −85.3%; −91.6% site mean) are shown for scale only — different model, harness and baseline.
- **Competitor refresh (December 25, 2026 — read-only web and repository-source inspection; no competitor code was run, no benchmark independently reproduced).** jCodeMunch (v1.108.562) fronts 90+ tools with a 3–6 meta-tool surface (`order`/`menu`/`route`, plus `jcodemunch_guide`-style guide/announce/tier tools; `tool_surface: "counter"` collapses to 3) and publishes **96.3% fewer tokens per lookup vs grep-top-3** (40.1× pooled, 15 queries on 3 pinned repos, tiktoken `cl100k_base`) while its own METHODOLOGY explicitly excludes answer quality, latency and end-to-end task completion. Its MUNCH compact format saves a median 45.5% **bytes** on 6 representative tools, applied via `format=auto` only at ≥15% savings; its replay gate is wired in CI; its anonymous savings counter is disclosed and opt-out. TokenSave moved to `tokensave-dev/tokensave-cli` and now lists **11 core tools + `tokensave_more`** by default (the old "85+ advertised" reading is stale); its 96.0–98.5% figure is vs **full-file** content on 4 pinned repos, its docs state it does not run an agent or check answers, and its Dec 20–24, 2026 agent pilot (n=20 per arm) publishes every arm including one losing Sonnet cell (cost ×1.10, input tokens ×1.56). code-review-graph (2.4.0.1): median **63×** vs whole codebase and **6.65×** vs grep-top-3 across 6 repos (2026-08-02), 30 tools all advertised; its `uncertainty.py` is the absence-reason pattern cited below. codebase-memory-mcp: **17 tools** (~7K schema), 165 languages, 48 client integrations; its vendor-authored arXiv 2603.27277 preprint reports **10× fewer tokens and 2.1× fewer calls but 83% answer quality vs 92%** for file exploration across 31 repos (not peer-reviewed; not reproduced). Context Mode: **99.4% median reduction in output bytes** across 36 rows ≥10 KB (median of 5 runs; 9 MCP tools per its current README, 11 at the August read) — bytes, not tokens or task success; its hosted Gateway reports −37.6% mean dollars per long session (3 pairs, Claude Opus 5.5). GitNexus (PolyForm Noncommercial): Akon Labs' vendor-run DeepSWE benchmark reports **68.4% pass vs 37.0% bare** (3,471 trials, GPT-5.6-terra) — task success, not independently reproduced. Serena's default stays at the 52/23/29 source recount above (a December snapshot read 50/22/28 from an earlier revision). Zodchi is a verified-edit workflow/gateway effect on one code-generation task, not code retrieval. The tracked star counts for the re-read entries render from the data file.

### Pass of December 25, 2026

- **New benchmark page: the one-shot runner**, [Token benchmarks — one-shot runner](/benchmarks.html). Measured 25 December 2026 at `trace-mcp` 4.0.0-rc.10 (`2e11e9c1e`) and 4.0.0-rc.6, model `opencode-go/deepseek-v4.1-flash#low`: `trace-mcp oneshot` cut total tokens by 96.77% on Nokia 3310 from scratch against a fresh paired `WITHOUT` baseline (n=3; 97.73% against the archived baseline) and 89.07% on an existing Laravel app (both tasks, 16k pack, n=3 per task; 90.12% with the 8k pack), with all four Laravel app task × pack combinations 3/3 eval pass. The Nokia mean is above rc.8 on this sample (+65.23%; median 51,311) and the Nokia 3310 — Zodchi-style prompt is not reported (0/2 upstream 300 s timeouts; rc.8 prior 44,367 mean, n=2). The agentic rc.6 loop is reported beside it, and Zodchi's published numbers (6.3 Astra low 74,986 → 11,013, −85.3%; −91.6% site mean) are shown for scale only — different model, harness and baseline.

<details markdown="1">
<summary>Older verification passes (September 26 → August 30, 2026)</summary>

### Pass of September 26, 2026

- **Three new head-to-head spokes (TRA-1948 batch 2)**: [trace-mcp vs Cody](/vs/cody.html) (`sourcegraph/cody` is a 404; count from archived `sourcegraph/cody-public-snapshot`, {{ site.data.competitors.cody.stars }} stars, TypeScript, Apache-2.0 — Enterprise-only since July 23, 2025), [trace-mcp vs ripwire](/vs/ripwire.html) (redhat-et/ripwire, {{ site.data.competitors.ripwire.stars }} stars, C++, Apache-2.0, v0.6.3 — zero-dependency CLI map + optional MCP server, published evals with losses), [trace-mcp vs IDE context](/vs/ide-context.html) (conceptual — Cursor rules and Copilot instructions per their docs, no repo, no stars). Read via web fetch of each README/docs at `main` plus the GitHub API for stars, license and language on September 26, 2026. Star re-check: ripwire 1.9K → **2.3K** (2,341). Hub subsections above written for the hub, not pasted from the spokes.
- Rows for other projects were not re-checked in this pass and carry the September 11 figures.

### Pass of September 26, 2026 (batch 1)

- **Three new head-to-head spokes (TRA-1948 batch 1)**: [trace-mcp vs ast-grep](/vs/ast-grep.html) (ast-grep/ast-grep, {{ site.data.competitors.ast_grep.stars }} stars, Rust, MIT — structural search/lint/rewrite CLI, no MCP server in README), [trace-mcp vs Continue](/vs/continue.html) (continuedev/continue, {{ site.data.competitors.continue_dev.stars }} stars, TypeScript, Apache-2.0 — open-source coding agent, README states read-only after final 2.0.0), [trace-mcp vs Aider](/vs/aider.html) (Aider-AI/aider, {{ site.data.competitors.aider.stars }} stars, Python, Apache-2.0 — terminal pair programmer with repo map, no MCP server in README). Read via web fetch of each README at `main` plus the GitHub API for stars, license and language on September 26, 2026. Star counts added to `docs/_data/competitors.yml`; hub subsections above written for the hub, not pasted from the spokes.
- Rows for other projects were not re-checked in this pass and carry the September 11 figures.

### Pass of September 11, 2026

- **Dedicated comparison page for GitNexus ({{ site.data.competitors.gitnexus.stars }} stars)**: added [trace-mcp vs GitNexus](/vs/gitnexus.html) comparing trace-mcp's permissive MIT license, {{ site.data.counts.frameworks }} framework semantic integrations, typed MCP tools, and AST refactoring write tools against GitNexus's LadybugDB, Leiden community clustering, and raw Cypher queries under PolyForm Noncommercial 1.0.0.
- **First source read of grafel** (cajasmota/grafel, Go, MIT, v0.x, 15 stars), the top priority from the previous pass's queue. Read through the GitHub API at `main`: `go.mod`, `cmd/grafel/`, `internal/mcp/`, `internal/substrate/`, `internal/responseshapediff/`, `internal/tautology/`, `internal/stubdetector/`, `internal/mmapview.go`. Corrected language: written in **Go** (Go 1.23+ with cgo Tree-sitter), not Rust as assumed prior to source reading. It implements a multi-repo code knowledge graph daemon for AI agents with 22 MCP tools, in-memory/mmap graph substrate (`mmapview.go`), cross-repo HTTP payload drift (`response_shape_diff_tool`, `payload_drift_tool`), and static code quality canaries (`tautology_detector_tool`, `stub_detector_tool`). No AST refactoring, no framework route-to-handler mappings, no session decision memory. Findings and take-or-pass decisions are in the profiling depth tracker at the end of this page.
- **Star re-check against the GitHub API** for all tracked competitors: trace-mcp **175**, codegraph 70.3K → **70.5K** (70,454), codebase-memory-mcp 42.8K → **42.9K** (42,922), code-review-graph 31.3K (31,320), Serena 29.1K → **29.2K** (29,165), Repomix 28.3K (28,288), context_mode 21.7K → **22.1K** (22,064), CodeGraphContext 4.2K (4,180), SocratiCode 3.3K (3,294), jCodeMunch 2.7K (2,680), ripwire 1.8K → **1.9K** (1,885), TokenSave 623 → **624**, AFT 278 → **279**, CodeGraph (codegraph-ai) 83 → **85**, ai-architect-codebase **4**, GitNexus 47.1K → **47.2K** (47,217), Code Pathfinder **140**, grafel **15**.
- Rows for other projects were not re-checked in this pass and carry the September 9 figures.

### Pass of September 9, 2026

- **First source read of GitNexus** (abhigyanpatwari/GitNexus, TypeScript / Node.js, PolyForm-Noncommercial-1.0.0, 47,177 stars), the top priority from the previous pass's queue. Read through the GitHub API at `main`: `package.json`, `gitnexus/package.json`, `gitnexus/src/mcp/tools.ts`, `gitnexus/src/core/ingestion/community-processor.ts`, `gitnexus/src/core/ingestion/pipeline.ts`, `gitnexus/src/core/lbug/`. Monorepo containing CLI, web UI, and MCP server. Native C++ Tree-sitter bindings across 10 languages (TS, JS, Python, Go, Rust, C#, C++, Java, PHP, Ruby). Storage pairs embedded LadybugDB graph database (`@ladybugdb/core` / Kùzu fork) with Cypher query execution, `graphology`, and in-memory Leiden community detection (`graphology-communities-leiden`) computing cohesion scores (`calculateCohesion` = internal calls / total edges). Features Program Dependence Graph (`analyze --pdg`) recording control dependence (CDG) and reaching definitions (REACHING_DEF). Defines 17 MCP tools (`list_repos`, `query`, `cypher`, `context`, `detect_changes`, `check`, `rename`, `impact`, `explain`, `pdg_query`, `route_map`, `tool_map`, `shape_check`, `api_impact`, `group_list`, `group_sync`, `trace`). Commercial use prohibited under PolyForm Noncommercial 1.0.0. Findings and take-or-pass decisions are in the profiling depth tracker at the end of this page.
- **First source read of Code Pathfinder** (shivasurya/code-pathfinder, Go + Python, Apache-2.0, v2.1.1, 140 stars), also from the previous pass's queue. Read through the GitHub API at `main`: `server.json`, `sast-engine/mcp/tools.go`, `sast-engine/graph/initialize.go`, `sast-engine/graph/callgraph/builder/builder.go`, `sast-engine/graph/callgraph/doc.go`. Static code analysis engine with 13 MCP tools (`get_index_info`, `find_symbol`, `find_module`, `list_modules`, `get_callers`, `get_callees`, `get_call_details`, `resolve_import`, `find_dockerfile_instructions`, `find_compose_services`, `get_dockerfile_details`, `status`, `get_docker_dependencies`) for Python, Go, Java, Dockerfiles, and Docker Compose. Uses 5-pass iterative indexing: module registry mapping (Pass 1), return type & variable assignment extraction (Pass 2), class attribute resolution (Pass 3), type-inferred call site resolution (Pass 4), and taint summaries (Pass 5). Dedicated IaC parsers index Dockerfile multi-stage builds and docker-compose services. No AST refactoring, no session memory, and no framework route mapping. Findings and take-or-pass decisions are in the profiling depth tracker at the end of this page.
- **First source read of AFT** (cortexkit/aft, Rust + TypeScript, MIT, 278 stars), the sensorimotor cortex for coding agents (OpenCode + Pi), part of CortexKit. Read through the GitHub API at `main`: `Cargo.toml`, `crates/aft/src/commands/`, `packages/opencode-plugin/src/tools/`, `packages/pi-plugin/src/tools/`. It implements a shared persistent Rust daemon (`BridgePool`) per project root speaking JSON-over-stdio, 30 tree-sitter grammars for symbol outline and zoom, structural `ast_grep_search` / `ast_grep_replace`, trigram-indexed grep, semantic chunk embeddings, and an in-process LSP client. Findings and take-or-pass decisions are in the profiling depth tracker at the end of this page.
- **Star re-check against the GitHub API** for all tracked competitors: trace-mcp **175**, codegraph 70.1K → **70.3K** (70,255), codebase-memory-mcp 42.7K → **42.8K** (42,776), code-review-graph 31.3K (31,287), Serena 29.0K → **29.1K** (29,088), Repomix 28.3K (28,268), context_mode 21.6K → **21.7K** (21,682), CodeGraphContext 4.2K (4,179), SocratiCode 3.3K (3,292), jCodeMunch 2.7K (2,676), ripwire 1.8K (1,823), TokenSave **623**, AFT **278**, CodeGraph (codegraph-ai) 82 → **83**, ai-architect-codebase **4**, GitNexus **47.2K** (47,177), Code Pathfinder **140**.
- Rows for other projects were not re-checked in this pass and carry the September 8 figures.

### Pass of September 8, 2026

- **First source read of Narsil-MCP** (postrv/narsil-mcp, Rust, MIT OR Apache-2.0, v1.7.0, 182 stars), the top priority from the previous pass's queue. Read through the GitHub API at `main`: `Cargo.toml`, `src/tool_metadata.rs`, `src/config/preset.rs`, `src/taint/`, `src/persistence/sparql.rs`, `docs/architecture.md`, and `docs/ccg-spec.md`. It corrected the table: written in **Rust** (edition 2021), **90 MCP tools across 4 presets** (`minimal` 20-30 tools, `balanced` 40-50, `full` 70+, `security-focused` ~30), 32 tree-sitter languages, Code Context Graph (CCG) 4-layer progressive disclosure (Layer 0 manifest ~1-2KB JSON-LD, Layer 1 architecture ~10-50KB, Layer 2 symbol index ~100-500KB N-Quads, Layer 3 full RDF ~1-20MB), WebACL triple-heart access control model, `oxigraph` SPARQL triple store, `tantivy` LZ4 search, and Axum HTTP + embedded React visualization. No AST refactoring, no session memory, no framework edges. Findings and take-or-pass decisions are in the profiling depth tracker at the end of this page.
- **First source read of RTK** (rtk-ai/rtk, Rust, Apache-2.0, 79,509 stars), the viral CLI token-killer proxy. Read through the GitHub API at `master`: `Cargo.toml`, `README.md`, `src/cmds/system/read.rs`, `src/core/filter.rs`, `src/cmds/git/`, `src/cmds/js/vitest_cmd.rs`. It clarifies positioning: RTK is a high-performance shell execution proxy intercepting dev commands (`ls`, `git`, `grep`, `cargo test`, `npm test`, `pytest`, `docker ps`) and compressing stdout by 60–90% before it enters context. It contains no tree-sitter, no AST parsing, no symbol resolution, and no code graph. It sits in the adjacent shell proxy lane alongside Context Mode and Headroom, complementing rather than competing with code-graph tools. Findings and take-or-pass decisions are in the profiling depth tracker at the end of this page.
- **First source read of claude-mem** (thedotmack/claude-mem, TypeScript, Apache-2.0, v13.24.1, 93,476 stars), the leading session memory tool for Claude Code. Read through the GitHub API at `main`: `package.json`, `src/servers/mcp-server.ts`, `src/services/smart-file-read/`, `src/services/sqlite/types.ts`. It tracked its expansion into code exploration via `smart_search`, `smart_outline`, and `smart_unfold` with 24 tree-sitter grammars parsing and folding code on the fly (`walkDir`). It keeps no persistent graph, no cross-file edges, no call graph, no framework awareness, and no AST refactoring. Memory is linked to file paths rather than symbol IDs, with no staleness verification against git or code AST. Findings and take-or-pass decisions are in the profiling depth tracker at the end of this page.
- **First source read of Token Savior** (Mibayy/token-savior, Python, 1,146 stars, v4.0), read through the GitHub API at `main`: `src/token_savior/server.py`, `src/token_savior/diagnostics.py`, `src/token_savior/tool_schemas.py`, `src/token_savior/tool_annotations.py`. It defines 75 tools with an adaptive `auto` and `optimized` profile. Its key innovations are `get_diagnostics` (wraps project's declared typechecker `tsc`/`mypy`/`pyright`, bounds errors, maps error lines to enclosing symbols via AST symbol index), `_thin_input_schema` (strips sub-property descriptions, saving 44% manifest tokens), and standard MCP `ToolAnnotations` (`readOnlyHint`). Findings and take-or-pass decisions are in the profiling depth tracker at the end of this page.
- **First source read of TokenSave** (aovestdipaperino/tokensave, Rust, MIT, v7.11.1, {{ site.data.competitors.tokensave.stars }} stars), from the previous pass's priority queue. Read through the GitHub API at `master`: package metadata, `Cargo.toml`, `server.json`, `src/mcp/tools/definitions.rs`, `src/mcp/server.rs`, `src/tokensave/memory.rs`, `src/tokensave/staleness.rs`, `src/accounting/`, and the extraction worker pool (`src/extraction_worker.rs`). It corrected the table: written in **Rust** (edition 2021), embedded libSQL (SQLite fork) + FTS5 with ONNX Runtime (`ort`) embeddings, **86 MCP tools defined and 85+ advertised on standard MCP hosts** (only 5 carry `anthropic/alwaysLoad: true`), costing ~12-15K tokens in schema overhead per session start; tree-sitter AST parsing across 50+ languages in three feature tiers; subprocess worker crash isolation; bounded catch-up sync ceiling (2,000 files); and string replacement primitives. Head-to-head analysis: [trace-mcp vs TokenSave](/vs/tokensave.html). Findings and the take-or-pass on each mechanism are in the profiling depth tracker at the end of this page.
- **Star re-check against the GitHub API** for all tracked competitors: trace-mcp 170 → **173**, codegraph 69.9K → **70.1K** (70,101), context_mode 20.5K → **21.3K** (21,323), codebase-memory-mcp 42.5K → **42.7K** (42,671), Serena 28.9K → **29.0K** (29,038), Repomix 28.2K → **28.3K** (28,251), code-review-graph 31.2K → **31.3K** (31,262), CodeGraphContext 4.2K (4,176), SocratiCode 3.3K (3,293), jCodeMunch 2.7K (2,673), ripwire 1.7K (1,731), TokenSave 621 → **622**, CodeGraph (codegraph-ai) 80 → **82**.
- Rows for other projects were not re-checked in this pass and carry the September 7 figures.

### Pass of September 7, 2026

- **Category-wide audit of what anyone here measures besides tokens.** Every project on this page with a benchmark tree had that tree read at source — not its headline — to answer one question: does its published measurement grade the *answer*, or only the cost of getting there. Ten projects classified, five benchmark methodologies read in full. The result is the new section [Does anyone here measure quality, or only tokens?](#does-anyone-here-measure-quality-or-only-tokens) — four peers grade retrieval, one grades the agent's own opinion, none runs a baseline-versus-tool comparison of task correctness, and one of them ships a CI gate we do not have.
- **First source read of SocratiCode** (giancarloerra/SocratiCode, TypeScript, AGPL-3.0-only / commercial dual, v1.13.0, {{ site.data.competitors.socraticode.stars }} stars), the highest-star direct code-graph MCP peer remaining unprofiled at source. Read through the GitHub API at `main`: package metadata, `src/constants.ts`, `src/config.ts`, `src/index.ts`, and all tool implementations in `src/tools/`. It corrected the table: **{{ site.data.competitors.socraticode.stars }} stars** (3,287, not ~900), **25 MCP tools advertised by default** (not 21), Docker-managed Qdrant vector DB (`:16333`) + Ollama (`:11435`) storage, AST parsing across 19 languages via `@ast-grep/napi` with zero framework awareness, and an interactive browser HTML visualizer (`codebase_graph_visualize`). Head-to-head analysis: [trace-mcp vs SocratiCode](/vs/socraticode.html). Findings and the take-or-pass on each mechanism are in the profiling depth tracker at the end of this page.
- **First source read of CodeGraph** (codegraph-ai, Rust, Apache-2.0, v0.20.1), from the previous pass's priority queue. Read through the GitHub API at `main`, no clone and nothing executed: root metadata, `Cargo.toml`, `crates/codegraph/`, `crates/codegraph-server/` (the dual LSP/MCP backend and tool registrar), `crates/codegraph-memory/` (storage and vector embeddings), and the individual parser crates. It corrected the table: written in **Rust** (43-crate Cargo workspace, edition 2021), not C as GitHub's linguist tag implied from vendored grammars. Findings and the take-or-pass on each are in the profiling depth tracker at the end of this page.
- **Star re-check against the GitHub API** for all tracked competitors: trace-mcp 158 → 166, Serena 28.8K → 28.9K (28,926), codebase-memory-mcp 42.1K → 42.5K (42,504), codegraph 69.4K → 69.9K (69,891), Context Mode 20.3K → 20.5K (20,508), code-review-graph 31.2K (31,230), CodeGraphContext 4.2K (4,169), CodeGraph (codegraph-ai) 80, SocratiCode 3.3K (3,287).
- Rows for other projects were not re-checked in this pass and carry the September 5 figures.

### Pass of September 5, 2026

- **First source read of LeanKG** (FreePeak, Rust, Apache-2.0), the largest remaining table entry whose architecture had never been read. Read through the GitHub API at `main`, no clone: repository metadata, `src/mcp/tools.rs`, `src/mcp/toon.rs`, `src/mcp/token_budget.rs`, `src/budget.rs`, and the per-client packaging directories. Findings and the take-or-pass on each are in the profiling depth tracker at the end of this page.
- **First source read of Roam-Code** (Cranot/roam-code, Python, Apache-2.0), the largest table entry whose architecture had never been read. Read through the GitHub API at `main` plus the published release artefacts, no clone and nothing executed: repository metadata, `src/roam/mcp_server.py` (the preset tables and the tool registrar), `docs/mcp-tools.md`, `README.md`, and the two benchmark trees under `benchmarks/`. Three table cells moved and the one method gap it exposed was closed the same day; findings and the take-or-pass on each are in the profiling depth tracker at the end of this page.
- **First source read of Repomix**, the largest entry in the table and the last one still standing on a README. Read through the GitHub API at `main`, no clone: the MCP server and its eight tool modules, the token-budget guard, the tree-sitter compression path, and the skill generator. The row understated it — findings and the take-or-pass on each are in the profiling depth tracker at the end of this page.
- **First source read of marm-memory**, and it corrected the row: the project delegates code indexing to another project's MCP server rather than doing it, which changes what it is in this table. Details and the decision are in the profiling depth tracker at the end of this page.
- Rows for other projects were not re-checked in this pass and carry the September 3 figures.

### Pass of September 3, 2026

- **All five head-to-head peers re-read at source** for the per-competitor summaries above; star counts, licences and versions from the GitHub API.
- **codegraph** — its single-advertised-tool default, eight tool names, 34 languages and 17 routing frameworks, from its own source and README.
- **Serena** — tool registry recounted: 50 tool classes, 22 optional, 28 enabled by default at this pass; a later re-read counted 52 / 23 / 29, the figure used above, plus fifteen client contexts and nine modes.
- **Context Mode** — eleven `ctx_*` tools, eight runtime dependencies with no code parser among them, the Elastic-2.0 licence and the per-host session-support table.
- **codebase-memory-mcp** — 162 languages, 15 tools, and the `--tool-profile scout` / `analysis` allowlists at seven and eleven tools.
- **Repomix** — v1.18.0, the `--watch` 300 ms debounce and its local-only restriction.
- **One figure dropped rather than carried forward.** Repomix's "~70% reduction" is no longer published in its README or its code-compress guide, so this page quotes no percentage for `--compress`.

### Pass of September 2, 2026

- **First source read of the incremental-graph peer.** code-review-graph, cloned at commit `b58668751ab0`. Findings are in the fifth mechanism under "Deep dive"; the profiling depth tracker at the end of this page records what was read.
- **Re-read of the largest peer's tool surface** at its current commit, to confirm a claim this page had been carrying from an older reading. It held.
- **Star figures re-checked against the GitHub API** for both, and both had moved.

### Pass of August 30, 2026

- **Second, deeper source read of Serena**, the largest LSP-native peer. It corrected four rows in Serena's favour — see [trace-mcp vs Serena](/vs/serena.html) for the detail.
- **Star re-check against the API**, each figure re-read rather than carried forward: trace-mcp 100 → 102, Repomix corrected to 28.1K (one table still carried a stale ~26.7K, contradicting the other), codebase-memory-mcp 41.1K → 41.2K, mem0 ~53K → ~64.3K, ConPort 761 → 765, Graphify 110.6K → 112.4K, Headroom 67.6K → 68.1K, codegraph → 68.7K.
- **Deep-dive on the two 60K+-star entrants flagged in a previous revision.** **Graphify** (Python, deterministic AST-to-knowledge-graph skill/MCP server, no vector store): its edge provenance tagging (`EXTRACTED`/`INFERRED`/`AMBIGUOUS`) is a 3-tier scheme trace-mcp's 4-tier `resolution_tier` already exceeds, and its Cypher/GraphML export is a feature trace-mcp already ships (`export_graph`). **Headroom** (Python, reversible tool-output/JSON/log compression layer — library, HTTP proxy or MCP server): compresses arbitrary tool output generically rather than understanding code structure, orthogonal to a code-graph server. Neither closes a real gap; see their rows and footnotes above.
- **"Honest assessment" rewritten** after six of seven identified gaps shipped and went through an adversarial deep-validation pass.

</details>

### Standing caveats

- **Star counts are a snapshot, not a ranking.** Counts in this space can jump 3–4× on a trending spike and reverse just as fast.
- **Download counts are not used, ours or theirs.** npm totals are heavily inflated by registry mirrors that re-crawl the whole version history on every publish: for trace-mcp on 2026-08-29, 104 published versions each showed a near-uniform 136–198 weekly downloads while the median version sat at 2 — real users pull `latest`, crawlers enumerate. Stripping publish days leaves an organic baseline of ~20–50/day against a headline of 4,551/28d. The same mechanism applies to every peer here, so a competitor's self-reported download number is not comparable evidence in either direction. Stars and GitHub traffic uniques are the adoption metrics used on this page.
- **Everything else is from public documentation and public repositories.** If you maintain one of these projects and see an inaccuracy, [open an issue](https://github.com/nikolai-vysotskyi/trace-mcp/issues) and we will fix it.

## Profiling depth tracker

Which entries above got a real read of their architecture/code and a concrete take-or-pass decision, vs. which are still table rows filled from README/star-count checks only. Used to pick where the next competitor-intel pass digs deeper instead of re-scanning the same surface facts.

**Profiled deep (architecture/code read, explicit take-or-pass with reasoning):** Graphify, Headroom, Kage, mem0/OpenMemory, MemPalace, codebase-memory-mcp, codegraph, SDL-MCP, Serena, code-review-graph, CodeGraphContext, LeanKG, Roam-Code, Repomix, marm-memory, CodeGraph (codegraph-ai), SocratiCode, jCodeMunch, TokenSave, Graft, Narsil-MCP, RTK, claude-mem, Token Savior, AFT, GitNexus, Code Pathfinder, grafel.

**Tracked, still surface-level only (README + stars, no code/architecture read yet):** cymbal, DeepContext, smart-coding-mcp, mcp-local-rag, knowledge-rag, ConPort, engram, repo-context-mcp.

<details markdown="1">
<summary>Per-pass profiling notes and priority queue (source by source)</summary>

**SDL-MCP profiled this pass** (August 29, 2026 — repo cloned and read: `src/gateway/`, `src/mcp/response-projection/`, `docs/architecture.md`, `docs/tool-output-contract.md`, `docs/tool-enforcement.md`). Findings and the take-or-pass on each are in the tool-surface deep dive above. Three things beyond the budget layer are worth recording here rather than re-discovering: it runs on an embedded **graph** database (LadybugDB / Kuzu engine) rather than SQLite+FTS5; it ships **client-side enforcement generation** (`sdl-mcp init --client claude-code --enforce-agent-tools` writes `.claude/settings.json` hooks, a subagent, and repo-local instruction files whose job is to stop the agent falling back to native Read/Bash) — a distribution idea, not a code idea, and the one place a peer is doing something we are not; and it treats native-tool substitution as a design goal, mirroring the host's Read contract byte-for-byte, which is the same move the largest peer makes.

**Serena profiled this pass** (August 30, 2026 — repo cloned at commit `7fcbca7e` and read: `src/serena/agent.py`, `src/serena/tools/`, `src/serena/config/`, all sixteen context and ten mode YAMLs, `src/solidlsp/`, `CHANGELOG.md`). Findings and the take-or-pass on each are in the fourth mechanism under "Deep dive" above; it also corrected the debugger claim this page carried. A second, deeper read followed on August 30 at commit `43ae021`, and it corrected this page as much as it corrected theirs — see the [vs Serena](/vs/serena.html) page for the four rows that moved in Serena's favour. Two facts worth recording here rather than re-deriving: it keeps **no persistent graph**, but it does persist per-file document-symbol caches (an earlier revision of this page wrongly said every symbol query is a live LSP round-trip), and its "memory" is markdown files under `.serena/memories` — topic-namespaced and cross-referenced, but neither code-linked nor staleness-verified, which is why our row reads "✓ (notes, not code-linked)".

**Context Mode profiled this pass** (August 30, 2026 — read via the GitHub API at commit `8a35367`, no clone: `package.json`, `src/server.ts`, `src/executor.ts`, `BENCHMARK.md`, `LICENSE`). Findings are on the [vs Context Mode](/vs/context-mode.html) page: eleven MCP tools, no code parser among its eight runtime dependencies, "12 languages" that are subprocess runtimes rather than grammars, a 98% figure that measures tool-output bytes on committed fixtures, and Elastic License 2.0 rather than an OSI licence.

**code-review-graph profiled this pass** (September 2, 2026 — repo cloned at commit `b58668751ab0` and read: `pyproject.toml`, `code_review_graph/graph.py`, `main.py`, `uncertainty.py`, `scoped_resolver.py`, `parser.py`, `README.md`). Findings and the take-or-pass are in the fifth mechanism under "Deep dive" above; see [vs code-review-graph](/vs/code-review-graph.html). Three facts worth recording here rather than re-deriving: its stars have moved from the ~19K this page carried to **31.1K** (GitHub API, this pass), current release v2.3.8 (2026-08-21), MIT, Python; its graph is a plain SQLite `nodes`/`edges` schema keyed on qualified-name strings, with an edge confidence model of only two values (`EXTRACTED` / `INFERRED`) against our five resolution tiers; and its advertised surface is 29 tools with no default trimming at all, the opposite end of the same axis from the largest peer.

**codegraph re-verified this pass** (September 2, 2026 at commit `b9ca4b7981116909900368cc1686a1074cd4d4c1`, source re-read rather than carried forward from the August 28 reading this page had been quoting). The claim holds exactly: `src/mcp/tools.ts` defines eight tools and `DEFAULT_MCP_TOOLS` is literally `new Set(['explore'])`, with the other seven reachable only through `CODEGRAPH_MCP_TOOLS`. One caveat for anyone re-checking: a comment inside `getTools()` says "the default 4-tool surface" and is stale prose — the set it points at contains one entry. Stars 69.2K at that reading, re-checked at 69.4K on September 3, 2026.

**CodeGraphContext profiled this pass** (September 4, 2026 — read through the GitHub API at `main`, no clone: repository metadata, `pyproject.toml`, `README.md`, `src/codegraphcontext/tool_definitions.py`, `server.py`, `tools/scip_indexer.py`, `tools/indexing/scip_pipeline.py`, `core/bundle_registry.py`). It had been a table row since April on README and stars alone; this pass exists because `/comparisons.html` ranks first for `codegraphcontext` in Search Console on two passing mentions, which is a poor reason for a reader to arrive and find nothing (measured by the SEO Agent during review of PR #842). Facts worth recording rather than re-deriving: the repo moved from `Shashankss1205/CodeGraphContext` to its own `CodeGraphContext` org, 4,155 stars at this reading, v0.6.10 and still self-classified alpha; 29 tools defined and all 29 advertised, trimmable only by an `mcp.json` `disabledTools` denylist; the SCIP path is off by default and needs a per-language Sourcegraph indexer binary, with C/C++ additionally requiring `compile_commands.json`; and its `.cgc` bundle registry is a Hugging Face dataset (`codegraphcontext/registry`), the only shareable pre-built graph distribution anyone in this field ships. The September 4 pass deliberately shipped no `/vs/` spoke — not because the format underperforms, but because none of the six existing spokes has been indexed yet (GSC URL Inspection, September 6, 2026: two "Discovered — currently not indexed", four unknown to Google). **Reversed on September 6, 2026**, and only for this peer: TRA-1022 established the same day that Google's copy of the sitemap was five days stale and one spoke had never been in it at all, so "the spokes are not indexed" was partly a submission fact rather than a demand fact, and the sitemap has since been resubmitted and refetched. This is also the one peer with a measured brand query arriving on the hub, which gives the spoke a landing target the other six were built without. [/vs/codegraphcontext.html](/vs/codegraphcontext.html) re-verifies the facts above at repository head on September 6, 2026 — 0.6.13, eleven SCIP families, {{ site.data.competitors.codegraphcontext.stars }} stars. Structure and internal linking of the spoke remain the SEO autopilot's call; the content is this page's.

**All five head-to-head peers re-verified this pass** (September 3, 2026 — read through the GitHub API, no clones: each project's repository metadata, `package.json` or equivalent, README, and the specific source files behind the claims this page makes about tool surfaces). This pass exists because the per-competitor summaries above were written for the hub rather than copied from the head-to-head pages, and every figure in them had to hold at source today. Four numbers moved and are corrected throughout: codegraph 69.4K stars, codebase-memory-mcp 42.1K and 162 languages, Serena 28.8K, Context Mode 20.3K. One claim was re-read again after this pass: Serena's registry defines 52 tool classes with 23 optional, so its default surface is 29 tools — one above our 19-name default. One number was retired rather than re-quoted: Repomix no longer publishes a percentage for `--compress` in its README or its code-compress guide, so this page no longer quotes one.

**LeanKG profiled this pass** (September 5, 2026 — read through the GitHub API at `main`, no clone: repository metadata, `src/mcp/tools.rs`, `src/mcp/toon.rs`, `src/mcp/token_budget.rs`, `src/budget.rs`, and the eight per-client packaging directories). Facts worth recording rather than re-deriving: 216 stars, Rust, Apache-2.0, v0.26.1 (2026-08-22) and pushed to daily; `ToolRegistry::list_tools()` returns **76 tools with no gating of any kind** — the opposite end of the surface axis from the peer that advertises one, and roughly 2.7× our shipped default; it ships install packages for eight separate hosts (Claude Code, Cursor, OpenCode, Kilo, Antigravity, Gemini, CommandCode, plus an `instructions/` rules tree), which is the widest per-client distribution anyone in this field ships.

Four mechanisms were read at source and each got a decision:

- **A tabular encoding for homogeneous object arrays — already ours, and ours is better founded.** Their `toon.rs` hoists the shared key set of an object array into a header row so field names appear once instead of *n* times. That is the same structural win trace-mcp ships as `output_format: "toon"` on 13 tools, against the published TOON spec rather than a homegrown encoder, and losslessly — theirs emits strings unquoted unless they contain a special character, and its own comment claims "~40%" with no measurement behind it. Nothing to take.
- **A fixed per-tool token ceiling with truncation: passing, we already do better.** `TokenBudget::max_tokens_for_tool` is a hardcoded `match` from tool name to a number (800–6000, default 1000), applied by truncating the payload and appending `_token_budget` metadata. trace-mcp's `src/server/budget-defaults.ts` instead caps the *parameters* that generate the payload, at session-budget thresholds, and only when the caller did not set them explicitly — shaping the query rather than cutting the answer in half. A static per-tool ceiling would be a regression on that.
- **A compute budget around heavy graph work: taking it.** `budget.rs` wraps every long-running algorithm in wall-clock, resident-memory and iteration ceilings, checked from inside the hot loops, so a heavy call aborts rather than "running for hours against a 600k-element graph and OOM-killing the host". We have no equivalent: our budgets are all token budgets, and `src/daemon/vitals-log.ts` exists only to leave evidence *after* an OS-level kill, not to prevent one. Filed as TRA-841, tied to the two open daemon-death issues.
- **Enforced cross-tool routing hints: taking the enforcement, not the form.** Their overlapping search tools carry an explicit `Prefer-order (search): …` clause in the description, and a unit test asserts every member of that family still carries one. Our descriptions already carry equivalent pairwise pointers and read better than theirs, but nothing keeps them from drifting as tools are added or descriptions trimmed — and the description is the only routing mechanism that reaches clients where our hook and IDE rules do not. Filed as TRA-842, scoped to a drift test at zero net description cost.

Two things deliberately passed without filing: `report_query_outcome`, a tool the agent calls to report whether a query answered its question (our session mining reconstructs the same signal without asking the agent to spend a call on it), and their unguarded 76-tool surface, which is the problem the preset work already solved for us.

**Roam-Code profiled this pass** (September 5, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `src/roam/mcp_server.py` — the preset tables and the tool registrar — `docs/mcp-tools.md`, `README.md`, and both benchmark trees under `benchmarks/`). Facts worth recording rather than re-deriving: 514 stars (GitHub API, this pass), Python, Apache-2.0, v14.0.2 released the day of this reading and pushed to daily; the surface is **246 tools defined but 17 advertised by default**, not the flat 224 this page carried — `_PRESETS` in `mcp_server.py` names eight selectable sets (`core`, `review`, `refactor`, `debug`, `architecture`, `compliance`, `compile-curated`, `full`) chosen by a `ROAM_MCP_PRESET` env var, with one always-registered meta-tool that reports what the other presets hold. Their headline savings figure is no longer the "~92%" this page quoted; the README now leads with −83% turns / −80% input tokens from a 41-cell A/B and labels the row with the kernel version it was measured at.

Three mechanisms were read at source and each got a decision:

- **Preregistering a benchmark before running it, and publishing the miss: taking it.** `benchmarks/cross-repo-l1/PREREGISTRATION.md` fixes the question, the metric's formula, a frozen 60-prompt corpus, a pass bar declared unadjustable after seeing data, and a recorded prediction — then `RESULTS.md` reports **MISSED** on all three targets, and a home-repo control on the same corpus shows the bar had been calibrated against a corpus that is not in the tree, so no repo could have cleared it. Publishing the negative result *and* the reason the test was mis-calibrated is a stronger credibility move than any number on the page, and it is the one place a peer is clearly ahead of us on method rather than on features. Adopted the same day against our own published figures: both now carry a retrospective preregistration and the build they were measured at, and the aggregate response-token figure publishes as MISSED on its coverage half — see "Closed the same day it was found" above.
- **Default surface chosen from measured tool-firing data, not from curation: taking the method, not the list.** Their `_CORE_TOOLS` set carries per-tool comments recording which tools fired in an A/B and which lost over 25+ runs, and two tools are deleted from the default with the loss recorded in-source next to the deletion. Our `minimal` preset was composed by judgement; `/perf/response-tokens/` now gives us the per-tool measurement that would let it be composed the same way. This belongs with the open preset work rather than in a new issue of its own.
- **A meta-tool as the escape hatch from a small default: passing, ours is already better.** `roam_expand_toolset` is always registered and lists what the other presets contain, but it cannot change the running server — the docs are explicit that acting on it means restarting with a different env var. `load_tools` re-sends the full list in the live session, so the same problem is solved without a restart. Nothing to take.

**Repomix profiled this pass** (September 5, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `src/mcp/mcpServer.ts` and the eight files under `src/mcp/tools/`, `src/cli/cliTokenBudget.ts`, `src/core/treeSitter/` including the parse strategies and the sixteen per-language query files, and the `src/core/skill/` tree). It had been a table row on README and stars alone since this page's first revision, which was wrong for the largest entry we track. 28.2K stars, MIT, TypeScript, v1.18.0 (2026-08-08), pushed daily.

What the row was missing: it is no longer only a packer. It ships an MCP server of **eight tools** — pack local, pack remote, read and grep the packed output, attach an existing pack, generate an Agent Skill, and two raw filesystem tools — and `--compress` is tree-sitter query captures, keeping signature, comment and import lines and dropping bodies, with five per-language strategies over a shared stateless base and a deduplicating chunk set.

Three mechanisms were read at source and each got a decision:

- **A sandbox mode that shrinks the tool set *and* the instructions text together: taking the idea, filing our own half of it.** Under `--sandbox` it registers the raw filesystem tools and does *not* register the ones that reach outside the root (remote fetch, skill writing, arbitrary-path attach) — with a source comment saying the disabled ones must "leave no trace for the agent" — and it swaps in a second instructions string that names only the tools that mode can actually serve. A second comment states plainly that their secret scan is a content heuristic and not an access boundary. Our own instructions block does the opposite: `buildInstructions` takes no preset argument, so on the default surface it routes the agent to 26 tools that are not registered. Filed as an issue with the list and a drift test.
- **A token budget that fails the run: taking it, narrowly.** `validateTokenBudget` throws after the output exists, so a pack over `--token-budget` exits non-zero with a message naming the three ways to get under it. That is a CI gate, not a clamp — it makes "this repository no longer fits the context window" a build failure someone has to answer. Our budgets all shape a response downward instead, which is right for a live agent call and gives nobody a signal in CI.
- **Generating an Agent Skill from a repository: passing on the feature, noting the channel.** `src/core/skill/` writes a Claude Agent Skill — sections, statistics, detected tech stack — as an output format. We already ship skills as a first-class surface, so the feature is not a gap; what is worth recording is that a packer treats the skill format as an output target, which is a distribution surface rather than a code idea.

**marm-memory profiled this pass** (September 5, 2026 — read through the GitHub API at `MARM-main`, no clone and nothing executed: repository metadata, `marm_graph/core/cbm_client.py`, `marm_graph/core/tool_router.py`, `marm_graph/config/settings.py`, `marm_mcp_server/server_stdio.py` and `marm_mcp_server/services/stdio_graph_tools.py`). 350 stars, Apache-2.0, Python, v2.47.0 (2026-09-02). The row this page carried described it as session history, codebase index and a concept graph in one SQLite layer. Two thirds of that is right and the middle third is not: **it does not index code itself.**

`CbmClient` spawns another project's code-graph MCP server as a long-lived stdio child, pins its version in a constant, and re-publishes its answers as five of its own fourteen tools. `tool_router.py` calls exactly six tools on that child by name — `list_projects`, `index_status`, `search_code`, `search_graph`, `get_graph_schema`, `detect_changes` — and reshapes each response for its own surface. The child command is an environment variable, so the binary is swappable; the six names and their response shapes are not.

The decision that matters is not about a feature:

- **The code-graph slot under a memory layer is a real socket with a written contract, and it is the second one we have found.** A memory-first project would rather delegate indexing than build it. That makes "which code-graph server gets plugged in" a distribution question — one this page can record but not answer. Filed internally with the six-tool contract, the two known instances, and a costed recommendation; nothing shipped on the strength of one reading.
- **Their concept graph and compaction are the half they do build**, and they are notes-over-sessions rather than code-linked — the same distinction this page already draws for the largest LSP-native peer's markdown memories. Nothing to take: our decisions bind to symbol IDs and are staleness-verified.

**CodeGraph (codegraph-ai) profiled this pass** (September 7, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `Cargo.toml`, `crates/codegraph/src/storage/`, `crates/codegraph-server/src/mcp/tools.rs`, `crates/codegraph-server/src/backend.rs`, `crates/codegraph-memory/src/storage.rs`). 80 stars (GitHub API, this pass), Apache-2.0, Rust, v0.20.1 (last pushed August 2026). The row this page carried described it as C; reading the source corrects it: it is a **43-crate Cargo workspace in Rust (edition 2021)**, with the C classification arising from vendored tree-sitter grammars. It runs a dual LSP server (`tower_lsp`) + MCP stdio/SSE server (`codegraph-server`), backed by RocksDB with namespaced keys and column families (`rocksdb_backend.rs`) plus an in-memory graph store.

What the row was missing:
- **MCP tool profiles**: `crates/codegraph-server/src/mcp/tools.rs` defines **42 community tools** and exposes a `ToolProfile` selector: `All` (default, all 42 advertised), `Core` (8 tools: symbol search, symbol info, detailed symbol, ai context, edit context, curated context, search by pattern, search by error), `Graph` (17 navigation/impact tools), `Memory` (doc indexing, search, memory nodes, architecture doc generation, verify design, design gaps), and `Security`.
- **Closed-source pro edition boundary**: The `Security` profile filters community tools to empty — its security analysis (taint analysis, vulnerability scanning, coupling analysis, git mining) is gated behind closed-source "pro hooks" (`pro_hooks.rs`, `lsp_pro_hooks.rs`). Whether that pro edition is sold is not something either reading establishes, and it was checked rather than assumed: the repository names no price, its README asks for GitHub sponsorship rather than a subscription, and the `/pro` URL it links does not resolve. In contrast, trace-mcp includes OWASP Top-10 taint analysis with type-aware pruning and OASIS SARIF 2.1.0 output 100% free and open-source (MIT).
- **Memory architecture**: `codegraph-memory` combines RocksDB storage with LZ4 compression and instant-distance HNSW for O(log n) semantic vector search (`MemoryStore`). Like Serena and MemPalace, however, its memory nodes are documentation/note-based rather than bound to symbol IDs and verified for code staleness.
- **Zero framework awareness**: 38 tree-sitter language parsers are modularized into individual crates (`codegraph-python`, `codegraph-rust`, `codegraph-typescript`, etc.), but none resolves framework semantics (no route → handler, controller → template, or model → table edges).
- **PR context generation**: `codegraph_pr_context` computes blast radius, risk summary, and test gaps from `git diff <baseBranch>...HEAD`, outputting JSON or ready-to-post Markdown PR comments.

Three mechanisms were read at source and each got a decision:
- **Dual LSP + MCP server architecture: passing on unifying with LSP.** Running a full Language Server Protocol implementation (`tower_lsp`) alongside MCP allows IDEs with LSP support to query the graph natively. However, trace-mcp focuses on agentic CLI workflows (Claude Code, Codex) where an MCP stdio server is the native integration, and opt-in SCIP ingestion provides compiler-grade precision without maintaining a full LSP server daemon.
- **HNSW indexing over RocksDB for memory: passing, we already do better.** RocksDB introduces C++ compilation and native linking overhead that complicates cross-platform distribution. trace-mcp's embedded SQLite+FTS5 plus bundled ONNX embeddings provide zero-dependency local search with single-file portability.
- **`codegraph_pr_context` markdown generator: already covered, and ours is benchmarked.** trace-mcp's PR context generation is the core of our PR benchmark ({{ site.data.pr_context_bench.median_savings_pct }}% input token reduction across {{ site.data.pr_context_bench.pr_count }} open-source PRs). Nothing to take.

**SocratiCode profiled this pass** (September 7, 2026 — read through the GitHub API at `main`, no clone and nothing executed: `package.json`, `src/constants.ts`, `src/config.ts`, `src/index.ts`, `src/tools/`, `src/services/code-graph.ts`, `src/services/graph-impact.ts`). 3,287 stars (GitHub API, this pass), AGPL-3.0-only / commercial dual license, TypeScript, v1.13.0 (released September 2026). It had been a table row on ~900 stars and 21 tools; reading the source corrects both: **{{ site.data.competitors.socraticode.stars }} stars** (3,287) and **25 MCP tools advertised by default** (all 25 exposed unconditionally: 9 index/manage tools, 7 graph tools, 5 query/symbol tools, 4 context tools). Storage is Docker-managed Qdrant (`qdrant/qdrant:v1.17.0`) on `:16333` + Ollama (`ollama/ollama:latest`) on `:11435` with `nomic-embed-text` (768 dimensions), with optional external/cloud Qdrant URLs. AST parsing uses `@ast-grep/napi` across 19 languages with zero framework awareness. See the full head-to-head: [trace-mcp vs SocratiCode](/vs/socraticode.html).

Three mechanisms were read at source and each got a decision:

- **Interactive in-browser graph visualization (`codebase_graph_visualize`): passing for core CLI, noting for desktop.** It generates a self-contained HTML file using Vis.js and calls `openInBrowser` to spawn a tab in the user's default browser. For automated CLI workflows (Claude Code, Codex), opening browser windows steals focus and interrupts headless execution. trace-mcp already exports standard GraphML/Mermaid/JSON via `export_graph` and provides an optional hardware-accelerated Electron app (`cosmos.gl`) for visual inspection without disrupting the CLI run. Nothing to take.
- **Docker-managed vector database container: passing, we already do better.** Requiring Docker with open network ports (`16333`, `11435`) adds heavy operational dependencies, fails in restricted containerized environments, and consumes substantial idle memory. trace-mcp's embedded SQLite+FTS5 plus bundled ONNX embeddings provide zero-dependency local search with single-file portability and zero network attack surface.
- **Cross-process locking for multi-agent concurrency: passing, already handled.** SocratiCode uses `proper-lockfile` to prevent duplicate index builds when multiple agent processes access the same directory. trace-mcp's background daemon architecture natively serializes index mutations through SQLite WAL mode and a centralized worker pool. Nothing to take.

**Quality-measurement audit, and two registry debts closed with it** (September 7, 2026 — read through the GitHub API at each project's default branch, no clones and nothing executed). Files read in full: `benchmarks/METHODOLOGY.md` and `benchmarks/README.md` (jCodeMunch); `code_review_graph/eval/benchmarks/{impact_accuracy,agent_baseline,search_quality}.py` (code-review-graph); `docs/04-evaluation/010_methodology.md` and `030_results/000_evaluation-results.md` (Serena); `docs/BENCHMARK.md` and `docs/EVALUATION_PLAN.md` (codebase-memory-mcp); `benchmark/README.md` (LeanKG); `__tests__/evaluation/scoring.ts` (codegraph); `benchmarks/agent-eval/README.md` and its tree (Roam-Code). Findings are the section above. Three facts worth recording rather than re-deriving:

- **The gate we were missing was the wire, not the harness — and the audit found that by looking for the harness.** jCodeMunch runs a replay benchmark in CI as its `Replay` workflow: pinned `(query, expected ids)` fixtures, aggregate nDCG@k / MRR@k / Recall@k, and a non-zero exit when any metric falls more than 2% relative to a committed golden JSON. Deterministic, no model calls, cheap per push. Checking whether we had an equivalent turned up `scripts/replay-eval.ts` and `benchmarks/replay/` — eight golden queries, the same three metrics, a `--update-baseline` flag and a `replay:check` script — shipped in April 2026 and referenced by no workflow, no contributor doc and no other pass of this page since. Its baseline is dated April 30, 2026 and reads 1.0 on all three metrics. Filed internally against the existing context-quality gate work rather than as a parallel effort: the ask is a workflow and a fixture set worth failing on, not a new harness. *(Wired December 25, 2026: `.github/workflows/replay.yml` runs `pnpm replay:check`; the fixture set is now 44 queries and the baseline is no longer flat 1.0. See above.)*
- **code-review-graph's third-week debt is closed.** Its architecture was read on September 2 and its evaluation harness on September 7; the ~19K star figure this page once carried is two passes stale and now reads {{ site.data.competitors.code_review_graph.stars }}. Nothing further is owed on this entry — it is fully profiled, and the one mechanism worth taking from it (labelling a graph-derived ground truth as a circular upper bound, and grading against git co-change instead) is a discipline our own temporal-holdout calibration already follows.
- **Headroom's two registry entries are one project.** `chopratejas/headroom` redirects to `headroomlabs-ai/headroom`: the repository was renamed, not forked, and the entry profiled on August 30 is the same one a directory listed by hand later. Stars 68.1K → **69.2K** (GitHub API, this pass). No second row is owed.

**pi-shazam added to the registry** (gjczone/pi-shazam, 7 stars, TypeScript, MIT, `pi-shazam@0.31.0`, first release June 2026, last pushed August 16, 2026). Small, and on this page for shape rather than size: four of its seven tools — project overview, symbol lookup, blast radius, and git-diff-by-symbol — map one-to-one onto ours, over the same tree-sitter-plus-LSP substrate. What is worth recording is the packaging, not the features: it ships as a **native extension of its host agent**, with an MCP server offered second, for "everyone else". That is the same overhead argument that got a 15-tool MCP peer dropped from a host's extension set in August 2026, and it is an axis on which a seven-tool native surface wins by construction. Its `/shazam-doctor` health check — LSP status, recent errors, slow calls — was a real gap when this entry was first written and is no longer one: `trace doctor` shipped in September 2026. Nothing else to take at this size; kept in the registry so the next pass does not rediscover it.

**jCodeMunch profiled this pass** (September 7, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `pyproject.toml`, `LICENSE`, `src/jcodemunch_mcp/server.py`, `src/jcodemunch_mcp/counter.py`, `src/jcodemunch_mcp/tier_switch_cost.py`, `src/jcodemunch_mcp/storage/sqlite_store.py`, `src/jcodemunch_mcp/tools/_call_graph.py`, `src/jcodemunch_mcp/tools/plan_refactoring.py`, `src/jcodemunch_mcp/parser/context/framework_profiles.py`). 2,668 stars (GitHub API, this pass), Dual-Use License v1.1 (free for non-commercial use only; commercial use prohibited without license), Python, v1.108.317 (released September 2026). It defines ~90 MCP tools and fronts them on first-ever installs through "The Counter" (a 3-tool meta-dispatch surface: `order`, `menu`, `route`). Storage is SQLite WAL with tables for symbols, files, and runtime tracking (`runtime_calls`, `runtime_edges`). Route detection across ~13 frameworks uses regexes in context providers rather than true semantic graph edges. See the full head-to-head: [trace-mcp vs jCodeMunch](/vs/jcodemunch.html).

Three mechanisms were read at source and each got a decision:

- **The Counter meta-dispatch front door (`order`, `menu`, `route`): passing on meta-dispatch, validating the prompt budget lesson.** Fronting 90 tools with a single `order(action, args)` dispatch verb drastically cuts top-level schema tokens, but forces an extra indirection turn and bypasses client schema validation, increasing parameter hallucination risk. trace-mcp instead uses task-tailored presets (`minimal` default with 19 tools, `review`, `architecture`, `dev`) and dynamic runtime escalation via `load_tools`, preserving type-safe client schemas without meta-tool indirection. Nothing to take.
- **Agent configuration hygiene auditing (`audit_agent_config`): taking the idea for doc and config linting.** `audit_agent_config` cross-references `CLAUDE.md`, `.cursorrules`, and `copilot-instructions.md` against the symbol index to find dead symbol names, broken paths, and token waste. We already check doc-to-code path integrity (`verify_docs`, `tests/docs/doc-path-refs.test.ts`), and extending this to user-facing agent instruction files is a high-value developer workflow.
- **Text-based refactoring plan generation (`plan_refactoring`): passing, we already do better.** `plan_refactoring` generates text find-and-replace candidate blocks `{old_text, new_text}` using regexes on imports. trace-mcp provides native AST refactoring write tools (`refactor_rename`, `refactor_extract`, `refactor_move`, `refactor_codemod`) that execute atomic, syntax-verified transformations directly in the AST. Nothing to take.

**TokenSave profiled this pass** (September 8, 2026 — read through the GitHub API at `master`, no clone and nothing executed: repository metadata, `Cargo.toml`, `server.json`, `src/mcp/tools/definitions.rs`, `src/mcp/server.rs`, `src/tokensave/memory.rs`, `src/tokensave/staleness.rs`, `src/accounting/`, `src/extraction_worker.rs`). 621 stars (GitHub API, this pass), MIT, Rust (edition 2021), v7.11.1. It defines 86 MCP tools in `get_tool_definitions()` and advertises all 85+ on standard MCP hosts, with only 5 tools carrying `anthropic/alwaysLoad: true` (`tokensave_search`, `tokensave_context`, `tokensave_callees`, `tokensave_impact`, `tokensave_status`). Storage is embedded libSQL (SQLite fork) with FTS5 and local ONNX runtime (`ort`) embeddings. AST extraction covers 50+ languages across three compilation tiers (lite 11, medium +9, full +40 more) with zero framework awareness. See the full head-to-head: [trace-mcp vs TokenSave](/vs/tokensave.html).

Four mechanisms were read at source and each got a decision:

- **Subprocess-isolated extraction worker pool (`extraction_worker.rs`): noting the architecture, our runtime is already safer.** To prevent crashes (segfaults, aborts) in native C/Rust tree-sitter grammars from killing the MCP server daemon, TokenSave routes file extraction through a pool of isolated worker child processes that can be respawned if killed. trace-mcp instead executes tree-sitter parsers inside a WebAssembly sandbox (`web-tree-sitter`), where memory safety and process isolation are enforced by the V8 WASM runtime — eliminating native segfaults and panics by design without subprocess IPC overhead. Nothing to take.
- **Bounded catch-up sync ceiling (`AutoSyncScope::TooManyStale`): taking the guard concept.** Automatic background syncs on tool calls or server start cap sync volume at 2,000 stale files, refusing to turn a background access check into a runaway initial indexing pass over multi-terabyte uninitialized trees. We already track dirty files incrementally, but formalizing an explicit ceiling on automatic background syncs is a sound defensive pattern.
- **Multi-branch isolated index databases: passing, unified index is more efficient.** TokenSave allows opting into separate libSQL database files per git branch (`.tokensave/branches/<branch>.db`), with a branch drift guard (`BranchDrift`) stopping cross-branch writes. trace-mcp tracks branch and commit SHAs directly in unified SQLite WAL tables, allowing instant branch switches and cross-branch diff queries without managing fragmented database files. Nothing to take.
- **String replacement primitives (`tokensave_str_replace`): passing, we already do better.** TokenSave provides text-slice find-and-replace tools with anchor matching. trace-mcp provides verified AST refactoring tools (`refactor_rename`, `refactor_extract`, `refactor_move`, `refactor_codemod`) that execute atomic, syntax-checked code transformations with cross-file import graph rewrites. Nothing to take.

One take from the September 6 reading of the same project is not in the list above, because it is about us rather than about them. Its `verify_design` / `design_gaps` tools index a markdown document, pull the backtick-wrapped identifiers out of it, and check each against the graph — forward asks whether what the doc claims exists actually exists, reverse asks which public symbols the doc never mentions, and each miss comes back with the heading path that owns it. **We had no equivalent, and that is a real gap.** We generate documentation *from* the graph (`generate_docs`) and we gate published numbers in CI, but nothing checked an already-written document against the code, which is the direction that catches drift. Filed and shipped as `tests/docs/doc-path-refs.test.ts`; the first page it failed on was this one.

**Graft profiled this pass** (September 6, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `README.md`, `CHANGELOG.md`, `src/mcp/server.ts`, `src/mcp/tool-names.ts`, the `src/graph/` tree including its sixteen `queries/*.scm` grammars and `refresh.ts`/`check.ts`, and the `src/claude/` and `src/hosts/` wiring trees). This is a new name on this page, not a re-check: the repository was created July 3, 2026, is MIT, TypeScript, published as `@nanonets/graft`, pushed daily, and sits at 5,656 stars — two months from zero, which is faster than any other entrant here reached its count.

What it is: a tree-sitter structural graph, plus an optional LLM enrichment pass under the user's own provider key that writes prose summaries. The artefact is **a folder of linked markdown files** (`graft/`, gitignored as a regenerable cache) rather than a database — the agent opens and greps them like any other file. There is **no daemon and no persistent index process**: every query re-derives the structural graph against the working tree first, which their README puts at ~3 ms when nothing moved, and `graft check` is the freshness signal. It wires into hosts rather than waiting to be called: `graft init` writes Claude Code hooks, a statusline and an `AGENTS.md` section, and there are per-host modules for Cursor, Codex and Antigravity alongside a `retract` path that removes them again.

Four mechanisms were read at source and each got a decision:

- **A paired benchmark on a public task set, graded by someone else's harness: taking the method, and it is the one place a peer's method leads ours.** Recorded as an open gap in "where competitors lead" above rather than as a feature to copy — the detail and the caveats are there.
- **No resident process at all: passing on the architecture, taking the pressure.** Their answer to index freshness is to have no index to keep fresh, which costs them a re-derivation per query and buys them zero idle footprint and no watcher to miss events. Ours is the opposite trade and we are currently paying its full price without the benefit: a resident daemon with a measured idle footprint, plus a watcher we already know drops events. Switching architectures is not on the table — the framework edges, security passes and refactoring engine need a persisted graph — but "a peer serves this workload with no resident memory at all" is the honest comparison for the open daemon-footprint and watcher-reconciliation work, and it belongs next to those, not in a new feature.
- **A gitignored graph plus committed wiring: passing, ours already resolves this better.** Their split is deliberate — the derived graph is a local cache, what the team shares is the small host wiring. We reach the same place with a per-machine store and no repo artefact at all, so there is nothing to gitignore and nothing to regenerate per teammate.
- **Old tool names kept as permanent aliases: already ours.** `src/mcp/tool-names.ts` maps every pre-rename name onto its canonical one, on the reasoning that a tool name is an API other people's notes and skills reference. `src/server/retired-tools.ts` is our equivalent and predates this reading. Nothing to take, but worth recording that two independent projects converged on it.

One thing recorded and not acted on: they ship a GitHub App that posts a blast-radius review on every PR, which is a distribution surface rather than a code idea — the same category as the packer that emits an Agent Skill, noted in the September 5 pass.

**Narsil-MCP profiled this pass** (September 8, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `Cargo.toml`, `src/tool_metadata.rs`, `src/config/preset.rs`, `src/taint/`, `src/persistence/sparql.rs`, `docs/architecture.md`, `docs/ccg-spec.md`). 182 stars (GitHub API, this pass), Rust (edition 2021), MIT OR Apache-2.0, v1.7.0. It defines 90 tools across 11 categories and exposes four curated presets: `minimal` (20-30 tools), `balanced` (40-50), `full` (70+), and `security-focused` (~30). Storage combines `tantivy` (LZ4 full-text search) with `postcard` (binary serialization with `memmap2`) and `oxigraph` (SPARQL/RDF knowledge graph). Its headline concept is Code Context Graph (CCG), which structures code representations into 4 progressive disclosure tiers: Layer 0 (~1-2KB JSON-LD manifest with repo identity, symbol counts, languages, and security summary), Layer 1 (~10-50KB architecture), Layer 2 (~100-500KB gzipped N-Quads symbol index), and Layer 3 (~1-20MB full RDF).

Four mechanisms were read and evaluated:
- **Progressive Layer 0 repository manifest: taking the concept into repo overview.** Structuring a lightweight, deterministic repository summary (~1-2KB) that packs symbol counts, language distribution, entry points, and health signals into any initial context window is a clean pattern. We already have `get_repo_overview`, but formalizing an ultra-compact Layer 0 output mode bounds startup tokens.
- **SPARQL / RDF graph querying: passing, specialized typed tools are better.** Exposing raw SPARQL forces agents to write complex semantic queries with high syntax and hallucination overhead. Specialized typed tools (`get_callers`, `get_change_impact`) give zero-overhead deterministic answers.
- **Taint analysis and security scanning: passing, ours is AST-grounded.** Narsil's taint analyzer uses regex-like pattern matching over function and property names (`patterns.rs`). trace-mcp's AST-based dataflow analysis with type-aware pruning and OASIS SARIF 2.1.0 output is fundamentally sounder.
- **Zero refactoring tools and zero session memory.** Narsil-MCP is strictly read-only and stateless across agent turns — no symbol renames, moves, codemods, or code-linked decisions.

**RTK profiled this pass** (September 8, 2026 — read through the GitHub API at `master`, no clone and nothing executed: repository metadata, `Cargo.toml`, `README.md`, `src/cmds/system/read.rs`, `src/core/filter.rs`, `src/cmds/git/`, `src/cmds/js/vitest_cmd.rs`). 79,509 stars (GitHub API, this pass), Apache-2.0, Rust, v0.2.14. A high-performance CLI shell proxy that wraps bash/terminal execution in AI agent environments (Claude Code, Aider, Codex) to compress command output by 60–90% before it enters model context. It intercepts commands (`ls`, `git status`, `git diff`, `cargo test`, `npm test`, `pytest`, `docker ps`, `grep`), strips passing test logs, trims tracebacks, and collapses tables.

Three mechanisms were read and evaluated:
- **Smart file reading: passing on regex filtering.** RTK's `read`/`cat` uses regular expressions to strip comments and blank lines with zero AST awareness (no tree-sitter, no symbol graph). trace-mcp's `get_outline` and `get_symbol` provide true semantic AST slices without guessing.
- **Test output failure-only compression: already ours in workflow harness.** Our `scripts/test-quiet.mjs` applies the same failure-only discipline to test runs.
- **Adjacent shell proxy lane: noting positioning.** RTK does not parse code, resolve dependencies, index symbols, or execute refactorings. It sits in the adjacent shell proxy lane alongside Context Mode and Headroom, complementing rather than competing with code-graph tools: an agent can use RTK to compress bash command outputs while using trace-mcp for code intelligence, impact analysis, and refactoring.

**claude-mem profiled this pass** (September 8, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `package.json`, `src/servers/mcp-server.ts`, `src/services/smart-file-read/`, `src/services/sqlite/types.ts`). 93,476 stars (GitHub API, this pass), Apache-2.0, TypeScript, v13.24.1. The dominant session memory system for Claude Code, which recently expanded into code reading with `smart_search`, `smart_outline`, and `smart_unfold`. It utilizes 24 tree-sitter grammars to parse files dynamically on the fly (`walkDir`), folding bodies to display symbol signatures.

Three mechanisms were read and evaluated:
- **On-the-fly tree-sitter folding without an index: passing on the architecture.** claude-mem parses files during directory walks with no persistent graph, no cross-file import edges, no call hierarchy, and no impact analysis. trace-mcp's persistent SQLite graph amortizes parsing costs and computes deep semantic relationships across files.
- **File-bound vs symbol-bound memory: passing, ours is superior.** claude-mem records observations tied to file paths (`files_read`, `files_modified`) with no AST symbol linking and no git staleness verification. trace-mcp binds decisions directly to symbol IDs and verifies staleness at recall time.
- **Memory expansion into code intelligence: noting competitive convergence.** As generalist memory tools attempt to add code intelligence, they encounter the architectural ceiling of stateless file-folding without a persistent cross-file graph.

**Token Savior profiled this pass** (September 8, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `src/token_savior/server.py`, `src/token_savior/diagnostics.py`, `src/token_savior/tool_schemas.py`, `src/token_savior/tool_annotations.py`). 1,146 stars (GitHub API, this pass), Python, v4.0. It defines 75 tools with an adaptive `auto` and `optimized` profile.

Three mechanisms were read and evaluated:
- **Compiler diagnostics mapped to enclosing symbols (`get_diagnostics`): taking it.** Wraps the project's declared typechecker (`tsc --noEmit`, `mypy`, `pyright`), parses compiler errors, bounds the output, and maps each error position to its enclosing symbol via the AST symbol index (`attacher_symboles`). This prevents agents from running raw bash compiler builds that flood context with thousands of lines of untruncated output. Filed on Lead Engineer.
- **Sub-property schema description pruning (`_thin_input_schema`): already covered.** trace-mcp's `description_verbosity: "minimal"` already addresses schema verbosity.
- **MCP tool annotations (`readOnlyHint`, `destructiveHint`): already implemented.** trace-mcp already provides protocol-level tool annotations in `src/server/tool-annotations.ts`.

**AFT profiled this pass** (September 9, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `Cargo.toml`, `package.json`, `README.md`, `src/index/graph.rs`, `src/index/trigram.rs`, `src/tools/ast_grep.rs`, `src/transport/`). 278 stars (GitHub API, this pass), MIT, Rust + TypeScript, v0.7.2. Designed as a sensorimotor cortex / code intelligence sidecar for OpenCode and Pi agents, integrating a 30-language tree-sitter symbol graph, trigram search, and an embedded `ast-grep` engine.

Four mechanisms were read and evaluated:
- **Embedded `ast-grep` structural search (`src/tools/ast_grep.rs`): taking the concept for structural query evaluation.** AFT embeds `ast-grep` pattern matching, allowing agents to search AST structures using natural code pattern templates (e.g. `fn $NAME($$$ARGS) -> Result<$$$T>`) without writing raw tree-sitter SCM queries. trace-mcp excels at relational graph queries (`get_callers`, `get_change_impact`), but exposing an ergonomic AST template search mode would give agents flexible structural matching without query overhead.
- **Dual transport (MCP stdio + Unix Domain Socket): passing on socket transport.** AFT runs a local Unix domain socket alongside stdio MCP to minimize IPC overhead in dedicated agent environments. Standard stdio MCP is universally supported across all major host clients (Claude Code, Cursor, Zed, Windsurf) with imperceptible latency; maintaining an extra socket protocol adds daemon lifecycle complexity without meaningful benefit.
- **In-memory trigram symbol index: passing, SQLite FTS5 WAL is cleaner.** AFT maintains an in-memory trigram index alongside its AST graph. trace-mcp stores symbols and search indices in SQLite WAL mode using FTS5/trigram indexing, avoiding redundant memory consumption and cache synchronization drift.
- **Refactoring and session memory: absent in AFT.** AFT is purely an AST-assisted reader and search engine; it provides zero verified refactoring write tools (`refactor_rename`, `refactor_extract`, `refactor_codemod`), zero framework awareness, and zero symbol-anchored decision memory.

**GitNexus profiled this pass** (September 9, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `package.json`, `gitnexus/package.json`, `gitnexus/src/mcp/tools.ts`, `gitnexus/src/core/ingestion/community-processor.ts`, `gitnexus/src/core/ingestion/pipeline.ts`, `gitnexus/src/core/lbug/`). 47,177 stars (GitHub API, this pass), PolyForm-Noncommercial-1.0.0 (non-commercial only; commercial use prohibited without license), TypeScript / Node.js monorepo (`gitnexus`, `gitnexus-web`, `gitnexus-shared`), v1.6.11. It compiles native C++ Tree-sitter grammars (`node-gyp-build`, `node-addon-api`) across 10 languages (TS, JS, Python, Go, Rust, C#, C++, Java, PHP, Ruby). Storage pairs embedded LadybugDB graph database (`@ladybugdb/core` / Kùzu fork) with Cypher query execution, `graphology`, and in-memory Leiden community detection (`graphology-communities-leiden`). It defines 17 MCP tools (`list_repos`, `query`, `cypher`, `context`, `detect_changes`, `check`, `rename`, `impact`, `explain`, `pdg_query`, `route_map`, `tool_map`, `shape_check`, `api_impact`, `group_list`, `group_sync`, `trace`) and features Program Dependence Graph analysis (`analyze --pdg`) recording control dependence (CDG) and reaching definitions (REACHING_DEF).

Five mechanisms were read at source and each got a decision:

- **Leiden community detection with cohesion score (`calculateCohesion`): taking the cohesion score into subsystem metrics.** GitNexus uses Leiden graph clustering over `CALLS` edges to partition symbols into communities, calculating `cohesion = internalEdges / totalEdges` (sampling up to 50 nodes). In trace-mcp, rather than requiring an external native clustering engine or non-deterministic partition drift, calculating the intra-subsystem cohesion score for folders and modules gives agents an objective, deterministic modularity and coupling metric (0.0–1.0) directly from our symbol graph.
- **API response shape drift detection (`shape_check` and `api_impact`): taking the concept for framework edges.** GitNexus parses `.json({...})` return shapes from route handlers to extract top-level keys, compares them with client property accesses, and flags `MISMATCH` when consumers access properties not present in the route handler's shape. trace-mcp maps route-to-handler relationships across 91 frameworks; extending our AST extractor to compare route response object keys against frontend client usages is a high-value static contract check.
- **Shortest directed call tracing (`trace`): passing, we already do better.** GitNexus exposes a standalone `trace(from, to)` tool to find shortest call chains between two symbols. trace-mcp's `get_change_impact` and graph exploration already traverse transitive reachability across multi-tier resolution edges and framework boundaries; adding a dedicated single-pair path tool adds redundant surface.
- **Raw Cypher graph querying (`cypher`): passing, typed tools are safer for LLMs.** Allowing LLMs to write raw Cypher queries leads to severe prompt overhead, syntax errors, and hallucinations. Typed, schema-validated tools (`get_callers`, `get_change_impact`, `get_symbol`) provide deterministic context at a fraction of the token cost.
- **Proprietary PolyForm license and native build fragility: noting positioning.** PolyForm Noncommercial 1.0.0 forbids commercial deployment and enterprise adoption, whereas trace-mcp is 100% permissive MIT. Native C++ Tree-sitter bindings risk build failures across platforms, whereas trace-mcp uses WASM-sandboxed `web-tree-sitter` for universal portability.

**Code Pathfinder profiled this pass** (September 9, 2026 — read through the GitHub API at `main`, no clone and nothing executed: repository metadata, `server.json`, `sast-engine/mcp/tools.go`, `sast-engine/graph/initialize.go`, `sast-engine/graph/callgraph/builder/builder.go`, `sast-engine/graph/callgraph/doc.go`). 140 stars (GitHub API, this pass), Apache-2.0, Go core (`sast-engine` using `smacker/go-tree-sitter`) + Python SDK (`python-sdk`) for security rules, MCP server v2.1.1. Static code analysis engine exposing 13 MCP tools (`get_index_info`, `find_symbol`, `find_module`, `list_modules`, `get_callers`, `get_callees`, `get_call_details`, `resolve_import`, `find_dockerfile_instructions`, `find_compose_services`, `get_dockerfile_details`, `status`, `get_docker_dependencies`) across Python, Go, Java, Dockerfiles, and Docker Compose.

Four mechanisms were read at source and each got a decision:

- **Docker & Compose Infrastructure-as-Code (IaC) indexing (`find_dockerfile_instructions`, `find_compose_services`, `get_docker_dependencies`): taking the insight for cross-tier service topology.** Code Pathfinder parses Dockerfiles (extracting base images, stages, EXPOSE ports, USER, digests) and `docker-compose.yml` (service dependencies, volumes, ports, security flags like `privileged`). In full-stack and microservice repos, mapping Docker compose service links to backend ports bridges the gap between infrastructure and HTTP route handlers.
- **5-pass iterative type and call resolution pipeline: passing on Go pipeline architecture, validating our AST pipeline.** Code Pathfinder separates AST ingestion into 5 explicit sequential passes (module registry mapping, return type & variable extraction, attribute resolution, type-inferred call resolution, taint summaries). trace-mcp's incremental SQLite graph store achieves equivalent resolution stages with per-file invalidation and SCIP compiler enrichment, avoiding multi-pass re-indexing of unchanged files.
- **Programmatic security rules SDK (`python-sdk`): passing, we already do better.** Code Pathfinder provides a Python SDK (`dataflow.py`, `matchers.py`) to author custom taint rules. trace-mcp implements built-in OWASP Top-10 dataflow taint analysis with type-aware pruning, configurable quality gates, and standard OASIS SARIF 2.1.0 reporting.
- **Zero refactoring write tools and zero session memory.** Code Pathfinder is strictly a read-only SAST tool; it provides no AST refactoring write tools (`refactor_rename`, `refactor_extract`, `refactor_move`, `refactor_codemod`), zero framework awareness, and zero symbol-anchored decision memory.

**grafel profiled this pass** (September 11, 2026 — read through the GitHub API at `main`, no clone and nothing executed: `go.mod`, `cmd/grafel/`, `internal/mcp/`, `internal/substrate/`, `internal/responseshapediff/`, `internal/tautology/`, `internal/stubdetector/`, `internal/mmapview.go`). 15 stars (GitHub API, this pass), MIT, Go (Go 1.23+ with cgo Tree-sitter), v0.x. Multi-repo code knowledge graph daemon for AI agents exposing 22 MCP tools (`grafel_whoami`, `grafel_find`, `grafel_inspect`, `grafel_expand`, `grafel_trace`, `grafel_traces`, `grafel_clusters`, `grafel_orient`, `grafel_effects`, `grafel_control_flow`, `grafel_endpoint_posture`, `grafel_payload_drift`, `grafel_literal_parity`, `grafel_auth_posture_diff`, `grafel_stub_detector`, `grafel_response_shape_diff`, `grafel_security_findings`, `grafel_pure_functions`, `grafel_import_cycles`, `grafel_def_use`, `grafel_data_flows`, `grafel_stats`). Storage uses an in-memory/mmap graph substrate (`mmapview.go`) with file-watcher driven incremental cache updates.

Four mechanisms were read at source and each got a decision:

- **Static quality canaries: Stub and tautology detection (`grafel_stub_detector`, `grafel_tautology_detector`): taking into quality gates.** grafel includes dedicated AST canaries to detect unimplemented stub functions (TODOs, empty blocks, panic/throw stubs) and tautological logic (`x == x`, redundant self-assignments, useless boolean branches). Adding static stub and tautology checks to trace-mcp's `check_quality_gates` and `detect_antipatterns` gives coding agents an immediate automated sanity check to catch placeholder code before committing.
- **Cross-repo payload drift (`grafel_response_shape_diff`, `grafel_payload_drift`): taking concept for multi-package monorepos.** grafel compares route handler return dictionaries/structs against API client field accesses across multiple repositories, flagging breaking contract drift. trace-mcp already tracks 91 frameworks; extending our AST extractor to compare route response shape keys against consumer fetch/axios/RPC callers across workspaces bridges frontend and backend contracts.
- **Multi-repo workspace topology (`internal/repowalk/`, `internal/repolock/`, `internal/routing/`): taking into monorepo and workspace roadmap.** grafel links multiple git repositories into a unified knowledge graph, tracking endpoints in backend services to API client callers in frontend/mobile repos. Adding multi-workspace graph linking enables agents in distributed microservice architectures to trace API callers across repo boundaries.
- **cgo Tree-sitter daemon with in-memory/mmap storage vs. portable SQLite WASM: passing.** grafel runs a Go daemon compiling C Tree-sitter grammars with cgo (`grammars.lock`), introducing native compiler dependencies and build fragility across platforms. trace-mcp's WASM sandbox guarantees memory safety and crash isolation with zero native compilation. Additionally, trace-mcp provides full AST refactoring write tools (`refactor_rename`, `refactor_extract`, `refactor_move`, `refactor_codemod`) and code-anchored decision memory, neither of which exists in grafel.

Priority for next deep-dive: **Narsil-MCP** (`postrv/narsil-mcp`, Rust, 182★, CCG 4-layer progressive disclosure) and a re-read of **Graft** (`trailhq/Graft`, 7.0K★, fastest-growing peer).

**Narsil-MCP profiled this pass** (September 11, 2026 — read through the GitHub API at `main`, no clone and nothing executed: `Cargo.toml`, `src/ccg/mod.rs`, `src/ccg/layers.rs`, `src/callgraph.rs`, `src/cfg.rs`, `src/taint/`, `src/mcp.rs`, `docs/CODE_CONTEXT_GRAPH_SIZING_ARCH.md`). {{ site.data.competitors.narsil_mcp.stars }} stars (GitHub API, this pass), Apache-2.0, Rust, v0.x. High-performance code intelligence MCP server written in Rust with 32 Tree-sitter parsers, hybrid BM25/neural embeddings, and a multi-layer Code Context Graph (CCG) generation pipeline.

Four mechanisms were read at source and each got a decision:

- **Hierarchical progressive disclosure (CCG L0–L3 layers: Manifest, Architecture, Symbol Index, Full Detail): taking concept into `pack_context` and architecture summaries.** Narsil-MCP sizes codebase knowledge into 4 discrete layers: L0 Manifest (~1–2 KB JSON-LD with repository identity, counts, top-level stacks), L1 Architecture (~10–50 KB module hierarchy and public API), L2 Symbol Index (call graph and definitions), and L3 Full Detail. Adopting a strict L0 budget (~1–2 KB) in `pack_context` and `describe_architecture` gives agents an immediate overview of repository topology on turn zero without blowing prompt budgets.
- **RDF / N-Quads triple stores and semantic web ontologies: passing.** Narsil-MCP exports graphs in RDF/N-Quads format (`<subject> <predicate> <object> <graph> .`). LLMs require significant prompt overhead to parse or reason over N-Quads compared to clean, typed JSON tool responses. trace-mcp's flat, strongly-typed JSON schema and embedded SQLite engine minimize token deserialization cost while providing relational indexing.
- **90-tool uncurated schema vs. adaptive role presets: passing, validating our preset architecture.** Narsil-MCP advertises ~90 tools on startup (generating over 15K tokens of schema definitions). trace-mcp curates tools into task-specific presets (`minimal`, `review`, `architecture`, `dev`) keeping initial schema load under 2K tokens while providing dynamic tool access via `load_tools`.
- **Read-only SAST vs. AST refactoring write path and code-anchored memory: passing.** Like most SAST-rooted peers, Narsil-MCP provides zero AST modification tools and no decision memory. trace-mcp provides atomic AST refactorings (`refactor_rename`, `refactor_extract`, `refactor_move`, `refactor_codemod`) and symbol-bound decision memory.

**Graft profiled this pass** (September 11, 2026 — read through GitHub repository at `main`: `package.json`, `README.md`, `src/cli/`, `src/graph/`, `src/mcp/`). 7,056 stars ({{ site.data.competitors.graft.stars }}, GitHub API, this pass), MIT, TypeScript, v0.x (`@nanonets/graft` / `trailhq/Graft`). Rapidly growing context layer for AI coding agents (Claude Code, Cursor) that generates plain-language subsystem and concept explanation nodes in markdown files.

Three mechanisms were read at source and each got a decision:

- **Plain-language concept nodes as navigable markdown docs: taking concept for documentation generation.** Graft generates curated markdown files in `graft/` describing subsystems and architectural boundaries in plain English rather than raw AST dumps. Bringing concept-level summaries into trace-mcp's `describe_architecture` and decision memory bridges syntax graphs with high-level developer intent.
- **Offline LLM dependency for graph generation: passing, affirming local-first deterministic parsing.** Graft requires an external LLM (OpenAI, Anthropic, OpenRouter) and paid API keys to read and summarize every source file before the graph exists. trace-mcp indexes polyglot codebases in seconds using 100% deterministic local Tree-sitter WASM and SQLite with zero external API calls, zero token bills, and complete offline privacy.
- **Loose file-based markdown store vs. relational embedded SQLite: passing.** Graft stores graph nodes as loose files on disk. For large codebases with tens of thousands of symbols and deep call hierarchies, traversing file trees is slow and lacks relational join capabilities. trace-mcp's embedded SQLite with FTS5 and indexed edge tables provides sub-millisecond graph queries (`find_symbol`, `find_usages`, `get_change_impact`, `find_path`). → [trace-mcp vs Graft](/vs/graft.html)

Priority for next deep-dive: **SDL-MCP** client-side hook generation and **RTK** (Real-Time Knowledge).

</details>

**Bottom line:** trace-mcp's moat — framework-aware graph + refactoring + code-linked memory in one local MCP — is intact and unmatched as a *combination*. Six of seven gaps identified in the June 2026 re-verification are now shipped; the adversarial validation pass that followed found and fixed 15+ real bugs (several of them "the feature silently didn't work at all," not cosmetic) rather than taking the initial implementation on faith. The one deliberately-open gap (a peer-reviewed validated health metric) is honestly labeled as such rather than oversold.

## Next steps

- See the full [tools reference](/tools-reference.html) for every MCP tool trace-mcp exposes, grouped by framework.
- Read the [architecture](/architecture.html) page for how the indexing pipeline, storage, and LSP enrichment fit together.
- Check [supported frameworks & languages](/supported-frameworks.html) to confirm your stack is covered.
- [Get started](/#install) — trace-mcp works out of the box, no configuration required.
