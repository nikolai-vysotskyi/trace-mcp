// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Web/TS-ecosystem integration language plugins and shared lexical helpers
//! (WP-E2). The integration extraction/resolution pass itself lives in
//! `trace-index/src/integrations_web/`.

pub mod graphql;
pub mod prisma;
pub mod scan;
pub mod vue;
