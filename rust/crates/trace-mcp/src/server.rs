// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP JSON-RPC server over stdio (newline-delimited JSON messages) plus the
//! transport-agnostic message handler used by tests and future HTTP daemon.

use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

use crate::instructions::{self, AgentBehavior, ClientProfile, Verbosity};
use crate::presets::{self, ResolvedPreset};
use crate::protocol::{
    error, error_codes, negotiated_protocol_version, success, SERVER_DESCRIPTION, SERVER_NAME,
    SERVER_TITLE, SERVER_VERSION, SERVER_WEBSITE_URL,
};
use crate::tools::{ToolContext, ToolRegistry};

/// Static `null` payload used when an optional params field is absent.
static NULL_VALUE: Value = Value::Null;

/// Options controlling the server session surface.
#[derive(Debug, Clone)]
pub struct ServerOptions {
    /// Preset name (`None` falls back to `TRACE_MCP_PRESET` / `minimal`).
    pub preset: Option<String>,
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

struct SessionState {
    options: ServerOptions,
    preset_name: String,
    preset: ResolvedPreset,
    /// Tools deferred by the preset and enabled mid-session via `load_tools`.
    loaded: HashSet<String>,
    /// Profile-suppressed tools reinstated via `load_tools`.
    reinstated: HashSet<String>,
    profile: Option<ClientProfile>,
    notifications: Vec<Value>,
    /// Cached `tools/list` result payload; invalidated on surface changes.
    tools_list_cache: Option<Value>,
    /// Cached `initialize` instructions for the current profile/reinstated set.
    instructions_cache: Option<(Option<&'static str>, String)>,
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
        let (preset_name, preset, unknown_name) =
            presets::resolve_session_preset(options.preset.as_deref());
        if let Some(unknown) = unknown_name {
            eprintln!(
                "warning: unknown tool preset \"{unknown}\" — using \"{}\" instead",
                preset_name
            );
        }
        let state = SessionState {
            options,
            preset_name,
            preset,
            loaded: HashSet::new(),
            reinstated: HashSet::new(),
            profile: None,
            notifications: Vec::new(),
            tools_list_cache: None,
            instructions_cache: None,
        };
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

    /// Registered tools outside the active preset that have not been loaded.
    fn deferred_names(&self, session: &SessionState) -> Vec<String> {
        self.registry
            .names_slice()
            .iter()
            .copied()
            .filter(|name| !Self::preset_allows(session, name))
            .filter(|name| !session.loaded.contains(*name))
            .map(str::to_string)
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
        let Some(id) = message.get("id").cloned() else {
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
                        id,
                        error_codes::INVALID_REQUEST,
                        "Invalid Request",
                        Some(json!({ "detail": invalid_string_detail(value) })),
                    ));
                }
            }
        }

        let Some(method) = message.get("method") else {
            return Some(error(
                id,
                error_codes::INVALID_REQUEST,
                "Invalid Request: missing method",
                None,
            ));
        };
        let method = match method {
            Value::String(method) => method.as_str(),
            Value::Null => {
                return Some(error(
                    id,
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

    fn dispatch(&self, id: Value, method: &str, params: &Value) -> Value {
        match method {
            "initialize" => self.handle_initialize(id, params),
            "ping" => success(id, Value::Object(Map::new())),
            "tools/list" => self.handle_tools_list(id),
            "tools/call" => self.handle_tools_call(id, params),
            "resources/list" => success(id, cached_resources_list()),
            "resources/templates/list" => success(id, cached_resource_templates()),
            "resources/read" => self.handle_resources_read(id, params),
            "prompts/list" => success(id, cached_prompts_list()),
            "prompts/get" => self.handle_prompts_get(id, params),
            other => error(
                id,
                error_codes::METHOD_NOT_FOUND,
                &format!("Method not found: {other}"),
                None,
            ),
        }
    }

    fn handle_tools_list(&self, id: Value) -> Value {
        let mut session = self.lock_session();
        if let Some(cached) = &session.tools_list_cache {
            return success(id, cached.clone());
        }
        let value = self
            .registry
            .tools_list_filtered(|name| self.is_advertised(&session, name));
        session.tools_list_cache = Some(value.clone());
        success(id, value)
    }

    fn handle_initialize(&self, id: Value, params: &Value) -> Value {
        let requested = params.get("protocolVersion").and_then(Value::as_str);
        let version = negotiated_protocol_version(requested);
        let client_name = params
            .get("clientInfo")
            .and_then(|info| info.get("name"))
            .and_then(Value::as_str);

        let mut session = self.lock_session();
        let profile = instructions::resolve_client_profile(
            client_name,
            session.options.client_profile.as_deref(),
        );
        let profile_name = profile.as_ref().map(|profile| profile.name);
        if session.profile.as_ref().map(|profile| profile.name) != profile_name {
            session.tools_list_cache = None;
            session.instructions_cache = None;
        }
        session.profile = profile;

        let cached_instructions =
            session
                .instructions_cache
                .as_ref()
                .and_then(|(cached_profile, text)| {
                    (*cached_profile == profile_name).then(|| text.clone())
                });
        let instructions_text = if let Some(text) = cached_instructions {
            text
        } else {
            let mut text = {
                let options = &session.options;
                let preset = &session.preset;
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
            session.instructions_cache = Some((profile_name, text.clone()));
            text
        };
        success(
            id,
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
            }),
        )
    }

    fn handle_tools_call(&self, id: Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return error(
                id,
                error_codes::INVALID_PARAMS,
                "Invalid params: `name` is required",
                None,
            );
        };
        let Some(tool) = self.registry.get(name) else {
            return error(
                id,
                error_codes::INVALID_PARAMS,
                &format!("Unknown tool: {name}"),
                Some(json!({ "available": self.registry.names() })),
            );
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
            return match self.handle_load_tools(args) {
                Ok(payload) => {
                    let text = serialize_payload(&payload);
                    success(id, text_content_result(text, false))
                }
                Err(err) => tool_error_result(id, &err),
            };
        }
        if name == "batch" {
            return match self.handle_batch(args) {
                Ok(payload) => {
                    let text = serialize_payload(&payload);
                    success(id, text_content_result(text, false))
                }
                Err(err) => tool_error_result(id, &err),
            };
        }

        let callable = {
            let session = self.lock_session();
            self.is_callable(&session, name)
        };
        if !callable {
            return success(
                id,
                text_content_result(format!("MCP error -32602: Tool {name} disabled"), true),
            );
        }

        let call_result = if !args.is_object() && !args.is_null() {
            Err(TraceError::InvalidInput(
                "tool arguments must be a JSON object".to_string(),
            ))
        } else {
            tool.call(&self.ctx, args)
        };
        match call_result {
            Ok(payload) => {
                let supports_toon = self.registry.supports_toon(name);
                let wants_toon = args.get("output_format").and_then(Value::as_str) == Some("toon");
                let text = if wants_toon && supports_toon {
                    crate::toon::encode(&payload)
                } else {
                    serialize_payload(&payload)
                };
                success(id, text_content_result(text, false))
            }
            Err(err) => tool_error_result(id, &err),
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
        let excluded = {
            let session = self.lock_session();
            session.options.exclude.clone()
        };
        let empty_args = Value::Object(Map::new());
        let mut results: Vec<Value> = Vec::with_capacity(calls.len());
        for call in calls {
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
            if excluded.iter().any(|name| name == tool) {
                results.push(batch_entry(
                    tool,
                    "error",
                    Value::String(format!("Tool \"{tool}\" is excluded by config")),
                ));
                continue;
            }
            if self.registry.get(tool).is_none() {
                results.push(batch_entry(
                    tool,
                    "error",
                    Value::String(format!("Unknown tool: {tool}")),
                ));
                continue;
            }
            if matches!(tool, "batch" | "load_tools") {
                results.push(batch_entry(
                    tool,
                    "error",
                    Value::String(format!("Tool \"{tool}\" cannot be dispatched from batch")),
                ));
                continue;
            }
            match self.registry.call(&self.ctx, tool, call_args) {
                Ok(payload) => results.push(batch_entry(tool, "result", payload)),
                Err(err) => {
                    results.push(batch_entry(tool, "error", Value::String(err.to_string())))
                }
            }
        }
        let total = results.len();
        let mut response = Map::with_capacity(2);
        response.insert("batch_results".into(), Value::Array(results));
        response.insert("total".into(), json!(total));
        Ok(Value::Object(response))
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
        let tools: Vec<String> = match map.and_then(|map| map.get("tools")) {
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
                        Value::String(s) if !s.is_empty() && s.len() <= 128 => out.push(s.clone()),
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
        let suppressed_count = |session: &SessionState| -> usize {
            session
                .profile
                .as_ref()
                .map(|profile| instructions::hidden_suppressed(profile, &session.reinstated).len())
                .unwrap_or(0)
        };
        let before = suppressed_count(&session);
        let before_reinstated = session.reinstated.len();
        for tool in &tools {
            session.reinstated.insert(tool.clone());
        }
        let profile_inserts: Vec<&'static str> = match (&session.profile, preset) {
            (Some(profile), Some(preset_name)) => match presets::preset_members(preset_name) {
                Some(list) => list.to_vec(),
                None => match presets::resolve_preset(preset_name) {
                    Some(ResolvedPreset::All) => profile.suppress.clone(),
                    _ => Vec::new(),
                },
            },
            _ => Vec::new(),
        };
        for name in profile_inserts {
            session.reinstated.insert(name.to_string());
        }
        let profile_reinstated = suppressed_count(&session) < before;
        let reinstated_changed = session.reinstated.len() != before_reinstated;

        let deferred = self.deferred_names(&session);
        let requested = presets::expand_load_request(preset, &tools, &deferred);
        let plan = {
            let session_ref = &session;
            presets::plan_tool_load(
                &requested,
                |name| self.is_callable(session_ref, name),
                |name| deferred.iter().any(|candidate| candidate == name),
                |name| {
                    session_ref
                        .options
                        .exclude
                        .iter()
                        .any(|candidate| candidate == name)
                },
            )
        };

        let mut loaded_names: Vec<String> = Vec::new();
        let mut loaded_tools: Vec<Value> = Vec::new();
        for name in &plan.load {
            if let Some(descriptor) = self.registry.load_tools_descriptor(name) {
                session.loaded.insert(name.clone());
                loaded_names.push(name.clone());
                loaded_tools.push(descriptor);
            }
        }
        let still_deferred = self.deferred_count(&session);
        if !loaded_names.is_empty() || reinstated_changed {
            session.tools_list_cache = None;
        }
        if profile_reinstated {
            session.instructions_cache = None;
        }

        let mut response = Map::with_capacity(7);
        response.insert("loaded".into(), json!(loaded_names));
        response.insert("already_loaded".into(), json!(plan.already_loaded));
        response.insert("unknown".into(), json!(plan.unknown));
        response.insert("blocked".into(), json!(plan.blocked));
        response.insert("tools".into(), json!(loaded_tools));
        response.insert("still_deferred".into(), json!(still_deferred));
        if !loaded_names.is_empty() {
            response.insert("hint".into(), json!(presets::LOAD_TOOLS_HINT));
        }
        if !loaded_names.is_empty() || profile_reinstated {
            session.notifications.push(json!({
                "jsonrpc": "2.0",
                "method": "notifications/tools/list_changed",
            }));
        }
        Ok(Value::Object(response))
    }

    fn handle_resources_read(&self, id: Value, params: &Value) -> Value {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return error(
                id,
                error_codes::INVALID_PARAMS,
                "Invalid params: `uri` is required",
                None,
            );
        };
        let now = crate::resources::now_rfc3339();
        match crate::resources::read_resource(
            &self.ctx.store,
            &self.ctx.project_root,
            &self.db_path,
            uri,
            &now,
        ) {
            Ok(value) => success(id, value),
            Err(TraceError::NotFound(message)) => error(
                id,
                error_codes::INVALID_PARAMS,
                &format!("MCP error -32602: {message}"),
                None,
            ),
            Err(other) => error(
                id,
                error_codes::INTERNAL_ERROR,
                &format!("MCP error -32603: {other}"),
                None,
            ),
        }
    }

    fn handle_prompts_get(&self, id: Value, params: &Value) -> Value {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return error(
                id,
                error_codes::INVALID_PARAMS,
                "Invalid params: `name` is required",
                None,
            );
        };
        if crate::prompts::find_prompt(name).is_none() {
            return error(
                id,
                error_codes::INVALID_PARAMS,
                &format!("MCP error -32602: Prompt {name} not found"),
                None,
            );
        }
        let args = params.get("arguments").unwrap_or(&NULL_VALUE);
        match crate::prompts::get_prompt(name, args, &self.ctx.store, &self.ctx.project_root) {
            Ok(value) => success(id, value),
            Err(TraceError::InvalidInput(message)) => error(
                id,
                error_codes::INVALID_PARAMS,
                &format!("MCP error -32602: Invalid arguments for prompt {name}: {message}"),
                None,
            ),
            Err(TraceError::NotFound(message)) => error(
                id,
                error_codes::INVALID_PARAMS,
                &format!("MCP error -32602: {message}"),
                None,
            ),
            Err(other) => error(
                id,
                error_codes::INTERNAL_ERROR,
                &format!("MCP error -32603: {other}"),
                None,
            ),
        }
    }

    fn handle_line_value(&self, line: &str) -> Option<Value> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }
        let message: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(err) => {
                let response = error(
                    Value::Null,
                    error_codes::PARSE_ERROR,
                    "Parse error",
                    Some(json!({ "detail": err.to_string() })),
                );
                return Some(response);
            }
        };
        // JSON-RPC batch: MCP stdio does not use batches, but answer arrays
        // with an empty response list rather than mis-parsing them.
        if !message.is_object() {
            let response = error(
                Value::Null,
                error_codes::INVALID_REQUEST,
                "Invalid Request: expected a JSON object",
                None,
            );
            return Some(response);
        }
        self.handle_message(&message)
    }

    /// Parse a raw JSON line and produce the response line (without trailing
    /// newline), or `None` for notifications.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        self.handle_line_value(line).map(|v| v.to_string())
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
    pub fn serve_io(
        &self,
        reader: &mut (impl BufRead + ?Sized),
        writer: &mut (impl Write + ?Sized),
    ) -> Result<()> {
        let mut line = String::new();
        let mut out = Vec::with_capacity(512);
        loop {
            line.clear();
            let read = reader.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            if let Some(response) = self.handle_line_value(&line) {
                write_json_line(writer, &mut out, &response)?;
            }
            for notification in self.take_notifications() {
                write_json_line(writer, &mut out, &notification)?;
            }
            writer.flush()?;
        }
        Ok(())
    }
}

fn write_json_line(
    writer: &mut (impl Write + ?Sized),
    buffer: &mut Vec<u8>,
    value: &Value,
) -> Result<()> {
    buffer.clear();
    serde_json::to_writer(&mut *buffer, value)
        .map_err(|err| TraceError::Parse(format!("serialize response: {err}")))?;
    buffer.push(b'\n');
    writer.write_all(buffer)?;
    Ok(())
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

fn text_content_result(text: String, is_error: bool) -> Value {
    let mut content = Map::with_capacity(2);
    content.insert("type".into(), Value::String("text".to_string()));
    content.insert("text".into(), Value::String(text));
    let mut result = Map::with_capacity(2);
    result.insert("content".into(), Value::Array(vec![Value::Object(content)]));
    result.insert("isError".into(), Value::Bool(is_error));
    Value::Object(result)
}

fn serialize_payload(payload: &Value) -> String {
    match serde_json::to_string(payload) {
        Ok(text) => text,
        Err(err) => {
            let mut error_obj = Map::with_capacity(2);
            error_obj.insert("code".into(), Value::String("serialize_error".to_string()));
            error_obj.insert("message".into(), Value::String(err.to_string()));
            let mut root = Map::with_capacity(1);
            root.insert("error".into(), Value::Object(error_obj));
            Value::Object(root).to_string()
        }
    }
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

fn tool_error_result(id: Value, err: &TraceError) -> Value {
    let mut error_obj = Map::with_capacity(2);
    error_obj.insert("code".into(), Value::String(err.code().to_string()));
    error_obj.insert("message".into(), Value::String(err.to_string()));
    let mut root = Map::with_capacity(1);
    root.insert("error".into(), Value::Object(error_obj));
    let payload = Value::Object(root).to_string();
    success(id, text_content_result(payload, true))
}

/// Convenience: parse a JSON line into a `Value` or a `TraceError`.
pub fn parse_json_line(line: &str) -> Result<Value> {
    serde_json::from_str(line.trim())
        .map_err(|e| TraceError::InvalidInput(format!("invalid JSON: {e}")))
}
