# Web / framework integrations fixtures (WP-E2)

Fixture repositories + recorded integration graph snapshots for the Rust port
of the TypeScript/JavaScript ecosystem framework plugins (batch 2).

Each directory is an isolated project (the TS plugins are dependency-detected,
so frameworks that share substring regexes — Express/Hono/Fastify — are kept in
separate projects to avoid the cross-plugin extraction the TS pipeline would
also perform when both are active).

| Fixture | Plugins exercised |
|---|---|
| `express-app/` | Express routes + role precedence (router/middleware/error/param) |
| `hono-app/` | Hono shorthand/`on`/route-group/middleware routes + roles |
| `fastify-app/` | Fastify shorthand + object routes, hook/plugin roles |
| `nestjs-app/` | NestJS controllers/DI/module/gateway/microservice routes + edges |
| `validation-app/` | Zod schema routes, class-validator DTO routes + nested/field edges |
| `state-app/` | Zustand store + Redux Toolkit slice/dispatch routes |
| `graphql-app/` | `.graphql` SDL symbols, embedded `gql` SDL + resolver symbols/edges |
| `next-app/` | Next.js App/Pages routes, entry points, layout/boundary/slot/intercept/template/data-fetching edges, React Router object routes |
| `nuxt-app/` | Nuxt 4 routes, layouts/middleware/plugins/auto-imports/server routes, Vue SFC components + Vue framework edges |
| `react-app/` | React `createContext` component + directives (metadata-only edges dropped) |
| `inertia-app/` | Inertia::render controller → Vue page `inertia_renders`/`passes_props` edges |
| `orm-app/` | Prisma (incl. enum-as-model), Drizzle, TypeORM, Sequelize (+ migration), Mongoose models + association edges |

`expected/<fixture>.json` is the normalized integration graph snapshot checked
by `cargo test -p trace-index --test web_integrations`. Refresh intentionally
with `UPDATE_WEB_GRAPH=1 cargo test -p trace-index --test web_integrations`.

## Declared-vs-emitted gaps (intentional TS parity)

- Express, Hono, Fastify declare edge types (e.g. `express_route`,
  `hono_middleware`, `fastify_hook`) that are **never emitted**; they only
  influence `files.framework_role` and routes. `ensure_web_schema` registers
  the declarations (like TS `registerSchema`) so the edge-type catalog matches.
- React (all 7 edge kinds), React Router (4) and metadata-only `next_server_action`
  style edges carry no source identity in TS and are dropped by
  `storeRawEdges`; this port also omits them from the graph.
- NestJS guards/pipes/interceptors, ORM hook/scope/virtual/index/plugin edges,
  Zod `zod_schema`, Zustand/Redux state edges and `graphql_references_type` are
  declared only.
- GraphQL resolver edges have no target ⇒ persisted as `resolved = 0`
  self-loops, exactly like TS.
- Aggregated self-loops are used where `UNIQUE(source, target, edge_type)`
  would collapse per-item facts: NestJS gateway events / microservice patterns
  and class-validator DTO field lists carry their arrays in edge `metadata`.
- `$fetch` in Nuxt fetches is subject to the TS `\b` regex quirk; the fixture
  uses `useFetch` (works with the same expression). Inertia props must not
  contain nested `]` because the TS regex captures `[^\]]*`.
