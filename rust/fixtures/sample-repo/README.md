# Sample fixture repository

Tiny mixed TypeScript / JavaScript / TSX / PHP repository used by the Rust
workspace tests and contract snapshots.

- `src/auth.ts` — class, methods, interface, type, enum, consts, calls
- `src/token.ts` — cross-file call target + relative import target
- `src/utils/format.ts` — shared helper imported by `src/auth.ts`
- `src/utils/math.js` — JavaScript function/arrow extraction
- `src/ui/Button.tsx` — TSX component extraction
- `app/Models/User.php` — namespace, class, methods, enum, enum cases, function
- `app/Support/helpers.php` — PHP functions with same-file calls
- `node_modules/dep/index.ts` — ignored dependency directory (never indexed)

This `.md` file is intentionally unsupported and is counted under
`files_unsupported` by the indexer.
