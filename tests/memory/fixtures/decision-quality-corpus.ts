/**
 * Wave 5 decision-memory quality evaluation fixture.
 *
 * A fixed, deterministic corpus (21 decisions) mixing:
 *   - 9 clean canonical decisions (the precision ground truth)
 *   - 3 near-duplicates of canonical rows (different wording/source)
 *   - 6 contradictions across 6 conflict clusters (negation / opposing choice)
 *   - 3 stale/noisy rows (expired, low-confidence, low-quality mined)
 *
 * Plus 9 relevance queries (one per canonical decision) labelled with the
 * expected canonical id. Used by `decision-quality-curation.test.ts` and the
 * ad-hoc measurement pass documented in
 * `docs/quality/decision-memory-quality.md`.
 *
 * All timestamps are relative to QUALITY_NOW (fixed), so token/precision
 * numbers do not drift with wall-clock time.
 */
import type { DecisionRow, DecisionType } from '../../../src/memory/decision-types.js';

export const QUALITY_PROJECT_ROOT = '/projects/quality-fixture';
export const QUALITY_NOW = new Date('2026-12-23T00:00:00.000Z');

const DAY_MS = 86_400_000;
const baseMs = QUALITY_NOW.getTime();

function isoDaysAgo(days: number): string {
  return new Date(baseMs - days * DAY_MS).toISOString();
}

function row(
  id: number,
  title: string,
  content: string,
  type: DecisionType,
  extra: Partial<DecisionRow> = {},
): DecisionRow {
  return {
    id,
    title,
    content,
    type,
    project_root: QUALITY_PROJECT_ROOT,
    service_name: null,
    symbol_id: null,
    file_path: null,
    tags: null,
    valid_from: isoDaysAgo(60),
    valid_until: null,
    session_id: null,
    source: 'manual',
    confidence: 1,
    git_branch: null,
    review_status: null,
    created_at: isoDaysAgo(60),
    updated_at: null,
    hit_count: 0,
    last_hit_at: null,
    ...extra,
  };
}

/** Verbose, realistic content (~2-3 sentences) used to keep token
 *  measurements representative rather than artificially tiny. */
const REDIS_CONTENT =
  'We decided to use Redis as the shared session cache because TTL expiry and ' +
  'pub/sub invalidation keep every application node consistent without hitting ' +
  'Postgres on each request. This replaces the previous database-backed session ' +
  'table and keeps login latency predictable under load.';

const POSTGRES_CONTENT =
  'We chose PostgreSQL for the users database because JSONB indexing lets us ' +
  'store flexible profile documents alongside relational accounts. Queries that ' +
  'need both transactional updates and semi-structured payloads stay in one ' +
  'consistent store instead of fanning out to a document database.';

const GRAPHQL_CONTENT =
  'We switched the client API from REST to GraphQL so frontend views can request ' +
  'exactly the fields they render in one round trip. The REST endpoints remain ' +
  'generated for webhooks until those integrations migrate.';

const LOGGING_CONTENT =
  'We standardised all services on structured JSON logging through pino so the ' +
  'aggregator can index fields instead of parsing free text. Request ids, route ' +
  'names, and latency fields are emitted consistently across workers.';

const UUID_CONTENT =
  'We use time-ordered UUIDv7 values for primary keys so ids can be generated at ' +
  'the edge without coordination while keeping index locality close to sequential ' +
  'integers. Existing UUIDv4 columns migrate on the next schema revision.';

const NODE_CONTENT =
  'We pin the runtime to Node.js 20 LTS so local shells, CI, and production images ' +
  'share the same supported release and security patch cadence. Upgrades happen ' +
  'only through an explicit version bump in the build image.';

const CLERK_CONTENT =
  'We use Clerk for authentication because it ships hosted sign-in, passkeys, and ' +
  'session management without us maintaining a custom identity service. Billing ' +
  'and organisation membership stay in our own application database.';

const ARGON_CONTENT =
  'We lowered the argon2 memory cost to 19MiB so login p95 latency stays under ' +
  'the interaction budget on small instances. The hash remains above the OWASP ' +
  'minimum configuration and is re-evaluated before each peak season.';

const RATE_LIMIT_CONTENT =
  'We rate-limit authentication endpoints per IP and per account to slow down ' +
  'credential stuffing without blocking normal shared-office traffic. Repeated ' +
  'failures back off exponentially and emit structured audit events.';

export const QUALITY_CORPUS: DecisionRow[] = [
  // ── Clean canonical rows (the precision target set) ─────────────────
  row(1, 'Use Redis for session cache', REDIS_CONTENT, 'tech_choice', {
    tags: '["caching","sessions"]',
    valid_from: isoDaysAgo(90),
    created_at: isoDaysAgo(90),
    file_path: 'src/session/cache.ts',
  }),
  // 2-4: duplicates + contradictory alternative for the Redis cluster.
  row(
    2,
    'Use Redis for the session cache layer',
    `${REDIS_CONTENT} TTL expiry keeps sessions bounded.`,
    'tech_choice',
    {
      tags: '["caching"]',
      source: 'mined',
      confidence: 0.82,
      valid_from: isoDaysAgo(30),
      created_at: isoDaysAgo(30),
      file_path: 'src/session/cache.ts',
    },
  ),
  row(
    3,
    'Adopt Redis for session cache',
    `${REDIS_CONTENT} This avoids per-request database reads.`,
    'tech_choice',
    {
      tags: '["sessions"]',
      source: 'auto',
      confidence: 0.76,
      valid_from: isoDaysAgo(20),
      created_at: isoDaysAgo(20),
      file_path: 'src/session/cache.ts',
    },
  ),
  row(
    4,
    'Use Memcached for session cache',
    'We picked Memcached for session cache because it is simpler to operate than Redis in our setup. Session data is ephemeral and losing it on restart is acceptable for the login flow.',
    'tech_choice',
    {
      tags: '["caching"]',
      source: 'mined',
      confidence: 0.58,
      valid_from: isoDaysAgo(10),
      created_at: isoDaysAgo(10),
    },
  ),
  // 5-7: stale/noisy rows.
  row(
    5,
    'Use file-based sessions for persistence',
    'We stored login sessions in files under the shared volume before the cache tier existed. This approach does not scale across multiple application nodes and is kept only as historical context.',
    'tech_choice',
    {
      tags: '["sessions"]',
      source: 'mined',
      confidence: 0.3,
      valid_from: isoDaysAgo(200),
      created_at: isoDaysAgo(200),
    },
  ),
  row(6, 'investigation', 'short', 'discovery', {
    source: 'mined',
    confidence: 0.8,
    valid_from: isoDaysAgo(5),
    created_at: isoDaysAgo(5),
  }),
  row(
    7,
    'Use in-memory session store (legacy)',
    'We used an in-memory session store before the Redis migration and retired it when sessions needed to survive deployments. Kept here only to explain the original design.',
    'architecture_decision',
    {
      valid_from: isoDaysAgo(400),
      created_at: isoDaysAgo(400),
      valid_until: isoDaysAgo(30),
    },
  ),
  row(8, 'Use PostgreSQL for JSONB support', POSTGRES_CONTENT, 'tech_choice', {
    tags: '["database","jsonb"]',
    valid_from: isoDaysAgo(100),
    created_at: isoDaysAgo(100),
    file_path: 'src/db/pool.ts',
  }),
  // 9-10: contradiction + near-duplicate for the PostgreSQL cluster.
  row(
    9,
    'Use MySQL for JSONB support',
    'We chose MySQL because the team already operates it and its JSON column type is adequate for our profile payloads. This keeps the operational surface smaller than adding PostgreSQL.',
    'tech_choice',
    {
      tags: '["database"]',
      source: 'mined',
      confidence: 0.55,
      valid_from: isoDaysAgo(15),
      created_at: isoDaysAgo(15),
    },
  ),
  row(
    10,
    'Use PostgreSQL over MySQL for JSONB support',
    `${POSTGRES_CONTENT} JSONB indexing is the deciding factor over MySQL.`,
    'tech_choice',
    {
      tags: '["database","jsonb"]',
      source: 'mined',
      confidence: 0.8,
      valid_from: isoDaysAgo(25),
      created_at: isoDaysAgo(25),
      file_path: 'src/db/pool.ts',
    },
  ),
  row(11, 'Switch from REST to GraphQL', GRAPHQL_CONTENT, 'architecture_decision', {
    tags: '["api"]',
    valid_from: isoDaysAgo(110),
    created_at: isoDaysAgo(110),
    file_path: 'src/api/schema.ts',
  }),
  row(
    12,
    'Drop the GraphQL gateway in favour of REST',
    'We removed the GraphQL gateway and returned to REST endpoints because the gateway added an extra network hop and complicated caching for the small mobile client.',
    'architecture_decision',
    {
      tags: '["api"]',
      source: 'mined',
      confidence: 0.84,
      valid_from: isoDaysAgo(12),
      created_at: isoDaysAgo(12),
    },
  ),
  row(13, 'Adopt structured JSON logging', LOGGING_CONTENT, 'convention', {
    tags: '["observability"]',
    valid_from: isoDaysAgo(80),
    created_at: isoDaysAgo(80),
    file_path: 'src/logging/logger.ts',
  }),
  row(
    14,
    'Avoid structured JSON logging',
    'We avoid structured JSON logs because plain text lines are easier to read during local debugging. Production continues to use the existing plain-text transport.',
    'convention',
    {
      tags: '["observability"]',
      source: 'mined',
      confidence: 0.8,
      valid_from: isoDaysAgo(11),
      created_at: isoDaysAgo(11),
    },
  ),
  row(15, 'Use UUIDv7 for primary keys', UUID_CONTENT, 'tech_choice', {
    tags: '["data"]',
    valid_from: isoDaysAgo(70),
    created_at: isoDaysAgo(70),
    file_path: 'src/db/ids.ts',
  }),
  row(
    16,
    'Use UUIDv4 for primary keys',
    'We generate UUIDv4 primary keys because every language runtime supports them without extra libraries. Random distribution is acceptable at our current write volume.',
    'tech_choice',
    {
      tags: '["data"]',
      source: 'mined',
      confidence: 0.7,
      valid_from: isoDaysAgo(9),
      created_at: isoDaysAgo(9),
    },
  ),
  row(17, 'Pin Node.js to the 20 LTS line', NODE_CONTENT, 'tech_choice', {
    tags: '["runtime","build"]',
    valid_from: isoDaysAgo(60),
    created_at: isoDaysAgo(60),
  }),
  row(18, 'Use Clerk for auth', CLERK_CONTENT, 'tech_choice', {
    tags: '["auth"]',
    valid_from: isoDaysAgo(85),
    created_at: isoDaysAgo(85),
    file_path: 'src/auth/provider.ts',
    symbol_id: 'src/auth/provider.ts::AuthProvider#class',
  }),
  row(
    19,
    'Use Auth0 for auth',
    'We use Auth0 for authentication because the enterprise SSO connections are pre-built and the migration path from the legacy tenant is documented. It covers authentication only, not billing.',
    'tech_choice',
    {
      tags: '["auth"]',
      source: 'mined',
      confidence: 0.66,
      valid_from: isoDaysAgo(8),
      created_at: isoDaysAgo(8),
    },
  ),
  row(20, 'Tune argon2 cost parameters for login latency', ARGON_CONTENT, 'tradeoff', {
    tags: '["auth","performance"]',
    valid_from: isoDaysAgo(40),
    created_at: isoDaysAgo(40),
  }),
  row(21, 'Rate-limit auth endpoints', RATE_LIMIT_CONTENT, 'architecture_decision', {
    tags: '["auth","security"]',
    valid_from: isoDaysAgo(35),
    created_at: isoDaysAgo(35),
  }),
];

/** Ground-truth clean canonical ids (everything else is duplicate/stale/contradicted). */
export const QUALITY_CLEAN_IDS = [1, 8, 11, 13, 15, 17, 18, 20, 21] as const;

/** Duplicate rows that should collapse into their canonical row. */
export const QUALITY_DUPLICATE_IDS = [2, 3, 10] as const;

/** Stale/noisy rows that should be withheld from curated context. */
export const QUALITY_STALE_IDS = [5, 6, 7] as const;

/** Contradiction loser ids resolved against the canonical winner. */
export const QUALITY_CONTRADICTION_LOSER_IDS = [4, 9, 12, 14, 16, 19] as const;

/** Labelled contradiction pairs (including pairs against duplicate phrasings). */
export const QUALITY_CONTRADICTION_PAIRS: Array<[number, number]> = [
  [1, 4],
  [2, 4],
  [3, 4],
  [8, 9],
  [9, 10],
  [11, 12],
  [13, 14],
  [15, 16],
  [18, 19],
];

export interface QualityRelevanceQuery {
  query: string;
  relevant: number;
}

/** One labelled relevance query per clean canonical decision. */
export const QUALITY_RELEVANCE_QUERIES: QualityRelevanceQuery[] = [
  { query: 'redis session cache', relevant: 1 },
  { query: 'postgres jsonb database', relevant: 8 },
  { query: 'graphql rest api', relevant: 11 },
  { query: 'structured json logging', relevant: 13 },
  { query: 'uuid primary keys', relevant: 15 },
  { query: 'node lts runtime', relevant: 17 },
  { query: 'clerk authentication auth', relevant: 18 },
  { query: 'argon2 login latency', relevant: 20 },
  { query: 'rate limit auth endpoints', relevant: 21 },
];
