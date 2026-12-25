---
title: "Context Mode alternative? trace-mcp vs Context Mode for AI coding agents"
description: "Context Mode keeps raw tool output out of the context window; trace-mcp makes questions about your code cheap to ask. Head-to-head — and why run both."
category: vs-comparisons
updated: 2026-12-24
---

# trace-mcp vs Context Mode

<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@graph": [
    {
      "@type": "TechArticle",
      "headline": {{ page.title | jsonify }},
      "description": {{ page.description | jsonify }},
      "url": "https://trace-mcp.com/vs/context-mode.html",
      "datePublished": "2026-08-30",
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
        "@id": "https://trace-mcp.com/vs/context-mode.html"
      }
    },
    {
      "@type": "FAQPage",
      "mainEntity": [
        {
          "@type": "Question",
          "name": "Is Context Mode a competitor to trace-mcp?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "Mostly no. Context Mode keeps the output of tool calls out of the context window: it runs agent-written scripts in a subprocess and returns only what the script printed, and it indexes long output into SQLite FTS5 for BM25 retrieval. It does not parse source code. trace-mcp parses source code into a symbol graph so that structural questions are cheap to ask in the first place. The two reduce different halves of the same bill and compose in one client."
          }
        },
        {
          "@type": "Question",
          "name": "Does Context Mode build a code graph or symbol index?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "No. Reading its source on August 30, 2026 at commit 8a35367 (v1.0.169), its runtime dependency list is eight packages — the MCP SDK, better-sqlite3, zod, two HTML-to-Markdown converters, a prompt library and a colour library — with no tree-sitter and no other parser. Its current README lists nine MCP tools (eleven at the August 30 source read), covering execution, indexing, search, fetch, stats, doctor, upgrade, purge and insight. None of them resolves a symbol, an import edge or a call edge."
          }
        },
        {
          "@type": "Question",
          "name": "What does Context Mode's 99.4% reduction number actually measure?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "The byte size of tool output kept out of the context window, over 36 rows of at least 10 KB of raw output (median of 5 runs; benchmark build 2.0.0-next.23, 2026-11-01) — Context7 docs, Playwright snapshots, GitHub issue lists, vitest and tsc output, an nginx access log, a 500-row CSV. It measures output bytes, not tokens and not task success, and the set deliberately includes only large outputs where the fixed overhead pays; the fixtures and harness are committed to the repository. The earlier 98% figure came from an older build."
          }
        },
        {
          "@type": "Question",
          "name": "Is Context Mode open source?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "It is source-available, not OSI open source. Its LICENSE file is the Elastic License 2.0 and package.json declares Elastic-2.0; GitHub reports the licence as NOASSERTION. ELv2 forbids providing the software to third parties as a managed service and forbids circumventing licence-key functionality. trace-mcp is MIT. If your employer's policy filters dependencies by licence class, that difference is decided before any feature comparison."
          }
        },
        {
          "@type": "Question",
          "name": "Is Context Mode's sandbox an OS-level sandbox?",
          "acceptedAnswer": {
            "@type": "Answer",
            "text": "No, and the project states this plainly in its own README: the execution tools run arbitrary code and inherit the process's filesystem access, so the boundary guard is defence in depth rather than a full OS sandbox, and approving an execution tool should be read as approving arbitrary code. Its own MCP annotations mark ctx_execute destructiveHint true and openWorldHint true. What it does provide is a scratch working directory, a timeout, and a roughly seventy-entry denylist of environment variables that enable code injection."
          }
        }
      ]
    }
  ]
}
</script>

**TL;DR.** These two tools are not really rivals, and a page that pretended otherwise would be wrong in a way you would catch in ten minutes.

Context Mode attacks the cost of what tool calls *return*. A Playwright snapshot, twenty GitHub issues, an nginx access log — its answer is that the agent should write a script, run it in a subprocess, and put only the printed result into the conversation. Everything long gets indexed into SQLite FTS5 and retrieved by BM25 instead of pasted.

trace-mcp attacks the cost of *asking about code*. It parses your repository into a symbol graph so "what calls this", "what breaks if I change this", "where is this route handled" are single cheap lookups rather than a sequence of reads that need compressing afterwards.

If your agent is drowning in tool output, Context Mode is aimed at your problem and trace-mcp is not. If your agent is drowning in `Read` calls trying to understand a codebase, it is the other way round. Both connect to the same client at the same time.

## Head-to-head

| Capability | trace-mcp | Context Mode |
|---|:---:|:---:|
| **GitHub stars** | {{ site.data.competitors.trace_mcp.stars }} | {{ site.data.competitors.context_mode.stars }} |
| Licence | MIT | Elastic License 2.0 (source-available, not OSI) |
| Written in | TypeScript | TypeScript |
| MCP tools defined | {{ site.data.counts.tools }} | 9 (current README; 11 at the August read) |
| MCP tools advertised (default) | 19 (~4.8K tok) | 9 — all of them (11 at the August read) |
| Parses source code (AST) | ✓ tree-sitter, {{ site.data.counts.languages }} languages | ✗ no parser in its dependency tree |
| Symbol index | ✓ | ✗ |
| Cross-file dependency graph | ✓ directed edge graph | ✗ |
| Call graph | ✓ bidirectional | ✗ |
| Impact analysis | ✓ reverse traversal + decorator filter | ✗ |
| Framework-aware edges | ✓ {{ site.data.counts.frameworks }} integrations | ✗ |
| Refactoring tools | ✓ rename, move, signature, codemod, dead code | ✗ |
| Security scanning | ✓ OWASP Top-10, type-aware taint | ✗ |
| Runs agent-written code | ✗ by design | ✓ 12 runtimes, subprocess |
| Compresses other tools' output | ✗ | ✓ core premise |
| Full-text search over arbitrary content | ✓ FTS5 over the indexed repo | ✓ FTS5 + BM25 over docs, logs, fetched pages |
| Fetches and indexes web pages | ✗ | ✓ `ctx_fetch_and_index` |
| Survives context compaction | ✓ decision memory, code-linked | ✓ session snapshot replayed after compaction |
| Cross-session memory | ✓ decisions bound to symbol IDs | ✓ session events, deleted unless `--continue` |
| Client coverage | any MCP client | 17 hosts, but session continuity varies by host |
| Runs fully local, no API key | ✓ | ✓ |
| Published measurement | per-repo `get_real_savings` | ✓ 36 output rows ≥10 KB, harness in repo |

Verified on August 30, 2026 against Context Mode's source at commit `8a35367`, matching `package.json` version `1.0.169`; surface counts and benchmark refreshed December 25, 2026 from its current README and docs (npm 2.2.24; README benchmark build 2.0.0-next.23, 2026-11-01). Tool, parser and storage claims come from the source; host-coverage and self-stated limits come from its README, quoted below.

## What Context Mode actually is, from its source

Four things are worth stating precisely, because the marketing word "context" covers both products and hides how differently they work.

**Nine tools in the current README, all advertised (eleven at our August 30 source read).** The August read found `ctx_execute`, `ctx_execute_file`, `ctx_index`, `ctx_search`, `ctx_fetch_and_index`, `ctx_batch_execute`, `ctx_stats`, `ctx_doctor`, `ctx_upgrade`, `ctx_purge`, `ctx_insight`; the current README lists nine. There is no preset system and no deferred loading either way; the one mode that hides them is the embedded-plugin path, where the host registers the same tools natively instead.

**"12 languages" is not the same axis as our language count.** Context Mode's list — JavaScript, TypeScript, Python, shell, Ruby, Go, Rust, PHP, Perl, R, Elixir, C# — is the set of runtimes it can *shell out to* in order to run a script you wrote. trace-mcp's {{ site.data.counts.languages }} is the set of grammars it can *parse* to build a graph. Reading the two numbers as comparable is the single easiest mistake to make about these tools, and it is worth not making it in either direction.

**The "sandbox" is hardening, not isolation.** A scratch temp directory, a timeout, and a large denylist of environment variables that enable injection (`LD_PRELOAD`, `NODE_OPTIONS`, `PYTHONSTARTUP`, `RUBYOPT`, `BASH_ENV` and roughly seventy in all, each annotated with its rationale). No container, no seccomp, no VM. The project says this itself rather than leaving you to find it: its README states that the execution tools "run arbitrary code and still inherit the process's filesystem access, so the boundary guard is a defense-in-depth layer for the *file-read* tool, not a full OS sandbox — treat approving any execution tool as approving arbitrary code, and keep host-level sandboxing enabled." Its MCP annotations agree: `ctx_execute` is marked `destructiveHint: true` and `openWorldHint: true`.

**The benchmark is real, narrow, and honestly bounded.** The current benchmark (`2.0.0-next.23`, 2026-11-01, median of 5 runs) reports **99.4% of output bytes kept out** across **36 rows of at least 10 KB raw output** — Context7 docs, Playwright page snapshots, GitHub issue lists, vitest and tsc output, an nginx log, a 500-row analytics CSV — with the fixtures and the harness committed. The set deliberately holds only large outputs, where the fixed overhead pays, and 4 B/token is an explicit estimate. The headline 99.4% is **bytes**, not tokens and not task success; the earlier 98% figure came from an older build, and the FTS5 retrieval path in the same documents reads lower. It names its fixtures and ships them, which is more than most claims in this field do.

## When to pick Context Mode

- **Your context is being eaten by tool output, not by code reading.** Browser automation, log analysis, big API responses, CI output. That is exactly the problem it was built for, and trace-mcp does nothing about it.
- **You want the agent to compute rather than read.** "Write a script that counts, print the count" is a genuinely good instinct, and Context Mode makes it a first-class routed path instead of a habit you have to nag the model into.
- **You need continuity across compaction on a supported host.** Its session snapshot is rebuilt and re-injected after the conversation compacts. Check its host table first, because coverage is uneven: it calls session support *full* on Claude Code, OpenCode and KiloCode; *high* on Gemini CLI, VS Code and JetBrains Copilot, GitHub Copilot CLI, OpenClaw, Pi and OMP (tool events captured, user decisions mostly not); *partial* on Cursor, Codex CLI, Antigravity CLI and Kiro; and Antigravity IDE and Zed have no hook support and get no session tracking at all.
- **You are not shipping it as a service.** For ordinary internal use, ELv2 is unlikely to bother you.

## When to pick trace-mcp

- **The expensive question is structural.** "What breaks if I change this signature", "who calls this", "which template does this controller render". Those are graph queries. Context Mode has no graph to query — it would help your agent write a script that greps, and a grep is not a resolved edge.
- **You want the work that comes after understanding.** Rename across a repo, move a symbol with its imports, an AST codemod, taint analysis, SARIF for CI, verified dead-code removal. None of that exists in Context Mode's tools.
- **Your memory needs to be about code, not about the session.** trace-mcp's decisions bind to symbol IDs and are checked for staleness before recall, so a decision about a function that has since changed does not get replayed as if it still held. Context Mode's session store is an event journal about the conversation, and it is wiped on a fresh start unless you pass `--continue`.
- **Licence class matters where you work.** MIT against ELv2 is a policy question at many companies, and it gets decided before anyone reads a feature table.

## Where we are not being smug

**Their advertised surface is smaller than ours and always fully loaded.** Nine tools in its current README (eleven at our August read) against our 19 at roughly 4.8K tokens at session start. If you run both servers, you pay both — that is a real cost of the "run them together" recommendation on this page, and you should weigh it rather than take the recommendation on faith.

**Their measurement covers the session; ours covers one task in it.** We now have a benchmark with named fixtures — the [PR review context benchmark](/pr-context-benchmark.html), a median {{ site.data.pr_context_bench.median_savings_pct }}% input-token reduction over {{ site.data.pr_context_bench.pr_count }} merged pull requests in {{ site.data.pr_context_bench.repo_count }} open-source repositories nobody here maintains, re-runnable from the repo. It measures assembling code-review context, not a whole working session, so it does not answer the question Context Mode's numbers answer. For general use we quote {{ site.data.response_tokens.reduction_pct }}%, measured on {{ site.data.response_tokens.calls_weighted }} real tool calls from one machine against an estimated baseline — still our own instrumentation, not a benchmark, and it replaced an earlier aggregate we [disproved ourselves](/reduce-claude-code-token-usage.html#the-number-moved-on-5-september-2026-and-here-is-why).

**They are 200 times our size, and it is not only marketing.** A tool that reaches 20K stars in six months has found something people wanted. The "think in code" framing is a genuinely good idea that we do not have an equivalent of.

**Our security scanning has a ceiling, and it is stated on the [comparisons page](/comparisons.html) rather than only here.** The control-flow graph is line-based, not AST-based, and taint analysis is lexical/regex, not a real dataflow engine. Type-aware pruning cuts false positives; it does not turn this into a dataflow analyser. A full AST/dataflow rewrite is out of scope for now.

If you maintain Context Mode and something here is wrong, [open an issue](https://github.com/nikolai-vysotskyi/trace-mcp/issues) and we will fix it.

## FAQ

**Is Context Mode a competitor to trace-mcp?**
Mostly no. It compresses what tools return; we make questions about code cheap to ask. Different halves of the same bill, and they compose in one client.

**Does Context Mode build a code graph or symbol index?**
No. At commit `8a35367` its eight runtime dependencies contain no tree-sitter and no other parser, and none of its tools resolves a symbol, an import edge or a call edge.

**What does the 99.4% reduction number actually measure?**
Raw output bytes kept out of context, over 36 committed rows of ≥10 KB raw output, median of 5 runs on benchmark build 2.0.0-next.23 (2026-11-01). It is not a token measurement and not a task-success benchmark, and it does not claim to be.

**Is Context Mode open source?**
Source-available under the Elastic License 2.0, which GitHub reports as NOASSERTION. ELv2 forbids offering the software as a managed service. trace-mcp is MIT.

**Is its sandbox an OS-level sandbox?**
No — a scratch directory, a timeout and an environment denylist. Its README says outright that approving an execution tool means approving arbitrary code and that host-level sandboxing should stay on.

**Can I run both?**
Yes, and for a codebase-heavy agent that also drives browsers or CI, that is probably the right setup. Budget for both tool surfaces at session start.

## Next steps

- Learn how a persistent code graph reduces token costs on every turn: [Code graph MCP server](/code-graph-mcp.html).
- Full field: [how trace-mcp compares](/comparisons.html) against 20+ code-graph and memory MCP servers.
- The other head-to-heads: [vs Repomix](/vs/repomix.html) · [vs Serena](/vs/serena.html) · [vs codebase-memory-mcp](/vs/codebase-memory-mcp.html) · [vs codegraph](/vs/codegraph.html) · [vs CodeGraphContext](/vs/codegraphcontext.html) · [vs SocratiCode](/vs/socraticode.html) · [vs jCodeMunch](/vs/jcodemunch.html) · [vs TokenSave](/vs/tokensave.html) · [vs GitNexus](/vs/gitnexus.html) · [vs code-review-graph](/vs/code-review-graph.html) · [vs Narsil-MCP](/vs/narsil-mcp.html)
- [Cut Claude Code token usage](/reduce-claude-code-token-usage.html) — seven tactics, ordered by measured impact.
- [Get started](/#install) — no configuration required.
