// @generated from src/db/schema.ts (schema v38) by scripts — keep in sync with TS schema.
// The DDL below is copied verbatim from the TypeScript `DDL` template so a Rust-created
// database has the same tables, columns, FTS5 virtual tables, triggers and indexes as TS v38.
// Regenerate with: python3 rust/scripts/gen-schema-ddl.py

pub const SCHEMA_VERSION: i64 = 38;

pub const SEED_NODE_TYPES: &[&str] = &[
    "symbol",
    "file",
    "route",
    "component",
    "migration",
    "orm_model",
    "rn_screen",
    "service",
];

/// (name, category, description) seeded into `edge_types` on fresh databases.
pub const SEED_EDGE_TYPES: &[(&str, &str, &str)] = &[
    ("calls", "core", "Direct function/method call"),
    ("instantiates", "core", "Class instantiation via `new`"),
    ("accesses_property", "core", "Property read/write"),
    ("accesses_constant", "core", "Class constant or enum case access"),
    ("member_of", "core", "Symbol is a member of a container (method/property of class, case of enum)"),
    ("references", "core", "Symbol reference (read/write)"),
    ("embeds", "markdown", "Markdown embed (![[X]]) — note transcludes another note"),
    ("tagged", "markdown", "Note is tagged with a #tag (frontmatter or inline)"),
    ("unresolved", "core", "Phantom edge for unresolved targets"),
    ("test_covers", "core", "Test file covers a symbol or file"),
    ("esm_imports", "core", "ESM import (file→file)"),
    ("depends_on", "infra", "Infra resource depends on another (K8s configMap/secret ref, compose service)"),
    ("graphql_resolves", "graphql", "Resolver implements a GraphQL field"),
    ("graphql_references_type", "graphql", "Resolver/field references a GraphQL type"),
    ("imports", "php", "PHP use/import statement"),
    ("extends", "php", "Class/interface extends"),
    ("implements", "php", "Class implements interface"),
    ("uses_trait", "php", "Class uses trait"),
    ("ts_extends", "typescript", "TypeScript class/interface extends"),
    ("ts_implements", "typescript", "TypeScript class implements interface"),
    ("routes_to", "laravel", "Route -> Controller"),
    ("has_many", "laravel", "Eloquent hasMany"),
    ("belongs_to", "laravel", "Eloquent belongsTo"),
    ("belongs_to_many", "laravel", "Eloquent belongsToMany"),
    ("has_one", "laravel", "Eloquent hasOne"),
    ("morphs_to", "laravel", "Eloquent morphTo"),
    ("validates_with", "laravel", "Controller -> FormRequest"),
    ("dispatches", "laravel", "Dispatches event/job"),
    ("listens_to", "laravel", "Listener -> Event"),
    ("middleware_guards", "laravel", "Route -> Middleware"),
    ("migrates", "laravel", "Migration -> table"),
    ("renders_component", "vue", "Parent component renders child in template"),
    ("uses_composable", "vue", "Component calls a composable function"),
    ("provides_slot", "vue", "Component provides a named slot"),
    ("inertia_renders", "inertia", "Controller renders Vue page via Inertia"),
    ("passes_props", "inertia", "Controller passes props to Vue page"),
    ("nuxt_auto_imports", "nuxt", "Auto-imported composable"),
    ("api_calls", "nuxt", "fetch/useFetch API call"),
    ("nuxt_shared_import", "nuxt", "Auto-imported shared utility or type"),
    ("blade_extends", "blade", "@extends directive"),
    ("blade_includes", "blade", "@include directive"),
    ("blade_component", "blade", "<x-component> or @component"),
    ("uses_asset", "blade", "<script src> / <link href> asset reference"),
    ("nova_resource_for", "nova", "Nova Resource → Eloquent Model"),
    ("nova_field_relationship", "nova", "Nova Resource → related Nova Resource via field"),
    ("nova_action_on", "nova", "Action → Resource"),
    ("nova_filter_on", "nova", "Filter → Resource"),
    ("nova_lens_on", "nova", "Lens → Resource"),
    ("nova_metric_queries", "nova", "Metric → Eloquent Model"),
    ("filament_resource_for", "filament", "Resource → Eloquent Model"),
    ("filament_relation_manager", "filament", "Resource → RelationManager"),
    ("filament_form_relationship", "filament", "Form field →relationship() → Model"),
    ("filament_page_for", "filament", "Page registered on Resource"),
    ("filament_panel_registers", "filament", "PanelProvider → Resource/Page/Widget"),
    ("filament_widget_queries", "filament", "Widget → Eloquent Model"),
    ("livewire_renders", "livewire", "Component class → Blade view"),
    ("livewire_dispatches", "livewire", "Component dispatches event"),
    ("livewire_listens", "livewire", "Component listens for event"),
    ("livewire_child_of", "livewire", "Blade <livewire:child/> → Component"),
    ("livewire_uses_model", "livewire", "Component → Eloquent Model"),
    ("livewire_form", "livewire", "Component → Form class (v3)"),
    ("livewire_action", "livewire", "wire:click → Component method"),
    ("nest_module_imports", "nestjs", "Module imports another module"),
    ("nest_provides", "nestjs", "Module provides a service"),
    ("nest_injects", "nestjs", "Constructor dependency injection"),
    ("nest_guards", "nestjs", "UseGuards on controller/method"),
    ("nest_pipes", "nestjs", "UsePipes on controller/method"),
    ("nest_interceptors", "nestjs", "UseInterceptors on controller/method"),
    ("nest_gateway_event", "nestjs", "WebSocket gateway @SubscribeMessage handler"),
    ("nest_message_pattern", "nestjs", "Microservice @MessagePattern handler"),
    ("nest_event_pattern", "nestjs", "Microservice @EventPattern handler"),
    ("next_entry_point", "nextjs", "Next.js file-based auto-loaded entry point (page, layout, route, loading, error, metadata files, etc.)"),
    ("next_renders_page", "nextjs", "Layout renders page"),
    ("next_renders_loading", "nextjs", "Layout renders loading boundary"),
    ("next_renders_error", "nextjs", "Layout renders error boundary"),
    ("next_renders_not_found", "nextjs", "Layout renders not-found boundary"),
    ("next_server_action", "nextjs", "Server action reference"),
    ("next_middleware", "nextjs", "Middleware applies to routes"),
    ("next_parallel_slot", "nextjs", "Parallel route slot"),
    ("next_intercepting", "nextjs", "Intercepting route"),
    ("next_data_fetching", "nextjs", "Pages Router data fetching function"),
    ("next_template", "nextjs", "Template component for route segment"),
    ("express_route", "express", "Express route handler"),
    ("express_middleware", "express", "Express middleware"),
    ("express_mounts", "express", "Router mount via app.use"),
    ("express_error_handler", "express", "4-arg error handling middleware"),
    ("express_param_handler", "express", "app.param() route parameter handler"),
    ("mongoose_references", "mongoose", "ObjectId ref to another model"),
    ("mongoose_has_virtual", "mongoose", "Schema virtual field"),
    ("mongoose_has_middleware", "mongoose", "Schema pre/post hook"),
    ("mongoose_has_method", "mongoose", "Schema instance method"),
    ("mongoose_has_static", "mongoose", "Schema static method"),
    ("mongoose_discriminates", "mongoose", "Model discriminator"),
    ("mongoose_has_index", "mongoose", "Schema index"),
    ("mongoose_uses_plugin", "mongoose", "Schema plugin"),
    ("sequelize_has_many", "sequelize", "Sequelize hasMany association"),
    ("sequelize_belongs_to", "sequelize", "Sequelize belongsTo association"),
    ("sequelize_belongs_to_many", "sequelize", "Sequelize belongsToMany association"),
    ("sequelize_has_one", "sequelize", "Sequelize hasOne association"),
    ("sequelize_has_hook", "sequelize", "Sequelize lifecycle hook"),
    ("sequelize_has_scope", "sequelize", "Sequelize named scope"),
    ("sequelize_migrates", "sequelize", "Migration changes table schema"),
    ("rn_navigates_to", "react-native", "navigation.navigate() to screen"),
    ("rn_screen_in_navigator", "react-native", "Screen registered in navigator"),
    ("rn_uses_native_module", "react-native", "Uses NativeModules/TurboModuleRegistry"),
    ("rn_platform_specific", "react-native", "Platform-specific file variant"),
    ("rn_deep_links_to", "react-native", "Deep link maps to screen"),
    ("expo_route", "expo-router", "Expo Router file-based route"),
    ("expo_layout", "expo-router", "Expo Router layout file"),
    ("py_imports", "python", "Python import statement"),
    ("py_reexports", "python", "__init__.py re-export"),
    ("py_param_type", "python", "Function parameter type annotation"),
    ("py_return_type", "python", "Function return type annotation"),
    ("py_inherits", "python", "Class inheritance"),
    ("py_uses_decorator", "python", "Function/class uses decorator"),
    ("pytest_fixture_used", "pytest", "Test function uses a pytest fixture"),
    ("pytest_parametrize", "pytest", "Test parametrized with @pytest.mark.parametrize"),
    ("django_url_routes_to", "django", "URL pattern routes to view"),
    ("django_includes_urls", "django", "include() sub-URL config"),
    ("django_view_uses_model", "django", "View references model"),
    ("django_view_template", "django", "View renders template"),
    ("django_signal_receiver", "django", "@receiver signal handler"),
    ("django_admin_registers", "django", "Admin registers model"),
    ("django_form_meta_model", "django", "ModelForm Meta.model"),
    ("django_migrates", "django", "Django migration operation"),
    ("fastapi_route", "fastapi", "FastAPI route decorator"),
    ("fastapi_depends", "fastapi", "Depends() dependency injection"),
    ("fastapi_request_model", "fastapi", "Request body Pydantic model"),
    ("fastapi_response_model", "fastapi", "response_model parameter"),
    ("fastapi_router_mounts", "fastapi", "include_router() mount"),
    ("flask_route", "flask", "Flask @app.route decorator"),
    ("flask_blueprint_mounts", "flask", "register_blueprint() mount"),
    ("flask_before_request", "flask", "@before_request hook"),
    ("flask_error_handler", "flask", "@errorhandler hook"),
    ("sqla_relationship", "sqlalchemy", "SQLAlchemy relationship()"),
    ("sqla_fk", "sqlalchemy", "ForeignKey reference"),
    ("sqla_migrates", "sqlalchemy", "Alembic migration operation"),
    ("drf_serializer_model", "drf", "ModelSerializer Meta.model"),
    ("drf_viewset_serializer", "drf", "ViewSet serializer_class"),
    ("drf_router_registers", "drf", "router.register() ViewSet"),
    ("drf_permission_guards", "drf", "permission_classes on ViewSet"),
    ("pydantic_field_type", "pydantic", "BaseModel field type reference"),
    ("pydantic_from_orm", "pydantic", "Model with from_attributes → ORM model"),
    ("polars_dataframe_flow", "polars", "Polars DataFrame transform pipeline flow between stages"),
    ("polars_udf", "polars", "Polars map_elements/apply UDF callable reference"),
    ("polars_column_ref", "polars", "Polars column literal reference (pl.col, select, drop)"),
    ("polars_column_alias", "polars", "Polars column alias or rename mapping (from -> to)"),
    ("polars_join", "polars", "Polars DataFrame join operation"),
    ("async_db_query", "async-db", "Async DB query (SELECT/fetch)"),
    ("async_db_mutation", "async-db", "Async DB mutation (INSERT/UPDATE/DELETE)"),
    ("async_db_schema", "async-db", "Async DB DDL (CREATE/ALTER/DROP)"),
    ("async_db_pool", "async-db", "Connection pool creation"),
    ("tortoise_model_op", "async-db", "Tortoise ORM model operation"),
    ("celery_task_registered", "celery", "@app.task / @shared_task registration"),
    ("celery_beat_schedule", "celery", "Beat schedule task entry"),
    ("celery_dispatches", "celery", ".delay() / .apply_async() dispatch"),
    ("feature_defined_in", "pennant", "Feature flag defined via Feature::define()"),
    ("feature_checked_by", "pennant", "Feature flag checked in PHP/Blade"),
    ("feature_gates_route", "pennant", "Route protected by features middleware"),
    ("broadcasts_on", "broadcasting", "Event broadcasts on a channel"),
    ("channel_authorized_by", "broadcasting", "Channel authorization callback or class"),
    ("broadcast_as", "broadcasting", "Event broadcast name override"),
    ("data_wraps", "laravel-data", "Data class wraps an Eloquent model"),
    ("data_property_type", "laravel-data", "Data class property references another Data class"),
    ("data_collection", "laravel-data", "DataCollection<T> references a Data class"),
    ("zustand_store", "state-management", "Zustand store definition"),
    ("redux_slice", "state-management", "Redux Toolkit slice definition"),
    ("dispatches_action", "state-management", "Component dispatches a Redux/Zustand action"),
    ("selects_state", "state-management", "Component selects state from store"),
    ("trpc_procedure", "trpc", "Procedure defined in router"),
    ("fastify_route", "fastify", "Route handler"),
    ("fastify_hook", "fastify", "Lifecycle hook"),
    ("fastify_plugin", "fastify", "Plugin registration"),
    ("socketio_event", "socketio", "Event listener/emitter"),
    ("socketio_namespace", "socketio", "Namespace definition"),
    ("react_renders", "react", "Parent component renders child via JSX"),
    ("react_context_provides", "react", "Context.Provider usage"),
    ("react_context_consumes", "react", "useContext() or use() call"),
    ("react_lazy_loads", "react", "React.lazy(() => import(\"./X\"))"),
    ("react_custom_hook_uses", "react", "Component calls a custom hook"),
    ("react_use_client", "react", "'use client' directive (React 19)"),
    ("react_use_server", "react", "'use server' directive (React 19)"),
    ("hono_route", "hono", "Hono route handler"),
    ("hono_middleware", "hono", "Hono middleware usage"),
    ("fetches_endpoint", "data-fetching", "useQuery/useSWR call referencing an API endpoint"),
    ("zod_schema", "zod", "Zod schema definition"),
    ("test_covers_route", "testing", "Test file visits/requests an API route"),
    ("test_covers_component", "testing", "Test file mounts/renders a component"),
    ("test_imports_module", "testing", "Test file imports the module under test"),
    ("workspace_import", "workspace", "Cross-workspace import"),
    ("api_call", "workspace", "Cross-workspace API call"),
    ("type_import", "workspace", "Cross-workspace type import"),
    ("runtime_calls", "runtime", "Observed runtime call between symbols"),
    ("runtime_routes_to", "runtime", "Observed HTTP request to route handler"),
    ("runtime_queries", "runtime", "Runtime DB query from code to database service"),
    ("runtime_calls_service", "runtime", "Runtime call to external service"),
    ("runtime_publishes", "runtime", "Runtime message publish to queue/topic"),
    ("runtime_consumes", "runtime", "Runtime message consumption from queue/topic"),
    ("sql_cte_ref", "sql", "CTE references another CTE in the same file"),
    ("sql_reads", "sql", "Query or CTE reads a database relation (table/view)"),
    ("loads_sql", "python", "Python loader references a .sql file path"),
];

/// Extra indexes that `seedDatabase()` creates after migrations (v9 columns).
pub const SEED_EXTRA_INDEXES: &str = r#"
CREATE INDEX IF NOT EXISTS idx_files_workspace ON files(workspace);
CREATE INDEX IF NOT EXISTS idx_edges_cross_ws ON edges(is_cross_ws) WHERE is_cross_ws = 1;
"#;

/// Verbatim copy of the TypeScript v38 bootstrap DDL.
pub const SCHEMA_DDL: &str = r###"
-- ============================================================
-- UNIFIED ADDRESS SPACE
-- ============================================================

CREATE TABLE IF NOT EXISTS node_types (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL UNIQUE
);

CREATE TABLE IF NOT EXISTS edge_types (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    category    TEXT NOT NULL,
    directed    INTEGER NOT NULL DEFAULT 1,
    description TEXT
);

CREATE TABLE IF NOT EXISTS nodes (
    id          INTEGER PRIMARY KEY,
    node_type   TEXT NOT NULL REFERENCES node_types(name),
    ref_id      INTEGER NOT NULL,
    UNIQUE(node_type, ref_id)
);

-- ============================================================
-- CONCRETE ENTITY TABLES
-- ============================================================

CREATE TABLE IF NOT EXISTS files (
    id              INTEGER PRIMARY KEY,
    path            TEXT NOT NULL UNIQUE,
    language        TEXT,
    framework_role  TEXT,
    status          TEXT DEFAULT 'ok',
    content_hash    TEXT,
    byte_length     INTEGER,
    indexed_at      TEXT NOT NULL,
    metadata        TEXT,
    workspace       TEXT,
    gitignored      INTEGER NOT NULL DEFAULT 0,
    mtime_ms        INTEGER
);

CREATE TABLE IF NOT EXISTS symbols (
    id          INTEGER PRIMARY KEY,
    file_id     INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    symbol_id   TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL,
    fqn         TEXT,
    parent_id   INTEGER REFERENCES symbols(id),
    signature   TEXT,
    summary     TEXT,
    byte_start  INTEGER NOT NULL,
    byte_end    INTEGER NOT NULL,
    line_start  INTEGER,
    line_end    INTEGER,
    metadata    TEXT,
    cyclomatic  INTEGER,
    max_nesting INTEGER,
    param_count INTEGER
);

CREATE TABLE IF NOT EXISTS routes (
    id                      INTEGER PRIMARY KEY,
    method                  TEXT NOT NULL,
    uri                     TEXT NOT NULL,
    name                    TEXT,
    handler                 TEXT,
    controller_symbol_id    INTEGER REFERENCES symbols(id),
    middleware              TEXT,
    metadata                TEXT,
    file_id                 INTEGER REFERENCES files(id),
    line                    INTEGER
);

CREATE TABLE IF NOT EXISTS components (
    id          INTEGER PRIMARY KEY,
    file_id     INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL,
    props       TEXT,
    emits       TEXT,
    slots       TEXT,
    composables TEXT,
    framework   TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS migrations (
    id          INTEGER PRIMARY KEY,
    file_id     INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    table_name  TEXT NOT NULL,
    operation   TEXT NOT NULL,
    columns     TEXT,
    indices     TEXT,
    timestamp   TEXT
);

-- ============================================================
-- ORM MODELS (Mongoose + Sequelize)
-- ============================================================

CREATE TABLE IF NOT EXISTS orm_models (
    id                  INTEGER PRIMARY KEY,
    file_id             INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    name                TEXT NOT NULL,
    orm                 TEXT NOT NULL,
    collection_or_table TEXT,
    fields              TEXT,
    options             TEXT,
    metadata            TEXT
);

CREATE TABLE IF NOT EXISTS orm_associations (
    id                  INTEGER PRIMARY KEY,
    source_model_id     INTEGER NOT NULL REFERENCES orm_models(id) ON DELETE CASCADE,
    target_model_id     INTEGER REFERENCES orm_models(id),
    target_model_name   TEXT,
    kind                TEXT NOT NULL,
    options             TEXT,
    file_id             INTEGER REFERENCES files(id),
    line                INTEGER
);

-- ============================================================
-- REACT NATIVE SCREENS
-- ============================================================

CREATE TABLE IF NOT EXISTS rn_screens (
    id              INTEGER PRIMARY KEY,
    file_id         INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    component_path  TEXT,
    navigator_type  TEXT,
    options         TEXT,
    deep_link       TEXT,
    metadata        TEXT
);

-- ============================================================
-- ENV VARS (keys only — values are never stored)
-- ============================================================

CREATE TABLE IF NOT EXISTS env_vars (
    id              INTEGER PRIMARY KEY,
    file_id         INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    key             TEXT NOT NULL,
    value_type      TEXT NOT NULL,
    value_format    TEXT,
    comment         TEXT,
    quoted          INTEGER NOT NULL DEFAULT 0,
    line            INTEGER
);

CREATE INDEX IF NOT EXISTS idx_env_vars_file ON env_vars(file_id);
CREATE INDEX IF NOT EXISTS idx_env_vars_key  ON env_vars(key);

-- ============================================================
-- UNIFIED EDGES
-- ============================================================

CREATE TABLE IF NOT EXISTS edges (
    id              INTEGER PRIMARY KEY,
    source_node_id  INTEGER NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    target_node_id  INTEGER NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    edge_type_id    INTEGER NOT NULL REFERENCES edge_types(id),
    resolved        INTEGER NOT NULL DEFAULT 1,
    metadata        TEXT,
    is_cross_ws     INTEGER NOT NULL DEFAULT 0,
    resolution_tier TEXT NOT NULL DEFAULT 'ast_resolved',
    confidence      REAL NOT NULL DEFAULT 0.95,
    UNIQUE(source_node_id, target_node_id, edge_type_id)
);

-- Seed confidence from resolution_tier whenever an edge is inserted
-- without an explicit override. Existing plugin INSERT statements stay
-- unchanged: every code path emitting a non-ast tier (lsp_resolved /
-- ast_inferred / text_matched) gets the right score without having to
-- widen its INSERT signature. Plugins that want to set a custom score
-- MUST pass a value other than 0.95.
CREATE TRIGGER IF NOT EXISTS edges_confidence_from_tier
AFTER INSERT ON edges
WHEN NEW.confidence = 0.95 AND NEW.resolution_tier != 'ast_resolved'
BEGIN
  UPDATE edges SET confidence = CASE NEW.resolution_tier
    WHEN 'scip_resolved' THEN 1.0
    WHEN 'lsp_resolved' THEN 1.0
    WHEN 'ast_inferred' THEN 0.7
    WHEN 'text_matched' THEN 0.4
    ELSE 0.95
  END
  WHERE id = NEW.id;
END;

CREATE INDEX IF NOT EXISTS idx_edges_source ON edges(source_node_id);
CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(target_node_id);
CREATE INDEX IF NOT EXISTS idx_edges_type   ON edges(edge_type_id);
CREATE INDEX IF NOT EXISTS idx_edges_src_tgt_type ON edges(source_node_id, target_node_id, edge_type_id);
CREATE INDEX IF NOT EXISTS idx_edges_resolution_tier ON edges(resolution_tier);
-- v30: partial index for the resolved-edge hot paths (PageRank cold pull +
-- the COUNT(*) WHERE resolved = 1 guard). Mirrored in MIGRATIONS[30].
CREATE INDEX IF NOT EXISTS idx_edges_resolved ON edges(resolved) WHERE resolved = 1;
CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file_id);
-- v29: compound covering index for the file-outline hot path:
--   SELECT id, name, kind, line_start, line_end FROM symbols
--   WHERE file_id = ? ORDER BY line_start
-- The single-column idx_symbols_file forces SQLite into USE TEMP B-TREE FOR ORDER BY;
-- this compound index lets the planner stream rows in line_start order directly.
-- Mirrored in MIGRATIONS[29] for upgraded DBs.
CREATE INDEX IF NOT EXISTS idx_symbols_file_line ON symbols(file_id, line_start);
CREATE INDEX IF NOT EXISTS idx_symbols_kind ON symbols(kind);
CREATE INDEX IF NOT EXISTS idx_symbols_fqn  ON symbols(fqn);
CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS idx_nodes_type   ON nodes(node_type);
CREATE INDEX IF NOT EXISTS idx_orm_models_name ON orm_models(name);
-- v38: scoped integration edge resolution looks components up by name and
-- component cleanup deletes by file_id; both used to table-scan.
-- Mirrored in MIGRATIONS[38].
CREATE INDEX IF NOT EXISTS idx_components_name ON components(name);
CREATE INDEX IF NOT EXISTS idx_components_file ON components(file_id);
CREATE INDEX IF NOT EXISTS idx_symbols_has_heritage ON symbols(file_id)
  WHERE metadata IS NOT NULL
    AND (json_extract(metadata, '$.extends') IS NOT NULL
      OR json_extract(metadata, '$.implements') IS NOT NULL);
-- v30: index parent_id so getSymbolChildren (WHERE parent_id = ?) stops doing a
-- full table scan. Mirrored in MIGRATIONS[30].
CREATE INDEX IF NOT EXISTS idx_symbols_parent ON symbols(parent_id);
-- v30: partial expression index for getExportedSymbols / self_audit, which
-- otherwise scan + json_extract every row. Mirrored in MIGRATIONS[30].
CREATE INDEX IF NOT EXISTS idx_symbols_exported
  ON symbols(json_extract(metadata, '$.exported'))
  WHERE json_extract(metadata, '$.exported') IS NOT NULL;
-- v32: the edge resolvers (typescript-calls, python-calls, typescript-types,
-- python-types, python-heritage) used to gate their source SELECT with a
-- leading-wildcard metadata LIKE '%"callSites"%' (etc.), which SQLite can't
-- serve from an index -- it ran the pattern matcher over every symbol's
-- metadata blob. These partial indexes on the same json_extract expression
-- the resolvers now filter on turns that full scan into an index seek.
-- Mirrored in MIGRATIONS[32].
CREATE INDEX IF NOT EXISTS idx_symbols_call_sites ON symbols(file_id)
  WHERE json_extract(metadata, '$.callSites') IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_symbols_type_refs ON symbols(file_id)
  WHERE json_extract(metadata, '$.typeRefs') IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_symbols_bases ON symbols(file_id)
  WHERE json_extract(metadata, '$.bases') IS NOT NULL;
-- v34 (TRA-2002): materialized heritage edges. findImplementors used to run a
-- leading-wildcard LIKE over json_extract(metadata, '$.implements'/'$.extends')
-- on every symbol row — unindexable, 41s event-loop stalls + get_call_graph
-- compute-budget blowouts (via CHA collectDescendants). One row per
-- (symbol, parent-name) edge, maintained at write time by
-- SymbolRepository.insertSymbol and backfilled for upgraded DBs by
-- MIGRATIONS[34]. Mirrored there for upgraded-DB parity (byte-identical
-- definitions).
CREATE TABLE IF NOT EXISTS symbol_heritage (
    symbol_id   INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
    parent_name TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('extends', 'implements')),
    PRIMARY KEY (symbol_id, parent_name, kind)
);
CREATE INDEX IF NOT EXISTS idx_symbol_heritage_parent ON symbol_heritage(parent_name);
CREATE INDEX IF NOT EXISTS idx_files_language ON files(language);
-- v36 (TRA-2810): index routes(controller_symbol_id) so deleting symbols
-- doesn't table-scan routes on foreign key check (2.28s event-loop stall).
CREATE INDEX IF NOT EXISTS idx_routes_controller_symbol ON routes(controller_symbol_id);
-- idx_files_workspace and idx_edges_cross_ws created in migration v9

-- ============================================================
-- FTS5 FULL-TEXT SEARCH
-- ============================================================

CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    name, fqn, signature, summary,
    content=symbols, content_rowid=id
);

-- ============================================================
-- FTS5 TRIGGERS (keep in sync)
-- ============================================================

CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, name, fqn, signature, summary)
    VALUES (new.id, new.name, new.fqn, new.signature, new.summary);
END;

CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, fqn, signature, summary)
    VALUES ('delete', old.id, old.name, old.fqn, old.signature, old.summary);
END;

CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, fqn, signature, summary)
    VALUES ('delete', old.id, old.name, old.fqn, old.signature, old.summary);
    INSERT INTO symbols_fts(rowid, name, fqn, signature, summary)
    VALUES (new.id, new.name, new.fqn, new.signature, new.summary);
END;

-- ============================================================
-- AI EMBEDDINGS (optional, for Phase 7)
-- ============================================================

CREATE TABLE IF NOT EXISTS symbol_embeddings (
    symbol_id INTEGER PRIMARY KEY REFERENCES symbols(id) ON DELETE CASCADE,
    embedding BLOB NOT NULL
);

-- Tracks which embedding model + dimensionality produced the vectors in
-- symbol_embeddings. EmbeddingPipeline checks this on every run; a mismatch
-- with the current AI config triggers reindexAll so we never mix spaces.
CREATE TABLE IF NOT EXISTS embedding_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- ============================================================
-- AI INFERENCE CACHE (optional, for cached summarization)
-- ============================================================

CREATE TABLE IF NOT EXISTS inference_cache (
    cache_key   TEXT PRIMARY KEY,
    model       TEXT NOT NULL,
    prompt_hash TEXT NOT NULL,
    response    TEXT NOT NULL,
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    ttl_days    INTEGER DEFAULT 90
);
CREATE INDEX IF NOT EXISTS idx_inference_cache_model ON inference_cache(model);

-- ============================================================
-- GRAPH SNAPSHOTS (Time Machine)
-- ============================================================

CREATE TABLE IF NOT EXISTS graph_snapshots (
    id              INTEGER PRIMARY KEY,
    commit_hash     TEXT,
    created_at      TEXT NOT NULL DEFAULT (datetime('now')),
    snapshot_type   TEXT NOT NULL,
    file_path       TEXT,
    data            TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_gs_type ON graph_snapshots(snapshot_type);
CREATE INDEX IF NOT EXISTS idx_gs_commit ON graph_snapshots(commit_hash);
CREATE INDEX IF NOT EXISTS idx_gs_file ON graph_snapshots(file_path);
CREATE INDEX IF NOT EXISTS idx_gs_created ON graph_snapshots(created_at);

-- ============================================================
-- TRIGRAM INDEX (fuzzy search) — TRA-1541
-- ============================================================
-- Single-column external-content FTS5 table with the trigram tokenizer.
-- Replaces the hand-rolled symbol_trigrams side table (dropped in
-- migration 33): one FTS row per symbol instead of ~len(name) rows plus two
-- index entries each. Measured on 11 134 symbols: persist 173 ms -> 15 ms,
-- 8.0 MB -> 1.0 MB. Sync triggers mirror the symbols_fts trio below so
-- writes stay automatic — no explicit trigram write calls on the persist
-- path. Rerank (Jaccard + Levenshtein in fuzzy.ts) is unchanged, and the
-- bm25-weighted symbols_fts read contract is untouched.

CREATE VIRTUAL TABLE IF NOT EXISTS symbols_name_tri USING fts5(
    name,
    content=symbols, content_rowid=id, tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS symbols_tri_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_name_tri(rowid, name)
    VALUES (new.id, new.name);
END;

CREATE TRIGGER IF NOT EXISTS symbols_tri_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_name_tri(symbols_name_tri, rowid, name)
    VALUES ('delete', old.id, old.name);
END;

CREATE TRIGGER IF NOT EXISTS symbols_tri_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_name_tri(symbols_name_tri, rowid, name)
    VALUES ('delete', old.id, old.name);
    INSERT INTO symbols_name_tri(rowid, name)
    VALUES (new.id, new.name);
END;

-- ============================================================
-- CO-CHANGE ANALYSIS (git temporal coupling)
-- ============================================================

CREATE TABLE IF NOT EXISTS co_changes (
    file_a TEXT NOT NULL,
    file_b TEXT NOT NULL,
    co_change_count INTEGER NOT NULL,
    total_changes_a INTEGER NOT NULL,
    total_changes_b INTEGER NOT NULL,
    confidence REAL NOT NULL,
    last_co_change TEXT,
    window_days INTEGER NOT NULL DEFAULT 180,
    PRIMARY KEY (file_a, file_b)
);
CREATE INDEX IF NOT EXISTS idx_co_changes_a ON co_changes(file_a);
CREATE INDEX IF NOT EXISTS idx_co_changes_b ON co_changes(file_b);

-- ============================================================
-- COMMUNITY DETECTION (Leiden algorithm)
-- ============================================================

CREATE TABLE IF NOT EXISTS communities (
    id INTEGER PRIMARY KEY,
    label TEXT,
    file_count INTEGER,
    cohesion REAL,
    internal_edges INTEGER,
    external_edges INTEGER,
    computed_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS community_members (
    community_id INTEGER NOT NULL REFERENCES communities(id) ON DELETE CASCADE,
    file_path TEXT NOT NULL,
    PRIMARY KEY (community_id, file_path)
);
CREATE INDEX IF NOT EXISTS idx_cm_community ON community_members(community_id);

-- ============================================================
-- PROGRESS & SERVER STATE
-- ============================================================

CREATE TABLE IF NOT EXISTS indexing_progress (
    pipeline TEXT PRIMARY KEY,
    phase TEXT NOT NULL DEFAULT 'idle',
    processed INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    started_at INTEGER NOT NULL DEFAULT 0,
    completed_at INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    updated_at INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS server_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- ============================================================
-- SCHEMA VERSION
-- ============================================================

CREATE TABLE IF NOT EXISTS schema_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Applied migration log (one row per migration that has been run)
CREATE TABLE IF NOT EXISTS schema_migrations (
    version     INTEGER PRIMARY KEY,
    applied_at  TEXT NOT NULL
);

-- Repo-level metadata (git HEAD at index time, etc.). Distinct from schema_meta
-- which is purely about schema version management.
CREATE TABLE IF NOT EXISTS repo_metadata (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- E10 — user-supplied importance weights ("pins") that multiply a symbol's
-- or file's PageRank prior. Bounded to weight ∈ [0.1, 3.0]; values < 1 demote.
-- TTL via expires_at (unix ms); null means never. Capped at 50 active rows
-- per project at the tool-layer.
CREATE TABLE IF NOT EXISTS ranking_pins (
    scope       TEXT NOT NULL CHECK (scope IN ('symbol', 'file')),
    target_id   TEXT NOT NULL,
    weight      REAL NOT NULL DEFAULT 2.0,
    expires_at  INTEGER,
    created_by  TEXT NOT NULL DEFAULT 'user',
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (scope, target_id)
);
CREATE INDEX IF NOT EXISTS idx_ranking_pins_expires ON ranking_pins(expires_at);

-- Persisted idempotency cache for the TaskDag (src/pipeline/task.ts).
-- Each row stores one pass output keyed by (task_name, cache_key). Values are
-- JSON-serialised so the cache survives daemon restarts. See
-- src/pipeline/cache.ts (SqliteTaskCache) for the writer.
CREATE TABLE IF NOT EXISTS pass_cache (
    task_name   TEXT NOT NULL,
    cache_key   TEXT NOT NULL,
    value_json  TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (task_name, cache_key)
);
CREATE INDEX IF NOT EXISTS idx_pass_cache_created ON pass_cache(created_at);

-- v11: Intent Layer — business domain mapping. Mirrored from MIGRATIONS[11]
-- so that fresh databases (which stamp SCHEMA_VERSION immediately and skip
-- migrations) also get the domain tables. Upgraded DBs hit MIGRATIONS[11];
-- fresh DBs hit this block. Keep the two in sync.
CREATE TABLE IF NOT EXISTS domains (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    parent_id   INTEGER REFERENCES domains(id) ON DELETE SET NULL,
    description TEXT,
    path_hints  TEXT,
    confidence  REAL NOT NULL DEFAULT 1.0,
    is_manual   INTEGER NOT NULL DEFAULT 0,
    metadata    TEXT,
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(name, parent_id)
);
CREATE INDEX IF NOT EXISTS idx_domains_parent ON domains(parent_id);

CREATE TABLE IF NOT EXISTS symbol_domains (
    id          INTEGER PRIMARY KEY,
    symbol_id   INTEGER NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
    domain_id   INTEGER NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    relevance   REAL NOT NULL DEFAULT 1.0,
    is_manual   INTEGER NOT NULL DEFAULT 0,
    inferred_by TEXT NOT NULL DEFAULT 'heuristic',
    metadata    TEXT,
    UNIQUE(symbol_id, domain_id)
);
CREATE INDEX IF NOT EXISTS idx_symbol_domains_symbol ON symbol_domains(symbol_id);
CREATE INDEX IF NOT EXISTS idx_symbol_domains_domain ON symbol_domains(domain_id);

CREATE TABLE IF NOT EXISTS file_domains (
    id          INTEGER PRIMARY KEY,
    file_id     INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    domain_id   INTEGER NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    relevance   REAL NOT NULL DEFAULT 1.0,
    is_manual   INTEGER NOT NULL DEFAULT 0,
    inferred_by TEXT NOT NULL DEFAULT 'heuristic',
    UNIQUE(file_id, domain_id)
);
CREATE INDEX IF NOT EXISTS idx_file_domains_file ON file_domains(file_id);
CREATE INDEX IF NOT EXISTS idx_file_domains_domain ON file_domains(domain_id);

-- v11 follow-up: domain_embeddings was the last v11 table; the previous DDL
-- mirror covered domains/symbol_domains/file_domains but missed this one.
-- Mirrored from MIGRATIONS[11].
CREATE TABLE IF NOT EXISTS domain_embeddings (
    domain_id   INTEGER PRIMARY KEY REFERENCES domains(id) ON DELETE CASCADE,
    embedding   BLOB NOT NULL
);

-- v8: Predictive Intelligence — bug prediction, drift detection, tech debt.
-- Mirrored from MIGRATIONS[8] for fresh-DB parity.
CREATE TABLE IF NOT EXISTS pi_snapshots (
    id              INTEGER PRIMARY KEY,
    snapshot_type   TEXT NOT NULL,
    created_at      TEXT NOT NULL DEFAULT (datetime('now')),
    git_head        TEXT,
    config_hash     TEXT,
    file_count      INTEGER,
    duration_ms     INTEGER
);
CREATE INDEX IF NOT EXISTS idx_pi_snapshots_type ON pi_snapshots(snapshot_type);

CREATE TABLE IF NOT EXISTS pi_bug_scores (
    id              INTEGER PRIMARY KEY,
    snapshot_id     INTEGER NOT NULL REFERENCES pi_snapshots(id) ON DELETE CASCADE,
    file_id         INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    score           REAL NOT NULL,
    churn_signal    REAL,
    fix_ratio_signal REAL,
    complexity_signal REAL,
    coupling_signal REAL,
    pagerank_signal REAL,
    author_signal   REAL,
    factors         TEXT,
    UNIQUE(snapshot_id, file_id)
);
CREATE INDEX IF NOT EXISTS idx_pi_bug_scores_snapshot ON pi_bug_scores(snapshot_id);
CREATE INDEX IF NOT EXISTS idx_pi_bug_scores_score ON pi_bug_scores(score DESC);

CREATE TABLE IF NOT EXISTS pi_co_changes (
    id              INTEGER PRIMARY KEY,
    snapshot_id     INTEGER NOT NULL REFERENCES pi_snapshots(id) ON DELETE CASCADE,
    file_a_id       INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    file_b_id       INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    co_change_count INTEGER NOT NULL,
    total_a         INTEGER NOT NULL,
    total_b         INTEGER NOT NULL,
    confidence      REAL NOT NULL,
    same_module     INTEGER NOT NULL,
    UNIQUE(snapshot_id, file_a_id, file_b_id)
);
CREATE INDEX IF NOT EXISTS idx_pi_co_changes_snapshot ON pi_co_changes(snapshot_id);

CREATE TABLE IF NOT EXISTS pi_tech_debt (
    id              INTEGER PRIMARY KEY,
    snapshot_id     INTEGER NOT NULL REFERENCES pi_snapshots(id) ON DELETE CASCADE,
    module_path     TEXT NOT NULL,
    score           REAL NOT NULL,
    complexity_score REAL,
    coupling_score  REAL,
    test_gap_score  REAL,
    churn_score     REAL,
    recommendations TEXT,
    UNIQUE(snapshot_id, module_path)
);
CREATE INDEX IF NOT EXISTS idx_pi_tech_debt_snapshot ON pi_tech_debt(snapshot_id);

CREATE TABLE IF NOT EXISTS pi_health_history (
    id              INTEGER PRIMARY KEY,
    file_path       TEXT NOT NULL,
    recorded_at     TEXT NOT NULL DEFAULT (datetime('now')),
    bug_score       REAL,
    complexity_avg  REAL,
    coupling_ce     REAL,
    churn_per_week  REAL,
    test_coverage   REAL
);
CREATE INDEX IF NOT EXISTS idx_pi_health_file ON pi_health_history(file_path);
CREATE INDEX IF NOT EXISTS idx_pi_health_date ON pi_health_history(recorded_at);

-- v12: Runtime Intelligence — OTel trace ingestion, span mapping, aggregates.
-- Mirrored from MIGRATIONS[12] for fresh-DB parity. The 'service' node_type
-- and runtime_* edge_types are already covered by SEED_NODE_TYPES /
-- SEED_EDGE_TYPES (seeded on fresh DBs by seedDatabase).
CREATE TABLE IF NOT EXISTS runtime_traces (
    id              INTEGER PRIMARY KEY,
    trace_id        TEXT NOT NULL UNIQUE,
    root_service    TEXT,
    root_operation  TEXT,
    started_at      TEXT NOT NULL,
    duration_us     INTEGER,
    status          TEXT DEFAULT 'ok',
    ingested_at     TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_rt_traces_started ON runtime_traces(started_at);

CREATE TABLE IF NOT EXISTS runtime_spans (
    id              INTEGER PRIMARY KEY,
    trace_id        INTEGER NOT NULL REFERENCES runtime_traces(id) ON DELETE CASCADE,
    span_id         TEXT NOT NULL,
    parent_span_id  TEXT,
    service_name    TEXT NOT NULL,
    operation       TEXT NOT NULL,
    kind            TEXT NOT NULL,
    started_at      TEXT NOT NULL,
    duration_us     INTEGER NOT NULL,
    status_code     INTEGER DEFAULT 0,
    status_message  TEXT,
    attributes      TEXT,
    mapped_node_id  INTEGER REFERENCES nodes(id),
    mapping_method  TEXT,
    UNIQUE(trace_id, span_id)
);
CREATE INDEX IF NOT EXISTS idx_rs_trace ON runtime_spans(trace_id);
CREATE INDEX IF NOT EXISTS idx_rs_mapped_node ON runtime_spans(mapped_node_id);
CREATE INDEX IF NOT EXISTS idx_rs_service ON runtime_spans(service_name);
CREATE INDEX IF NOT EXISTS idx_rs_started ON runtime_spans(started_at);
CREATE INDEX IF NOT EXISTS idx_rs_trace_parent ON runtime_spans(trace_id, parent_span_id);

CREATE TABLE IF NOT EXISTS runtime_services (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    kind            TEXT,
    first_seen_at   TEXT NOT NULL,
    last_seen_at    TEXT NOT NULL,
    metadata        TEXT
);

CREATE TABLE IF NOT EXISTS runtime_aggregates (
    id              INTEGER PRIMARY KEY,
    node_id         INTEGER NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    bucket          TEXT NOT NULL,
    call_count      INTEGER NOT NULL DEFAULT 0,
    error_count     INTEGER NOT NULL DEFAULT 0,
    total_duration_us INTEGER NOT NULL DEFAULT 0,
    min_duration_us INTEGER,
    max_duration_us INTEGER,
    percentiles     TEXT,
    UNIQUE(node_id, bucket)
);
CREATE INDEX IF NOT EXISTS idx_ra_node ON runtime_aggregates(node_id);
CREATE INDEX IF NOT EXISTS idx_ra_bucket ON runtime_aggregates(bucket);
"###;
