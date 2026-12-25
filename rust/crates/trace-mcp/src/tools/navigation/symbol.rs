// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_symbol` — point lookup with flexible resolution (exact id/fqn, unique
//! bare name, dotted fqn, `file::Name#kind`, kind-less `file::Name`),
//! modifier-aware source slicing, optional git HEAD verification and
//! freshness/confidence metadata.

use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};

use crate::tools::verdict;
use crate::tools::{Tool, ToolContext};

use super::common::{self, strip_nulls};
use super::resolve::{self, FlexResolution};

pub const GET_SYMBOL_DESCRIPTION: &str = "Look up one symbol by symbol_id or FQN and return its source. Use instead of Read for a single function, class, or method; for multiple symbols prefer get_context_bundle. Read-only. `max_lines` caps output. `_meta.verdict` says found|absent|partial|degraded.";

pub struct GetSymbolTool;

impl Tool for GetSymbolTool {
    fn name(&self) -> &'static str {
        "get_symbol"
    }

    fn description(&self) -> &'static str {
        GET_SYMBOL_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "symbol_id": {
                    "description": "The symbol_id to look up",
                    "type": "string",
                    "maxLength": 512
                },
                "fqn": {
                    "description": "The fully qualified name to look up",
                    "type": "string",
                    "maxLength": 512
                },
                "max_lines": {
                    "description": "Truncate source to this many lines (omit for full source)",
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 10000
                },
                "verify_against_git": {
                    "description": "Compare the indexed source against the current git HEAD slice; mismatches set `git_mismatch: true` in the response (index may be stale). Read-only. Silently skipped when git is unavailable or the file is untracked.",
                    "type": "boolean"
                }
            }
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let symbol_id = common::optional_nonempty_str(args, "symbol_id", 512)?;
        let fqn = common::optional_nonempty_str(args, "fqn", 512)?;
        let max_lines = common::optional_int(args, "max_lines", 1, 10000)?;
        let verify_against_git =
            common::optional_bool(args, "verify_against_git")?.unwrap_or(false);

        let input = symbol_id.as_deref().or(fqn.as_deref());
        let Some(input) = input else {
            return Err(resolve::not_found_symbol("unknown", None));
        };

        let conn = ctx.store.connection();
        let resolved = resolve::resolve_symbol_flexible(conn, Some(&ctx.project_root), input)?;
        let hit = match resolved {
            FlexResolution::Found(hit) => hit,
            FlexResolution::Ambiguous { candidates } => {
                return Err(resolve::not_found_symbol(input, Some(&candidates)))
            }
            FlexResolution::Miss => return Err(resolve::not_found_symbol(input, None)),
        };
        let symbol = hit.symbol;
        let file = hit.file;

        let source_result = resolve::read_symbol_source_bytes(&ctx.project_root, &file, &symbol);
        let read_failed = source_result.is_err();
        let mut source = match source_result {
            Ok(s) => s,
            Err(_) => symbol
                .signature
                .clone()
                .unwrap_or_else(|| "// source unavailable".to_string()),
        };
        let mut truncated = false;
        if let Some(max) = max_lines {
            let mut newline_count = 0i64;
            let mut cut = None;
            for (idx, b) in source.bytes().enumerate() {
                if b == b'\n' {
                    newline_count += 1;
                    if newline_count == max {
                        cut = Some(idx);
                        break;
                    }
                }
            }
            if let Some(cut) = cut {
                let mut next = String::with_capacity(cut + TRUNCATION_SUFFIX.len());
                next.push_str(&source[..cut]);
                next.push_str(TRUNCATION_SUFFIX);
                source = next;
                truncated = true;
            }
        }

        let mut git_mismatch = false;
        if verify_against_git && !read_failed {
            if let Some(head_slice) = resolve::read_git_head_slice(
                &ctx.project_root,
                &file.path,
                symbol.byte_start,
                symbol.byte_end,
            ) {
                git_mismatch = !source_matches_head(&source, truncated, &head_slice);
            }
        }

        let freshness = common::compute_file_freshness(&ctx.project_root, &file);

        let mut signals = verdict::base_signals(&verdict::StoreCoverage::read(conn));
        signals.match_count = 1;
        signals.truncated = truncated;
        signals.stale = Some(freshness != "fresh");

        let mut payload = Map::new();
        payload.insert("symbol_id".into(), json!(symbol.symbol_id));
        payload.insert("name".into(), json!(symbol.name));
        payload.insert("kind".into(), json!(symbol.kind));
        payload.insert("fqn".into(), json!(symbol.fqn));
        payload.insert("signature".into(), json!(symbol.signature));
        payload.insert("summary".into(), json!(symbol.summary));
        payload.insert("file".into(), json!(file.path));
        payload.insert("line_start".into(), json!(symbol.line_start));
        payload.insert("line_end".into(), json!(symbol.line_end));
        payload.insert("source".into(), json!(source));
        if truncated {
            payload.insert("truncated".into(), json!(true));
        }
        if git_mismatch {
            payload.insert("git_mismatch".into(), json!(true));
        }
        payload.insert("_freshness".into(), json!(freshness));
        verdict::apply_verdict(&mut payload, &signals, false);

        Ok(strip_nulls(Value::Object(payload)))
    }

    fn error_payload(&self, ctx: &ToolContext, args: &Value, err: &TraceError) -> Option<Value> {
        if !err.is_not_found() {
            return None;
        }
        let args = args.as_object()?;
        let input = args
            .get("symbol_id")
            .or_else(|| args.get("fqn"))
            .and_then(Value::as_str);
        let raw_file = input.and_then(|input| {
            if let Some((file, _)) = input.split_once("::") {
                Some(file.to_string())
            } else if input.contains('/') || input.contains('\\') {
                Some(input.to_string())
            } else {
                None
            }
        });
        let conn = ctx.store.connection();
        let ambiguous = input.is_some_and(|input| {
            matches!(
                resolve::resolve_symbol_flexible(conn, Some(&ctx.project_root), input),
                Ok(FlexResolution::Ambiguous { .. })
            )
        });
        let signals =
            verdict::lookup_error_signals(conn, &ctx.project_root, ambiguous, raw_file.as_deref());
        // `get_symbol` has no `detail_level` parameter, so error `_meta` always
        // includes coverage.
        Some(verdict::error_payload(err, &signals, false))
    }
}

const TRUNCATION_SUFFIX: &str = "\n// ... truncated";

/// Compare the returned (possibly `max_lines`-truncated) source against the
/// current git HEAD slice. Only the returned prefix is evidence: changes past
/// a caller-requested truncation point must not report `git_mismatch`.
fn source_matches_head(source: &str, truncated: bool, head_slice: &str) -> bool {
    if !truncated {
        return source == head_slice;
    }
    let prefix = source.strip_suffix(TRUNCATION_SUFFIX).unwrap_or(source);
    head_slice
        .get(..prefix.len())
        .is_some_and(|candidate| candidate == prefix)
}

/// Error helper used by other navigation tools that validate symbol lookups.
#[allow(dead_code)]
pub fn require_symbol_input(input: Option<&str>) -> Result<&str> {
    input.ok_or_else(|| TraceError::InvalidInput("symbol_id is required".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_verification_compares_only_the_returned_truncated_prefix() {
        let full = "line one\nline two\nline three\n";
        let truncated = format!("line one\nline two{TRUNCATION_SUFFIX}");
        assert!(source_matches_head(&truncated, true, full));
        // A change beyond the requested max_lines is not part of the returned
        // source and must not flag mismatch.
        assert!(source_matches_head(
            &truncated,
            true,
            "line one\nline two\nchanged later\n"
        ));
        assert!(!source_matches_head(
            &truncated,
            true,
            "line one\nchanged\nline three\n"
        ));
        assert!(!source_matches_head(&truncated, true, "line one\n"));
        assert!(source_matches_head(full, false, full));
        assert!(!source_matches_head(full, false, "line one\n"));
    }
}
