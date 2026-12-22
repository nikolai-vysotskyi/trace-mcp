// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Golden symbol/call/import snapshots plus behavioral checks for the batch-5
//! language plugins (SQL, Swift, Dart, Scala, Lua, Elixir, Perl, Haskell)
//! against fixtures in `rust/fixtures/languages/<lang>/`.

use std::fs;

use serde_json::{json, Value};

use trace_core::{Language, ParsedFile};
use trace_parse::ParserRegistry;
use trace_testkit::{assert_contract_matches, fixture_path};

fn parse_fixture(lang_dir: &str, rel: &str, expected_language: Language) -> (Language, ParsedFile) {
    let source_path = fixture_path(&format!("languages/{lang_dir}")).join(rel);
    let source = fs::read_to_string(&source_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", source_path.display()));
    let registry = ParserRegistry::new();
    let file = registry
        .parse_file(rel, &source)
        .unwrap()
        .unwrap_or_else(|| panic!("no plugin supports {rel}"));
    assert_eq!(file.language, expected_language);
    let plugin = registry
        .plugin_for(expected_language)
        .expect("registered plugin");
    let parsed = plugin.parse(rel, &source).unwrap();
    assert_eq!(
        parsed.symbols.len(),
        file.symbols.len(),
        "parse_file symbol count matches direct plugin parse"
    );
    (file.language, parsed)
}

fn snapshot_file(lang_dir: &str, rel: &str, expected_language: Language) -> Value {
    let (language, parsed) = parse_fixture(lang_dir, rel, expected_language);
    json!({
        "path": rel,
        "language": language.as_str(),
        "symbols": parsed
            .symbols
            .iter()
            .map(|s| {
                json!({
                    "symbol_id": s.symbol_id,
                    "name": s.name,
                    "kind": s.kind,
                    "fqn": s.fqn,
                    "parent_index": s.parent_index,
                    "signature": s.signature,
                    "byte_start": s.byte_start,
                    "byte_end": s.byte_end,
                    "line_start": s.line_start,
                    "line_end": s.line_end,
                    "metadata": s.metadata,
                })
            })
            .collect::<Vec<_>>(),
        "calls": parsed
            .calls
            .iter()
            .map(|c| {
                json!({
                    "caller_index": c.caller_index,
                    "callee": c.callee,
                    "line": c.line,
                })
            })
            .collect::<Vec<_>>(),
        "imports": parsed
            .imports
            .iter()
            .map(|i| {
                json!({
                    "specifier": i.specifier,
                    "line": i.line,
                })
            })
            .collect::<Vec<_>>(),
    })
}

fn language_snapshot(lang_dir: &str, files: &[&str], expected_language: Language) -> Value {
    Value::Array(
        files
            .iter()
            .map(|rel| snapshot_file(lang_dir, rel, expected_language))
            .collect(),
    )
}

fn sql_fixture(rel: &str) -> (String, ParsedFile) {
    let path = fixture_path("languages/sql").join(rel);
    let source = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    let registry = ParserRegistry::new();
    let parsed = registry
        .plugin_for(Language::Sql)
        .unwrap()
        .parse(rel, &source)
        .unwrap();
    (source, parsed)
}

fn cte_names(parsed: &ParsedFile) -> Vec<String> {
    parsed
        .symbols
        .iter()
        .filter(|s| {
            s.metadata
                .as_ref()
                .and_then(|m| m.get("sqlKind"))
                .and_then(|v| v.as_str())
                == Some("cte")
        })
        .map(|s| s.name.clone())
        .collect()
}

#[test]
fn registry_routes_batch5_languages() {
    let registry = ParserRegistry::new();
    for (path, language, plugin) in [
        ("db/schema.sql", Language::Sql, "sql"),
        ("Sources/App.swift", Language::Swift, "swift"),
        ("lib/main.dart", Language::Dart, "dart"),
        ("src/main/scala/App.scala", Language::Scala, "scala"),
        ("build.sc", Language::Scala, "scala"),
        ("src/main.lua", Language::Lua, "lua"),
        ("src/mod.luau", Language::Lua, "lua"),
        ("lib/app.ex", Language::Elixir, "elixir"),
        ("test/app_test.exs", Language::Elixir, "elixir"),
        ("lib/Module.pm", Language::Perl, "perl"),
        ("script.pl", Language::Perl, "perl"),
        ("t/sample.t", Language::Perl, "perl"),
        ("src/Main.hs", Language::Haskell, "haskell"),
        ("src/Literate.lhs", Language::Haskell, "haskell"),
    ] {
        assert!(registry.supports(path), "expected {path} to be supported");
        assert_eq!(
            Language::from_path(std::path::Path::new(path)),
            Some(language)
        );
        assert_eq!(
            registry.plugin_for(language).map(|p| p.name()),
            Some(plugin)
        );
        assert_eq!(Language::from_name(language.as_str()), Some(language));
    }
}

#[test]
fn sql_contract_matches_snapshot() {
    let actual = language_snapshot(
        "sql",
        &["schema.sql", "corpus/etl/two_cte_join_sample.sql"],
        Language::Sql,
    );
    assert_contract_matches("languages/sql.json", &actual);
}

#[test]
fn swift_contract_matches_snapshot() {
    let actual = language_snapshot("swift", &["Sources/App.swift"], Language::Swift);
    assert_contract_matches("languages/swift.json", &actual);
}

#[test]
fn dart_contract_matches_snapshot() {
    let actual = language_snapshot("dart", &["lib/main.dart"], Language::Dart);
    assert_contract_matches("languages/dart.json", &actual);
}

#[test]
fn scala_contract_matches_snapshot() {
    let actual = language_snapshot("scala", &["src/main/scala/App.scala"], Language::Scala);
    assert_contract_matches("languages/scala.json", &actual);
}

#[test]
fn lua_contract_matches_snapshot() {
    let actual = language_snapshot("lua", &["src/main.lua"], Language::Lua);
    assert_contract_matches("languages/lua.json", &actual);
}

#[test]
fn elixir_contract_matches_snapshot() {
    let actual = language_snapshot("elixir", &["lib/app.ex"], Language::Elixir);
    assert_contract_matches("languages/elixir.json", &actual);
}

#[test]
fn perl_contract_matches_snapshot() {
    let actual = language_snapshot("perl", &["lib/Module.pm", "script.pl"], Language::Perl);
    assert_contract_matches("languages/perl.json", &actual);
}

#[test]
fn haskell_contract_matches_snapshot() {
    let actual = language_snapshot("haskell", &["src/Main.hs"], Language::Haskell);
    assert_contract_matches("languages/haskell.json", &actual);
}

// ── SQL corpus ground truth (copied from tests/sql-corpus/fixtures) ───────

#[test]
fn sql_corpus_ctes_lines_and_references_match_ground_truth() {
    let (_, parsed) = sql_fixture("corpus/etl/two_cte_join_sample.sql");
    let ctes: Vec<(&str, i64)> = parsed
        .symbols
        .iter()
        .filter(|s| {
            s.metadata
                .as_ref()
                .and_then(|m| m.get("sqlKind"))
                .and_then(Value::as_str)
                == Some("cte")
        })
        .map(|s| (s.name.as_str(), s.line_start))
        .collect();
    assert_eq!(ctes, vec![("scoped", 2), ("emp_age", 20)]);
    let scoped = parsed.symbols.iter().find(|s| s.name == "scoped").unwrap();
    let meta = scoped.metadata.as_ref().unwrap();
    assert_eq!(meta["parseStatus"], "ok");
    assert_eq!(meta["hasError"], false);
    assert_eq!(meta["extractor"], "tree-sitter-sql");
    assert_eq!(meta["cteCount"], 2);
    assert_eq!(
        meta["preprocessorApplied"],
        json!([
            "template_mustache",
            "python_format_braces",
            "bind_param",
            "pg_distinct_on_join",
            "pg_materialized_cte",
            "pg_ilike_to_like",
            "pg_at_time_zone_fold"
        ])
    );
    assert!(meta["templates"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "SCHEMA_NAME"));
    let bind_params = meta["bindParams"].as_array().unwrap();
    assert!(bind_params.iter().any(|p| p == "run_mode"));
    assert!(bind_params.iter().any(|p| p == "id_list"));
    assert!(scoped.line_start < scoped.line_end);

    let (_, parsed) = sql_fixture("corpus/etl/incremental_keys_sample.sql");
    let by_name = |name: &str| parsed.symbols.iter().find(|s| s.name == name).unwrap();
    assert_eq!(by_name("base").line_start, 1);
    assert_eq!(by_name("touched_parents").line_start, 4);
    assert_eq!(by_name("keys").line_start, 7);
    assert_eq!(
        by_name("touched_parents").metadata.as_ref().unwrap()["referencesCtes"],
        json!(["base"])
    );
    assert_eq!(
        by_name("keys").metadata.as_ref().unwrap()["referencesCtes"],
        json!(["touched_parents"])
    );

    let (_, parsed) = sql_fixture("corpus/referral/ranked_window_sample.sql");
    assert_eq!(
        parsed
            .symbols
            .iter()
            .filter(|s| s
                .metadata
                .as_ref()
                .and_then(|m| m.get("sqlKind"))
                .and_then(Value::as_str)
                == Some("cte"))
            .map(|s| (s.name.as_str(), s.line_start))
            .collect::<Vec<_>>(),
        vec![("touched", 1), ("ranked", 4)]
    );

    let (_, parsed) = sql_fixture("corpus/etl/distinct_on_sample.sql");
    assert_eq!(cte_names(&parsed), vec!["pay"]);
    let pay = parsed.symbols.iter().find(|s| s.name == "pay").unwrap();
    assert_eq!(pay.line_start, 1);
    // The Rust crate grammar reports a recoverable error on `DISTINCT ON`
    // (the TS test only requires "not failed").
    assert_ne!(pay.metadata.as_ref().unwrap()["parseStatus"], "failed");

    let (_, parsed) = sql_fixture("corpus/etl/materialized_union_sample.sql");
    let mut names = cte_names(&parsed);
    names.sort();
    assert_eq!(names, vec!["all_transactions", "parent_collections"]);
    let first = parsed
        .symbols
        .iter()
        .find(|s| s.name == "all_transactions")
        .unwrap();
    assert_ne!(first.metadata.as_ref().unwrap()["parseStatus"], "failed");

    let (_, parsed) = sql_fixture("corpus/standalone/format_brace_slot.sql");
    assert!(!cte_names(&parsed).is_empty());
    let pools = parsed.symbols.iter().find(|s| s.name == "pools").unwrap();
    let format_slots = pools.metadata.as_ref().unwrap()["formatSlots"]
        .as_array()
        .unwrap();
    assert!(format_slots.iter().any(|s| s["name"] == "pool_date_filter"));
    assert_ne!(pools.metadata.as_ref().unwrap()["parseStatus"], "failed");
}

#[test]
fn sql_corpus_timezone_and_standalone_files() {
    let (_, parsed) = sql_fixture("corpus/standalone/timezone_chain_sample.sql");
    let mut names = cte_names(&parsed);
    names.sort();
    assert_eq!(names, vec!["crat", "event_logs", "events"]);
    let first = parsed.symbols.iter().find(|s| s.name == "events").unwrap();
    assert_eq!(first.metadata.as_ref().unwrap()["parseStatus"], "ok");
    assert_eq!(first.metadata.as_ref().unwrap()["hasError"], false);

    let (_, parsed) = sql_fixture("corpus/ledger/payment_ledger.sql");
    assert!(cte_names(&parsed).is_empty());
    let unit = parsed
        .symbols
        .iter()
        .find(|s| s.symbol_id == "corpus/ledger/payment_ledger.sql::__sql#module")
        .expect("__sql file unit symbol");
    assert_eq!(unit.kind, "module");
    let meta = unit.metadata.as_ref().unwrap();
    assert_eq!(meta["sqlKind"], "file");
    let bind_params = meta["bindParams"].as_array().unwrap();
    assert!(bind_params.iter().any(|p| p == "extract_start_dt"));
    assert!(bind_params.iter().any(|p| p == "extract_end_dt"));

    let (_, parsed) = sql_fixture("corpus/standalone/plain_select.sql");
    assert!(cte_names(&parsed).is_empty());
    let unit = parsed
        .symbols
        .iter()
        .find(|s| s.name == "__sql")
        .expect("__sql file unit symbol");
    assert_eq!(unit.metadata.as_ref().unwrap()["parseStatus"], "ok");
}

#[test]
fn sql_partial_parse_propagates_status_and_keeps_cte() {
    let registry = ParserRegistry::new();
    let sql = "WITH x AS (SELECT unnest(ARRAY[1,2])) SELECT * FROM x WHERE ((((";
    let file = registry
        .parse_file("fixtures/partial.sql", sql)
        .unwrap()
        .unwrap();
    let x = file
        .symbols
        .iter()
        .find(|s| s.name == "x")
        .expect("CTE x despite syntax error");
    let meta = x.metadata.as_ref().unwrap();
    assert_eq!(meta["parseStatus"], "partial");
    assert_eq!(meta["hasError"], true);
    assert_eq!(meta["extractor"], "tree-sitter-sql");
}

#[test]
fn sql_schema_ddl_symbols_and_metadata() {
    let (_, parsed) = sql_fixture("schema.sql");
    let ids: Vec<&str> = parsed
        .symbols
        .iter()
        .map(|s| s.symbol_id.as_str())
        .collect();
    for expected in [
        "schema.sql::users#class",
        "schema.sql::staging_users#class",
        "schema.sql::user_summary#class",
        "schema.sql::get_user#function",
        "schema.sql::archive_users#function",
        "schema.sql::idx_users_email#variable",
        "schema.sql::analytics#namespace",
        "schema.sql::trg_users_audit#function",
        "schema.sql::user_status#type",
    ] {
        assert!(ids.contains(&expected), "missing {expected} in {ids:?}");
    }
    let table = parsed
        .symbols
        .iter()
        .find(|s| s.symbol_id == "schema.sql::users#class")
        .unwrap();
    assert_eq!(table.metadata.as_ref().unwrap()["sqlKind"], "table");
    assert_eq!(
        table.metadata.as_ref().unwrap()["extractor"],
        "tree-sitter-sql"
    );
    assert!(parsed.symbols.iter().any(|s| s.name == "__sql"));
}

// ── Language feature checks mirroring TS language tests ───────────────────

#[test]
fn swift_declaration_symbols() {
    let (_, parsed) = parse_fixture("swift", "Sources/App.swift", Language::Swift);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
    assert!(by_id("Sources/App.swift::Drawable#interface").is_some());
    assert!(by_id("Sources/App.swift::Drawable::draw#method").is_some());
    assert!(by_id("Sources/App.swift::Direction#enum").is_some());
    assert!(by_id("Sources/App.swift::Direction::north#enum_case").is_some());
    let vehicle = by_id("Sources/App.swift::Vehicle#class").expect("Vehicle");
    let meta = vehicle.metadata.as_ref().unwrap();
    assert_eq!(meta["visibility"], "public");
    assert_eq!(meta["extends"], "Base");
    assert_eq!(meta["implements"], json!(["Proto"]));
    assert!(by_id("Sources/App.swift::Vehicle::speed#property").is_some());
    assert!(by_id("Sources/App.swift::Vehicle::drive#method").is_some());
    assert!(by_id("Sources/App.swift::Point#class").is_some());
    assert!(by_id("Sources/App.swift::maxRetries#constant").is_some());
    assert!(by_id("Sources/App.swift::currentCount#variable").is_some());
    assert!(by_id("Sources/App.swift::Completion#type").is_some());
    let ext = by_id("Sources/App.swift::String#class").expect("extension");
    assert_eq!(ext.metadata.as_ref().unwrap()["swiftKind"], "extension");
    assert!(by_id("Sources/App.swift::String::trimmed#method").is_some());
    assert!(parsed.imports.iter().any(|i| i.specifier == "Foundation"));
}

#[test]
fn dart_declaration_symbols_and_imports() {
    let (_, parsed) = parse_fixture("dart", "lib/main.dart", Language::Dart);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
    assert!(by_id("lib/main.dart::BaseService#class").is_some());
    assert!(by_id("lib/main.dart::UserRepository#class").is_some());
    assert!(by_id("lib/main.dart::UserRepository.run#method").is_some());
    let mixin = by_id("lib/main.dart::Printable#trait").expect("mixin");
    assert_eq!(mixin.metadata.as_ref().unwrap()["dartKind"], "mixin");
    let color = by_id("lib/main.dart::Color#enum").expect("enum");
    assert_eq!(color.kind, "enum");
    assert!(by_id("lib/main.dart::Color.red#enum_case").is_some());
    assert!(by_id("lib/main.dart::fetchData#function").is_some());
    assert!(by_id("lib/main.dart::maxItems#constant").is_some());
    assert!(by_id("lib/main.dart::appName#variable").is_some());
    assert!(by_id("lib/main.dart::Callback#type").is_some());
    let specs: Vec<&str> = parsed
        .imports
        .iter()
        .map(|i| i.specifier.as_str())
        .collect();
    assert!(specs.contains(&"package:flutter/material.dart"));
    assert!(specs.contains(&"dart:async"));
    assert!(specs.contains(&"src/public_api.dart"));
    assert!(specs.contains(&"src/part_file.dart"));
    assert!(specs.contains(&"src/library.dart"));
}

#[test]
fn scala_declaration_symbols_and_imports() {
    let (_, parsed) = parse_fixture("scala", "src/main/scala/App.scala", Language::Scala);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
    assert!(by_id("src/main/scala/App.scala::models#namespace").is_some());
    let user = by_id("src/main/scala/App.scala::User#class").expect("class");
    assert_eq!(user.fqn.as_deref(), Some("models.User"));
    assert!(by_id("src/main/scala/App.scala::App#class").is_some());
    assert!(by_id("src/main/scala/App.scala::App::main#method").is_some());
    assert!(by_id("src/main/scala/App.scala::Service#trait").is_some());
    let config = by_id("src/main/scala/App.scala::Config#class").expect("case class");
    assert_eq!(config.metadata.as_ref().unwrap()["caseClass"], true);
    let color = by_id("src/main/scala/App.scala::Color#enum").expect("enum");
    assert_eq!(color.kind, "enum");
    assert!(by_id("src/main/scala/App.scala::Color::Red#enum_case").is_some());
    assert!(by_id("src/main/scala/App.scala::Color::Green#enum_case").is_some());
    assert!(by_id("src/main/scala/App.scala::intOrd#constant").is_some());
    assert!(by_id("src/main/scala/App.scala::topLevel#function").is_some());
    assert!(by_id("src/main/scala/App.scala::Alias#type").is_some());
    assert!(parsed
        .imports
        .iter()
        .any(|i| i.specifier == "scala.collection.mutable"));
    assert!(parsed.imports.iter().any(|i| i.specifier == "java.util"));
}

#[test]
fn lua_functions_methods_and_require_scanner() {
    let (_, parsed) = parse_fixture("lua", "src/main.lua", Language::Lua);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
    assert!(by_id("src/main.lua::greet#function").is_some());
    let helper = by_id("src/main.lua::helper#function").expect("local function");
    assert_eq!(helper.metadata.as_ref().unwrap()["local"], true);
    let new = by_id("src/main.lua::M.new#method").expect("M.new");
    assert_eq!(new.name, "new");
    let process = by_id("src/main.lua::M.process#method").expect("M.process");
    assert_eq!(process.metadata.as_ref().unwrap()["selfMethod"], true);
    let run = by_id("src/main.lua::M.run#method").expect("M.run assignment");
    let m_idx = parsed
        .symbols
        .iter()
        .position(|s| s.symbol_id == "src/main.lua::M#variable");
    assert_eq!(run.parent_index, m_idx);
    let specs: Vec<&str> = parsed
        .imports
        .iter()
        .map(|i| i.specifier.as_str())
        .collect();
    for expected in [
        "dkjson",
        "module.util",
        "optional_mod",
        "module.long",
        "real.mod",
    ] {
        assert!(specs.contains(&expected), "missing {expected}: {specs:?}");
    }
    for absent in ["ignored.one", "ignored.two", "phantom.mod"] {
        assert!(
            !specs.contains(&absent),
            "should ignore {absent}: {specs:?}"
        );
    }
}

#[test]
fn elixir_defs_attributes_and_imports() {
    let (_, parsed) = parse_fixture("elixir", "lib/app.ex", Language::Elixir);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
    assert!(by_id("lib/app.ex::MyApp.App#class").is_some());
    assert!(by_id("lib/app.ex::MyApp.App.hello#function").is_some());
    let private = by_id("lib/app.ex::MyApp.App.validate_name#function").expect("defp");
    assert_eq!(private.metadata.as_ref().unwrap()["private"], true);
    let macro_sym = by_id("lib/app.ex::MyApp.App.my_macro#function").expect("defmacro");
    assert_eq!(macro_sym.metadata.as_ref().unwrap()["macro"], true);
    assert!(by_id("lib/app.ex::MyApp.App.defstruct#type").is_some());
    assert!(by_id("lib/app.ex::MyApp.App.user#type").is_some());
    assert!(by_id("lib/app.ex::MyApp.App.on_event#function").is_some());
    assert!(by_id("lib/app.ex::MyApp.App.Inner#class").is_some());
    assert!(by_id("lib/app.ex::MyApp.App.Inner.inner_fn#function").is_some());
    assert!(by_id("lib/app.ex::MyApp.Describable#interface").is_some());
    let impl_sym = by_id("lib/app.ex::MyApp.Describable#class").expect("defimpl");
    assert_eq!(impl_sym.metadata.as_ref().unwrap()["impl"], true);

    let specs: Vec<&str> = parsed
        .imports
        .iter()
        .map(|i| i.specifier.as_str())
        .collect();
    for expected in [
        "MyApp.Accounts",
        "MyApp.Controllers.UserController",
        "MyApp.Controllers.PostController",
        "MyApp.Helpers",
        "GenServer",
        "Logger",
    ] {
        assert!(specs.contains(&expected), "missing {expected}: {specs:?}");
    }
}

#[test]
fn perl_packages_subs_and_imports() {
    let (_, parsed) = parse_fixture("perl", "lib/Module.pm", Language::Perl);
    let ids: Vec<&str> = parsed
        .symbols
        .iter()
        .map(|s| s.symbol_id.as_str())
        .collect();
    assert!(ids.contains(&"lib/Module.pm::My::Module#namespace"));
    assert!(ids.contains(&"lib/Module.pm::process_data#function"));
    assert!(ids.contains(&"lib/Module.pm::helper#function"));
    let specs: Vec<&str> = parsed
        .imports
        .iter()
        .map(|i| i.specifier.as_str())
        .collect();
    assert!(specs.contains(&"strict"));
    assert!(specs.contains(&"Data::Dumper"));
    assert!(specs.contains(&"lib/helper.pl"));
}

#[test]
fn haskell_types_classes_signatures_and_imports() {
    let (_, parsed) = parse_fixture("haskell", "src/Main.hs", Language::Haskell);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
    assert!(by_id("src/Main.hs::Data.Sample#namespace").is_some());
    let data = by_id("src/Main.hs::Maybe#type").expect("data type");
    assert_eq!(data.metadata, Some(json!({ "dataType": true })));
    assert!(by_id("src/Main.hs::Nothing#enum_case").is_some());
    assert!(by_id("src/Main.hs::UserId#type").is_some());
    assert!(by_id("src/Main.hs::Name#type").is_some());
    assert!(by_id("src/Main.hs::Elem#type").is_some());
    let class = by_id("src/Main.hs::Eq#interface").expect("type class");
    assert_eq!(class.metadata, Some(json!({ "typeClass": true })));
    assert!(by_id("src/Main.hs::main#function").is_some());
    let specs: Vec<&str> = parsed
        .imports
        .iter()
        .map(|i| i.specifier.as_str())
        .collect();
    assert_eq!(specs, vec!["Data.Map", "Data.Set"]);
}
