// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQLite persistence for trace-mcp: schema v37 bootstrap and migrations,
//! FTS5 symbol search, files/symbols/edges, entity repositories (routes,
//! components, migrations, ORM models, env vars, heritage), stats and
//! verification/repair helpers.

pub mod offset;
pub mod repair;
pub mod repositories;
pub mod schema;
pub mod search;
pub mod stats;
pub mod store;
pub mod util;
pub mod verify;

pub use offset::{
    convert_extracted_offsets_to_utf16, convert_symbol_offsets_to_utf16, slice_symbol_source,
    slice_utf16_source, utf16_offset_to_utf8_byte, utf16_slice, utf8_byte_to_utf16_offset,
    utf8_to_utf16_offset_map, OffsetMigrationReport, OFFSET_MIGRATION_MARKER_PREFIX,
};
pub use repair::{
    is_corrupt_db_error, is_foreign_key_violation, is_sqlite_busy_error, repair_index, RepairMode,
    RepairResult,
};
pub use repositories::components::{
    get_all_components, get_component_by_file_id, get_component_by_name, insert_component,
    ComponentRow, ComponentsRepository, RawComponent,
};
pub use repositories::delete_entities_by_file;
pub use repositories::env_vars::{
    delete_env_vars_by_file, get_all_env_vars, get_env_vars_by_file, insert_env_var,
    search_env_vars, EnvVarInput, EnvVarRow, EnvVarWithFilePath, EnvVarsRepository,
};
pub use repositories::migrations::{
    get_all_migrations, get_migrations_by_table, get_schema_migrations, insert_migration,
    MigrationRow, MigrationsRepository, RawMigration, SchemaMigrationRow,
};
pub use repositories::orm_models::{
    get_all_orm_associations, get_all_orm_models, get_all_rn_screens,
    get_orm_associations_by_model, get_orm_model_by_name, get_orm_models_by_orm,
    get_rn_screen_by_name, insert_orm_association, insert_orm_model, insert_rn_screen,
    OrmAssociationRow, OrmModelRow, OrmModelsRepository, RawOrmAssociation, RawOrmModel,
    RawRnScreen, RnScreenRow,
};
pub use repositories::routes::{
    find_route_by_pattern, get_all_routes, get_route_by_uri_and_method, insert_route,
    update_route_uri, RawRoute, RouteRow, RoutesRepository,
};
pub use repositories::symbol_heritage::{
    backfill_symbol_heritage, extract_heritage_entries, find_implementors,
    get_symbol_heritage_rows, get_symbols_with_heritage, sync_symbol_heritage, HeritageEntry,
    SymbolHeritageRepository, SymbolHeritageRow, SymbolWithFilePath, FIND_IMPLEMENTORS_SQL,
};
pub use schema::{
    create_symbols_fts_table, create_symbols_name_tri_table, disable_fts5_triggers,
    enable_fts5_triggers, ensure_fts5_triggers, ensure_name_tri_triggers, ensure_schema,
    init_schema, run_migrations, schema_version, CREATE_SYMBOLS_FTS_TABLE,
    CREATE_SYMBOLS_NAME_TRI_TABLE, SCHEMA_DDL, SCHEMA_VERSION, SEED_EDGE_TYPES, SEED_EXTRA_INDEXES,
    SEED_NODE_TYPES,
};
pub use stats::{index_stats, IndexStats};
pub use store::{
    PersistedFile, RawSymbol, SearchFilter, SearchOutcome, Store, StoreStats,
    FTS_REBUILD_PENDING_KEY, FTS_REBUILD_THRESHOLD,
};
pub use util::{column_exists, now_iso8601, table_exists};
pub use verify::{
    verify_index, ActiveEmbedding, VerifyCheck, VerifyOptions, VerifyReport, VerifyStatus,
};
