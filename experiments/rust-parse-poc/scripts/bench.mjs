#!/usr/bin/env node
// Runs the Rust parsing/indexing PoC against a deterministic 300-file corpus
// and records cold / incremental / sync timings, RSS, and DB size.
//
// Usage: node scripts/bench.mjs [--binary PATH] [--out FILE]
//                              [--cold-runs N] [--inc-runs N] [--sync-runs N]
//                              [--skip-full-src] [--keep-tmp]

import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const CRATE_DIR = path.resolve(SCRIPT_DIR, '..');
const REPO_ROOT = path.resolve(CRATE_DIR, '..', '..');

function parseArgs(argv) {
  const out = {
    binary: path.join(CRATE_DIR, 'target', 'release', 'rust-parse-poc'),
    out: path.join(CRATE_DIR, 'results', 'measurements.json'),
    coldRuns: 5,
    incRuns: 5,
    syncRuns: 3,
    fullSrcRuns: 3,
    skipFullSrc: false,
    keepTmp: false,
  };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--binary') out.binary = path.resolve(argv[++i]);
    else if (a === '--out') out.out = path.resolve(argv[++i]);
    else if (a === '--cold-runs') out.coldRuns = Number(argv[++i]);
    else if (a === '--inc-runs') out.incRuns = Number(argv[++i]);
    else if (a === '--sync-runs') out.syncRuns = Number(argv[++i]);
    else if (a === '--full-src-runs') out.fullSrcRuns = Number(argv[++i]);
    else if (a === '--skip-full-src') out.skipFullSrc = true;
    else if (a === '--keep-tmp') out.keepTmp = true;
    else if (a === '--help' || a === '-h') {
      console.log(
        'node scripts/bench.mjs [--binary PATH] [--out FILE] [--cold-runs N] [--inc-runs N] [--sync-runs N] [--skip-full-src] [--keep-tmp]',
      );
      process.exit(0);
    } else throw new Error(`unknown arg: ${a}`);
  }
  return out;
}

const OPTS = parseArgs(process.argv.slice(2));
if (!fs.existsSync(OPTS.binary)) {
  throw new Error(`binary not found: ${OPTS.binary}\nrun: cargo build --release`);
}

function sh(cmd, args, opts = {}) {
  const res = spawnSync(cmd, args, { encoding: 'utf8', maxBuffer: 128 * 1024 * 1024, ...opts });
  if (res.status !== 0) {
    throw new Error(`${cmd} ${args.join(' ')} failed (${res.status})\n${res.stderr}`);
  }
  return res;
}

function runBinary(args) {
  const t0 = process.hrtime.bigint();
  const res = spawnSync(OPTS.binary, args, { encoding: 'utf8', maxBuffer: 128 * 1024 * 1024 });
  const wall = Number(process.hrtime.bigint() - t0) / 1e6;
  if (res.status !== 0) {
    throw new Error(`rust-parse-poc ${args.join(' ')} failed (${res.status})\n${res.stderr}`);
  }
  return { json: JSON.parse(res.stdout), externalWallMs: round(wall, 3) };
}

function round(n, d = 3) {
  const f = 10 ** d;
  return Math.round(n * f) / f;
}

function median(values) {
  const s = [...values].sort((a, b) => a - b);
  if (!s.length) return null;
  const mid = Math.floor(s.length / 2);
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
}

function summarize(values, digits = 3) {
  const clean = values.filter((v) => typeof v === 'number' && Number.isFinite(v));
  if (!clean.length) return null;
  return {
    n: clean.length,
    min: round(Math.min(...clean), digits),
    median: round(median(clean), digits),
    mean: round(clean.reduce((a, b) => a + b, 0) / clean.length, digits),
    max: round(Math.max(...clean), digits),
  };
}

function parseManifest(manifestPath) {
  const lines = fs.readFileSync(manifestPath, 'utf8').trim().split('\n');
  return lines.map((line) => {
    const m = /^([0-9a-f]{64})\s+(.+)$/.exec(line.trim());
    if (!m) throw new Error(`bad manifest line: ${line}`);
    return { sha256: m[1], rel: m[2] };
  });
}

function pickBySize(files, corpusDir, predicate) {
  const candidates = files
    .filter(predicate)
    .map((f) => ({ rel: f.rel, size: fs.statSync(path.join(corpusDir, f.rel)).size }))
    .sort((a, b) => a.size - b.size || a.rel.localeCompare(b.rel));
  if (!candidates.length) throw new Error('no candidate files for selection');
  return candidates[Math.floor(candidates.length / 2)];
}

function appendProbe(filePath, text) {
  const cur = fs.readFileSync(filePath, 'utf8');
  const prefix = cur.endsWith('\n') ? '\n' : '\n\n';
  fs.appendFileSync(filePath, `${prefix}${text}\n`);
}

function assertVerification(json, { expectedFiles, expectedSymbols } = {}) {
  const label = `${json.mode ?? 'run'}${json.file ? ` (${json.file})` : ''}`;
  const v = json.verification;
  if (!v) throw new Error(`${label}: missing verification object`);
  if (v.quick_check !== 'ok') throw new Error(`${label}: PRAGMA quick_check=${v.quick_check}`);
  if (v.db_fts_rows !== v.db_symbols) {
    throw new Error(`${label}: db_fts_rows ${v.db_fts_rows} != db_symbols ${v.db_symbols}`);
  }
  if (v.db_symbols > 0 && !(v.fts_probe_hits > 0)) {
    throw new Error(
      `${label}: FTS MATCH probe for ${v.fts_probe_name} had ${v.fts_probe_hits} hits`,
    );
  }
  if (v.db_files < 0 || v.db_symbols < 0 || v.db_fts_rows < 0 || v.fts_probe_hits < 0) {
    throw new Error(`${label}: negative verification sentinel: ${JSON.stringify(v)}`);
  }
  if (json.mode === 'index') {
    if (json.file_count !== v.db_files) {
      throw new Error(`${label}: file_count ${json.file_count} != db_files ${v.db_files}`);
    }
    if (json.symbol_count !== v.db_symbols) {
      throw new Error(`${label}: symbol_count ${json.symbol_count} != db_symbols ${v.db_symbols}`);
    }
  }
  if (expectedFiles !== undefined && v.db_files !== expectedFiles) {
    throw new Error(`${label}: db_files ${v.db_files}, expected ${expectedFiles}`);
  }
  if (expectedSymbols !== undefined && v.db_symbols !== expectedSymbols) {
    throw new Error(`${label}: db_symbols ${v.db_symbols}, expected ${expectedSymbols}`);
  }
  return v;
}

function summarizeCold(runs) {
  return {
    internal_total_ms: summarize(runs.map((r) => r.timings_ms.total_ms)),
    internal_process_ms: summarize(runs.map((r) => r.timings_ms.process_ms)),
    external_wall_ms: summarize(runs.map((r) => r.external_wall_ms)),
    discovery_ms: summarize(runs.map((r) => r.timings_ms.discovery_ms)),
    schema_ms: summarize(runs.map((r) => r.timings_ms.schema_ms)),
    read_ms: summarize(runs.map((r) => r.timings_ms.read_ms)),
    hash_ms: summarize(runs.map((r) => r.timings_ms.hash_ms)),
    parse_ms: summarize(runs.map((r) => r.timings_ms.parse_ms)),
    extract_ms: summarize(runs.map((r) => r.timings_ms.extract_ms)),
    persist_ms: summarize(runs.map((r) => r.timings_ms.persist_ms)),
    commit_ms: summarize(runs.map((r) => r.timings_ms.commit_ms)),
    checkpoint_ms: summarize(runs.map((r) => r.timings_ms.checkpoint_ms)),
    peak_rss_bytes: summarize(runs.map((r) => r.peak_rss_bytes)),
    db_main_bytes: summarize(runs.map((r) => r.db_size_after_checkpoint.main_bytes)),
    db_wal_before_checkpoint_bytes: summarize(
      runs.map((r) => r.db_size_before_checkpoint.wal_bytes),
    ),
  };
}

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'rust-parse-poc-bench-'));
const corpus = path.join(tmp, 'corpus');
const corpusLog = sh('bash', [
  path.join(SCRIPT_DIR, 'make-corpus.sh'),
  REPO_ROOT,
  corpus,
]).stdout.trim();
const manifestPath = `${corpus}.sha256`;
const manifest = parseManifest(manifestPath);
const manifestDigest = crypto
  .createHash('sha256')
  .update(fs.readFileSync(manifestPath))
  .digest('hex');

const metadata = {
  generated_at: new Date().toISOString(),
  node: process.version,
  binary: OPTS.binary,
  binary_sha256: crypto.createHash('sha256').update(fs.readFileSync(OPTS.binary)).digest('hex'),
  hardware: {
    platform: process.platform,
    arch: process.arch,
    release: os.release(),
    cpu_model: os.cpus()[0]?.model ?? 'unknown',
    logical_cpus: os.cpus().length,
    total_mem_bytes: os.totalmem(),
  },
  corpus: {
    path: corpus,
    file_count: manifest.length,
    manifest_digest_sha256: manifestDigest,
    builder_stdout: corpusLog.split('\n'),
  },
};

// ---------------------------------------------------------------------------
// 1. Cold index (fresh DB each run)
// ---------------------------------------------------------------------------
const coldRuns = [];
for (let i = 0; i < OPTS.coldRuns; i++) {
  const db = path.join(tmp, `cold-${i}.db`);
  const { json, externalWallMs } = runBinary(['index', '--corpus', corpus, '--db', db]);
  assertVerification(json, { expectedFiles: manifest.length });
  coldRuns.push({ run: i, external_wall_ms: externalWallMs, ...json });
  console.error(
    `cold run ${i + 1}/${OPTS.coldRuns}: total=${json.timings_ms.total_ms.toFixed(2)}ms process=${json.timings_ms.process_ms.toFixed(2)}ms wall=${externalWallMs.toFixed(2)}ms rss=${(json.peak_rss_bytes / 1048576).toFixed(2)}MB`,
  );
}
const coldExpectedSymbols = coldRuns[0].verification.db_symbols;
for (const run of coldRuns) {
  assertVerification(run, { expectedFiles: manifest.length, expectedSymbols: coldExpectedSymbols });
}
const coldSummary = summarizeCold(coldRuns);
const latestCold = coldRuns[coldRuns.length - 1];
const baseDb = path.join(tmp, `cold-${OPTS.coldRuns - 1}.db`);

// Cross-check getrusage RSS with /usr/bin/time -l (one extra cold run).
const rssDb = path.join(tmp, 'rss-check.db');
const rssStarted = process.hrtime.bigint();
const timed = spawnSync(
  '/usr/bin/time',
  ['-l', OPTS.binary, 'index', '--corpus', corpus, '--db', rssDb],
  {
    encoding: 'utf8',
    maxBuffer: 128 * 1024 * 1024,
  },
);
const rssWall = Number(process.hrtime.bigint() - rssStarted) / 1e6;
if (timed.status !== 0) throw new Error(`/usr/bin/time -l failed: ${timed.stderr}`);
const rssJson = JSON.parse(timed.stdout);
assertVerification(rssJson, {
  expectedFiles: manifest.length,
  expectedSymbols: coldExpectedSymbols,
});
const rssMatch = /(\d+)\s+maximum resident set size/i.exec(timed.stderr);
if (!rssMatch) {
  throw new Error(`could not parse maximum resident set size from /usr/bin/time -l`);
}
const rssCrosscheck = {
  external_wall_ms: round(rssWall, 3),
  getrusage_peak_rss_bytes: rssJson.peak_rss_bytes,
  time_l_maxrss_bytes: Number(rssMatch[1]),
};
if (rssCrosscheck.time_l_maxrss_bytes !== rssCrosscheck.getrusage_peak_rss_bytes) {
  throw new Error(
    `RSS cross-check mismatch: getrusage=${rssCrosscheck.getrusage_peak_rss_bytes}, time_l=${rssCrosscheck.time_l_maxrss_bytes}`,
  );
}

// ---------------------------------------------------------------------------
// 2. Incremental 1-file update (targeted path, warm DB)
// ---------------------------------------------------------------------------
const tsFiles = manifest.filter((f) => f.rel.endsWith('.ts'));
const incTarget = pickBySize(tsFiles, corpus, (f) => f.rel.startsWith('src/'));
const incTargetAbs = path.join(corpus, incTarget.rel);

const incrementalRuns = [];
let expectedSymbols = latestCold.verification.db_symbols;
for (let i = 0; i < OPTS.incRuns; i++) {
  appendProbe(incTargetAbs, `export function __poc_inc_probe_${i}(): number { return ${i}; }`);
  const { json, externalWallMs } = runBinary([
    'incremental',
    '--corpus',
    corpus,
    '--db',
    baseDb,
    '--file',
    incTarget.rel,
  ]);
  if (json.changed !== true) throw new Error(`incremental run ${i} did not detect change`);
  const expected = expectedSymbols + 1;
  assertVerification(json, { expectedFiles: manifest.length, expectedSymbols: expected });
  expectedSymbols = expected;
  incrementalRuns.push({
    run: i,
    target: incTarget.rel,
    target_bytes_before: incTarget.size,
    external_wall_ms: externalWallMs,
    ...json,
  });
  console.error(
    `incremental run ${i + 1}/${OPTS.incRuns}: total=${json.timings_ms.total_ms.toFixed(3)}ms process=${json.timings_ms.process_ms.toFixed(3)}ms wall=${externalWallMs.toFixed(3)}ms parse=${json.timings_ms.parse_ms.toFixed(3)}ms persist=${json.timings_ms.persist_ms.toFixed(3)}ms`,
  );
}
const incrementalSummary = {
  internal_total_ms: summarize(incrementalRuns.map((r) => r.timings_ms.total_ms)),
  internal_process_ms: summarize(incrementalRuns.map((r) => r.timings_ms.process_ms)),
  external_wall_ms: summarize(incrementalRuns.map((r) => r.external_wall_ms)),
  read_ms: summarize(incrementalRuns.map((r) => r.timings_ms.read_ms)),
  hash_ms: summarize(incrementalRuns.map((r) => r.timings_ms.hash_ms)),
  parse_ms: summarize(incrementalRuns.map((r) => r.timings_ms.parse_ms)),
  extract_ms: summarize(incrementalRuns.map((r) => r.timings_ms.extract_ms)),
  persist_ms: summarize(incrementalRuns.map((r) => r.timings_ms.persist_ms)),
  commit_ms: summarize(incrementalRuns.map((r) => r.timings_ms.commit_ms)),
  checkpoint_ms: summarize(incrementalRuns.map((r) => r.timings_ms.checkpoint_ms)),
  peak_rss_bytes: summarize(incrementalRuns.map((r) => r.peak_rss_bytes)),
};

// No-op incremental (hash unchanged -> no parse/write).
const noopRun = runBinary([
  'incremental',
  '--corpus',
  corpus,
  '--db',
  baseDb,
  '--file',
  incTarget.rel,
]);
if (noopRun.json.changed !== false) throw new Error('noop incremental unexpectedly changed');
assertVerification(noopRun.json, { expectedFiles: manifest.length, expectedSymbols });

// Extra one-shot language probes (PHP + JS) to exercise all grammars on write path.
const extraLanguageProbes = [];
for (const [label, predicate, probeText] of [
  [
    'php',
    (f) =>
      f.rel.endsWith('.php') &&
      !fs.readFileSync(path.join(corpus, f.rel), 'utf8').trimEnd().endsWith('?>'),
    'function __poc_php_probe(): void {}',
  ],
  ['javascript', (f) => f.rel.endsWith('.mjs'), 'function __poc_js_probe() { return 1; }'],
]) {
  const picked = pickBySize(manifest, corpus, predicate);
  const abs = path.join(corpus, picked.rel);
  appendProbe(abs, probeText);
  const { json, externalWallMs } = runBinary([
    'incremental',
    '--corpus',
    corpus,
    '--db',
    baseDb,
    '--file',
    picked.rel,
  ]);
  if (json.changed !== true) throw new Error(`incremental ${label} probe did not detect change`);
  const expected = expectedSymbols + 1;
  assertVerification(json, { expectedFiles: manifest.length, expectedSymbols: expected });
  expectedSymbols = expected;
  extraLanguageProbes.push({
    label,
    target: picked.rel,
    external_wall_ms: externalWallMs,
    ...json,
  });
  console.error(
    `incremental ${label} probe: changed=${json.changed} total=${json.timings_ms.total_ms.toFixed(3)}ms wall=${externalWallMs.toFixed(3)}ms symbols=${json.symbol_count}`,
  );
}

// ---------------------------------------------------------------------------
// 3. Full-corpus hash-gate sync (what a watcher path pays if it scans hashes)
// ---------------------------------------------------------------------------
const syncNoChangeRuns = [];
for (let i = 0; i < OPTS.syncRuns; i++) {
  const { json, externalWallMs } = runBinary(['sync', '--corpus', corpus, '--db', baseDb]);
  if (json.changed_files !== 0)
    throw new Error(`sync no-change run ${i} saw ${json.changed_files} changed files`);
  if (json.deleted_files !== 0)
    throw new Error(`sync no-change run ${i} saw ${json.deleted_files} deleted files`);
  assertVerification(json, { expectedFiles: manifest.length, expectedSymbols });
  syncNoChangeRuns.push({ run: i, external_wall_ms: externalWallMs, ...json });
}
const syncNoChangeSummary = {
  internal_total_ms: summarize(syncNoChangeRuns.map((r) => r.timings_ms.total_ms)),
  external_wall_ms: summarize(syncNoChangeRuns.map((r) => r.external_wall_ms)),
  discovery_ms: summarize(syncNoChangeRuns.map((r) => r.timings_ms.discovery_ms)),
  scan_read_ms: summarize(syncNoChangeRuns.map((r) => r.timings_ms.scan_read_ms)),
  scan_hash_ms: summarize(syncNoChangeRuns.map((r) => r.timings_ms.scan_hash_ms)),
  reread_ms: summarize(syncNoChangeRuns.map((r) => r.timings_ms.reread_ms)),
  prune_ms: summarize(syncNoChangeRuns.map((r) => r.timings_ms.prune_ms)),
  peak_rss_bytes: summarize(syncNoChangeRuns.map((r) => r.peak_rss_bytes)),
};

const syncOneChangeRuns = [];
for (let i = 0; i < OPTS.syncRuns; i++) {
  appendProbe(incTargetAbs, `export function __poc_sync_probe_${i}(): number { return ${i}; }`);
  const { json, externalWallMs } = runBinary(['sync', '--corpus', corpus, '--db', baseDb]);
  if (json.changed_files !== 1)
    throw new Error(`sync 1-change run ${i} saw ${json.changed_files} changed files`);
  if (json.deleted_files !== 0)
    throw new Error(`sync 1-change run ${i} saw ${json.deleted_files} deleted files`);
  const expected = expectedSymbols + 1;
  assertVerification(json, { expectedFiles: manifest.length, expectedSymbols: expected });
  expectedSymbols = expected;
  syncOneChangeRuns.push({ run: i, external_wall_ms: externalWallMs, ...json });
}
const syncOneChangeSummary = {
  internal_total_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.total_ms)),
  external_wall_ms: summarize(syncOneChangeRuns.map((r) => r.external_wall_ms)),
  discovery_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.discovery_ms)),
  scan_read_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.scan_read_ms)),
  scan_hash_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.scan_hash_ms)),
  reread_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.reread_ms)),
  prune_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.prune_ms)),
  parse_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.parse_ms)),
  extract_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.extract_ms)),
  persist_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.persist_ms)),
  commit_ms: summarize(syncOneChangeRuns.map((r) => r.timings_ms.commit_ms)),
  peak_rss_bytes: summarize(syncOneChangeRuns.map((r) => r.peak_rss_bytes)),
};

// Deletion test: remove a corpus file with symbols, sync must prune it and its
// symbols (FTS triggers included), and a following sync must be a no-op.
const deleteTarget = pickBySize(
  manifest.filter((f) => f.rel !== incTarget.rel),
  corpus,
  (f) => f.rel.endsWith('.ts') && f.rel.startsWith('src/'),
);
fs.rmSync(path.join(corpus, deleteTarget.rel));
const deleteResult = runBinary(['sync', '--corpus', corpus, '--db', baseDb]);
const deleteJson = deleteResult.json;
if (deleteJson.changed_files !== 0) {
  throw new Error(`sync delete run saw ${deleteJson.changed_files} changed files`);
}
if (deleteJson.deleted_files !== 1) {
  throw new Error(`sync delete run saw ${deleteJson.deleted_files} deleted files`);
}
if (!deleteJson.deleted_paths.includes(deleteTarget.rel)) {
  throw new Error(`sync delete run did not report ${deleteTarget.rel}`);
}
if (!(deleteJson.deleted_symbols > 0)) {
  throw new Error(`sync delete run pruned no symbols for ${deleteTarget.rel}`);
}
const afterDeleteFiles = manifest.length - 1;
const afterDeleteSymbols = expectedSymbols - deleteJson.deleted_symbols;
assertVerification(deleteJson, {
  expectedFiles: afterDeleteFiles,
  expectedSymbols: afterDeleteSymbols,
});
expectedSymbols = afterDeleteSymbols;
const syncDeleteRun = {
  run: 0,
  target: deleteTarget.rel,
  target_bytes: deleteTarget.size,
  external_wall_ms: deleteResult.externalWallMs,
  ...deleteJson,
};
const followupDeleteResult = runBinary(['sync', '--corpus', corpus, '--db', baseDb]);
if (
  followupDeleteResult.json.changed_files !== 0 ||
  followupDeleteResult.json.deleted_files !== 0
) {
  throw new Error('sync after delete was not a no-op');
}
assertVerification(followupDeleteResult.json, {
  expectedFiles: afterDeleteFiles,
  expectedSymbols: afterDeleteSymbols,
});
const syncDeleteFollowupRun = {
  external_wall_ms: followupDeleteResult.externalWallMs,
  ...followupDeleteResult.json,
};

// ---------------------------------------------------------------------------
// 4. Secondary: all TS files under src/ (1115 files) for per-file scaling
// ---------------------------------------------------------------------------
let fullSrc = null;
if (!OPTS.skipFullSrc) {
  const fullDir = path.join(tmp, 'full-src');
  fs.mkdirSync(fullDir, { recursive: true });
  const listOut = sh('bash', [
    '-lc',
    `cd ${JSON.stringify(REPO_ROOT)} && find src -type f -name '*.ts' | LC_ALL=C sort`,
  ])
    .stdout.trim()
    .split('\n')
    .filter(Boolean);
  for (const rel of listOut) {
    const dest = path.join(fullDir, rel);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.copyFileSync(path.join(REPO_ROOT, rel), dest);
  }
  const fullRuns = [];
  for (let i = 0; i < OPTS.fullSrcRuns; i++) {
    const db = path.join(tmp, `full-src-${i}.db`);
    const { json, externalWallMs } = runBinary(['index', '--corpus', fullDir, '--db', db]);
    assertVerification(json, { expectedFiles: listOut.length });
    fullRuns.push({ run: i, external_wall_ms: externalWallMs, ...json });
    console.error(
      `full-src cold run ${i + 1}/${OPTS.fullSrcRuns}: files=${json.file_count} total=${json.timings_ms.total_ms.toFixed(1)}ms process=${json.timings_ms.process_ms.toFixed(1)}ms wall=${externalWallMs.toFixed(1)}ms rss=${(json.peak_rss_bytes / 1048576).toFixed(2)}MB`,
    );
  }
  const fullExpectedSymbols = fullRuns[0].verification.db_symbols;
  for (const run of fullRuns) {
    assertVerification(run, {
      expectedFiles: listOut.length,
      expectedSymbols: fullExpectedSymbols,
    });
  }
  fullSrc = {
    file_count: listOut.length,
    source: 'src/**/*.ts',
    runs: fullRuns,
    summary: summarizeCold(fullRuns),
  };
}

const result = {
  ...metadata,
  cold_runs: coldRuns,
  cold_summary: coldSummary,
  cold_verification: latestCold.verification,
  cold_composition: {
    by_language: latestCold.by_language,
    by_kind: latestCold.by_kind,
    total_bytes: latestCold.total_bytes,
    symbol_count: latestCold.symbol_count,
    parse_error_files: latestCold.parse_error_files,
    parse_error_paths: latestCold.parse_error_paths,
    symbol_id_collisions: latestCold.symbol_id_collisions,
  },
  rss_crosscheck: rssCrosscheck,
  incremental_target: { rel: incTarget.rel, bytes: incTarget.size, language: 'typescript' },
  incremental_runs: incrementalRuns,
  incremental_summary: incrementalSummary,
  incremental_noop_run: noopRun.json,
  incremental_other_language_probes: extraLanguageProbes,
  sync_no_change_runs: syncNoChangeRuns,
  sync_no_change_summary: syncNoChangeSummary,
  sync_one_change_runs: syncOneChangeRuns,
  sync_one_change_summary: syncOneChangeSummary,
  sync_delete_run: syncDeleteRun,
  sync_delete_followup_run: syncDeleteFollowupRun,
  full_src: fullSrc,
  final_verification: syncOneChangeRuns[syncOneChangeRuns.length - 1].verification,
  db_size_final: {
    main_bytes: syncOneChangeRuns[syncOneChangeRuns.length - 1].db_size_after_checkpoint.main_bytes,
    wal_bytes: syncOneChangeRuns[syncOneChangeRuns.length - 1].db_size_after_checkpoint.wal_bytes,
  },
};

fs.mkdirSync(path.dirname(OPTS.out), { recursive: true });
fs.writeFileSync(OPTS.out, JSON.stringify(result, null, 2) + '\n');

function fmtMs(stat) {
  if (!stat) return 'n/a';
  const { median, min, max } = stat;
  return `${median.toFixed(2)} (min ${min.toFixed(2)}, max ${max.toFixed(2)})`;
}
function fmtMb(stat) {
  if (!stat) return 'n/a';
  return `${(stat.median / 1048576).toFixed(2)} MB (min ${(stat.min / 1048576).toFixed(2)}, max ${(stat.max / 1048576).toFixed(2)})`;
}

const summaryLines = [
  '# Rust parse PoC — measured summary',
  '',
  `Generated: ${result.generated_at}`,
  `Corpus: ${result.corpus.file_count} files, ${latestCold.total_bytes} bytes, digest ${manifestDigest}`,
  `Files: ${latestCold.file_count}, symbols: ${latestCold.symbol_count}, parse-error files: ${latestCold.parse_error_files}`,
  `DB size after checkpoint: ${(latestCold.db_size_after_checkpoint.main_bytes / 1024).toFixed(1)} KiB`,
  '',
  '| Metric | Cold index (median, min, max) |',
  '|---|---|',
  `| Internal total | ${fmtMs(coldSummary.internal_total_ms)} ms |`,
  `| Internal process | ${fmtMs(coldSummary.internal_process_ms)} ms |`,
  `| External wall | ${fmtMs(coldSummary.external_wall_ms)} ms |`,
  `| Parse | ${fmtMs(coldSummary.parse_ms)} ms |`,
  `| Extract | ${fmtMs(coldSummary.extract_ms)} ms |`,
  `| Persist (SQLite+FTS triggers) | ${fmtMs(coldSummary.persist_ms)} ms |`,
  `| Commit | ${fmtMs(coldSummary.commit_ms)} ms |`,
  `| Peak RSS | ${fmtMb(coldSummary.peak_rss_bytes)} |`,
  '',
  `Incremental 1-file (${incTarget.rel}, ${incTarget.size} bytes): total ${fmtMs(incrementalSummary.internal_total_ms)} ms; external wall ${fmtMs(incrementalSummary.external_wall_ms)} ms; peak RSS ${fmtMb(incrementalSummary.peak_rss_bytes)}`,
  '',
  `No-op incremental: total ${noopRun.json.timings_ms.total_ms.toFixed(3)} ms, changed=${noopRun.json.changed}`,
  '',
  `Sync 0 changes: total ${fmtMs(syncNoChangeSummary.internal_total_ms)} ms; scan read ${fmtMs(syncNoChangeSummary.scan_read_ms)} ms; scan hash ${fmtMs(syncNoChangeSummary.scan_hash_ms)} ms`,
  `Sync 1 change: total ${fmtMs(syncOneChangeSummary.internal_total_ms)} ms; external wall ${fmtMs(syncOneChangeSummary.external_wall_ms)} ms; reread ${fmtMs(syncOneChangeSummary.reread_ms)} ms; parse ${fmtMs(syncOneChangeSummary.parse_ms)} ms; persist ${fmtMs(syncOneChangeSummary.persist_ms)} ms`,
  `Sync delete (${syncDeleteRun.target}): deleted ${syncDeleteRun.deleted_files} file, ${syncDeleteRun.deleted_symbols} symbols, total ${syncDeleteRun.timings_ms.total_ms.toFixed(2)} ms; follow-up sync changed=${syncDeleteFollowupRun.changed_files} deleted=${syncDeleteFollowupRun.deleted_files}`,
  `Verification: every run asserted quick_check=ok, db_fts_rows==db_symbols, FTS MATCH probe >0, expected db_files/db_symbols`,
];
if (fullSrc) {
  summaryLines.push(
    '',
    `Full src/**/*.ts (${fullSrc.file_count} files): total ${fmtMs(fullSrc.summary.internal_total_ms)} ms; parse ${fmtMs(fullSrc.summary.parse_ms)} ms; persist ${fmtMs(fullSrc.summary.persist_ms)} ms; peak RSS ${fmtMb(fullSrc.summary.peak_rss_bytes)}; DB ${(fullSrc.runs[0].db_size_after_checkpoint.main_bytes / 1024).toFixed(1)} KiB; symbols ${fullSrc.runs[0].symbol_count}`,
  );
}
summaryLines.push('', `Full measurements: ${OPTS.out}`);
const summary = summaryLines.join('\n') + '\n';
fs.writeFileSync(path.join(path.dirname(OPTS.out), 'summary.md'), summary);
console.log(summary);

if (!OPTS.keepTmp) {
  fs.rmSync(tmp, { recursive: true, force: true });
} else {
  console.log(`kept temp dir: ${tmp}`);
}
