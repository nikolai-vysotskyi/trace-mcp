# Backend framework integrations batch 3 (WP-E3)

Fixtures for the Rust ports of the backend/framework integration plugins:

| Fixture dir | Framework | TS source |
|---|---|---|
| `laravel/` | Laravel | `src/indexer/plugins/integration/framework/laravel/*` |
| `spring/` | Spring | `src/indexer/plugins/integration/framework/spring/index.ts` |
| `django/` | Django | `src/indexer/plugins/integration/framework/django/*` |
| `flask/` | Flask | `src/indexer/plugins/integration/framework/flask/index.ts` |
| `fastapi/` | FastAPI | `src/indexer/plugins/integration/framework/fastapi/index.ts` + `edge-resolvers/fastapi-mounts.ts` |
| `sqlalchemy/` | SQLAlchemy | `src/indexer/plugins/integration/orm/sqlalchemy/index.ts` |
| `rails/` | Rails | `src/indexer/plugins/integration/framework/rails/index.ts` |
| `gin/` | Gin | `src/indexer/plugins/integration/framework/gin/index.ts` |
| `echo/` | Echo | `src/indexer/plugins/integration/framework/echo/index.ts` |

Implementation lives in
`rust/crates/trace-index/src/integrations_backend/` and is wired as a public
library API (`run_backend_integrations`, `run_backend_integrations_with_frameworks`,
`detect_repository`, `extract_file`, `extract_repository`). It does not modify
the WP-E pipeline/resolver files; callers invoke it after language indexing
(PHP symbol resolution benefits from `index_repository` first).

Contract snapshot of per-file extraction output for all fixtures:
`rust/fixtures/contracts/backend_integrations.json`
(`UPDATE_CONTRACTS=1 cargo test -p trace-index --test backend_integrations`).

## Persistence policy

- **Metadata-only edges are dropped** (TS `storeRawEdges` parity). Pass-1 edges
  without a source anchor are returned by extraction (and counted in
  `extracted_edges` / `metadata_only_edges_dropped`) but never inserted into
  `edges`. This covers Spring, Flask, SQLAlchemy, Rails and Django Pass-1 edges
  (including `django_includes_urls`), and Gin/Echo (which emit no edges at all).
- **Anchored Pass-2 edges persist** with `resolution_tier = ast_resolved`
  (confidence 0.95 via the schema trigger): Laravel Eloquent relations /
  FormRequest / events / dispatches / composer discovery, Django model
  relations / admin / signals / forms / views, FastAPI `Depends` edges.
- **Routes** persist with TS `DomainRepository` shape: non-numeric
  `controllerSymbolId` becomes `{middleware, controllerRef}` in
  `routes.middleware` JSON; unified `route`/`migration`/`orm_model` nodes are
  created.
- **ORM associations** resolve `target_model_id` best-effort (NULL if target
  model is absent) and leave `line` NULL as TS `storeOrmResults` does.
- **Framework roles** overwrite previous non-null roles in plugin priority/name
  order; TS route files under Rails do not set a role (preserved).

## Deliberate fixes vs TS parity bugs

1. **Rails detection (spec F1)**: TS checks `ctx.configFiles` for
   `Gemfile`/`config/routes.rb`/`config/application.rb`, none of which
   `buildProjectContext` includes, so Rails never detected in production. Rust
   checks the Gemfile content (`gem 'rails'`) and the marker files on disk.
2. **Django dynamic relation edge types (spec F5)**: TS Pass 2 emits
   `django_foreign_key` / `django_many_to_many` / `django_one_to_one` /
   `django_generic_foreign_key` without registering them, so they were dropped
   as unknown types. Rust registers all four when Django is active and persists
   the anchored edges.
3. **Django include metadata (spec F13)**: the `django_includes_urls` edge no
   longer embeds the entire source file in `metadata.sourceFile`.
4. **Django model fields/associations**: class bodies are dedented so fields
   beyond the first line are extracted (TS only matched the first line due to
   preserved indentation after `trim()`).
5. **Spring JPA relations**: annotation parentheses are optional
   (`@ManyToOne` has none; `@OneToMany(...)` has arguments), fixing the TS
   regex where `@ManyToOne` swallowed the next annotation's field name.
6. **SQLAlchemy annotated columns (spec F11)**: `name: Mapped[...] =
   mapped_column(...)` assignments are parsed in addition to plain
   `name = Column(...)`.
7. **Django/Flask/FastAPI/URL balanced calls**: URL `path()`/`include()` and
   `include_router()` calls use balanced-parenthesis scanning so nested tuples
   (`include((..., ...), namespace=...)`) and multi-line keyword arguments are
   handled.
8. **FastAPI mount composition**: within-file `APIRouter(prefix=...)` and
   cross-file `include_router(..., prefix=...)` prefixes are composed into route
   URIs, recomputed from route `metadata.baseUri` so re-runs are idempotent.

## Known gaps (not ported in WP-E3)

- **Laravel ecosystem modules** (Nova, Filament, Livewire, Pennant,
  Broadcasting, Laravel Data, Horizon, Cashier, Scout, Socialite, Media
  Library, Eloquent Sortable, Laravel Favorite, Laravel Filemanager) are not
  extracted, but all 49 declared Laravel edge types are registered.
  Laravel middleware config parsing (`Kernel.php`, `bootstrap/app.php`,
  `RouteServiceProvider.php`) only sets the corresponding `framework_role`s;
  parsed middleware config is not persisted (same as TS, where it is exposed
  via plugin getters only). Laravel resource routes do not support `only`/
  `except`/options (TS parity).
- **Python AST**: Flask/FastAPI/SQLAlchemy extraction uses line and balanced
  call scanners instead of tree-sitter (available grammars are not wired in the
  scaffold). Decorated functions, parameters and calls follow the TS shapes for
  the supported patterns; pathological formatting (decorators split mid-line,
  calls inside comments/docstrings) is not parsed.
- **Gin/Echo**: only routes/groups/middleware pseudo-routes are extracted;
  handlers and middleware names are not recorded (TS parity). Edge types are
  registered but never emitted.
- **Django DRF routers** are emitted into routes; no DRF plugin, model
  `Meta` options beyond `db_table`/`abstract`/`ordering`, no `GenericForeignKey`
  target resolution beyond the association row.
- **Spring**: no component scanning, method-level `@RequestMapping` prefix
  resolution beyond the first class-level match, no repositories/beans/events
  (TS parity).
- **Pipeline wiring**: not hooked into `index_repository` yet (owned by WP-E);
  call `run_backend_integrations(root, &store)` after indexing.
