// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! GraphQL framework-plugin half — mirrors `GraphQLPlugin` in
//! `src/indexer/plugins/integration/api/graphql/index.ts`:
//!
//! - embedded SDL inside `gql\`...\`` / `graphql\`...\`` template literals with
//!   the exact `${path}@embedded` base symbol id convention;
//! - resolver objects (`const resolvers = { Query: { field: () => ... } }`)
//!   producing `${path}::Type::field#function` symbols and unresolved
//!   `graphql_resolves` edges (no target ⇒ persisted as a self-loop with
//!   `resolved = 0`).

use std::sync::OnceLock;

use regex::Regex;
use serde_json::json;
use trace_core::{ExtractedSymbol, Language};
use trace_parse::integrations::web::graphql::sdl_symbols;

use super::model::{Endpoint, FileExtraction, WebEdge};

fn gql_literal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:gql|graphql)\s*`([\s\S]*?)`").unwrap())
}

fn resolver_var_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:const|export\s+const)\s+resolvers\s*(?::[^=]+)?\s*=\s*\{").unwrap()
    })
}

fn type_key_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(Query|Mutation|Subscription|[\w]+)\s*:\s*\{").unwrap())
}

fn resolver_field_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b(\w+)\s*(?::\s*(?:async\s+)?(?:function\s*\w*|\([^)]*\)\s*=>|\w+\s*=>))")
            .unwrap()
    })
}

pub fn extract_graphql(file_path: &str, source: &str, language: Language) -> FileExtraction {
    if !matches!(language, Language::TypeScript | Language::JavaScript) {
        return FileExtraction::default();
    }

    let mut result = FileExtraction::default();

    // Embedded SDL.
    for cap in gql_literal_re().captures_iter(source) {
        let sdl = &cap[1];
        let base = format!("{file_path}@embedded");
        let batch = sdl_symbols(sdl, &base);
        let offset = result.symbols.len();
        for mut sym in batch {
            if let Some(p) = sym.parent_index {
                sym.parent_index = Some(p + offset);
            }
            result.symbols.push(sym);
        }
    }

    // Resolver object symbols + unresolved edges.
    let mut resolver_symbols: Vec<ExtractedSymbol> = Vec::new();
    let mut resolver_edges: Vec<WebEdge> = Vec::new();
    if let Some(match_var) = resolver_var_re().find(source) {
        let match_index = match_var.start();
        let rest = &source[match_index..];
        for type_cap in type_key_re().captures_iter(rest) {
            let type_name = type_cap[1].to_string();
            let type_match = type_cap.get(0).unwrap();
            let type_start = match_index + type_match.end();
            // Blind brace scan from the type body opening brace, matching the
            // TS implementation.
            let bytes = source.as_bytes();
            let mut type_body = String::new();
            let mut byte_pos = type_start;
            let mut depth = 1i32;
            while byte_pos < bytes.len() && depth > 0 {
                match bytes[byte_pos] {
                    b'{' => {
                        depth += 1;
                        if depth > 0 {
                            type_body.push('{');
                        }
                        byte_pos += 1;
                    }
                    b'}' => {
                        depth -= 1;
                        if depth > 0 {
                            type_body.push('}');
                        }
                        byte_pos += 1;
                    }
                    _ => {
                        let ch = source[byte_pos..].chars().next().unwrap_or('\u{FFFD}');
                        type_body.push(ch);
                        byte_pos += ch.len_utf8();
                    }
                }
            }

            for field_cap in resolver_field_re().captures_iter(&type_body) {
                let field_match = field_cap.get(0).unwrap();
                let field_name = field_cap[1].to_string();
                let symbol_id = format!("{file_path}::{type_name}::{field_name}#function");
                let line_idx = trace_parse::integrations::web::scan::line_of_index(
                    source,
                    (match_index + type_match.end() + field_match.start()).min(source.len()),
                );

                let mut sym = ExtractedSymbol::new(
                    file_path,
                    &field_name,
                    "function",
                    Some(format!("{type_name}.{field_name}")),
                    None,
                    Some(format!("{type_name}.{field_name}(parent, args, ctx)")),
                    match_index + type_match.end(),
                    match_index + type_match.end() + field_match.as_str().len(),
                    line_idx,
                    line_idx,
                );
                sym.symbol_id = symbol_id.clone();
                sym.metadata = Some(json!({
                    "resolverType": type_name,
                    "resolverField": field_name,
                }));
                resolver_symbols.push(sym);

                resolver_edges.push(WebEdge {
                    source: Some(Endpoint::SymbolId(symbol_id)),
                    target: None,
                    edge_type: "graphql_resolves".into(),
                    resolution_tier: None,
                    metadata: Some(json!({
                        "typeName": type_name,
                        "fieldName": field_name,
                    })),
                    resolved: false,
                });
            }
        }
    }

    let has_any = !result.symbols.is_empty() || !resolver_symbols.is_empty();
    result.symbols.extend(resolver_symbols);
    result.edges.extend(resolver_edges);
    if has_any {
        result.framework_role = Some("graphql_resolver".into());
    }
    result
}
