// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Golden tests for the C, C++ and Rust language plugins (WP-B3).
//!
//! Parses the on-disk fixtures under `rust/fixtures/languages/{c,cpp,rust}/`
//! through the full `ParserRegistry` and pins the ordered symbol-id list,
//! import specifiers and call callees. Expected values mirror the TS
//! plugins in `src/indexer/plugins/language/{c,cpp,rust}/` (plus the
//! documented in-class C++ method-declaration deviation).

use serde_json::{json, Value};

use trace_core::{ExtractedFile, Language};
use trace_parse::ParserRegistry;

fn read_fixture(relative: &str) -> String {
    let path = format!(
        "{}/../../fixtures/languages/{relative}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn parse_fixture(registry: &ParserRegistry, logical_path: &str, fixture: &str) -> ExtractedFile {
    let source = read_fixture(fixture);
    registry
        .parse_file(logical_path, &source)
        .unwrap()
        .unwrap_or_else(|| panic!("no plugin for {logical_path}"))
}

fn symbol_ids(file: &ExtractedFile) -> Vec<&str> {
    file.symbols.iter().map(|s| s.symbol_id.as_str()).collect()
}

fn import_specs(file: &ExtractedFile) -> Vec<&str> {
    file.imports.iter().map(|i| i.specifier.as_str()).collect()
}

fn callees(file: &ExtractedFile) -> Vec<&str> {
    file.calls.iter().map(|c| c.callee.as_str()).collect()
}

#[test]
fn c_fixtures_match_golden_symbol_lists() {
    let registry = ParserRegistry::new();

    let main = parse_fixture(&registry, "src/main.c", "c/main.c");
    assert_eq!(main.language, Language::C);
    assert_eq!(
        symbol_ids(&main),
        vec![
            "src/main.c::MAX_SIZE#constant",
            "src/main.c::MIN#constant",
            "src/main.c::Point#class",
            "src/main.c::Point::x#property",
            "src/main.c::Point::y#property",
            "src/main.c::Color#enum",
            "src/main.c::Color::RED#enum_case",
            "src/main.c::Color::GREEN#enum_case",
            "src/main.c::Color::BLUE#enum_case",
            "src/main.c::Node#class",
            "src/main.c::Node::value#property",
            "src/main.c::Node::next#property",
            "src/main.c::Node#type",
            "src/main.c::size_t#type",
            "src/main.c::counter#variable",
            "src/main.c::compute#function",
            "src/main.c::helper#function",
            "src/main.c::main#function",
        ]
    );
    assert_eq!(import_specs(&main), vec!["stdio.h", "point.h"]);
    assert_eq!(callees(&main), vec!["compute", "helper"]);

    let point = parse_fixture(&registry, "src/point.h", "c/point.h");
    assert_eq!(point.language, Language::C);
    assert_eq!(
        symbol_ids(&point),
        vec![
            "src/point.h::POINT_H#constant",
            "src/point.h::Point#class",
            "src/point.h::Point::x#property",
            "src/point.h::Point::y#property",
            "src/point.h::point_area#function",
        ]
    );
    assert_eq!(import_specs(&point), vec!["config.h"]);
    let proto = point
        .symbols
        .iter()
        .find(|s| s.name == "point_area")
        .expect("point_area prototype");
    assert_eq!(proto.metadata.as_ref().unwrap()["declaration"], true);
}

#[test]
fn cpp_fixtures_match_golden_symbol_lists() {
    let registry = ParserRegistry::new();

    let widget = parse_fixture(&registry, "src/widget.hpp", "cpp/widget.hpp");
    assert_eq!(widget.language, Language::Cpp);
    assert_eq!(
        symbol_ids(&widget),
        vec![
            "src/widget.hpp::WIDGET_HPP#constant",
            "src/widget.hpp::ui#namespace",
            "src/widget.hpp::ui::Widget#class",
            "src/widget.hpp::ui::Widget::width#property",
            "src/widget.hpp::Widget::draw#method",
            "src/widget.hpp::Widget::show#method",
            "src/widget.hpp::Widget::layout#method",
            "src/widget.hpp::ui::Tooltip#class",
            "src/widget.hpp::ui::Tooltip::text#property",
            "src/widget.hpp::ui::Align#enum",
            "src/widget.hpp::ui::Align::Left#enum_case",
            "src/widget.hpp::ui::Align::Right#enum_case",
            "src/widget.hpp::ui::Box#class",
            "src/widget.hpp::ui::Box::value#property",
            "src/widget.hpp::Box::get#method",
            "src/widget.hpp::ui::Name#type",
        ]
    );
    assert_eq!(import_specs(&widget), vec!["string", "ui"]);
    assert_eq!(callees(&widget), vec!["render", "fetch"]);

    let draw = widget
        .symbols
        .iter()
        .find(|s| s.name == "draw")
        .expect("draw");
    assert_eq!(draw.metadata.as_ref().unwrap()["abstract"], true);
    let align = widget
        .symbols
        .iter()
        .find(|s| s.name == "Align")
        .expect("Align");
    assert_eq!(align.metadata.as_ref().unwrap()["scoped"], true);
    let bx = widget
        .symbols
        .iter()
        .find(|s| s.name == "Box")
        .expect("Box");
    assert_eq!(
        bx.signature.as_deref(),
        Some("template <typename T> class Box")
    );

    let main = parse_fixture(&registry, "src/main.cpp", "cpp/main.cpp");
    assert_eq!(main.language, Language::Cpp);
    assert_eq!(
        symbol_ids(&main),
        vec![
            "src/main.cpp::ui#namespace",
            "src/main.cpp::ui::Widget::show#method",
            "src/main.cpp::add#function",
            "src/main.cpp::main#function",
        ]
    );
    assert_eq!(import_specs(&main), vec!["widget.hpp"]);
    assert_eq!(callees(&main), vec!["draw", "add"]);
}

#[test]
fn rust_fixtures_match_golden_symbol_lists() {
    let registry = ParserRegistry::new();

    let lib = parse_fixture(&registry, "src/lib.rs", "rust/lib.rs");
    assert_eq!(lib.language, Language::Rust);
    assert_eq!(
        symbol_ids(&lib),
        vec![
            "src/lib.rs::service#namespace",
            "src/lib.rs::Config#class",
            "src/lib.rs::Config::name#property",
            "src/lib.rs::Config::secret#property",
            "src/lib.rs::Config::new#method",
            "src/lib.rs::Config::validate#method",
            "src/lib.rs::MAX_RETRIES#constant",
            "src/lib.rs::run#function",
        ]
    );
    assert_eq!(
        import_specs(&lib),
        vec!["std::collections::HashMap", "self::service"]
    );
    assert_eq!(callees(&lib), vec!["build", "check", "validate"]);

    let service = parse_fixture(&registry, "src/service.rs", "rust/service.rs");
    assert_eq!(service.language, Language::Rust);
    assert_eq!(
        symbol_ids(&service),
        vec![
            "src/service.rs::Service#trait",
            "src/service.rs::Service::start#method",
            "src/service.rs::Service::Output#type",
            "src/service.rs::Status#enum",
            "src/service.rs::Status::Active#enum_case",
            "src/service.rs::Status::Error#enum_case",
            "src/service.rs::COUNTER#variable",
            "src/service.rs::Id#type",
            "src/service.rs::log#function",
            "src/service.rs::fetch#function",
        ]
    );
    assert!(service.imports.is_empty());
    assert_eq!(callees(&service), vec!["download"]);
}

/// Projected parse result compared against
/// `rust/fixtures/contracts/languages_c_cpp_rust.json`.
fn projection(file: &ExtractedFile) -> Value {
    json!({
        "language": file.language.as_str(),
        "symbols": file.symbols.iter().map(|s| json!({
            "symbolId": s.symbol_id,
            "name": s.name,
            "kind": s.kind,
            "fqn": s.fqn,
        })).collect::<Vec<_>>(),
        "imports": file.imports.iter().map(|i| i.specifier.clone()).collect::<Vec<_>>(),
        "calls": file.calls.iter().map(|c| c.callee.clone()).collect::<Vec<_>>(),
    })
}

#[test]
fn fixtures_match_contract_snapshot() {
    let registry = ParserRegistry::new();
    let actual = json!({
        "src/main.c": projection(&parse_fixture(&registry, "src/main.c", "c/main.c")),
        "src/point.h": projection(&parse_fixture(&registry, "src/point.h", "c/point.h")),
        "src/widget.hpp": projection(&parse_fixture(&registry, "src/widget.hpp", "cpp/widget.hpp")),
        "src/main.cpp": projection(&parse_fixture(&registry, "src/main.cpp", "cpp/main.cpp")),
        "src/lib.rs": projection(&parse_fixture(&registry, "src/lib.rs", "rust/lib.rs")),
        "src/service.rs": projection(&parse_fixture(&registry, "src/service.rs", "rust/service.rs")),
    });
    let contract_path = format!(
        "{}/../../fixtures/contracts/languages_c_cpp_rust.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let expected_text = std::fs::read_to_string(&contract_path)
        .unwrap_or_else(|e| panic!("read {contract_path}: {e}"));
    let expected: Value = serde_json::from_str(&expected_text).expect("contract is valid JSON");
    assert_eq!(actual, expected);
}

#[test]
fn registry_routes_new_extensions_and_languages() {
    let registry = ParserRegistry::new();
    for (path, language) in [
        ("src/a.c", Language::C),
        ("src/a.h", Language::C),
        ("src/a.cpp", Language::Cpp),
        ("src/a.cxx", Language::Cpp),
        ("src/a.cc", Language::Cpp),
        ("src/a.hpp", Language::Cpp),
        ("src/a.hxx", Language::Cpp),
        ("src/a.hh", Language::Cpp),
        ("src/a.rs", Language::Rust),
    ] {
        assert_eq!(
            trace_core::Language::from_path(std::path::Path::new(path)),
            Some(language),
            "{path}"
        );
        assert!(registry.supports(path), "{path}");
    }
}
