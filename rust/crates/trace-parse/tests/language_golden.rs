// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Golden snapshots for the template language plugins (WP-B4).
//!
//! Fixture sources live under `rust/fixtures/languages/<lang>/`; snapshots
//! live under `rust/fixtures/contracts/languages/<lang>.json`. Refresh with
//! `UPDATE_CONTRACTS=1 cargo test -p trace-parse --test language_golden`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use trace_parse::ParserRegistry;
use trace_testkit::{assert_contract_matches, fixture_path};

fn collect_files(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_files(&path, base, out);
        } else {
            out.push(path);
        }
    }
    let _ = base;
}

fn snapshot_for(language: &str) -> Value {
    let root = fixture_path(&format!("languages/{language}"));
    assert!(root.is_dir(), "missing fixture dir {}", root.display());
    let mut files = Vec::new();
    collect_files(&root, &root, &mut files);
    assert!(
        !files.is_empty(),
        "no fixture files under {}",
        root.display()
    );

    let registry = ParserRegistry::new();
    let mut file_values = Vec::new();
    for abs in files {
        let rel = abs
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let parse_path = format!("languages/{language}/{rel}");
        let source =
            fs::read_to_string(&abs).unwrap_or_else(|e| panic!("read {}: {e}", abs.display()));
        let extracted = registry
            .parse_file(&parse_path, &source)
            .unwrap_or_else(|e| panic!("parse {parse_path}: {e}"))
            .unwrap_or_else(|| panic!("no plugin handled {parse_path}"));
        let symbols: Vec<Value> = extracted
            .symbols
            .iter()
            .map(|s| {
                json!({
                    "symbolId": s.symbol_id,
                    "name": s.name,
                    "kind": s.kind,
                    "fqn": s.fqn,
                    "parentIndex": s.parent_index,
                    "signature": s.signature,
                    "byteStart": s.byte_start,
                    "byteEnd": s.byte_end,
                    "lineStart": s.line_start,
                    "lineEnd": s.line_end,
                    "metadata": s.metadata,
                })
            })
            .collect();
        let calls: Vec<Value> = extracted
            .calls
            .iter()
            .map(|c| {
                json!({
                    "callerIndex": c.caller_index,
                    "callee": c.callee,
                    "line": c.line,
                })
            })
            .collect();
        let imports: Vec<Value> = extracted
            .imports
            .iter()
            .map(|i| json!({ "specifier": i.specifier, "line": i.line }))
            .collect();
        file_values.push(json!({
            "path": extracted.path,
            "language": extracted.language.as_str(),
            "symbols": symbols,
            "calls": calls,
            "imports": imports,
        }));
    }

    json!({
        "language": language,
        "files": file_values,
    })
}

#[test]
fn golden_template_language_snapshots() {
    for language in [
        "astro", "blade", "ejs", "html", "markdown", "php", "svelte", "vue",
    ] {
        let actual = snapshot_for(language);
        assert_contract_matches(&format!("languages/{language}.json"), &actual);
    }
}
