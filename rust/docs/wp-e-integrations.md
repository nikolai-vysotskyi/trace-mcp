# WP-E — Rust edge resolution and first framework integrations

This work package adds module/import resolvers and the first set of framework
integration passes to the Rust workspace, on top of the WP-0 scaffold
(`rust/`). The TypeScript implementation under `src/` remains the reference;
where TS drops metadata-only edges at persistence, this port deliberately
matches the persisted TS graph rather than resurrecting them.

## 1. Covered integration matrix

| Integration | Detected by | Extracted facts | Persistence | Edges emitted (match TS edge types) | Fixture |
|---|---|---|---|---|---|
| **Express** (`express`) | `package.json` dep `express` | routes (`app.get/post/...`, `router.*`), middleware (`use`), error handlers (4-arg), param handlers (`app.param`) | `routes` rows + `framework_role` (`express_router` > `express_middleware` > `express_error_handler` > `express_param_handler`) | none — TS `resolveEdges` returns `[]` | `fixtures/integrations/express-app` |
| **Laravel routes** (`laravel`) | `composer.json` require/require-dev Laravel hints | route files (`routes/*.php`): simple array/string/invokable routes, `Route::resource`/`apiResource` (7/5 routes, `.action` names), `Route::controller()` groups, chained `prefix`/`middleware`/`name`, array groups, inline closures | `routes` rows (`controllerRef` in middleware JSON, middleware array), `framework_role = "route"` | none — TS never emits `routes_to`/`middleware_guards`; routes live in the domain table | `fixtures/integrations/laravel-app` |
| **Laravel Eloquent models** | same | `class X extends Model`, `$this->hasMany/belongsTo/belongsToMany/hasOne/morphTo(Related::class)` with namespace/use resolution to FQNs | `framework_role = "model"` | `has_many`, `belongs_to`, `belongs_to_many`, `has_one`, `morphs_to` (symbol→symbol by FQN, `ast_resolved`, confidence 0.95) | `fixtures/integrations/laravel-app` |
| **Django routes** (`django`) | `manage.py`, `pyproject.toml`, `requirements.txt`, `setup.py` | `urls.py`: `path()`, `re_path()`, legacy `url()`, DRF `router.register` (6 ViewSet routes); `include()` stays metadata-only | `routes` rows (`controllerRef`), `framework_role = "url_config"` | none — TS metadata-only edges are dropped; symbol-anchored edges require a Python language plugin (WP-B1) | `fixtures/integrations/python-web` |
| **Flask routes** (`flask`) | `requirements.txt` / `pyproject.toml` `flask` | `@app.route` / `@bp.route` with first string arg and `methods=[...]` list (default GET), blueprint mounts/before_request/errorhandler for role | `routes` rows (`controllerRef` = handler def name, `line` = def line), `framework_role = "flask_routes"` | none — TS metadata-only edges are dropped | `fixtures/integrations/python-web` |
| **Prisma** (`prisma`) | `@prisma/client`/`prisma` dep or `schema.prisma` | `model`/`enum`/`type` blocks, fields (`@id`, `@unique`, `@default`, `@updatedAt`, `@map`, `@@map`, `@@index/@@unique/@@id`), `@relation` associations with `fields:` side only | `orm_models`, `orm_associations`, `framework_role = "prisma_schema"`, integration-only file (`language = "prisma"`) | none — TS emits none (and `prisma_relation` is not seeded in v37) | `fixtures/integrations/orm-app` |
| **TypeORM** (`typeorm`) | `package.json` dep `typeorm` | `@Entity(...)` classes, `@Column`/`@Primary*`/`@Create/Update/DeleteDateColumn` fields, `@OneToMany/@ManyToOne/@OneToOne/@ManyToMany` associations, `@Index([...])` metadata | `orm_models`, `orm_associations` (target linked by name after persistence), `framework_role = "typeorm_entity"` | none — TS emits none (`typeorm_*` edge types not seeded in v37) | `fixtures/integrations/orm-app` |
| **Vue SFC views** (`vue`) | `vue` runtime dep (and `.vue` files) | `<script setup>` props/emits/composables, template custom tags (HTML/SVG/Vue builtins filtered) | `components` rows (`name`, `kind = "component"`, `framework = "vue"`, props map `{type:"unknown"}`, emits/composables); `.vue` files are now parsed by WP-B4's Vue language plugin (its import/call/module symbols also appear) | `renders_component`, `uses_composable` | `fixtures/integrations/vue-app` |
| **Blade views** (`blade`) | `.blade.php` files present | directives (`@extends`, `@include*`, `@component`, `<x-…>`), `<script src>` asset refs (helper/path candidates), `{{ }}`/`{!! !!}`/`@if(...)` PHP function calls filtered against the TS builtin list | `framework_role = "blade_layout"` (has `@yield`) / `"blade_view"`; files are parsed by WP-B4's Blade language plugin (`language = "blade"`) | `blade_extends`, `blade_includes`, `blade_component` (file→file), `uses_asset` (file→file, `resolved` in metadata), `calls` (file→PHP function symbol, `kind: "blade_expr"`) | `fixtures/integrations/laravel-app` |

All integration edges use `resolution_tier = 'ast_resolved'` and the schema
default confidence (`0.95`), matching the TS `storeRawEdges` default.

## 2. Resolver matrix (`trace-index/src/resolvers`)

| Resolver | Covered | Notes / gaps |
|---|---|---|
| `ts_js` | relative `.`/`..`, extension probing (`.ts/.tsx/.mts/.cts/.js/.jsx/.mjs/.cjs/.vue`), TS ESM `.js → .ts` remap, NodeNext `.mjs → .mts` / `.cjs → .cts` (preferred first), `/index.*`, `tsconfig.json`/`jsconfig.json` `baseUrl` + `paths` ordered by longest prefix before `*` (with JSONC comments/trailing commas); Vue/Svelte/Astro script blocks use the same TS resolver | No `node_modules`/phantom package nodes, workspace packages or tsconfig `extends`; root config only |
| `php` | `composer.json` `autoload.psr-4` + `autoload-dev.psr-4` (string or array dirs), longer-prefix-first matching, leading `\` normalization, empty root mapping, `autoload.classmap` single-file fallback (basename keyed, namespaced FQNs fall back to the last segment) | No PSR-0, vendor packages, or multi-`composer.json` workspace merge; root `composer.json` only |
| `python` | dotted modules, packages (`__init__.py`), relative imports (`.`, `..`), progressive shortening for `from pkg.mod import name` | Active with the WP-B1 Python language plugin (imports resolve in the pipeline; see `resolvers-app`) |
| `go` | `go.mod` module path → package directory `.go` file (prefers non-test, lexicographic) | Active with the WP-B1 Go language plugin (fixture import resolves) |

`resolvers::resolve_import` dispatches by language name (or file extension);
languages without a dedicated resolver keep the base dot-relative fallback
(e.g. Ruby `require_relative`). With WP-B1 landed, Python and Go
imports (`app.views → app/utils.py`, `example.com/app/internal/handler →
internal/handler/handler.go`) resolve in the pipeline alongside TS/JS and PHP
(`resolvers-app` fixture); Ruby non-relative imports are unresolved.

## 3. Pipeline integration (minimal edits to `pipeline.rs`)

- `ProjectIntegrations::detect(root, walked)` reads root manifests and walked
  paths once per run.
- Pass 1: for files the parser registry cannot parse but an enabled
  integration handles (`.prisma` when Prisma enabled; `.py`/`.vue` only if
  their language plugins are absent), a `files` row is upserted with a
  synthetic language (`python`, `prisma`, `vue`) and no symbols. Parser failures on
  integration-handled files (e.g. Blade templates parsed as PHP) fall back to
  the same integration-only ingestion instead of failing the file.
- Pass 2 (`resolve_edges`): existing `calls`/`imports` resolution is kept;
  `imports` now dispatch through the resolver module (so PHP PSR-4 and
  tsconfig aliases resolve in addition to relative TS/JS imports). Integration
  entities are cleared/re-persisted per re-indexed file (`clear_integration_entities`
  mirrors TS `deleteEntitiesByFile`, including node rows), `framework_role` is
  updated, ORM associations are linked by name after all files persist, and
  integration edges resolve after entities exist (so Vue component targets are
  visible). `IndexReport` gains `edges_integrations`; `edges_inserted` includes
  integration edges. Re-running unchanged is a no-op.
- `trace-parse/src/integrations/` holds pure text extractors; `trace-index/src/integrations/`
  holds detection, SQL persistence and cross-file edge resolution.

## 4. Contract snapshot & tests

- `fixtures/contracts/integrations_matrix.json` — recorded snapshot of the
  report counters, files (language/role), routes, components, ORM
  models/associations and edges for all six fixtures, compared with
  `assert_contract_matches` (refresh with `UPDATE_CONTRACTS=1 cargo test -p
  trace-index --test integrations_fixture`; run `npx @biomejs/biome format
  --write rust/fixtures/integrations rust/fixtures/contracts/integrations_matrix.json`
  afterwards because repo Biome checks include the fixtures).
- `crates/trace-index/tests/integrations_fixture.rs` — per-fixture assertions
  (route counts/controllers/middleware, Eloquent FQN edges, PSR-4 imports,
  Blade roles/edges/assets, Python route tables, Prisma/TypeORM models and
  linked associations, tsconfig paths, Vue components/render/composable edges,
  resolver API checks, idempotent re-index).
- Unit tests live next to each extractor/resolver module
  (`trace-parse/src/integrations/*`, `trace-index/src/resolvers/*`,
  `trace-index/src/integrations/*`).

## 5. Decisions and known gaps

1. **Dropped metadata-only edges reproduced deliberately.** Django
   (`include`/view/admin/signal/form), Flask (mounts/before_request/error),
   Express middleware/error/param and Prisma/TypeORM emit metadata-only or no
   edges in TS; the Rust passes persist the same domain rows/roles and omit
   those edges (see matrix).
2. **Vue edge anchors.** TS anchors `renders_component`/`uses_composable` at
   Vue component class symbols (`path::Name#class`). WP-B4 now provides those
   symbols, but this slice still anchors `renders_component` file→file
   (`components` table + variant name resolution) and `uses_composable`
   source file→TS/JS function symbol. Edge types and metadata match; switching
   anchors to the component symbols is a follow-up.
3. **Django model/view edges.** Python/Go imports and Python symbols are active
   with WP-B1, but Django model extraction and admin/signal/view-model/form
   (including `django_form_meta_model`) edges are not ported in this slice;
   route extraction and `url_config`/`flask_routes` roles are covered here.
   Ruby imports have no resolver yet.
4. **Root-only resolver configuration.** Only root `tsconfig.json`/`jsconfig.json`,
   root `composer.json` and root `go.mod` are loaded; monorepo workspace configs
   and `node_modules`/vendor package resolution are future work.
5. **Manifest changes and skipped files.** Incremental skip is content-hash
   based per file; editing only `composer.json`/`package.json` does not
   re-extract unchanged source files in this slice (run with `--force`).
6. **Vue template parsing.** SFC blocks are extracted with regex/scanner
   (`<template>` nesting handled); no compiler-sfc AST yet, so complex template
   syntax (dynamic components, custom blocks) is approximate.
7. **TS parity harness.** Snapshots were authored from the TS plugin source
   and tests; a differential TS-vs-Rust run belongs to WP-L.
8. **Report surface.** `IndexReport` adds `edges_integrations` (additive JSON
   field for `trace index --json`); existing fields/tests are unchanged.
9. **In-flight upstream merges.** The branch was rebased over WP-B1 (Python/Go/
   Ruby), WP-B4 (PHP extras + Vue/Blade/template language plugins) and WP-C
   (navigation tools). The integration fixtures reflect the merged plugins:
   Python/Go imports resolve in-pipeline, `.vue`/`.blade.php` carry the WP-B4
   language labels and symbols, and Vue fixture edge counts include the Vue
   language plugin's `imports`/`calls` in addition to WP-E integration edges.
