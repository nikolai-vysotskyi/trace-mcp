// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared config discovery/validation/persistence, JSONC comment-preserving
//! edits, state-home paths and the token-savings report.
//!
//! Extracted from `trace-cli` so `trace-daemon` can serve the core REST
//! surface (`/api/settings`, `/api/savings`, `/api/stats`, ...) without
//! depending on the CLI binary. Behaviour mirrors `src/config.ts`,
//! `src/config-jsonc.ts`, `src/global.ts`, `src/savings-report.ts` and the
//! CLI helpers it grew from.

pub mod config;
pub mod jsonc;
pub mod lock;
pub mod paths;
pub mod project_config;
pub mod savings;
