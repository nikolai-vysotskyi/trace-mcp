# Rust parse PoC — measured summary

Generated: 2026-12-22T13:47:58.955Z
Corpus: 300 files, 2041927 bytes, digest 652024c08dd65aac173d5d59a94551645552ecca6f266b8d2daf37bd21b9075f
Files: 300, symbols: 1548, parse-error files: 3
DB size after checkpoint: 676.0 KiB

| Metric | Cold index (median, min, max) |
|---|---|
| Internal total | 121.24 (min 118.81, max 137.48) ms |
| Internal process | 123.26 (min 120.86, max 139.90) ms |
| External wall | 126.21 (min 123.88, max 493.05) ms |
| Parse | 77.18 (min 76.08, max 82.43) ms |
| Extract | 10.98 (min 10.90, max 11.50) ms |
| Persist (SQLite+FTS triggers) | 14.81 (min 14.42, max 15.69) ms |
| Commit | 0.81 (min 0.77, max 0.90) ms |
| Peak RSS | 12.39 MB (min 12.38, max 12.61) |

Incremental 1-file (src/indexer/plugins/integration/framework/laravel/migrations.ts, 6836 bytes): total 1.76 (min 1.69, max 1.82) ms; external wall 5.58 (min 5.36, max 6.06) ms; peak RSS 6.44 MB (min 6.39, max 6.48)

No-op incremental: total 0.441 ms, changed=false

Sync 0 changes: total 9.29 (min 9.10, max 10.35) ms; scan read 4.32 (min 4.08, max 5.15) ms; scan hash 0.69 (min 0.69, max 0.70) ms
Sync 1 change: total 11.88 (min 11.32, max 11.90) ms; external wall 16.15 (min 15.53, max 16.26) ms; parse 0.47 (min 0.46, max 0.50) ms; persist 0.78 (min 0.67, max 0.79) ms

Full src/**/*.ts (1115 files): total 638.27 (min 636.51, max 639.84) ms; parse 434.39 (min 429.93, max 436.75) ms; persist 74.94 (min 72.85, max 75.27) ms; peak RSS 15.61 MB (min 15.50, max 15.75); DB 3048.0 KiB; symbols 7532

Full measurements: /Users/nikolai/.ao/data/worktrees/trace-mcp/trace-mcp-28/experiments/rust-parse-poc/results/measurements.json
