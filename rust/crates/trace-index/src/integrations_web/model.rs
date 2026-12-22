// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Result shapes shared by the web/TS-ecosystem integration plugins.

use serde_json::Value;
use trace_core::ExtractedSymbol;

#[derive(Debug, Clone, Default)]
pub struct WebRoute {
    pub method: String,
    pub uri: String,
    pub name: Option<String>,
    pub handler: Option<String>,
    pub middleware: Vec<String>,
    pub metadata: Option<Value>,
    pub line: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct WebComponent {
    pub name: String,
    pub kind: String,
    pub props: Option<Value>,
    pub emits: Option<Value>,
    pub slots: Option<Value>,
    pub composables: Option<Value>,
    pub framework: String,
}

#[derive(Debug, Clone, Default)]
pub struct WebMigration {
    pub table_name: String,
    pub operation: String,
    pub columns: Option<Value>,
    pub indices: Option<Value>,
    pub timestamp: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct WebOrmModel {
    pub name: String,
    pub orm: String,
    pub collection_or_table: Option<String>,
    pub fields: Option<Value>,
    pub options: Option<Value>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, Default)]
pub struct WebOrmAssociation {
    pub source_model_name: String,
    pub target_model_name: String,
    pub kind: String,
    pub options: Option<Value>,
    pub line: Option<i64>,
}

/// Endpoint of a raw edge before graph-node resolution.
#[derive(Debug, Clone)]
pub enum Endpoint {
    /// `symbols.symbol_id` (framework resolver / GraphQL symbols).
    SymbolId(String),
    /// `files.id`.
    FileId(i64),
    /// Unified `nodes.id` (used for ORM model association edges).
    NodeId(i64),
}

#[derive(Debug, Clone)]
pub struct WebEdge {
    /// `None` models the TS metadata-only edges that are dropped at
    /// persistence (they carry no source identity).
    pub source: Option<Endpoint>,
    /// `None` resolves to a source→source self-loop.
    pub target: Option<Endpoint>,
    pub edge_type: String,
    /// `None` ⇒ `ast_resolved`.
    pub resolution_tier: Option<String>,
    pub metadata: Option<Value>,
    pub resolved: bool,
}

impl WebEdge {
    pub fn new(source: Endpoint, target: Option<Endpoint>, edge_type: &str) -> Self {
        Self {
            source: Some(source),
            target,
            edge_type: edge_type.to_string(),
            resolution_tier: None,
            metadata: None,
            resolved: true,
        }
    }

    pub fn with_metadata(mut self, metadata: Value) -> Self {
        self.metadata = Some(metadata);
        self
    }

    pub fn with_tier(mut self, tier: &str) -> Self {
        self.resolution_tier = Some(tier.to_string());
        self
    }
}

/// Everything one framework plugin extracts for one file.
#[derive(Debug, Clone, Default)]
pub struct FileExtraction {
    pub framework_role: Option<String>,
    pub routes: Vec<WebRoute>,
    pub components: Vec<WebComponent>,
    pub migrations: Vec<WebMigration>,
    pub orm_models: Vec<WebOrmModel>,
    pub orm_associations: Vec<WebOrmAssociation>,
    /// Extra symbols injected into the file's symbol table (GraphQL SDL and
    /// resolver symbols).
    pub symbols: Vec<ExtractedSymbol>,
    /// Pass-1 edges emitted by the plugin (GraphQL resolver self-loops).
    pub edges: Vec<WebEdge>,
}

impl FileExtraction {
    pub fn with_role(role: &str) -> Self {
        Self {
            framework_role: Some(role.to_string()),
            ..Default::default()
        }
    }

    /// Merge another plugin's result in plugin-priority order. Framework roles
    /// overwrite in order (matches the TS pipeline's `frameworkRole`
    /// assignment per plugin result); entities append.
    pub fn merge(&mut self, mut other: FileExtraction) {
        if other.framework_role.is_some() {
            self.framework_role = other.framework_role.take();
        }
        self.routes.append(&mut other.routes);
        self.components.append(&mut other.components);
        self.migrations.append(&mut other.migrations);
        self.orm_models.append(&mut other.orm_models);
        self.orm_associations.append(&mut other.orm_associations);
        self.symbols.append(&mut other.symbols);
        self.edges.append(&mut other.edges);
    }
}

/// Edge type names owned by this work package (used to wipe stale edges
/// before a recompute). Includes declared-but-never-emitted types so stale
/// rows from earlier runs are cleaned too.
pub const WEB_EDGE_TYPES: &[&str] = &[
    // Express / Hono / Fastify (declared only — never emitted)
    "express_route",
    "express_middleware",
    "express_mounts",
    "express_error_handler",
    "express_param_handler",
    "hono_route",
    "hono_middleware",
    "fastify_route",
    "fastify_hook",
    "fastify_plugin",
    // NestJS
    "nest_module_imports",
    "nest_provides",
    "nest_injects",
    "nest_guards",
    "nest_pipes",
    "nest_interceptors",
    "nest_gateway_event",
    "nest_message_pattern",
    "nest_event_pattern",
    // Next.js
    "next_entry_point",
    "next_renders_page",
    "next_renders_loading",
    "next_renders_error",
    "next_renders_not_found",
    "next_server_action",
    "next_middleware",
    "next_parallel_slot",
    "next_intercepting",
    "next_data_fetching",
    "next_template",
    "next_forbidden",
    "next_unauthorized",
    "next_global_error",
    "next_global_not_found",
    "next_metadata",
    "next_instrumentation",
    "next_instrumentation_client",
    "next_mdx_components",
    "next_config",
    "next_custom_app",
    "next_custom_document",
    "next_custom_error",
    "next_404_page",
    "next_500_page",
    // React (metadata-only in TS — dropped at persistence)
    "react_renders",
    "react_context_provides",
    "react_context_consumes",
    "react_lazy_loads",
    "react_custom_hook_uses",
    "react_use_client",
    "react_use_server",
    // Vue / Nuxt
    "renders_component",
    "uses_composable",
    "provides_slot",
    "references_component",
    "nuxt_entry_point",
    "vue_ssr_entry",
    "nuxt_auto_imports",
    "api_calls",
    "nuxt_shared_import",
    "nuxt_uses_middleware",
    "nuxt_uses_layout",
    "nuxt_global_middleware",
    "nuxt_plugin_registered",
    "nuxt_server_route",
    // React Router (metadata-only in TS — dropped at persistence)
    "router_navigation",
    "uses_router_hook",
    "router_data_export",
    "router_outlet",
    // Inertia
    "inertia_renders",
    "passes_props",
    // GraphQL
    "graphql_resolves",
    "graphql_references_type",
    // ORM
    "prisma_relation",
    "prisma_implicit_m2m",
    "drizzle_relation",
    "typeorm_one_to_many",
    "typeorm_many_to_one",
    "typeorm_one_to_one",
    "typeorm_many_to_many",
    "sequelize_has_many",
    "sequelize_belongs_to",
    "sequelize_belongs_to_many",
    "sequelize_has_one",
    "sequelize_has_hook",
    "sequelize_has_scope",
    "sequelize_migrates",
    "mongoose_references",
    "mongoose_has_virtual",
    "mongoose_has_middleware",
    "mongoose_has_method",
    "mongoose_has_static",
    "mongoose_discriminates",
    "mongoose_has_index",
    "mongoose_uses_plugin",
    // Validation
    "zod_schema",
    "class_validator_field",
    "class_validator_nested",
    // State
    "zustand_store",
    "redux_slice",
    "dispatches_action",
    "selects_state",
];

/// Framework roles set by plugins in this work package.
pub const WEB_FRAMEWORK_ROLES: &[&str] = &[
    "express_router",
    "express_middleware",
    "express_error_handler",
    "express_param_handler",
    "hono_route",
    "hono_middleware",
    "fastify_route",
    "fastify_hook",
    "fastify_plugin",
    "nest_controller",
    "nest_module",
    "nest_injectable",
    "nest_gateway",
    "nest_microservice",
    "next_page",
    "next_layout",
    "next_loading",
    "next_error",
    "next_template",
    "next_default",
    "next_api_route",
    "next_forbidden",
    "next_unauthorized",
    "next_global_error",
    "next_global_not_found",
    "next_metadata",
    "next_static_metadata",
    "next_middleware",
    "next_instrumentation",
    "next_instrumentation_client",
    "next_mdx_components",
    "next_config",
    "next_server_action",
    "next_custom_app",
    "next_custom_document",
    "next_custom_error",
    "next_404_page",
    "next_500_page",
    "next_api_page",
    "nuxt_page",
    "nuxt_composable",
    "nuxt_plugin",
    "nuxt_middleware",
    "nuxt_layout",
    "nuxt_api",
    "nuxt_server_route",
    "nuxt_shared",
    "vue_ssr_renderer",
    "react_use_client",
    "react_use_server",
    "client-component",
    "server-action",
    "react-router",
    "inertia_controller",
    "prisma_schema",
    "drizzle_schema",
    "typeorm_entity",
    "sequelize_model",
    "sequelize_migration",
    "mongoose_model",
    "graphql_resolver",
    "zod_schema",
    "class_validator_dto",
    "zustand_store",
    "redux_slice",
    "router_config",
    "router_layout",
    "router_consumer",
    "router_import",
];
