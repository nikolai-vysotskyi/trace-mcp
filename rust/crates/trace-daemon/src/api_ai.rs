// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! AI REST API: Ask, Ask Sessions, and the Benchmark Lab (WAVE D).
//!
//! Mirrors the TypeScript daemon contract (`src/cli.ts` ask/benchmark-lab
//! handlers, `src/api/ask-sessions-routes*.ts`, `src/ai/ask-shared.ts`,
//! `src/benchmark-lab/*.ts`):
//!
//! - `POST /api/ask` (SSE), `GET /api/ask/provider`
//! - `GET`/`POST /api/ask/sessions`, `GET`/`DELETE /api/ask/sessions/:id`,
//!   `POST /api/ask/sessions/:id/messages` (SSE),
//!   `POST /api/ask/sessions/:id/slash`
//! - `GET /api/benchmark-lab/arms|fixtures|runs|export`,
//!   `POST /api/benchmark-lab/run`
//!
//! Storage:
//! - chat sessions/messages: `<data_dir>/chat.db` (SQLite, WAL, 0600)
//! - benchmark runs: `<data_dir>/benchmark-runs/<run_id>.json` (atomic write)
//!
//! Deliberate divergences (documented in `docs/rust-daemon.md`):
//! - No HTTP/TLS client is linked into this crate yet, so the LLM streaming
//!   transport is unavailable: provider resolution, context retrieval and the
//!   SSE envelope/phases are implemented and the stream ends with an explicit
//!   `error` event naming the resolved provider. `POST /api/ask` and the
//!   session message endpoint therefore never persist an assistant turn.
//! - Benchmark Lab token counts use `trace_token::estimate_tokens`
//!   (deterministic fixed-point estimate) instead of exact `o200k_base`
//!   tokenization; the markdown export wording is unchanged.
//! - `/scan` slash command: the Rust `scan_security` tool is not ported yet;
//!   its error is rendered with the same `**Error:** …` markdown shape.

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params_from_iter, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::daemon::{ProjectRuntime, ProjectStatus, State};
use crate::http::{self, HttpRequest, HttpResponse, SseStream};
use crate::time::{iso8601_now, now_ms, uuid_v4};

// ── Constants ────────────────────────────────────────────────────────────

const CHAT_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS chat_sessions (
  id           TEXT PRIMARY KEY,
  project_root TEXT NOT NULL,
  title        TEXT NOT NULL DEFAULT '',
  created_at   INTEGER NOT NULL,
  last_msg_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS chat_messages (
  id               TEXT PRIMARY KEY,
  session_id       TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
  role             TEXT NOT NULL CHECK(role IN ('user','assistant')),
  content          TEXT NOT NULL,
  context_envelope TEXT,
  created_at       INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_chat_messages_session ON chat_messages(session_id, created_at);
CREATE INDEX IF NOT EXISTS idx_chat_sessions_project ON chat_sessions(project_root, last_msg_at DESC);
"#;

const LAB_MODEL_NAME: &str = "claude-opus-5-5";
const LAB_INPUT_USD_PER_MTOK: f64 = 4.0;
const LAB_SCHEMA_VERSION: i64 = 1;
const LAB_BATTERY_SOURCE: &str = "tests/recall-harness/fixtures";
const BENCHMARK_RUNS_DIRNAME: &str = "benchmark-runs";
const FIXTURES_DIR_LABEL: &str = "tests/recall-harness/fixtures";

/// Pinned recall-harness battery, embedded at build time (same eight files the
/// TS runner reads from `tests/recall-harness/fixtures`).
const FIXTURE_SOURCES: &[(&str, &str)] = &[
    (
        "01-search-indexer-entry-point.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/recall-harness/fixtures/01-search-indexer-entry-point.json"
        )),
    ),
    (
        "02-search-gather-context.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/recall-harness/fixtures/02-search-gather-context.json"
        )),
    ),
    (
        "03-search-decision-store.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/recall-harness/fixtures/03-search-decision-store.json"
        )),
    ),
    (
        "04-search-pack-context.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/recall-harness/fixtures/04-search-pack-context.json"
        )),
    ),
    (
        "05-context-ask-shared.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/recall-harness/fixtures/05-context-ask-shared.json"
        )),
    ),
    (
        "06-context-pipeline.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/recall-harness/fixtures/06-context-pipeline.json"
        )),
    ),
    (
        "07-decisions-fts-search.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/recall-harness/fixtures/07-decisions-fts-search.json"
        )),
    ),
    (
        "08-decisions-tag-filter.json",
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../tests/recall-harness/fixtures/08-decisions-tag-filter.json"
        )),
    ),
];

// ── Route matching + dispatch ───────────────────────────────────────────

/// Match the WAVE D route table and handle the request (writing the response,
/// including SSE streams, directly to `writer`). Returns true when the request
/// belongs to this module's surface; false lets the caller fall through to its
/// empty-404 default.
pub(crate) fn route_if_match(
    state: &Arc<State>,
    request: &HttpRequest,
    writer: &mut TcpStream,
) -> bool {
    let method = request.method.as_str();
    let path = request.path.as_str();

    let outcome: Option<Result<HttpResponse, String>> = match (method, path) {
        ("GET", "/api/ask/provider") => Some(handle_ask_provider(state, request)),
        ("POST", "/api/ask") => {
            handle_ask(state, request, writer);
            return true;
        }
        ("GET", "/api/ask/sessions") => Some(handle_list_sessions(state, request)),
        ("POST", "/api/ask/sessions") => Some(handle_create_session(state, request)),
        ("GET", "/api/benchmark-lab/arms") => {
            Some(Ok(HttpResponse::json(200, &json!({ "arms": lab_arms() }))))
        }
        ("GET", "/api/benchmark-lab/fixtures") => Some(handle_lab_fixtures()),
        ("GET", "/api/benchmark-lab/runs") => Some(handle_lab_runs(state, request)),
        ("GET", "/api/benchmark-lab/export") => Some(handle_lab_export(state, request)),
        ("POST", "/api/benchmark-lab/run") => Some(handle_lab_run(state, request)),
        _ => None,
    };
    if let Some(outcome) = outcome {
        write_outcome(writer, outcome);
        return true;
    }

    // Dynamic session routes: /api/ask/sessions/:id[/messages|/slash]
    if let Some(rest) = path.strip_prefix("/api/ask/sessions/") {
        let mut parts = rest.split('/');
        let raw_id = parts.next().unwrap_or("");
        let tail = parts.next();
        let extra = parts.next();
        if raw_id.is_empty() || extra.is_some() {
            return false;
        }
        let session_id = http::percent_decode(raw_id, true);
        match (method, tail) {
            ("GET", None) => {
                write_outcome(writer, handle_get_session(state, &session_id));
                return true;
            }
            ("DELETE", None) => {
                write_outcome(writer, handle_delete_session(state, &session_id));
                return true;
            }
            ("POST", Some("messages")) => {
                handle_post_message(state, request, writer, &session_id);
                return true;
            }
            ("POST", Some("slash")) => {
                write_outcome(writer, handle_post_slash(state, request, &session_id));
                return true;
            }
            _ => return false,
        }
    }
    false
}

fn write_outcome(writer: &mut TcpStream, outcome: Result<HttpResponse, String>) {
    let response = match outcome {
        Ok(response) => response,
        Err(message) => HttpResponse::json(500, &json!({ "error": message })),
    };
    let _ = http::write_response(writer, &response);
}

fn json_error(status: u16, message: impl Into<String>) -> HttpResponse {
    HttpResponse::json(status, &json!({ "error": message.into() }))
}

fn basename(root: &str) -> String {
    Path::new(root)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| root.to_string())
}

// ── Project resolution with `requireReady` ───────────────────────────────

struct ResolutionError {
    status: u16,
    reason: &'static str,
    message: String,
    retry_after: Option<u32>,
}

fn resolution_error_response(error: ResolutionError) -> HttpResponse {
    let mut response = HttpResponse::json(
        error.status,
        &json!({ "error": error.message, "reason": error.reason }),
    );
    if let Some(seconds) = error.retry_after {
        response.set_header("Retry-After", seconds.to_string());
    }
    response
}

/// Mirror of TS `resolveProjectForRest(root, { requireReady: true })`.
fn resolve_project_for_ask(
    state: &Arc<State>,
    root: &str,
) -> Result<Arc<ProjectRuntime>, ResolutionError> {
    if let Some(runtime) = state.runtime_by_root(root) {
        if runtime.status() != ProjectStatus::Ready {
            return Err(ResolutionError {
                status: 503,
                reason: "indexing",
                message: format!(
                    "\"{}\" is still indexing — try again in a few seconds.",
                    basename(root)
                ),
                retry_after: Some(3),
            });
        }
        return Ok(runtime);
    }
    let Some(entry_root) = state.registry.root_for(root) else {
        return Err(ResolutionError {
            status: 404,
            reason: "not_registered",
            message: format!(
                "\"{}\" isn't registered with this daemon. Add it from the app's project list.",
                basename(root)
            ),
            retry_after: None,
        });
    };
    if !Path::new(&entry_root).exists() {
        return Err(ResolutionError {
            status: 404,
            reason: "folder_missing",
            message: format!(
                "\"{}\"'s folder no longer exists on disk. Remove it from the project list.",
                basename(&entry_root)
            ),
            retry_after: None,
        });
    }
    let load_root = entry_root.clone();
    state.spawn_bg(move |bg_state| {
        let _ = bg_state.load_project(&load_root);
    });
    Err(ResolutionError {
        status: 503,
        reason: "loading",
        message: format!("Loading \"{}\"…", basename(&entry_root)),
        retry_after: Some(5),
    })
}

// ── Config loading (AI section only) ─────────────────────────────────────

#[derive(Debug, Clone)]
struct AiConfig {
    enabled: bool,
    provider: String,
    features_inference: bool,
    base_url: Option<String>,
    api_key: Option<String>,
    inference_model: Option<String>,
    vertex_project: Option<String>,
    vertex_location: Option<String>,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "onnx".into(),
            features_inference: true,
            base_url: None,
            api_key: None,
            inference_model: None,
            vertex_project: None,
            vertex_location: None,
        }
    }
}

/// Strip `//` line comments (respecting strings) and trailing commas, like
/// TS `stripJsonComments`.
fn strip_json_comments(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '"' {
            out.push('"');
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    out.push(chars[i]);
                    out.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                out.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                out.push('"');
                i += 1;
            }
            continue;
        }
        if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    // Remove trailing commas before } or ].
    let trailing = Regex::new(r",(\s*[}\]])").expect("trailing comma regex");
    trailing.replace_all(&out, "$1").into_owned()
}

fn read_json_file(path: &Path) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    let stripped = strip_json_comments(&raw);
    serde_json::from_str::<Value>(&stripped).ok()
}

fn merge_objects(base: &mut Map<String, Value>, overlay: &Map<String, Value>) {
    for (key, value) in overlay {
        if !value.is_null() {
            base.insert(key.clone(), value.clone());
        }
    }
}

/// Load the merged config (global defaults → per-project global section →
/// local project config) and extract the `ai` block. Only the fields the TS
/// `resolveProvider` reads are modelled.
fn load_ai_config(state: &Arc<State>, project_root: &str) -> AiConfig {
    let mut merged = Map::new();
    let global_path = state.config.data_dir.join(".config.json");
    if let Some(global) = read_json_file(&global_path) {
        if let Some(obj) = global.as_object() {
            let mut defaults = obj.clone();
            if let Some(projects) = obj.get("projects").and_then(Value::as_object) {
                if let Some(section) = projects.get(project_root).and_then(Value::as_object) {
                    merge_objects(&mut defaults, section);
                }
            }
            defaults.remove("projects");
            merged = defaults;
        }
    }
    // Local cosmiconfig-style overrides, walking up from the project root.
    // Stops before the user's home directory (cosmiconfig `stopDir`) and
    // skips the global config documents, so `~/.trace/.config.json` is never
    // misread as a project-local override.
    let search_places = [
        ".trace/.config.json",
        ".trace.json",
        ".trace-mcp/.config.json",
        ".trace-mcp.json",
        ".trace-mcp",
        ".config/trace.json",
        ".config/trace-mcp.json",
    ];
    let stop_dir = trace_config::paths::canonical_compare_path(&state.config.home_dir);
    let global_configs = trace_config::paths::global_config_documents(&stop_dir, &global_path);
    let mut dir = trace_config::paths::canonical_compare_path(Path::new(project_root));
    'walk: for _ in 0..32 {
        if dir == stop_dir {
            break;
        }
        for place in search_places {
            let candidate = dir.join(place);
            if candidate.is_file()
                && !trace_config::paths::is_global_config_candidate(&candidate, &global_configs)
            {
                if let Some(local) = read_json_file(&candidate) {
                    if let Some(obj) = local.as_object() {
                        merge_objects(&mut merged, obj);
                        break 'walk;
                    }
                }
            }
        }
        let pkg = dir.join("package.json");
        if pkg.is_file() && !trace_config::paths::is_global_config_candidate(&pkg, &global_configs)
        {
            if let Some(local) = read_json_file(&pkg) {
                if let Some(section) = local.get("trace-mcp").and_then(Value::as_object) {
                    merge_objects(&mut merged, section);
                    break 'walk;
                }
            }
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => break,
        }
    }

    let mut config = AiConfig::default();
    let Some(ai) = merged.get("ai").and_then(Value::as_object) else {
        return config;
    };
    config.enabled = ai.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    config.provider = ai
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("onnx")
        .to_string();
    if let Some(features) = ai.get("features").and_then(Value::as_object) {
        config.features_inference = features
            .get("inference")
            .and_then(Value::as_bool)
            .unwrap_or(true);
    }
    let opt_str = |key: &str| ai.get(key).and_then(Value::as_str).map(str::to_string);
    config.base_url = opt_str("base_url");
    config.api_key = opt_str("api_key");
    config.inference_model = opt_str("inference_model");
    config.vertex_project = opt_str("vertex_project");
    config.vertex_location = opt_str("vertex_location");
    config
}

// ── Provider resolution (TS `resolveProvider` port) ──────────────────────

#[derive(Debug, Clone, Default)]
struct ProviderEnv {
    groq_api_key: Option<String>,
    anthropic_api_key: Option<String>,
    openai_api_key: Option<String>,
    google_access_token: Option<String>,
    google_cloud_project: Option<String>,
    google_cloud_location: Option<String>,
}

impl ProviderEnv {
    fn from_process() -> Self {
        // Preserve empty strings: JS `??` treats "" as set, while truthiness
        // checks in the env branches do not.
        Self {
            groq_api_key: std::env::var("GROQ_API_KEY").ok(),
            anthropic_api_key: std::env::var("ANTHROPIC_API_KEY").ok(),
            openai_api_key: std::env::var("OPENAI_API_KEY").ok(),
            google_access_token: std::env::var("GOOGLE_ACCESS_TOKEN").ok(),
            google_cloud_project: std::env::var("GOOGLE_CLOUD_PROJECT").ok(),
            google_cloud_location: std::env::var("GOOGLE_CLOUD_LOCATION").ok(),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct ProviderOpts {
    model: Option<String>,
    provider: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum ProviderKind {
    OpenAiCompatible {
        provider_name: String,
        base_url: String,
        api_key: String,
        model: String,
    },
    Anthropic {
        api_key: String,
        model: String,
    },
    Vertex {
        access_token: String,
        project: String,
        location: String,
        model: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Provider {
    name: String,
    kind: ProviderKind,
}

fn js_truthy(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

/// TS `pick(v, fallback)`: whitespace-only strings are treated as unset.
fn pick(value: Option<&str>, fallback: &str) -> String {
    match value {
        Some(v) if !v.trim().is_empty() => v.to_string(),
        _ => fallback.to_string(),
    }
}

fn resolve_provider(
    opts: &ProviderOpts,
    config: Option<&AiConfig>,
    env: &ProviderEnv,
) -> Result<Provider, String> {
    let explicit = opts.provider.as_deref();
    if let Some(cfg) = config {
        if cfg.enabled && !cfg.features_inference {
            return Err(
                "AI inference is disabled in settings (ai.features.inference = false). Enable it to use Ask."
                    .to_string(),
            );
        }
    }

    let model_opt = opts.model.as_deref();

    // 1. Explicit --provider flag or environment variables.
    if explicit == Some("groq") || (explicit.is_none() && js_truthy(&env.groq_api_key)) {
        let key = env.groq_api_key.clone().unwrap_or_default();
        if key.is_empty() {
            return Err(
                "GROQ_API_KEY environment variable is required for Groq provider".to_string(),
            );
        }
        let model = pick(model_opt, "llama-3.3-70b-versatile");
        return Ok(Provider {
            name: format!("groq ({model})"),
            kind: ProviderKind::OpenAiCompatible {
                provider_name: "groq".into(),
                base_url: "https://api.groq.com/openai/v1".into(),
                api_key: key,
                model,
            },
        });
    }

    if explicit == Some("anthropic") || (explicit.is_none() && js_truthy(&env.anthropic_api_key)) {
        let key = env.anthropic_api_key.clone().unwrap_or_default();
        if key.is_empty() {
            return Err(
                "ANTHROPIC_API_KEY environment variable is required for Anthropic provider"
                    .to_string(),
            );
        }
        let model = pick(model_opt, "claude-sonnet-4-6");
        return Ok(Provider {
            name: format!("anthropic ({model})"),
            kind: ProviderKind::Anthropic {
                api_key: key,
                model,
            },
        });
    }

    if explicit == Some("openai") || (explicit.is_none() && js_truthy(&env.openai_api_key)) {
        let key = env.openai_api_key.clone().unwrap_or_default();
        if key.is_empty() {
            return Err(
                "OPENAI_API_KEY environment variable is required for OpenAI provider".to_string(),
            );
        }
        let model = pick(model_opt, "gpt-4o-mini");
        return Ok(Provider {
            name: format!("openai ({model})"),
            kind: ProviderKind::OpenAiCompatible {
                provider_name: "openai".into(),
                base_url: "https://api.openai.com/v1".into(),
                api_key: key,
                model,
            },
        });
    }

    if explicit == Some("vertex")
        || (explicit.is_none()
            && js_truthy(&env.google_access_token)
            && js_truthy(&env.google_cloud_project))
    {
        let config_api_key = config.and_then(|c| c.api_key.clone());
        let config_vertex_project = config.and_then(|c| c.vertex_project.clone());
        let token = env
            .google_access_token
            .clone()
            .or(config_api_key)
            .unwrap_or_default();
        let project = env
            .google_cloud_project
            .clone()
            .or(config_vertex_project)
            .unwrap_or_default();
        let cfg_location = config.and_then(|c| c.vertex_location.as_deref());
        let location = pick(
            env.google_cloud_location.as_deref(),
            &pick(cfg_location, "us-central1"),
        );
        if token.is_empty() {
            return Err(
                "GOOGLE_ACCESS_TOKEN environment variable (or ai.api_key) is required for Vertex AI provider"
                    .to_string(),
            );
        }
        if project.is_empty() {
            return Err(
                "GOOGLE_CLOUD_PROJECT environment variable (or ai.vertex_project) is required for Vertex AI provider"
                    .to_string(),
            );
        }
        let model = pick(model_opt, "gemini-2.5-flash");
        return Ok(Provider {
            name: format!("vertex ({model})"),
            kind: ProviderKind::Vertex {
                access_token: token,
                project,
                location,
                model,
            },
        });
    }

    // 2. Fallback: config-level AI provider.
    if let Some(cfg) = config {
        if cfg.enabled && cfg.provider != "onnx" {
            let model = pick(model_opt, &pick(cfg.inference_model.as_deref(), ""));
            if cfg.provider == "openai" {
                let key = cfg
                    .api_key
                    .clone()
                    .or_else(|| env.openai_api_key.clone())
                    .unwrap_or_default();
                if !key.is_empty() {
                    let model = pick(Some(&model), "gpt-4o-mini");
                    return Ok(Provider {
                        name: format!("openai ({model})"),
                        kind: ProviderKind::OpenAiCompatible {
                            provider_name: "openai".into(),
                            base_url: pick(cfg.base_url.as_deref(), "https://api.openai.com/v1"),
                            api_key: key,
                            model,
                        },
                    });
                }
            }
            if cfg.provider == "ollama" {
                let base = pick(cfg.base_url.as_deref(), "http://localhost:11434");
                let model = pick(Some(&model), "llama3.2");
                return Ok(Provider {
                    name: format!("ollama ({model})"),
                    kind: ProviderKind::OpenAiCompatible {
                        provider_name: "ollama".into(),
                        base_url: format!("{base}/v1"),
                        api_key: String::new(),
                        model,
                    },
                });
            }
            if cfg.provider == "vertex" {
                let token = cfg
                    .api_key
                    .clone()
                    .or_else(|| env.google_access_token.clone())
                    .unwrap_or_default();
                let project = cfg
                    .vertex_project
                    .clone()
                    .or_else(|| env.google_cloud_project.clone())
                    .unwrap_or_default();
                let location = pick(
                    cfg.vertex_location.as_deref(),
                    &pick(env.google_cloud_location.as_deref(), "us-central1"),
                );
                if !token.is_empty() && !project.is_empty() {
                    let model = pick(Some(&model), "gemini-2.5-flash");
                    return Ok(Provider {
                        name: format!("vertex ({model})"),
                        kind: ProviderKind::Vertex {
                            access_token: token,
                            project,
                            location,
                            model,
                        },
                    });
                }
            }
        }
    }

    Err(
        "No LLM provider found. Set one of these environment variables:\n  GROQ_API_KEY     — Groq (fast, free tier)\n  ANTHROPIC_API_KEY — Anthropic (Claude)\n  OPENAI_API_KEY   — OpenAI (GPT)\n  GOOGLE_ACCESS_TOKEN + GOOGLE_CLOUD_PROJECT — Google Vertex AI\n\nOr configure ai.provider + ai.api_key in trace-mcp.config.json\nOr use --provider <groq|anthropic|openai|vertex>"
            .to_string(),
    )
}

// ── Chat DB helpers ──────────────────────────────────────────────────────

fn open_chat_db(state: &Arc<State>) -> Result<Connection, String> {
    let data_dir = &state.config.data_dir;
    fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let db_path = data_dir.join("chat.db");
    let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(|e| e.to_string())?;
    let _ = conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600));
    }
    conn.execute_batch(CHAT_DDL).map_err(|e| e.to_string())?;
    Ok(conn)
}

#[derive(Debug, Clone)]
struct SessionRow {
    id: String,
    project_root: String,
    title: String,
}

fn load_session(conn: &Connection, session_id: &str) -> Result<Option<SessionRow>, String> {
    let mut stmt = conn
        .prepare("SELECT id, project_root, title FROM chat_sessions WHERE id = ?1")
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map([session_id], |row| {
            Ok(SessionRow {
                id: row.get(0)?,
                project_root: row.get(1)?,
                title: row.get(2)?,
            })
        })
        .map_err(|e| e.to_string())?;
    match rows.next() {
        Some(row) => row.map(Some).map_err(|e| e.to_string()),
        None => Ok(None),
    }
}

fn json_str_field(body: &Value, key: &str) -> Option<String> {
    body.get(key).and_then(Value::as_str).map(str::to_string)
}

// ── Ask provider endpoint ────────────────────────────────────────────────

fn handle_ask_provider(state: &Arc<State>, request: &HttpRequest) -> Result<HttpResponse, String> {
    let Some(project_root) = request
        .query_param("project")
        .filter(|project| !project.is_empty())
    else {
        return Ok(json_error(400, "Missing ?project= parameter"));
    };
    let runtime = match resolve_project_for_ask(state, project_root) {
        Ok(runtime) => runtime,
        Err(error) => return Ok(resolution_error_response(error)),
    };
    let config = load_ai_config(state, &runtime.root);
    let env = ProviderEnv::from_process();
    let opts = ProviderOpts::default();
    match resolve_provider(&opts, Some(&config), &env) {
        Ok(provider) => Ok(HttpResponse::json(
            200,
            &json!({ "provider": provider.name }),
        )),
        Err(message) => Ok(HttpResponse::json(200, &json!({ "error": message }))),
    }
}

// ── Context gathering (TS gatherContextWithEnvelope port) ────────────────

struct GatheredContext {
    envelope: Value,
}

fn select_retrieval_mode(query: &str) -> &'static str {
    if is_path_shaped_query(query) {
        "get"
    } else {
        "single"
    }
}

fn is_path_shaped_query(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    if trimmed.contains(':') && trimmed.split(':').count() >= 3 {
        return true;
    }
    if trimmed.contains('/') {
        return true;
    }
    has_known_path_extension(trimmed)
}

const PATH_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "py", "pyi", "php", "rb", "go", "rs",
    "java", "kt", "kts", "scala", "cs", "fs", "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "vue",
    "svelte", "astro", "json", "jsonc", "yaml", "yml", "toml", "md", "mdx", "markdown", "txt",
    "sql", "html", "htm", "css", "scss", "sass", "less", "sh", "bash", "zsh", "fish", "ps1", "bat",
    "cmd", "lua", "dart", "swift", "ex", "exs", "erl", "hs", "ml", "clj", "tf", "proto", "graphql",
    "gql", "xml", "ini", "cfg", "conf", "env", "lock", "gradle", "groovy", "pl", "pm", "r", "jl",
    "zig", "nim", "v",
];

fn has_known_path_extension(token: &str) -> bool {
    let Some((_, ext)) = token.rsplit_once('.') else {
        return false;
    };
    if ext.is_empty() || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    PATH_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(ext))
}

fn build_system_prompt(project_root: &str) -> String {
    [
        "You are a code expert answering questions about a software project.",
        &format!("Project root: {project_root}"),
        "",
        "You will be given relevant code context retrieved from the project's dependency graph.",
        "Use the provided context to give accurate, specific answers.",
        "Reference file paths and symbol names when relevant.",
        "If the context doesn't contain enough information, say so honestly.",
        "Keep answers concise but thorough.",
    ]
    .join("\n")
}

fn strip_context_from_message(role: &str, content: &str) -> (String, String) {
    if role != "user" {
        return (role.to_string(), content.to_string());
    }
    let marker = "## Question\n\n";
    match content.find(marker) {
        Some(idx) => (role.to_string(), content[idx + marker.len()..].to_string()),
        None => (role.to_string(), content.to_string()),
    }
}

fn gather_context(
    project_root: &str,
    db_path: &Path,
    question: &str,
    token_budget: usize,
) -> Result<GatheredContext, String> {
    let server =
        trace_mcp::Server::new(project_root, db_path).map_err(|error| error.to_string())?;
    let budget = token_budget.clamp(1000, 200_000);
    let packed = server
        .call_tool(
            "pack_context",
            json!({
                "scope": "feature",
                "query": question,
                "max_tokens": budget,
                "format": "markdown",
                "strategy": "most_relevant",
                "compress": false,
                "include": ["outlines", "source"],
            }),
        )
        .map_err(|error| error.to_string())?;
    let content = packed
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let mode = select_retrieval_mode(question);
    let mut envelope_files: Vec<String> = Vec::new();
    let mut envelope_symbols: Vec<Value> = Vec::new();
    let store = &server.context().store;
    if let Ok(all_files) = store.get_all_files() {
        for file in all_files {
            if content.contains(file.path.as_str()) {
                envelope_files.push(file.path.clone());
                if let Ok(symbols) = store.get_symbols_by_file(file.id) {
                    for symbol in symbols.iter().take(3) {
                        envelope_symbols.push(json!({
                            "symbol_id": symbol.symbol_id,
                            "file": file.path,
                            "line": symbol.line_start.unwrap_or(1),
                        }));
                    }
                }
                if envelope_files.len() >= 20 {
                    break;
                }
            }
        }
    }
    envelope_symbols.truncate(30);
    let mut envelope = json!({
        "symbols": envelope_symbols,
        "decisions": [],
        "files": envelope_files,
    });
    if mode != "single" {
        if let Some(obj) = envelope.as_object_mut() {
            obj.insert("mode".into(), json!(mode));
        }
    }
    Ok(GatheredContext { envelope })
}

fn transport_unavailable_message(provider: &Provider) -> String {
    format!(
        "{}: LLM streaming transport is not available in the Rust daemon build (no HTTP/TLS client linked)",
        provider.name
    )
}

// ── POST /api/ask (SSE) ──────────────────────────────────────────────────

fn handle_ask(state: &Arc<State>, request: &HttpRequest, writer: &mut TcpStream) {
    let Some(project_root) = request
        .query_param("project")
        .map(str::trim)
        .filter(|project| !project.is_empty())
    else {
        let _ = http::write_response(writer, &json_error(400, "Missing ?project= parameter"));
        return;
    };
    let runtime = match resolve_project_for_ask(state, project_root) {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = http::write_response(writer, &resolution_error_response(error));
            return;
        }
    };
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(_) => {
            let _ = http::write_response(writer, &json_error(400, "Invalid JSON body"));
            return;
        }
    };
    let Some(messages) = body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|messages| !messages.is_empty())
    else {
        let _ = http::write_response(writer, &json_error(400, "messages array is required"));
        return;
    };
    let Some(last_user) = messages
        .iter()
        .rev()
        .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
    else {
        let _ = http::write_response(writer, &json_error(400, "No user message found"));
        return;
    };
    let last_content = last_user
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let stream = match writer.try_clone() {
        Ok(stream) => stream,
        Err(_) => return,
    };
    let mut sse = match SseStream::start(stream, &[]) {
        Ok(sse) => sse,
        Err(_) => return,
    };

    let config = load_ai_config(state, &runtime.root);
    let opts = ProviderOpts {
        model: json_str_field(&body, "model"),
        provider: json_str_field(&body, "provider"),
    };
    let budget = body
        .get("budget")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or(12_000);
    let env = ProviderEnv::from_process();
    let provider = match resolve_provider(&opts, Some(&config), &env) {
        Ok(provider) => provider,
        Err(message) => {
            let _ = sse.send_event(&json!({ "type": "error", "message": message }));
            sse.finish();
            return;
        }
    };
    let _ = sse.send_event(&json!({ "type": "phase", "phase": "retrieving" }));
    if let Err(message) = gather_context(&runtime.root, &runtime.db_path, &last_content, budget) {
        let _ = sse.send_event(&json!({ "type": "error", "message": message }));
        sse.finish();
        return;
    }
    let _ = sse.send_event(&json!({ "type": "phase", "phase": "streaming" }));
    // Build the prompt pieces the TS handler would hand to the provider; the
    // transport itself is not available in this build.
    let _system_prompt = build_system_prompt(&runtime.root);
    let _ = strip_context_from_message("user", &last_content);
    let _ = sse.send_event(&json!({
        "type": "error",
        "message": transport_unavailable_message(&provider),
    }));
    sse.finish();
}

// ── Ask Sessions endpoints ───────────────────────────────────────────────

fn handle_list_sessions(state: &Arc<State>, request: &HttpRequest) -> Result<HttpResponse, String> {
    let Some(project_root) = request
        .query_param("project")
        .filter(|project| !project.is_empty())
    else {
        return Ok(json_error(400, "Missing ?project= parameter"));
    };
    let conn = open_chat_db(state)?;
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.project_root, s.title, s.created_at, s.last_msg_at, \
                    COUNT(m.id) AS msg_count \
             FROM chat_sessions s \
             LEFT JOIN chat_messages m ON m.session_id = s.id \
             WHERE s.project_root = ?1 \
             GROUP BY s.id \
             ORDER BY s.last_msg_at DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([project_root], |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "project_root": row.get::<_, String>(1)?,
                "title": row.get::<_, String>(2)?,
                "created_at": row.get::<_, i64>(3)?,
                "last_msg_at": row.get::<_, i64>(4)?,
                "msg_count": row.get::<_, i64>(5)?,
            }))
        })
        .map_err(|e| e.to_string())?;
    let mut sessions = Vec::new();
    for row in rows {
        sessions.push(row.map_err(|e| e.to_string())?);
    }
    Ok(HttpResponse::json(200, &json!({ "sessions": sessions })))
}

fn handle_create_session(
    state: &Arc<State>,
    request: &HttpRequest,
) -> Result<HttpResponse, String> {
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(_) => return Ok(json_error(400, "Invalid JSON body")),
    };
    let project_root = body
        .get("project_root")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let Some(project_root) = project_root else {
        return Ok(json_error(400, "project_root is required"));
    };
    let title = match body.get("title") {
        Some(Value::String(value)) => value.clone(),
        _ => "New chat".to_string(),
    };
    let conn = open_chat_db(state)?;
    let id = uuid_v4();
    let now = now_ms() as i64;
    conn.execute(
        "INSERT INTO chat_sessions (id, project_root, title, created_at, last_msg_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![id, project_root, title, now, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(HttpResponse::json(200, &json!({ "id": id })))
}

fn handle_get_session(state: &Arc<State>, session_id: &str) -> Result<HttpResponse, String> {
    let conn = open_chat_db(state)?;
    let Some(session) = load_session(&conn, session_id)? else {
        return Ok(json_error(404, "Session not found"));
    };
    let mut stmt = conn
        .prepare(
            "SELECT id, role, content, created_at, context_envelope \
             FROM chat_messages WHERE session_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([session_id], |row| {
            let envelope: Option<String> = row.get(4)?;
            let envelope_value = envelope
                .as_deref()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .unwrap_or(Value::Null);
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "role": row.get::<_, String>(1)?,
                "content": row.get::<_, String>(2)?,
                "created_at": row.get::<_, i64>(3)?,
                "context_envelope": envelope_value,
            }))
        })
        .map_err(|e| e.to_string())?;
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.map_err(|e| e.to_string())?);
    }
    Ok(HttpResponse::json(
        200,
        &json!({
            "id": session.id,
            "title": session.title,
            "project_root": session.project_root,
            "messages": messages,
        }),
    ))
}

fn handle_delete_session(state: &Arc<State>, session_id: &str) -> Result<HttpResponse, String> {
    let conn = open_chat_db(state)?;
    conn.execute("DELETE FROM chat_sessions WHERE id = ?1", [session_id])
        .map_err(|e| e.to_string())?;
    Ok(HttpResponse::json(200, &json!({ "ok": true })))
}

fn write_error_json(writer: &mut TcpStream, status: u16, message: &str) {
    let _ = http::write_response(writer, &json_error(status, message));
}

fn handle_post_message(
    state: &Arc<State>,
    request: &HttpRequest,
    writer: &mut TcpStream,
    session_id: &str,
) {
    let conn = match open_chat_db(state) {
        Ok(conn) => conn,
        Err(message) => return write_error_json(writer, 500, &message),
    };
    let session = match load_session(&conn, session_id) {
        Ok(Some(session)) => session,
        Ok(None) => return write_error_json(writer, 404, "Session not found"),
        Err(message) => return write_error_json(writer, 500, &message),
    };
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(_) => return write_error_json(writer, 400, "Invalid JSON body"),
    };
    let content = body
        .get("content")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let Some(content) = content else {
        return write_error_json(writer, 400, "content is required");
    };
    let runtime = match state.runtime_by_root(&session.project_root) {
        Some(runtime) if runtime.status() == ProjectStatus::Ready => runtime,
        _ => return write_error_json(writer, 404, "Project not found or not ready"),
    };

    let user_msg_id = uuid_v4();
    let user_ts = now_ms() as i64;
    if let Err(message) = conn
        .execute(
            "INSERT INTO chat_messages (id, session_id, role, content, context_envelope, created_at) \
             VALUES (?1, ?2, 'user', ?3, NULL, ?4)",
            rusqlite::params![user_msg_id, session_id, content, user_ts],
        )
        .map_err(|e| e.to_string())
    {
        return write_error_json(writer, 500, &message);
    }
    let _ = conn.execute(
        "UPDATE chat_sessions SET last_msg_at = ?1 WHERE id = ?2",
        rusqlite::params![user_ts, session_id],
    );
    if session.title == "New chat" {
        let title: String = content.chars().take(60).collect();
        let _ = conn.execute(
            "UPDATE chat_sessions SET title = ?1 WHERE id = ?2",
            rusqlite::params![title, session_id],
        );
    }

    // Prior messages (LIMIT 40, minus the user message just inserted).
    let mut prior_messages: Vec<(String, String)> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT role, content FROM chat_messages WHERE session_id = ?1 \
         ORDER BY created_at ASC LIMIT 40",
    ) {
        if let Ok(rows) = stmt.query_map([session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) {
            for row in rows.flatten() {
                prior_messages.push(row);
            }
        }
    }
    prior_messages.pop();

    let stream = match writer.try_clone() {
        Ok(stream) => stream,
        Err(_) => return,
    };
    let mut sse = match SseStream::start(stream, &[]) {
        Ok(sse) => sse,
        Err(_) => return,
    };

    let config = load_ai_config(state, &session.project_root);
    let opts = ProviderOpts {
        model: json_str_field(&body, "model"),
        provider: json_str_field(&body, "provider"),
    };
    let budget = body
        .get("budget")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or(12_000);
    let env = ProviderEnv::from_process();
    let provider = match resolve_provider(&opts, Some(&config), &env) {
        Ok(provider) => provider,
        Err(message) => {
            let _ = sse.send_event(&json!({ "type": "error", "message": message }));
            sse.finish();
            return;
        }
    };
    let _ = sse.send_event(&json!({ "type": "phase", "phase": "retrieving" }));
    let gathered = match gather_context(&runtime.root, &runtime.db_path, &content, budget) {
        Ok(gathered) => gathered,
        Err(message) => {
            let _ = sse.send_event(&json!({ "type": "error", "message": message }));
            sse.finish();
            return;
        }
    };
    let _ = sse.send_event(&json!({
        "type": "context_envelope",
        "envelope": gathered.envelope,
    }));
    let _ = sse.send_event(&json!({ "type": "phase", "phase": "streaming" }));
    let _ = build_system_prompt(&session.project_root);
    for (role, text) in &prior_messages {
        let _ = strip_context_from_message(role, text);
    }
    let _ = sse.send_event(&json!({
        "type": "error",
        "message": transport_unavailable_message(&provider),
    }));
    sse.finish();
}

fn handle_post_slash(
    state: &Arc<State>,
    request: &HttpRequest,
    session_id: &str,
) -> Result<HttpResponse, String> {
    let conn = open_chat_db(state)?;
    let Some(session) = load_session(&conn, session_id)? else {
        return Ok(json_error(404, "Session not found"));
    };
    let body: Value = match serde_json::from_slice(&request.body) {
        Ok(value) => value,
        Err(_) => return Ok(json_error(400, "Invalid JSON body")),
    };
    let command = body
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let args = body
        .get("args")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let Some(command) = command else {
        return Ok(json_error(
            400,
            "command must be one of: find, impact, scan",
        ));
    };
    if !matches!(command.as_str(), "find" | "impact" | "scan") {
        return Ok(json_error(
            400,
            "command must be one of: find, impact, scan",
        ));
    }
    let runtime = match state.runtime_by_root(&session.project_root) {
        Some(runtime) if runtime.status() == ProjectStatus::Ready => runtime,
        _ => return Ok(json_error(404, "Project not found or not ready")),
    };

    let markdown = match command.as_str() {
        "find" => {
            if args.is_empty() {
                return Ok(json_error(400, "/find requires a query argument"));
            }
            run_find_command(&runtime, &args).map_err(|e| e.to_string())?
        }
        "impact" => {
            if args.is_empty() {
                return Ok(json_error(400, "/impact requires a symbol_id argument"));
            }
            run_impact_command(&runtime, &args).map_err(|e| e.to_string())?
        }
        _ => run_scan_command(&runtime).map_err(|e| e.to_string())?,
    };

    let msg_id = uuid_v4();
    let now = now_ms() as i64;
    conn.execute(
        "INSERT INTO chat_messages (id, session_id, role, content, context_envelope, created_at) \
         VALUES (?1, ?2, 'assistant', ?3, NULL, ?4)",
        rusqlite::params![msg_id, session_id, markdown, now],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "UPDATE chat_sessions SET last_msg_at = ?1 WHERE id = ?2",
        rusqlite::params![now, session_id],
    )
    .map_err(|e| e.to_string())?;

    Ok(HttpResponse::json(
        200,
        &json!({ "id": msg_id, "content": markdown }),
    ))
}

fn slash_server(runtime: &ProjectRuntime) -> Result<trace_mcp::Server, String> {
    trace_mcp::Server::new(&runtime.root, &runtime.db_path).map_err(|e| e.to_string())
}

fn run_find_command(runtime: &ProjectRuntime, args: &str) -> Result<String, String> {
    let server = slash_server(runtime)?;
    let result = server
        .call_tool("search", json!({ "query": args, "limit": 10 }))
        .map_err(|e| e.to_string())?;
    let items = result
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return Ok(format!("<!-- slash:find -->\n**No results for `{args}`.**"));
    }
    let total = result.get("total").and_then(Value::as_i64).unwrap_or(0);
    let rows: Vec<String> = items
        .iter()
        .map(|item| {
            let name = item.get("name").and_then(Value::as_str).unwrap_or("");
            let kind = item.get("kind").and_then(Value::as_str).unwrap_or("");
            let file = item.get("file").and_then(Value::as_str).unwrap_or("");
            let line = item
                .get("line")
                .and_then(Value::as_i64)
                .map(|value| value.to_string())
                .unwrap_or_default();
            let score = item.get("score").and_then(Value::as_f64).unwrap_or(0.0);
            format!("| `{name}` | {kind} | `{file}:{line}` | {score:.3} |")
        })
        .collect();
    Ok(format!(
        "<!-- slash:find -->\n**Search results for `{args}`** ({} of {total})\n\n| Name | Kind | Location | Score |\n|------|------|----------|-------|\n{}",
        items.len(),
        rows.join("\n")
    ))
}

fn run_impact_command(runtime: &ProjectRuntime, args: &str) -> Result<String, String> {
    let server = slash_server(runtime)?;
    let result = match server.call_tool("get_change_impact", json!({ "symbol_id": args })) {
        Ok(result) => result,
        Err(error) => {
            return Ok(format!("<!-- slash:impact -->\n**Error:** {error}"));
        }
    };
    let dependents = result
        .get("dependents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if dependents.is_empty() {
        return Ok(format!(
            "<!-- slash:impact -->\n**No dependents found for `{args}`.**"
        ));
    }
    let total_affected = result
        .get("totalAffected")
        .and_then(Value::as_i64)
        .unwrap_or(dependents.len() as i64);
    let sentence = result
        .pointer("/summary/sentence")
        .and_then(Value::as_str)
        .unwrap_or("");
    let rows: Vec<String> = dependents
        .iter()
        .take(20)
        .map(|dependent| {
            let path = dependent.get("path").and_then(Value::as_str).unwrap_or("");
            let depth = dependent.get("depth").and_then(Value::as_i64).unwrap_or(0);
            let edge_types = dependent
                .get("edgeTypes")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            format!("| `{path}` | depth {depth} | {edge_types} |")
        })
        .collect();
    let plural = if total_affected == 1 { "" } else { "s" };
    let mut body = format!(
        "<!-- slash:impact -->\n**Change impact for `{args}`** — {total_affected} affected file{plural} · {sentence}\n\n| File | Depth | Edge Types |\n|------|-------|------------|\n{}",
        rows.join("\n")
    );
    if dependents.len() > 20 {
        body.push_str(&format!("\n\n_...and {} more_", dependents.len() - 20));
    }
    Ok(body)
}

fn run_scan_command(runtime: &ProjectRuntime) -> Result<String, String> {
    let server = slash_server(runtime)?;
    let result = match server.call_tool(
        "scan_security",
        json!({ "rules": ["all"], "severity_threshold": "medium" }),
    ) {
        Ok(result) => result,
        Err(error) => {
            return Ok(format!("<!-- slash:scan -->\n**Error:** {error}"));
        }
    };
    let findings = result
        .get("findings")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let files_scanned = result
        .get("files_scanned")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if findings.is_empty() {
        return Ok(format!(
            "<!-- slash:scan -->\n**No security findings** (medium+ severity) across {files_scanned} files."
        ));
    }
    let top = &findings[..findings.len().min(15)];
    let rows: Vec<String> = top
        .iter()
        .map(|finding| {
            let severity = finding
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_uppercase();
            let rule = finding
                .get("rule_name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let file = finding.get("file").and_then(Value::as_str).unwrap_or("");
            let line = finding.get("line").and_then(Value::as_i64).unwrap_or(0);
            let fix = finding.get("fix").and_then(Value::as_str).unwrap_or("");
            format!("| {severity} | {rule} | `{file}:{line}` | {fix} |")
        })
        .collect();
    let plural = if findings.len() == 1 { "" } else { "s" };
    let mut body = format!(
        "<!-- slash:scan -->\n**Security scan** — {} finding{plural} across {files_scanned} files (showing top {}, medium+ severity)\n\n| Severity | Rule | Location | Suggestion |\n|----------|------|----------|------------|\n{}",
        findings.len(),
        top.len(),
        rows.join("\n")
    );
    if findings.len() > 15 {
        body.push_str(&format!("\n\n_...and {} more_", findings.len() - 15));
    }
    Ok(body)
}

// ── Benchmark Lab: arms + fixtures ───────────────────────────────────────

const LAB_ARM_IDS: [&str; 3] = ["file-reading", "minimal", "standard"];

fn is_lab_arm_id(value: &str) -> bool {
    LAB_ARM_IDS.contains(&value)
}

fn lab_arm_label(arm: &str) -> &str {
    match arm {
        "file-reading" => "File reading — no trace-mcp (baseline)",
        "minimal" => "minimal preset",
        "standard" => "standard preset",
        other => other,
    }
}

fn lab_arms() -> Vec<Value> {
    let preset_tools = |name: &str| -> Vec<Value> {
        trace_mcp::presets::preset_members(name)
            .map(|members| members.iter().map(|m| json!(m)).collect())
            .unwrap_or_default()
    };
    vec![
        json!({
            "id": "file-reading",
            "label": "File reading — no trace-mcp (baseline)",
            "description": "Raw file reads from disk, no index — what the same questions cost without trace-mcp.",
            "tools": [],
        }),
        json!({
            "id": "minimal",
            "label": "minimal preset",
            "description": "Shipped preset: search, outlines, single-symbol reads.",
            "tools": preset_tools("minimal"),
        }),
        json!({
            "id": "standard",
            "label": "standard preset",
            "description": "Shipped preset: packed context envelopes plus symbol source on the top hit.",
            "tools": preset_tools("standard"),
        }),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LabDecisionSeed {
    title: String,
    content: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    file_path: Option<String>,
    #[serde(default)]
    symbol_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct LabDecisionFilters {
    #[serde(default)]
    search: Option<String>,
    #[serde(default)]
    tag: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LabFixture {
    #[serde(default)]
    id: String,
    query: String,
    kind: String,
    expected_ids: Vec<String>,
    #[serde(default)]
    k: Option<i64>,
    min_recall_at_k: f64,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    decisions_seed: Option<Vec<LabDecisionSeed>>,
    #[serde(default)]
    decision_filters: Option<LabDecisionFilters>,
}

fn load_lab_fixtures() -> Vec<LabFixture> {
    let mut out = Vec::with_capacity(FIXTURE_SOURCES.len());
    for (name, source) in FIXTURE_SOURCES {
        if let Ok(mut fixture) = serde_json::from_str::<LabFixture>(source) {
            if fixture.id.is_empty() {
                fixture.id = name.trim_end_matches(".json").to_string();
            }
            out.push(fixture);
        }
    }
    out
}

fn hash_fixtures_dir() -> String {
    let mut hasher = Sha256::new();
    for (name, source) in FIXTURE_SOURCES {
        hasher.update(name.as_bytes());
        hasher.update(b"\n");
        hasher.update(source.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex.chars().take(16).collect()
}

fn handle_lab_fixtures() -> Result<HttpResponse, String> {
    let fixtures: Vec<Value> = load_lab_fixtures()
        .into_iter()
        .map(|fixture| {
            json!({
                "id": fixture.id,
                "kind": fixture.kind,
                "query": fixture.query,
                "k": fixture.k.unwrap_or(10),
            })
        })
        .collect();
    Ok(HttpResponse::json(200, &json!({ "fixtures": fixtures })))
}

// ── Benchmark Lab: run storage ───────────────────────────────────────────

fn benchmark_runs_dir(state: &Arc<State>) -> PathBuf {
    state.config.data_dir.join(BENCHMARK_RUNS_DIRNAME)
}

fn sanitize_run_id(run_id: &str) -> String {
    run_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn run_file_name(run_id: &str) -> String {
    format!("{}.json", sanitize_run_id(run_id))
}

fn is_lab_run(value: &Value) -> bool {
    let Some(obj) = value.as_object() else {
        return false;
    };
    obj.get("schema_version").and_then(Value::as_i64) == Some(LAB_SCHEMA_VERSION)
        && obj.get("run_id").and_then(Value::as_str).is_some()
        && obj.get("results").is_some_and(Value::is_array)
        && obj.get("aggregates").is_some_and(Value::is_array)
}

fn format_measured_build(build: Option<&Value>) -> String {
    let Some(build) = build else {
        return "unknown".to_string();
    };
    let version = build
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0.0.0");
    match build.get("commit").and_then(Value::as_str) {
        Some(commit) if !commit.is_empty() && commit != "unknown" => {
            format!("{version}@{commit}")
        }
        _ => version.to_string(),
    }
}

fn summarize_lab_run(run: &Value, file: &str) -> Value {
    let battery = run.get("battery").cloned().unwrap_or(json!({}));
    json!({
        "run_id": run.get("run_id").cloned().unwrap_or(Value::Null),
        "file": file,
        "started_at": run.get("started_at").cloned().unwrap_or(Value::Null),
        "project_root": run.get("project_root").cloned().unwrap_or(Value::Null),
        "fixture_count": battery.get("fixture_count").cloned().unwrap_or(Value::Null),
        "fixtures_sha": battery.get("fixtures_sha").cloned().unwrap_or(Value::Null),
        "arms": run.get("arms").cloned().unwrap_or(Value::Null),
        "build": format_measured_build(run.get("measured_build")),
        "aggregates": run.get("aggregates").cloned().unwrap_or(Value::Null),
    })
}

fn save_lab_run(state: &Arc<State>, run: &Value) -> Result<String, String> {
    let dir = benchmark_runs_dir(state);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let run_id = run
        .get("run_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "run record has no run_id".to_string())?;
    let file = run_file_name(run_id);
    let path = dir.join(&file);
    let tmp = dir.join(format!(".{}.{}.tmp", sanitize_run_id(run_id), now_ms()));
    let payload = serde_json::to_vec_pretty(run).map_err(|e| e.to_string())?;
    fs::write(&tmp, payload).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(file)
}

fn list_lab_runs(state: &Arc<State>) -> Vec<Value> {
    let dir = benchmark_runs_dir(state);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".json"))
        .collect();
    files.sort();
    files.reverse();
    let mut out = Vec::new();
    for file in files {
        let path = dir.join(&file);
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if is_lab_run(&parsed) {
            out.push(summarize_lab_run(&parsed, &file));
        }
    }
    out
}

fn get_lab_run(state: &Arc<State>, id: &str) -> Option<Value> {
    let dir = benchmark_runs_dir(state);
    let direct = dir.join(id);
    let candidates: Vec<PathBuf> = if id.ends_with(".json") {
        vec![direct]
    } else {
        vec![dir.join(run_file_name(id)), direct]
    };
    for file in candidates {
        if !file.exists() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            return None;
        };
        if is_lab_run(&parsed) {
            return Some(parsed);
        }
    }
    None
}

fn handle_lab_runs(state: &Arc<State>, request: &HttpRequest) -> Result<HttpResponse, String> {
    if let Some(id) = request.query_param("id").filter(|id| !id.is_empty()) {
        return match get_lab_run(state, id) {
            Some(run) => Ok(HttpResponse::json(200, &json!({ "run": run }))),
            None => Ok(json_error(404, format!("No Benchmark Lab run: {id}"))),
        };
    }
    Ok(HttpResponse::json(
        200,
        &json!({ "runs": list_lab_runs(state) }),
    ))
}

fn handle_lab_export(state: &Arc<State>, request: &HttpRequest) -> Result<HttpResponse, String> {
    let Some(id) = request.query_param("id").filter(|id| !id.is_empty()) else {
        return Ok(json_error(400, "Missing ?id= query param"));
    };
    let Some(run) = get_lab_run(state, id) else {
        return Ok(json_error(404, format!("No Benchmark Lab run: {id}")));
    };
    let markdown = render_lab_markdown(&run);
    Ok(HttpResponse::text(
        200,
        "text/markdown; charset=utf-8",
        markdown.into_bytes(),
    ))
}

// ── Benchmark Lab: markdown export (TS markdown.ts port) ─────────────────

fn fmt_int(value: i64) -> String {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if negative {
        format!("-{out}")
    } else {
        out
    }
}

fn project_label(project_root: &str) -> String {
    project_root
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| project_root.to_string())
}

fn redact_local_paths(text: &str, project_root: &str) -> String {
    let mut out = text.to_string();
    if !project_root.is_empty() {
        let escaped = regex::escape(project_root);
        if let Ok(re) = Regex::new(&format!("{escaped}/")) {
            out = re.replace_all(&out, "").into_owned();
        }
        if let Ok(re) = Regex::new(&escaped) {
            out = re
                .replace_all(&out, regex::NoExpand(&project_label(project_root)))
                .into_owned();
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    if !home.is_empty() && home != "/" {
        out = out
            .split(&format!("{home}/"))
            .collect::<Vec<_>>()
            .join("~/");
        out = out.split(&home).collect::<Vec<_>>().join("~");
    }
    if let Ok(re) = Regex::new(r#"(^|[\s'":(])/(?:[\w.\-]+/)+[\w.\-]+"#) {
        out = re
            .replace_all(&out, |caps: &regex::Captures| {
                let matched = caps.get(0).map(|m| m.as_str()).unwrap_or("");
                let prefix = caps.get(1).map(|m| m.as_str()).unwrap_or("");
                let last = matched.rsplit('/').next().unwrap_or(matched);
                format!("{prefix}{last}")
            })
            .into_owned();
    }
    out
}

fn export_note(note: Option<&str>, project_root: &str) -> String {
    match note {
        None => "missed the expected answer".to_string(),
        Some("") => "missed the expected answer".to_string(),
        Some(note) if note.starts_with("error:") => "runner error".to_string(),
        Some(note) => redact_local_paths(note, project_root),
    }
}

fn savings_cell(arm: &str, savings: Option<f64>, has_control: bool) -> String {
    if arm == "file-reading" {
        return "— (baseline)".to_string();
    }
    if !has_control {
        return "— (no baseline)".to_string();
    }
    match savings {
        None => "— (not comparable)".to_string(),
        Some(value) if value > 0.0 => format!("{value:.1}% saved"),
        Some(value) if value < 0.0 => format!("{:.1}% more", value.abs()),
        Some(_) => "0.0%".to_string(),
    }
}

fn json_i64(value: Option<&Value>) -> i64 {
    value.and_then(Value::as_i64).unwrap_or(0)
}

fn json_f64(value: Option<&Value>) -> f64 {
    value.and_then(Value::as_f64).unwrap_or(0.0)
}

fn paired_comparison(run: &Value, arm: &str) -> (i64, i64, i64) {
    let mut count = 0i64;
    let mut arm_tokens = 0i64;
    let mut control_tokens = 0i64;
    let results = run
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for result in &results {
        let Some(arms) = result.get("arms") else {
            continue;
        };
        let mine = arms.get(arm);
        let control = arms.get("file-reading");
        let (Some(mine), Some(control)) = (mine, control) else {
            continue;
        };
        if mine.get("success").and_then(Value::as_bool) != Some(true)
            || control.get("success").and_then(Value::as_bool) != Some(true)
        {
            continue;
        }
        count += 1;
        arm_tokens += json_i64(mine.get("tokens"));
        control_tokens += json_i64(control.get("tokens"));
    }
    (count, arm_tokens, control_tokens)
}

fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn effective_savings(run: &Value, arm: &str, stored: Option<f64>) -> Option<f64> {
    if arm == "file-reading" {
        return None;
    }
    let aggregates = run
        .get("aggregates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let has_comparable = aggregates.iter().any(|agg| {
        agg.get("arm").and_then(Value::as_str) == Some(arm)
            && agg
                .as_object()
                .is_some_and(|obj| obj.contains_key("comparable_fixtures"))
    });
    if has_comparable {
        return stored;
    }
    let (count, arm_tokens, control_tokens) = paired_comparison(run, arm);
    if count == 0 || control_tokens == 0 {
        return None;
    }
    Some(js_round(((control_tokens - arm_tokens) as f64 / control_tokens as f64) * 1000.0) / 10.0)
}

fn render_lab_markdown(run: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    let aggregates = run
        .get("aggregates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let results = run
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let arms: Vec<String> = run
        .get("arms")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let run_id = run.get("run_id").and_then(Value::as_str).unwrap_or("");
    let started_at = run.get("started_at").and_then(Value::as_str).unwrap_or("");
    let project_root = run
        .get("project_root")
        .and_then(Value::as_str)
        .unwrap_or("");
    let measured_build = run.get("measured_build");
    let battery = run.get("battery").cloned().unwrap_or(json!({}));
    let model = run.get("model").cloned().unwrap_or(json!({}));
    let fixture_count = json_i64(battery.get("fixture_count"));
    let fixtures_sha = battery
        .get("fixtures_sha")
        .and_then(Value::as_str)
        .unwrap_or("");
    let battery_source = battery.get("source").and_then(Value::as_str).unwrap_or("");
    let model_name = model.get("name").and_then(Value::as_str).unwrap_or("");
    let model_price = json_f64(model.get("input_usd_per_mtok"));
    let dirty_suffix = if measured_build
        .and_then(|build| build.get("dirty"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        " (dirty tree)"
    } else {
        ""
    };

    lines.push(format!("## Benchmark Lab run {run_id}"));
    lines.push(String::new());
    lines.push(format!(
        "Measured {} at build {}{} on `{}`, battery `{}` ({} fixtures, sha `{}`), priced at {} (${}/Mtok input). Tokens are exact (o200k_base), not estimated.",
        started_at.chars().take(10).collect::<String>(),
        format_measured_build(measured_build),
        dirty_suffix,
        project_label(project_root),
        battery_source,
        fixture_count,
        fixtures_sha,
        model_name,
        model_price,
    ));
    lines.push(String::new());
    lines.push(
        "| mode | tokens returned | tool calls | questions answered | token savings vs baseline | cost (USD) |"
            .to_string(),
    );
    lines.push(
        "|------|----------------:|-----------:|---------------------:|--------------------------:|----------:|"
            .to_string(),
    );
    let control = aggregates
        .iter()
        .find(|agg| agg.get("arm").and_then(Value::as_str) == Some("file-reading"));
    for agg in &aggregates {
        let arm = agg.get("arm").and_then(Value::as_str).unwrap_or("");
        let stored_savings = match agg.get("savings_vs_baseline_pct") {
            Some(Value::Number(number)) => number.as_f64(),
            _ => None,
        };
        lines.push(format!(
            "| {} | {} | {} | {}/{} | {} | ${:.4} |",
            lab_arm_label(arm),
            fmt_int(json_i64(agg.get("total_tokens"))),
            fmt_int(json_i64(agg.get("total_calls"))),
            json_i64(agg.get("success_count")),
            json_i64(agg.get("fixtures")),
            savings_cell(
                arm,
                effective_savings(run, arm, stored_savings),
                control.is_some()
            ),
            json_f64(agg.get("cost_usd")),
        ));
    }
    lines.push(String::new());

    if let Some(control) = control {
        let control_success = json_i64(control.get("success_count"));
        let control_fixtures = json_i64(control.get("fixtures"));
        for agg in &aggregates {
            let arm = agg.get("arm").and_then(Value::as_str).unwrap_or("");
            if arm == "file-reading" {
                continue;
            }
            let label = lab_arm_label(arm);
            let (count, arm_tokens, control_tokens) = paired_comparison(run, arm);
            if count == 0 {
                lines.push(format!(
                    "- {label} answered {}/{} questions (baseline: {control_success}/{control_fixtures}). No question was answered by both, so their token costs are not comparable.",
                    json_i64(agg.get("success_count")),
                    json_i64(agg.get("fixtures")),
                ));
            } else {
                let pct = if control_tokens == 0 {
                    None
                } else {
                    Some(
                        js_round(
                            ((control_tokens - arm_tokens) as f64 / control_tokens as f64) * 1000.0,
                        ) / 10.0,
                    )
                };
                let savings = match pct {
                    None => String::new(),
                    Some(value) if value.abs() < f64::EPSILON => String::new(),
                    Some(value) if value > 0.0 => format!(" ({value:.1}% saved)"),
                    Some(value) => format!(" ({:.1}% more)", value.abs()),
                };
                let question_suffix = if count == 1 { "" } else { "s" };
                lines.push(format!(
                    "- {label} answered {}/{} questions (baseline: {control_success}/{control_fixtures}). On the {count} question{question_suffix} both answered, {label} spent {} tokens to the baseline's {}{savings}.",
                    json_i64(agg.get("success_count")),
                    json_i64(agg.get("fixtures")),
                    fmt_int(arm_tokens),
                    fmt_int(control_tokens),
                ));
            }
        }
        if aggregates
            .iter()
            .any(|agg| agg.get("arm").and_then(Value::as_str) != Some("file-reading"))
        {
            lines.push(String::new());
        }
    }

    let code_fixtures: Vec<&Value> = results
        .iter()
        .filter(|result| result.get("kind").and_then(Value::as_str) != Some("decision"))
        .collect();
    let any_code_success = code_fixtures.iter().any(|result| {
        result.get("arms").is_some_and(|arms| {
            arms.as_object().is_some_and(|map| {
                map.values().any(|measurement| {
                    measurement.get("success").and_then(Value::as_bool) == Some(true)
                })
            })
        })
    });
    if !code_fixtures.is_empty() && !any_code_success {
        lines.push(format!(
            "Warning: every code question ({}) was missed by every mode. This battery asks about trace-mcp's own codebase; run it against the trace-mcp project — other projects answer none of the code questions.",
            code_fixtures.len()
        ));
        lines.push(String::new());
    }

    lines.push(
        "Per-fixture cells are `tokens/✓` (tokens returned / expected answer found) or `tokens/✗` (expected answer not found). Kind: symbol = a code symbol to find, file = a file to include, decision = a recorded decision to retrieve."
            .to_string(),
    );
    lines.push(String::new());
    let header_cells: Vec<String> = arms
        .iter()
        .map(|arm| format!("{} (tokens/✓✗)", lab_arm_label(arm)))
        .collect();
    lines.push(format!("| fixture | kind | {} |", header_cells.join(" | ")));
    let separators: Vec<&str> = arms.iter().map(|_| "-----------------").collect();
    lines.push(format!("|---------|------|{}|", separators.join("|")));
    for result in &results {
        let fixture_id = result
            .get("fixture_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let kind = result.get("kind").and_then(Value::as_str).unwrap_or("");
        let cells: Vec<String> = arms
            .iter()
            .map(
                |arm| match result.get("arms").and_then(|arms| arms.get(arm)) {
                    None => "—".to_string(),
                    Some(measurement) => format!(
                        "{}/{}",
                        fmt_int(json_i64(measurement.get("tokens"))),
                        if measurement.get("success").and_then(Value::as_bool) == Some(true) {
                            "✓"
                        } else {
                            "✗"
                        }
                    ),
                },
            )
            .collect();
        lines.push(format!("| {fixture_id} | {kind} | {} |", cells.join(" | ")));
    }
    lines.push(String::new());

    let mut failures: Vec<String> = Vec::new();
    for result in &results {
        let fixture_id = result
            .get("fixture_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        for arm in &arms {
            let Some(measurement) = result.get("arms").and_then(|arms| arms.get(arm)) else {
                continue;
            };
            if measurement.get("success").and_then(Value::as_bool) != Some(true) {
                failures.push(format!(
                    "- {fixture_id} · {}: {}",
                    lab_arm_label(arm),
                    export_note(
                        measurement.get("note").and_then(Value::as_str),
                        project_root
                    )
                ));
            }
        }
    }
    if !failures.is_empty() {
        lines.push("Failures:".to_string());
        lines.extend(failures);
        lines.push(String::new());
    }

    lines.push(format!(
        "Re-run: open the Benchmark Lab tab in the trace-mcp app, pick the same arms, and compare against battery sha `{fixtures_sha}`. Runs are stored under `~/.trace/benchmark-runs/` (see `TRACE_MCP_DATA_DIR`)."
    ));
    format!("{}\n", lines.join("\n"))
}

// ── Benchmark Lab: run endpoint + runner ─────────────────────────────────

fn handle_lab_run(state: &Arc<State>, request: &HttpRequest) -> Result<HttpResponse, String> {
    let raw = String::from_utf8_lossy(&request.body).into_owned();
    let text = if raw.is_empty() {
        "{}".to_string()
    } else {
        raw
    };
    let parsed: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(error) => return Err(format!("SyntaxError: {error}")),
    };
    let obj: Map<String, Value> = if parsed.is_null() {
        Map::new()
    } else {
        parsed.as_object().cloned().unwrap_or_default()
    };

    let project_root = match obj.get("project").and_then(Value::as_str) {
        Some(value) => value.to_string(),
        None => {
            let registered = state.registry.list();
            match registered.first() {
                Some(entry) => entry.root.clone(),
                None => {
                    return Ok(json_error(
                        400,
                        "No project selected and none registered. Add a project first.",
                    ))
                }
            }
        }
    };
    let entry = state.registry.get(&project_root);
    let db_path = match entry.as_ref() {
        Some(entry) if !entry.db_path.is_empty() => entry.db_path.clone(),
        _ => {
            return Ok(json_error(
                400,
                format!("No index for {project_root}. Run `trace-mcp add {project_root}` first."),
            ))
        }
    };

    let arms_filter: Option<Vec<String>> = match obj.get("arms") {
        None | Some(Value::Null) => None,
        Some(Value::Array(values)) => {
            let mut ids = Vec::new();
            for value in values {
                match value.as_str() {
                    Some(arm) if is_lab_arm_id(arm) => ids.push(arm.to_string()),
                    _ => {
                        return Ok(json_error(
                            400,
                            "Unknown arm. See GET /api/benchmark-lab/arms.",
                        ))
                    }
                }
            }
            Some(ids)
        }
        Some(_) => {
            return Err("TypeError: parsed.arms.every is not a function".to_string());
        }
    };
    let fixture_ids: Option<Vec<String>> =
        obj.get("fixtureIds")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            });

    let run = run_lab(&project_root, Path::new(&db_path), arms_filter, fixture_ids)
        .map_err(|message| format!("Error: {message}"))?;
    let file = save_lab_run(state, &run).map_err(|message| format!("Error: {message}"))?;
    Ok(HttpResponse::json(
        200,
        &json!({ "run": run, "file": file }),
    ))
}

struct ArmDrive {
    calls: i64,
    text: String,
    retrieved_ids: Vec<String>,
    note: Option<String>,
}

fn read_file_or_null(abs_path: &Path) -> Option<String> {
    let meta = fs::metadata(abs_path).ok()?;
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return None;
    }
    let bytes = fs::read(abs_path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn resolve_control_files(
    server: &trace_mcp::Server,
    project_root: &str,
    fixture: &LabFixture,
    expected: &str,
) -> Vec<PathBuf> {
    let exact = Path::new(project_root).join(expected);
    if read_file_or_null(&exact).is_some() {
        return vec![exact];
    }
    let mut rows: Vec<String> = Vec::new();
    if let Ok(mut stmt) = server
        .context()
        .store
        .connection()
        .prepare("SELECT path FROM files WHERE status != 'error'")
    {
        if let Ok(mapped) = stmt.query_map([], |row| row.get::<_, String>(0)) {
            for row in mapped.flatten() {
                rows.push(row);
            }
        }
    }
    let suffix = format!("/{expected}");
    let base_matches: Vec<String> = rows
        .into_iter()
        .filter(|path| path == expected || path.ends_with(&suffix))
        .take(25)
        .collect();
    let readable: Vec<PathBuf> = base_matches
        .iter()
        .map(|path| Path::new(project_root).join(path))
        .filter(|abs| read_file_or_null(abs).is_some())
        .collect();
    if !readable.is_empty() {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for path in readable {
            if seen.insert(path.clone()) {
                out.push(path);
            }
        }
        return out;
    }
    if fixture.kind == "symbol" {
        if let Ok(result) = server.call_tool("search", json!({ "query": expected, "limit": 5 })) {
            if let Some(file) = result
                .get("items")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(|item| item.get("file"))
                .and_then(Value::as_str)
            {
                let candidate = Path::new(project_root).join(file);
                if read_file_or_null(&candidate).is_some() {
                    return vec![candidate];
                }
            }
        }
    }
    Vec::new()
}

fn drive_control(
    server: &trace_mcp::Server,
    project_root: &str,
    fixture: &LabFixture,
) -> Result<ArmDrive, String> {
    if fixture.kind == "decision" {
        let seeds = fixture.decisions_seed.clone().unwrap_or_default();
        let text = seeds
            .iter()
            .map(|seed| format!("# {}\n{}", seed.title, seed.content))
            .collect::<Vec<_>>()
            .join("\n\n");
        return Ok(ArmDrive {
            calls: seeds.len() as i64,
            retrieved_ids: seeds.iter().map(|seed| seed.title.clone()).collect(),
            note: if seeds.is_empty() {
                Some("no seeded decisions to re-read".to_string())
            } else {
                None
            },
            text,
        });
    }
    let mut texts: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for expected in &fixture.expected_ids {
        let files = resolve_control_files(server, project_root, fixture, expected);
        if files.is_empty() {
            missing.push(expected.clone());
            continue;
        }
        for abs in files {
            if !seen.insert(abs.clone()) {
                continue;
            }
            match read_file_or_null(&abs) {
                Some(content) => texts.push(content),
                None => missing.push(abs.to_string_lossy().into_owned()),
            }
        }
    }
    let retrieved_ids = fixture
        .expected_ids
        .iter()
        .filter(|expected| !missing.contains(expected))
        .cloned()
        .collect();
    Ok(ArmDrive {
        calls: (seen.len() + missing.len()) as i64,
        text: texts.join("\n"),
        retrieved_ids,
        note: if missing.is_empty() {
            None
        } else {
            Some(format!("unresolved files: {}", missing.join(", ")))
        },
    })
}

fn escape_fts_query(query: &str) -> String {
    let mut cleaned = String::with_capacity(query.len());
    for ch in query.chars() {
        if "'\"(){}[]*:^~!@#$%&".contains(ch) {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return String::new();
    }
    let mut terms: Vec<String> = Vec::new();
    for raw in cleaned.split_whitespace() {
        if matches!(raw.to_ascii_uppercase().as_str(), "OR" | "AND" | "NOT") {
            continue;
        }
        terms.push(format!("\"{}\"", raw.replace('"', "")));
    }
    terms.join(" ")
}

const DECISIONS_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS decisions (
    id              INTEGER PRIMARY KEY,
    title           TEXT NOT NULL,
    content         TEXT NOT NULL,
    type            TEXT NOT NULL,
    project_root    TEXT NOT NULL,
    service_name    TEXT,
    symbol_id       TEXT,
    file_path       TEXT,
    tags            TEXT,
    valid_from      TEXT NOT NULL,
    valid_until     TEXT,
    session_id      TEXT,
    source          TEXT NOT NULL DEFAULT 'manual',
    confidence      REAL NOT NULL DEFAULT 1.0,
    git_branch      TEXT,
    review_status   TEXT,
    created_at      TEXT NOT NULL,
    hit_count       INTEGER NOT NULL DEFAULT 0,
    last_hit_at     TEXT,
    updated_at      INTEGER
);
CREATE VIRTUAL TABLE IF NOT EXISTS decisions_fts USING fts5(
    title,
    content,
    tags,
    content=decisions,
    content_rowid=id,
    tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS decisions_ai AFTER INSERT ON decisions BEGIN
    INSERT INTO decisions_fts(rowid, title, content, tags)
    VALUES (new.id, new.title, new.content, new.tags);
END;
"#;

fn run_decision_query(fixture: &LabFixture, limit: i64) -> Result<Vec<(String, String)>, String> {
    let tmp_root = create_private_temp_dir("trace-lab-decision-")?;
    let result = (|| -> Result<Vec<(String, String)>, String> {
        let db_path = tmp_root.join("decisions.db");
        let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;
        conn.execute_batch(DECISIONS_DDL)
            .map_err(|e| e.to_string())?;
        let project_root = "/__benchmark_lab__";
        let now = iso8601_now();
        for seed in fixture.decisions_seed.clone().unwrap_or_default() {
            let tags_json = seed
                .tags
                .as_ref()
                .filter(|tags| !tags.is_empty())
                .map(|tags| serde_json::to_string(tags).unwrap_or_else(|_| "[]".into()));
            conn.execute(
                "INSERT INTO decisions (title, content, type, project_root, service_name, \
                 symbol_id, file_path, tags, valid_from, session_id, source, confidence, \
                 git_branch, review_status, created_at, hit_count, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, NULL, 'manual', 1.0, NULL, NULL, ?8, 0, ?9)",
                rusqlite::params![
                    seed.title,
                    seed.content,
                    seed.kind,
                    project_root,
                    seed.symbol_id,
                    seed.file_path,
                    tags_json,
                    now,
                    now_ms() as i64,
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        let filters = fixture.decision_filters.clone().unwrap_or_default();
        let mut conditions: Vec<String> = vec!["d.project_root = ?".into()];
        let mut params_vec: Vec<SqlValue> = vec![SqlValue::Text(project_root.to_string())];
        if let Some(kind) = &filters.kind {
            conditions.push("d.type = ?".into());
            params_vec.push(SqlValue::Text(kind.clone()));
        }
        if let Some(tag) = &filters.tag {
            conditions.push("d.tags LIKE '%' || ? || '%'".into());
            params_vec.push(SqlValue::Text(tag.clone()));
        }
        conditions.push("d.valid_until IS NULL".into());
        conditions.push("(d.review_status IS NULL OR d.review_status = 'approved')".into());
        let search = filters
            .search
            .clone()
            .unwrap_or_else(|| fixture.query.clone());
        let safe = escape_fts_query(&search);
        if safe.is_empty() {
            return Ok(Vec::new());
        }
        let where_clause = format!("WHERE {}", conditions.join(" AND "));
        let sql = format!(
            "SELECT d.title, d.content FROM decisions d \
             JOIN (SELECT rowid AS rid, rank AS fts_rank FROM decisions_fts \
                   WHERE decisions_fts MATCH ?) fr ON fr.rid = d.id \
             {where_clause} \
             ORDER BY fr.fts_rank ASC, \
             CASE WHEN d.source = 'manual' OR d.review_status = 'approved' THEN 0 ELSE 1 END ASC, \
             d.valid_from DESC LIMIT ?"
        );
        let mut final_params: Vec<SqlValue> = vec![SqlValue::Text(safe)];
        final_params.extend(params_vec);
        final_params.push(SqlValue::Integer(limit.max(1)));
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params_from_iter(final_params.iter()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    })();
    let _ = fs::remove_dir_all(&tmp_root);
    result
}

fn drive_minimal(
    server: &trace_mcp::Server,
    fixture: &LabFixture,
    k: i64,
) -> Result<ArmDrive, String> {
    if fixture.kind == "symbol" {
        let result = server
            .call_tool(
                "search",
                json!({ "query": fixture.query, "limit": k.max(10) }),
            )
            .map_err(|e| e.to_string())?;
        let items = result
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let top: Vec<Value> = items
            .iter()
            .take(k as usize)
            .map(|item| {
                json!({
                    "symbol_id": item.get("symbol_id").and_then(Value::as_str).unwrap_or(""),
                    "name": item.get("name").and_then(Value::as_str).unwrap_or(""),
                    "file": item.get("file").and_then(Value::as_str).unwrap_or(""),
                    "line": item.get("line").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        let retrieved_ids: Vec<String> = top
            .iter()
            .filter_map(|item| {
                item.get("symbol_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect();
        let text = serde_json::to_string(&top).map_err(|e| e.to_string())?;
        return Ok(ArmDrive {
            calls: 1,
            text,
            note: if top.is_empty() {
                Some("search returned nothing".to_string())
            } else {
                None
            },
            retrieved_ids,
        });
    }
    if fixture.kind == "file" {
        let result = server.call_tool(
            "search_text",
            json!({
                "query": fixture.query,
                "max_results": k.max(10),
                "context_lines": 0,
                "grouping": "flat",
            }),
        );
        let matches = match result {
            Ok(value) => value
                .get("matches")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            Err(_) => {
                return Ok(ArmDrive {
                    calls: 1,
                    text: String::new(),
                    retrieved_ids: Vec::new(),
                    note: Some("search_text failed".to_string()),
                })
            }
        };
        let mut seen: Vec<String> = Vec::new();
        for m in &matches {
            if let Some(file) = m.get("file").and_then(Value::as_str) {
                if !seen.iter().any(|existing| existing == file) {
                    seen.push(file.to_string());
                }
                if seen.len() as i64 >= k {
                    break;
                }
            }
        }
        let text = serde_json::to_string(&seen).map_err(|e| e.to_string())?;
        return Ok(ArmDrive {
            calls: 1,
            text,
            note: if seen.is_empty() {
                Some("search_text matched no files".to_string())
            } else {
                None
            },
            retrieved_ids: seen,
        });
    }
    let decisions = run_decision_query(fixture, k.max(20))?;
    let titles: Vec<String> = decisions
        .iter()
        .take(k as usize)
        .map(|(title, _)| title.clone())
        .collect();
    let text = serde_json::to_string(&titles).map_err(|e| e.to_string())?;
    Ok(ArmDrive {
        calls: 1,
        text,
        note: if titles.is_empty() {
            Some("no decisions recalled".to_string())
        } else {
            None
        },
        retrieved_ids: titles,
    })
}

fn drive_standard(
    server: &trace_mcp::Server,
    fixture: &LabFixture,
    k: i64,
) -> Result<ArmDrive, String> {
    if fixture.kind == "symbol" {
        let result = server
            .call_tool(
                "search",
                json!({ "query": fixture.query, "limit": k.max(10) }),
            )
            .map_err(|e| e.to_string())?;
        let items = result
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let top: Vec<&Value> = items.iter().take(k as usize).collect();
        let ids: Vec<String> = top
            .iter()
            .map(|item| {
                item.get("symbol_id")
                    .or_else(|| item.get("fqn"))
                    .or_else(|| item.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        let mut calls = 1;
        let mut source = String::new();
        if let Some(first_id) = ids.first() {
            calls = 2;
            if let Ok(got) = server.call_tool(
                "get_symbol",
                json!({ "symbol_id": first_id, "max_lines": 60 }),
            ) {
                source = got
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
            }
        }
        let text = serde_json::to_string(&json!({ "hits": ids, "top_source": source }))
            .map_err(|e| e.to_string())?;
        return Ok(ArmDrive {
            calls,
            text,
            note: if ids.is_empty() {
                Some("search returned nothing".to_string())
            } else {
                None
            },
            retrieved_ids: ids,
        });
    }
    if fixture.kind == "file" {
        let packed = server
            .call_tool(
                "pack_context",
                json!({
                    "scope": "feature",
                    "query": fixture.query,
                    "max_tokens": 8000,
                    "format": "markdown",
                    "strategy": "most_relevant",
                    "compress": false,
                    "include": ["outlines", "source"],
                }),
            )
            .map_err(|e| e.to_string())?;
        let content = packed
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let header_re = Regex::new(r"(?m)^###[ \t]+([^\n`(]+?)(?:[ \t]+\(truncated\))?[ \t]*$")
            .map_err(|e| e.to_string())?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut ordered: Vec<String> = Vec::new();
        for caps in header_re.captures_iter(&content) {
            let candidate = caps
                .get(1)
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
            if !candidate.is_empty() && seen.insert(candidate.clone()) {
                ordered.push(candidate);
            }
        }
        ordered.truncate(k as usize);
        return Ok(ArmDrive {
            calls: 1,
            text: content,
            note: if ordered.is_empty() {
                Some("packContext included no files".to_string())
            } else {
                None
            },
            retrieved_ids: ordered,
        });
    }
    let decisions = run_decision_query(fixture, 20)?;
    let top: Vec<Value> = decisions
        .iter()
        .take(k as usize)
        .map(|(title, content)| {
            json!({
                "title": title,
                "content": content.chars().take(500).collect::<String>(),
            })
        })
        .collect();
    let retrieved_ids: Vec<String> = top
        .iter()
        .filter_map(|item| {
            item.get("title")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    let text = serde_json::to_string(&top).map_err(|e| e.to_string())?;
    Ok(ArmDrive {
        calls: 1,
        text,
        note: if top.is_empty() {
            Some("no decisions recalled".to_string())
        } else {
            None
        },
        retrieved_ids,
    })
}

fn matched_count(retrieved: &[String], expected: &[String]) -> usize {
    let lowered: Vec<String> = retrieved.iter().map(|r| r.to_lowercase()).collect();
    expected
        .iter()
        .filter(|exp| {
            let needle = exp.to_lowercase();
            lowered.iter().any(|value| value.contains(&needle))
        })
        .count()
}

fn median(values: &[i64]) -> i64 {
    if values.is_empty() {
        return 0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        js_round((sorted[mid - 1] + sorted[mid]) as f64 / 2.0) as i64
    }
}

fn num_value(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

fn measured_build_info() -> Value {
    let version = env!("CARGO_PKG_VERSION").to_string();
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut commit = "unknown".to_string();
    let mut dirty: Option<bool> = None;
    if let Ok(output) = Command::new("git")
        .args(["rev-parse", "--short=8", "HEAD"])
        .current_dir(&repo_root)
        .output()
    {
        if output.status.success() {
            commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if let Ok(status) = Command::new("git")
                .args(["status", "--porcelain"])
                .current_dir(&repo_root)
                .output()
            {
                if status.status.success() {
                    dirty = Some(!String::from_utf8_lossy(&status.stdout).trim().is_empty());
                }
            }
        }
    }
    let mut obj = Map::new();
    obj.insert("version".into(), json!(version));
    obj.insert("commit".into(), json!(commit));
    if dirty == Some(true) {
        obj.insert("dirty".into(), json!(true));
    }
    Value::Object(obj)
}

/// Random lowercase hex string from `/dev/urandom` (with a time/PID/address
/// mixed xorshift fallback when the device cannot be read).
fn rand_hex(byte_count: usize) -> String {
    let mut bytes = vec![0u8; byte_count];
    if let Ok(mut file) = fs::File::open("/dev/urandom") {
        if file.read_exact(&mut bytes).is_ok() {
            return bytes.iter().map(|b| format!("{b:02x}")).collect();
        }
    }
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 32)
        ^ (&bytes as *const Vec<u8> as u64);
    let mut out = String::with_capacity(byte_count * 2);
    for _ in 0..byte_count {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let value = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
        out.push_str(&format!("{:02x}", (value >> 56) as u8));
    }
    out
}

/// Create a fresh owner-only scratch directory under the system temp dir.
///
/// Mirrors TS `fs.mkdtempSync(path.join(os.tmpdir(), prefix))`: the name has a
/// random suffix (never a predictable PID/counter path), creation is a single
/// `mkdir` that fails atomically with `AlreadyExists` and retries a new suffix
/// (nothing is pre-removed or reused), and the directory mode is 0700 so no
/// other local user can enter it or plant files/symlinks inside.
fn create_private_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    for _ in 0..32 {
        let candidate = base.join(format!("{prefix}{}", rand_hex(8)));
        let created = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = fs::DirBuilder::new();
                builder.mode(0o700);
                builder.create(&candidate)
            }
            #[cfg(not(unix))]
            {
                fs::create_dir(&candidate)
            }
        };
        match created {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    // Normalize after mkdir too, so a restrictive/adverse umask
                    // cannot leave the scratch dir unenterable.
                    if let Err(error) =
                        fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700))
                    {
                        let _ = fs::remove_dir(&candidate);
                        return Err(error.to_string());
                    }
                }
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err(format!(
        "could not create a unique private temp directory with prefix {prefix:?}"
    ))
}

fn make_run_id(started_at_iso: &str) -> String {
    let before_fraction = started_at_iso.split('.').next().unwrap_or(started_at_iso);
    let stamp = before_fraction.replace(['-', ':'], "").replace('T', "-");
    format!("lab-{stamp}-{}", rand_hex(3))
}

fn run_lab(
    project_root: &str,
    db_path: &Path,
    arms: Option<Vec<String>>,
    filter_ids: Option<Vec<String>>,
) -> Result<Value, String> {
    let started_at = iso8601_now();
    if !db_path.exists() {
        return Err(format!(
            "Benchmark Lab needs an indexed project. Run `trace-mcp add {project_root}` first (no index DB at {}).",
            db_path.display()
        ));
    }
    let all_fixtures = load_lab_fixtures();
    let fixtures: Vec<LabFixture> = all_fixtures
        .into_iter()
        .filter(|fixture| match &filter_ids {
            None => true,
            Some(ids) => ids.iter().any(|id| id == &fixture.id),
        })
        .collect();
    if fixtures.is_empty() {
        return Err(
            "Benchmark Lab battery is empty — no fixtures matched the requested filter."
                .to_string(),
        );
    }
    let requested_arms: Vec<String> = match arms {
        Some(arms) => arms,
        None => LAB_ARM_IDS.iter().map(|id| id.to_string()).collect(),
    };
    for arm in &requested_arms {
        if !is_lab_arm_id(arm) {
            return Err(format!("Unknown Benchmark Lab arm: {arm}."));
        }
    }
    let price = LAB_INPUT_USD_PER_MTOK;
    let server = trace_mcp::Server::new(project_root, db_path).map_err(|e| e.to_string())?;

    let mut results: Vec<Value> = Vec::new();
    for fixture in &fixtures {
        let k = fixture.k.unwrap_or(10);
        let mut arm_results = Map::new();
        for arm in &requested_arms {
            let t0 = Instant::now();
            let outcome: Result<ArmDrive, String> = match arm.as_str() {
                "file-reading" => drive_control(&server, project_root, fixture),
                "minimal" => drive_minimal(&server, fixture, k),
                _ => drive_standard(&server, fixture, k),
            };
            let ms = t0.elapsed().as_millis() as i64;
            let measurement = match outcome {
                Err(message) => json!({
                    "calls": 0,
                    "tokens": 0,
                    "success": false,
                    "ms": ms,
                    "recall_at_k": Value::Null,
                    "note": format!("error: {message}"),
                }),
                Ok(drive) => {
                    let tokens = if drive.text.is_empty() {
                        0
                    } else {
                        trace_token::estimate_tokens(&drive.text) as i64
                    };
                    if arm == "file-reading" {
                        let matched = matched_count(&drive.retrieved_ids, &fixture.expected_ids);
                        let success = !fixture.expected_ids.is_empty()
                            && matched == fixture.expected_ids.len();
                        let mut measurement = json!({
                            "calls": drive.calls,
                            "tokens": tokens,
                            "success": success,
                            "ms": ms,
                            "recall_at_k": Value::Null,
                        });
                        if let Some(note) = &drive.note {
                            if !success {
                                measurement["note"] = json!(note);
                            }
                        }
                        measurement
                    } else {
                        let top_ids: Vec<String> = drive
                            .retrieved_ids
                            .iter()
                            .take(k as usize)
                            .cloned()
                            .collect();
                        let matched = matched_count(&top_ids, &fixture.expected_ids);
                        let recall = if fixture.expected_ids.is_empty() {
                            1.0
                        } else {
                            matched as f64 / fixture.expected_ids.len() as f64
                        };
                        let success = recall >= fixture.min_recall_at_k;
                        let mut measurement = json!({
                            "calls": drive.calls,
                            "tokens": tokens,
                            "success": success,
                            "ms": ms,
                            "recall_at_k": num_value(recall),
                        });
                        if let Some(note) = &drive.note {
                            if recall < fixture.min_recall_at_k {
                                measurement["note"] = json!(note);
                            }
                        }
                        measurement
                    }
                }
            };
            arm_results.insert(arm.clone(), measurement);
        }
        results.push(json!({
            "fixture_id": fixture.id,
            "kind": fixture.kind,
            "query": fixture.query,
            "k": k,
            "baseline": num_value(fixture.min_recall_at_k),
            "arms": Value::Object(arm_results),
        }));
    }

    let finished_at = iso8601_now();
    let has_control = requested_arms.iter().any(|arm| arm == "file-reading");
    let mut aggregates: Vec<Value> = Vec::new();
    for arm in &requested_arms {
        let per: Vec<&Value> = results
            .iter()
            .filter_map(|result| result.get("arms").and_then(|arms| arms.get(arm)))
            .collect();
        let success_count = per
            .iter()
            .filter(|m| m.get("success").and_then(Value::as_bool) == Some(true))
            .count() as i64;
        let total_tokens: i64 = per.iter().map(|m| json_i64(m.get("tokens"))).sum();
        let total_calls: i64 = per.iter().map(|m| json_i64(m.get("calls"))).sum();
        let total_ms: i64 = per.iter().map(|m| json_i64(m.get("ms"))).sum();
        let tokens_list: Vec<i64> = per.iter().map(|m| json_i64(m.get("tokens"))).collect();
        let median_tokens = median(&tokens_list);

        let mut comparable_fixtures = if arm == "file-reading" {
            success_count
        } else {
            0
        };
        let mut savings: Option<f64> = None;
        if arm != "file-reading" && has_control {
            comparable_fixtures = 0;
            let mut arm_tokens = 0i64;
            let mut baseline_tokens = 0i64;
            for result in &results {
                let arms = result.get("arms");
                let mine = arms.and_then(|arms| arms.get(arm));
                let control = arms.and_then(|arms| arms.get("file-reading"));
                let (Some(mine), Some(control)) = (mine, control) else {
                    continue;
                };
                if mine.get("success").and_then(Value::as_bool) != Some(true)
                    || control.get("success").and_then(Value::as_bool) != Some(true)
                {
                    continue;
                }
                comparable_fixtures += 1;
                arm_tokens += json_i64(mine.get("tokens"));
                baseline_tokens += json_i64(control.get("tokens"));
            }
            savings = if comparable_fixtures == 0 || baseline_tokens == 0 {
                None
            } else {
                Some(
                    js_round(
                        ((baseline_tokens - arm_tokens) as f64 / baseline_tokens as f64) * 1000.0,
                    ) / 10.0,
                )
            };
        }
        let fixtures_count = per.len() as i64;
        let success_rate = if fixtures_count == 0 {
            0.0
        } else {
            js_round((success_count as f64 / fixtures_count as f64) * 1000.0) / 10.0
        };
        let cost_usd = js_round((total_tokens as f64 / 1_000_000.0) * price * 10000.0) / 10000.0;
        aggregates.push(json!({
            "arm": arm,
            "fixtures": fixtures_count,
            "success_count": success_count,
            "success_rate": num_value(success_rate),
            "total_tokens": total_tokens,
            "total_calls": total_calls,
            "total_ms": total_ms,
            "median_tokens_per_fixture": median_tokens,
            "comparable_fixtures": comparable_fixtures,
            "savings_vs_baseline_pct": saved_or_null(savings),
            "cost_usd": num_value(cost_usd),
        }));
    }

    Ok(json!({
        "schema_version": LAB_SCHEMA_VERSION,
        "run_id": make_run_id(&started_at),
        "started_at": started_at,
        "finished_at": finished_at,
        "project_root": project_root,
        "battery": {
            "source": LAB_BATTERY_SOURCE,
            "fixtures_dir": FIXTURES_DIR_LABEL,
            "fixtures_sha": hash_fixtures_dir(),
            "fixture_count": fixtures.len(),
        },
        "measured_build": measured_build_info(),
        "model": { "name": LAB_MODEL_NAME, "input_usd_per_mtok": LAB_INPUT_USD_PER_MTOK },
        "arms": requested_arms,
        "results": results,
        "aggregates": aggregates,
    }))
}

fn saved_or_null(value: Option<f64>) -> Value {
    match value {
        Some(v) => num_value(v),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_with(var: &str) -> ProviderEnv {
        let mut env = ProviderEnv::default();
        match var {
            "GROQ_API_KEY" => env.groq_api_key = Some("k".into()),
            "ANTHROPIC_API_KEY" => env.anthropic_api_key = Some("k".into()),
            "OPENAI_API_KEY" => env.openai_api_key = Some("k".into()),
            "VERTEX" => {
                env.google_access_token = Some("tok".into());
                env.google_cloud_project = Some("proj".into());
            }
            _ => {}
        }
        env
    }

    #[test]
    fn provider_resolution_matches_ts_precedence() {
        let opts = ProviderOpts::default();
        let env = ProviderEnv::default();
        let err = resolve_provider(&opts, None, &env).unwrap_err();
        assert!(err.starts_with("No LLM provider found."));
        assert!(err.contains("GROQ_API_KEY"));

        let p = resolve_provider(&opts, None, &env_with("GROQ_API_KEY")).unwrap();
        assert_eq!(p.name, "groq (llama-3.3-70b-versatile)");
        let p = resolve_provider(&opts, None, &env_with("ANTHROPIC_API_KEY")).unwrap();
        assert_eq!(p.name, "anthropic (claude-sonnet-4-6)");
        let p = resolve_provider(&opts, None, &env_with("OPENAI_API_KEY")).unwrap();
        assert_eq!(p.name, "openai (gpt-4o-mini)");
        let p = resolve_provider(&opts, None, &env_with("VERTEX")).unwrap();
        assert_eq!(p.name, "vertex (gemini-2.5-flash)");

        let explicit = ProviderOpts {
            model: Some("custom-model".into()),
            provider: Some("groq".into()),
        };
        let err = resolve_provider(&explicit, None, &env).unwrap_err();
        assert_eq!(
            err,
            "GROQ_API_KEY environment variable is required for Groq provider"
        );
        let p = resolve_provider(&explicit, None, &env_with("GROQ_API_KEY")).unwrap();
        assert_eq!(p.name, "groq (custom-model)");
    }

    #[test]
    fn provider_gate_and_config_fallback() {
        let mut config = AiConfig {
            enabled: true,
            features_inference: false,
            ..AiConfig::default()
        };
        let env = ProviderEnv::default();
        let err = resolve_provider(&ProviderOpts::default(), Some(&config), &env).unwrap_err();
        assert!(err.starts_with("AI inference is disabled in settings"));

        config.features_inference = true;
        config.provider = "openai".into();
        config.api_key = Some("sk-test".into());
        let p = resolve_provider(&ProviderOpts::default(), Some(&config), &env).unwrap();
        assert_eq!(p.name, "openai (gpt-4o-mini)");

        let ollama = AiConfig {
            enabled: true,
            provider: "ollama".into(),
            base_url: None,
            ..AiConfig::default()
        };
        let p = resolve_provider(&ProviderOpts::default(), Some(&ollama), &env).unwrap();
        assert_eq!(p.name, "ollama (llama3.2)");
        assert_eq!(
            p.kind,
            ProviderKind::OpenAiCompatible {
                provider_name: "ollama".into(),
                base_url: "http://localhost:11434/v1".into(),
                api_key: String::new(),
                model: "llama3.2".into(),
            }
        );
    }

    #[test]
    fn provider_vertex_requires_token_and_project() {
        let explicit = ProviderOpts {
            provider: Some("vertex".into()),
            model: None,
        };
        let err = resolve_provider(&explicit, None, &ProviderEnv::default()).unwrap_err();
        assert_eq!(
            err,
            "GOOGLE_ACCESS_TOKEN environment variable (or ai.api_key) is required for Vertex AI provider"
        );
        let env = ProviderEnv {
            google_access_token: Some("tok".into()),
            ..ProviderEnv::default()
        };
        let err = resolve_provider(&explicit, None, &env).unwrap_err();
        assert_eq!(
            err,
            "GOOGLE_CLOUD_PROJECT environment variable (or ai.vertex_project) is required for Vertex AI provider"
        );
    }

    #[test]
    fn fixtures_are_embedded_sorted_and_hashed() {
        let fixtures = load_lab_fixtures();
        assert_eq!(fixtures.len(), 8);
        assert_eq!(fixtures[0].id, "01-search-indexer-entry-point");
        assert_eq!(fixtures[7].id, "08-decisions-tag-filter");
        let sha = hash_fixtures_dir();
        assert_eq!(sha.len(), 16);
        assert!(sha.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn retrieval_mode_matches_ts_shape() {
        assert_eq!(select_retrieval_mode("gatherContext"), "single");
        assert_eq!(select_retrieval_mode("src/ai/ask-shared.ts"), "get");
        assert_eq!(select_retrieval_mode("store.ts"), "get");
        assert_eq!(select_retrieval_mode("User.profile"), "single");
        assert_eq!(select_retrieval_mode("where is gatherContext"), "single");
    }

    #[test]
    fn strip_context_keeps_question_only() {
        let (role, content) =
            strip_context_from_message("user", "## Code Context\n\nabc\n\n## Question\n\nwhy?");
        assert_eq!(role, "user");
        assert_eq!(content, "why?");
        let (_, unchanged) = strip_context_from_message("user", "plain");
        assert_eq!(unchanged, "plain");
        let (_, assistant) = strip_context_from_message("assistant", "## Question\n\nx");
        assert_eq!(assistant, "## Question\n\nx");
    }

    #[test]
    fn markdown_helpers_match_ts_formatting() {
        assert_eq!(fmt_int(0), "0");
        assert_eq!(fmt_int(1234), "1,234");
        assert_eq!(fmt_int(1234567), "1,234,567");
        assert_eq!(savings_cell("file-reading", None, true), "— (baseline)");
        assert_eq!(
            savings_cell("minimal", Some(50.0), false),
            "— (no baseline)"
        );
        assert_eq!(savings_cell("minimal", None, true), "— (not comparable)");
        assert_eq!(savings_cell("minimal", Some(12.5), true), "12.5% saved");
        assert_eq!(savings_cell("minimal", Some(-12.5), true), "12.5% more");
        assert_eq!(savings_cell("minimal", Some(0.0), true), "0.0%");
        assert_eq!(project_label("/Users/x/projects/trace-mcp"), "trace-mcp");
        assert_eq!(
            format_measured_build(Some(&json!({"version": "1.2.3", "commit": "abcdef12"}))),
            "1.2.3@abcdef12"
        );
        assert_eq!(
            format_measured_build(Some(&json!({"version": "1.2.3", "commit": "unknown"}))),
            "1.2.3"
        );
    }

    #[test]
    fn jsonc_stripping_handles_comments_and_trailing_commas() {
        let raw = r#"{
            // comment
            "ai": { "enabled": true, "provider": "openai", },
            "url": "http://example.com//not-a-comment",
        }"#;
        let stripped = strip_json_comments(raw);
        let parsed: Value = serde_json::from_str(&stripped).unwrap();
        assert_eq!(parsed["ai"]["provider"], "openai");
        assert_eq!(parsed["url"], "http://example.com//not-a-comment");
    }

    #[test]
    fn private_temp_dir_is_unique_and_owner_only() {
        let first = create_private_temp_dir("trace-lab-test-").expect("first scratch dir");
        let second = create_private_temp_dir("trace-lab-test-").expect("second scratch dir");
        assert_ne!(first, second);
        assert!(first.is_dir() && second.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&first).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "scratch dir mode {mode:o}");
        }
        let _ = fs::remove_dir_all(&first);
        let _ = fs::remove_dir_all(&second);
    }

    #[test]
    fn run_id_stamp_matches_ts_shape() {
        let id = make_run_id("2026-12-23T14:05:09.123Z");
        assert!(id.starts_with("lab-20261223-140509-"), "{id}");
        assert_eq!(id.rsplit('-').next().unwrap().len(), 6);
    }

    #[test]
    fn lab_run_validation_shape() {
        assert!(is_lab_run(&json!({
            "schema_version": 1,
            "run_id": "lab-x",
            "results": [],
            "aggregates": [],
        })));
        assert!(!is_lab_run(
            &json!({"schema_version": 2, "run_id": "lab-x", "results": [], "aggregates": []})
        ));
        assert!(!is_lab_run(&json!({"schema_version": 1})));
    }

    #[test]
    fn decision_query_returns_expected_titles() {
        let fixtures = load_lab_fixtures();
        let fts = fixtures
            .iter()
            .find(|f| f.id == "07-decisions-fts-search")
            .unwrap();
        let decisions = run_decision_query(fts, 10).unwrap();
        let titles: Vec<&str> = decisions.iter().map(|(t, _)| t.as_str()).collect();
        assert!(titles.contains(&"WAL checkpoint policy"), "{titles:?}");
        assert!(titles.contains(&"Bound WAL growth"), "{titles:?}");
        assert_eq!(titles[0], "WAL checkpoint policy");

        let tag = fixtures
            .iter()
            .find(|f| f.id == "08-decisions-tag-filter")
            .unwrap();
        let decisions = run_decision_query(tag, 10).unwrap();
        let titles: Vec<&str> = decisions.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(titles, vec!["Plugin registry default set"]);
    }

    #[test]
    fn benchmark_lab_standard_file_arm_parses_rust_pack_context_sections() {
        let tmp = trace_testkit::TempDir::new("bench-pack");
        trace_testkit::write_file(
            tmp.path(),
            "src/ai/ask-shared.ts",
            "export function gatherContext(): string {\n  return 'context';\n}\n",
        );
        trace_testkit::write_file(
            tmp.path(),
            "src/indexer/pipeline.ts",
            "export class IndexingPipeline {\n  run(): number {\n    return 1;\n  }\n}\n",
        );
        let options = trace_index::IndexOptions::new(tmp.path(), tmp.db_path());
        let report = trace_index::index_repository(&options).unwrap();
        assert_eq!(report.files_failed, 0, "{:?}", report.errors);
        let server = trace_mcp::Server::new(tmp.path(), tmp.db_path()).unwrap();

        let fixture = load_lab_fixtures()
            .into_iter()
            .find(|f| f.id == "05-context-ask-shared")
            .expect("embedded fixture 05");
        let drive = drive_standard(&server, &fixture, 10).unwrap();
        assert_eq!(drive.calls, 1);
        assert!(drive.note.is_none(), "unexpected note: {:?}", drive.note);
        assert_eq!(
            drive.retrieved_ids.first().map(String::as_str),
            Some("src/ai/ask-shared.ts"),
            "{:?}",
            drive.retrieved_ids
        );
        assert!(
            drive.text.contains("### src/ai/ask-shared.ts"),
            "{}",
            drive.text
        );
        assert!(drive.text.contains("## Source Code"), "{}", drive.text);

        let root = tmp.path().to_string_lossy().into_owned();
        let run = run_lab(
            &root,
            &tmp.db_path(),
            Some(vec!["standard".to_string()]),
            Some(vec![
                "05-context-ask-shared".to_string(),
                "06-context-pipeline".to_string(),
            ]),
        )
        .unwrap();
        let results = run["results"].as_array().expect("results array");
        assert_eq!(results.len(), 2);
        for result in results {
            let standard = &result["arms"]["standard"];
            assert_eq!(
                standard["success"], true,
                "{}: {}",
                result["fixture_id"], standard
            );
            assert!(
                standard.get("note").is_none(),
                "{}: {}",
                result["fixture_id"],
                standard
            );
            assert!(
                standard["tokens"].as_i64().unwrap_or(0) > 0,
                "{}: {}",
                result["fixture_id"],
                standard
            );
        }
    }
}
