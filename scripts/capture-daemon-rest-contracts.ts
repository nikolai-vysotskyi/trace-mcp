/**
 * Capture the REST contract of the TypeScript `serve-http` daemon as
 * deterministic golden fixtures under `rust/fixtures/contracts/daemon_rest/`.
 *
 * The TS daemon is the behavioral reference for the Rust HTTP daemon. This
 * script boots the built TS CLI (`dist/cli.js serve-http`) on an isolated
 * temp HOME + data dir with copies of `rust/fixtures/daemon/{repo,second}`,
 * seeds deterministic state (decisions, corpora, activity, chat session),
 * calls every REST route with canonical queries, normalizes volatile fields
 * and writes the normalized responses to `daemon_rest/<family>.json` plus a
 * `manifest.json` with the replay order, normalization rules and seed data.
 *
 * Run from the repository root:
 *
 *   pnpm build
 *   pnpm exec tsx scripts/capture-daemon-rest-contracts.ts
 *   pnpm exec biome format --write rust/fixtures/contracts/daemon_rest
 *
 * Options: --out <dir> (default rust/fixtures/contracts/daemon_rest; must be
 * inside that directory, under the OS temp dir, a not-yet-existing path, or a
 * previous capture directory carrying its `manifest.json` sentinel — other
 * existing directories are refused before any capture or deletion),
 *          --cli <path> (default dist/cli.js), --keep (keep temp dir).
 *
 * The capture is deterministic: running it twice on the same machine yields
 * byte-identical raw output (no timestamps, temp paths, pids, sizes or random
 * ids survive normalization); the committed goldens are Biome-formatted
 * afterwards so `biome ci` stays green.
 */

import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import Database from 'better-sqlite3';

// ---------------------------------------------------------------------------
// Constants / CLI args
// ---------------------------------------------------------------------------

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(SCRIPT_DIR, '..');
const FIXTURE_REPO = path.join(REPO_ROOT, 'rust/fixtures/daemon/repo');
const FIXTURE_SECOND = path.join(REPO_ROOT, 'rust/fixtures/daemon/second');
const DEFAULT_OUT = path.join(REPO_ROOT, 'rust/fixtures/contracts/daemon_rest');

const SCHEMA = 'trace-mcp.daemon-rest-goldens.v1';
const NORMALIZE_SCHEMA = 'trace-mcp.daemon-rest-normalization.v1';

/** Fixed wall-clock anchors used for seeded rows and window queries. */
const FIXED_ISO = '2026-01-01T00:00:00.000Z';
const FIXED_TS = Date.parse(FIXED_ISO);
const FIXED_ISO_LATER = '2026-01-02T00:00:00.000Z';
const SEEDED_SESSION_ID = '11111111-1111-4111-8111-111111111111';
const SEEDED_MESSAGE_USER_ID = '11111111-1111-4111-8111-111111111121';
const SEEDED_MESSAGE_ASSISTANT_ID = '11111111-1111-4111-8111-111111111122';
const JOURNAL_STATS_WINDOW_MS = 600_000;
const INVALIDATE_UNTIL_MS = Date.parse('2026-01-03T00:00:00.000Z');
/** Offsets before replay time for the live `/api/projects/journal` seed rows. */
const RECENT_ACTIVITY_OFFSETS_MS = [180_000, 120_000, 60_000];

/**
 * Activity seed entries, all offsets before the capture anchor minute
 * (`ctx.activityAnchorMs`). `/journal` reads the live 24h window and
 * `/journal/stats?before=<anchor>&window=600000` reads the fixed window, so
 * the same rows are in both and nothing is pruned by the 7-day retention.
 */
const ACTIVITY_SEED: Array<{
  offsetMs: number;
  tool: string;
  paramsSummary: string;
  resultCount: number;
  resultTokens: number;
  latencyMs: number;
  isError: boolean;
  sessionId: string;
}> = [
  {
    offsetMs: 540_000,
    tool: 'search',
    paramsSummary: 'query=greet file=src/app.ts',
    resultCount: 2,
    resultTokens: 40,
    latencyMs: 12,
    isError: false,
    sessionId: 'seeded-session-a',
  },
  {
    offsetMs: 420_000,
    tool: 'get_symbol',
    paramsSummary: 'symbol=Greeter',
    resultCount: 1,
    resultTokens: 50,
    latencyMs: 4,
    isError: false,
    sessionId: 'seeded-session-b',
  },
  {
    offsetMs: 300_000,
    tool: 'get_outline',
    paramsSummary: 'file=src/app.ts',
    resultCount: 4,
    resultTokens: 60,
    latencyMs: 9,
    isError: false,
    sessionId: 'seeded-session-a',
  },
  {
    offsetMs: 240_000,
    tool: 'find_usages',
    paramsSummary: 'symbol=formatGreeting',
    resultCount: 1,
    resultTokens: 70,
    latencyMs: 21,
    isError: true,
    sessionId: 'seeded-session-b',
  },
  {
    offsetMs: 180_000,
    tool: 'search',
    paramsSummary: 'query=formatGreeting',
    resultCount: 1,
    resultTokens: 80,
    latencyMs: 7,
    isError: false,
    sessionId: 'seeded-session-a',
  },
  {
    offsetMs: 60_000,
    tool: 'get_symbol',
    paramsSummary: 'symbol=run',
    resultCount: 1,
    resultTokens: 90,
    latencyMs: 15,
    isError: false,
    sessionId: 'seeded-session-b',
  },
  {
    offsetMs: 0,
    tool: 'search',
    paramsSummary: 'query=Greeter',
    resultCount: 2,
    resultTokens: 100,
    latencyMs: 30,
    isError: false,
    sessionId: 'seeded-session-a',
  },
];

// Request-side path tokens (substituted with the temp paths at capture/replay).
const TOK = {
  project: '{{PROJECT_ROOT}}',
  second: '{{SECOND_PROJECT_ROOT}}',
  home: '{{TRACE_MCP_HOME}}',
};

// Response-side normalized path tokens.
const NORM = {
  project: '<PROJECT_ROOT>',
  second: '<SECOND_PROJECT_ROOT>',
  home: '<TRACE_MCP_HOME>',
  captureHome: '<CAPTURE_HOME>',
  tempRoot: '<TEMP_ROOT>',
  timestamp: '<TIMESTAMP>',
  uuid: '<UUID>',
  pid: '<PID>',
  uptime: '<UPTIME>',
  number: '<NUMBER>',
  version: '<VERSION>',
};

interface CliArgs {
  out: string;
  cli: string;
  keep: boolean;
}

function parseArgs(argv: string[]): CliArgs {
  const args: CliArgs = {
    out: DEFAULT_OUT,
    cli: path.join(REPO_ROOT, 'dist/cli.js'),
    keep: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--out' && argv[i + 1]) args.out = path.resolve(argv[++i]);
    else if (a === '--cli' && argv[i + 1]) args.cli = path.resolve(argv[++i]);
    else if (a === '--keep') args.keep = true;
    else if (a === '--help' || a === '-h') {
      console.log(
        'usage: tsx scripts/capture-daemon-rest-contracts.ts [--out <dir>] [--cli <dist/cli.js>] [--keep]',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${a}`);
    }
  }
  return args;
}

// ---------------------------------------------------------------------------
// Normalization
// ---------------------------------------------------------------------------

/** Keys whose value is a wall-clock timestamp (ISO string or epoch ms). */
const TIMESTAMP_KEYS = new Set([
  'connectedAt',
  'lastSeen',
  'createdAt',
  'updatedAt',
  'created_at',
  'updated_at',
  'mined_at',
  'valid_from',
  'valid_until',
  'indexed_at',
  'lastIndexed',
  'last_indexed',
  'mtime',
  'mtimeMs',
  'session_mtime_ms',
  'recording_since',
  'computedAt',
  'computed_at',
  'generated_at',
  'generatedAt',
  'ts',
  'timestamp',
  'startedAt',
  'started_at',
  'completedAt',
  'completed_at',
  'finishedAt',
  'finished_at',
  'window_end',
  'lastSynced',
  'last_synced',
  'lastProgressEmittedAt',
  'lastProgressEmitted',
  'firstSeen',
  'first_seen',
  'last_msg_at',
  'lastActivityAt',
  'last_activity_at',
  // date-only report anchor (`savings.report.as_of`)
  'as_of',
  'asOf',
]);

/** Keys whose value is a volatile numeric measurement. */
const VOLATILE_NUMBER_KEYS = new Set([
  'pid',
  'uptime',
  'uptime_seconds',
  'duration_ms',
  'durationMs',
  'elapsed_ms',
  'elapsedMs',
  'freedBytes',
  'freed_bytes',
  'rss',
  'rssBytes',
  'rss_bytes',
  'rss_mb',
  'heapTotal',
  'heapUsed',
  'heapTotalBytes',
  'heapUsedBytes',
  'heap_total_bytes',
  'heap_used_bytes',
  'heapUsedMb',
  'heapTotalMb',
  'external',
  'externalBytes',
  'external_bytes',
  'arrayBuffers',
  'arrayBuffersBytes',
  'array_buffers_bytes',
  'rss_mb_peak',
  'approxBytes',
  'approx_bytes',
  'compactBytes',
  'compact_bytes',
  'dbBytes',
  'db_bytes',
  'dbSizeBytes',
  'db_size_bytes',
  'fileBytes',
  'file_bytes',
  'dbFileBytes',
  'db_file_bytes',
  'walBytes',
  'wal_bytes',
  'shmBytes',
  'shm_bytes',
  'totalBytes',
  'total_bytes',
  'size_bytes',
  'bytes',
  'memoryUsage',
  'native_rss',
  'nativeRss',
  'cpu_ms',
  'cpuMs',
  // daemon config endpoint reports the ephemeral listen port
  'port',
  // project full-stats / quality freshness metrics
  'age_ms',
  'ageMs',
  'indexer_throughput_files_per_sec',
  // debug memory cache bookkeeping
  'tree_cache_entries',
  'tree_cache_approx_bytes',
]);

const ISO_TS_RE = /\b\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?\b/g;
const UUID_RE = /\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/gi;

interface NormalizePaths {
  replacements: Array<{ from: string; to: string }>;
}

function buildNormalizePaths(ctx: CaptureContext): NormalizePaths {
  const variants = (dir: string): string[] => {
    const out = new Set<string>();
    if (!dir) return [];
    out.add(dir);
    try {
      out.add(fs.realpathSync(dir));
    } catch {
      /* dir may not exist yet */
    }
    return [...out];
  };
  const raw: Array<[string, string]> = [];
  for (const p of variants(ctx.secondDir)) raw.push([p, NORM.second]);
  for (const p of variants(ctx.repoDir)) raw.push([p, NORM.project]);
  for (const p of variants(ctx.dataDir)) raw.push([p, NORM.home]);
  for (const p of variants(ctx.homeDir)) raw.push([p, NORM.captureHome]);
  for (const p of variants(ctx.tempRoot)) raw.push([p, NORM.tempRoot]);

  const seen = new Set<string>();
  const replacements: Array<{ from: string; to: string }> = [];
  const ordered = raw.filter(([from]) => from.length > 1).sort((a, b) => b[0].length - a[0].length);
  for (const [from, to] of ordered) {
    if (seen.has(from)) continue;
    seen.add(from);
    replacements.push({ from, to });
    const encoded = encodeURIComponent(from);
    if (encoded !== from && !seen.has(encoded)) {
      seen.add(encoded);
      replacements.push({ from: encoded, to });
    }
  }
  return { replacements };
}

function normalizeString(input: string, paths: NormalizePaths): string {
  let out = input;
  for (const { from, to } of paths.replacements) {
    if (out.includes(from)) out = out.split(from).join(to);
  }
  out = out.replace(ISO_TS_RE, NORM.timestamp);
  out = out.replace(UUID_RE, NORM.uuid);
  return out;
}

function normalizeValue(
  value: unknown,
  paths: NormalizePaths,
  keyHint?: string,
  parentKey?: string,
): unknown {
  if (keyHint !== undefined) {
    // `/health` reports the running binary's version; goldens record it as a
    // token so a capture at any release stays version-independent.
    if (parentKey === undefined && keyHint === 'version' && typeof value === 'string') {
      return NORM.version;
    }
    if (TIMESTAMP_KEYS.has(keyHint) && (typeof value === 'string' || typeof value === 'number')) {
      if (value === null || value === '') return value;
      // `0` is the never-started sentinel in pipeline progress; keep it so the
      // golden distinguishes idle snapshots from real timestamps.
      if (value === 0 || value === '0') return value;
      return NORM.timestamp;
    }
    if (VOLATILE_NUMBER_KEYS.has(keyHint) && typeof value === 'number') {
      return NORM.number;
    }
    // V8 heap statistics under `heap` are live process measurements.
    if (parentKey === 'heap' && typeof value === 'number') {
      return NORM.number;
    }
  }
  if (value === null || value === undefined) return value;
  if (typeof value === 'string') return normalizeString(value, paths);
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) return value;
    if (Number.isInteger(value)) return value;
    // Quantize float noise (rates / ratios).
    return Math.round(value * 10_000) / 10_000;
  }
  if (typeof value === 'boolean') return value;
  if (Array.isArray(value)) {
    return value.map((item) => normalizeValue(item, paths));
  }
  if (typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      // Maps keyed by project paths (settings.projects) or timestamps need
      // the same normalization as values so goldens stay machine-independent.
      const normalizedKey = normalizeString(k, paths);
      out[normalizedKey] = normalizeValue(v, paths, k, keyHint);
    }
    return out;
  }
  return value;
}

// ---------------------------------------------------------------------------
// Temp workspace + seeding
// ---------------------------------------------------------------------------

interface CaptureContext {
  tempRoot: string;
  homeDir: string;
  dataDir: string;
  repoDir: string;
  secondDir: string;
  /** Fixed epoch-ms anchor for the journal/stats window seed rows. */
  activityAnchorMs: number;
  /** Wall clock used for the relative-now journal seed rows (for tokens). */
  seedRecentNowMs: number;
  /** Machine-independent seed SQL for each seeded SQLite database. */
  seedDatabases: Array<{ file: string; sql: string[] }>;
  /** Machine-independent seeded corpus files (relative path under data dir). */
  seedFiles: Array<{ path: string; content: string }>;
  paths: NormalizePaths;
}

/** Path tokens understood by the Rust differential harness for seed SQL/files. */
const SEED_TOKENS = {
  project: '{{PROJECT_ROOT}}',
  second: '{{SECOND_PROJECT_ROOT}}',
  dataDir: '{{TRACE_MCP_HOME}}',
  home: '{{CAPTURE_HOME}}',
  tempRoot: '{{TEMP_ROOT}}',
} as const;

function seedPathReplacements(ctx: CaptureContext): Array<{ from: string; to: string }> {
  const variants = (dir: string): string[] => {
    const out = new Set<string>();
    if (!dir) return [];
    out.add(dir);
    try {
      out.add(fs.realpathSync(dir));
    } catch {
      /* dir may not exist yet */
    }
    return [...out];
  };
  const raw: Array<[string, string]> = [];
  for (const p of variants(ctx.secondDir)) raw.push([p, SEED_TOKENS.second]);
  for (const p of variants(ctx.repoDir)) raw.push([p, SEED_TOKENS.project]);
  for (const p of variants(ctx.dataDir)) raw.push([p, SEED_TOKENS.dataDir]);
  for (const p of variants(ctx.homeDir)) raw.push([p, SEED_TOKENS.home]);
  for (const p of variants(ctx.tempRoot)) raw.push([p, SEED_TOKENS.tempRoot]);
  const seen = new Set<string>();
  const out: Array<{ from: string; to: string }> = [];
  for (const [from, to] of raw
    .filter(([from]) => from.length > 1)
    .sort((a, b) => b[0].length - a[0].length)) {
    if (seen.has(from)) continue;
    seen.add(from);
    out.push({ from, to });
  }
  return out;
}

function tokenizeSeedText(text: string, ctx: CaptureContext, replaceRelativeNow: boolean): string {
  let out = text;
  for (const { from, to } of seedPathReplacements(ctx)) {
    if (out.includes(from)) out = out.split(from).join(to);
  }
  if (replaceRelativeNow && ctx.seedRecentNowMs > 0) {
    for (const offset of RECENT_ACTIVITY_OFFSETS_MS) {
      const literal = String(ctx.seedRecentNowMs - offset);
      out = out.split(literal).join(`{{NOW_MS_MINUS_${offset}}}`);
    }
  }
  return out;
}

function sqlLiteral(value: unknown): string {
  if (value === null || value === undefined) return 'NULL';
  if (typeof value === 'number') return Number.isFinite(value) ? String(value) : 'NULL';
  if (typeof value === 'bigint') return value.toString();
  if (Buffer.isBuffer(value)) return `X'${value.toString('hex')}'`;
  if (typeof value === 'boolean') return value ? '1' : '0';
  return `'${String(value).replace(/'/g, "''")}'`;
}

/** Dump schema + rows as deterministic SQL statements (FTS shadows rebuilt by triggers). */
function dumpDatabaseSql(dbPath: string): string[] {
  const db = new Database(dbPath, { readonly: true });
  try {
    const statements: string[] = [];
    const virtualNames = (
      db
        .prepare(
          "SELECT name FROM sqlite_master WHERE type='table' AND upper(sql) LIKE 'CREATE VIRTUAL TABLE%'",
        )
        .all() as Array<{ name: string }>
    ).map((row) => row.name);
    const isShadow = (name: string): boolean =>
      virtualNames.some((vf) => name !== vf && name.startsWith(`${vf}_`));
    const isVirtualOrShadow = (name: string): boolean =>
      virtualNames.includes(name) || isShadow(name);
    const schemaRows = db
      .prepare(
        "SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid",
      )
      .all() as Array<{ name: string; sql: string }>;
    for (const row of schemaRows) {
      // FTS shadow tables are auto-created by their CREATE VIRTUAL TABLE
      // statement; emitting their DDL again makes replay fail.
      if (isShadow(row.name)) continue;
      const sql = row.sql.trim();
      statements.push(sql.endsWith(';') ? sql : `${sql};`);
    }
    const tables = db
      .prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY rowid",
      )
      .all() as Array<{ name: string }>;
    for (const { name } of tables) {
      if (isVirtualOrShadow(name)) continue;
      const quotedTable = `"${name.replace(/"/g, '""')}"`;
      const rows = db.prepare(`SELECT * FROM ${quotedTable}`).all() as Array<
        Record<string, unknown>
      >;
      for (const row of rows) {
        const columns = Object.keys(row);
        const quotedCols = columns.map((c) => `"${c.replace(/"/g, '""')}"`).join(', ');
        const values = columns.map((c) => sqlLiteral(row[c])).join(', ');
        statements.push(`INSERT INTO ${quotedTable} (${quotedCols}) VALUES (${values});`);
      }
    }
    return statements;
  } finally {
    db.close();
  }
}

function copyDir(src: string, dst: string): void {
  fs.cpSync(src, dst, { recursive: true, dereference: true });
}

function setupWorkspace(): CaptureContext {
  const realTmp = fs.realpathSync(os.tmpdir());
  const tempRoot = fs.mkdtempSync(path.join(realTmp, 'trace-rest-capture-'));
  const homeDir = path.join(tempRoot, 'home');
  const dataDir = path.join(tempRoot, 'data');
  const repoDir = path.join(tempRoot, 'repo');
  const secondDir = path.join(tempRoot, 'second');
  fs.mkdirSync(homeDir, { recursive: true });
  fs.mkdirSync(dataDir, { recursive: true });
  copyDir(FIXTURE_REPO, repoDir);
  copyDir(FIXTURE_SECOND, secondDir);
  return {
    tempRoot,
    homeDir,
    dataDir,
    repoDir,
    secondDir,
    activityAnchorMs: FIXED_TS,
    seedRecentNowMs: 0,
    seedDatabases: [],
    seedFiles: [],
    paths: { replacements: [] },
  };
}

/** Seed decisions.db, corpora/, activity.db and chat.db before daemon boot. */
async function seedState(ctx: CaptureContext): Promise<void> {
  // Module-level constants in src/global.ts / shared/paths.ts read env at
  // import time, so pin the isolated dirs before dynamically importing them.
  process.env.HOME = ctx.homeDir;
  process.env.TRACE_MCP_DATA_DIR = ctx.dataDir;
  delete process.env.TRACE_MCP_HOME;
  delete process.env.TRACE_HOME;

  const global = await import('../src/global.js');
  if (path.resolve(global.TRACE_MCP_HOME) !== path.resolve(ctx.dataDir)) {
    throw new Error(`TRACE_MCP_HOME resolved to ${global.TRACE_MCP_HOME}, expected ${ctx.dataDir}`);
  }
  global.ensureGlobalDirs();

  // ── decisions.db (DecisionStore owns the schema) ─────────────────────────
  const { DecisionStore } = await import('../src/memory/decision-store.js');
  const decisionsPath = path.join(ctx.dataDir, 'decisions.db');
  const store = new DecisionStore(decisionsPath);
  try {
    const first = store.addDecision({
      project_root: ctx.repoDir,
      title: 'Use SQLite WAL for daemon state',
      content:
        'The daemon keeps one SQLite database per project in WAL mode so readers never block indexing writes.',
      type: 'architecture_decision',
      tags: ['storage', 'sqlite'],
      file_path: 'src/app.ts',
      source: 'manual',
      git_branch: null,
      valid_from: FIXED_ISO,
    });
    const second = store.addDecision({
      project_root: ctx.repoDir,
      title: 'Prefer explicit return types',
      content: 'Exported functions in the fixture project declare explicit return types.',
      type: 'convention',
      tags: ['style'],
      source: 'manual',
      git_branch: null,
      review_status: 'pending',
      valid_from: FIXED_ISO_LATER,
    });
    if (first.id !== 1 || second.id !== 2) {
      throw new Error(`Unexpected seeded decision ids: ${first.id}, ${second.id}`);
    }
  } finally {
    store.close();
  }
  {
    // Pin write timestamps so the dumped seed SQL is byte-deterministic.
    const db = new Database(decisionsPath);
    try {
      db.prepare('UPDATE decisions SET created_at = ?, updated_at = ? WHERE id IN (1, 2)').run(
        FIXED_ISO,
        FIXED_TS,
      );
    } finally {
      db.close();
    }
  }

  // ── corpora/ (manifest + pack body read by /api/projects/corpora) ────────
  const corporaDir = path.join(ctx.dataDir, 'corpora');
  fs.mkdirSync(corporaDir, { recursive: true });
  const writeCorpus = (name: string, description: string, packBody: string): void => {
    const manifest = {
      name,
      projectRoot: ctx.repoDir,
      scope: 'project',
      tokenBudget: 2000,
      symbolCount: 4,
      fileCount: 1,
      estimatedTokens: Math.ceil(packBody.length / 4),
      packStrategy: 'compact',
      createdAt: FIXED_ISO,
      updatedAt: FIXED_ISO,
      description,
    };
    fs.writeFileSync(
      path.join(corporaDir, `${name}.json`),
      `${JSON.stringify(manifest, null, 2)}\n`,
    );
    fs.writeFileSync(path.join(corporaDir, `${name}.pack.md`), packBody);
  };
  writeCorpus(
    'demo',
    'Greeter fixture corpus',
    '# Project\n\nGreeter formats greetings in src/app.ts.\n\n## Functions\n\nformatGreeting accepts a name and returns a greeting.\n\n## Runtime\n\nrun creates Greeter and calls greet.\n',
  );
  writeCorpus(
    'scratch',
    'Corpus deleted by the DELETE route capture',
    '# Scratch\n\nTemporary corpus used to capture DELETE /api/projects/corpora/:name.\n',
  );
  ctx.seedFiles = ['demo', 'scratch'].flatMap((name) =>
    ['.json', '.pack.md'].map((suffix) => {
      const rel = `corpora/${name}${suffix}`;
      const content = fs.readFileSync(path.join(ctx.dataDir, rel), 'utf8');
      return { path: rel, content: tokenizeSeedText(content, ctx, false) };
    }),
  );

  // ── activity.db (durable journal read by /api/projects/journal*) ─────────
  // ActivityStore's constructor owns the schema; rows are inserted directly
  // so the fixed-window seeds are not pruned by the 7-day retention sweep
  // (which would make the fixture depend on the capture date).
  const { ActivityStore } = await import('../src/session/activity-store.js');
  const activity = new ActivityStore();
  activity.close();
  const activityDb = new Database(path.join(ctx.dataDir, 'activity.db'));
  try {
    activityDb.pragma('journal_mode = WAL');
    const insert = activityDb.prepare(
      `INSERT INTO journal_entries
        (ts, project, session_id, tool, params_summary, result_count, result_tokens, latency_ms, is_error)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
    );
    const insertFixed = activityDb.transaction(() => {
      for (const entry of ACTIVITY_SEED) {
        insert.run(
          ctx.activityAnchorMs - entry.offsetMs,
          ctx.repoDir,
          entry.sessionId,
          entry.tool,
          entry.paramsSummary,
          entry.resultCount,
          entry.resultTokens,
          entry.latencyMs,
          entry.isError ? 1 : 0,
        );
      }
    });
    insertFixed();
    // Live 24h /journal snapshot: timestamps are relative to capture time so
    // the daemon's `now - 24h .. now` read includes them; their numeric ts is
    // normalized to <TIMESTAMP> in the golden.
    const recentNow = Date.now();
    ctx.seedRecentNowMs = recentNow;
    RECENT_ACTIVITY_OFFSETS_MS.forEach((offset, index) => {
      insert.run(
        recentNow - offset,
        ctx.repoDir,
        'seeded-recent-session',
        index === RECENT_ACTIVITY_OFFSETS_MS.length - 1 ? 'find_usages' : 'search',
        `query=greet file=src/app.ts#recent-${index}`,
        2,
        80,
        8 + index,
        0,
      );
    });
    activityDb
      .prepare('INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)')
      .run('recording_since', String(ctx.activityAnchorMs));
  } finally {
    activityDb.close();
  }

  // ── chat.db (ask sessions seeded with a known id) ────────────────────────
  const chatDb = new Database(path.join(ctx.dataDir, 'chat.db'));
  try {
    chatDb.pragma('journal_mode = WAL');
    chatDb.pragma('foreign_keys = ON');
    chatDb.exec(`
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
    `);
    chatDb
      .prepare(
        'INSERT INTO chat_sessions (id, project_root, title, created_at, last_msg_at) VALUES (?, ?, ?, ?, ?)',
      )
      .run(SEEDED_SESSION_ID, ctx.repoDir, 'Seeded chat session', FIXED_TS, FIXED_TS + 60_000);
    const insertMsg = chatDb.prepare(
      'INSERT INTO chat_messages (id, session_id, role, content, context_envelope, created_at) VALUES (?, ?, ?, ?, ?, ?)',
    );
    insertMsg.run(
      SEEDED_MESSAGE_USER_ID,
      SEEDED_SESSION_ID,
      'user',
      'Where is the greeting formatted?',
      null,
      FIXED_TS + 1_000,
    );
    insertMsg.run(
      SEEDED_MESSAGE_ASSISTANT_ID,
      SEEDED_SESSION_ID,
      'assistant',
      'In src/app.ts formatGreeting builds the greeting string.',
      null,
      FIXED_TS + 2_000,
    );
  } finally {
    chatDb.close();
  }

  // ── Machine-independent seed SQL for the differential harness ────────────
  ctx.seedDatabases = ['decisions.db', 'activity.db', 'chat.db'].map((file) => ({
    file,
    sql: dumpDatabaseSql(path.join(ctx.dataDir, file)).map((statement) =>
      tokenizeSeedText(statement, ctx, true),
    ),
  }));
}

// ---------------------------------------------------------------------------
// Daemon process
// ---------------------------------------------------------------------------

async function findFreePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const addr = server.address();
      if (!addr || typeof addr === 'string') {
        server.close();
        reject(new Error('could not allocate a port'));
        return;
      }
      const port = addr.port;
      server.close(() => resolve(port));
    });
  });
}

interface SpawnedDaemon {
  child: ChildProcess;
  port: number;
  baseUrl: string;
  stderr: () => string;
}

async function startDaemon(ctx: CaptureContext, cliPath: string): Promise<SpawnedDaemon> {
  if (!fs.existsSync(cliPath)) {
    throw new Error(`TS CLI not found at ${cliPath} — run \`pnpm build\` first`);
  }
  const port = await findFreePort();
  const env: NodeJS.ProcessEnv = { ...process.env };
  delete env.TRACE_MCP_HOME;
  delete env.TRACE_HOME;
  delete env.TRACE_MCP_PRESET;
  delete env.TRACE_MCP_ALLOW_TEST_ROOTS;
  delete env.TRACE_MCP_PROFILE_PLUGINS;
  Object.assign(env, {
    HOME: ctx.homeDir,
    TRACE_MCP_DATA_DIR: ctx.dataDir,
    // Isolated fixture workspace under the OS temp tree: opt into the
    // test-root policy so the temp project root may register.
    TRACE_MCP_ALLOW_TEST_ROOTS: '1',
    TRACE_MCP_ALLOW_EPHEMERAL_DAEMON: '1',
    TRACE_MCP_NO_AUTO_UPDATE: '1',
    NO_COLOR: '1',
  });
  const child = spawn(
    process.execPath,
    [cliPath, 'serve-http', '-p', String(port), '--host', '127.0.0.1'],
    {
      cwd: ctx.repoDir,
      env,
      stdio: ['ignore', 'ignore', 'pipe'],
    },
  );
  let stderrBuf = '';
  child.stderr?.on('data', (chunk: Buffer) => {
    stderrBuf += chunk.toString();
    if (stderrBuf.length > 64_000) stderrBuf = stderrBuf.slice(-32_000);
  });
  const daemon: SpawnedDaemon = {
    child,
    port,
    baseUrl: `http://127.0.0.1:${port}`,
    stderr: () => stderrBuf,
  };

  const deadline = Date.now() + 90_000;
  let lastError = 'not started';
  while (Date.now() < deadline) {
    if (child.exitCode !== null) {
      throw new Error(`TS daemon exited early (code ${child.exitCode}):\n${stderrBuf}`);
    }
    try {
      const res = await fetch(`${daemon.baseUrl}/health`);
      if (res.ok) {
        const health = (await res.json()) as {
          status?: string;
          projects?: Array<{ root: string; status: string }>;
        };
        const repo = health.projects?.find(
          (p) => path.resolve(p.root) === path.resolve(ctx.repoDir),
        );
        if (health.status === 'ok' && repo && repo.status === 'ready') {
          return daemon;
        }
        lastError = `status=${health.status} project=${repo?.status ?? 'missing'}`;
      } else {
        lastError = `health HTTP ${res.status}`;
      }
    } catch (err) {
      lastError = (err as Error).message;
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  child.kill('SIGKILL');
  throw new Error(`TS daemon did not become ready (${lastError}):\n${stderrBuf}`);
}

async function stopDaemon(daemon: SpawnedDaemon): Promise<void> {
  if (daemon.child.exitCode !== null) return;
  await new Promise<void>((resolve) => {
    const timer = setTimeout(() => {
      daemon.child.kill('SIGKILL');
      resolve();
    }, 8_000);
    daemon.child.once('exit', () => {
      clearTimeout(timer);
      resolve();
    });
    daemon.child.kill('SIGTERM');
  });
}

// ---------------------------------------------------------------------------
// Canonical request specification
// ---------------------------------------------------------------------------

type CaptureMode = 'json' | 'text' | 'sse' | 'none';

interface RequestSpec {
  id: string;
  family: string;
  route: string;
  method: string;
  path: string;
  query?: Record<string, string | number>;
  body?: unknown;
  headers?: Record<string, string>;
  mode?: CaptureMode;
  /** After capturing this request, wait until this project reports ready. */
  waitProjectReady?: string;
  /** Optional human note explaining why a request is a validation probe. */
  note?: string;
}

function substituteTokens(value: string, ctx: CaptureContext): string {
  return value
    .split(TOK.project)
    .join(ctx.repoDir)
    .split(TOK.second)
    .join(ctx.secondDir)
    .split(TOK.home)
    .join(ctx.dataDir);
}

function substituteDeep<T>(value: T, ctx: CaptureContext): T {
  if (typeof value === 'string') return substituteTokens(value, ctx) as unknown as T;
  if (Array.isArray(value)) return value.map((v) => substituteDeep(v, ctx)) as unknown as T;
  if (value && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      out[k] = substituteDeep(v, ctx);
    }
    return out as T;
  }
  return value;
}

/** Build the full canonical request list. Order = replay order. */
function buildRequests(firstSymbolId: number | null, activityAnchorMs: number): RequestSpec[] {
  const P = TOK.project;
  const S = TOK.second;
  const reindexFileProject = P;
  return [
    // ── transport / core ────────────────────────────────────────────────
    {
      id: 'core.options.preflight',
      family: 'core',
      route: 'OPTIONS *',
      method: 'OPTIONS',
      path: '/api/projects',
      headers: { Origin: 'trace-app://app', 'Access-Control-Request-Method': 'GET' },
      mode: 'none',
    },
    { id: 'core.health', family: 'core', route: 'GET /health', method: 'GET', path: '/health' },
    {
      id: 'core.projects.list.initial',
      family: 'core',
      route: 'GET /api/projects',
      method: 'GET',
      path: '/api/projects',
    },
    {
      id: 'core.mcp.get.probe',
      family: 'core',
      route: 'GET /mcp',
      method: 'GET',
      path: '/mcp',
      note: 'Probe without a session id: protocol error shape; full MCP parity is covered by golden wire replay.',
    },
    {
      id: 'core.mcp.post.probe',
      family: 'core',
      route: 'POST /mcp',
      method: 'POST',
      path: '/mcp',
      headers: { 'Content-Type': 'application/json' },
      body: {},
      note: 'Probe with a non-initialize body: protocol error shape.',
    },
    {
      id: 'core.mcp.delete.probe',
      family: 'core',
      route: 'DELETE /mcp',
      method: 'DELETE',
      path: '/mcp',
      note: 'Probe without a session id: protocol error shape.',
    },
    {
      id: 'core.events.initial_snapshot',
      family: 'core',
      route: 'GET /api/events',
      method: 'GET',
      path: '/api/events',
      mode: 'sse',
      note: 'Captures the initial project_status snapshot events only; the stream stays open.',
    },

    // ── settings ────────────────────────────────────────────────────────
    {
      id: 'config.settings.get',
      family: 'config',
      route: 'GET /api/settings',
      method: 'GET',
      path: '/api/settings',
    },

    // ── stats / savings / debug / ai activity / dashboard reads ─────────
    {
      id: 'stats.reindex.summary',
      family: 'stats',
      route: 'GET /api/stats',
      method: 'GET',
      path: '/api/stats',
    },
    {
      id: 'savings.report',
      family: 'savings',
      route: 'GET /api/savings',
      method: 'GET',
      path: '/api/savings',
    },
    {
      id: 'debug.memory',
      family: 'debug',
      route: 'GET /debug/memory',
      method: 'GET',
      path: '/debug/memory',
    },
    {
      id: 'ai-activity.recent',
      family: 'ai-activity',
      route: 'GET /api/ai/activity',
      method: 'GET',
      path: '/api/ai/activity',
      query: { limit: 50 },
    },
    {
      id: 'dashboard.projects.read',
      family: 'dashboard',
      route: 'GET /api/dashboard/projects',
      method: 'GET',
      path: '/api/dashboard/projects',
    },
    {
      id: 'core.clients.list.empty',
      family: 'core',
      route: 'GET /api/clients',
      method: 'GET',
      path: '/api/clients',
    },

    // ── project analysis: symbols / graph ───────────────────────────────
    {
      id: 'symbols.list.default',
      family: 'symbols',
      route: 'GET /api/projects/symbols',
      method: 'GET',
      path: '/api/projects/symbols',
      query: { project: P, limit: 200 },
    },
    {
      id: 'symbols.list.search',
      family: 'symbols',
      route: 'GET /api/projects/symbols',
      method: 'GET',
      path: '/api/projects/symbols',
      query: { project: P, q: 'greet', limit: 50 },
    },
    ...(firstSymbolId === null
      ? []
      : [
          {
            id: 'symbols.edges.first',
            family: 'symbols',
            route: 'GET /api/projects/symbol/edges',
            method: 'GET',
            path: '/api/projects/symbol/edges',
            query: { project: P, id: firstSymbolId },
          } satisfies RequestSpec,
        ]),
    {
      id: 'graph.default',
      family: 'graph',
      route: 'GET /api/projects/graph',
      method: 'GET',
      path: '/api/projects/graph',
      query: {
        project: P,
        scope: 'src',
        depth: 2,
        granularity: 'file',
        layout: 'force',
        hideIsolated: 'false',
      },
      note: 'scope=src keeps the request on the single-project graph path; hideIsolated=false keeps the fixture file node (its symbols only call each other, so the file graph has no edges).',
    },
    {
      id: 'graph.project_merged',
      family: 'graph',
      route: 'GET /api/projects/graph',
      method: 'GET',
      path: '/api/projects/graph',
      query: {
        project: P,
        scope: 'project',
        depth: 2,
        granularity: 'file',
        layout: 'force',
        hideIsolated: 'false',
      },
    },
    {
      id: 'graph.html.dark',
      family: 'graph',
      route: 'GET /api/projects/graph/html',
      method: 'GET',
      path: '/api/projects/graph/html',
      query: { project: P, scope: 'src', hideIsolated: 'false', theme: 'dark' },
      mode: 'text',
    },
    {
      id: 'graph.stats',
      family: 'graph',
      route: 'GET /api/projects/graph-stats',
      method: 'GET',
      path: '/api/projects/graph-stats',
      query: { project: P },
    },

    // ── project stats / quality / smells / security / coverage / files ──
    {
      id: 'project-stats.summary',
      family: 'project-stats',
      route: 'GET /api/projects/stats',
      method: 'GET',
      path: '/api/projects/stats',
      query: { project: P },
    },
    {
      id: 'project-stats.full',
      family: 'project-stats',
      route: 'GET /api/projects/full-stats',
      method: 'GET',
      path: '/api/projects/full-stats',
      query: { project: P },
    },
    {
      id: 'quality.overview',
      family: 'quality',
      route: 'GET /api/projects/quality',
      method: 'GET',
      path: '/api/projects/quality',
      query: { project: P },
    },
    {
      id: 'smells.list',
      family: 'smells',
      route: 'GET /api/projects/smells',
      method: 'GET',
      path: '/api/projects/smells',
      query: { project: P, limit: 50 },
    },
    {
      id: 'security.scan',
      family: 'security',
      route: 'GET /api/projects/security',
      method: 'GET',
      path: '/api/projects/security',
      query: { project: P, limit: 20 },
    },
    {
      id: 'coverage.gaps',
      family: 'coverage',
      route: 'GET /api/projects/coverage',
      method: 'GET',
      path: '/api/projects/coverage',
      query: { project: P, limit: 50 },
    },
    {
      id: 'files.list.by_symbols',
      family: 'files',
      route: 'GET /api/projects/files',
      method: 'GET',
      path: '/api/projects/files',
      query: { project: P, sort: 'symbols', limit: 30 },
    },

    // ── worktree ────────────────────────────────────────────────────────
    {
      id: 'worktree.delta.main_checkout',
      family: 'worktree',
      route: 'GET /api/projects/worktree',
      method: 'GET',
      path: '/api/projects/worktree',
      query: { project: P },
    },
    {
      id: 'worktree.drop.main_checkout',
      family: 'worktree',
      route: 'DELETE /api/projects/worktree',
      method: 'DELETE',
      path: '/api/projects/worktree',
      query: { project: P },
    },

    // ── journal / activity ──────────────────────────────────────────────
    {
      id: 'journal.snapshot.recent',
      family: 'journal',
      route: 'GET /api/projects/journal',
      method: 'GET',
      path: '/api/projects/journal',
      query: { project: P, limit: 200 },
    },
    {
      id: 'journal.stats.fixed_window',
      family: 'journal',
      route: 'GET /api/projects/journal/stats',
      method: 'GET',
      path: '/api/projects/journal/stats',
      query: { project: P, window: JOURNAL_STATS_WINDOW_MS, before: activityAnchorMs },
    },

    // ── subprojects / services ──────────────────────────────────────────
    {
      id: 'subprojects.list.initial',
      family: 'subprojects-services',
      route: 'GET /api/projects/subprojects',
      method: 'GET',
      path: '/api/projects/subprojects',
      query: { project: P },
    },

    // ── memory: decisions / corpora / sessions / status ─────────────────
    {
      id: 'memory.decisions.list',
      family: 'memory',
      route: 'GET /api/projects/decisions',
      method: 'GET',
      path: '/api/projects/decisions',
      query: { project: P, limit: 50 },
    },
    {
      id: 'memory.decisions.search',
      family: 'memory',
      route: 'GET /api/projects/decisions',
      method: 'GET',
      path: '/api/projects/decisions',
      query: { project: P, q: 'SQLite', limit: 50 },
    },
    {
      id: 'memory.decisions.timeline',
      family: 'memory',
      route: 'GET /api/projects/decisions/timeline',
      method: 'GET',
      path: '/api/projects/decisions/timeline',
      query: { project: P },
    },
    {
      id: 'memory.decisions.stats',
      family: 'memory',
      route: 'GET /api/projects/decisions/stats',
      method: 'GET',
      path: '/api/projects/decisions/stats',
      query: { project: P },
    },
    {
      id: 'memory.corpora.list',
      family: 'memory',
      route: 'GET /api/projects/corpora',
      method: 'GET',
      path: '/api/projects/corpora',
      query: { project: P },
    },
    {
      id: 'memory.sessions.list',
      family: 'memory',
      route: 'GET /api/projects/sessions',
      method: 'GET',
      path: '/api/projects/sessions',
      query: { project: P },
    },
    {
      id: 'memory.status',
      family: 'memory',
      route: 'GET /api/projects/memory/status',
      method: 'GET',
      path: '/api/projects/memory/status',
      query: { project: P },
    },

    // ── ask / AI ────────────────────────────────────────────────────────
    {
      id: 'ask.provider.resolve',
      family: 'ask',
      route: 'GET /api/ask/provider',
      method: 'GET',
      path: '/api/ask/provider',
      query: { project: P },
    },
    {
      id: 'ask.sessions.list.initial',
      family: 'ask',
      route: 'GET /api/ask/sessions',
      method: 'GET',
      path: '/api/ask/sessions',
      query: { project: P },
    },
    {
      id: 'ask.sessions.get.seeded',
      family: 'ask',
      route: 'GET /api/ask/sessions/:id',
      method: 'GET',
      path: `/api/ask/sessions/${SEEDED_SESSION_ID}`,
    },

    // ── benchmark-lab ───────────────────────────────────────────────────
    {
      id: 'benchmark.arms',
      family: 'benchmark-lab',
      route: 'GET /api/benchmark-lab/arms',
      method: 'GET',
      path: '/api/benchmark-lab/arms',
    },
    {
      id: 'benchmark.fixtures',
      family: 'benchmark-lab',
      route: 'GET /api/benchmark-lab/fixtures',
      method: 'GET',
      path: '/api/benchmark-lab/fixtures',
    },
    {
      id: 'benchmark.runs.list',
      family: 'benchmark-lab',
      route: 'GET /api/benchmark-lab/runs',
      method: 'GET',
      path: '/api/benchmark-lab/runs',
    },
    {
      id: 'benchmark.export.missing',
      family: 'benchmark-lab',
      route: 'GET /api/benchmark-lab/export',
      method: 'GET',
      path: '/api/benchmark-lab/export',
      query: { id: 'missing-run' },
    },

    // ── clients CRUD ────────────────────────────────────────────────────
    {
      id: 'core.clients.create',
      family: 'core',
      route: 'POST /api/clients',
      method: 'POST',
      path: '/api/clients',
      headers: { 'Content-Type': 'application/json' },
      body: {
        id: 'capture-client-1',
        project: P,
        transport: 'http',
        name: 'Capture Client',
      },
    },
    {
      id: 'core.clients.list.after_create',
      family: 'core',
      route: 'GET /api/clients',
      method: 'GET',
      path: '/api/clients',
    },
    {
      id: 'core.clients.update',
      family: 'core',
      route: 'PATCH /api/clients',
      method: 'PATCH',
      path: '/api/clients',
      headers: { 'Content-Type': 'application/json' },
      body: { id: 'capture-client-1', name: 'Renamed Capture Client' },
    },
    {
      id: 'core.clients.list.after_update',
      family: 'core',
      route: 'GET /api/clients',
      method: 'GET',
      path: '/api/clients',
    },
    {
      id: 'core.clients.delete',
      family: 'core',
      route: 'DELETE /api/clients',
      method: 'DELETE',
      path: '/api/clients',
      query: { id: 'capture-client-1' },
    },
    {
      id: 'core.clients.list.after_delete',
      family: 'core',
      route: 'GET /api/clients',
      method: 'GET',
      path: '/api/clients',
    },

    // ── memory writes ───────────────────────────────────────────────────
    {
      id: 'memory.decisions.create',
      family: 'memory',
      route: 'POST /api/projects/decisions',
      method: 'POST',
      path: '/api/projects/decisions',
      headers: { 'Content-Type': 'application/json' },
      body: {
        project_root: P,
        title: 'Capture-created decision',
        content: 'Created by the REST contract capture to pin the POST /decisions response shape.',
        type: 'preference',
        tags: ['capture', 'contract'],
        source: 'manual',
        git_branch: null,
      },
    },
    {
      id: 'memory.decisions.update',
      family: 'memory',
      route: 'PATCH /api/projects/decisions/:id',
      method: 'PATCH',
      path: '/api/projects/decisions/1',
      headers: { 'Content-Type': 'application/json' },
      body: { title: 'Use SQLite WAL for daemon state (updated)', confidence: 0.9 },
    },
    {
      id: 'memory.decisions.review',
      family: 'memory',
      route: 'POST /api/projects/decisions/:id/review',
      method: 'POST',
      path: '/api/projects/decisions/1/review',
      headers: { 'Content-Type': 'application/json' },
      body: { status: 'approved' },
    },
    {
      id: 'memory.decisions.invalidate',
      family: 'memory',
      route: 'POST /api/projects/decisions/:id/invalidate',
      method: 'POST',
      path: '/api/projects/decisions/2/invalidate',
      headers: { 'Content-Type': 'application/json' },
      body: { valid_until: INVALIDATE_UNTIL_MS },
    },
    {
      id: 'memory.decisions.list.after_writes',
      family: 'memory',
      route: 'GET /api/projects/decisions',
      method: 'GET',
      path: '/api/projects/decisions',
      query: { project: P, limit: 50, include_pending: 1, branch: 'all' },
    },
    {
      id: 'memory.corpora.query',
      family: 'memory',
      route: 'POST /api/projects/corpora/:name/query',
      method: 'POST',
      path: '/api/projects/corpora/demo/query',
      headers: { 'Content-Type': 'application/json' },
      body: { project_root: P, query: 'greet', max_tokens: 2000 },
    },
    {
      id: 'memory.corpora.delete',
      family: 'memory',
      route: 'DELETE /api/projects/corpora/:name',
      method: 'DELETE',
      path: '/api/projects/corpora/scratch',
      query: { project_root: P },
    },
    {
      id: 'memory.corpora.list.after_delete',
      family: 'memory',
      route: 'GET /api/projects/corpora',
      method: 'GET',
      path: '/api/projects/corpora',
      query: { project: P },
    },
    {
      id: 'memory.mine',
      family: 'memory',
      route: 'POST /api/projects/memory/mine',
      method: 'POST',
      path: '/api/projects/memory/mine',
      headers: { 'Content-Type': 'application/json' },
      body: { project_root: P },
    },

    // ── ask sessions writes (validation probes avoid live LLM calls) ─────
    {
      id: 'ask.sessions.create',
      family: 'ask',
      route: 'POST /api/ask/sessions',
      method: 'POST',
      path: '/api/ask/sessions',
      headers: { 'Content-Type': 'application/json' },
      body: { project_root: P, title: 'Capture-created session' },
    },
    {
      id: 'ask.ask.validation_no_messages',
      family: 'ask',
      route: 'POST /api/ask',
      method: 'POST',
      path: '/api/ask',
      query: { project: P },
      headers: { 'Content-Type': 'application/json' },
      body: {},
      note: 'Validation probe: POST /api/ask streams from a live LLM provider, so the canonical request pins the 400 body-validation contract before any streaming starts.',
    },
    {
      id: 'ask.sessions.message.validation',
      family: 'ask',
      route: 'POST /api/ask/sessions/:id/messages',
      method: 'POST',
      path: `/api/ask/sessions/${SEEDED_SESSION_ID}/messages`,
      headers: { 'Content-Type': 'application/json' },
      body: {},
      note: 'Validation probe: a real message streams from an LLM; empty content pins the 400 contract.',
    },
    {
      id: 'ask.sessions.slash.validation',
      family: 'ask',
      route: 'POST /api/ask/sessions/:id/slash',
      method: 'POST',
      path: `/api/ask/sessions/${SEEDED_SESSION_ID}/slash`,
      headers: { 'Content-Type': 'application/json' },
      body: { command: 'bogus' },
      note: 'Validation probe: invalid slash command pins the 400 contract.',
    },
    {
      id: 'ask.sessions.delete.seeded',
      family: 'ask',
      route: 'DELETE /api/ask/sessions/:id',
      method: 'DELETE',
      path: `/api/ask/sessions/${SEEDED_SESSION_ID}`,
    },
    {
      id: 'ask.sessions.list.after_create_delete',
      family: 'ask',
      route: 'GET /api/ask/sessions',
      method: 'GET',
      path: '/api/ask/sessions',
      query: { project: P },
    },

    // ── subprojects / services writes ───────────────────────────────────
    {
      id: 'subprojects.add.validation',
      family: 'subprojects-services',
      route: 'POST /api/projects/subprojects',
      method: 'POST',
      path: '/api/projects/subprojects',
      headers: { 'Content-Type': 'application/json' },
      body: {},
    },
    {
      id: 'subprojects.remove.missing',
      family: 'subprojects-services',
      route: 'DELETE /api/projects/subprojects',
      method: 'DELETE',
      path: '/api/projects/subprojects',
      query: { name: 'missing-subproject' },
    },
    {
      id: 'services.update.group',
      family: 'subprojects-services',
      route: 'PATCH /api/projects/services',
      method: 'PATCH',
      path: '/api/projects/services',
      headers: { 'Content-Type': 'application/json' },
      body: { serviceId: 1, projectGroup: 'core' },
    },
    {
      id: 'subprojects.list.after_store_init',
      family: 'subprojects-services',
      route: 'GET /api/projects/subprojects',
      method: 'GET',
      path: '/api/projects/subprojects',
      query: { project: P },
    },

    // ── benchmark-lab run (validation probe) ────────────────────────────
    {
      id: 'benchmark.run.unknown_arm',
      family: 'benchmark-lab',
      route: 'POST /api/benchmark-lab/run',
      method: 'POST',
      path: '/api/benchmark-lab/run',
      headers: { 'Content-Type': 'application/json' },
      body: { arms: ['bogus-arm'] },
      note: 'Validation probe: a real run executes the benchmark battery; unknown arm pins the 400 contract.',
    },

    // ── project registry writes ─────────────────────────────────────────
    {
      id: 'core.projects.add.second',
      family: 'core',
      route: 'POST /api/projects',
      method: 'POST',
      path: '/api/projects',
      headers: { 'Content-Type': 'application/json' },
      body: { root: S },
      waitProjectReady: S,
    },
    {
      id: 'core.projects.list.two',
      family: 'core',
      route: 'GET /api/projects',
      method: 'GET',
      path: '/api/projects',
    },
    {
      id: 'core.projects.remove.second',
      family: 'core',
      route: 'DELETE /api/projects',
      method: 'DELETE',
      path: '/api/projects',
      query: { project: S },
    },
    {
      id: 'core.projects.list.after_remove',
      family: 'core',
      route: 'GET /api/projects',
      method: 'GET',
      path: '/api/projects',
    },
    {
      id: 'core.reindex_file.queued',
      family: 'core',
      route: 'POST /api/projects/reindex-file',
      method: 'POST',
      path: '/api/projects/reindex-file',
      query: { project: reindexFileProject },
      headers: { 'Content-Type': 'application/json' },
      body: { project: reindexFileProject, path: 'src/app.ts' },
    },
    {
      id: 'core.reindex.started',
      family: 'core',
      route: 'POST /api/projects/reindex',
      method: 'POST',
      path: '/api/projects/reindex',
      query: { project: P },
    },

    // ── dashboard refresh + settings write (last: side effects) ─────────
    {
      id: 'dashboard.refresh',
      family: 'dashboard',
      route: 'POST /api/dashboard/refresh',
      method: 'POST',
      path: '/api/dashboard/refresh',
    },
    {
      id: 'config.settings.put.noop',
      family: 'config',
      route: 'PUT /api/settings',
      method: 'PUT',
      path: '/api/settings',
      headers: { 'Content-Type': 'application/json' },
      body: {},
    },
  ];
}

// ---------------------------------------------------------------------------
// HTTP capture
// ---------------------------------------------------------------------------

const CORS_HEADERS = [
  'access-control-allow-origin',
  'access-control-expose-headers',
  'access-control-allow-methods',
  'access-control-allow-headers',
] as const;

const EXTRA_HEADERS = ['cache-control', 'retry-after', 'x-total-count'] as const;

/** Placeholder for the per-install daemon token in recorded requests. */
const AUTH_TOKEN_HEADER = 'X-Trace-Token';
const AUTH_TOKEN_PLACEHOLDER = '{{TRACE_MCP_TOKEN}}';

/** Attach the auth placeholder to state-changing requests before capture. */
function withAuthToken(spec: RequestSpec): RequestSpec {
  const upper = spec.method.toUpperCase();
  if (upper === 'GET' || upper === 'HEAD' || upper === 'OPTIONS') return spec;
  const headers = { ...(spec.headers ?? {}) };
  const hasToken = Object.keys(headers).some(
    (key) => key.toLowerCase() === AUTH_TOKEN_HEADER.toLowerCase(),
  );
  if (!hasToken) headers[AUTH_TOKEN_HEADER] = AUTH_TOKEN_PLACEHOLDER;
  return { ...spec, headers };
}

function readCaptureToken(ctx: CaptureContext): string {
  return fs.readFileSync(path.join(ctx.dataDir, 'daemon-token'), 'utf-8').trim();
}

interface ExpectedResponse {
  status: number;
  contentType?: string;
  headers?: Record<string, string>;
  json?: unknown;
  text?: string;
  sse?: unknown[];
}

function pickHeaders(res: Response): Record<string, string> {
  const out: Record<string, string> = {};
  for (const name of [...CORS_HEADERS, ...EXTRA_HEADERS]) {
    const v = res.headers.get(name);
    if (v !== null) out[name] = v;
  }
  return out;
}

function buildUrl(spec: RequestSpec, ctx: CaptureContext, baseUrl: string): string {
  const url = new URL(baseUrl + spec.path);
  if (spec.query) {
    for (const [k, v] of Object.entries(spec.query)) {
      url.searchParams.set(k, substituteTokens(String(v), ctx));
    }
  }
  return url.toString();
}

async function readSseInitial(res: Response, waitMs = 900): Promise<unknown[]> {
  const events: unknown[] = [];
  const reader = res.body?.getReader();
  if (!reader) return events;
  const decoder = new TextDecoder();
  let buffer = '';
  let finished = false;
  const deadline = Date.now() + waitMs;
  const pump = (async () => {
    try {
      while (!finished && Date.now() < deadline) {
        const remaining = Math.max(1, deadline - Date.now());
        const chunk = await Promise.race([
          reader.read(),
          new Promise<{ done: true; value: undefined }>((resolve) =>
            setTimeout(() => resolve({ done: true, value: undefined }), remaining),
          ),
        ]);
        if (chunk.done) break;
        if (chunk.value) {
          buffer += decoder.decode(chunk.value, { stream: true });
          let idx = buffer.indexOf('\n\n');
          while (idx !== -1) {
            const block = buffer.slice(0, idx);
            buffer = buffer.slice(idx + 2);
            for (const line of block.split('\n')) {
              if (line.startsWith('data:')) {
                const raw = line.slice(5).trim();
                if (raw) {
                  try {
                    events.push(JSON.parse(raw));
                  } catch {
                    events.push(raw);
                  }
                }
              }
            }
            idx = buffer.indexOf('\n\n');
          }
        }
      }
    } catch {
      /* abort after deadline */
    }
  })();
  await pump;
  finished = true;
  try {
    await reader.cancel();
  } catch {
    /* ignore */
  }
  return events;
}

async function captureResponse(
  spec: RequestSpec,
  ctx: CaptureContext,
  baseUrl: string,
): Promise<ExpectedResponse> {
  const url = buildUrl(spec, ctx, baseUrl);
  const mode: CaptureMode = spec.mode ?? (spec.body !== undefined ? 'json' : 'json');
  let token: string | undefined;
  const headers: Record<string, string> = { Connection: 'close' };
  for (const [key, value] of Object.entries(spec.headers ?? {})) {
    if (value === AUTH_TOKEN_PLACEHOLDER) {
      token ??= readCaptureToken(ctx);
      headers[key] = token;
    } else {
      headers[key] = value;
    }
  }
  let body: string | undefined;
  if (spec.body !== undefined) {
    body = JSON.stringify(substituteDeep(spec.body, ctx));
  }

  if (mode === 'sse') {
    const controller = new AbortController();
    const res = await fetch(url, { method: spec.method, headers, signal: controller.signal });
    const sse = await readSseInitial(res);
    controller.abort();
    const expected: ExpectedResponse = {
      status: res.status,
      contentType: (res.headers.get('content-type') ?? '').split(';')[0].trim(),
      headers: pickHeaders(res),
      sse: sse.map((e) => normalizeValue(e, ctx.paths)) as unknown[],
    };
    return expected;
  }

  const res = await fetch(url, {
    method: spec.method,
    headers,
    body,
  });
  const contentType = (res.headers.get('content-type') ?? '').split(';')[0].trim();
  const rawText = await res.text();
  const expected: ExpectedResponse = { status: res.status };
  if (contentType) expected.contentType = contentType;
  const picked = pickHeaders(res);
  if (Object.keys(picked).length > 0) expected.headers = picked;

  if (mode === 'none' || res.status === 204 || rawText.length === 0) {
    if (mode === 'text' && rawText.length > 0) {
      expected.text = normalizeString(rawText, ctx.paths);
    }
    return expected;
  }
  if (mode === 'text' || (contentType && !contentType.includes('json'))) {
    expected.text = normalizeString(rawText, ctx.paths);
    return expected;
  }
  try {
    expected.json = normalizeValue(JSON.parse(rawText), ctx.paths);
  } catch {
    expected.text = normalizeString(rawText, ctx.paths);
  }
  return expected;
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

async function waitForProjectReady(
  baseUrl: string,
  projectRoot: string,
  timeoutMs = 60_000,
): Promise<void> {
  const wanted = path.resolve(projectRoot);
  const deadline = Date.now() + timeoutMs;
  let lastStatus = 'missing';
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`${baseUrl}/health`);
      if (res.ok) {
        const health = (await res.json()) as {
          projects?: Array<{ root: string; status: string }>;
        };
        const entry = health.projects?.find((p) => path.resolve(p.root) === wanted);
        lastStatus = entry?.status ?? 'missing';
        if (lastStatus === 'ready') return;
      }
    } catch {
      /* retry */
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Project ${projectRoot} did not become ready (last status: ${lastStatus})`);
}

async function fetchFirstSymbolId(baseUrl: string, ctx: CaptureContext): Promise<number | null> {
  const url = new URL(`${baseUrl}/api/projects/symbols`);
  url.searchParams.set('project', ctx.repoDir);
  url.searchParams.set('limit', '200');
  const res = await fetch(url);
  if (!res.ok) return null;
  const payload = (await res.json()) as { symbols?: Array<{ id?: number }> };
  const id = payload.symbols?.[0]?.id;
  return typeof id === 'number' ? id : null;
}

function writeJson(file: string, value: unknown): void {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

function normalizationDoc(): Record<string, unknown> {
  return {
    schema: NORMALIZE_SCHEMA,
    pathTokens: {
      projectRoot: NORM.project,
      secondProjectRoot: NORM.second,
      dataDir: NORM.home,
      captureHome: NORM.captureHome,
      tempRoot: NORM.tempRoot,
    },
    rules: [
      'Absolute temp paths are replaced with the path tokens above (raw and URI-encoded, relative to the longest temp prefix).',
      'ISO-8601 timestamp strings (with or without timezone) are replaced with <TIMESTAMP>.',
      'UUID strings are replaced with <UUID>.',
      'Top-level string values under the `version` key (/health binary version) become <VERSION>.',
      'Values under timestamp keys (connectedAt, lastSeen, createdAt, updatedAt, created_at, updated_at, mined_at, valid_from, valid_until, indexed_at, lastIndexed, mtime, mtimeMs, session_mtime_ms, recording_since, computedAt, generated_at, window_end, last_msg_at, as_of, startedAt, completedAt, finishedAt, lastSynced, ts, timestamp, ...) become <TIMESTAMP>; 0 and null stay verbatim (idle progress sentinels).',
      'Values under volatile numeric keys (pid, uptime, uptime_seconds, port, duration_ms, elapsed_ms, freedBytes, age_ms, indexer_throughput_files_per_sec, rss/heap/external/arrayBuffers memory metrics, tree_cache_* and db/file size bytes) become <NUMBER>.',
      'Every numeric value directly under the `heap` object (V8 heap statistics in /debug/memory) becomes <NUMBER>.',
      'Non-integer floats are quantized to 4 decimal places.',
      "Requests use {{PROJECT_ROOT}}, {{SECOND_PROJECT_ROOT}}, {{TRACE_MCP_HOME}} and {{TRACE_MCP_TOKEN}} tokens; the differential harness substitutes its own temp paths and the running daemon's token.",
    ],
    timestampKeys: [...TIMESTAMP_KEYS].sort(),
    volatileNumberKeys: [...VOLATILE_NUMBER_KEYS].sort(),
  };
}

/** Resolve symlinks for the deepest existing ancestor of `p` (`p` may not exist yet). */
function realPathLoose(p: string): string {
  const missing: string[] = [];
  let cur = path.resolve(p);
  while (!fs.existsSync(cur)) {
    const parent = path.dirname(cur);
    if (parent === cur) break;
    missing.unshift(path.basename(cur));
    cur = parent;
  }
  let base = cur;
  try {
    base = fs.realpathSync(cur);
  } catch {
    /* keep the resolved path when realpath fails */
  }
  return missing.length > 0 ? path.join(base, ...missing) : base;
}

/** True when `child` lies strictly below `parent` (equality does not count). */
function isWithin(child: string, parent: string): boolean {
  const rel = path.relative(parent, child);
  return rel !== '' && rel !== '..' && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel);
}

/** True when `dir` holds a manifest.json written by this capture script. */
function hasCaptureManifest(dir: string): boolean {
  try {
    const manifest = JSON.parse(fs.readFileSync(path.join(dir, 'manifest.json'), 'utf-8')) as {
      schema?: unknown;
      generator?: unknown;
    };
    return (
      manifest.schema === SCHEMA &&
      manifest.generator === 'scripts/capture-daemon-rest-contracts.ts'
    );
  } catch {
    return false;
  }
}

/**
 * Refuse `--out` targets that the write step would destructively replace
 * (rmSync recursive) unless they are recognisably ours. Allowed targets: the
 * committed fixtures output dir itself or anything strictly below it, anything
 * strictly below the OS temp dir (never the temp dir itself — that would wipe
 * every temp file), a path that does not exist yet (nothing to delete), or an
 * existing directory carrying this script's `manifest.json` sentinel. A
 * mistyped `--out .`, `--out ~`, `--out /` or `--out $TMPDIR` aborts before
 * anything is captured or removed.
 */
function assertSafeOutDir(out: string): void {
  const target = realPathLoose(out);
  const defaultOut = realPathLoose(DEFAULT_OUT);
  if (target === defaultOut || isWithin(target, defaultOut)) return;
  if (isWithin(target, realPathLoose(os.tmpdir()))) return;
  if (!fs.existsSync(target)) return;
  if (fs.statSync(target).isDirectory() && hasCaptureManifest(target)) return;
  throw new Error(
    `Refusing to replace --out ${out}: only ${DEFAULT_OUT} (or a directory inside it), a ` +
      `directory strictly inside the OS temp dir (${os.tmpdir()}), a path that does not exist ` +
      `yet, or a previous capture directory identified by its "${SCHEMA}" manifest.json may ` +
      'be replaced. Choose a dedicated output directory.',
  );
}

async function main(): Promise<void> {
  const args = parseArgs(process.argv.slice(2));
  assertSafeOutDir(args.out);
  const ctx = setupWorkspace();
  let daemon: SpawnedDaemon | null = null;
  try {
    await seedState(ctx);
    ctx.paths = buildNormalizePaths(ctx);
    daemon = await startDaemon(ctx, args.cli);

    // Wait for the dashboard cache to settle so GET /api/dashboard/projects
    // captures the computed snapshot instead of the "computing" transient.
    const dashboardDeadline = Date.now() + 30_000;
    while (Date.now() < dashboardDeadline) {
      try {
        const res = await fetch(`${daemon.baseUrl}/api/dashboard/projects`);
        if (res.ok) {
          const snap = (await res.json()) as {
            computing?: boolean;
            projects?: Array<{ status?: string }>;
          };
          const stillComputing =
            snap.computing === true || (snap.projects ?? []).some((p) => p.status === 'computing');
          if (!stillComputing) break;
        }
      } catch {
        /* retry */
      }
      await new Promise((r) => setTimeout(r, 200));
    }

    const firstSymbolId = await fetchFirstSymbolId(daemon.baseUrl, ctx);
    const specs = buildRequests(firstSymbolId, ctx.activityAnchorMs);
    const entries: Array<{
      id: string;
      family: string;
      route: string;
      request: {
        method: string;
        path: string;
        query?: Record<string, string | number>;
        headers?: Record<string, string>;
        body?: unknown;
      };
      expect: ExpectedResponse;
      note?: string;
    }> = [];

    for (const spec of specs.map(withAuthToken)) {
      const expect = await captureResponse(spec, ctx, daemon.baseUrl);
      if (spec.waitProjectReady) {
        await waitForProjectReady(daemon.baseUrl, substituteTokens(spec.waitProjectReady, ctx));
      }
      entries.push({
        id: spec.id,
        family: spec.family,
        route: spec.route,
        request: {
          method: spec.method,
          path: spec.path,
          ...(spec.query ? { query: spec.query } : {}),
          ...(spec.headers ? { headers: spec.headers } : {}),
          ...(spec.body !== undefined ? { body: spec.body } : {}),
        },
        expect,
        ...(spec.note ? { note: spec.note } : {}),
      });
    }

    await stopDaemon(daemon);
    daemon = null;

    // ── Write family files + manifest ───────────────────────────────────
    // Re-check before the destructive replace: only directories accepted by
    // the guard (see assertSafeOutDir) may be removed.
    assertSafeOutDir(args.out);
    fs.rmSync(args.out, { recursive: true, force: true });
    fs.mkdirSync(args.out, { recursive: true });

    const families: string[] = [];
    for (const entry of entries) {
      if (!families.includes(entry.family)) families.push(entry.family);
    }
    const familyFile = (family: string): string => `${family}.json`;
    for (const family of families) {
      const familyEntries = entries.filter((e) => e.family === family);
      writeJson(path.join(args.out, familyFile(family)), {
        schema: SCHEMA,
        family,
        requests: familyEntries,
      });
    }

    const sequence = entries.map((entry, index) => ({
      index,
      id: entry.id,
      family: entry.family,
      file: familyFile(entry.family),
      route: entry.route,
      method: entry.request.method,
      path: entry.request.path,
    }));
    const uniqueRoutes = [...new Set(entries.map((e) => e.route))];
    const manifest = {
      schema: SCHEMA,
      description:
        'Golden REST contract of the TypeScript trace-mcp serve-http daemon. Captured by scripts/capture-daemon-rest-contracts.ts; replayed against the Rust daemon by the daemon_rest differential harness.',
      generator: 'scripts/capture-daemon-rest-contracts.ts',
      capturedWith: {
        tsVersion: JSON.parse(fs.readFileSync(path.join(REPO_ROOT, 'package.json'), 'utf-8'))
          .version,
      },
      fixture: {
        source: 'rust/fixtures/daemon/repo',
        secondSource: 'rust/fixtures/daemon/second',
      },
      normalization: normalizationDoc(),
      seed: {
        fixedTimestamp: FIXED_ISO,
        fixedTimestampMs: FIXED_TS,
        fixedTimestampLater: FIXED_ISO_LATER,
        decisions: [
          {
            id: 1,
            title: 'Use SQLite WAL for daemon state',
            type: 'architecture_decision',
            tags: ['storage', 'sqlite'],
          },
          {
            id: 2,
            title: 'Prefer explicit return types',
            type: 'convention',
            tags: ['style'],
            review_status: 'pending',
          },
        ],
        corpora: ['demo', 'scratch'],
        chatSessionId: SEEDED_SESSION_ID,
        activity: {
          fixedWindowAnchorMs: ctx.activityAnchorMs,
          windowMs: JOURNAL_STATS_WINDOW_MS,
          entries: ACTIVITY_SEED,
          liveJournalEntriesSeededRelativeToCaptureTime: true,
          relativeNowOffsetsMs: RECENT_ACTIVITY_OFFSETS_MS,
        },
        clientsSeededThroughRoutes: true,
        // Self-contained, machine-independent seed material: the harness writes
        // `files` under its temp data dir and executes `databases[].sql` with
        // rusqlite. Paths are `{{PROJECT_ROOT}}`/`{{SECOND_PROJECT_ROOT}}`/
        // `{{TRACE_MCP_HOME}}`; `{{NOW_MS_MINUS_<offset>}}` resolves to
        // `replay_now_ms - <offset>` so the live 24h journal snapshot stays fresh.
        tokenRules: {
          projectRoot: SEED_TOKENS.project,
          secondProjectRoot: SEED_TOKENS.second,
          dataDir: SEED_TOKENS.dataDir,
          relativeNow: '{{NOW_MS_MINUS_<offset>}}',
        },
        files: ctx.seedFiles,
        databases: ctx.seedDatabases,
      },
      families: families.map((family) => ({
        family,
        file: familyFile(family),
        count: entries.filter((e) => e.family === family).length,
      })),
      counts: {
        requests: entries.length,
        uniqueRoutePatterns: uniqueRoutes.length,
        families: families.length,
      },
      routes: uniqueRoutes,
      sequence,
    };
    writeJson(path.join(args.out, 'manifest.json'), manifest);

    console.log(`Captured ${entries.length} requests across ${uniqueRoutes.length} route patterns`);
    console.log(`Wrote ${families.length} family files + manifest.json to ${args.out}`);
    for (const family of families) {
      const count = entries.filter((e) => e.family === family).length;
      console.log(`  ${familyFile(family).padEnd(26)} ${count} request(s)`);
    }
    if (args.keep) {
      console.log(`Temp workspace kept at ${ctx.tempRoot}`);
    }
  } catch (err) {
    if (daemon) {
      try {
        await stopDaemon(daemon);
      } catch {
        /* ignore */
      }
      if (daemon.stderr()) {
        console.error('--- daemon stderr ---');
        console.error(daemon.stderr());
      }
    }
    throw err;
  } finally {
    if (!args.keep) {
      try {
        fs.rmSync(ctx.tempRoot, { recursive: true, force: true });
      } catch {
        /* ignore */
      }
    }
  }
}

main().catch((err) => {
  console.error(err instanceof Error ? (err.stack ?? err.message) : String(err));
  process.exit(1);
});
