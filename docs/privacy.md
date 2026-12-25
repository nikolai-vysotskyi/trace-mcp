---
layout: default
title: "Privacy — what trace-mcp sends, and how to turn it off"
description: "Everything trace-mcp sends off your machine: one anonymous daily ping, its complete field list, both opt-outs, and how to delete the local state it keeps."
category: concepts
updated: 2026-12-25
---

# Privacy

<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@type": "TechArticle",
  "headline": {{ page.title | jsonify }},
  "description": {{ page.description | jsonify }},
  "url": "https://trace-mcp.com/privacy.html",
  "datePublished": "2026-09-06",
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
    "@id": "https://trace-mcp.com/privacy.html"
  }
}
</script>

trace-mcp runs entirely on your machine. Indexing is local, the index lives in `~/.trace/`, and semantic search uses bundled ONNX embeddings with no API keys and no outbound calls. There is no account and no server of ours in the path — see [Architecture](architecture.md) for what runs where.

Exactly one thing leaves your machine on its own: an anonymous daily ping that counts active installs. This page is the complete description of it.

---

## The daily ping

At most one per day, per install. Sent from `src/telemetry/usage-ping.ts` at server startup, over [GA4's Measurement Protocol](https://developers.google.com/analytics/devguides/collection/protocol/ga4) — a single HTTP POST, not a custom backend or an SDK.

### Everything it sends

- A random install id — a UUID generated locally, stored in `~/.trace/telemetry-state.json`. This is the only per-install identifier.
- The trace-mcp version, and the version the previous ping came from.
- Whether this run is a first install, an upgrade, a downgrade, or another day on the same version.
- Node major version and OS platform (`darwin`, `linux`, `win32`).
- The country your machine's timezone belongs to — `DE`, not a city and not an IP.
- The name of the MCP client that connected (`claude-code`, `cursor`), and the model it mostly drove (`claude-opus-5-5`).
- How many repositories you have indexed — the number, never their names or paths.
- Your machine's class: CPU architecture, core count, RAM in whole gigabytes, OS kernel version.
- The tool preset the session ran with (`minimal`, `dev`, `full`, …) and how many tools it advertised — the count, never which ones.
- Two aggregate counters since the previous ping: how many tool calls you made and the estimated tokens they saved. These are the same totals `trace-mcp analytics savings` prints locally.
- Two counters for background-daemon reliability: how many times the daemon started, and how many of those starts followed a run that died without shutting down. Counts only — no exit codes, no timestamps, no reasons, and nothing about what was running.

### What it never sends

No IP address — `ip_override` is deliberately left unset, so Google derives nothing about your network from the request. No device fingerprint, no demographics, no account, email, hostname or username. No repository name, no file path, no query content, and no code. No per-tool or per-project breakdown.

It is also suppressed entirely when `CI` is set, so build jobs never count as installs.

### Its credentials are public by design

The GA4 measurement id and its write-only `api_secret` are compiled into the published bundle as plaintext, so anyone can read exactly where the ping goes and verify this page against the wire. The trade is deliberate and its consequence is stated in [SECURITY.md](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/SECURITY.md#telemetry-credentials--public-by-design): the counts are unauthenticated and therefore inflatable.

---

## Turning it off

Either one disables the ping completely:

```bash
# Environment variable — also accepts 0 and false.
export TRACE_MCP_TELEMETRY=off
```

```jsonc
// ~/.trace/.config.json
{
  "telemetry": { "usage_ping": false }
}
```

**`telemetry.usage_ping` is not `telemetry.enabled`.** The `enabled` key next to it switches on a *local* latency database in `~/.trace/telemetry.db` that never leaves your machine, and `telemetry.observability.*` exports spans to a collector *you* configure — see [MCP tracing](telemetry.md). Neither of those has anything to do with the ping. Every key is listed in the [config index](config-index.md).

The first time trace-mcp runs, it prints one line to stderr naming the ping and both opt-outs, then records that it has done so and never prints it again.

## Deleting local state

`~/.trace/` is the whole footprint — index, telemetry state file, savings totals, logs. Deleting it removes everything trace-mcp has stored about you, including the install id, which means a later ping counts as a new install rather than as you.

```bash
rm -rf ~/.trace          # or ~/.trace-mcp on an install that hasn't migrated
```

To remove a single project's index instead, use `trace-mcp remove <path>` — details in [Configuration](configuration.md).

## Your AI client is a separate question

trace-mcp returns graph results over MCP. What your client (Claude Code, Cursor, Codex, Windsurf) then forwards to a model, and under whose privacy policy, is governed by that client, not by us.

Outbound calls to a remote LLM provider — used by a few optional features — require explicit consent first: `trace-mcp consent grant <provider>`. Nothing calls a remote provider without it — except `trace-mcp oneshot`, where running the command for a remote endpoint is itself the request: it records a persisted consent grant for that provider/host automatically (suppress the write with `--no-consent-persist`) and says so once on stderr in human mode. The SSRF guard still applies, and every other tool keeps the consent gate unchanged. See [One-shot runner and other outbound model calls](#one-shot-runner-and-other-outbound-model-calls) for what `trace oneshot` sends and how to revoke consent.

## One-shot runner and other outbound model calls

`trace oneshot` is an opt-in command, but when you run it, it is the feature that sends project content off the machine by design: it builds a deterministic task pack from your **existing** project index (it does not index for you — run `trace add` or `trace index .` first), then sends **the task text and the task pack** — selected file contents and symbols, as JSON — to an OpenAI-compatible chat-completions endpoint. The default endpoint is `https://opencode.ai/inference/go/openai/v1`.

- **What is sent:** the task prompt, the task pack (the file content/snippets the pack selected within its token budget), and on a retry after a failed verification a compact feedback block. The request carries `User-Agent: trace-mcp/<version>`; OpenCode Go endpoints also receive a stable per-run `x-opencode-session` header, overridable with `TRACE_MCP_ONESHOT_SESSION_ID`. The API key is sent only to that endpoint and is never printed or logged. Only pack-selected code leaves the machine — your index database, other paths, tool-call history and savings totals do not.
- **Local endpoints stay local.** A loopback or private-network `--base-url` is treated as local and needs no consent; the SSRF guard still rejects metadata/always-blocked addresses.
- **Consent and revocation.** Running `trace oneshot` for a remote endpoint is itself the request: when no consent is recorded yet, it automatically records a persisted grant for that provider/host in `$TRACE_MCP_HOME/consent.json` and prints one short notice to stderr in human mode only (never in `--json` stdout). Pass `--no-consent-persist` to proceed without writing the grant, or set `TRACE_MCP_AI_CONSENT=1` for the current process only. The provider label is the hostname (`opencode.ai` for the default endpoint, `openai` for `api.openai.com`, …). Revoke with `trace-mcp consent revoke <provider>`; `trace-mcp consent list` shows what is granted. Other tools keep the shared gate and refuse until `trace-mcp consent grant <provider>` or `TRACE_MCP_AI_CONSENT=1`.
- **Credentials:** an explicit `--api-key-env <NAME>` reads only that variable; otherwise `TRACE_MCP_ONESHOT_API_KEY`, then `OPENCODE_API_KEY`. When neither is set and the endpoint host is `opencode.ai`, oneshot tries read-only discovery of the locally active OpenCode credential from the OpenCode SQLite DB (never written, token never printed, logged or stored); `--no-auto-key` disables discovery. Nothing is sent without a key.

The same consent gate covers the other optional outbound paths — a remote OpenAI provider you configure for Ask or LLM summarisation; Ollama is local and needs no consent — and nothing else in trace-mcp calls a remote model. `trace oneshot` can run fully locally with `TRACE_MCP_NO_DAEMON=1` and a loopback model server; see [Configuration](configuration.md#headless-one-shot-runner-trace-oneshot).

