// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace consent grant|revoke|list` — outbound LLM provider consent records.

use std::collections::BTreeMap;
use std::fs;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::paths::{atomic_write_json, ensure_global_dirs, now_iso8601, Paths};

pub const REMOTE_PROVIDERS: &[&str] = &[
    "openai",
    "anthropic",
    "gemini",
    "voyage",
    "vertex",
    "azure",
    "mistral",
    "deepseek",
    "groq",
    "openrouter",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConsentRecord {
    pub granted_at: String,
    pub granted_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConsentFile {
    version: u32,
    providers: BTreeMap<String, ConsentRecord>,
}

fn empty_file() -> ConsentFile {
    ConsentFile {
        version: 1,
        providers: BTreeMap::new(),
    }
}

fn load(paths: &Paths) -> ConsentFile {
    let Ok(raw) = fs::read_to_string(&paths.consent_path) else {
        return empty_file();
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return empty_file();
    };
    if value.get("version").and_then(Value::as_u64) != Some(1) {
        return empty_file();
    }
    let Some(providers) = value.get("providers") else {
        return empty_file();
    };
    let providers = serde_json::from_value(providers.clone()).unwrap_or_default();
    ConsentFile {
        version: 1,
        providers,
    }
}

fn save(paths: &Paths, file: &ConsentFile) -> Result<(), String> {
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    let value = serde_json::to_value(file).map_err(|e| e.to_string())?;
    atomic_write_json(&paths.consent_path, &value, Some(0o600)).map_err(|e| e.to_string())
}

pub fn grant(paths: &Paths, provider: &str) -> Result<i32, String> {
    let lower = provider.to_ascii_lowercase();
    if !REMOTE_PROVIDERS.contains(&lower.as_str()) {
        eprintln!(
            "warning: \"{provider}\" is not in the known-providers list ({}). Recording anyway.",
            REMOTE_PROVIDERS.join(", ")
        );
    }
    let mut file = load(paths);
    let record = ConsentRecord {
        granted_at: now_iso8601(),
        granted_by: "cli".to_string(),
    };
    file.providers.insert(lower.clone(), record.clone());
    save(paths, &file)?;
    println!("Granted consent for {lower} at {}", record.granted_at);
    Ok(0)
}

pub fn revoke(paths: &Paths, provider: &str) -> Result<i32, String> {
    let lower = provider.to_ascii_lowercase();
    let mut file = load(paths);
    if file.providers.remove(&lower).is_none() {
        eprintln!("No consent record for {provider}");
        return Ok(1);
    }
    save(paths, &file)?;
    println!("Revoked consent for {provider}");
    Ok(0)
}

pub fn list(paths: &Paths, json_output: bool) -> Result<i32, String> {
    let file = load(paths);
    if json_output {
        let providers: Map<String, Value> = file
            .providers
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    json!({ "granted_at": v.granted_at, "granted_by": v.granted_by }),
                )
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Object(providers)).map_err(|e| e.to_string())?
        );
        return Ok(0);
    }
    if file.providers.is_empty() {
        println!(
            "No consent records yet. Local providers (ollama / onnx / lmstudio / llama-cpp) never need consent; remote providers do."
        );
        return Ok(0);
    }
    for (provider, record) in &file.providers {
        println!(
            "  {:<12} granted {} (by {})",
            provider, record.granted_at, record.granted_by
        );
    }
    Ok(0)
}
