# Token-economy benchmark fixture

Small mixed TypeScript / JavaScript / TSX / PHP repository for the token-economy
harness. It is copied to a temporary directory before indexing so measurements
never mutate the working tree and never depend on this repository's own index.

Layout:

- `src/auth.ts` — class, methods, interface implementation, enum, calls
- `src/token.ts` — cross-file call targets and a shared interface
- `src/utils/` — formatting and math helpers
- `src/quality/complexity.ts` — deliberately complex function + near-duplicate exports
- `src/analysis/` — graph helpers and an intentional two-file import cycle
- `src/api/routes.ts` — additional callers of the auth/token helpers
- `src/consumers/consumerNN.ts` — high-fan-in callers of `signToken` (truncation checks)
- `tests/auth.test.ts` — test-to-source mapping input
- `app/` — PHP model and helper functions for multi-language extraction
- `.trace-mcp.json` — quality gates so `check_quality_gates` returns real findings
