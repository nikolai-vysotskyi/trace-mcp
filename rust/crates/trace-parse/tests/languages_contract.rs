// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Golden symbol/call/import snapshots for the Python, Go and Ruby language
//! plugins against fixtures in `rust/fixtures/languages/<lang>/`.

use std::fs;

use serde_json::{json, Value};

use trace_core::{Language, ParsedFile};
use trace_parse::ParserRegistry;
use trace_store::Store;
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

#[test]
fn registry_routes_python_go_and_ruby() {
    let registry = ParserRegistry::new();
    for path in [
        "pkg/models.py",
        "pkg/models.pyi",
        "pkg/user.go",
        "app/user.rb",
        "tasks/build.rake",
    ] {
        assert!(registry.supports(path), "expected {path} to be supported");
    }
    assert_eq!(
        registry.plugin_for(Language::Python).map(|p| p.name()),
        Some("python")
    );
    assert_eq!(
        registry.plugin_for(Language::Go).map(|p| p.name()),
        Some("go")
    );
    assert_eq!(
        registry.plugin_for(Language::Ruby).map(|p| p.name()),
        Some("ruby")
    );
    assert_eq!(Language::from_name("python"), Some(Language::Python));
    assert_eq!(Language::from_name("go"), Some(Language::Go));
    assert_eq!(Language::from_name("ruby"), Some(Language::Ruby));
}

#[test]
fn python_language_contract_matches_snapshot() {
    let actual = language_snapshot(
        "python",
        &["pkg/__init__.py", "pkg/models.py"],
        Language::Python,
    );
    assert_contract_matches("languages/python.json", &actual);

    let (_, parsed) = parse_fixture("python", "pkg/models.py", Language::Python);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

    let user = by_id("pkg/models.py::User#class").expect("User class");
    let user_meta = user.metadata.as_ref().unwrap();
    assert_eq!(user_meta["docstring"], "A user record.");
    assert_eq!(user_meta["slots"], json!(["id", "name"]));
    assert_eq!(user_meta["bases"][0], "BaseModel");
    assert_eq!(user_meta["exported"], true);
    assert_eq!(user_meta["typeRefs"], json!(["User"]));

    // Property getter + setter share an id and are line-disambiguated.
    let display: Vec<_> = parsed
        .symbols
        .iter()
        .filter(|s| s.name == "display_name" && s.kind == "method")
        .collect();
    assert_eq!(display.len(), 2);
    assert!(display[0].symbol_id.contains(":L"));
    assert_ne!(display[0].symbol_id, display[1].symbol_id);
    assert_eq!(
        display[1].metadata.as_ref().unwrap()["propertyAccessor"],
        "setter"
    );

    // Nested class and instance attributes (deduped against class attrs).
    assert!(parsed
        .symbols
        .iter()
        .any(|s| s.symbol_id == "pkg/models.py::User::Meta#class"));
    assert!(parsed
        .symbols
        .iter()
        .any(|s| s.symbol_id == "pkg/models.py::User::name#property"));
    assert!(parsed
        .symbols
        .iter()
        .any(|s| s.symbol_id == "pkg/models.py::User::email#property"));

    let helper = by_id("pkg/models.py::helper#function").expect("helper");
    assert_eq!(
        helper.metadata.as_ref().unwrap()["typeRefs"],
        json!(["User"])
    );
    assert_eq!(
        helper.metadata.as_ref().unwrap()["is_entry_point"],
        "name_main"
    );

    let internal = by_id("pkg/models.py::_internal_cache#variable").expect("cache");
    assert_eq!(internal.metadata.as_ref().unwrap()["visibility"], "private");
    assert!(internal
        .metadata
        .as_ref()
        .unwrap()
        .get("exported")
        .is_none());

    // Module-level call sites create the synthetic `<module>` symbol.
    let module = parsed
        .symbols
        .iter()
        .find(|s| s.name == "<module>")
        .expect("synthetic module symbol");
    assert_eq!(module.kind, "function");
    assert_eq!(module.metadata.as_ref().unwrap()["synthetic"], true);

    // Calls projected from metadata include getattr and dict dispatch sites.
    let helper_idx = parsed
        .symbols
        .iter()
        .position(|s| s.symbol_id == "pkg/models.py::helper#function")
        .unwrap();
    let helper_calls: Vec<&str> = parsed
        .calls
        .iter()
        .filter(|c| c.caller_index == Some(helper_idx))
        .map(|c| c.callee.as_str())
        .collect();
    assert!(helper_calls.contains(&"normalize"), "{helper_calls:?}");
    assert!(helper_calls.contains(&"make_user"), "{helper_calls:?}");
    assert!(helper_calls.contains(&"remove_user"), "{helper_calls:?}");

    let specs: Vec<&str> = parsed
        .imports
        .iter()
        .map(|i| i.specifier.as_str())
        .collect();
    assert!(specs.contains(&"os.path"));
    assert!(specs.contains(&"typing"));
    assert!(specs.contains(&"myapp.services"));
}

#[test]
fn go_language_contract_matches_snapshot() {
    let actual = language_snapshot("go", &["pkg/models/user.go"], Language::Go);
    assert_contract_matches("languages/go.json", &actual);

    let (_, parsed) = parse_fixture("go", "pkg/models/user.go", Language::Go);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

    let user = by_id("pkg/models/user.go::User#class").expect("User struct");
    assert_eq!(user.metadata.as_ref().unwrap()["exported"], 1);
    assert_eq!(user.metadata.as_ref().unwrap()["embeds"][0], "Base");

    let full_name = by_id("pkg/models/user.go::User::FullName#method").expect("receiver method");
    assert_eq!(full_name.fqn.as_deref(), Some("models.User.FullName"));
    let user_idx = parsed
        .symbols
        .iter()
        .position(|s| s.symbol_id == "pkg/models/user.go::User#class")
        .unwrap();
    assert_eq!(full_name.parent_index, Some(user_idx));

    let repo = by_id("pkg/models/user.go::Repository#interface").expect("interface");
    assert_eq!(repo.kind, "interface");
    assert!(by_id("pkg/models/user.go::Repository::FindByID#method").is_some());
    assert!(by_id("pkg/models/user.go::Repository::Save#method").is_some());

    let specs: Vec<&str> = parsed
        .imports
        .iter()
        .map(|i| i.specifier.as_str())
        .collect();
    assert_eq!(specs, vec!["fmt", "github.com/sirupsen/logrus"]);
    assert!(parsed.calls.is_empty(), "Go plugin emits no call edges");
    // Type aliases (`type Alias = string`) are skipped, matching TS.
    assert!(!parsed.symbols.iter().any(|s| s.name == "Alias"));
}

#[test]
fn go_method_before_receiver_type_persists_parent_id() {
    let rel = "pkg/models/method_before_type.go";
    let source_path = fixture_path("languages/go").join(rel);
    let source = fs::read_to_string(&source_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", source_path.display()));

    let registry = ParserRegistry::new();
    let extracted = registry.parse_file(rel, &source).unwrap().expect("go file");
    let user_idx = extracted
        .symbols
        .iter()
        .position(|s| s.symbol_id == "pkg/models/method_before_type.go::User#class")
        .expect("User struct");
    let label_idx = extracted
        .symbols
        .iter()
        .position(|s| s.symbol_id == "pkg/models/method_before_type.go::User::Label#method")
        .expect("Label method");
    let name_idx = extracted
        .symbols
        .iter()
        .position(|s| s.symbol_id == "pkg/models/method_before_type.go::User::Name#property")
        .expect("Name field");

    // Source declares Label() before User; emission must be parent-first so
    // persistence keeps the parent_id links.
    assert!(user_idx < label_idx, "receiver type must precede method");
    assert!(user_idx < name_idx, "receiver type must precede field");
    assert_eq!(extracted.symbols[label_idx].parent_index, Some(user_idx));
    assert_eq!(extracted.symbols[name_idx].parent_index, Some(user_idx));

    let store = Store::open_in_memory().unwrap();
    store.persist_extracted_file(&extracted, None).unwrap();
    let file = store
        .get_file_by_path(rel)
        .unwrap()
        .expect("persisted file row");
    let persisted = store.get_symbols_by_file(file.id).unwrap();

    let user = persisted
        .iter()
        .find(|s| s.symbol_id == "pkg/models/method_before_type.go::User#class")
        .expect("persisted User");
    let label = persisted
        .iter()
        .find(|s| s.symbol_id == "pkg/models/method_before_type.go::User::Label#method")
        .expect("persisted Label");
    let name = persisted
        .iter()
        .find(|s| s.symbol_id == "pkg/models/method_before_type.go::User::Name#property")
        .expect("persisted Name");

    assert_eq!(label.parent_id, Some(user.id));
    assert_eq!(name.parent_id, Some(user.id));
}

#[test]
fn ruby_language_contract_matches_snapshot() {
    let actual = language_snapshot("ruby", &["app/models/user.rb"], Language::Ruby);
    assert_contract_matches("languages/ruby.json", &actual);

    let (_, parsed) = parse_fixture("ruby", "app/models/user.rb", Language::Ruby);
    let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);

    let user = by_id("app/models/user.rb::User#class").expect("User class");
    let meta = user.metadata.as_ref().unwrap();
    assert_eq!(meta["extends"], "ApplicationRecord");
    assert_eq!(meta["includes"][0], "Comparable");
    assert_eq!(meta["extends_modules"][0], "ClassMethods");
    assert_eq!(meta["prepends"][0], "Trackable");

    let load = by_id("app/models/user.rb::User::self.load#method").expect("self.load");
    assert_eq!(load.name, "self.load");
    assert_eq!(load.metadata.as_ref().unwrap()["static"], true);
    assert_eq!(load.fqn.as_deref(), Some("User.self.load"));

    assert!(parsed
        .symbols
        .iter()
        .any(|s| s.kind == "property" && s.name == "name"));
    assert!(by_id("app/models/user.rb::User::VERSION#constant").is_some());
    assert!(by_id("app/models/user.rb::Concerns::Searchable#namespace").is_some());
    assert!(by_id("app/models/user.rb::top_fn#function").is_some());
    assert!(by_id("app/models/user.rb::TOP_CONST#constant").is_some());

    let specs: Vec<&str> = parsed
        .imports
        .iter()
        .map(|i| i.specifier.as_str())
        .collect();
    assert!(specs.contains(&"json"));
    assert!(specs.contains(&"../services/greeter"));
    assert_eq!(specs.iter().filter(|s| **s == "json").count(), 2);
    assert!(parsed.calls.is_empty(), "Ruby plugin emits no call edges");
}
