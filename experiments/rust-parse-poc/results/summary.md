# Rust parse PoC — measured summary

Generated: 2026-12-22T14:00:23.564Z
Corpus: 300 files, 2041927 bytes, digest 652024c08dd65aac173d5d59a94551645552ecca6f266b8d2daf37bd21b9075f
Files: 300, symbols: 1548, parse-error files: 3
DB size after checkpoint: 676.0 KiB

| Metric | Cold index (median, min, max) |
|---|---|
| Internal total | 137.58 (min 131.12, max 152.18) ms |
| Internal process | 139.58 (min 133.12, max 154.39) ms |
| External wall | 143.30 (min 136.19, max 158.12) ms |
| Parse | 84.23 (min 82.63, max 93.16) ms |
| Extract | 11.47 (min 11.35, max 12.65) ms |
| Persist (SQLite+FTS triggers) | 17.52 (min 16.88, max 20.83) ms |
| Commit | 0.92 (min 0.85, max 1.06) ms |
| Peak RSS | 12.17 MB (min 11.84, max 12.22) |

Incremental 1-file (src/indexer/plugins/integration/framework/laravel/migrations.ts, 6836 bytes): total 2.03 (min 1.77, max 2.16) ms; external wall 6.45 (min 6.05, max 7.12) ms; peak RSS 6.52 MB (min 6.44, max 6.55)

No-op incremental: total 0.655 ms, changed=false

Sync 0 changes: total 10.57 (min 10.10, max 10.59) ms; scan read 4.87 (min 4.69, max 4.91) ms; scan hash 0.71 (min 0.71, max 0.74) ms
Sync 1 change: total 11.78 (min 11.63, max 12.62) ms; external wall 16.27 (min 16.13, max 17.18) ms; reread 0.03 (min 0.02, max 0.03) ms; parse 0.47 (min 0.47, max 0.48) ms; persist 0.81 (min 0.66, max 0.84) ms
Sync delete (src/session/__tests__/journal-compact-cap.test.ts): deleted 1 file, 1 symbols, total 11.34 ms; follow-up sync changed=0 deleted=0
Verification: every run asserted quick_check=ok, db_fts_rows==db_symbols, FTS MATCH probe >0, expected db_files/db_symbols

Full src/**/*.ts (1115 files): total 671.19 (min 665.39, max 685.65) ms; parse 454.39 (min 449.81, max 459.77) ms; persist 82.03 (min 81.33, max 84.23) ms; peak RSS 15.31 MB (min 15.25, max 15.56); DB 3048.0 KiB; symbols 7532

Full measurements: /Users/nikolai/.ao/data/worktrees/trace-mcp/trace-mcp-28/experiments/rust-parse-poc/results/measurements.json
