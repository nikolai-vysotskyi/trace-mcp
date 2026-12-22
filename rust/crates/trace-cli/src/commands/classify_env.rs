// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace classify-env <file>` — classify `.env`-shaped files exactly like
//! `src/utils/env-classifier.ts`.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde_json::Value;
use trace_core::{normalize_abs, Result, TraceError};

fn is_env_filename(base: &str) -> bool {
    let lower = base.to_ascii_lowercase();
    if lower.ends_with(".env") {
        return true;
    }
    // `.env.<suffix>` where suffix is [a-zA-Z0-9._-]+ and the whole match is
    // anchored at the end of the filename.
    let mut search_end = lower.len();
    while let Some(idx) = lower[..search_end].rfind(".env.") {
        let rest = &lower[idx + 5..];
        if !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return true;
        }
        search_end = idx;
    }
    false
}

fn is_env_template(base: &str) -> bool {
    let lower = base.to_ascii_lowercase();
    for keyword in [
        "example",
        "examples",
        "sample",
        "samples",
        "template",
        "templates",
        "dist",
        "default",
        "defaults",
        "doc",
        "docs",
    ] {
        let suffix = format!(".env.{keyword}");
        if lower.ends_with(&suffix) {
            return true;
        }
    }
    false
}

fn detect_managed_emitter(head: &str) -> Option<String> {
    let mut limit = head.len().min(512);
    while limit > 0 && !head.is_char_boundary(limit) {
        limit -= 1;
    }
    let sample = &head[..limit];
    for raw_line in sample.split('\n') {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let rest = line.strip_prefix('#')?.trim_start();
        let rest = rest.strip_prefix("Managed by")?;
        let rest = rest.trim_start();
        let emitter: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
            .collect();
        if emitter.is_empty() {
            return None;
        }
        // Word boundary: next char must not be word char (it can't be by the
        // take_while above), and allowlist is closed.
        return if emitter == "trace-mcp" {
            Some(emitter)
        } else {
            None
        };
    }
    None
}

pub struct EnvClassification {
    pub tier: &'static str,
    pub reasons: Vec<String>,
}

pub fn classify_env_file(abs_path: &Path, head: Option<&str>) -> EnvClassification {
    let base = abs_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();

    if !is_env_filename(&base) {
        return EnvClassification {
            tier: "not-env",
            reasons: vec!["filename does not match .env pattern".to_string()],
        };
    }
    if is_env_template(&base) {
        return EnvClassification {
            tier: "template",
            reasons: vec![format!("filename matches template allowlist ({base})")],
        };
    }
    if let Some(head) = head {
        if let Some(emitter) = detect_managed_emitter(head) {
            return EnvClassification {
                tier: "managed",
                reasons: vec![format!("header declares trusted emitter \"{emitter}\"")],
            };
        }
    }
    EnvClassification {
        tier: "user-secret",
        reasons: vec![
            "no template name, no trusted-emitter header — treat as user secret".to_string(),
        ],
    }
}

pub fn run(file: String) -> Result<i32> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let abs = normalize_abs(&cwd.join(file));
    let mut head: Option<String> = None;
    if let Ok(mut f) = File::open(&abs) {
        let mut buf = [0u8; 512];
        if let Ok(n) = f.read(&mut buf) {
            head = Some(String::from_utf8_lossy(&buf[..n]).into_owned());
        }
    }
    let classification = classify_env_file(&abs, head.as_deref());
    let reasons = serde_json::to_string(&classification.reasons)
        .map_err(|e| TraceError::Parse(e.to_string()))?;
    let tier =
        serde_json::to_string(classification.tier).map_err(|e| TraceError::Parse(e.to_string()))?;
    // Exact TS key order: `{ tier, reasons }` (single-line JSON).
    println!("{{\"tier\":{tier},\"reasons\":{reasons}}}");
    let _ = Value::Null;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_examples_and_managed() {
        let env = classify_env_file(Path::new(".env"), Some("KEY=value\n"));
        assert_eq!(env.tier, "user-secret");
        let tmpl = classify_env_file(Path::new("/x/.env.example"), None);
        assert_eq!(tmpl.tier, "template");
        assert_eq!(
            tmpl.reasons,
            vec!["filename matches template allowlist (.env.example)"]
        );
        let managed = classify_env_file(
            Path::new("/x/.env"),
            Some("# Managed by trace-mcp\nPATH=1\n"),
        );
        assert_eq!(managed.tier, "managed");
        let not_env = classify_env_file(Path::new("/x/README.md"), None);
        assert_eq!(not_env.tier, "not-env");
        let untrusted = classify_env_file(Path::new("/x/.env"), Some("# Managed by attacker\n"));
        assert_eq!(untrusted.tier, "user-secret");
    }

    #[test]
    fn handles_multibyte_and_invalid_utf8_at_512_byte_scan_boundary() {
        let mut head = "a".repeat(511);
        head.push('é');
        head.push_str(&"b".repeat(600));
        let result = classify_env_file(Path::new("/x/.env"), Some(&head));
        assert_eq!(result.tier, "user-secret");
        let head_invalid = format!("{}é", "x".repeat(511));
        let result = classify_env_file(Path::new("/x/.env"), Some(&head_invalid));
        assert_eq!(result.tier, "user-secret");
    }
}
