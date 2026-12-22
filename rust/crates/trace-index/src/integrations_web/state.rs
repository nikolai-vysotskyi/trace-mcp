// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! State-management integration: Zustand stores and Redux Toolkit slices.

use regex::Regex;
use serde_json::json;
use trace_core::Language;

use super::model::{FileExtraction, WebRoute};

fn ts_or_js(language: Language) -> bool {
    matches!(language, Language::TypeScript | Language::JavaScript)
}

fn extract_paren_body(source: &str, start: usize) -> String {
    let bytes = source.as_bytes();
    let mut depth = 1i32;
    let mut i = start;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    if i > start + 1 {
        source[start..i - 1].to_string()
    } else {
        String::new()
    }
}

fn extract_brace_body(source: &str, start: usize) -> String {
    let bytes = source.as_bytes();
    let mut s = start.min(bytes.len());
    while s < bytes.len() && bytes[s] != b'{' {
        s += 1;
    }
    if s >= bytes.len() {
        return String::new();
    }
    let mut depth = 1i32;
    let mut i = s + 1;
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    if i > s + 1 {
        source[s + 1..i - 1].to_string()
    } else {
        String::new()
    }
}

#[derive(Default)]
struct ZustandStore {
    name: String,
    state_fields: Vec<String>,
    actions: Vec<String>,
}

fn extract_zustand_stores(source: &str) -> Vec<ZustandStore> {
    let re = Regex::new(
        r"(?:export\s+)?(?:const|let)\s+(use\w+Store|\w+Store)\s*=\s*create(?:<[^>]+>)?(?:\(\))?\s*\(",
    )
    .unwrap();
    let mut stores = Vec::new();
    for cap in re.captures_iter(source) {
        let whole = cap.get(0).unwrap();
        let store_name = cap[1].to_string();
        let start_pos = whole.end();
        let body = extract_paren_body(source, start_pos);

        let mut state_fields = Vec::new();
        let prop_re = Regex::new(r"(\w+)\s*:\s*").unwrap();
        for prop in prop_re.captures_iter(&body) {
            let end = prop.get(0).unwrap().end();
            let rest = body[end..].trim_start();
            let rest = rest
                .strip_prefix("async")
                .map(|r| r.trim_start())
                .unwrap_or(rest);
            if rest.starts_with('(') {
                continue;
            }
            let name = prop[1].to_string();
            if !["set", "get", "subscribe", "getState", "setState", "destroy"]
                .contains(&name.as_str())
                && !state_fields.contains(&name)
            {
                state_fields.push(name);
            }
        }

        let mut actions = Vec::new();
        let action_re = Regex::new(r"(\w+)\s*:\s*(?:async\s+)?\([^)]*\)\s*=>").unwrap();
        for action in action_re.captures_iter(&body) {
            let name = action[1].to_string();
            if !actions.contains(&name) {
                actions.push(name);
            }
        }

        stores.push(ZustandStore {
            name: store_name,
            state_fields,
            actions,
        });
    }
    stores
}

#[derive(Default)]
struct ReduxSlice {
    name: String,
    var_name: String,
    reducers: Vec<String>,
    initial_state_fields: Vec<String>,
}

fn extract_redux_slices(source: &str) -> Vec<ReduxSlice> {
    let re =
        Regex::new(r"(?:export\s+)?(?:const|let)\s+(\w+)\s*=\s*createSlice\s*\(\s*\{").unwrap();
    let mut slices = Vec::new();
    for cap in re.captures_iter(source) {
        let whole = cap.get(0).unwrap();
        let var_name = cap[1].to_string();
        let start_pos = whole.end() - 1;
        let body = extract_brace_body(source, start_pos);

        let name = Regex::new(r#"name\s*:\s*['"]([^'"]+)['"]"#)
            .unwrap()
            .captures(&body)
            .map(|c| c[1].to_string())
            .unwrap_or_else(|| var_name.trim_end_matches("Slice").to_string());

        let mut reducers = Vec::new();
        if let Some(rm) = Regex::new(r"reducers\s*:\s*\{").unwrap().find(&body) {
            let brace_start = rm.start() + "reducers".len();
            let reducers_body = extract_brace_body(&body, brace_start);
            let reducer_re = Regex::new(r"(\w+)\s*(?::\s*\(|\s*\([^)]*\))").unwrap();
            for r in reducer_re.captures_iter(&reducers_body) {
                let r_name = r[1].to_string();
                if !["state", "action", "payload", "type"].contains(&r_name.as_str())
                    && !reducers.contains(&r_name)
                {
                    reducers.push(r_name);
                }
            }
        }

        let mut initial_state_fields = Vec::new();
        if let Some(sm) = Regex::new(r"initialState\s*:\s*\{").unwrap().find(&body) {
            let brace_start = sm.start() + "initialState".len();
            let state_body = extract_brace_body(&body, brace_start);
            let field_re = Regex::new(r"(\w+)\s*:").unwrap();
            for f in field_re.captures_iter(&state_body) {
                initial_state_fields.push(f[1].to_string());
            }
        }

        slices.push(ReduxSlice {
            name,
            var_name,
            reducers,
            initial_state_fields,
        });
    }
    slices
}

fn extract_dispatches(source: &str) -> Vec<String> {
    let mut dispatches = Vec::new();
    let re1 = Regex::new(r"dispatch\(\s*(\w+)\s*\(").unwrap();
    for cap in re1.captures_iter(source) {
        if !dispatches.contains(&cap[1].to_string()) {
            dispatches.push(cap[1].to_string());
        }
    }
    let re2 = Regex::new(r"dispatch\(\s*\w+\.actions\.(\w+)").unwrap();
    for cap in re2.captures_iter(source) {
        if !dispatches.contains(&cap[1].to_string()) {
            dispatches.push(cap[1].to_string());
        }
    }
    dispatches
}

pub fn extract_zustand_redux(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    let mut routes: Vec<WebRoute> = Vec::new();
    let mut framework_role: Option<String> = None;

    let stores = extract_zustand_stores(source);
    if !stores.is_empty() {
        framework_role = Some("zustand_store".into());
        for store in stores {
            routes.push(WebRoute {
                method: "STORE".into(),
                uri: format!("zustand:{}", store.name),
                handler: Some(store.name),
                metadata: Some(json!({
                    "stateFields": store.state_fields,
                    "actions": store.actions,
                })),
                ..Default::default()
            });
        }
    }

    let slices = extract_redux_slices(source);
    if !slices.is_empty() {
        framework_role = Some("redux_slice".into());
        for slice in slices {
            routes.push(WebRoute {
                method: "SLICE".into(),
                uri: format!("redux:{}", slice.name),
                handler: Some(slice.var_name),
                metadata: Some(json!({
                    "reducers": slice.reducers,
                    "initialStateFields": slice.initial_state_fields,
                })),
                ..Default::default()
            });
        }
    }

    for dispatch in extract_dispatches(source) {
        routes.push(WebRoute {
            method: "DISPATCH".into(),
            uri: format!("action:{dispatch}"),
            ..Default::default()
        });
    }

    if routes.is_empty() {
        return FileExtraction::default();
    }
    FileExtraction {
        framework_role,
        routes,
        ..Default::default()
    }
}
