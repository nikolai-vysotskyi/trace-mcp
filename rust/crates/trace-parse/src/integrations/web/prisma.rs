// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Prisma schema language plugin — mirrors `PrismaLanguagePlugin` from
//! `src/indexer/plugins/integration/orm/prisma/index.ts`.
//!
//! The TS language half only marks the file with `language: 'prisma'` and
//! emits no symbols; the framework integration pass extracts models, fields,
//! relations and enums.

use trace_core::{Language, ParsedFile, Result};

use crate::LanguagePlugin;

pub struct PrismaLanguagePlugin;

impl LanguagePlugin for PrismaLanguagePlugin {
    fn name(&self) -> &'static str {
        "prisma-language"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Prisma]
    }

    fn parse(&self, _path: &str, _source: &str) -> Result<ParsedFile> {
        Ok(ParsedFile::default())
    }
}
