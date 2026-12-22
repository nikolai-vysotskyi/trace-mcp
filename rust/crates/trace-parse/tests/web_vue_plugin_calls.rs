// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Regression tests for Vue SFC call-site attribution (review item on
//! WP-E2), exercising the shared Vue language plugin.

use trace_parse::vue::VuePlugin;
use trace_parse::LanguagePlugin;

#[test]
fn plain_script_calls_remap_caller_index() {
    let source = "<template><div/></template>\n<script lang=\"ts\">\nfunction alpha() { beta(); }\nfunction beta() { return 1; }\n</script>\n";
    let parsed = VuePlugin.parse("src/App.vue", source).unwrap();
    let alpha_idx = parsed
        .symbols
        .iter()
        .position(|s| s.name == "alpha")
        .expect("alpha symbol");
    let beta_idx = parsed
        .symbols
        .iter()
        .position(|s| s.name == "beta")
        .expect("beta symbol");
    assert!(alpha_idx > 0, "component symbol occupies index 0");
    let call = parsed
        .calls
        .iter()
        .find(|c| c.callee == "beta")
        .expect("beta call site");
    assert_eq!(call.caller_index, Some(alpha_idx));
    assert_ne!(call.caller_index, Some(beta_idx));
    assert_eq!(call.line, 3);
}

#[test]
fn setup_calls_attribute_to_setup_module_symbol() {
    let source = "<template><div/></template>\n<script setup lang=\"ts\">\nconst value = useThing();\n</script>\n";
    let parsed = VuePlugin.parse("src/App.vue", source).unwrap();
    let module_idx = parsed
        .symbols
        .iter()
        .position(|s| s.symbol_id == "src/App.vue::__module___setup#namespace")
        .expect("setup module symbol");
    let call = parsed
        .calls
        .iter()
        .find(|c| c.callee == "useThing")
        .expect("useThing call site");
    assert_eq!(call.caller_index, Some(module_idx));
    assert_eq!(call.line, 3);
}
