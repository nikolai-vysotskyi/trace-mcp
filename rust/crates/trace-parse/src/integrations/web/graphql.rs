// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! GraphQL SDL language plugin (`.graphql` / `.gql`) — mirrors the
//! `GraphQLLanguagePlugin` half of
//! `src/indexer/plugins/integration/api/graphql/index.ts`.
//!
//! Symbol conventions:
//! - container: `${path}::${name}#type`, kind `type`, signature `${keyword} ${name}`
//! - field: `${path}::${name}::${field}#method`, kind `method`, fqn `${name}.${field}`,
//!   parent = container, signature `${field}: ${type}`

use std::sync::OnceLock;

use regex::Regex;
use trace_core::{ExtractedSymbol, Language, ParsedFile, Result};

use crate::integrations::web::scan;
use crate::LanguagePlugin;

const BUILTIN_TYPES: &[&str] = &["String", "Int", "Float", "Boolean", "ID"];

fn block_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b(type|input|interface|union|enum|scalar|directive)\s+(\w+)[^{]*\{?").unwrap()
    })
}

fn field_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^\s*(\w+)\s*(?:\([^)]*\))?\s*:\s*([\w!\[\]]+)").unwrap())
}

/// Extract SDL symbols for `file_path` from `source` (also used for embedded
/// `gql\`...\`` template literals with a synthetic `@embedded` base path).
pub fn sdl_symbols(source: &str, file_path: &str) -> Vec<ExtractedSymbol> {
    let mut symbols: Vec<ExtractedSymbol> = Vec::new();
    let lines: Vec<&str> = source.split('\n').collect();
    let byte_offsets = scan::line_byte_offsets(source);

    // Blank triple-quoted descriptions in a byte-length-preserving copy
    // (keeping newlines) so regex match offsets remain valid in `source`,
    // including when descriptions contain multibyte UTF-8 characters.
    let mut masked = source.as_bytes().to_vec();
    let triple = b"\"\"\"";
    let mut search = 0usize;
    while search + 3 <= masked.len() {
        let Some(start_rel) = masked[search..]
            .windows(3)
            .position(|window| window == triple)
        else {
            break;
        };
        let start = search + start_rel;
        let content_start = start + 3;
        let Some(end_rel) = masked[content_start..]
            .windows(3)
            .position(|window| window == triple)
        else {
            break;
        };
        let end = content_start + end_rel + 3;
        for byte in masked.iter_mut().take(end).skip(start) {
            if *byte != b'\n' && *byte != b'\r' {
                *byte = b' ';
            }
        }
        search = end;
    }
    let stripped = match String::from_utf8(masked) {
        Ok(text) => text,
        Err(_) => source.to_string(),
    };

    for cap in block_re().captures_iter(&stripped) {
        let whole = cap.get(0).unwrap();
        let keyword = cap.get(1).unwrap().as_str();
        let name = cap.get(2).unwrap().as_str();
        if BUILTIN_TYPES.contains(&name) {
            continue;
        }

        let match_start = whole.start();
        let line_idx = scan::line_count(&source[..match_start.min(source.len())]) as usize - 1;
        let byte_start = byte_offsets.get(line_idx).copied().unwrap_or(match_start);

        // Find the matching closing brace for the block (if the declaration
        // has a body).
        let bytes = source.as_bytes();
        let mut brace_depth = 0i32;
        let mut end_pos = match_start;
        let mut j = match_start;
        while j < bytes.len() {
            match bytes[j] {
                b'{' => brace_depth += 1,
                b'}' => {
                    brace_depth -= 1;
                    if brace_depth == 0 {
                        end_pos = j + 1;
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }

        let block_content = if end_pos > match_start && end_pos <= source.len() {
            &source[match_start..end_pos]
        } else {
            ""
        };
        let end_line_idx = scan::line_count(&source[..end_pos.min(source.len())]) as usize - 1;
        let line_len = lines.get(end_line_idx).map(|l| l.len()).unwrap_or(0);
        let byte_end = byte_offsets.get(end_line_idx).copied().unwrap_or(end_pos) + line_len;

        let container_idx = symbols.len();
        let mut container = ExtractedSymbol::new(
            file_path,
            name,
            "type",
            Some(name.to_string()),
            None,
            Some(format!("{keyword} {name}")),
            byte_start,
            byte_end,
            line_idx as i64 + 1,
            end_line_idx as i64 + 1,
        );
        container.symbol_id = format!("{file_path}::{name}#type");
        symbols.push(container);

        if matches!(keyword, "type" | "input" | "interface") && block_content.contains('{') {
            // Greedy `\{([\s\S]*)\}` match.
            let first_brace = block_content.find('{');
            let last_brace = block_content.rfind('}');
            if let (Some(open), Some(close)) = (first_brace, last_brace) {
                if open < close {
                    let body = &block_content[open + 1..close];
                    for field_cap in field_re().captures_iter(body) {
                        let whole_field = field_cap.get(0).unwrap();
                        let field_name = field_cap.get(1).unwrap().as_str();
                        let field_type = field_cap.get(2).unwrap().as_str();
                        if field_name.is_empty() || field_name == "__typename" {
                            continue;
                        }
                        let body_prefix_len = open + 1 + whole_field.start();
                        let field_line_offset =
                            scan::line_count(&block_content[..body_prefix_len]) as usize - 1;
                        let field_byte_start = byte_start + whole_field.start();
                        let mut field = ExtractedSymbol::new(
                            file_path,
                            field_name,
                            "method",
                            Some(format!("{name}.{field_name}")),
                            Some(container_idx),
                            Some(format!("{field_name}: {field_type}")),
                            field_byte_start,
                            field_byte_start + whole_field.as_str().len(),
                            (line_idx + field_line_offset) as i64 + 1,
                            (line_idx + field_line_offset) as i64 + 1,
                        );
                        field.symbol_id = format!("{file_path}::{name}::{field_name}#method");
                        symbols.push(field);
                    }
                }
            }
        }
    }

    symbols
}

/// Language plugin for standalone `.graphql` / `.gql` files.
pub struct GraphQLLanguagePlugin;

impl LanguagePlugin for GraphQLLanguagePlugin {
    fn name(&self) -> &'static str {
        "graphql-language"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::GraphQL]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        Ok(ParsedFile {
            symbols: sdl_symbols(source, path),
            calls: Vec::new(),
            imports: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multibyte_descriptions_keep_offsets_aligned() {
        let source = "\"\"\" éééé \"\"\"\ntype User {\n  id: ID!\n  email: String!\n}\n";
        let symbols = sdl_symbols(source, "schema.graphql");
        let container = symbols
            .iter()
            .find(|s| s.symbol_id == "schema.graphql::User#type")
            .expect("User container");
        assert_eq!(container.signature.as_deref(), Some("type User"));
        assert_eq!(container.line_start, 2);
        assert_eq!(container.line_end, 5);
        let field = symbols
            .iter()
            .find(|s| s.symbol_id == "schema.graphql::User::email#method")
            .expect("email field");
        assert_eq!(field.signature.as_deref(), Some("email: String!"));
        assert_eq!(field.line_start, 4);
        assert!(source.is_char_boundary(container.byte_start));
        assert!(source.is_char_boundary(field.byte_start));
    }
}
