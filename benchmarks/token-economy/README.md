# token-economy benchmark

Repeatable token-cost and token-economy contract harness for the TS and Rust
MCP servers. Full methodology, baseline tables, findings, thresholds, and
known gaps live in
[`docs/quality/token-economy-benchmark.md`](../../docs/quality/token-economy-benchmark.md).

## Layout

| Path | Purpose |
| --- | --- |
| `run.ts` | CLI: `run`, `check`, `compare`, `table` |
| `lib/` | tokenizer, stdio MCP client, isolated fixture arms, queries, normalization, TOON round-trip analysis, compare/check |
| `fixtures/sample-repo/` | committed 46-file fixture (copied to a temp dir per arm) |
| `baseline.json` | committed artifact (`token-economy-bench/v1`) |
| `thresholds.json` | regression tolerances, hard caps, structural assertions |

Tests: `tests/token-economy-harness.test.ts`,
`tests/token-economy-baseline.test.ts`.

## Commands

```sh
pnpm run build && (cd rust && cargo build -p trace-cli)

pnpm exec tsx benchmarks/token-economy/run.ts run \
  --out /tmp/token-economy.json --markdown /tmp/token-economy.md
pnpm exec tsx benchmarks/token-economy/run.ts check
pnpm exec tsx benchmarks/token-economy/run.ts compare \
  --before /tmp/before.json --after /tmp/after.json
pnpm exec tsx benchmarks/token-economy/run.ts table

pnpm exec vitest run tests/token-economy-harness.test.ts tests/token-economy-baseline.test.ts
```

Every run spawns the real stdio servers on an isolated copy of the fixture
with temp `HOME`/`TRACE_MCP_DATA_DIR`, `TRACE_MCP_NO_DAEMON=1`, stripped
inherited `TRACE_MCP_*` env, and the daemon port blocked via
`scripts/bench-local-only.mjs`. Do not run a developer daemon against the same
port while measuring; the harness still isolates each arm. See the doc before
changing `baseline.json` or `thresholds.json`: baseline values pinned in tests
and documentation must be updated together.
