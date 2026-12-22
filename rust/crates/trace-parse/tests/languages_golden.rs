// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Golden snapshots for the Java, Kotlin and C# language plugins against the
//! shared fixture files under `rust/fixtures/languages/<lang>/`.
//!
//! The snapshot shape mirrors the TS `RawSymbol` fields (`symbolId`, `name`,
//! `kind`, `fqn`, `parentSymbolId`, `signature`, `byteStart`, `byteEnd`,
//! `lineStart`, `lineEnd`, `metadata`) plus import `from` + line. ASCII fixture
//! spans are byte/UTF-16 neutral; the Rust plugins keep tree-sitter UTF-8 byte
//! offsets (see docs/rust-rewrite.md §4.3).

use serde_json::{json, Map, Value};
use trace_core::{ExtractedFile, Language};
use trace_parse::ParserRegistry;
use trace_testkit::{assert_contract_matches, fixture_path};

fn parse_fixture(language: Language, path: &str) -> Value {
    let file_path = fixture_path(&format!("languages/{}", language.as_str())).join(path);
    let source = std::fs::read_to_string(&file_path)
        .unwrap_or_else(|e| panic!("read fixture {}: {e}", file_path.display()));
    let registry = ParserRegistry::new();
    let extracted: ExtractedFile = registry
        .parse_file(path, &source)
        .expect("parse_file should not error")
        .expect("plugin should support fixture extension");
    assert_eq!(extracted.language, language);
    contract_for_file(&extracted)
}

fn contract_for_file(file: &ExtractedFile) -> Value {
    let symbols: Vec<Value> = file
        .symbols
        .iter()
        .map(|sym| {
            let mut map = Map::new();
            map.insert("symbolId".into(), json!(sym.symbol_id));
            map.insert("name".into(), json!(sym.name));
            map.insert("kind".into(), json!(sym.kind));
            if let Some(fqn) = &sym.fqn {
                map.insert("fqn".into(), json!(fqn));
            }
            if let Some(parent) = sym
                .parent_index
                .and_then(|idx| file.symbols.get(idx))
                .map(|p| p.symbol_id.clone())
            {
                map.insert("parentSymbolId".into(), json!(parent));
            }
            if let Some(signature) = &sym.signature {
                map.insert("signature".into(), json!(signature));
            }
            map.insert("byteStart".into(), json!(sym.byte_start));
            map.insert("byteEnd".into(), json!(sym.byte_end));
            map.insert("lineStart".into(), json!(sym.line_start));
            map.insert("lineEnd".into(), json!(sym.line_end));
            if let Some(metadata) = &sym.metadata {
                map.insert("metadata".into(), metadata.clone());
            }
            Value::Object(map)
        })
        .collect();
    let imports: Vec<Value> = file
        .imports
        .iter()
        .map(|import| json!({ "from": import.specifier, "line": import.line }))
        .collect();
    let calls: Vec<Value> = file
        .calls
        .iter()
        .map(|call| {
            json!({
                "callerSymbolId": call.caller_index.and_then(|idx| file.symbols.get(idx)).map(|s| s.symbol_id.clone()),
                "callee": call.callee,
                "line": call.line,
            })
        })
        .collect();
    json!({
        "path": file.path,
        "language": file.language.as_str(),
        "symbols": symbols,
        "imports": imports,
        "calls": calls,
    })
}

fn assert_snapshot(contract: &str, language: Language, path: &str) {
    let actual = parse_fixture(language, path);
    assert_contract_matches(contract, &actual);
}

#[test]
fn java_fixture_matches_golden_snapshot() {
    assert_snapshot(
        "languages/java.json",
        Language::Java,
        "com/example/App.java",
    );
}

#[test]
fn kotlin_fixture_matches_golden_snapshot() {
    assert_snapshot(
        "languages/kotlin.json",
        Language::Kotlin,
        "com/example/App.kt",
    );
}

#[test]
fn csharp_fixture_matches_golden_snapshot() {
    assert_snapshot("languages/csharp.json", Language::CSharp, "src/Program.cs");
}
