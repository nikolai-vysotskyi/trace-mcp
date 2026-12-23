---
description: Run trace-mcp quality gates, security, antipatterns, and dead-code checks before commit or PR.
argument-hint: "[project|changed]"
---

Run the trace-mcp quality flow for scope `$ARGUMENTS` (default `changed`; use
`project` for a full audit).

1. **Quality gates**: call `check_quality_gates` with `{ "scope": "<scope>" }`.
   Add `"since": "<base>"` for a diff range, or `"use_default_gates": true` only
   when the project has no `quality_gates.rules` configured. Read
   `summary.result`; never report PASS when it is `NO_GATES_CONFIGURED` or `FAIL`.
2. **Security**: call `scan_security` with `{ "rules": ["all"], "severity_threshold": "high" }`.
   Report critical/high findings with `file:line` and CWE before committing.
3. **Antipatterns and smells**: when relevant call `detect_antipatterns` with
   `{ "limit": 50 }` and `scan_code_smells` with `{ "limit": 50, "tags": ["FIXME", "HACK"] }`.
4. **Dead exports**: use `get_dead_code` with `{ "mode": "exports_only" }` when
   checking cleanup candidates.
5. Group findings by severity and location, fix errors/critical/high issues,
   and re-run only the checks that failed. Keep the final report concise: no
   raw payload dumps.
