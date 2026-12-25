<!-- Header images are generated — `node scripts/gen-readme-banner.mjs` re-renders
     them from docs/_data/counts.yml and docs/_data/pr_context_bench.json. Never
     retouch a PNG by hand: the numbers in it would stop tracking the data.
     PNG @2x rather than SVG because GitHub renders README images in an isolated
     context where an SVG's @font-face never loads and Space Grotesk falls back.
     The narrow cut is for phones: GitHub scales the 1200px banner into a ~390px
     column, which drops the tagline to 8px. Order matters — the first matching
     <source> wins, so the max-width pair has to stay above the theme source.
     The missing space in `(prefers-color-scheme:light)` on the narrow source is
     deliberate: GitHub's <themed-picture> substring-matches the spaced form and,
     for a reader who pinned Light in Appearance, rewrites that source's media to
     match every viewport — which would put the phone cut on a 750px desktop. -->

<p align="center">
  <picture>
    <source media="(max-width: 500px) and (prefers-color-scheme:light)" srcset="docs/images/readme/banner-narrow-light.png" />
    <source media="(max-width: 500px)" srcset="docs/images/readme/banner-narrow-dark.png" />
    <source media="(prefers-color-scheme: light)" srcset="docs/images/readme/banner-light.png" />
    <img src="docs/images/readme/banner-dark.png" width="750" alt="trace-mcp indexes what your agent keeps re-reading, and serves the answer instead. Context to review one pull request: 13,595 tokens without trace-mcp, 1,732 with it — 86.9% less, median over 60 merged PRs in 6 open-source repos that are not ours. 183 tools, 81 languages, 91 framework integrations, your code stays local, MIT." />
  </picture>
</p>

<!-- The three buttons carry their own background plate and sit flush against each
     other, so they continue the banner instead of floating on GitHub's canvas.
     Keep the anchors on one line: any whitespace between them paints a seam.
     There is no `width` attribute here on purpose. One `width` serves every
     viewport, so it can pin the desktop row (3 x 250 = 750, the banner's width)
     or let the phone cut fill the column, never both. The size therefore comes
     from srcset density instead: the 1600px desktop art declared `6.4x` lays out
     at exactly 250, and the 2000px phone art declared `4x` lays out at 500 —
     wider than any phone column, so `max-width: 100%` clamps it to the full
     width and the empty margin either side of the plate disappears.
     GitHub strips srcset from <img> while keeping it on <source> — measured on
     a live PR page — so the last <source> carries no media at all and always
     matches. That is what sizes the default dark view; the <img> is only ever
     reached by a renderer that drops <picture> entirely. -->
<p align="center"><a href="https://github.com/nikolai-vysotskyi/trace-mcp/releases/latest"><picture><source media="(max-width: 500px) and (prefers-color-scheme:light)" srcset="docs/images/readme/btn-macos-narrow-light.png 4x" /><source media="(max-width: 500px)" srcset="docs/images/readme/btn-macos-narrow-dark.png 4x" /><source media="(prefers-color-scheme: light)" srcset="docs/images/readme/btn-macos-light.png 6.4x" /><source srcset="docs/images/readme/btn-macos-dark.png 6.4x" /><img src="docs/images/readme/btn-macos-dark.png" alt="Download for macOS — Apple Silicon, Intel, .dmg" /></picture></a><a href="https://github.com/nikolai-vysotskyi/trace-mcp/releases/latest"><picture><source media="(max-width: 500px) and (prefers-color-scheme:light)" srcset="docs/images/readme/btn-windows-narrow-light.png 4x" /><source media="(max-width: 500px)" srcset="docs/images/readme/btn-windows-narrow-dark.png 4x" /><source media="(prefers-color-scheme: light)" srcset="docs/images/readme/btn-windows-light.png 6.4x" /><source srcset="docs/images/readme/btn-windows-dark.png 6.4x" /><img src="docs/images/readme/btn-windows-dark.png" alt="Download for Windows — .exe installer" /></picture></a><a href="https://www.npmjs.com/package/trace-mcp"><picture><source media="(max-width: 500px) and (prefers-color-scheme:light)" srcset="docs/images/readme/btn-npm-narrow-light.png 4x" /><source media="(max-width: 500px)" srcset="docs/images/readme/btn-npm-narrow-dark.png 4x" /><source media="(prefers-color-scheme: light)" srcset="docs/images/readme/btn-npm-light.png 6.4x" /><source srcset="docs/images/readme/btn-npm-dark.png 6.4x" /><img src="docs/images/readme/btn-npm-dark.png" alt="Install via npm — npm install -g trace-mcp" /></picture></a></p>

<p align="center">
  <sub><b>WORKS WITH</b> &nbsp;&middot;&nbsp; Claude Code &nbsp;&middot;&nbsp; Cursor &nbsp;&middot;&nbsp; Codex &nbsp;&middot;&nbsp; Windsurf &nbsp;&middot;&nbsp; Zed &nbsp;&middot;&nbsp; any MCP client</sub>
</p>

<!-- The banner carries this sentence as a picture; this line carries it as text,
     so search and screen readers get the same claim. Keep the two in sync, and keep
     both verbatim with the hero on trace-mcp.com and with docs/_config.yml —
     The boundary line under it is not a footnote: it travels with the claim wherever the claim goes, including the one
     declinable exception (TRA-979) — keep that clause verbatim with the hero too. -->
<p align="center">
  <strong>trace-mcp indexes what your agent keeps re-reading, and serves the answer instead.</strong><br />
  <strong>86.9% fewer input tokens</strong> to review a pull request &mdash; median over 60 merged pull requests in open-source repos we don't own.
</p>

<p align="center">
  <sub>We change configuration you could change yourself. We do not patch your client's binary, intercept its traffic, or rewrite its files. One declinable exception: the Max tier's <a href="https://trace-mcp.com/what-trace-init-installs.html#the-tweakcc-pairing-and-the-line-it-sits-next-to">tweakcc pairing</a> runs a third-party patcher for you.</sub>
</p>

<p align="center">
  <a href="https://github.com/nikolai-vysotskyi/trace-mcp/actions/workflows/ci.yml"><img src="https://github.com/nikolai-vysotskyi/trace-mcp/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI" /></a>
  <a href="https://www.npmjs.com/package/trace-mcp"><img src="https://img.shields.io/npm/v/trace-mcp" alt="npm version" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License" /></a>
</p>

```bash
npm install -g trace-mcp   # MCP server, no app
trace init                 # wire it into your agent, once per machine
trace add                  # index the repo you are in
```

**86.9% fewer input tokens** to review a pull request — median over 60 merged PRs in six repos that are not ours, 13,595 → 1,732 per pull request. [Method and reproduction →](https://trace-mcp.com/pr-context-benchmark.html)

<sub>Measured at trace-mcp 3.48.1 (`e5ae1038`) on 22 December 2026. What it set out to measure, the bar it had to clear and the verdict: [preregistration](https://trace-mcp.com/perf/prereg-pr-context/).</sub>

Cheaper is not the same as better, so the same 60 pull requests were reviewed twice and scored blind. The trace-mcp arm **understood the change in 67%** of them against **65%** for naive file loading, at **0.80** false positives per PR against **0.58**. [Quality half of the benchmark →](https://trace-mcp.com/perf/prereg-pr-quality/)

<sub>Quality arm measured 2026-09-07 on the earlier prompt set at build 3.23.2; not re-run against this run's repacked context — see the [scope note](https://trace-mcp.com/pr-context-benchmark.html#does-the-thinner-context-produce-a-worse-review).</sub>

<p align="center">
  <img src="docs/images/app-graph.webp" alt="trace-mcp app — GPU graph explorer visualizing symbol connections, light appearance" width="820" height="512" loading="lazy" />
  <br/>
  <sub>The <a href="#desktop-app">desktop app</a>: a GPU graph explorer over the same index the MCP server serves.</sub>
</p>

---

## Benchmarks — total tokens per task

Task classes — Nokia 3310 from scratch, an existing Laravel app's original two tasks, and two new one-file Laravel tasks (review-comment edit, pricing-bug fix) — with paired `WITHOUT trace-mcp` baselines, one model and one harness per arm. Figures are **total tokens** (input + cache + output + reasoning) as the provider reported them; the pack is the repo context sent to the model in one call — 16k tokens by default, or 8k with the smaller pack. Current numbers are the 26 December 2026 rerun on master `f3dc3e38f` (post-#2193); the earlier rc.10 data in `benchmarks/oneshot/results-rc10.json` is kept on the benchmarks page as reference. The full method, demos, per-run tables, samples and caveats are on the [benchmarks page](https://trace-mcp.com/benchmarks.html).

<table>
  <tr>
    <th align="center" width="50%">WITHOUT trace-mcp</th>
    <th align="center" width="50%">WITH trace-mcp</th>
  </tr>
  <tr>
    <td align="center"><a href="https://trace-mcp.com/demos/nokia/without-trace-mcp/"><img src="docs/images/bench-nokia-without.webp" alt="Nokia 3310 demo built without trace-mcp — a phone with LCD screen and keypad beside a Russian guide panel" width="420" /></a></td>
    <td align="center"><a href="https://trace-mcp.com/demos/nokia/with-trace-mcp-r6/"><img src="docs/images/bench-nokia-with.webp" alt="Nokia 3310 demo built with trace-mcp oneshot — dark page with a green Nokia 3310 heading, pixel Snake on a yellow LCD screen, full keypad and Змейка / SMS / Рингтон mode tabs" width="420" /></a></td>
  </tr>
  <tr>
    <td align="center"><strong>1,972,823</strong> total tokens &middot; 30 steps &middot; 1 file<br/><a href="https://trace-mcp.com/demos/nokia/without-trace-mcp/">Play the demo &rarr;</a></td>
    <td align="center"><strong>74,306.33</strong> mean tokens (median 75,314) &middot; 1 model call &middot; 3 files<br/><a href="https://trace-mcp.com/demos/nokia/with-trace-mcp-r6/">Play the median run &rarr;</a></td>
  </tr>
</table>

<sub><strong>Same model, same 198-byte task:</strong> <code>opencode-go/deepseek-v4.1-flash#low</code> for every arm. WITHOUT is the agentic rc.6 baseline (n=1); WITH is <code>trace-mcp oneshot</code> on master <code>f3dc3e38f</code> (post-#2193; n=3, mean 74,306.33, median 75,314) — <strong>96.23%</strong> fewer total tokens on the mean (96.18% median). <code>node --check</code> passes and all 3 runs pass the behavioural Playwright gate. Existing Laravel app (626 files, 16k pack): understand the code <strong>98,110 &rarr; 13,281.67</strong> (86.46% fewer) and edit + verify <strong>166,515 &rarr; 14,872.33</strong> (91.07% fewer). Two new one-file tasks: review-comment edit <strong>30,436 &rarr; 12,271.67</strong> (59.68% fewer) and pricing bug fix <strong>30,133 &rarr; 12,827.67</strong> (57.43% fewer). <a href="https://trace-mcp.com/benchmarks.html">More examples, per-run data and caveats</a>.</sub>

| Task | WITHOUT trace-mcp | Agentic rc.6 (pre-fix) | `trace-mcp oneshot` · f3dc3e38f | Saved vs WITHOUT |
|---|---:|---:|---:|---:|
| Nokia 3310 from scratch (oneshot n=3; baseline n=1) | 1,972,823 | 4,805,813 mean (n=2) | **74,306.33 mean**, median 75,314 | **96.23%** fresh / **97.35%** archived |
| Existing Laravel app (oneshot n=3 per task) | 132,312.5 mean | 164,954 mean | **14,077.00 mean** / **13,694.84** with the 8k pack | **89.36%** / **89.65%** |
| Existing Laravel app — review-comment edit (oneshot n=3; WITHOUT n=2) | 30,436 mean | — | **12,271.67 mean** (1 call vs 5 steps) | **59.68%** |
| Existing Laravel app — pricing bug fix (oneshot n=3; WITHOUT n=2) | 30,133 mean | — | **12,827.67 mean** (1 call vs 5 steps) | **57.43%** |
| Nokia 3310 — Zodchi-style prompt (rc.10, n=2; 0/2 succeeded; not re-run) | 2,510,047 | 2,254,640 (0 trace calls) | not reported — 0/2 succeeded | not reported |

At the 16k pack, "Existing Laravel app — understand the code" cost **13,281.67** tokens (**86.46%** saved; 3/3 pass, 10/11 each) and "Existing Laravel app — edit + verify" **14,872.33** (**91.07%** saved; 3/3 pass, 11/11 ×3). The 8k pack gave **7,563.00** (92.29% saved) and **19,826.67** (88.09% saved; median 14,506 after one 3-call run); all four task × pack combinations passed 3/3. The two new one-file tasks passed executable PHP gates 3/3 WITH vs 2/2 WITHOUT (PHPUnit not run: no `vendor/` and private Nova repos). The 26 Dec Nokia mean is **+16.48% above rc.10's 63,790.67** (all three runs now finish under the 600 s timeout; rc.10's median 51,311 was a thinner page), and is **96.23%** below the fresh baseline / **97.35%** below archived. The agentic **WITH-MCP rc.6** rows are pre-fix; a post-fix agent + MCP number is measured separately and not reported here. The Nokia 3310 — Zodchi-style prompt runs are **not reported — 0/2 succeeded** (both hit the upstream 300 s model timeout with 0 tokens, rc.10; not re-run in the Dec 26 rerun); the prior rc.8 mean there was 44,367 (n=2).

<p align="center">
  <img src="docs/images/benchmark-oneshot-tokens.svg" alt="Nokia 3310 from scratch, total tokens per run: WITHOUT trace-mcp 1,972,823; agentic rc.6 mean 4,805,813; trace-mcp oneshot mean 74,306.33 (median 75,314); Zodchi published 6.3 Astra low 11,013" width="820" />
  <br/>
  <sub>Figure 1 &mdash; Nokia 3310 from scratch, total tokens per run on a log scale. Rerun on master <code>f3dc3e38f</code> (post-#2193), 26 Dec 2026; earlier rc.10 data in <code>benchmarks/oneshot/results-rc10.json</code>; committed rc.6 baselines. Method and caveats: <a href="https://trace-mcp.com/benchmarks.html">benchmarks page</a>.</sub>
</p>

**How the runner did it.** `trace-mcp oneshot` on master `f3dc3e38f` (post-#2193) builds the deterministic task pack, makes **one** OpenAI-compatible completion, parses the JSON patch, then runs the existing `verify_patch` (isolated copy, syntax check, stale check, apply only on pass) — no agent loop. The build adds the quality bar and a 600 s model timeout; rc.10's pack selection is retained. The agentic rc.6 WITH-MCP arm had MCP connected but kept calling host tools after the pack (pre-fix): on the same Nokia task it spent 1.90M to 7.71M tokens (mean 4,805,813), **143.6% more** than the baseline; on the existing Laravel app it spent 149,846 to 180,062 (mean 164,954), **24.7% more** than its baseline. The runner saved **86.46%** on "understand the code" and **91.07%** on "edit + verify" at the 16k pack, plus **59.68%** / **57.43%** on the two new one-file tasks; on Nokia it saved **96.23%** (74,306.33 mean vs 1,972,823).

**Not a like-for-like win over Zodchi.** Zodchi publishes a **-91.6%** site mean and **-85.3%** on its 6.3 Astra low result (74,986 to 11,013), on GPT-6.x and Codex CLI, against a 55-128k baseline and a three-stub starting repo. Our percentage is higher on our own paired baselines, but our absolute totals are not uniformly lower (Nokia from scratch 67.8-79.8k, original Laravel app 7.3-19.8k, one-file tasks 12.2-12.8k against their 7,990-12,326 low figures). [Side-by-side and caveats](https://trace-mcp.com/benchmarks.html#comparison-with-zodchis-published-numbers).

**Method and limits.** Model `opencode-go/deepseek-v4.1-flash#low` for every arm; runner `trace-mcp` from master `f3dc3e38f` (post-#2193; reports 3.48.1 until the next release), earlier rc.10 reference `2e11e9c1e`; agentic rc.6 on OpenCode v2.6.7 (WITH-MCP rows pre-fix); rerun measured 26 December 2026. Quality gates differ by task: behavioural Playwright gate + static eval for Nokia, static eval for the original Laravel tasks, executable PHP checks for the two one-file tasks; no PHPUnit or database run. Samples are small (Nokia n=3; original Laravel n=3 per task × pack; one-file tasks n=3 WITH vs n=2 WITHOUT; rc.10 Zodchi-style prompt n=2 planned, 0/2 upstream timeouts; agentic n=2 Nokia / n=1 Laravel). [Full tables, per-run records and reproduction](https://trace-mcp.com/benchmarks.html).

### One-shot runner

```bash
trace-mcp oneshot --task "Add a discount-code field to checkout" --root . --json
```

One task pack, one model call, one `verify_patch`; one repair call if the returned patch JSON is invalid, and retries on verification failure with a compact error block (never the transcript). `--mode answer` does a single plain-text call and skips verification. Credentials come from `TRACE_MCP_ONESHOT_API_KEY`, falling back to `OPENCODE_API_KEY`; `--budget`, `--max-attempts`, `--model`, `--base-url`, `--effort`, `--files`, `--no-apply` and `--json` are available. It reads the project's **existing index** and does not auto-index — run `trace add` or `trace index .` first.

**It sends the task text and the packed code it selects to the configured model endpoint** (OpenCode Go by default) — a loopback endpoint stays local; for a remote endpoint, running `trace oneshot` is itself the request and it records a persisted consent grant for that provider/host automatically (`--no-consent-persist` skips the write, `TRACE_MCP_AI_CONSENT=1` applies to the current process only). Credentials can come from `--api-key-env` or `TRACE_MCP_ONESHOT_API_KEY` / `OPENCODE_API_KEY`; for `opencode.ai` it can read the locally active OpenCode credential read-only (`--no-auto-key` disables). See [Privacy](https://trace-mcp.com/privacy.html#one-shot-runner-and-other-outbound-model-calls) and the [runner reference](https://trace-mcp.com/configuration.html#headless-one-shot-runner-trace-oneshot). [Runner details and reproduction](https://trace-mcp.com/benchmarks.html#reproduction).

---

## The problem

AI agents pay repeatedly for work they have already done. Every turn, the agent re-reads the same files, re-traverses the same dependencies, and re-inflates the context window with structure it discovered five steps ago. That repeated work is most of what a long session costs in tokens and latency.

trace-mcp builds a framework-aware graph of your codebase **once**, then serves it through MCP so the agent reasons from a precomputed structure instead of brute-reading the repo. Ask *"what breaks if I change this model?"* — instead of 80 Grep calls and 190 file reads, the agent calls `get_change_impact` once and gets the blast radius across PHP, Vue, migrations, and DI. 91 framework integrations across 81 languages, 183 tools.

The binding constraint is **recomputation**, not model capability: token bills, latency, and hallucinations all grow with project size instead of with task complexity. trace-mcp closes the recomputation leak. The graph is built once, kept incrementally fresh, and served to every agent that asks — so the same work isn't paid for over and over.

- **Lower cost** — fewer tokens per successful answer, on average and at peak
- **Lower latency** — fewer sequential tool calls, fewer round-trips to the model
- **Higher accuracy** — less noise in context means fewer hallucinations and stronger first-response correctness
- **Production stability** — context growth tracks task complexity rather than repository size

We started with code intelligence, where the repetition is most expensive, and the same engine now indexes markdown knowledge vaults (Obsidian, Logseq, plain MD) as a peer domain. Wikilinks, tags, frontmatter, and embeds become graph edges and symbol metadata; `search`, `find_usages`, `get_change_impact`, and `apply_rename` work identically over both.

---

## What trace-mcp does for you

| You ask | trace-mcp answers | How |
|---|---|---|
| "What breaks if I change this model?" | Blast radius across languages + risk score + linked architectural decisions | `get_change_impact` — reverse dependency graph + decision memory |
| "Why was auth implemented this way?" | The actual decision record with reasoning and tradeoffs | `query_decisions` — searches the decision knowledge graph linked to code |
| "I'm starting a new task" | Optimal code subgraph + relevant past decisions + dead-end warnings | `plan_turn` — opening-move router with decision enrichment |
| "What did we discuss about GraphQL last month?" | Verbatim conversation fragments with file references | `search_sessions` — FTS5 search across all past session content |
| "Show me the request flow from URL to rendered page" | Route → Middleware → Controller → Service → View with prop mapping | `get_request_flow` — framework-aware edge traversal |
| "Find all untested code in this module" | Symbols classified as "unreached" or "imported but never called in tests" | `get_untested_symbols` — test-to-source mapping |
| "What's the impact of this API change on other services?" | Cross-subproject client calls with confidence scores | `get_subproject_impact` — topology graph traversal |
| "What notes link to this concept?" | Backlinks across the vault, with section + alias context | `find_usages` on a `note:<basename>` symbol |
| "What breaks if I rename this note?" | Every `[[wikilink]]` and `[text](path.md)` that references it | `get_change_impact` — wikilink-aware reverse graph |

**Four capabilities that are rare among adjacent tools:**

1. **Framework-aware edges** — trace-mcp understands that `Inertia::render('Users/Show')` connects PHP to Vue, that `@Injectable()` creates a DI dependency, that `$user->posts()` means a `posts` table from migrations. 91 framework integrations.

2. **Code-linked decision memory** — when you record "chose PostgreSQL for JSONB support", it's linked to `src/db/connection.ts::Pool#class`. When someone runs `get_change_impact` on that symbol, they see the decision. MemPalace stores decisions as text; trace-mcp ties them to the dependency graph.

3. **Cross-session intelligence** — past sessions are mined for decisions and indexed for search. When you start a new session, `get_wake_up` gives you orientation in ~300 tokens; `plan_turn` shows relevant past decisions for your task; `get_wake_up { scope: "resume" }` carries over structural context from previous sessions.

4. **Code and knowledge in one graph** — point trace-mcp at a markdown vault (Obsidian, Logseq, plain MD) and the same engine indexes it: each note becomes a `note:<basename>` symbol, headings become nested sections, `[[wikilinks]]` and `![[embeds]]` become graph edges, frontmatter and `#tags` ride on metadata. PageRank, Signal Fusion ranking, embeddings, and rename refactoring all apply unchanged. The agent does not learn a second tool: it is the same graph, holding both the codebase and the notes.

---

## Why agents keep re-reading

AI coding agents recompute the same work every turn — and they're **framework-blind** while doing it.

They re-read `UserController.php`, then re-read it again next turn. They don't know that `Inertia::render('Users/Show', $data)` connects a Laravel controller to `resources/js/Pages/Users/Show.vue`. They don't know that `$user->posts()` means the `posts` table defined three migrations ago. They can't trace a request from URL to rendered pixel — so they trace it again, and again, every session.

The result: 5–15× repeated reads of hot files in a single task, context windows used as scratch databases, and agents that get more expensive the bigger the project gets — instead of more capable.

## The solution

trace-mcp builds a **cross-language dependency graph** from your source code and exposes it through the [Model Context Protocol](https://modelcontextprotocol.io) — the plugin format Claude Code, Cursor, Windsurf and other AI coding agents speak. Any MCP-compatible agent gets framework-level understanding out of the box.

| Without trace-mcp | With trace-mcp |
|---|---|
| Agent reads 15 files to understand a feature | `get_task_context` — optimal code subgraph in one shot |
| Agent doesn't know which Vue page a controller renders | `routes_to → renders_component → uses_prop` edges |
| "What breaks if I change this model?" — agent guesses | `get_change_impact` traverses reverse dependencies across languages |
| Schema? Agent needs a running database | Migrations parsed — schema reconstructed from code |
| Prop mismatch between PHP and Vue? Discovered in production | Detected at index time — PHP data vs. `defineProps` |

---

<a id="desktop-app"></a>

## Desktop app

trace-mcp ships with an optional Electron desktop app (`packages/app`) that gives you a visual surface over the same index the MCP server uses. It manages multiple projects, wires up MCP clients, and provides a GPU-accelerated graph explorer — all without opening a terminal.

<p align="center">
  <img src="docs/images/app-projects.webp#gh-light-mode-only" alt="trace-mcp app — Workspace dashboard listing indexed projects with their file, symbol and coverage metrics" width="820" height="512" loading="lazy" />
  <img src="docs/images/app-dark-projects.webp#gh-dark-mode-only" alt="trace-mcp app — Workspace dashboard listing indexed projects with their file, symbol and coverage metrics, dark appearance" width="820" height="512" loading="lazy" />
</p>

**Projects & clients.** The menu window lists indexed projects with live status (`Ready` / indexing / error) and re-index / remove controls. The **MCP Clients** tab reflects the full **47-client registry**: it detects installed clients, offers one-click **Connect** / **Update** / **Disconnect** for the 40 automatic clients (global + project or global-only), writes Trae's project file (`.trae/mcp.json`) while showing manual steps for its global setup, and offers **Set up manually…** snippets for the remaining manual clients (JetBrains AI Assistant, Warp, Aider, OpenHands, Gemini CLI, Docker Agent). Automatic entries include enforcement level (Base / Standard / Max — CLAUDE.md only, + hooks, + tweakcc & agent-behavior rules; Max-tier features are Claude Code–specific). Orchestrator integrates through `ao connector`, so every new agent session it starts receives trace-mcp. Full matrix and per-client guides: [all 47 supported clients](https://trace-mcp.com/clients/).

<p align="center">
  <img src="docs/images/app-overview.webp#gh-light-mode-only" alt="trace-mcp app — project Overview with index status, file and symbol counts, and dependency coverage" width="820" height="512" loading="lazy" />
  <img src="docs/images/app-dark-overview.webp#gh-dark-mode-only" alt="trace-mcp app — project Overview with index status, file and symbol counts, and dependency coverage, dark appearance" width="820" height="512" loading="lazy" />
</p>

**Per-project overview.** Each project opens in its own tabbed window: **Overview** (files, symbols, edges, coverage, linked services, re-index), **Ask** (natural-language query over the index), and **Graph**. Overview also surfaces `Most Symbols` files, last-indexed timestamp, and the dependency coverage meter.

**GPU graph explorer.** The Graph tab renders the full dependency graph on the GPU via [cosmos.gl](https://cosmos.gl) — tens of thousands of nodes/edges at interactive frame rates. Filter by Files / Symbols, overlay detected communities, highlight groups, toggle labels/FPS, and step through graph depth. Good for getting a feel for coupling, hotspots, and how a codebase is actually shaped before you dive into tools.

<p align="center">
  <img src="docs/images/app-dark-graph.webp" alt="trace-mcp app — GPU graph explorer visualizing symbol connections, dark appearance" width="820" height="512" loading="lazy" />
</p>

**Install on macOS:** [**Download the .dmg**](https://trace-mcp.com/) — open it and drag trace-mcp to Applications. The button on the site picks Apple Silicon or Intel for you; if you would rather choose yourself, both builds are on the [Releases page](https://github.com/nikolai-vysotskyi/trace-mcp/releases/latest). The app is signed with a Developer ID and notarized by Apple, so it opens without a warning — if macOS ever does warn you about a trace-mcp build, that warning is real and the download should not be trusted.

**Install on Windows:** run `trace-mcp.Setup.<version>.exe` from [Releases](https://github.com/nikolai-vysotskyi/trace-mcp/releases/latest).

**In-app updater stuck on an old build?** App versions 3.10.0 and earlier on macOS/Windows can't update themselves — "Check for updates…" shows `Cannot set properties of undefined (setting 'autoDownload')` and does nothing, a bug fixed in 3.11.0 that the affected builds can't fetch their own way out of. Reinstall by hand: [download the .dmg](https://trace-mcp.com/) (macOS) or grab the latest `trace-mcp.Setup.<version>.exe` from [Releases](https://github.com/nikolai-vysotskyi/trace-mcp/releases/latest) (Windows) — or, if you have the CLI installed, run `trace-mcp install-app`.

The app talks to the same `trace-mcp` daemon (`http://127.0.0.1:3741`) that MCP clients use, so anything you index from the app is immediately available to Claude Code / Cursor / etc. Its **Settings → Engine** section shows the effective engine, where the choice came from (environment, `launcher.env`, or the Rust default), and Rust-binary status, and switches between Rust and the legacy Node.js engine. If you only want the MCP server and the CLI, you do not need the app at all — [`npm install -g trace-mcp`](#quick-start) is the whole install.

---

## How trace-mcp compares

trace-mcp combines **code graph navigation**, **cross-session memory**, and **real-time code understanding** in a single tool. Most adjacent projects solve one of these — trace-mcp unifies all three and is the only one with **framework-aware cross-language edges** (91 framework integrations) and **code-linked decision memory**.

- **vs. token-efficient exploration** (Repomix, jCodeMunch, cymbal) — trace-mcp adds framework edges, refactoring, security, and subprojects on top of symbol lookup.
- **vs. session-memory tools** (MemPalace, claude-mem, ConPort) — trace-mcp links decisions to specific symbols/files, so they surface automatically in impact analysis.
- **vs. RAG / doc-gen** (DeepContext, smart-coding-mcp) — trace-mcp answers "show me the execution path, deps, and tests," not "find code similar to this query."
- **vs. code-graph MCP servers** (Serena, Roam-Code) — trace-mcp has the broadest language coverage (81 languages) and is the only one with cross-language framework edges.

> Full side-by-side tables with GitHub stars, languages, and per-capability coverage: [trace-mcp vs. other code intelligence MCP servers](https://trace-mcp.com/comparisons.html).

> Head-to-head: [vs Repomix](https://trace-mcp.com/vs/repomix.html) · [vs Serena](https://trace-mcp.com/vs/serena.html) · [vs codegraph](https://trace-mcp.com/vs/codegraph.html) · [vs codebase-memory-mcp](https://trace-mcp.com/vs/codebase-memory-mcp.html) · [vs Claude Code context mode](https://trace-mcp.com/vs/context-mode.html) · [vs code-review-graph](https://trace-mcp.com/vs/code-review-graph.html) · [Repomix vs codegraph](https://trace-mcp.com/vs/repomix-vs-codegraph.html).

---

## Token reduction — what we measured

AI agents burn tokens recomputing what they already discovered last turn — re-reading files, re-traversing dependencies, re-inflating context. trace-mcp replaces that with **precision context**: only the symbols, edges, and signatures relevant to the query, served from a graph that was computed once.

**Start with the measurement that isn't ours.** Everything else in this section is trace-mcp measured on trace-mcp's own repository — the first table row against real responses, everything below it by trace-mcp's own synthetic estimators. The [PR review context benchmark](https://trace-mcp.com/pr-context-benchmark.html) is the exception: assembling review context for 60 merged pull requests across six open-source repositories — `hono`, `axios`, `express`, `requests`, `flask`, `got` — cost a median 1,732 input tokens against 13,595 for loading the diff plus every file it touches, **86.9% less**, counted with `gpt-tokenizer` rather than estimated. The base and head SHAs are pinned in `benchmarks/pr-context/dataset.json`, `npx tsx scripts/bench-pr-context.ts` re-runs it, and the 10 pull requests where the index did not pay off are published alongside the wins — 2 that cost more than reading the files outright, 2 that lost a changed-symbol body, and 6 that saved under half. On this run 174 of 176 non-wrapper changed-symbol bodies arrived (2 markdown headings missed); whole-file wrapper nodes are listed as pointers rather than bodies, and the quality arm was measured on the earlier prompt set and has not been re-run.

**What to expect — by workload:**

| Workload | Typical reduction |
|---|---|
| **Mixed real-world production** (measured tool responses vs. the file reads they replace) | **67.4% fewer tokens** |
| **Structured code-navigation tasks** (symbol lookup, impact analysis, type hierarchy, call graph) | up to 99% less redundant processing — *synthetic estimate* |
| **Targeted research / planning queries** (composite tasks that replace ~10 sequential operations) | up to ~40× on individual calls — *synthetic estimate* |
| Non-code workloads (raw text, unstructured data) | Out of scope today |

**The 67.4% is the honest number to plan against, and the reason it moved is not that the product got faster.** We used to print "~40–50% on average". That figure descended from a counter that scored each call *before the tool ran* — `RAW_COST_ESTIMATES[tool] × 0.15`, a constant with no variance — which we found and fixed ourselves in [#915](https://github.com/nikolai-vysotskyi/trace-mcp/pull/915). The honest replacements read 29.3%, then 21.1%, then 21.0% as coverage grew to **97.2%** of recorded calls. Then we found that three tools carrying 76% of the weight were each priced from **one sample**, and that four defensible ways of choosing those samples price the same build at 21.0%, 30.7%, 56.0% and 67.4%. So the sampling frame is now generated, frozen and committed *before* the run that uses it, with every claim about how it was built re-checked against the repository in CI ([preregistration](https://trace-mcp.com/perf/prereg-response-tokens/)). 67.4% is what the registered frame measures; **read the jump from 21% as a change of frame, not a change of product**. It weights real `o200k_base` counts of real responses by 18,329 recorded calls from one machine ([per-tool table](https://trace-mcp.com/perf/response-tokens/), generated into `docs/_data/response_tokens.json`). Three caveats travel with it: the baseline half — what a `Read`/`Grep` would have cost instead — is **still a hand-written estimate**; **four of the twenty-three tools with a baseline (25 measured) return more tokens than they replace**, and the old counter booked a saving for them anyway; and two more tools (`register_edit`, `reindex`) replace no file read at all, so they are now credited zero and counted as overhead — with them on the spend side the all-in figure is **66.5%**. The peaks below (up to 99% on individual structured calls) are a synthetic estimate, per-call, not per-session.

Measured at trace-mcp 3.31.0 (`76996eb9`) on 21 September 2026. Its [preregistration](https://trace-mcp.com/perf/prereg-response-tokens/) publishes it as the first **pass** of the 25% bar we declared before measuring — and says in the same breath that the pass came from registering a sampling frame, not from shipping a faster product. The prediction written before that run named an interval the result landed above; it was wrong and it stays on the page.

**Benchmark Lab — the same question, asked by the app.** The desktop app's Benchmark Lab tab runs a pinned battery of 8 recall fixtures over three arms and saves every run to `~/.trace/benchmark-runs`. Measured at trace-mcp 3.33.0 (`4e1ac4fd`) on 26 September 2026: the file-reading control spent 82,412 tokens over 13 calls (8/8 answered); the minimal arm answered 7 of 8 for 512 tokens (−99.4%); the standard arm answered 8 of 8 for 13,657 tokens (−83.4%). The minimal miss is a real measurement — raw `search_text` does not rank `src/indexer/pipeline.ts` in its top 10 — published rather than re-run until it passes. [Method, battery hash and re-run →](https://trace-mcp.com/perf/prereg-benchmark-lab/)

**Benchmark: trace-mcp's own codebase** (694 files, 3,831 symbols → 929 files, 5,197 symbols in v1.30):

```
Task                    Without trace-mcp    With trace-mcp    Reduction
───────────────────────────────────────────────────────────────────────────
Symbol lookup                42,518 tokens       1,162 tokens       97.3%
File exploration             27,486 tokens         855 tokens       96.9%
Search                       22,860 tokens       8,000 tokens       65.0%
Find usages                  11,430 tokens       1,720 tokens       85.0%
Context bundle               12,847 tokens       3,485 tokens       72.9%
Batch overhead               16,831 tokens       8,299 tokens       50.7%
Impact analysis              49,141 tokens       1,856 tokens       96.2%
Call graph                  178,345 tokens       9,285 tokens       94.8%
Type hierarchy               94,762 tokens         855 tokens       99.1%
Tests for                    22,590 tokens       1,150 tokens       94.9%
Composite task              223,721 tokens      14,245 tokens       93.6%
───────────────────────────────────────────────────────────────────────────
Total                       702,532 tokens      50,812 tokens       92.8%
```

Across 11 structured task categories, recomputation drops by **up to ~99% per call** when the agent reuses the graph instead of re-reading files. Read that as a *peak structured-task result on a well-supported TS/Vue codebase*, not a number you should expect on every project. In production, on mixed workloads, expect **67.4%** — the measured figure above, not this synthetic one. Less noise in context also means fewer hallucinations and better first-response accuracy — a quality benefit you don't see in token counts.

**Savings scale with project size** — argued, not measured. Without trace-mcp the agent reads more wrong files before finding the right one, while graph traversal stays O(relevant edges) rather than O(total files). We have no per-project-size measurement to put behind that, so this README no longer quotes one; the per-session token figure that used to sit here came from the same pre-#915 estimator as the "40–50%".

**Composite tasks deliver the biggest wins.** A single `get_task_context` call replaces a chain of ~10 sequential operations (search → get_symbol × 5 → Read × 3 → Grep × 2). That's **one round-trip instead of ten**, which is where most of the latency saving comes from.

### Run it yourself

```bash
npx trace-mcp benchmark .
```

Per-category token savings against your actual repo in ~5 minutes — no install, no signup, all local. It reads an *existing* index, so run `trace-mcp index .` first if the project isn't registered yet. Numbers above are from trace-mcp's own TypeScript/Vue codebase (929 files, 5,197 symbols) under structured benchmarks; production reduction on mixed workloads is lower (67.4% measured, see above), but the per-task patterns hold for any well-supported stack.

**This is a synthetic estimate**, not measured savings: the "without trace-mcp" side is computed from file sizes in the index, and the "with trace-mcp" side from per-scenario multipliers — not from actual tool calls. It shows the theoretical ceiling. To measure real savings from your own usage, run trace-mcp for a while, then:

```bash
trace-mcp analytics savings   # real sessions: reads vs. what trace-mcp would have cost
trace-mcp analytics optimize  # recommendations based on your actual usage
```

See [Session analytics & token savings tracking](https://trace-mcp.com/analytics.html) for details.

<details>
<summary>Methodology</summary>

Estimated using `benchmark_project` — it walks eleven task categories (symbol lookup, file exploration, text search, find usages, context bundle, batch overhead, impact analysis, call graph traversal, type hierarchy, tests-for, composite task context) over the indexed project. **No trace-mcp tool is invoked.** Every figure on both sides is a scenario-specific synthetic heuristic, and the heuristics differ per scenario. They draw on three kinds of input, mixed differently in each one:

- **Real values from the index** — file `byte_length`, symbol source and signature sizes. These carry the baseline for symbol lookup, file exploration, impact analysis and call graph traversal.
- **Assumed result shapes** for operations with no indexed equivalent — e.g. text search and find-usages baselines assume a fixed grep yield (matches × context lines × 80 chars), `get_tests_for` is assumed to answer in ~400 characters, and the batch-overhead scenario adds fixed per-call MCP framing / hint / metadata token constants.
- **A fixed fraction of the baseline**, between 0.05 and 0.45, where neither of the above applies.

Character counts are converted to tokens by an estimator calibrated against `cl100k_base` when `gpt-tokenizer` is installed, and by a fixed chars-per-token ratio of 4.0 otherwise. The result is an upper bound on the reduction, not a measurement of it — the same caveats are printed in the tool output and documented at the top of `src/analytics/benchmark.ts`.

Reproduce it yourself:
```
# Via CLI (no install)
npx trace-mcp benchmark /path/to/project

# Or via MCP tool
benchmark_project  # runs against the current project
```
</details>

---

## Key capabilities

- **Request flow tracing** — URL → Route → Middleware → Controller → Service, across backend frameworks
- **Component trees** — render hierarchy with props / emits / slots (Vue, React, Blade)
- **Schema from migrations** — no DB connection needed
- **Event chains** — Event → Listener → Job fan-out (Laravel, Django, NestJS, Celery, Socket.io)
- **Change impact analysis** — reverse dependency traversal across languages, enriched with linked architectural decisions
- **Graph-aware task context** — describe a dev task → get the optimal code subgraph (execution paths, tests, types) + relevant past decisions, adapted to bugfix/feature/refactor intent
- **Call graph & DI tree** — bidirectional call graphs with 4-tier resolution confidence, optional LSP enrichment for compiler-grade accuracy, NestJS dependency injection
- **ORM model context** — relationships, schema, metadata for 7 ORMs
- **Dead code & test gap detection** — find untested exports/symbols (with "unreached" vs "imported_not_called" classification), dead code, per-symbol test reach in impact analysis
- **Security scanning** — OWASP Top-10 pattern scanning and taint analysis (source→sink data flow). Exportable MCP-server security context for [skill-scan](https://github.com/kkdub/skill-scan)
- **Semantic search, offline by default** — bundled ONNX embeddings work out of the box, no API keys; switch to Ollama/OpenAI for LLM-powered summarisation
- **[Decision memory](#decision-memory)** — mine sessions for decisions, link them to symbols/files, auto-surface in impact analysis
- **[Multi-service subprojects](#subprojects)** — link graphs across services via API contracts; cross-service impact + service-scoped decisions
- **[CI/PR change impact reports](#cipr-change-impact-reports)** — automated blast radius, risk scoring, test-gap detection, architecture violations on every PR
- **[One-shot runner](https://trace-mcp.com/configuration.html#headless-one-shot-runner-trace-oneshot)** — `trace-mcp oneshot --task "…"` builds one deterministic task pack from an existing index, makes one model call and runs `verify_patch`; it sends the task text and packed code to the configured endpoint (consent-gated unless local) — [measured token cost](https://trace-mcp.com/benchmarks.html)

### Supported stack

**Languages:** PHP, TypeScript, JavaScript, Python, Go, Java, Kotlin, Ruby, Rust, C, C++, C#, Swift, Objective-C, Objective-C++, Dart, Scala, Groovy, Elixir, Erlang, Haskell, Gleam, Bash, Lua, Perl, GDScript, R, Julia, Nix, SQL, PL/SQL, HCL/Terraform, Protocol Buffers, GraphQL, Prisma, Vue SFC, HTML, CSS/SCSS/SASS/LESS, XML/XUL/XSD, YAML, JSON, TOML, Assembly, Fortran, AutoHotkey, Verse, AL, Blade, EJS, Zig, OCaml, Clojure, F#, Elm, CUDA, COBOL, Verilog/SystemVerilog, GLSL, Meson, Vim Script, Common Lisp, Emacs Lisp, Dockerfile, Makefile, CMake, INI, Svelte, Astro, Markdown, MATLAB, Lean 4, FORM, Magma, Wolfram/Mathematica, Ada, Apex, D, Nim, Pascal, PowerShell, Solidity, Tcl

**Frameworks:** Laravel (+ Livewire, Nova, Filament, Pennant), Django (+ DRF), FastAPI, Flask, Express, NestJS, Fastify, Hono, Next.js, Nuxt, Rails, Spring, tRPC

**ORMs:** Eloquent, Prisma, TypeORM, Drizzle, Sequelize, Mongoose, SQLAlchemy

**Frontend:** Vue, React, React Native, Blade, Inertia, shadcn/ui, Nuxt UI, MUI, Ant Design, Headless UI

**Other:** GraphQL, Socket.io, Celery, Zustand, Pydantic, Zod, n8n, React Query/SWR, Playwright/Cypress/Jest/Vitest/Mocha

**Knowledge vaults:** Obsidian, Logseq, plain markdown — `[[wikilinks]]`, `![[embeds]]`, `[text](path.md)`, frontmatter (YAML), `#tags`, ATX headings. Each note becomes a `note:<basename>` symbol with sections nested inside; wikilinks resolve to `references` / `embeds` edges between notes. Mix vault and code in one project — point `root` at a directory that contains both and run a single `find_usages` across them.

> Full details: [Supported frameworks](https://trace-mcp.com/supported-frameworks.html) · [All tools](https://trace-mcp.com/tools-reference.html)

---

## Works with your agent

`trace init` wires trace-mcp into your MCP client, and the optional desktop app detects and configures them with one click. Client guides:

| Client | Setup | Guide |
|---|---|---|
| Claude Code | plugin marketplace `claude plugin marketplace add nikolai-vysotskyi/trace-mcp` then `claude plugin install trace-mcp@trace-mcp`, or `trace init` | [Claude Code guide](https://trace-mcp.com/clients/claude-code.html) |
| Codex CLI | plugin marketplace `codex plugin marketplace add nikolai-vysotskyi/trace-mcp` then `codex plugin add trace-mcp@trace-mcp`, or `trace init` | [Codex guide](https://trace-mcp.com/clients/codex.html) |
| OpenCode | `trace init` — auto-registers the MCP server and native guard hooks | [OpenCode guide](https://trace-mcp.com/clients/opencode.html) |
| Orchestrator (AO) | `ao connector` | [Orchestrator guide](https://trace-mcp.com/clients/orchestrator.html) |

Also detected and wired by `trace init` or the desktop app — **47 supported MCP clients in total**, with 40 auto-wired (27 global + project, 13 global-only) and 7 requiring a manual step:

- **Global + project (27):** Claude Code, Claw Code, Cursor, Windsurf, Continue, Junie, Codex, AMP, Factory Droid, Zed, OpenCode, Qwen Code, Kiro, Auggie, Devin CLI, OMP, Pi, Roo Code, Amazon Q Developer CLI, MiMo Code, Grok CLI, Mistral Vibe, Crush, Mastra Code, Open Interpreter, Codewhale, Autohand Code.
- **Global only (13):** Claude Desktop, Hermes Agent, Cline, KiloCode, Antigravity, MiniMax Code, Kimi Code CLI, Orchestrator, GitHub Copilot CLI, Command Code, Goose, Muse Code, Memcode.
- **Manual (7):** Trae (project `.trae/mcp.json` is auto-wired; global setup is manual), JetBrains AI Assistant, Warp, Aider, OpenHands, Gemini CLI, Docker Agent.

Any other MCP-capable harness works by pointing it at `trace-mcp serve` over stdio or HTTP. Per-client guides, exact config paths, formats and setup steps for all 47 clients: **[all supported MCP clients](https://trace-mcp.com/clients/)** · [Supported MCP clients](https://trace-mcp.com/configuration.html#supported-mcp-clients) · [client guides](https://trace-mcp.com/clients/claude-code.html).

---

## Quick start

**See your waste first — 5 minutes, no setup, no signup:**

```bash
npx trace-mcp benchmark .
```

Reads your **existing project index** (`trace add` / `trace index .` first if the project isn't registered yet) and runs 11 structured task benchmarks (symbol lookup, impact analysis, call graph, type hierarchy, …), printing estimated per-task token cost — without trace vs. with. You'll see exactly where your agent recomputes work it could reuse. It is a synthetic estimate computed from your index, not a record of real tool calls (see the Methodology block under “Token reduction” above); for measured savings from your own sessions use `trace-mcp analytics savings`.

**Then wire it into your AI agent:**

```bash
npm install -g trace-mcp
trace init        # one-time global setup (MCP clients, hooks, CLAUDE.md)
trace add         # register current project for indexing
```

- `init` — configures your MCP client (Claude Code, Cursor, Windsurf, Claude Desktop, …), installs the guard hook, adds routing rules to `~/.claude/CLAUDE.md`.
- `add` — detects frameworks, creates the per-project index, registers the project. Re-run in every project you want trace to understand.

**Engine — Rust by default.** The stable launcher (`~/.trace/bin/trace`) runs the Rust engine for MCP server invocations. The TypeScript/Node engine is still the fallback when no usable Rust binary is present, and remains an explicit opt-in: set `TRACE_MCP_ENGINE=ts` (or `TRACE_MCP_NO_RUST=1`) in the environment, write `TRACE_MCP_ENGINE="ts"` to `~/.trace/launcher.env`, or choose **Node.js** under **Settings → Engine** in the desktop app. Non-server CLI subcommands (`trace init`, `trace index`, `trace upgrade`, `trace oneshot`, …) still run through Node `dist/cli.js`; the launcher's full routing list is in [Configuration — Engine selection](docs/configuration.md#engine-selection).

*(The npm package is still called `trace-mcp` — only the command it installs is shortened. `trace-mcp init`, `trace-mcp add`, and every other `trace-mcp …` invocation keep working.)*

All state lives in `~/.trace/` (with automatic fallback from `~/.trace-mcp/`) — your project directory stays clean unless you opt into `.traceignore` or `.trace/.config.json`.

**Using Claude Code or Codex CLI?** After `npm install -g trace-mcp`, skip `trace init`'s client-wiring step and install the plugin directly instead — no `git clone` needed either way:

```bash
# Claude Code
claude plugin marketplace add nikolai-vysotskyi/trace-mcp
claude plugin install trace-mcp@trace-mcp

# Codex CLI
codex plugin marketplace add nikolai-vysotskyi/trace-mcp
codex plugin add trace-mcp@trace-mcp
```

Both register the `trace-mcp` MCP server plus the Bash guard hook in one step. Details: [`.claude-plugin/README.md`](.claude-plugin/README.md) · [`.codex-plugin/README.md`](.codex-plugin/README.md).

Then in your MCP client:

```
> get_project_map to see what frameworks are detected
> get_task_context("fix the login bug") to get full execution context for a task
> get_change_impact on app/Models/User.php to see what depends on it
```

**Indexing a markdown vault (Obsidian / Logseq / plain MD).** Point `trace add` at the vault root — `.md`/`.mdx`/`.markdown` are picked up by default. Each note becomes a `note:<basename>` symbol, headings nest as sections, `[[wikilinks]]` and `![[embeds]]` resolve to graph edges, frontmatter `aliases:` make alternate names resolvable, and `#tags` aggregate so every note carrying `#sgr` is one `find_usages` away.

```
> find_usages on note:my-concept     // backlinks across the vault
> find_usages on tag:sgr             // every note tagged #sgr
> get_change_impact on note:legacy   // what breaks if I rename or delete it
> search "schema-guided reasoning"   // PageRank + embeddings over the vault
```

> Prefer a GUI? The [desktop app](#desktop-app) handles install, indexing, MCP-client wiring, and re-indexing without touching a terminal.

**Going further:** [adding more projects / upgrading / manual setup](https://trace-mcp.com/configuration.html#cli) · [stdio vs HTTP setup (per-repo or team)](https://trace-mcp.com/configuration.html#stdio-vs-http--choosing-your-setup) · [semantic search (local ONNX)](https://trace-mcp.com/configuration.html#ai-configuration) · [indexing & file watcher](https://trace-mcp.com/configuration.html#how-config-works) · [`.traceignore`](https://trace-mcp.com/configuration.html#traceignore).

---

## Migration from trace-mcp to trace

**The project is still `trace-mcp`. The command is now `trace`.** The rename lives at exactly that boundary and nowhere else — the npm package, this repo, the domain, and the registry entry all keep the `trace-mcp` name. The reason is ergonomics, the same shape as `rg` for ripgrep or `kubectl` for kubernetes — not token savings: the measured saving from the shorter MCP tool prefix is real but small, 66–366 tokens per turn depending on tokenizer and preset, 0.74–1.23% of a tool list that already costs 8k–45k tokens.

**The npm package name does not change.** It is still `trace-mcp`, and it always will be — `trace` on npm is an unrelated package by another author. Install with `npm install -g trace-mcp` or `npx -y trace-mcp@latest`.

What does change, and what stays:

- **Command name** — `trace <cmd>` is the new spelling. `trace-mcp <cmd>` stays as an alias **permanently** — on macOS, `/usr/bin/trace` is Apple's own `trace(1)`, so keep using `trace-mcp` in scripts, CI, or any PATH you don't control yourself.
- **MCP client entries** — `trace init` and `trace upgrade` rename an existing `mcpServers["trace-mcp"]` entry to `mcpServers["trace"]` and point it at the new command. Nothing is deleted; an entry left as `trace-mcp` keeps working, it just costs more tokens.
- **State directory** — `~/.trace/`, falling back to `~/.trace-mcp/` when the old one exists and the new one does not. Indexes are not rebuilt.
- **Project config** — `.trace.json` is read first, `.trace-mcp.json` after it. Existing files keep working where they are.
- **Plugin and registry identifiers** — unchanged: `@nikolai-vysotskyi/trace-mcp` for the Claude Code plugin, `io.github.nikolai-vysotskyi/trace-mcp` in the MCP registry.

**One thing `init` can't do for you.** The MCP tool prefix moves too — `mcp__trace-mcp__search` becomes `mcp__trace__search`. `init` migrates the `mcpServers` entry it owns, but not text you wrote yourself: Claude Code permission allowlists, hook matchers, or your own `mcp__trace-mcp__*` mentions in `CLAUDE.md`/`AGENTS.md` prose. If a hook stops matching or an allowlisted tool starts re-prompting after upgrading, grep your own config for `mcp__trace-mcp__` and replace it with `mcp__trace__`. Everything else above happens automatically the next time you run `trace init` or `trace upgrade` — details: [Configuration](https://trace-mcp.com/configuration.html#renaming-trace-mcp--trace-what-init-can-and-cant-reach).

---

## Local-first by design

trace-mcp runs entirely on your machine. Nothing about your source code is uploaded, and there is no account to create.

- **Indexing happens locally.** The MCP server is a Node process you run yourself — stdio or `http://127.0.0.1:3741`.
- **Index lives in `~/.trace/`** (falling back to `~/.trace-mcp/` if that's what you already have), never inside your project and never uploaded. Your repo directory stays clean unless you opt into `.traceignore` or `.trace/.config.json`.
- **Semantic search is offline by default** — bundled ONNX embeddings, no API keys, no outbound calls. Switch to Ollama (local) or OpenAI (opt-in) via config.
- **Outbound model calls are opt-in and consent-gated** — `trace oneshot` sends your task text plus the packed code it selects to the model endpoint you configure; running it for a remote endpoint records a consent grant for that provider/host automatically (suppress with `--no-consent-persist`), while every other remote path still needs `trace-mcp consent grant <provider>` (or `TRACE_MCP_AI_CONSENT=1`) first. Ask and LLM summarisation use a provider you supply. Details: [Privacy](https://trace-mcp.com/privacy.html#one-shot-runner-and-other-outbound-model-calls).
- **No telemetry about your code, queries, or usage.** The only thing that ever leaves your machine is described below and on the [privacy page](https://trace-mcp.com/privacy.html) — nothing else is phoned home.
- **What your AI client sees is governed by your AI client.** trace-mcp returns graph results over MCP; how Claude Code / Cursor / Codex / Windsurf forward them to a model is up to that client's privacy model.
- **The daemon enforces a loopback HTTP boundary and a per-install token.** `serve-http` accepts only loopback `Host` values (`127.0.0.1`, `localhost`, `[::1]`), rejects foreign and `null` browser `Origin`s, and sends no wildcard CORS headers; the desktop app talks to it from its own `trace-app://app` origin. State-changing `/api/*` calls require the random token generated at `<data-dir>/daemon-token` (mode `0600`). A non-loopback `--host` is refused unless you pass `--allow-remote`, and that disables the loopback `Host` check — front the port with your own authentication — see [Configuration](https://trace-mcp.com/configuration.html#http-daemon--one-warm-index-shared-across-many-projects). Settings over HTTP mask `ai.api_key` and reject changes to command-bearing keys (`lsp.servers`, `scip.indexers`, `verify.checks`).
- **To wipe everything**, delete `~/.trace/` (or `~/.trace-mcp/` on an install that hasn't migrated yet) — that directory is the whole footprint.

### Usage telemetry

trace-mcp sends at most one anonymous ping per day, per install, so we can count active installs: version, OS, MCP client, and aggregate counts. No code, no paths, no IP address, and no per-install identifier beyond a UUID generated locally on your machine. It is suppressed in CI, and its GA4 credentials ship as plaintext in the published bundle so you can verify where the ping goes.

Turn it off with `TRACE_MCP_TELEMETRY=off`, or with `"telemetry": { "usage_ping": false }` in `~/.trace/.config.json`.

The complete field list, both opt-outs and how to delete local state are on the [privacy page](https://trace-mcp.com/privacy.html). Source: [`src/telemetry/usage-ping.ts`](src/telemetry/usage-ping.ts).

For security-sensitive environments, review [SECURITY.md](SECURITY.md) before use.

---

## Getting the most out of trace-mcp

trace-mcp works on three levels to make AI agents use its tools instead of raw file reading:

### Level 1: Automatic (works out of the box)

The MCP server provides **instructions** and **tool descriptions** with routing hints that tell AI agents when to prefer trace-mcp over native Read/Grep/Glob. This works with any MCP-compatible client — no configuration needed.

### Level 2: CLAUDE.md (recommended)

`trace-mcp init` adds a Code Navigation Policy block to `~/.claude/CLAUDE.md` (or your project's `CLAUDE.md`) that tells the agent which trace-mcp tool to prefer over Read/Grep/Glob for each kind of task. If you skipped init, see [System prompt routing](https://trace-mcp.com/tweakcc.html) for the full block and how to tune enforcement.

### Level 3: Hook enforcement (Claude Code only)

For hard enforcement, `trace-mcp init` installs a **PreToolUse guard hook** that blocks Read/Grep/Glob on source files and redirects the agent to trace-mcp tools (non-code files, Read-before-Edit, and safe Bash commands pass through). Manage manually with `trace-mcp setup-hooks --global` / `--uninstall`. Details: [System prompt routing](https://trace-mcp.com/tweakcc.html).

### Level 4: Max tier — system prompt rewrites + agent behavior rules

Picking **Max** during `trace-mcp init` (the default) layers on two more amplifiers:

- **tweakcc system-prompt rewrites** patch Claude Code's core tool descriptions so the model internalizes "use trace-mcp search" instead of "use Grep" from the start. Claude Code only.
- **`agent_behavior: "strict"`** ships a compact set of discipline rules via MCP instructions — no flattery, disagree on wrong premises, never fabricate, goal-driven execution, 2-strike session hygiene, no drive-by refactors. Cross-client (Claude Code, Cursor, Codex, Windsurf) and auto-updates on `npm upgrade trace-mcp` without re-running `init`.

This is the setup for making the same discipline rules apply to every teammate's agent without asking anyone to configure it. Tune or disable via `tools.agent_behavior` in `~/.trace/.config.json` — see [Tool exposure & agent behavior](https://trace-mcp.com/configuration.html#tool-exposure--agent-behavior).

---

<a id="decision-memory"></a>

## Decision memory

Decisions, tradeoffs, and discoveries from AI-agent conversations usually vanish when the session ends. trace-mcp captures them and **links each decision to the code it's about** — so when someone later runs `get_change_impact` on `src/db/connection.ts::Pool#class`, the "we chose PostgreSQL for JSONB" decision surfaces automatically.

- **Mine** — `mine_sessions` scans Claude Code / Claw Code JSONL logs and extracts decisions via pattern matching (0 LLM calls). Types: architecture, tech choice, bug root cause, tradeoff, convention.
- **Link** — each decision attaches to a symbol or file; supports service-scoped decisions for subprojects.
- **Surface** — decisions auto-enrich `get_change_impact`, `plan_turn`, and `get_wake_up`. Temporal validity (`valid_from`/`valid_until`) makes "what was true on 2025-01-15?" queries possible.
- **Search** — `query_decisions` (FTS5 + filters) for decisions; `search_sessions` for raw conversation content across all past sessions.

```bash
trace memory mine                           # extract decisions from sessions
trace memory search "GraphQL migration"     # search past conversations
trace memory timeline --file src/auth.ts    # decision history for a file
```

> Full tool list, CLI, temporal validity, service scoping: [Decision memory](https://trace-mcp.com/decision-memory.html).

---

<a id="subprojects"></a>

## Subprojects

A **subproject** is any repo in your project's ecosystem — microservice, frontend, shared lib, CLI tool. trace **links dependency graphs across subprojects**: if service A calls an endpoint in service B, changing the endpoint in B shows up as a breaking change for A.

Discovery is automatic. On each index, trace detects subprojects (Docker Compose, flat/grouped workspaces, monolith fallback), parses API contracts (OpenAPI, GraphQL SDL, Protobuf/gRPC), scans code for HTTP client calls (fetch, axios, `Http::`, `requests`, `http.Get`, gRPC stubs, GraphQL ops), and links the calls to known endpoints.

```bash
cd ~/projects/my-app && trace add
# → auto-detects user-service (openapi.yaml) and order-service
# → links order-service → user-service via /api/users/{id}

trace subproject impact --endpoint=/api/users
# → [order-service] src/services/user-client.ts:42 (axios, confidence: 85%)
```

External subprojects can be added manually with `trace subproject add --repo=... --project=...`. MCP tools: `get_subproject_graph`, `get_subproject_impact`, `get_subproject_clients`, `subproject_add_repo`, `subproject_sync`.

> Full CLI, detection modes, MCP-tool reference, topology config: [Configuration — topology & subprojects](https://trace-mcp.com/configuration.html#topology--subprojects).

---

<a id="cipr-change-impact-reports"></a>

## CI/PR change impact reports

`trace ci-report --base main --head HEAD` produces a markdown or JSON report per pull request: **summary, blast radius** (depth-2 reverse dep traversal), **test coverage gaps** (per-symbol `hasTestReach`), **risk analysis** (30% complexity + 25% churn + 25% coupling + 20% blast radius), **architecture violations** (auto-detects clean / hexagonal presets), and **new dead exports**.

Use `--fail-on high` to block merges on high-risk changes. See [`.github/workflows/ci.yml`](.github/workflows/ci.yml) for a ready-to-use GitHub Action that runs `build → test → impact-report` and posts a sticky PR comment on every push.

---

## Pilot program — for teams running LLM in production

If you're shipping AI features in production — internal copilots, customer-facing assistants, RAG over a code or knowledge base — and you're hitting cost, latency, or quality ceilings, we'll run a focused pilot with you.

**Format:** 2–4 weeks. Minimal integration. One or two real production use cases — not a demo.

**What we measure (before / after):**

- Tokens per successful answer
- First-response accuracy (% of queries resolved without retry)
- Retries and fallback calls
- End-to-end latency
- User success rate on a fixed evaluation set

**What you get:** a clear, before/after report on whether context optimization moves the metrics that matter for your stack — and a path to scale usage with confidence instead of throttling it on cost.

The target is a system that stays predictable as usage grows, not a one-off cost cut: teams usually want to reach reliable production first and expand their LLM footprint after.

**Get in touch:** open an issue at [github.com/nikolai-vysotskyi/trace-mcp/issues](https://github.com/nikolai-vysotskyi/trace-mcp/issues) tagged `pilot`, or reach out to [@nikolai-vysotskyi](https://github.com/nikolai-vysotskyi).

---

## How it works

```
Source files (PHP, TS, Vue, Python, Go, Java, Kotlin, Ruby, HTML, CSS, Blade)
    │
    ▼
┌──────────────────────────────────────────┐
│  Pass 1 — Per-file extraction            │
│  tree-sitter → symbols                   │
│  integration plugins → routes,           │
│    components, migrations, events,       │
│    models, schemas, variants, tests      │
└────────────────────┬─────────────────────┘
                     │
                     ▼
┌──────────────────────────────────────────┐
│  Pass 2 — Cross-file resolution          │
│  PSR-4 · ES modules · Python modules    │
│  Vue components · Inertia bridge         │
│  Blade inheritance · ORM relations       │
│  → unified directed edge graph           │
└────────────────────┬─────────────────────┘
                     │
                     ▼
┌──────────────────────────────────────────┐
│  Pass 3 — LSP enrichment (opt-in)       │
│  tsserver · pyright · gopls ·           │
│  rust-analyzer → compiler-grade         │
│  call resolution, 4-tier confidence     │
└────────────────────┬─────────────────────┘
                     │
                     ▼
┌──────────────────────────────────────────┐
│  SQLite (WAL mode) + FTS5               │
│  nodes · edges · symbols · routes       │
│  + embeddings (local ONNX by default)   │
│  + optional: LLM summaries              │
└────────────────────┬─────────────────────┘
                     │
                     ▼
┌──────────────────────────────────────────┐
│  Decision Memory (decisions.db)         │
│  decisions · session chunks · FTS5      │
│  temporal validity · code linkage       │
│  auto-mined from session logs           │
└────────────────────┬─────────────────────┘
                     │
                     ▼
          MCP server (stdio or HTTP/SSE)
          183 tools · 10 resources
```

**Incremental by default** — files are content-hashed; unchanged files are skipped on re-index.

**Plugin architecture** — language plugins (symbol extraction) and integration plugins (semantic edges) are loaded based on project detection, organized into categories: framework, ORM, view, API, validation, state, realtime, testing, tooling.

> Details: [Architecture & plugin system — how indexing works](https://trace-mcp.com/architecture.html)

---

## Documentation

Full docs live at **[trace-mcp.com](https://trace-mcp.com/)** (same content as `docs/` in this repo).

| Document | Description |
|---|---|
| [Supported frameworks](https://trace-mcp.com/supported-frameworks.html) | Complete list of languages, frameworks, ORMs, UI libraries, and what each extracts |
| [Tools reference](https://trace-mcp.com/tools-reference.html) | All 183 MCP tools with descriptions and usage examples |
| [Migrating from 1.x](https://trace-mcp.com/tools-reference.html#migrating-from-1x--retired-tools) | The seven tools retired in 2.0 (`get_dead_exports`, `get_session_resume`, …) and the call that replaces each |
| [Configuration](https://trace-mcp.com/configuration.html) | Config options, AI setup, environment variables, security settings |
| [Architecture](https://trace-mcp.com/architecture.html) | How indexing works, plugin system, project structure, tech stack |
| [Decision memory](https://trace-mcp.com/decision-memory.html) | Decision knowledge graph, session mining, cross-session search, wake-up context |
| [Analytics](https://trace-mcp.com/analytics.html) | Session analytics, token savings tracking, optimization reports, benchmarks |
| [Quality gates](https://trace-mcp.com/quality-gates.html) | Complexity, security and coupling thresholds, and how `quality_gates.rules` overrides the CLI defaults |
| [TOON savings](https://trace-mcp.com/toon-savings.html) | Measured token savings of the TOON output format on real tool calls |
| [Telemetry](https://trace-mcp.com/telemetry.html) | OpenTelemetry-compatible spans for every AI provider call and MCP tool call |
| [System prompt routing](https://trace-mcp.com/tweakcc.html) | Optional tweakcc integration for maximum tool routing enforcement |
| [Comparisons](https://trace-mcp.com/comparisons.html) | Full side-by-side tables vs. other code intelligence / memory / RAG tools |
| [Development](https://trace-mcp.com/development.html) | Building, testing, contributing, adding new plugins |
| [Design system](DESIGN.md) | The desktop app's macOS 26 design system — tokens, type, geometry, materials, primitives, accessibility floors |

---

## Supported by

<a href="https://assetfeed.com/search">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/sponsors/assetfeed-dark.svg" />
    <img src="docs/images/sponsors/assetfeed-light.svg" alt="AssetFeed" height="56" />
  </picture>
</a>

Built by the team behind [AssetFeed](https://assetfeed.com/search).

---

## Star History

<a href="https://www.star-history.com/#nikolai-vysotskyi/trace-mcp&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=nikolai-vysotskyi/trace-mcp&type=Date&theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=nikolai-vysotskyi/trace-mcp&type=Date" />
    <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=nikolai-vysotskyi/trace-mcp&type=Date" />
  </picture>
</a>

---

## Project health

<p align="center">
  <a href="https://github.com/nikolai-vysotskyi/trace-mcp/actions/workflows/codeql.yml"><img src="https://github.com/nikolai-vysotskyi/trace-mcp/actions/workflows/codeql.yml/badge.svg" alt="CodeQL" /></a>
  <a href="https://github.com/nikolai-vysotskyi/trace-mcp/actions/workflows/semgrep.yml"><img src="https://github.com/nikolai-vysotskyi/trace-mcp/actions/workflows/semgrep.yml/badge.svg" alt="Semgrep" /></a>
  <a href="https://securityscorecards.dev/viewer/?uri=github.com/nikolai-vysotskyi/trace-mcp"><img src="https://api.securityscorecards.dev/projects/github.com/nikolai-vysotskyi/trace-mcp/badge" alt="OpenSSF Scorecard" /></a>
  <a href="https://github.com/nikolai-vysotskyi/trace-mcp/security"><img src="https://img.shields.io/badge/security-policy-blue" alt="Security policy" /></a>
  <a href="https://github.com/nikolai-vysotskyi/trace-mcp/security/dependabot"><img src="https://img.shields.io/badge/Dependabot-enabled-success" alt="Dependabot enabled" /></a>
  <a href="https://glama.ai/mcp/servers/nikolai-vysotskyi/trace-mcp"><img src="https://glama.ai/mcp/servers/nikolai-vysotskyi/trace-mcp/badges/score.svg" alt="Glama score" /></a>
  <img src="https://img.shields.io/node/v/trace-mcp" alt="Node.js version" />
</p>

---

## License

[MIT](LICENSE)

---

Built by [Nikolai Vysotskyi](https://github.com/nikolai-vysotskyi)
