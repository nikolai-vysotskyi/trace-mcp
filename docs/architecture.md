---
title: "Architecture — indexing pipeline, storage, and MCP server internals"
description: "How trace-mcp indexes a codebase into a queryable graph: tree-sitter parsing, SQLite + FTS5 storage, optional LSP enrichment, and the MCP server on top."
category: concepts
updated: 2026-12-25
---

# Architecture

<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@type": "TechArticle",
  "headline": {{ page.title | jsonify }},
  "description": {{ page.description | jsonify }},
  "url": "https://trace-mcp.com/architecture.html",
  "datePublished": "2026-04-05",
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
    "@id": "https://trace-mcp.com/architecture.html"
  }
}
</script>
## Indexing pipeline

This page describes how the index is built. What it exposes once built is the
[tools reference](tools-reference.md); which languages reach which depth of the
pipeline below is the [language capability matrix](language-matrix.md). For how
persistent graph indexing reduces AI coding agent token costs, see
[how a code graph MCP server works](/code-graph-mcp.html).

trace-mcp uses a two-pass indexing pipeline:

```
Source files (PHP, TS, Vue, Python, Go, Java, Kotlin, Ruby, HTML, CSS, Blade)
    │
    ▼
┌──────────────────────────────────────────┐
│  Pass 1 — Per-file extraction            │
│  Language plugins (tree-sitter) →        │
│    symbols (functions, classes, etc.)     │
│  Integration plugins →                   │
│    routes, components, migrations,       │
│    events, models, schemas, variants     │
└────────────────────┬─────────────────────┘
                     │
                     ▼
┌──────────────────────────────────────────┐
│  Pass 2 — Cross-file resolution          │
│  Module resolvers:                       │
│    PSR-4 · ES modules · Python modules  │
│  Integration plugins resolveEdges():     │
│    Vue component references              │
│    Inertia render → page mapping         │
│    Blade template inheritance            │
│    ORM relationship resolution           │
│    Route → controller binding            │
│  → unified directed edge graph           │
└────────────────────┬─────────────────────┘
                     │
                     ▼
┌──────────────────────────────────────────┐
│  Per-project SQLite (WAL mode) + FTS5   │
│  nodes · edges · symbols · routes       │
│  + optional: embeddings · summaries     │
└────────────────────┬─────────────────────┘
                     │
                     ▼
┌──────────────────────────────────────────┐
│  Subprojects (auto, post-index)         │
│  Topology DB (~/.trace/topology.db)     │
│  Auto-detect services per project       │
│  Contracts · Endpoints · Client calls   │
│  Cross-service impact edges             │
└──────────────────────────────────────────┘
```

**Incremental by default** — files are content-hashed; unchanged files are skipped on re-index.

When AI is enabled, a background pipeline runs after indexing to generate summaries and embeddings for key symbols.

### Storage

All state is centralized in `~/.trace/`, and what goes in it is set by
[configuration](configuration.md#how-config-works):

```
~/.trace/
  .config.json              # global config + per-project settings
  registry.json             # project registry (all added projects)
  topology.db               # cross-service topology + subproject graph
  analytics.db              # session analytics (cross-project)
  activity.db               # tool-call history behind the Activity tab (7-day retention)
  savings.json              # cumulative token savings tracker
  launcher.env              # control plane pointers (Node runtime, cli.js path, engine selection)
  bin/
    trace                   # stable launcher shim invoked by MCP clients
    trace-mcp -> trace      # legacy compatibility symlink
  index/
    my-app-a1b2c3d4e5f6.db  # per-project SQLite databases
    api-server-b2c3d4e5.db
```

### Control plane and entrypoint architecture

trace-mcp maintains a deliberate separation between the client control plane and interactive shell execution:

1. **Control plane launcher shim (`~/.trace/bin/trace`)**:
   MCP clients (Claude Desktop, Cursor, Claude Code) and the desktop application configure their MCP connection to target `~/.trace/bin/trace serve`. This stable shim resolves the active engine and entrypoint through `~/.trace/launcher.env`: **Rust is the default** — server invocations (`serve`, `serve-http`, preset forms, no arguments) exec the Rust engine when the resolved engine is `rust` (or its `auto` alias) and a usable binary exists, and fall back to Node `dist/cli.js` otherwise. The legacy TypeScript/Node engine remains an explicit opt-in via `TRACE_MCP_ENGINE=ts` / `TRACE_MCP_NO_RUST=1` or the desktop app's **Settings → Engine**; non-server CLI subcommands still exec Node `dist/cli.js`. When a global update lands (via `npm install -g`, `pnpm dlx`, or desktop app release), `scripts/postinstall-control-plane.mjs` updates `launcher.env` so that all connected MCP clients immediately run the updated release without modifying individual client configuration files. See [Configuration — Engine selection](configuration.md#engine-selection) for the precedence and full routing list.

2. **Shell `$PATH` CLI (`trace` / `trace-mcp`)**:
   Developers in interactive shells invoke `trace-mcp` (or `trace`) resolved via `$PATH`. In multi-runtime environments (such as Laravel Herd, nvm, fnm, or Homebrew), global npm binaries reside in specific version prefixes (e.g. `.../Herd/config/nvm/versions/node/v22.22.2/bin/trace-mcp`). If `~/.trace/bin` is not placed early in `$PATH`, shell commands can run an older CLI binary even while the background daemon and MCP clients run a newer release.

3. **Version drift detection**:
   `trace-mcp doctor` and `trace-mcp daemon status` compare the running CLI's version against the live daemon (`GET /health`) and `launcher.env`. If a version mismatch is detected, they report actionable remedies:
   - When the CLI is older than the daemon: updating the global npm package (`npm i -g trace-mcp@latest`) or invoking via `~/.trace/bin/trace`.
   - When the CLI is newer than the daemon: restarting the daemon (`trace-mcp daemon restart`).

Each project gets its own SQLite database, named `<project-basename>-<sha256-hash-of-path>.db`. The project registry tracks which projects are registered, their root paths, and last index time. Nothing is stored in the project directory itself. For how background memory usage, cache limits, and daemon footprint are bounded across SQLite databases, see [daemon memory](daemon-memory.md). All databases stay local to your machine; for storage boundaries and telemetry policies, see [privacy](privacy.md).

The **topology database** (`topology.db`) is shared across all projects. It stores:
- **Subprojects** (= services) — bound to projects, auto-detected or manually added
- **API contracts** — parsed OpenAPI, GraphQL SDL, Protobuf specs
- **Endpoints** — normalized API endpoints extracted from contracts
- **Client calls** — HTTP/gRPC/GraphQL calls discovered in code
- **Cross-subproject edges** — links between client calls and endpoints

Each subproject is bound to a project via `project_root`. A project can have multiple subprojects (frontend, backend, etc.), and the same subproject can belong to multiple projects.

The **decision memory database** (`decisions.db`) is also shared across all projects. It stores:
- **Decisions** — architectural decisions, tech choices, bug root causes, preferences, etc., each with temporal validity (`valid_from`/`valid_until`) and optional code linkage (`symbol_id`, `file_path`, `service_name`)
- **Session chunks** — chunked conversation content from AI session logs, FTS5-indexed for cross-session search
- **Mined sessions tracker** — prevents re-processing already-mined session files

The **activity database** (`activity.db`) records every MCP tool call the daemon
serves, keyed by project root: timestamp, tool, params summary, result count and
tokens, latency, error flag, session id. It answers one question — *what has been
happening in this project* — which is why it is on disk rather than in the
`SessionJournal`: a journal belongs to one MCP session and dies with it, so the
Activity tab read `0 calls` in every window while agents were actively working
(TRA-1071). Entries are batched (128 rows or 2 s) and pruned to 7 days, which is
what lets the tab offer a 24h window honestly. The API reports `recording_since`
so the UI can say when recording started instead of presenting a young install's
empty 24h window as a confident zero.

Decisions are auto-enriched into code intelligence tool responses (`get_change_impact`, `plan_turn`, `get_wake_up`) via the enrichment layer in `src/memory/enrichment.ts`.

---

## Plugin system

Plugins are the core extensibility mechanism. There are two types:

### Language plugins

Located in `src/indexer/plugins/language/`. Each plugin handles symbol extraction for one language using tree-sitter. Depth varies by plugin — see the [language capability matrix](language-matrix.md) for which ones resolve import, call and type edges, and [supported frameworks](supported-frameworks.md) for the integration layer on top.

Registered plugins: PHP, TypeScript/JavaScript, Vue, Python, Go, Java, Kotlin, Ruby, HTML, CSS.

### Integration plugins

Located in `src/indexer/plugins/integration/`, organized by category:

| Category | Plugins | What they do |
|---|---|---|
| `framework/` | Laravel, Django, Rails, Spring, NestJS, Express, FastAPI, Flask, Hono, Fastify, Nuxt, Next.js | Route, controller, middleware extraction |
| `orm/` | Prisma, TypeORM, Sequelize, Mongoose, SQLAlchemy, Drizzle | Model, relationship, migration extraction |
| `view/` | React, Vue, React Native, Blade, Inertia, shadcn, MUI, Ant Design, Headless UI, Nuxt UI | Component tree, prop, render analysis |
| `api/` | GraphQL, tRPC, DRF | Schema, endpoint, resolver extraction |
| `validation/` | Zod, Pydantic | Schema definition extraction |
| `state/` | Zustand | Store, action, selector extraction |
| `realtime/` | Socket.io | Event handler, namespace extraction |
| `testing/` | Testing | Test suite, fixture, coverage analysis |
| `tooling/` | Celery, n8n, data-fetching | Task, workflow, query hook extraction |

### Plugin interface

Every integration plugin implements `FrameworkPlugin`:

```typescript
interface FrameworkPlugin {
  manifest: PluginManifest;           // name, version, priority, dependencies
  detect(ctx: ProjectContext): boolean; // returns true if framework detected
  registerSchema(): NodeTypes & EdgeTypes; // declares symbol/edge types
  extractNodes?(filePath, content, language): FileParseResult; // extract symbols
  resolveEdges?(ctx: ResolveContext): RawEdge[]; // resolve inter-symbol edges
}
```

Detection runs once on startup. Only plugins whose `detect()` returns `true` participate in indexing.

Plugins are loaded in topological order (respecting dependencies) and by priority (lower = earlier).

---

## Module resolution

Three module resolvers handle cross-file imports:

| Resolver | Languages | What it resolves |
|---|---|---|
| **ES modules** | TypeScript, JavaScript, Vue | `import` / `require` with tsconfig paths, barrel exports |
| **PSR-4** | PHP | Namespace-based autoloading per `composer.json` |
| **Python modules** | Python | Relative/absolute imports, `__init__.py` packages |

---

## Scoring & ranking

`src/scoring/` contains algorithms for ranking search results and context assembly:

- **BM25** — full-text relevance via FTS5
- **PageRank** — symbol importance based on the dependency graph
- **Hybrid scoring** — combines BM25 + graph signals
- **Structured assembly** — assembles context within a token budget, maximizing coverage

Alongside the code graph, trace-mcp keeps a second store of *why* the code is
shaped this way — see [decision memory](decision-memory.md). Writing a new
plugin for either pass is covered in [development](development.md#adding-a-new-language-plugin).

---

## Tech stack

| Component | Technology |
|---|---|
| Parsing | [tree-sitter](https://tree-sitter.github.io/) (PHP, TS, Python, Go, Java, Kotlin, Ruby, HTML, CSS), [@vue/compiler-sfc](https://github.com/vuejs/core) |
| Database | [better-sqlite3](https://github.com/WiseLibs/better-sqlite3) — WAL mode, FTS5, vector storage |
| Module resolution | [oxc-resolver](https://github.com/nicolo-ribaudo/oxc-resolver) (ESM/CJS), PSR-4, Python modules |
| AI | Ollama / OpenAI — embeddings, summarization, reranking, inference caching |
| Validation | [Zod](https://zod.dev) — config + input validation |
| Error handling | [neverthrow](https://github.com/supermacro/neverthrow) — Rust-style `Result<T, E>` |
| Logging | [pino](https://getpino.io/) — structured JSON logging |
| MCP | [@modelcontextprotocol/sdk](https://github.com/modelcontextprotocol/typescript-sdk) |
| Build | tsup · vitest · TypeScript 5.7 |

---

## Project structure

```
src/
├── ai/                     # Embeddings, reranker, summarization, vector store, inference caching
├── db/                     # SQLite schema, store, FTS5
├── subproject/             # Subproject layer (subprojects = services, bound to projects)
│   ├── manager.ts          #   Add/remove/sync subprojects, auto-discover projects, cross-subproject impact
│   └── scanner.ts          #   HTTP/gRPC/GraphQL client call scanner
├── topology/               # Cross-service topology layer
│   ├── topology-db.ts      #   Topology + subproject SQLite store (subprojects bound to projects via project_root)
│   ├── contract-parser.ts  #   OpenAPI, GraphQL SDL, Protobuf parsers
│   └── service-detector.ts #   Subproject discovery (Docker Compose, flat/grouped workspace, monolith fallback)
├── indexer/
│   ├── plugins/
│   │   ├── language/       # {{ site.data.counts.languages }} languages — PHP, TS, Vue, Python, Go, Java, Kotlin, Ruby, Rust,
│   │   │                   #   C/C++/C#, Swift, Dart, Scala, Zig, OCaml, Clojure, F#, Elm,
│   │   │                   #   CUDA, COBOL, Verilog, GLSL, Svelte, MATLAB, Lean, Wolfram, …
│   │   └── integration/    # 85 plugins organized by category:
│   │       ├── framework/  #   Laravel, Django, Rails, Spring, NestJS, Express, FastAPI,
│   │       │               #   Flask, Hono, Fastify, Nuxt, Next.js
│   │       ├── orm/        #   Prisma, TypeORM, Sequelize, Mongoose, SQLAlchemy, Drizzle
│   │       ├── view/       #   React, Vue, React Native, Blade, Inertia, shadcn, MUI,
│   │       │               #   Ant Design, Headless UI, Nuxt UI
│   │       ├── api/        #   GraphQL, tRPC, DRF
│   │       ├── validation/ #   Zod, Pydantic
│   │       ├── state/      #   Zustand
│   │       ├── realtime/   #   Socket.io
│   │       ├── testing/    #   Playwright, Cypress, Jest, Vitest, Mocha
│   │       └── tooling/    #   Celery, n8n, data-fetching
│   ├── resolvers/          # PSR-4, ES module, Python module resolution
│   ├── pipeline.ts         # Two-pass indexing engine
│   ├── watcher.ts          # File change watcher
│   └── monorepo.ts         # Monorepo workspace detection
├── memory/                 # Decision memory (cross-session knowledge graph)
│   ├── decision-store.ts   #   SQLite store: decisions + session chunks + FTS5
│   ├── conversation-miner.ts # Pattern-based decision extraction from JSONL logs
│   ├── session-indexer.ts  #   Chunked session content indexer for search
│   ├── wake-up.ts          #   L0/L1/L2 wake-up context assembler
│   ├── enrichment.ts       #   Decision injection into code intelligence results
│   └── index.ts            #   Barrel export
├── analytics/              # Session analytics engine
│   ├── log-parser.ts       #   JSONL parser (Claude Code + Claw Code)
│   ├── analytics-store.ts  #   SQLite storage for parsed sessions
│   ├── sync.ts             #   Incremental session log sync
│   ├── session-analytics.ts #  Analytics query facade
│   ├── rules.ts            #   8 optimization rules (repeated reads, bash-grep, etc.)
│   ├── real-savings.ts     #   Real savings analysis (Read vs get_symbol)
│   ├── benchmark.ts        #   Synthetic benchmark (5 scenarios)
│   ├── tech-detector.ts    #   Manifest parser + coverage assessment
│   └── known-packages.ts   #   Catalog of ~200 known packages
├── tools/                  # {{ site.data.counts.tools }} MCP tool implementations
├── scoring/                # PageRank, BM25, hybrid scoring, structured assembly
├── plugin-api/             # Plugin registry, loader, executor, test harness
├── init/                   # Setup & detection (Claude Code, Claw Code, Cursor, Windsurf, Continue)
├── utils/                  # Env parser, hasher, security, source reader, token counter
├── server.ts               # MCP server factory
├── config.ts               # Cosmiconfig + Zod validation
├── errors.ts               # Error types (neverthrow)
├── logger.ts               # Pino logger setup
├── cli.ts                  # Commander CLI (serve, serve-http, index, subproject, analytics)
├── cli-analytics.ts        # Analytics CLI subcommands (sync, report, optimize, benchmark, coverage, savings, trends)
└── cli-subproject.ts       # Subproject CLI subcommands (add --project, list --project, etc.)
```
