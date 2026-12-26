// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP JSON-RPC server over stdio (newline-delimited JSON messages) plus the
//! transport-agnostic message handler used by tests and future HTTP daemon.

use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde::Serialize;
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

use crate::instructions::{self, AgentBehavior, ClientProfile, Verbosity};
use crate::presets::{self, ResolvedPreset};
use crate::protocol::{
    error, error_codes, negotiated_protocol_version_static, parse_wire_message, success,
    write_error_envelope, write_success_raw_result, write_success_text_result,
    write_success_value_result, ErrorDataRef, MethodField, WireMessage, SERVER_DESCRIPTION,
    SERVER_NAME, SERVER_TITLE, SERVER_VERSION, SERVER_WEBSITE_URL,
};
use crate::tools::{FastBuildHasher, ToolContext, ToolRegistry};

/// Static `null` payload used when an optional params field is absent.
static NULL_VALUE: Value = Value::Null;

/// Options controlling the server session surface.
#[derive(Debug, Clone)]
pub struct ServerOptions {
    /// Preset name (`None` falls back to `TRACE_MCP_PRESET` / `minimal`).
    /// Also drives the `initialize` instructions surface.
    pub preset: Option<String>,
    /// Serve the full tool surface (`?surface=full` from the stdio proxy)
    /// for `tools/list`/`tools/call` while keeping the instructions surface
    /// derived from `preset` (TS `serveFullSurface`).
    pub serve_full_surface: bool,
    pub instructions_verbosity: Verbosity,
    pub agent_behavior: AgentBehavior,
    /// `auto` / `off` / a profile name; `None` uses the env override or `auto`.
    pub client_profile: Option<String>,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub detected_frameworks: String,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self::from_env()
    }
}

impl ServerOptions {
    /// Read `TRACE_MCP_PRESET` / `TRACE_MCP_CLIENT_PROFILE` like the TS config.
    pub fn from_env() -> Self {
        let preset = std::env::var("TRACE_MCP_PRESET")
            .ok()
            .filter(|value| !value.is_empty())
            .or_else(|| Some(presets::DEFAULT_PRESET.to_string()));
        let client_profile = std::env::var("TRACE_MCP_CLIENT_PROFILE")
            .ok()
            .filter(|value| !value.is_empty());
        Self {
            preset,
            serve_full_surface: false,
            instructions_verbosity: Verbosity::Full,
            agent_behavior: AgentBehavior::Off,
            client_profile,
            include: Vec::new(),
            exclude: Vec::new(),
            detected_frameworks: "none".to_string(),
        }
    }

    pub fn with_preset(mut self, preset: impl Into<String>) -> Self {
        self.preset = Some(preset.into());
        self
    }

    pub fn with_instructions_verbosity(mut self, verbosity: Verbosity) -> Self {
        self.instructions_verbosity = verbosity;
        self
    }

    pub fn with_agent_behavior(mut self, behavior: AgentBehavior) -> Self {
        self.agent_behavior = behavior;
        self
    }

    pub fn with_client_profile(mut self, profile: impl Into<String>) -> Self {
        self.client_profile = Some(profile.into());
        self
    }

    pub fn with_excluded_tools(mut self, exclude: Vec<String>) -> Self {
        self.exclude = exclude;
        self
    }

    pub fn with_included_tools(mut self, include: Vec<String>) -> Self {
        self.include = include;
        self
    }
}

/// Cached `tools/list` result: only the serialized bytes are retained. Wire
/// responses reuse them directly; `handle_message` callers parse a `Value`
/// on demand instead of pinning a schema DOM per session.
struct CachedPayload {
    result_json: Box<[u8]>,
}

impl CachedPayload {
    fn new(result_json: Vec<u8>) -> Self {
        Self {
            result_json: result_json.into_boxed_slice(),
        }
    }

    fn value(&self) -> Value {
        serde_json::from_slice(&self.result_json).expect("cached tools/list JSON")
    }
}

struct InitializeBytesCache {
    profile_name: Option<&'static str>,
    version: &'static str,
    result_json: Box<[u8]>,
}

struct SessionState {
    options: ServerOptions,
    preset_name: String,
    preset: ResolvedPreset,
    /// Preset used to shape the `initialize` instructions surface. Equals the
    /// serving preset except with `serve_full_surface`, where tools/list and
    /// tools/call serve the full surface while instructions stay derived from
    /// the client/daemon preset (TS `serveFullSurface`).
    instructions_preset: ResolvedPreset,
    /// Tools deferred by the preset and enabled mid-session via `load_tools`.
    loaded: HashSet<String, FastBuildHasher>,
    /// Profile-suppressed tools reinstated via `load_tools`.
    reinstated: HashSet<String>,
    profile: Option<ClientProfile>,
    notifications: Vec<Value>,
    /// Cached `tools/list` result payload; invalidated on surface changes.
    tools_list_cache: Option<CachedPayload>,
    /// Cached `initialize` instructions for the current profile/reinstated set.
    instructions_cache: Option<(Option<&'static str>, String)>,
    /// Serialized `initialize` `result` object for the current profile/version.
    initialize_bytes_cache: Option<InitializeBytesCache>,
}

/// MCP server bound to one project root + SQLite store.
pub struct Server {
    registry: ToolRegistry,
    ctx: ToolContext,
    session: Mutex<SessionState>,
    db_path: String,
}

impl Server {
    /// Open the project DB at `db_path` and build the built-in tool surface.
    pub fn new(project_root: impl AsRef<Path>, db_path: impl AsRef<Path>) -> Result<Self> {
        Self::with_options(project_root, db_path, ServerOptions::from_env())
    }

    /// Open the project DB with explicit session options (preset, verbosity, profile).
    pub fn with_options(
        project_root: impl AsRef<Path>,
        db_path: impl AsRef<Path>,
        options: ServerOptions,
    ) -> Result<Self> {
        let store = Store::open(db_path.as_ref())?;
        let db_path = db_path.as_ref().to_string_lossy().to_string();
        Ok(Self::with_store_and_options(
            project_root.as_ref().to_path_buf(),
            store,
            options,
            db_path,
        ))
    }

    /// Convenience constructor selecting a preset by name.
    pub fn with_preset(
        project_root: impl AsRef<Path>,
        db_path: impl AsRef<Path>,
        preset: &str,
    ) -> Result<Self> {
        let options = ServerOptions::from_env().with_preset(preset);
        Self::with_options(project_root, db_path, options)
    }

    /// Build a server around an existing store (tests, embedded use).
    pub fn with_store(project_root: impl Into<PathBuf>, store: Store) -> Self {
        Self::with_store_and_options(
            project_root.into(),
            store,
            ServerOptions::from_env(),
            ":memory:".to_string(),
        )
    }

    fn with_store_and_options(
        project_root: PathBuf,
        store: Store,
        options: ServerOptions,
        db_path: String,
    ) -> Self {
        let (requested_preset_name, requested_preset, unknown_name) =
            presets::resolve_session_preset(options.preset.as_deref());
        if let Some(unknown) = unknown_name {
            eprintln!(
                "warning: unknown tool preset \"{unknown}\" — using \"{requested_preset_name}\" instead"
            );
        }
        let (preset_name, preset) = if options.serve_full_surface {
            let (full_name, full_preset, _) = presets::resolve_session_preset(Some("full"));
            (full_name, full_preset)
        } else {
            (requested_preset_name, requested_preset.clone())
        };
        let state = SessionState {
            options,
            preset_name,
            preset,
            instructions_preset: requested_preset,
            loaded: HashSet::default(),
            reinstated: HashSet::new(),
            profile: None,
            notifications: Vec::new(),
            tools_list_cache: None,
            instructions_cache: None,
            initialize_bytes_cache: None,
        };
        // Each MCP session owns a connection; keep the per-connection SQLite
        // footprint bounded instead of multiplying indexing defaults across
        // concurrent sessions (see `bound_session_store_memory`).
        bound_session_store_memory(&store);
        Self {
            registry: ToolRegistry::with_builtin(),
            ctx: ToolContext::new(project_root, store),
            session: Mutex::new(state),
            db_path,
        }
    }

    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    pub fn registry_mut(&mut self) -> &mut ToolRegistry {
        // A caller may register new tools; drop any cached advertised surface.
        let session = self
            .session
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        session.tools_list_cache = None;
        &mut self.registry
    }

    pub fn context(&self) -> &ToolContext {
        &self.ctx
    }

    /// Active preset name (`minimal` on unknown/missing names).
    pub fn preset_name(&self) -> String {
        self.lock_session().preset_name.clone()
    }

    /// Invoke a tool directly (CLI helpers, tests). Maps unknown tool to
    /// `InvalidInput`.
    pub fn call_tool(&self, name: &str, args: Value) -> Result<Value> {
        self.registry.call(&self.ctx, name, &args)
    }

    /// Whether `name` is callable on this session's `tools/call` surface
    /// (preset/include gating, loaded via `load_tools`, never excluded).
    pub fn is_tool_callable(&self, name: &str) -> bool {
        let session = self.lock_session();
        self.is_callable(&session, name)
    }

    /// Whether `name` is explicitly excluded by `tools.exclude` config
    /// (the hard restriction batch dispatch also honors).
    pub fn is_tool_excluded(&self, name: &str) -> bool {
        let session = self.lock_session();
        session.options.exclude.iter().any(|tool| tool == name)
    }

    /// Drain server-initiated notifications queued since the last call
    /// (e.g. `notifications/tools/list_changed` after `load_tools`).
    pub fn take_notifications(&self) -> Vec<Value> {
        let mut session = self.lock_session();
        std::mem::take(&mut session.notifications)
    }

    fn lock_session(&self) -> MutexGuard<'_, SessionState> {
        self.session
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn preset_allows(session: &SessionState, name: &str) -> bool {
        presets::tool_allowed(
            name,
            &session.preset,
            &session.options.include,
            &session.options.exclude,
        )
    }

    /// Callable on this session: allowed by the preset/include, or loaded via
    /// `load_tools` (excluded tools stay blocked). Profile suppression hides
    /// tools from `tools/list` only — they remain callable by name.
    fn is_callable(&self, session: &SessionState, name: &str) -> bool {
        Self::preset_allows(session, name) || session.loaded.contains(name)
    }

    /// Advertised by `tools/list`: callable and not hidden by the client profile.
    fn is_advertised(&self, session: &SessionState, name: &str) -> bool {
        if !self.is_callable(session, name) {
            return false;
        }
        if let Some(profile) = &session.profile {
            if profile.suppresses(name) && !session.reinstated.contains(name) {
                return false;
            }
        }
        true
    }

    /// Registered tools outside the active preset that have not been loaded
    /// (borrowed from the registry's static name table; no String allocations).
    fn deferred_names(&self, session: &SessionState) -> Vec<&'static str> {
        self.registry
            .names_slice()
            .iter()
            .copied()
            .filter(|name| !Self::preset_allows(session, name))
            .filter(|name| !session.loaded.contains(*name))
            .collect()
    }

    /// Count of deferred tools without allocating the collected names.
    fn deferred_count(&self, session: &SessionState) -> usize {
        self.registry
            .names_slice()
            .iter()
            .copied()
            .filter(|name| !Self::preset_allows(session, name))
            .filter(|name| !session.loaded.contains(*name))
            .count()
    }

    /// Handle one decoded JSON-RPC message. Returns:
    /// - `Some(response)` for requests,
    /// - `None` for notifications / messages that must not be answered.
    pub fn handle_message(&self, message: &Value) -> Option<Value> {
        let Some(id) = message.get("id") else {
            // Notification (e.g. notifications/initialized) — never answered.
            return None;
        };

        // Mirror `JsonRpcMessage`'s field validation without cloning the whole
        // message Value into a serde-owned copy.
        if let Some(object) = message.as_object() {
            for (key, value) in object {
                if matches!(key.as_str(), "jsonrpc" | "method")
                    && !value.is_null()
                    && !value.is_string()
                {
                    return Some(error(
                        id.clone(),
                        error_codes::INVALID_REQUEST,
                        "Invalid Request",
                        Some(json!({ "detail": invalid_string_detail(value) })),
                    ));
                }
            }
        }

        let Some(method) = message.get("method") else {
            return Some(error(
                id.clone(),
                error_codes::INVALID_REQUEST,
                "Invalid Request: missing method",
                None,
            ));
        };
        let method = match method {
            Value::String(method) => method.as_str(),
            Value::Null => {
                return Some(error(
                    id.clone(),
                    error_codes::INVALID_REQUEST,
                    "Invalid Request: missing method",
                    None,
                ))
            }
            // Non-string `method` was rejected by the validation loop above.
            _ => unreachable!("non-string method rejected above"),
        };
        let params = message.get("params").unwrap_or(&NULL_VALUE);
        Some(self.dispatch(id, method, params))
    }

    /// Write the JSON-RPC wire response for a decoded message into `out`
    /// (empty when `message` is a notification), without building the
    /// response `Value` tree. Used by the HTTP daemon so `tools/call` and
    /// `tools/list` responses are serialized once, straight to bytes.
    ///
    /// Byte-identical to serializing [`handle_message`]'s `Some` result.
    pub fn write_message_response(
        &self,
        message: &Value,
        out: &mut Vec<u8>,
        text_buf: &mut String,
    ) -> bool {
        out.clear();
        let Some(id) = message.get("id") else {
            // Notification (e.g. notifications/initialized) — never answered.
            return false;
        };

        if let Some(object) = message.as_object() {
            for (key, value) in object {
                if matches!(key.as_str(), "jsonrpc" | "method")
                    && !value.is_null()
                    && !value.is_string()
                {
                    let detail = invalid_string_detail(value);
                    write_error_envelope(
                        out,
                        id,
                        error_codes::INVALID_REQUEST,
                        "Invalid Request",
                        ErrorDataRef::Detail(&detail),
                    );
                    return true;
                }
            }
        }

        let Some(method) = message.get("method") else {
            write_error_envelope(
                out,
                id,
                error_codes::INVALID_REQUEST,
                "Invalid Request: missing method",
                ErrorDataRef::None,
            );
            return true;
        };
        let method = match method {
            Value::String(method) => method.as_str(),
            Value::Null => {
                write_error_envelope(
                    out,
                    id,
                    error_codes::INVALID_REQUEST,
                    "Invalid Request: missing method",
                    ErrorDataRef::None,
                );
                return true;
            }
            // Non-string `method` was rejected by the validation loop above.
            _ => unreachable!("non-string method rejected above"),
        };
        let params = message.get("params").unwrap_or(&NULL_VALUE);
        self.write_dispatch_wire(id, method, params, out, text_buf);
        true
    }

    fn dispatch(&self, id: &Value, method: &str, params: &Value) -> Value {
        match method {
            "initialize" => self.handle_initialize(id, params),
            "ping" => success(id.clone(), Value::Object(Map::new())),
            "tools/list" => self.handle_tools_list(id),
            "tools/call" => self.handle_tools_call(id, params),
            "resources/list" => success(id.clone(), cached_resources_list()),
            "resources/templates/list" => success(id.clone(), cached_resource_templates()),
            "resources/read" => self.handle_resources_read(id, params),
            "prompts/list" => success(id.clone(), cached_prompts_list()),
            "prompts/get" => self.handle_prompts_get(id, params),
            other => error(
                id.clone(),
                error_codes::METHOD_NOT_FOUND,
                &format!("Method not found: {other}"),
                None,
            ),
        }
    }

    fn handle_tools_list(&self, id: &Value) -> Value {
        let mut session = self.lock_session();
        if let Some(cached) = &session.tools_list_cache {
            return success(id.clone(), cached.value());
        }
        let value = self
            .registry
            .tools_list_filtered(|name| self.is_advertised(&session, name));
        let result_json = serde_json::to_vec(&value).expect("serialize tools/list result");
        session.tools_list_cache = Some(CachedPayload::new(result_json));
        success(id.clone(), value)
    }

    fn write_tools_list(&self, id: &Value, out: &mut Vec<u8>) {
        let mut session = self.lock_session();
        if let Some(cached) = &session.tools_list_cache {
            write_success_raw_result(out, id, &cached.result_json);
            return;
        }
        let mut result_json = Vec::with_capacity(4096);
        self.registry.write_tools_list_filtered_json(
            |name| self.is_advertised(&session, name),
            &mut result_json,
        );
        write_success_raw_result(out, id, &result_json);
        session.tools_list_cache = Some(CachedPayload::new(result_json));
    }

    /// Shared `initialize` session bookkeeping + instructions cache. Returns
    /// negotiated version and resolved profile name (both `Copy`, no session borrow).
    fn prepare_initialize_session(
        &self,
        session: &mut SessionState,
        params: &Value,
    ) -> (&'static str, Option<&'static str>) {
        let requested = params.get("protocolVersion").and_then(Value::as_str);
        let version = negotiated_protocol_version_static(requested);
        let client_name = params
            .get("clientInfo")
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str);

        let profile = instructions::resolve_client_profile(
            client_name,
            session.options.client_profile.as_deref(),
        );
        let profile_name = profile.as_ref().map(|profile| profile.name);
        if session.profile.as_ref().map(|profile| profile.name) != profile_name {
            session.tools_list_cache = None;
            session.instructions_cache = None;
            session.initialize_bytes_cache = None;
        }
        session.profile = profile;

        let cache_hit = match &session.instructions_cache {
            Some((cached_profile, _)) => *cached_profile == profile_name,
            None => false,
        };
        if !cache_hit {
            let mut text = {
                let options = &session.options;
                let preset = &session.instructions_preset;
                let preset_filter = |name: &str| {
                    presets::tool_allowed(name, preset, &options.include, &options.exclude)
                };
                instructions::build_instructions(
                    &options.detected_frameworks,
                    options.instructions_verbosity,
                    options.agent_behavior,
                    &preset_filter,
                )
            };
            if let Some(profile) = &session.profile {
                text = instructions::retarget_instructions(&text, profile);
                let hidden = instructions::hidden_suppressed(profile, &session.reinstated);
                let notice = instructions::suppression_notice(profile, &hidden);
                if !notice.is_empty() {
                    text = if text.is_empty() {
                        notice
                    } else {
                        format!("{text}\n\n{notice}")
                    };
                }
            }
            session.instructions_cache = Some((profile_name, text));
        }

        (version, profile_name)
    }

    fn handle_initialize(&self, id: &Value, params: &Value) -> Value {
        let mut session = self.lock_session();
        let (version, _) = self.prepare_initialize_session(&mut session, params);
        let instructions_text = session
            .instructions_cache
            .as_ref()
            .map(|(_, text)| text.as_str())
            .unwrap_or("");
        success(
            id.clone(),
            initialize_result_value(version, instructions_text),
        )
    }

    fn write_initialize(&self, id: &Value, params: &Value, out: &mut Vec<u8>) {
        let mut session = self.lock_session();
        let (version, profile_name) = self.prepare_initialize_session(&mut session, params);
        let instructions_text = session
            .instructions_cache
            .as_ref()
            .map(|(_, text)| text.as_str())
            .unwrap_or("");
        if let Some(cache) = &session.initialize_bytes_cache {
            if cache.version == version && cache.profile_name == profile_name {
                write_success_raw_result(out, id, &cache.result_json);
                return;
            }
        }
        let result_value = initialize_result_value(version, instructions_text);
        let result_json = serde_json::to_vec(&result_value)
            .expect("serialize initialize result")
            .into_boxed_slice();
        write_success_raw_result(out, id, &result_json);
        session.initialize_bytes_cache = Some(InitializeBytesCache {
            profile_name,
            version,
            result_json,
        });
    }

    fn handle_tools_call(&self, id: &Value, params: &Value) -> Value {
        let mut text_buf = String::new();
        match self.execute_tool_call(params, &mut text_buf) {
            Ok(is_error) => success(
                id.clone(),
                text_content_result(std::mem::take(&mut text_buf), is_error),
            ),
            Err(err) => {
                let data = if err.available {
                    Some(json!({ "available": self.registry.names() }))
                } else {
                    None
                };
                error(id.clone(), err.code, &err.message, data)
            }
        }
    }

    /// Shared `tools/call` execution core. On `Ok(is_error)` writes the text
    /// content payload into `text_out`; on `Err` returns the JSON-RPC error to
    /// emit. Uses caller-owned buffers so neither caller path needs extra
    /// envelope `Value` trees beyond what each caller returns.
    fn execute_tool_call(
        &self,
        params: &Value,
        text_out: &mut String,
    ) -> std::result::Result<bool, WireToolError> {
        text_out.clear();
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err(WireToolError {
                code: error_codes::INVALID_PARAMS,
                message: "Invalid params: `name` is required".to_string(),
                available: false,
            });
        };
        let Some(registered) = self.registry.get_registered(name) else {
            return Err(WireToolError {
                code: error_codes::INVALID_PARAMS,
                message: format!("Unknown tool: {name}"),
                available: true,
            });
        };
        let empty_args;
        let args = match params.get("arguments") {
            Some(value) => value,
            None => {
                empty_args = Value::Object(Map::new());
                &empty_args
            }
        };

        if name == "load_tools" {
            return Ok(self.tool_payload_reply(self.handle_load_tools(args), text_out));
        }
        if name == "batch" {
            return Ok(self.tool_payload_reply(self.handle_batch(args), text_out));
        }
        if name == "get_preset_info" {
            return Ok(self.tool_payload_reply(Ok(self.handle_preset_info()), text_out));
        }

        let callable = {
            let session = self.lock_session();
            self.is_callable(&session, name)
        };
        if !callable {
            text_out.push_str("MCP error -32602: Tool ");
            text_out.push_str(name);
            text_out.push_str(" disabled");
            return Ok(true);
        }

        let call_result = if !args.is_object() && !args.is_null() {
            Err(TraceError::InvalidInput(
                "tool arguments must be a JSON object".to_string(),
            ))
        } else {
            registered.call_tool(&self.ctx, args)
        };
        match call_result {
            Ok(mut payload) => {
                self.apply_pack_verification_surface(name, &mut payload);
                if let Some(raw) = registered.text_payload(&payload) {
                    text_out.clear();
                    text_out.push_str(&raw);
                    return Ok(false);
                }
                let output_format = args.get("output_format").and_then(Value::as_str);
                let toon_flag = output_format == Some("toon") || output_format == Some("auto");
                if toon_flag && registered.supports_toon_flag() {
                    if output_format == Some("auto") {
                        // TS `encodeResponseWithFormat`: emit TOON only when its
                        // UTF-8 byte length is at most 85% of the JSON text
                        // (integer comparison keeps the boundary deterministic).
                        let toon_payload = registered.auto_toon_payload(&payload);
                        let mut toon_text = String::new();
                        crate::toon::encode_into(
                            toon_payload.as_ref().unwrap_or(&payload),
                            &mut toon_text,
                        );
                        let mut json_text = String::new();
                        write_json_payload_text(&payload, &mut json_text);
                        let json_bytes = json_text.len();
                        if json_bytes > 0 && toon_text.len() * 100 <= json_bytes * 85 {
                            text_out.push_str(&toon_text);
                        } else {
                            text_out.push_str(&json_text);
                        }
                    } else {
                        crate::toon::encode_into(&payload, text_out);
                    }
                } else {
                    write_json_payload_text(&payload, text_out);
                }
                Ok(false)
            }
            Err(err) => {
                if let Some(payload) = registered.error_payload(&self.ctx, args, &err) {
                    write_json_payload_text(&payload, text_out);
                } else {
                    write_tool_error_text(&err, text_out);
                }
                Ok(true)
            }
        }
    }

    fn apply_pack_verification_surface(&self, name: &str, payload: &mut Value) {
        if name == "get_task_context"
            && payload.get("verificationEnabled").and_then(Value::as_bool) == Some(true)
            && !(self.registry.get_registered("verify_patch").is_some()
                && self.is_tool_callable("verify_patch"))
        {
            payload["verificationEnabled"] = Value::Bool(false);
        }
    }

    fn tool_payload_reply(&self, res: Result<Value>, text_out: &mut String) -> bool {
        match res {
            Ok(payload) => {
                write_json_payload_text(&payload, text_out);
                false
            }
            Err(err) => {
                write_tool_error_text(&err, text_out);
                true
            }
        }
    }

    /// Execute up to 10 registered tools in one request. Preset-deferred tools
    /// are dispatchable here (TS batch semantics); `tools.exclude` stays a hard
    /// restriction.
    fn handle_batch(&self, args: &Value) -> Result<Value> {
        let map = match args {
            Value::Null => None,
            Value::Object(map) => Some(map),
            _ => {
                return Err(TraceError::InvalidInput(
                    "tool arguments must be a JSON object".into(),
                ))
            }
        };
        let Some(calls) = map
            .and_then(|map| map.get("calls"))
            .and_then(Value::as_array)
        else {
            return Err(TraceError::InvalidInput("calls is required".into()));
        };
        if calls.is_empty() || calls.len() > 10 {
            return Err(TraceError::InvalidInput(
                "calls must contain between 1 and 10 items".into(),
            ));
        }
        // Precompute per-call exclusion flags under one lock (no String clones).
        let exclude_flags: Vec<bool> = {
            let session = self.lock_session();
            if session.options.exclude.is_empty() {
                Vec::new()
            } else {
                calls
                    .iter()
                    .map(|call| {
                        call.get("tool")
                            .and_then(Value::as_str)
                            .is_some_and(|tool| {
                                session.options.exclude.iter().any(|name| name == tool)
                            })
                    })
                    .collect()
            }
        };
        let empty_args = Value::Object(Map::new());
        let mut results: Vec<Value> = Vec::with_capacity(calls.len());
        for (i, call) in calls.iter().enumerate() {
            let Some(obj) = call.as_object() else {
                return Err(TraceError::InvalidInput(
                    "each batch call must be an object".into(),
                ));
            };
            let Some(tool) = obj.get("tool").and_then(Value::as_str) else {
                return Err(TraceError::InvalidInput(
                    "each batch call requires a string `tool`".into(),
                ));
            };
            if tool.is_empty() {
                return Err(TraceError::InvalidInput(
                    "each batch call requires a non-empty `tool`".into(),
                ));
            }
            let call_args = match obj.get("args") {
                Some(value @ Value::Object(_)) => value,
                Some(Value::Null) | None => &empty_args,
                Some(_) => {
                    return Err(TraceError::InvalidInput(
                        "each batch call's `args` must be an object".into(),
                    ))
                }
            };
            if exclude_flags.get(i).copied().unwrap_or(false) {
                results.push(batch_entry(
                    tool,
                    "error",
                    Value::String(format!("Tool \"{tool}\" is excluded by config")),
                ));
                continue;
            }
            let Some(registered) = self.registry.get_registered(tool) else {
                results.push(batch_entry(
                    tool,
                    "error",
                    Value::String(format!("Unknown tool: {tool}")),
                ));
                continue;
            };
            if matches!(tool, "batch" | "load_tools") {
                results.push(batch_entry(
                    tool,
                    "error",
                    Value::String(format!("Tool \"{tool}\" cannot be dispatched from batch")),
                ));
                continue;
            }
            match registered.call_tool(&self.ctx, call_args) {
                Ok(mut payload) => {
                    self.apply_pack_verification_surface(tool, &mut payload);
                    // Match TS batch semantics: per-call advisory metadata is
                    // noise inside a batch, and navigation lookups use the
                    // compact edit-sufficient projection.
                    let payload = crate::tools::navigation::compact_batch_payload(tool, payload);
                    results.push(batch_entry(tool, "result", payload));
                }
                Err(err) => {
                    results.push(batch_entry(tool, "error", Value::String(err.to_string())))
                }
            }
        }
        let total = results.len();
        let mut response = Map::with_capacity(2);
        response.insert("batch_results".into(), Value::Array(results));
        response.insert("total".into(), Value::from(total));
        Ok(Value::Object(response))
    }

    /// `get_preset_info`: active preset, this session's advertised tools and
    /// the deferred catalog (mirrors `src/tools/register/session.ts`).
    fn handle_preset_info(&self) -> Value {
        let session = self.lock_session();
        let registered: Vec<&'static str> = self
            .registry
            .names_slice()
            .iter()
            .copied()
            .filter(|name| self.is_advertised(&session, name))
            .collect();
        let deferred = self.deferred_names(&session);
        let available: Vec<Value> = presets::list_presets()
            .into_iter()
            .map(|(name, count)| {
                let tool_count = match count {
                    Some(count) => Value::from(count),
                    None => Value::String("all".to_string()),
                };
                json!({ "name": name, "toolCount": tool_count })
            })
            .collect();
        json!({
            "active_preset": session.preset_name.as_str(),
            "registered_tools": registered.len(),
            "tool_names": registered,
            "available_presets": available,
            "deferred_tools": deferred,
        })
    }

    fn handle_load_tools(&self, args: &Value) -> Result<Value> {
        let map = match args {
            Value::Null => None,
            Value::Object(map) => Some(map),
            _ => {
                return Err(TraceError::InvalidInput(
                    "tool arguments must be a JSON object".into(),
                ))
            }
        };
        let preset = match map.and_then(|map| map.get("preset")) {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) => Some(value.as_str()),
            Some(_) => return Err(TraceError::InvalidInput("preset must be a string".into())),
        };
        // Borrow tool names from `args` instead of cloning Strings upfront.
        let tools: Vec<&str> = match map.and_then(|map| map.get("tools")) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => {
                if items.len() > 200 {
                    return Err(TraceError::InvalidInput(
                        "tools must contain at most 200 items".into(),
                    ));
                }
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    match item {
                        Value::String(s) if !s.is_empty() && s.len() <= 128 => out.push(s.as_str()),
                        _ => {
                            return Err(TraceError::InvalidInput(
                                "tools must be an array of non-empty strings (max 128 chars)"
                                    .into(),
                            ))
                        }
                    }
                }
                out
            }
            Some(_) => return Err(TraceError::InvalidInput("tools must be an array".into())),
        };

        let mut session = self.lock_session();

        // No arguments is the discovery call, not an error.
        if preset.is_none() && tools.is_empty() {
            let deferred = self.deferred_names(&session);
            return Ok(json!({
                "loaded": [],
                "deferred_tools": deferred,
                "hint": presets::DISCOVERY_HINT,
            }));
        }

        // Client-profile reinstatement (mirrors ClientProfileGate.observeFromClient):
        // explicit tool names, or a preset's member names (full = all suppressed).
        let before = hidden_suppressed_count(&session);
        let before_reinstated = session.reinstated.len();
        for tool in &tools {
            if !session.reinstated.contains(*tool) {
                session.reinstated.insert((*tool).to_string());
            }
        }
        let profile_inserts: Vec<&'static str> = match (&session.profile, preset) {
            (Some(profile), Some(preset_name)) => match presets::preset_members(preset_name) {
                Some(list) => list.to_vec(),
                None => {
                    if matches!(
                        presets::resolve_preset(preset_name),
                        Some(ResolvedPreset::All)
                    ) {
                        profile.suppress.clone()
                    } else {
                        Vec::new()
                    }
                }
            },
            _ => Vec::new(),
        };
        for name in profile_inserts {
            if !session.reinstated.contains(name) {
                session.reinstated.insert(name.to_string());
            }
        }
        let profile_reinstated = hidden_suppressed_count(&session) < before;
        let reinstated_changed = session.reinstated.len() != before_reinstated;

        let deferred = self.deferred_names(&session);
        let mut requested_refs: Vec<&str> =
            presets::expand_load_request_refs(preset, &tools, &deferred).unwrap_or_else(|| {
                // Unknown preset: `expand_load_request` still keeps explicit `tools`
                // and appends `preset:<name>` at the end.
                let mut refs: Vec<&str> = Vec::new();
                for tool in &tools {
                    if !refs.contains(tool) {
                        refs.push(*tool);
                    }
                }
                refs
            });
        let unknown_preset_marker = preset
            .filter(|p| presets::resolve_preset(p).is_none())
            .map(|p| format!("preset:{p}"))
            .filter(|marker| !requested_refs.contains(&marker.as_str()));
        if unknown_preset_marker.is_some() {
            requested_refs.reserve(1);
        }

        // Single-pass bucketing over deduplicated names. `plan_tool_load` puts
        // excluded > loaded > deferred > unknown; inserting into `session.loaded`
        // only affects the current name (all `requested` names are unique), so
        // bucketing and applying `session.loaded` inserts in one pass is exact.
        let mut loaded_names: Vec<Value> = Vec::new();
        let mut loaded_tools: Vec<Value> = Vec::new();
        let mut already_loaded: Vec<Value> = Vec::new();
        let mut unknown: Vec<Value> = Vec::new();
        let mut blocked: Vec<Value> = Vec::new();

        let mut bucket = |name: &str, session: &mut SessionState| {
            let excluded = session
                .options
                .exclude
                .iter()
                .any(|candidate| candidate == name);
            if excluded {
                blocked.push(Value::String(name.to_owned()));
            } else if self.is_callable(session, name) {
                already_loaded.push(Value::String(name.to_owned()));
            } else {
                let deferred_name = self.registry.get_registered(name).is_some()
                    && !Self::preset_allows(session, name)
                    && !session.loaded.contains(name);
                if deferred_name {
                    if let Some(descriptor) = self.registry.load_tools_descriptor(name) {
                        session.loaded.insert(name.to_owned());
                        loaded_names.push(Value::String(name.to_owned()));
                        loaded_tools.push(descriptor);
                    }
                } else {
                    unknown.push(Value::String(name.to_owned()));
                }
            }
        };
        for name in &requested_refs {
            bucket(name, &mut session);
        }
        if let Some(marker) = &unknown_preset_marker {
            // Re-run the same bucketing predicate for the marker token.
            let name = marker.as_str();
            let excluded = session
                .options
                .exclude
                .iter()
                .any(|candidate| candidate == name);
            if excluded {
                blocked.push(Value::String(name.to_owned()));
            } else if self.is_callable(&session, name) {
                already_loaded.push(Value::String(name.to_owned()));
            } else {
                unknown.push(Value::String(name.to_owned()));
            }
        }

        let still_deferred = self.deferred_count(&session);
        let has_loaded = !loaded_names.is_empty();
        if has_loaded || reinstated_changed {
            session.tools_list_cache = None;
        }
        if profile_reinstated {
            session.instructions_cache = None;
            session.initialize_bytes_cache = None;
        }

        let mut response = Map::with_capacity(7);
        response.insert("loaded".into(), Value::Array(loaded_names));
        response.insert("already_loaded".into(), Value::Array(already_loaded));
        response.insert("unknown".into(), Value::Array(unknown));
        response.insert("blocked".into(), Value::Array(blocked));
        response.insert("tools".into(), Value::Array(loaded_tools));
        response.insert("still_deferred".into(), Value::from(still_deferred));
        if has_loaded {
            response.insert(
                "hint".into(),
                Value::String(presets::LOAD_TOOLS_HINT.to_string()),
            );
        }
        if has_loaded || profile_reinstated {
            session.notifications.push(json!({
                "jsonrpc": "2.0",
                "method": "notifications/tools/list_changed",
            }));
        }
        Ok(Value::Object(response))
    }

    fn handle_resources_read(&self, id: &Value, params: &Value) -> Value {
        match self.resources_read_result(params) {
            Ok(value) => success(id.clone(), value),
            Err(err) => error(id.clone(), err.code, &err.message, None),
        }
    }

    fn handle_prompts_get(&self, id: &Value, params: &Value) -> Value {
        match self.prompts_get_result(params) {
            Ok(value) => success(id.clone(), value),
            Err(err) => error(id.clone(), err.code, &err.message, None),
        }
    }

    /// Parse a raw JSON line and write its response JSON (no trailing newline)
    /// into `out`, clearing `out` first. Leaves `out` empty for notifications
    /// and blank lines. Reuses `text_buf` for tool payload encoding.
    fn write_line_response(&self, line: &str, out: &mut Vec<u8>, text_buf: &mut String) {
        out.clear();
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        let message = match parse_wire_message(trimmed) {
            Ok(message) => message,
            Err(err) => {
                let detail = err.to_string();
                write_error_envelope(
                    out,
                    &NULL_VALUE,
                    error_codes::PARSE_ERROR,
                    "Parse error",
                    ErrorDataRef::Detail(&detail),
                );
                return;
            }
        };
        let obj = match message {
            WireMessage::NonObject => {
                write_error_envelope(
                    out,
                    &NULL_VALUE,
                    error_codes::INVALID_REQUEST,
                    "Invalid Request: expected a JSON object",
                    ErrorDataRef::None,
                );
                return;
            }
            WireMessage::Object(obj) => obj,
        };
        if !obj.id_present {
            return;
        }

        // Match handle_message's insertion-order check of `jsonrpc` and `method`
        // types (first occurrence order, last value wins for duplicate keys).
        let invalid_jsonrpc = match &obj.jsonrpc {
            MethodField::Invalid(value) => Some((obj.jsonrpc_pos, value)),
            _ => None,
        };
        let invalid_method = match &obj.method {
            MethodField::Invalid(value) => Some((obj.method_pos, value)),
            _ => None,
        };
        let first_invalid = match (invalid_jsonrpc, invalid_method) {
            (Some(j), Some(m)) => {
                if j.0 < m.0 {
                    Some(j)
                } else {
                    Some(m)
                }
            }
            (Some(j), None) => Some(j),
            (None, Some(m)) => Some(m),
            (None, None) => None,
        };
        if let Some((_, value)) = first_invalid {
            let detail = invalid_string_detail(value);
            write_error_envelope(
                out,
                &obj.id,
                error_codes::INVALID_REQUEST,
                "Invalid Request",
                ErrorDataRef::Detail(&detail),
            );
            return;
        }

        let method = match &obj.method {
            MethodField::Str(method) => method.as_ref(),
            _ => {
                write_error_envelope(
                    out,
                    &obj.id,
                    error_codes::INVALID_REQUEST,
                    "Invalid Request: missing method",
                    ErrorDataRef::None,
                );
                return;
            }
        };

        self.write_dispatch_wire(&obj.id, method, &obj.params, out, text_buf);
    }

    fn write_dispatch_wire(
        &self,
        id: &Value,
        method: &str,
        params: &Value,
        out: &mut Vec<u8>,
        text_buf: &mut String,
    ) {
        match method {
            "initialize" => self.write_initialize(id, params, out),
            "ping" => write_success_raw_result(out, id, b"{}"),
            "tools/list" => self.write_tools_list(id, out),
            "tools/call" => match self.execute_tool_call(params, text_buf) {
                Ok(is_error) => write_success_text_result(out, id, text_buf, is_error),
                Err(err) => {
                    let data = if err.available {
                        ErrorDataRef::Available(self.registry.names_slice())
                    } else {
                        ErrorDataRef::None
                    };
                    write_error_envelope(out, id, err.code, &err.message, data);
                }
            },
            "resources/list" => {
                write_success_raw_result(out, id, cached_resources_list_json());
            }
            "resources/templates/list" => {
                write_success_raw_result(out, id, cached_resource_templates_json());
            }
            "resources/read" => {
                // Compute result payload directly (avoid cloning `id` for envelope).
                let result = self.resources_read_result(params);
                write_value_or_error_envelope(out, id, result);
            }
            "prompts/list" => {
                write_success_raw_result(out, id, cached_prompts_list_json());
            }
            "prompts/get" => {
                let result = self.prompts_get_result(params);
                write_value_or_error_envelope(out, id, result);
            }
            other => {
                write_error_envelope(
                    out,
                    id,
                    error_codes::METHOD_NOT_FOUND,
                    &format!("Method not found: {other}"),
                    ErrorDataRef::None,
                );
            }
        }
    }

    /// Compute `resources/read` result without building the outer `Value`
    /// envelope, so the wire path serializes straight into `out`.
    fn resources_read_result(&self, params: &Value) -> std::result::Result<Value, WireErrorSpec> {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return Err(WireErrorSpec {
                code: error_codes::INVALID_PARAMS,
                message: "Invalid params: `uri` is required".to_string(),
            });
        };
        let now_storage;
        let now = if uri == "project://insights" {
            now_storage = crate::resources::now_rfc3339();
            now_storage.as_str()
        } else {
            ""
        };
        match crate::resources::read_resource(
            &self.ctx.store,
            &self.ctx.project_root,
            &self.db_path,
            uri,
            now,
        ) {
            Ok(value) => Ok(value),
            Err(TraceError::NotFound(message)) => Err(WireErrorSpec {
                code: error_codes::INVALID_PARAMS,
                message: format!("MCP error -32602: {message}"),
            }),
            Err(other) => Err(WireErrorSpec {
                code: error_codes::INTERNAL_ERROR,
                message: format!("MCP error -32603: {other}"),
            }),
        }
    }

    /// Compute `prompts/get` result without building the outer `Value` envelope.
    fn prompts_get_result(&self, params: &Value) -> std::result::Result<Value, WireErrorSpec> {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err(WireErrorSpec {
                code: error_codes::INVALID_PARAMS,
                message: "Invalid params: `name` is required".to_string(),
            });
        };
        if crate::prompts::find_prompt(name).is_none() {
            return Err(WireErrorSpec {
                code: error_codes::INVALID_PARAMS,
                message: format!("MCP error -32602: Prompt {name} not found"),
            });
        }
        let args = params.get("arguments").unwrap_or(&NULL_VALUE);
        match crate::prompts::get_prompt(name, args, &self.ctx.store, &self.ctx.project_root) {
            Ok(value) => Ok(value),
            Err(TraceError::InvalidInput(message)) => Err(WireErrorSpec {
                code: error_codes::INVALID_PARAMS,
                message: format!(
                    "MCP error -32602: Invalid arguments for prompt {name}: {message}"
                ),
            }),
            Err(TraceError::NotFound(message)) => Err(WireErrorSpec {
                code: error_codes::INVALID_PARAMS,
                message: format!("MCP error -32602: {message}"),
            }),
            Err(other) => Err(WireErrorSpec {
                code: error_codes::INTERNAL_ERROR,
                message: format!("MCP error -32603: {other}"),
            }),
        }
    }

    /// Parse a raw JSON line and produce the response line (without trailing
    /// newline), or `None` for notifications.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let mut out = Vec::with_capacity(512);
        let mut text_buf = String::new();
        self.write_line_response(line, &mut out, &mut text_buf);
        if out.is_empty() {
            None
        } else {
            Some(
                String::from_utf8(out)
                    .expect("serde_json serialization always produces valid UTF-8"),
            )
        }
    }

    /// Serve newline-delimited JSON-RPC over stdin/stdout until EOF.
    pub fn serve_stdio(&self) -> Result<()> {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        let mut reader = stdin.lock();
        let mut writer = stdout.lock();
        self.serve_io(&mut reader, &mut writer)
    }

    /// Serve newline-delimited JSON-RPC over arbitrary reader/writer streams
    /// until EOF (used by `serve_stdio`, embedders, and benchmarks).
    ///
    /// Reuses read/parse/write buffers across messages and flushes after each
    /// input message (response plus any queued server notifications).
    pub fn serve_io(
        &self,
        reader: &mut (impl BufRead + ?Sized),
        writer: &mut (impl Write + ?Sized),
    ) -> Result<()> {
        let mut line = String::new();
        let mut out = Vec::with_capacity(4096);
        let mut text_buf = String::with_capacity(4096);
        loop {
            line.clear();
            let read = reader.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            self.write_line_response(&line, &mut out, &mut text_buf);
            {
                let mut session = self.lock_session();
                if !session.notifications.is_empty() {
                    for notification in session.notifications.drain(..) {
                        if !out.is_empty() {
                            out.push(b'\n');
                        }
                        serde_json::to_writer(&mut out, &notification).map_err(|err| {
                            TraceError::Parse(format!("serialize response: {err}"))
                        })?;
                    }
                }
            }
            if !out.is_empty() {
                out.push(b'\n');
                writer.write_all(&out)?;
            }
            writer.flush()?;
            // Keep steady-state buffers small even after one huge payload;
            // retaining the high-water allocation would pin it per session.
            if out.capacity() > MAX_RETAINED_IO_BUFFER {
                out = Vec::with_capacity(4096);
            }
            if text_buf.capacity() > MAX_RETAINED_IO_BUFFER {
                text_buf = String::with_capacity(4096);
            }
        }
        Ok(())
    }
}

/// Upper bound on response/encode buffers kept between stdio requests.
const MAX_RETAINED_IO_BUFFER: usize = 256 * 1024;

/// Per-session SQLite page-cache cap (1 MiB; `trace-store` opens with 16 MiB
/// for the indexing/write path). Long-lived MCP sessions multiply by count, so
/// each keeps a small cache and lets the OS page cache serve shared hot pages.
const SESSION_SQLITE_CACHE_KIB: i64 = 1024;

/// Cap the per-session SQLite page cache and disable per-connection file
/// mappings. `trace-store` opens with 16 MB cache + 64 MB mmap tuned for
/// indexing; MCP sessions are long-lived and concurrent (especially daemon
/// sessions, one connection each), where mapping the database into every
/// session's RSS dominates memory. These are pure tuning pragmas: query
/// results are unchanged and the OS page cache still serves hot pages across
/// sessions.
fn bound_session_store_memory(store: &Store) {
    let _ = store.connection().execute_batch(&format!(
        "PRAGMA cache_size = -{SESSION_SQLITE_CACHE_KIB};\
         PRAGMA mmap_size = 0;\
         PRAGMA temp_store = FILE;"
    ));
}

struct WireToolError {
    code: i64,
    message: String,
    available: bool,
}

struct WireErrorSpec {
    code: i64,
    message: String,
}

fn write_value_or_error_envelope(
    out: &mut Vec<u8>,
    id: &Value,
    res: std::result::Result<Value, WireErrorSpec>,
) {
    match res {
        Ok(value) => write_success_value_result(out, id, &value),
        Err(err) => write_error_envelope(out, id, err.code, &err.message, ErrorDataRef::None),
    }
}

fn initialize_result_value(version: &str, instructions_text: &str) -> Value {
    json!({
        "protocolVersion": version,
        "capabilities": {
            "tools": { "listChanged": true },
            "resources": { "listChanged": true },
            "prompts": { "listChanged": true },
        },
        "serverInfo": {
            "name": SERVER_NAME,
            "title": SERVER_TITLE,
            "description": SERVER_DESCRIPTION,
            "websiteUrl": SERVER_WEBSITE_URL,
            "version": SERVER_VERSION,
        },
        "instructions": instructions_text,
    })
}

fn hidden_suppressed_count(session: &SessionState) -> usize {
    session
        .profile
        .as_ref()
        .map(|profile| {
            profile
                .suppress
                .iter()
                .copied()
                .filter(|name| !session.reinstated.contains(*name))
                .count()
        })
        .unwrap_or(0)
}

#[derive(Serialize)]
struct ErrorCodeMessage<'a> {
    code: &'a str,
    message: &'a str,
}

#[derive(Serialize)]
struct ToolErrorRoot<'a> {
    error: ErrorCodeMessage<'a>,
}

/// `std::io::Write` adapter over `String` for `serde_json::to_writer`.
/// `serde_json` guarantees every fragment passed to `write` is valid UTF-8
/// (`ser.rs`: "Serialization guarantees it only feeds valid UTF-8 sequences").
struct StrWriter<'a>(&'a mut String);

impl std::io::Write for StrWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match std::str::from_utf8(buf) {
            Ok(s) => {
                self.0.push_str(s);
                Ok(buf.len())
            }
            Err(_) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "non-UTF-8 JSON fragment",
            )),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn write_error_payload_json(code: &str, message: &str, text_out: &mut String) {
    text_out.clear();
    let root = ToolErrorRoot {
        error: ErrorCodeMessage { code, message },
    };
    if serde_json::to_writer(StrWriter(text_out), &root).is_ok() {
        return;
    }
    // Static fallback cannot fail to serialize.
    text_out.clear();
    text_out.push_str(
        "{\"error\":{\"code\":\"serialize_error\",\"message\":\"serialization failed\"}}",
    );
}

fn write_tool_error_text(err: &TraceError, text_out: &mut String) {
    let message = err.to_string();
    write_error_payload_json(err.code(), &message, text_out);
}

fn write_json_payload_text(payload: &Value, text_out: &mut String) {
    text_out.clear();
    match serde_json::to_writer(StrWriter(text_out), payload) {
        Ok(()) => {}
        Err(err) => {
            let message = err.to_string();
            write_error_payload_json("serialize_error", &message, text_out);
        }
    }
}

/// `resources/list` is static; build once and hand out clones.
fn cached_resources_list() -> Value {
    static CACHE: OnceLock<Value> = OnceLock::new();
    CACHE.get_or_init(crate::resources::list_resources).clone()
}

/// `resources/templates/list` is static; build once and hand out clones.
fn cached_resource_templates() -> Value {
    static CACHE: OnceLock<Value> = OnceLock::new();
    CACHE
        .get_or_init(crate::resources::list_resource_templates)
        .clone()
}

/// `prompts/list` is static; build once and hand out clones.
fn cached_prompts_list() -> Value {
    static CACHE: OnceLock<Value> = OnceLock::new();
    CACHE.get_or_init(crate::prompts::list_prompts).clone()
}

fn cached_resources_list_json() -> &'static [u8] {
    static CACHE: OnceLock<Box<[u8]>> = OnceLock::new();
    &CACHE.get_or_init(|| {
        serde_json::to_vec(&cached_resources_list())
            .expect("serialize resources/list")
            .into_boxed_slice()
    })[..]
}

fn cached_resource_templates_json() -> &'static [u8] {
    static CACHE: OnceLock<Box<[u8]>> = OnceLock::new();
    &CACHE.get_or_init(|| {
        serde_json::to_vec(&cached_resource_templates())
            .expect("serialize resources/templates/list")
            .into_boxed_slice()
    })[..]
}

fn cached_prompts_list_json() -> &'static [u8] {
    static CACHE: OnceLock<Box<[u8]>> = OnceLock::new();
    &CACHE.get_or_init(|| {
        serde_json::to_vec(&cached_prompts_list())
            .expect("serialize prompts/list")
            .into_boxed_slice()
    })[..]
}

fn text_content_result(text: String, is_error: bool) -> Value {
    let mut content = Map::with_capacity(2);
    content.insert("type".into(), Value::String("text".to_string()));
    content.insert("text".into(), Value::String(text));
    let mut result = Map::with_capacity(2);
    result.insert("content".into(), Value::Array(vec![Value::Object(content)]));
    result.insert("isError".into(), Value::Bool(is_error));
    Value::Object(result)
}

fn batch_entry(tool: &str, field: &str, value: Value) -> Value {
    let mut entry = Map::with_capacity(2);
    entry.insert("tool".into(), Value::String(tool.to_string()));
    entry.insert(field.into(), value);
    Value::Object(entry)
}

fn invalid_string_detail(value: &Value) -> String {
    let unexpected = match value {
        Value::Null => "unit value".to_string(),
        Value::Bool(flag) => format!("boolean `{flag}`"),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                format!("integer `{value}`")
            } else if let Some(value) = number.as_u64() {
                format!("integer `{value}`")
            } else {
                format!("floating point `{}`", number.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(text) => format!("string {text:?}"),
        Value::Array(_) => "sequence".to_string(),
        Value::Object(_) => "map".to_string(),
    };
    format!("invalid type: {unexpected}, expected a string")
}

/// Convenience: parse a JSON line into a `Value` or a `TraceError`.
pub fn parse_json_line(line: &str) -> Result<Value> {
    serde_json::from_str(line.trim())
        .map_err(|e| TraceError::InvalidInput(format!("invalid JSON: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_server_with_options(options: ServerOptions) -> Server {
        let store = Store::open_in_memory().unwrap();
        Server::with_store_and_options(
            PathBuf::from("/tmp/trace-mcp-test-root"),
            store,
            options,
            ":memory:".to_string(),
        )
    }

    fn options_for(preset: &str) -> ServerOptions {
        ServerOptions {
            preset: Some(preset.to_string()),
            serve_full_surface: false,
            instructions_verbosity: Verbosity::Full,
            agent_behavior: AgentBehavior::Off,
            client_profile: Some("off".to_string()),
            include: Vec::new(),
            exclude: Vec::new(),
            detected_frameworks: "none".to_string(),
        }
    }

    #[test]
    fn pack_respects_the_session_verifier_exclusion() {
        for excluded in [false, true] {
            let mut options = options_for("minimal");
            options.include.push("verify_patch".into());
            if excluded {
                options.exclude.push("verify_patch".into());
            }
            let server = make_server_with_options(options);
            let mut pack = json!({ "packId": "fixture", "verificationEnabled": true });
            server.apply_pack_verification_surface("get_task_context", &mut pack);
            assert_eq!(pack["verificationEnabled"], json!(!excluded));
            assert_eq!(server.is_tool_callable("verify_patch"), !excluded);
        }
    }

    #[test]
    fn get_preset_info_reports_session_preset() {
        let server = make_server_with_options(options_for("minimal"));
        let response = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "get_preset_info", "arguments": {} }
            }))
            .expect("get_preset_info response");
        assert!(response.get("error").is_none(), "{response}");
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("text payload");
        let payload: Value = serde_json::from_str(text).expect("json payload");
        assert_eq!(payload["active_preset"], "minimal");
        let names: Vec<&str> = payload["tool_names"]
            .as_array()
            .expect("tool_names")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(payload["registered_tools"], names.len());
        assert!(names.contains(&"search"));
        assert!(names.contains(&"get_outline"));
        assert!(names.contains(&"load_tools"));
        assert!(names.contains(&"get_preset_info"));
        assert!(!names.contains(&"get_related_symbols"));
        let deferred: Vec<&str> = payload["deferred_tools"]
            .as_array()
            .expect("deferred_tools")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(deferred.contains(&"get_related_symbols"));
        let presets = payload["available_presets"]
            .as_array()
            .expect("available_presets");
        let full = presets
            .iter()
            .find(|preset| preset["name"] == "full")
            .expect("full preset");
        assert_eq!(full["toolCount"], "all");
        assert!(presets
            .iter()
            .any(|preset| preset["name"] == "minimal" && preset["toolCount"].is_number()));
    }

    #[test]
    fn wire_and_value_and_stdio_paths_match_byte_for_byte() {
        let options = options_for("router");
        let wire_server = make_server_with_options(options.clone());
        let value_server = make_server_with_options(options.clone());
        let message_server = make_server_with_options(options.clone());
        let io_server = make_server_with_options(options);

        let lines = vec![
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"claude-code"}}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":"s1","method":"ping"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#.to_string(),
            r#"{"jsonrpc":"2.0","method":"ping"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"load_tools","arguments":{"tools":["search"]}}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"load_tools","arguments":{"preset":"standard","tools":["bogus","search"]}}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"load_tools","arguments":{}}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"batch","arguments":{"calls":[{"tool":"batch"},{"tool":"unknown"}]}}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"missing_tool"}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"search","arguments":[1]}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":12,"method":"resources/list"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":13,"method":"resources/templates/list"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":14,"method":"prompts/list"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":15,"method":"prompts/get","params":{"name":"state","arguments":{"goal":"x"}}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":16,"method":"prompts/get","params":{"name":"nope"}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":17,"method":"resources/read","params":{"uri":"trace://state/a%20b"}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":18,"method":"resources/read","params":{"uri":"project://nope"}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":19,"method":"nope/method"}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":20}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":21,"method":null}"#.to_string(),
            r#"{"jsonrpc":7,"method":false,"id":22}"#.to_string(),
            r#"{"method":false,"jsonrpc":7,"id":23}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":24,"method":"ping","jsonrpc":"1.0"}"#.to_string(),
            r#"{"jsonrpc":1,"jsonrpc":"2.0","method":"ping","id":25}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":26,"method":"1e999"}"#.to_string(),
            "not json".to_string(),
            "[1,2]".to_string(),
            "null".to_string(),
            "  ".to_string(),
            r#"{"jsonrpc":"2.0","id":27,"method":"initialize","params":{"protocolVersion":"2024-11-05","clientInfo":{"name":"claude-code"}}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":28,"method":"initialize","params":{"protocolVersion":"2024-11-05","clientInfo":{"name":"claude-code"}}}"#.to_string(),
            r#"{"jsonrpc":"2.0","id":29,"method":"load_tools","params":{}}"#.to_string(),
        ];

        let mut io_input = String::new();
        let mut expected_io = String::new();
        for line in &lines {
            io_input.push_str(line);
            if !line.ends_with('\n') {
                io_input.push('\n');
            }

            let wire_out = wire_server.handle_line(line);
            let wire_notifs: Vec<String> = wire_server
                .take_notifications()
                .iter()
                .map(Value::to_string)
                .collect();

            if let Some(w) = &wire_out {
                expected_io.push_str(w);
                expected_io.push('\n');
            }
            for n in &wire_notifs {
                expected_io.push_str(n);
                expected_io.push('\n');
            }

            // Value path on the parallel server (only defined for JSON objects).
            if let Ok(parsed) = serde_json::from_str::<Value>(line) {
                if parsed.is_object() {
                    let value_out = value_server.handle_message(&parsed).map(|v| v.to_string());
                    assert_eq!(wire_out, value_out, "mismatch for line: {line}");
                    let value_notifs: Vec<String> = value_server
                        .take_notifications()
                        .iter()
                        .map(Value::to_string)
                        .collect();
                    assert_eq!(wire_notifs, value_notifs, "notifications for line: {line}");

                    let mut msg_out = Vec::new();
                    let mut msg_text = String::new();
                    let has_msg_out =
                        message_server.write_message_response(&parsed, &mut msg_out, &mut msg_text);
                    let msg_out = if has_msg_out {
                        Some(String::from_utf8(msg_out).expect("valid UTF-8 response"))
                    } else {
                        None
                    };
                    assert_eq!(
                        wire_out, msg_out,
                        "write_message_response mismatch for line: {line}"
                    );
                    let msg_notifs: Vec<String> = message_server
                        .take_notifications()
                        .iter()
                        .map(Value::to_string)
                        .collect();
                    assert_eq!(
                        wire_notifs, msg_notifs,
                        "write_message_response notifications for line: {line}"
                    );
                }
            }
        }

        let mut reader = std::io::Cursor::new(io_input.into_bytes());
        let mut writer = Vec::new();
        io_server.serve_io(&mut reader, &mut writer).unwrap();
        assert_eq!(
            String::from_utf8(writer).unwrap(),
            expected_io,
            "serve_io framing mismatch"
        );
    }

    #[test]
    fn wire_parse_errors_match_serde_value_parse_errors() {
        let (_tmp, server) = {
            let store = Store::open_in_memory().unwrap();
            ((), Server::with_store(PathBuf::from("/tmp"), store))
        };
        let cases = [
            "not json",
            "{",
            r#"{"id":1,"method":"ping","params":{"x":1e999}}"#,
            r#"{"id":1,"method":"ping","extra":1e999}"#,
            "[1e999]",
            r#"{"id":1,"method":"\uD800"}"#,
            r#"{"id":1,"extra":"\uDFFF","method":"ping"}"#,
            r#"{"id":1,"method":"ping"} extra"#,
            r#"{"id":1,"method":"ping",}"#,
        ];
        for raw in cases {
            let line_out = server.handle_line(raw).unwrap();
            let parsed: Value = serde_json::from_str(&line_out).unwrap();
            assert_eq!(parsed["error"]["code"], -32700, "{raw}");
            let expected_err = serde_json::from_str::<Value>(raw).unwrap_err().to_string();
            assert_eq!(
                parsed["error"]["data"]["detail"].as_str().unwrap(),
                expected_err,
                "parse detail mismatch for {raw}"
            );
        }
    }

    #[test]
    fn stdio_loop_matches_handle_line_and_notifications_sequence() {
        let server = make_server_with_options(options_for("minimal"));
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n",
            "\n",
            "   \n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"load_tools\",\"arguments\":{\"tools\":[\"trace_state_init\"]}}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}"
        );
        let mut reader = std::io::Cursor::new(input.as_bytes());
        let mut writer = Vec::new();
        server.serve_io(&mut reader, &mut writer).unwrap();
        let out = String::from_utf8(writer).unwrap();
        assert!(out.ends_with('\n'));
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(
            serde_json::from_str::<Value>(lines[0]).unwrap()["result"],
            json!({})
        );
        assert_eq!(serde_json::from_str::<Value>(lines[1]).unwrap()["id"], 2);
        assert_eq!(
            serde_json::from_str::<Value>(lines[2]).unwrap()["method"],
            "notifications/tools/list_changed"
        );
        assert_eq!(serde_json::from_str::<Value>(lines[3]).unwrap()["id"], 3);
        assert!(server.handle_line("").is_none());
    }

    #[test]
    fn serve_full_surface_serves_all_tools_but_keeps_instructions_preset() {
        let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"test-client"}}}"#;
        let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;

        let minimal = options_for("minimal");
        let minimal_server = make_server_with_options(minimal.clone());
        let minimal_init: Value =
            serde_json::from_str(&minimal_server.handle_line(init).unwrap()).unwrap();
        let minimal_tools: Value =
            serde_json::from_str(&minimal_server.handle_line(list).unwrap()).unwrap();
        let minimal_names: Vec<&str> = minimal_tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert!(!minimal_names.contains(&"get_tests_for"));

        let mut full_options = minimal;
        full_options.serve_full_surface = true;
        let full_server = make_server_with_options(full_options);
        let full_init: Value =
            serde_json::from_str(&full_server.handle_line(init).unwrap()).unwrap();
        let full_tools: Value =
            serde_json::from_str(&full_server.handle_line(list).unwrap()).unwrap();
        let full_names: Vec<&str> = full_tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        // tools/list serves the full surface…
        assert!(full_names.len() > minimal_names.len());
        assert!(full_names.contains(&"get_tests_for"));
        // …while initialize instructions stay shaped by the minimal preset.
        assert_eq!(
            full_init["result"]["instructions"],
            minimal_init["result"]["instructions"]
        );
    }
}
