/**
 * `trace guide` — read-only project guide for focused context and next steps.
 *
 * Mirrors the Rust `trace guide` command (`rust/crates/trace-cli/src/commands/guide.rs`)
 * and the idea behind Zodchi's project guide: read existing project state once
 * and report index health, detected languages/frameworks, recent edits and
 * decisions, index-backed suggestions, and concise next-step hints.
 *
 * Read-only contract: opens SQLite databases with `{ readonly: true }`, reads
 * manifests as text, and never runs tests, builds, or models. Heavy modules
 * (`better-sqlite3`, global/registry) are loaded lazily inside the action so
 * loading the command catalog stays cheap.
 */
import fs from 'node:fs';
import path from 'node:path';
import { Command } from 'commander';
import type Database from 'better-sqlite3';

export interface GuideCliOptions {
  root?: string;
  db?: string;
  json?: boolean;
  compact?: boolean;
  compactJson?: boolean;
}

export interface GuideBuildOptions {
  root?: string;
  db?: string;
  /** Test seam: override the decision-memory database path. */
  decisionsDb?: string;
  /** Test seam: deterministic clock (epoch ms). */
  now?: number;
}

type SqlParam = string | number | null;
type DatabaseCtor = new (filename: string, options?: Database.Options) => Database.Database;

export interface GuidePayload {
  schemaVersion: 1;
  generatedAt: string;
  project: { name: string; root: string; dbPath: string; indexed: boolean };
  health: {
    status: 'ready' | 'indexing' | 'error' | 'empty' | 'missing';
    files: number;
    symbols: number;
    edges: number;
    routes: number;
    components: number;
    testFiles: number;
    lastIndexedAt: string | null;
    schemaVersion?: number;
    progress: {
      pipeline: string;
      phase: string;
      processed: number;
      total: number;
      error?: string;
    } | null;
  };
  languages: Array<{ name: string; files: number; inferred?: boolean }>;
  frameworks: Array<{ name: string; via: string }>;
  recent: {
    edits: Array<{ path: string; language?: string; mtime: string }>;
    decisions: Array<{
      title: string;
      type?: string;
      createdAt: string;
      file?: string;
      symbol?: string;
    }>;
  };
  suggest: {
    task: {
      title: string;
      why: string;
      files: string[];
      tests: string[];
    } | null;
    files: Array<{ path: string; why: string; symbols: number; tests: number }>;
    tests: Array<{ path: string; why: string }>;
  };
  next: string[];
  limits: string[];
  receipts: {
    indexDb: string | null;
    decisionsDb: string | null;
    manifests: string[];
    readOnly: boolean;
    testsRun: boolean;
    modelsRun: boolean;
  };
}

const MAX_SUGGESTED_TESTS = 5;

// Excludes test files and generated/vendor directories from candidate selection
// *before* the LIMIT, so a run of recently edited test files cannot crowd
// source files out of the 120-row window. Mirrors `CANDIDATE_FILTER_SQL` in
// rust/crates/trace-cli/src/commands/guide.rs.
const CANDIDATE_FILTER_SQL = `
      norm NOT LIKE '%/__tests__/%'
      AND norm NOT LIKE '__tests__/%'
      AND norm NOT LIKE 'tests/%'
      AND norm NOT LIKE '%/tests/%'
      AND norm NOT LIKE '%.test.%'
      AND norm NOT LIKE '%.spec.%'
      AND norm NOT LIKE 'test\\_%' ESCAPE '\\'
      AND norm NOT LIKE '%/test\\_%' ESCAPE '\\'
      AND norm NOT LIKE '%\\_test.py' ESCAPE '\\'
      AND norm NOT LIKE '%\\_spec.rb' ESCAPE '\\'
      AND norm NOT IN ('conftest.py')
      AND norm NOT LIKE '%/conftest.py'
      AND ('/' || norm || '/') NOT LIKE '%/node_modules/%'
      AND ('/' || norm || '/') NOT LIKE '%/target/%'
      AND ('/' || norm || '/') NOT LIKE '%/vendor/%'
      AND ('/' || norm || '/') NOT LIKE '%/dist/%'
      AND ('/' || norm || '/') NOT LIKE '%/build/%'
      AND ('/' || norm || '/') NOT LIKE '%/.git/%'
      AND ('/' || norm || '/') NOT LIKE '%/out/%'
      AND ('/' || norm || '/') NOT LIKE '%/coverage/%'`;

const JS_FRAMEWORKS: ReadonlyArray<readonly [string, string]> = [
  ['next', 'Next.js'],
  ['nuxt', 'Nuxt'],
  ['vue', 'Vue'],
  ['react', 'React'],
  ['@angular/core', 'Angular'],
  ['svelte', 'Svelte'],
  ['@sveltejs/kit', 'SvelteKit'],
  ['express', 'Express'],
  ['fastify', 'Fastify'],
  ['hono', 'Hono'],
  ['@nestjs/core', 'NestJS'],
  ['@remix-run/react', 'Remix'],
  ['astro', 'Astro'],
  ['vite', 'Vite'],
  ['vitest', 'Vitest'],
  ['jest', 'Jest'],
  ['@playwright/test', 'Playwright'],
  ['cypress', 'Cypress'],
  ['tailwindcss', 'Tailwind CSS'],
  ['prisma', 'Prisma'],
  ['@prisma/client', 'Prisma'],
  ['drizzle-orm', 'Drizzle ORM'],
  ['typeorm', 'TypeORM'],
  ['sequelize', 'Sequelize'],
  ['mongoose', 'Mongoose'],
  ['@inertiajs/vue3', 'Inertia'],
  ['@inertiajs/react', 'Inertia'],
];

const COMPOSER_FRAMEWORKS: ReadonlyArray<readonly [string, string]> = [
  ['laravel/framework', 'Laravel'],
  ['livewire/livewire', 'Livewire'],
  ['inertiajs/inertia-laravel', 'Inertia'],
  ['symfony/framework-bundle', 'Symfony'],
  ['phpunit/phpunit', 'PHPUnit'],
  ['pestphp/pest', 'Pest'],
  ['filament/filament', 'Filament'],
];

const PYTHON_FRAMEWORKS: ReadonlyArray<readonly [string, string]> = [
  ['django', 'Django'],
  ['flask', 'Flask'],
  ['fastapi', 'FastAPI'],
  ['pytest', 'pytest'],
  ['sqlalchemy', 'SQLAlchemy'],
  ['pydantic', 'Pydantic'],
  ['celery', 'Celery'],
];

const CARGO_FRAMEWORKS: ReadonlyArray<readonly [string, string]> = [
  ['axum', 'Axum'],
  ['actix-web', 'Actix Web'],
  ['rocket', 'Rocket'],
  ['warp', 'Warp'],
  ['tauri', 'Tauri'],
  ['leptos', 'Leptos'],
  ['dioxus', 'Dioxus'],
  ['yew', 'Yew'],
  ['salvo', 'Salvo'],
  ['poem', 'Poem'],
  ['tonic', 'Tonic'],
];

const GO_FRAMEWORKS: ReadonlyArray<readonly [string, string]> = [
  ['github.com/gin-gonic/gin', 'Gin'],
  ['github.com/labstack/echo', 'Echo'],
  ['github.com/gofiber/fiber', 'Fiber'],
  ['github.com/gorilla/mux', 'Gorilla Mux'],
  ['github.com/go-chi/chi', 'Chi'],
  ['gorm.io/gorm', 'GORM'],
  ['github.com/spf13/cobra', 'Cobra'],
];

const GEM_FRAMEWORKS: ReadonlyArray<readonly [string, string]> = [
  ['rails', 'Rails'],
  ['sinatra', 'Sinatra'],
  ['rspec', 'RSpec'],
  ['sidekiq', 'Sidekiq'],
];

interface FrameworkFact {
  name: string;
  via: string;
}

interface ManifestFacts {
  frameworks: FrameworkFact[];
  manifests: string[];
  languages: string[];
}

interface CandidateFile {
  id: number;
  path: string;
  language: string;
  mtimeMs: number;
  symbols: number;
  tests: Array<{ path: string; why: string }>;
}

function nowIso(epochMs: number): string {
  return new Date(epochMs).toISOString();
}

function readTextIfFile(filePath: string): string | null {
  try {
    if (!fs.statSync(filePath).isFile()) return null;
    return fs.readFileSync(filePath, 'utf8');
  } catch {
    return null;
  }
}

function pushFramework(list: FrameworkFact[], name: string, via: string): void {
  if (!name) return;
  if (list.some((item) => item.name.toLowerCase() === name.toLowerCase())) return;
  list.push({ name, via });
}

function displayFramework(raw: string): string {
  const key = raw.trim().toLowerCase();
  switch (key) {
    case 'vue':
      return 'Vue';
    case 'react':
      return 'React';
    case 'svelte':
      return 'Svelte';
    case 'angular':
      return 'Angular';
    case 'nuxt':
      return 'Nuxt';
    case 'next':
    case 'nextjs':
      return 'Next.js';
    case 'laravel':
      return 'Laravel';
    case 'inertia':
      return 'Inertia';
    case 'blade':
      return 'Blade';
    case 'livewire':
      return 'Livewire';
    case 'django':
      return 'Django';
    case 'flask':
      return 'Flask';
    case 'fastapi':
      return 'FastAPI';
    case 'nestjs':
      return 'NestJS';
    case 'express':
      return 'Express';
    case 'spring':
      return 'Spring';
    case 'rails':
      return 'Rails';
    case 'eloquent':
      return 'Eloquent';
    case 'mongoose':
      return 'Mongoose';
    case 'sequelize':
      return 'Sequelize';
    case 'prisma':
      return 'Prisma';
    case 'typeorm':
      return 'TypeORM';
    case 'drizzle':
    case 'drizzle-orm':
      return 'Drizzle';
    case 'sqlalchemy':
      return 'SQLAlchemy';
    default:
      return key ? key[0]!.toUpperCase() + key.slice(1) : '';
  }
}

function collectJsonDeps(value: unknown, sections: readonly string[]): string[] {
  if (!value || typeof value !== 'object') return [];
  const deps: string[] = [];
  for (const section of sections) {
    const obj = (value as Record<string, unknown>)[section];
    if (obj && typeof obj === 'object') {
      deps.push(...Object.keys(obj as Record<string, unknown>));
    }
  }
  return deps;
}

function readJsonManifest(filePath: string): unknown {
  const text = readTextIfFile(filePath);
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

function detectManifestFacts(root: string): ManifestFacts {
  const frameworks: FrameworkFact[] = [];
  const manifests: string[] = [];
  const languages: string[] = [];
  const addLang = (lang: string): void => {
    if (!languages.includes(lang)) languages.push(lang);
  };

  if (fs.existsSync(path.join(root, 'package.json'))) {
    manifests.push('package.json');
    const pkg = readJsonManifest(path.join(root, 'package.json'));
    for (const dep of collectJsonDeps(pkg, ['dependencies', 'devDependencies'])) {
      const hit = JS_FRAMEWORKS.find(([name]) => name === dep);
      if (hit) pushFramework(frameworks, hit[1], 'package.json');
    }
    addLang(fs.existsSync(path.join(root, 'tsconfig.json')) ? 'typescript' : 'javascript');
  }

  if (fs.existsSync(path.join(root, 'composer.json'))) {
    manifests.push('composer.json');
    const composer = readJsonManifest(path.join(root, 'composer.json'));
    for (const dep of collectJsonDeps(composer, ['require', 'require-dev'])) {
      const hit = COMPOSER_FRAMEWORKS.find(([name]) => name === dep);
      if (hit) pushFramework(frameworks, hit[1], 'composer.json');
    }
    addLang('php');
  }

  const pythonManifest = ['pyproject.toml', 'requirements.txt'].find((name) =>
    fs.existsSync(path.join(root, name)),
  );
  if (pythonManifest) {
    manifests.push(pythonManifest);
    const text = readTextIfFile(path.join(root, pythonManifest)) ?? '';
    const lower = text.toLowerCase();
    for (const [needle, display] of PYTHON_FRAMEWORKS) {
      if (lower.includes(needle)) pushFramework(frameworks, display, 'python manifest');
    }
    addLang('python');
  }

  if (fs.existsSync(path.join(root, 'Cargo.toml'))) {
    manifests.push('Cargo.toml');
    const text = readTextIfFile(path.join(root, 'Cargo.toml')) ?? '';
    for (const line of text.split(/\r?\n/)) {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith('#')) continue;
      const eq = trimmed.indexOf('=');
      if (eq < 0) continue;
      const crateName = trimmed
        .slice(0, eq)
        .trim()
        .replace(/^["']|["']$/g, '')
        .split('.')[0]!
        .trim()
        .toLowerCase();
      const hit = CARGO_FRAMEWORKS.find(([name]) => name === crateName);
      if (hit) pushFramework(frameworks, hit[1], 'Cargo.toml');
    }
    addLang('rust');
  }

  if (fs.existsSync(path.join(root, 'go.mod'))) {
    manifests.push('go.mod');
    const lower = (readTextIfFile(path.join(root, 'go.mod')) ?? '').toLowerCase();
    for (const [module, display] of GO_FRAMEWORKS) {
      if (lower.includes(module)) pushFramework(frameworks, display, 'go.mod');
    }
    addLang('go');
  }

  if (fs.existsSync(path.join(root, 'Gemfile'))) {
    manifests.push('Gemfile');
    const lower = (readTextIfFile(path.join(root, 'Gemfile')) ?? '').toLowerCase();
    for (const [gem, display] of GEM_FRAMEWORKS) {
      if (lower.includes(`'${gem}'`) || lower.includes(`"${gem}"`)) {
        pushFramework(frameworks, display, 'Gemfile');
      }
    }
    addLang('ruby');
  }

  const extraLanguages: ReadonlyArray<readonly [string, string]> = [
    ['mix.exs', 'elixir'],
    ['Package.swift', 'swift'],
    ['pom.xml', 'java'],
    ['build.gradle', 'java'],
    ['build.gradle.kts', 'kotlin'],
    ['build.zig', 'zig'],
    ['elm.json', 'elm'],
  ];
  for (const [marker, lang] of extraLanguages) {
    if (fs.existsSync(path.join(root, marker))) addLang(lang);
  }

  return { frameworks, manifests, languages };
}

function allRows<T>(db: Database.Database, sql: string, ...params: SqlParam[]): T[] {
  try {
    return db.prepare(sql).all(...params) as T[];
  } catch {
    return [];
  }
}

function getRow<T>(db: Database.Database, sql: string, ...params: SqlParam[]): T | undefined {
  try {
    return db.prepare(sql).get(...params) as T | undefined;
  } catch {
    return undefined;
  }
}

function openReadonly(DatabaseCtor: DatabaseCtor, dbPath: string): Database.Database | null {
  if (!fs.existsSync(dbPath)) return null;
  try {
    const db = new DatabaseCtor(dbPath, { readonly: true, fileMustExist: true });
    try {
      db.pragma('busy_timeout = 5000');
    } catch {
      /* pragma is best-effort on read-only handles */
    }
    return db;
  } catch {
    return null;
  }
}

function readProgress(db: Database.Database): GuidePayload['health']['progress'] {
  const rows = allRows<{
    pipeline: string;
    phase: string;
    processed: number;
    total: number;
    error: string;
  }>(
    db,
    `SELECT pipeline, phase, processed, total, COALESCE(error, '') AS error
       FROM indexing_progress
      ORDER BY CASE WHEN phase = 'running' THEN 0 WHEN phase = 'error' THEN 1 ELSE 2 END, pipeline
      LIMIT 5`,
  );
  const active = rows.find((row) => row.phase === 'running' || row.phase === 'error');
  if (!active) return null;
  const out: NonNullable<GuidePayload['health']['progress']> = {
    pipeline: active.pipeline,
    phase: active.phase,
    processed: active.processed,
    total: active.total,
  };
  if (active.phase === 'error' && active.error) out.error = active.error;
  return out;
}

function indexFrameworks(db: Database.Database): FrameworkFact[] {
  const out: FrameworkFact[] = [];
  for (const row of allRows<{ framework: string }>(
    db,
    `SELECT DISTINCT framework FROM components
      WHERE framework IS NOT NULL AND TRIM(framework) != ''
      ORDER BY framework LIMIT 10`,
  )) {
    pushFramework(out, displayFramework(row.framework), 'index.components');
  }
  for (const row of allRows<{ orm: string }>(
    db,
    `SELECT DISTINCT orm FROM orm_models
      WHERE orm IS NOT NULL AND TRIM(orm) != ''
      ORDER BY orm LIMIT 10`,
  )) {
    pushFramework(out, displayFramework(row.orm), 'index.orm_models');
  }
  return out;
}

function readRecentEdits(db: Database.Database): Array<{
  epoch: number;
  path: string;
  language: string;
  mtime: string;
}> {
  const rows = allRows<{
    path: string;
    language: string;
    mtime_ms: number;
    indexed_at: string;
  }>(
    db,
    `SELECT path, COALESCE(language, '') AS language, COALESCE(mtime_ms, 0) AS mtime_ms,
            COALESCE(indexed_at, '') AS indexed_at
       FROM files
      ORDER BY COALESCE(mtime_ms, 0) DESC, indexed_at DESC, path ASC
      LIMIT 10`,
  );
  const edits = rows.map((row) => {
    const parsed = row.indexed_at ? Date.parse(row.indexed_at) : 0;
    const epoch = row.mtime_ms > 0 ? row.mtime_ms : Number.isFinite(parsed) ? parsed : 0;
    return {
      epoch,
      path: row.path,
      language: row.language ?? '',
      mtime: epoch > 0 ? nowIso(epoch) : (row.indexed_at ?? ''),
    };
  });
  edits.sort((a, b) => b.epoch - a.epoch || a.path.localeCompare(b.path));
  return edits.slice(0, 5);
}

function readRecentDecisions(
  dbPath: string,
  root: string,
  now: string,
  DatabaseCtor: DatabaseCtor,
): { decisions: GuidePayload['recent']['decisions']; receipt: string | null } {
  if (!fs.existsSync(dbPath)) return { decisions: [], receipt: null };
  const receipt = dbPath;
  const db = openReadonly(DatabaseCtor, dbPath);
  if (!db) return { decisions: [], receipt };
  try {
    const rows = allRows<{
      title: string;
      type: string;
      created_at: string;
      file_path: string | null;
      symbol_id: string | null;
    }>(
      db,
      `SELECT title, COALESCE(type, '') AS type, created_at, file_path, symbol_id
         FROM decisions
        WHERE project_root = ?
          AND (valid_until IS NULL OR valid_until = '' OR valid_until > ?)
        ORDER BY created_at DESC, id DESC
        LIMIT 5`,
      root,
      now,
    );
    return {
      receipt,
      decisions: rows.map((row) => {
        const decision: GuidePayload['recent']['decisions'][number] = {
          title: row.title,
          createdAt: row.created_at,
        };
        if (row.type) decision.type = row.type;
        if (row.file_path) decision.file = row.file_path;
        if (row.symbol_id) decision.symbol = row.symbol_id;
        return decision;
      }),
    };
  } finally {
    db.close();
  }
}

export function isTestPath(filePath: string): boolean {
  const p = filePath.replace(/\\/g, '/').toLowerCase();
  const base = p.split('/').pop() ?? p;
  return (
    p.includes('/__tests__/') ||
    p.startsWith('__tests__/') ||
    p.startsWith('tests/') ||
    p.includes('/tests/') ||
    p.includes('.test.') ||
    p.includes('.spec.') ||
    base.startsWith('test_') ||
    base.endsWith('_test.py') ||
    base.endsWith('_spec.rb') ||
    base === 'conftest.py'
  );
}

function isExcludedSourcePath(filePath: string): boolean {
  const excluded = new Set([
    'node_modules',
    'target',
    'vendor',
    'dist',
    'build',
    '.git',
    'out',
    'coverage',
  ]);
  return filePath
    .replace(/\\/g, '/')
    .split('/')
    .some((segment) => excluded.has(segment));
}

function fileStemLower(filePath: string): string {
  const normalized = filePath.replace(/\\/g, '/');
  const name = (normalized.split('/').pop() ?? normalized).toLowerCase();
  const dot = name.lastIndexOf('.');
  return dot > 0 ? name.slice(0, dot) : name;
}

function stripTestSuffix(name: string): string {
  const suffixes = [
    '.test.ts',
    '.test.tsx',
    '.test.js',
    '.test.jsx',
    '.test.mjs',
    '.test.cjs',
    '.spec.ts',
    '.spec.tsx',
    '.spec.js',
    '.spec.jsx',
    '.spec.mjs',
    '.spec.cjs',
    '.ts',
    '.tsx',
    '.js',
    '.jsx',
    '.mjs',
    '.cjs',
    '.py',
    '.rb',
    '.php',
  ];
  let core = name;
  for (const suffix of suffixes) {
    if (core.endsWith(suffix)) {
      core = core.slice(0, -suffix.length);
      break;
    }
  }
  if (core.startsWith('test_')) core = core.slice(5);
  if (core.endsWith('_test')) core = core.slice(0, -5);
  else if (core.endsWith('_spec')) core = core.slice(0, -5);
  return core;
}

export function testMatchesSource(sourcePath: string, testPath: string): boolean {
  const stem = fileStemLower(sourcePath);
  if (!stem) return false;
  const normalized = testPath.replace(/\\/g, '/');
  const base = (normalized.split('/').pop() ?? normalized).toLowerCase();
  const core = stripTestSuffix(base);
  const altStem = stem.replace(/\./g, '_');
  return (
    core === stem ||
    core === altStem ||
    base.startsWith(`${stem}.`) ||
    base.startsWith(`${altStem}.`) ||
    base.startsWith(`${stem}_`) ||
    base.startsWith(`${altStem}_`)
  );
}

function listTestFiles(db: Database.Database): string[] {
  const rows = allRows<{ path: string }>(
    db,
    `SELECT path FROM files
      WHERE lower(path) LIKE '%.test.%' OR lower(path) LIKE '%.spec.%'
         OR lower(path) LIKE '%/__tests__/%' OR lower(path) LIKE '__tests__/%'
         OR lower(path) LIKE 'tests/%' OR lower(path) LIKE '%/tests/%'
         OR lower(path) LIKE 'test\\_%' ESCAPE '\\'
         OR lower(path) LIKE '%/test\\_%' ESCAPE '\\'
         OR lower(path) LIKE '%\\_test.%' ESCAPE '\\'
         OR lower(path) LIKE '%\\_spec.%' ESCAPE '\\'
      ORDER BY path ASC LIMIT 2000`,
  );
  return rows.map((row) => row.path).filter(isTestPath);
}

function directTestsForFile(db: Database.Database, fileId: number): string[] {
  return allRows<{ path: string }>(
    db,
    `SELECT DISTINCT tf.path AS path
       FROM edges e
       JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'test_covers'
       JOIN nodes src ON src.id = e.source_node_id AND src.node_type = 'file'
       JOIN files tf ON tf.id = src.ref_id
       JOIN nodes tgt ON tgt.id = e.target_node_id
       LEFT JOIN symbols ts ON tgt.node_type = 'symbol' AND ts.id = tgt.ref_id
      WHERE (tgt.node_type = 'file' AND tgt.ref_id = ?)
         OR (tgt.node_type = 'symbol' AND ts.file_id = ?)
      ORDER BY tf.path ASC LIMIT 5`,
    fileId,
    fileId,
  ).map((row) => row.path);
}

function queryCandidates(db: Database.Database): CandidateFile[] {
  let rows: Array<{
    id: number;
    path: string;
    language: string;
    mtime_ms: number;
    symbols: number;
  }> = [];
  const queries = [
    `SELECT id, path, language, mtime_ms, symbols FROM (
       SELECT f.id AS id, f.path AS path, COALESCE(f.language, '') AS language,
              COALESCE(f.mtime_ms, 0) AS mtime_ms, COUNT(s.id) AS symbols,
              f.indexed_at AS indexed_at,
              replace(lower(f.path), '\\', '/') AS norm
         FROM files f JOIN symbols s ON s.file_id = f.id
        GROUP BY f.id, f.path, f.language, f.mtime_ms, f.indexed_at
     ) WHERE ${CANDIDATE_FILTER_SQL}
     ORDER BY mtime_ms DESC, indexed_at DESC, path ASC LIMIT 120`,
    `SELECT id, path, language, mtime_ms, 0 AS symbols FROM (
       SELECT f.id AS id, f.path AS path, COALESCE(f.language, '') AS language,
              COALESCE(f.mtime_ms, 0) AS mtime_ms, f.indexed_at AS indexed_at,
              replace(lower(f.path), '\\', '/') AS norm
         FROM files f
     ) WHERE ${CANDIDATE_FILTER_SQL}
     ORDER BY mtime_ms DESC, indexed_at DESC, path ASC LIMIT 120`,
  ];
  for (const sql of queries) {
    rows = allRows(db, sql);
    if (rows.length > 0) break;
  }
  return rows
    .filter((row) => !isTestPath(row.path) && !isExcludedSourcePath(row.path))
    .slice(0, 6)
    .map((row) => ({
      id: row.id,
      path: row.path,
      language: row.language,
      mtimeMs: row.mtime_ms,
      symbols: row.symbols,
      tests: [],
    }));
}

function buildSuggestions(db: Database.Database | null): GuidePayload['suggest'] {
  if (!db) return { task: null, files: [], tests: [] };
  const candidates = queryCandidates(db);
  if (candidates.length === 0) return { task: null, files: [], tests: [] };

  const testFiles = listTestFiles(db);
  for (const candidate of candidates) {
    const seen: string[] = [];
    for (const testPath of directTestsForFile(db, candidate.id)) {
      if (candidate.tests.length >= MAX_SUGGESTED_TESTS) break;
      if (seen.includes(testPath)) continue;
      seen.push(testPath);
      candidate.tests.push({
        path: testPath,
        why: `test_covers edge covers ${candidate.path}`,
      });
    }
    for (const testPath of testFiles) {
      if (candidate.tests.length >= MAX_SUGGESTED_TESTS) break;
      if (seen.includes(testPath) || testPath === candidate.path) continue;
      if (testMatchesSource(candidate.path, testPath)) {
        seen.push(testPath);
        candidate.tests.push({
          path: testPath,
          why: `filename matches ${candidate.path}`,
        });
      }
    }
    candidate.tests.sort((a, b) => a.path.localeCompare(b.path));
  }

  const files: GuidePayload['suggest']['files'] = candidates.slice(0, 3).map((c) => ({
    path: c.path,
    why: c.mtimeMs > 0 ? 'recent edit' : 'indexed',
    symbols: c.symbols,
    tests: c.tests.length,
  }));

  const globalTests: Array<{ path: string; why: string }> = [];
  for (const candidate of candidates.slice(0, 3)) {
    for (const test of candidate.tests) {
      if (globalTests.length >= 5) break;
      if (!globalTests.some((item) => item.path === test.path)) globalTests.push(test);
    }
  }

  const primary = candidates[0]!;
  const testPaths = primary.tests.map((test) => test.path);
  const basis =
    primary.mtimeMs > 0 ? 'Most recently edited source file' : 'Top indexed source file';
  const symbolWord = primary.symbols === 1 ? '' : 's';
  let title: string;
  let why: string;
  if (testPaths.length === 0) {
    title = `Add tests for ${primary.path}`;
    why = `${basis} (${primary.symbols} symbol${symbolWord}); no covering test found in index.`;
  } else {
    title = `Review recent changes in ${primary.path} and update its tests`;
    why = `${basis} (${primary.symbols} symbol${symbolWord}); ${testPaths.length} covering test${
      testPaths.length === 1 ? '' : 's'
    } found in index.`;
  }

  return {
    task: { title, why, files: [primary.path], tests: testPaths },
    files,
    tests: globalTests,
  };
}

function buildNextSteps(
  health: GuidePayload['health'],
  suggest: GuidePayload['suggest'],
): string[] {
  switch (health.status) {
    case 'missing':
      return [
        'Run `trace index <root>` to build the project index (or `trace add <root>` to register and index).',
        'Re-run `trace guide` after indexing to get targeted suggestions.',
      ];
    case 'empty':
      return [
        'Run `trace index <root>` or start `trace serve` to index files, then re-run `trace guide`.',
      ];
    case 'indexing':
      return ['Indexing is running; wait for it to finish, then re-run `trace guide`.'];
    case 'error': {
      const detail = health.progress?.error ?? 'unknown error';
      return [
        `Fix the indexing error (${detail}), then re-run \`trace index --force\` and \`trace guide\`.`,
      ];
    }
    default: {
      const next: string[] = [];
      const file = suggest.task?.files[0];
      if (file) {
        next.push(
          `Inspect \`${file}\` with \`trace outline ${file}\` (or MCP \`get_outline\`) before editing.`,
        );
        const tests = suggest.task?.tests ?? [];
        if (tests.length === 0) {
          next.push(`Add focused tests for \`${file}\`, then run your project's test command.`);
        } else {
          next.push(
            `Verify or update its tests: ${tests.join(', ')}, then run your project's test command.`,
          );
        }
      } else {
        next.push(
          'Use `trace search` or MCP `get_project_map` to pick a target, then re-run `trace guide`.',
        );
      }
      return next;
    }
  }
}

export async function buildProjectGuide(options: GuideBuildOptions = {}): Promise<GuidePayload> {
  const [{ default: DatabaseCtor }, globalMod, registryMod, rootMod] = await Promise.all([
    import('better-sqlite3'),
    import('../global.js'),
    import('../registry.js'),
    import('../project-root.js'),
  ]);

  let root: string;
  if (options.root) {
    root = path.resolve(options.root);
  } else if (process.env.TRACE_PROJECT_ROOT) {
    root = path.resolve(process.env.TRACE_PROJECT_ROOT);
  } else {
    try {
      root = path.resolve(rootMod.findProjectRoot(process.cwd()));
    } catch {
      root = path.resolve(process.cwd());
    }
  }

  let dbPath: string;
  if (options.db) {
    dbPath = path.resolve(options.db);
  } else if (process.env.TRACE_MCP_DB_PATH) {
    dbPath = path.resolve(process.env.TRACE_MCP_DB_PATH);
  } else {
    const entry = registryMod.getProject(root);
    dbPath = entry?.dbPath ?? globalMod.getDbPath(root);
  }
  const decisionsDbPath = options.decisionsDb
    ? path.resolve(options.decisionsDb)
    : globalMod.DECISIONS_DB_PATH;

  const now = options.now ?? Date.now();
  const generatedAt = nowIso(now);
  const name = path.basename(root) || root;

  const conn = openReadonly(DatabaseCtor, dbPath);
  const indexOpened = conn !== null;
  const openFailed = fs.existsSync(dbPath) && !indexOpened;
  const counts = conn
    ? (getRow<{
        files: number;
        symbols: number;
        edges: number;
        routes: number;
        components: number;
      }>(
        conn,
        `SELECT
           (SELECT COUNT(*) FROM files) AS files,
           (SELECT COUNT(*) FROM symbols) AS symbols,
           (SELECT COUNT(*) FROM edges) AS edges,
           (SELECT COUNT(*) FROM routes) AS routes,
           (SELECT COUNT(*) FROM components) AS components`,
      ) ?? { files: 0, symbols: 0, edges: 0, routes: 0, components: 0 })
    : { files: 0, symbols: 0, edges: 0, routes: 0, components: 0 };

  const testFiles = conn
    ? (getRow<{ n: number }>(
        conn,
        `SELECT COUNT(*) AS n FROM files
          WHERE lower(path) LIKE '%.test.%' OR lower(path) LIKE '%.spec.%'
             OR lower(path) LIKE '%/__tests__/%' OR lower(path) LIKE '__tests__/%'
             OR lower(path) LIKE 'tests/%' OR lower(path) LIKE '%/tests/%'
             OR lower(path) LIKE 'test\\_%' ESCAPE '\\'
             OR lower(path) LIKE '%/test\\_%' ESCAPE '\\'
             OR lower(path) LIKE '%\\_test.%' ESCAPE '\\'
             OR lower(path) LIKE '%\\_spec.%' ESCAPE '\\'`,
      )?.n ?? 0)
    : 0;
  const lastIndexedAt = conn
    ? (getRow<{ v: string | null }>(conn, 'SELECT MAX(indexed_at) AS v FROM files')?.v ?? null)
    : null;
  const schemaRaw = conn
    ? getRow<{ v: string }>(conn, "SELECT value AS v FROM schema_meta WHERE key = 'schema_version'")
        ?.v
    : undefined;
  const dbSchema = schemaRaw !== undefined ? Number.parseInt(schemaRaw, 10) : Number.NaN;
  const progress = conn ? readProgress(conn) : null;
  const languageRows = conn
    ? allRows<{ name: string; files: number }>(
        conn,
        `SELECT COALESCE(NULLIF(language, ''), 'unknown') AS name, COUNT(*) AS files
           FROM files GROUP BY name ORDER BY files DESC, name ASC LIMIT 12`,
      )
    : [];
  const indexFw = conn ? indexFrameworks(conn) : [];
  const edits = conn ? readRecentEdits(conn) : [];
  const decisionsInfo = readRecentDecisions(decisionsDbPath, root, generatedAt, DatabaseCtor);
  const suggestions = buildSuggestions(conn);
  if (conn) conn.close();

  const status: GuidePayload['health']['status'] = !fs.existsSync(dbPath)
    ? 'missing'
    : openFailed
      ? 'error'
      : progress?.phase === 'running'
        ? 'indexing'
        : progress?.phase === 'error'
          ? 'error'
          : counts.files === 0
            ? 'empty'
            : 'ready';

  const manifests = detectManifestFacts(root);
  const frameworks = [...indexFw];
  for (const fact of manifests.frameworks) pushFramework(frameworks, fact.name, fact.via);
  frameworks.sort(
    (a, b) =>
      a.name.toLowerCase().localeCompare(b.name.toLowerCase()) || a.name.localeCompare(b.name),
  );
  frameworks.splice(16);

  let languages: GuidePayload['languages'];
  if (languageRows.length === 0) {
    languages = [...new Set(manifests.languages)].sort().map((lang) => ({
      name: lang,
      files: 0,
      inferred: true,
    }));
  } else {
    languages = languageRows.map((row) => ({ name: row.name, files: row.files }));
  }

  const health: GuidePayload['health'] = {
    status,
    files: counts.files,
    symbols: counts.symbols,
    edges: counts.edges,
    routes: counts.routes,
    components: counts.components,
    testFiles,
    lastIndexedAt,
    progress,
  };
  if (Number.isFinite(dbSchema)) health.schemaVersion = dbSchema;

  const payload: GuidePayload = {
    schemaVersion: 1,
    generatedAt,
    project: {
      name,
      root,
      dbPath,
      indexed: indexOpened,
    },
    health,
    languages,
    frameworks,
    recent: {
      edits: edits.map((edit) => {
        const item: GuidePayload['recent']['edits'][number] = {
          path: edit.path,
          mtime: edit.mtime,
        };
        if (edit.language) item.language = edit.language;
        return item;
      }),
      decisions: decisionsInfo.decisions,
    },
    suggest: suggestions,
    next: buildNextSteps(health, suggestions),
    limits: [
      'Read-only: reads the index DB, project manifests, and decision memory; runs no tests or models.',
      'Recent edits come from indexed mtimes, not a live git status.',
    ],
    receipts: {
      indexDb: indexOpened ? dbPath : null,
      decisionsDb: decisionsInfo.receipt,
      manifests: manifests.manifests,
      readOnly: true,
      testsRun: false,
      modelsRun: false,
    },
  };
  return payload;
}

export function formatProjectGuideMarkdown(guide: GuidePayload): string {
  const lines: string[] = [];
  lines.push(`# Project guide — ${guide.project.name}`);
  lines.push(`Root: ${guide.project.root}`);
  if (['missing', 'empty', 'error'].includes(guide.health.status)) {
    lines.push(`Index: ${guide.health.status}`);
  } else {
    lines.push(
      `Index: ${guide.health.status} · ${guide.health.files} files · ${guide.health.symbols} symbols · ${guide.health.edges} edges · ${guide.health.testFiles} test files`,
    );
  }
  if (guide.health.lastIndexedAt && guide.health.status !== 'missing') {
    lines.push(`Last indexed: ${guide.health.lastIndexedAt}`);
  }
  lines.push(
    `Languages: ${
      guide.languages.length === 0
        ? '(none)'
        : guide.languages
            .map((lang) =>
              lang.inferred ? `${lang.name} (manifest)` : `${lang.name} ${lang.files}`,
            )
            .join(', ')
    }`,
  );
  lines.push(
    `Frameworks: ${
      guide.frameworks.length === 0
        ? '(none)'
        : guide.frameworks.map((fw) => (fw.via ? `${fw.name} (${fw.via})` : fw.name)).join(', ')
    }`,
  );

  lines.push('Recent edits:');
  if (guide.recent.edits.length === 0) {
    lines.push('- (none in index)');
  } else {
    for (const edit of guide.recent.edits) {
      lines.push(
        edit.language
          ? `- ${edit.path} (${edit.language}, ${edit.mtime})`
          : `- ${edit.path} (${edit.mtime})`,
      );
    }
  }

  lines.push('Recent decisions:');
  if (guide.recent.decisions.length === 0) {
    lines.push('- (none)');
  } else {
    for (const decision of guide.recent.decisions) {
      const meta = [decision.type, decision.createdAt, decision.file].filter(
        (part): part is string => Boolean(part),
      );
      lines.push(meta.length ? `- ${decision.title} (${meta.join(', ')})` : `- ${decision.title}`);
    }
  }

  if (guide.suggest.task) {
    lines.push(`Suggested task: ${guide.suggest.task.title}`);
    lines.push(`  why: ${guide.suggest.task.why}`);
    lines.push(
      `  files: ${guide.suggest.task.files.length ? guide.suggest.task.files.join(', ') : '(none)'}`,
    );
    lines.push(
      `  tests: ${
        guide.suggest.task.tests.length ? guide.suggest.task.tests.join(', ') : '(none in index)'
      }`,
    );
  } else {
    lines.push('Suggested task: (none)');
  }

  lines.push('Next steps:');
  if (guide.next.length === 0) lines.push('- (none)');
  else for (const step of guide.next) lines.push(`- ${step}`);
  lines.push('Read-only guide — no tests or models were run.');
  return lines.join('\n');
}

export function renderGuide(guide: GuidePayload, jsonOutput: boolean, compact: boolean): string {
  if (compact) return JSON.stringify(guide);
  if (jsonOutput) return JSON.stringify(guide, null, 2);
  return formatProjectGuideMarkdown(guide);
}

export async function runGuideCommand(options: GuideCliOptions = {}): Promise<GuidePayload> {
  const guide = await buildProjectGuide({
    root: options.root,
    db: options.db,
    // deterministic now? CLI uses real clock (test seam goes through buildProjectGuide)
  });
  const compact = Boolean(options.compact || options.compactJson);
  const jsonOutput = Boolean(options.json || compact);
  process.stdout.write(`${renderGuide(guide, jsonOutput, compact)}\n`);
  return guide;
}

export const guideCommand = new Command('guide')
  .description(
    'Read-only project guide: index health, languages, frameworks, recent edits/decisions, suggested next steps',
  )
  .option(
    '--root <path>',
    'Project root (default: $TRACE_PROJECT_ROOT, detected project root, or cwd)',
  )
  .option('--db <path>', 'SQLite database path')
  .option('--json', 'Output the guide as JSON')
  .option('--compact', 'Output minified JSON (implies --json)')
  .option('--compact-json', 'Alias for --compact')
  .action(async (opts: GuideCliOptions) => {
    await runGuideCommand(opts);
  });
