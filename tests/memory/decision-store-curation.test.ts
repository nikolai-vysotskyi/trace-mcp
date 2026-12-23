/**
 * DecisionStore curation operations tests (Wave 5).
 *
 * Covers persistence semantics of the additive curation methods:
 *   - findNearDuplicateDecisions / mergeNearDuplicateDecisions (dry-run vs
 *     apply, content + tag merge, invalidation-not-deletion, idempotency)
 *   - findContradictions / resolveContradictions (dry-run default, manual and
 *     approved rows protected unless include_manual)
 *   - findStaleDecisions (low confidence, low quality, invalid link,
 *     superseded, opt-in aged reporting)
 *   - queryDecisions({ curate: true }) vs the legacy default contract
 *   - wake-up surface: duplicates / stale / contradicted losers withheld
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { decisionsForImpact } from '../../src/memory/enrichment.js';
import { DecisionStore } from '../../src/memory/decision-store.js';
import { assembleWakeUp, assembleWakeUpSplit } from '../../src/memory/wake-up.js';

const PROJECT = '/projects/curation-fixture';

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

const MYSQL_CONTENT =
  'We chose MySQL because the team already operates it and its JSON column type ' +
  'is adequate for our profile payloads. This keeps the operational surface ' +
  'smaller than adding PostgreSQL for the same workload.';

describe('DecisionStore curation operations', () => {
  let store: DecisionStore;
  let dbPath: string;

  beforeEach(() => {
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'decision-curation-'));
    dbPath = path.join(tmpDir, 'decisions.db');
    store = new DecisionStore(dbPath);
  });

  afterEach(() => {
    store.close();
    fs.rmSync(path.dirname(dbPath), { recursive: true, force: true });
  });

  function seedRedisGroup(): { canonicalId: number; duplicateId: number } {
    const canonical = store.addDecision({
      title: 'Use Redis for session cache',
      content: REDIS_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      tags: ['caching', 'sessions'],
      source: 'manual',
    });
    const duplicate = store.addDecision({
      title: 'Use Redis for the session cache layer',
      content: `${REDIS_CONTENT} TTL expiry keeps sessions bounded.`,
      type: 'tech_choice',
      project_root: PROJECT,
      tags: ['caching', 'ttl'],
      source: 'mined',
      confidence: 0.82,
    });
    return { canonicalId: canonical.id, duplicateId: duplicate.id };
  }

  function seedContradiction(): { winnerId: number; loserId: number } {
    const winner = store.addDecision({
      title: 'Use PostgreSQL for JSONB support',
      content: POSTGRES_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      tags: ['database'],
      source: 'manual',
    });
    const loser = store.addDecision({
      title: 'Use MySQL for JSONB support',
      content: MYSQL_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      tags: ['database'],
      source: 'mined',
      confidence: 0.55,
    });
    return { winnerId: winner.id, loserId: loser.id };
  }

  // ── Near-duplicate merge ───────────────────────────────────────────

  it('groups near-duplicates under the canonical row and never mixes types', () => {
    const { canonicalId, duplicateId } = seedRedisGroup();
    // Same title but a different decision type must not join the group.
    store.addDecision({
      title: 'Use Redis for session cache',
      content: REDIS_CONTENT,
      type: 'convention',
      project_root: PROJECT,
      source: 'manual',
    });
    const groups = store.findNearDuplicateDecisions({ project_root: PROJECT });
    expect(groups).toHaveLength(1);
    expect(groups[0].keepId).toBe(canonicalId);
    expect(groups[0].duplicateIds).toEqual([duplicateId]);
  });

  it('merge defaults to a dry-run preview without mutating rows', () => {
    const { canonicalId, duplicateId } = seedRedisGroup();
    const before = store.getDecision(canonicalId)!;
    const result = store.mergeNearDuplicateDecisions({ project_root: PROJECT });
    expect(result.dry_run).toBe(true);
    expect(result.groups).toBe(1);
    expect(result.merged_groups).toBe(1);
    expect(result.invalidated).toBe(1);
    expect(result.actions[0]).toMatchObject({
      keep_id: canonicalId,
      duplicate_ids: [duplicateId],
      applied: false,
      content_changed: true,
      tags_changed: true,
    });
    // Nothing written.
    expect(store.getDecision(duplicateId)!.valid_until).toBeNull();
    expect(store.getDecision(canonicalId)!.content).toBe(before.content);
    expect(store.getDecision(canonicalId)!.tags).toBe(before.tags);
  });

  it('merge applies content + tag union and invalidates duplicates without deleting history', () => {
    const { canonicalId, duplicateId } = seedRedisGroup();
    const result = store.mergeNearDuplicateDecisions({ project_root: PROJECT, dry_run: false });
    expect(result.dry_run).toBe(false);
    expect(result.groups).toBe(1);
    expect(result.merged_groups).toBe(1);
    expect(result.invalidated).toBe(1);
    expect(result.actions[0].applied).toBe(true);

    const canonical = store.getDecision(canonicalId)!;
    expect(canonical.valid_until).toBeNull();
    expect(canonical.content).toContain('TTL expiry keeps sessions bounded.');
    // Merged sentence not duplicated.
    expect(canonical.content.match(/shared session cache/g)).toHaveLength(1);
    expect(JSON.parse(canonical.tags!)).toEqual(['caching', 'sessions', 'ttl']);

    const duplicate = store.getDecision(duplicateId)!;
    expect(duplicate).toBeDefined(); // history preserved
    expect(duplicate.valid_until).not.toBeNull();
    // Still queryable with include_invalidated.
    const all = store.queryDecisions({ project_root: PROJECT, include_invalidated: true });
    expect(all.map((r) => r.id)).toContain(duplicateId);
  });

  it('merge is idempotent on a second run', () => {
    const { canonicalId } = seedRedisGroup();
    const first = store.mergeNearDuplicateDecisions({ project_root: PROJECT, dry_run: false });
    expect(first.merged_groups).toBe(1);

    const second = store.mergeNearDuplicateDecisions({ project_root: PROJECT, dry_run: false });
    expect(second.groups).toBe(0);
    expect(second.merged_groups).toBe(0);
    expect(second.invalidated).toBe(0);
    expect(second.actions).toEqual([]);

    const canonical = store.getDecision(canonicalId)!;
    expect(canonical.content.match(/TTL expiry keeps sessions bounded/g)).toHaveLength(1);
  });

  it('protects manual and approved duplicates unless include_manual is set', () => {
    const first = store.addDecision({
      title: 'Use Redis for session cache',
      content: REDIS_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
      tags: ['caching'],
    });
    const second = store.addDecision({
      title: 'Use Redis for the session cache layer',
      content: `${REDIS_CONTENT} Extra sentence about TTL expiry.`,
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
      tags: ['sessions'],
    });

    const protectedRun = store.mergeNearDuplicateDecisions({
      project_root: PROJECT,
      dry_run: false,
    });
    expect(protectedRun.actions).toEqual([]);
    expect(protectedRun.invalidated).toBe(0);
    expect(store.getDecision(first.id)!.valid_until).toBeNull();
    expect(store.getDecision(second.id)!.valid_until).toBeNull();

    const forced = store.mergeNearDuplicateDecisions({
      project_root: PROJECT,
      dry_run: false,
      include_manual: true,
    });
    expect(forced.actions).toHaveLength(1);
    expect(forced.invalidated).toBe(1);
    const invalidated = [first.id, second.id].filter(
      (id) => store.getDecision(id)!.valid_until !== null,
    );
    expect(invalidated).toHaveLength(1);
  });

  // ── Contradictions ────────────────────────────────────────────────

  it('findContradictions reports the pair and the lower-quality loser', () => {
    const { winnerId, loserId } = seedContradiction();
    const pairs = store.findContradictions({ project_root: PROJECT });
    expect(pairs).toHaveLength(1);
    expect(pairs[0]).toMatchObject({ winner_id: winnerId, loser_id: loserId });
  });

  it('resolveContradictions previews by default and only writes when dry_run is false', () => {
    const { winnerId, loserId } = seedContradiction();
    const preview = store.resolveContradictions({ project_root: PROJECT });
    expect(preview.dry_run).toBe(true);
    expect(preview.contradictions).toBe(1);
    expect(preview.resolvable_ids).toEqual([loserId]);
    expect(preview.resolved).toBe(0);
    expect(store.getDecision(loserId)!.valid_until).toBeNull();

    const applied = store.resolveContradictions({ project_root: PROJECT, dry_run: false });
    expect(applied.dry_run).toBe(false);
    expect(applied.resolved).toBe(1);
    expect(applied.invalidated_ids).toEqual([loserId]);
    expect(store.getDecision(loserId)!.valid_until).not.toBeNull();
    expect(store.getDecision(winnerId)!.valid_until).toBeNull();
  });

  it('protects manual and approved rows unless include_manual is set', () => {
    const manualA = store.addDecision({
      title: 'Use PostgreSQL for JSONB support',
      content: POSTGRES_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
    });
    const manualB = store.addDecision({
      title: 'Use MySQL for JSONB support',
      content: MYSQL_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
    });
    const preview = store.resolveContradictions({ project_root: PROJECT, dry_run: false });
    expect(preview.contradictions).toBe(1);
    expect(preview.resolvable_ids).toEqual([]);
    expect(preview.skipped_protected).toHaveLength(1);
    expect(preview.resolved).toBe(0);
    expect(store.getDecision(manualA.id)!.valid_until).toBeNull();
    expect(store.getDecision(manualB.id)!.valid_until).toBeNull();

    // Approved row is protected the same way: a manual choice outranks the
    // approved mined row, so the approved row is the protected loser.
    const approvedLoser = store.addDecision({
      title: 'Use Auth0 for auth',
      content:
        'We use Auth0 for authentication because the enterprise SSO connections are pre-built and the migration path is documented in detail.',
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'mined',
      review_status: 'approved',
      confidence: 0.6,
    });
    const manualWinner = store.addDecision({
      title: 'Use Clerk for auth',
      content:
        'We use Clerk for authentication because it ships hosted sign-in, passkeys, and session management without a custom identity service.',
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
    });

    const approvedPreview = store.resolveContradictions({ project_root: PROJECT, dry_run: true });
    // Every contradiction loser is protected (manual rows + the approved row).
    expect(approvedPreview.resolvable_ids).toEqual([]);
    expect(approvedPreview.skipped_protected).toContain(approvedLoser.id);
    expect(approvedPreview.skipped_protected).not.toContain(manualWinner.id);
    expect(approvedPreview.skipped_protected.length).toBeGreaterThanOrEqual(2);
  });

  it('include_manual allows invalidating a protected loser explicitly', () => {
    const manualA = store.addDecision({
      title: 'Use PostgreSQL for JSONB support',
      content: POSTGRES_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
    });
    const manualB = store.addDecision({
      title: 'Use MySQL for JSONB support',
      content: MYSQL_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
    });
    const pairs = store.findContradictions({ project_root: PROJECT });
    const loserId = pairs[0].loser_id;
    const winnerId = loserId === manualA.id ? manualB.id : manualA.id;
    const res = store.resolveContradictions({
      project_root: PROJECT,
      dry_run: false,
      include_manual: true,
    });
    expect(res.resolved).toBe(1);
    expect(res.invalidated_ids).toEqual([loserId]);
    expect(store.getDecision(loserId)!.valid_until).not.toBeNull();
    expect(store.getDecision(winnerId)!.valid_until).toBeNull();
  });

  // ── Staleness ─────────────────────────────────────────────────────

  it('findStaleDecisions reports low confidence, low quality, invalid links, and superseded rows', () => {
    const { winnerId, loserId } = seedContradiction();

    const lowConf = store.addDecision({
      title: 'Use file-based sessions for persistence',
      content:
        'We stored login sessions in files under the shared volume before the cache tier existed. This approach does not scale across multiple application nodes.',
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'mined',
      confidence: 0.3,
    });
    const noisy = store.addDecision({
      title: 'investigation',
      content: 'short',
      type: 'discovery',
      project_root: PROJECT,
      source: 'mined',
      confidence: 0.8,
    });
    const badLink = store.addDecision({
      title: 'Use a local library cache for sessions',
      content:
        'We cached sessions in process memory so the first iteration stayed simple. This only works while a single instance handles every request.',
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
      file_path: '../outside/cache.ts',
    });
    const healthy = store.addDecision({
      title: 'Use Redis for session cache',
      content: REDIS_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      source: 'manual',
    });

    const findings = store.findStaleDecisions({ project_root: PROJECT });
    const byId = new Map(findings.map((f) => [f.id, f]));
    expect(byId.has(healthy.id)).toBe(false);

    expect(byId.get(lowConf.id)?.reasons).toContain('low_confidence');
    expect(byId.get(noisy.id)?.reasons).toContain('low_quality');
    expect(byId.get(badLink.id)?.reasons).toContain('invalid_link');
    expect(byId.get(badLink.id)?.link_status).toBe('path_escape');
    const superseded = byId.get(loserId);
    expect(superseded?.reasons).toContain('superseded');
    expect(superseded?.superseded_by).toBe(winnerId);
    for (const f of findings) expect(f.stale).toBe(true);
  });

  it('reports age-only rows only when include_aged is requested (and never as hard stale)', () => {
    const old = store.addDecision({
      title: 'Pin Node.js to the 20 LTS line',
      content:
        'We pin the runtime to Node.js 20 LTS so local shells, CI, and production images share the same supported release and security cadence.',
      type: 'tech_choice',
      project_root: PROJECT,
    });
    store.db
      .prepare('UPDATE decisions SET created_at = ? WHERE id = ?')
      .run('2023-01-01T00:00:00.000Z', old.id);

    expect(store.findStaleDecisions({ project_root: PROJECT })).toEqual([]);
    const aged = store.findStaleDecisions({ project_root: PROJECT, include_aged: true });
    expect(aged).toHaveLength(1);
    expect(aged[0].id).toBe(old.id);
    expect(aged[0].reasons).toEqual(['aged']);
    expect(aged[0].aged).toBe(true);
    expect(aged[0].stale).toBe(false);
  });

  // ── queryDecisions curate mode ────────────────────────────────────

  function seedMixedSet(): {
    canonicalId: number;
    duplicateId: number;
    postgresId: number;
    mysqlId: number;
    noisyId: number;
  } {
    const { canonicalId, duplicateId } = seedRedisGroup();
    const { winnerId: postgresId, loserId: mysqlId } = seedContradiction();
    const noisy = store.addDecision({
      title: 'investigation',
      content: 'short',
      type: 'discovery',
      project_root: PROJECT,
      source: 'mined',
      confidence: 0.8,
    });
    return { canonicalId, duplicateId, postgresId, mysqlId, noisyId: noisy.id };
  }

  it('default queryDecisions keeps the legacy contract (all active rows, recency order)', () => {
    const { canonicalId, duplicateId, postgresId, mysqlId, noisyId } = seedMixedSet();
    const rows = store.queryDecisions({ project_root: PROJECT });
    expect(rows.map((r) => r.id).sort((a, b) => a - b)).toEqual(
      [canonicalId, duplicateId, postgresId, mysqlId, noisyId].sort((a, b) => a - b),
    );
  });

  it('curate:true collapses duplicates, withholds stale rows, and drops contradiction losers', () => {
    const { canonicalId, postgresId } = seedMixedSet();
    const rows = store.queryDecisions({ project_root: PROJECT, curate: true });
    expect(rows.map((r) => r.id).sort((a, b) => a - b)).toEqual(
      [canonicalId, postgresId].sort((a, b) => a - b),
    );
  });

  it('curate:true with search ranks the query-relevant decision first', () => {
    seedMixedSet();
    const rows = store.queryDecisions({
      project_root: PROJECT,
      search: 'redis session cache',
      curate: true,
    });
    expect(rows.length).toBeGreaterThan(0);
    expect(rows[0].title).toBe('Use Redis for session cache');
    expect(rows.some((r) => r.title === 'Use Redis for the session cache layer')).toBe(false);
  });

  // ── Enrichment surface ────────────────────────────────────────────

  it('decisionsForImpact keeps scanning past an already-seen row (no early break on duplicate)', () => {
    const fileOnly = store.addDecision({
      title: 'Use pgBouncer for connection pooling',
      content:
        'We put pgBouncer in front of PostgreSQL so pooled connections are reused across workers and bursts do not exhaust backend slots.',
      type: 'tech_choice',
      project_root: PROJECT,
      file_path: 'src/db.ts',
      source: 'manual',
      valid_from: '2026-01-01T00:00:00.000Z',
    });
    const linked = store.addDecision({
      title: 'Use PostgreSQL for JSONB support',
      content: POSTGRES_CONTENT,
      type: 'tech_choice',
      project_root: PROJECT,
      symbol_id: 'src/db.ts::Pool#class',
      file_path: 'src/db.ts',
      source: 'manual',
      valid_from: '2026-02-01T00:00:00.000Z',
    });

    const result = decisionsForImpact(
      store,
      PROJECT,
      { symbolId: 'src/db.ts::Pool#class', filePath: 'src/db.ts' },
      undefined,
      10,
    );
    const ids = result.map((d) => d.id);
    // `linked` (seen in the symbol lookup) is returned first by the file
    // lookup; the unique `fileOnly` row must still be collected.
    expect(ids).toContain(linked.id);
    expect(ids).toContain(fileOnly.id);
  });

  // ── Wake-up surface ───────────────────────────────────────────────

  it('wake-up surfaces only curated decisions (no duplicates, noise, or losers)', () => {
    const { canonicalId, postgresId } = seedMixedSet();
    const ctx = assembleWakeUp(store, PROJECT);
    const recentIds = ctx.decisions.recent.map((d) => d.id);
    expect(recentIds).toContain(canonicalId);
    expect(recentIds).toContain(postgresId);
    expect(recentIds).toHaveLength(2);
    const titles = ctx.decisions.recent.map((d) => d.title);
    expect(titles).not.toContain('Use Redis for the session cache layer');
    expect(titles).not.toContain('Use MySQL for JSONB support');
    expect(titles).not.toContain('investigation');
    // Raw active count is still reported accurately.
    expect(ctx.decisions.total_active).toBe(5);
  });

  it('wake-up split keeps curated rows in stable/dynamic without duplicate leakage', () => {
    seedMixedSet();
    const split = assembleWakeUpSplit(store, PROJECT);
    const allTitles = [
      ...split.stable.conventions.map((d) => d.title),
      ...split.stable.architecture.map((d) => d.title),
      ...split.dynamic.in_progress.map((d) => d.title),
      ...split.dynamic.recent_decisions.map((d) => d.title),
    ];
    expect(allTitles).not.toContain('investigation');
    expect(allTitles).not.toContain('Use Redis for the session cache layer');
    expect(allTitles).not.toContain('Use MySQL for JSONB support');
    expect(allTitles).toContain('Use Redis for session cache');
  });

  it('wake-up split does not leak stable-withheld duplicates into dynamic regions', () => {
    const keep = store.addDecision({
      title: 'Use ESLint for linting',
      content:
        'We use ESLint for linting because shared configs keep every package consistent across the monorepo.',
      type: 'convention',
      project_root: PROJECT,
      source: 'manual',
    });
    const duplicate = store.addDecision({
      title: 'Adopt ESLint for linting',
      content:
        'We use ESLint for linting because shared configs keep every package consistent across the monorepo. Extra note about flat config.',
      type: 'convention',
      project_root: PROJECT,
      source: 'manual',
    });
    const split = assembleWakeUpSplit(store, PROJECT);
    const stableTitles = split.stable.conventions.map((d) => d.title);
    const dynamicTitles = [
      ...split.dynamic.recent_decisions.map((d) => d.title),
      ...split.dynamic.in_progress.map((d) => d.title),
    ];
    expect(stableTitles).toHaveLength(1);
    // Exactly one of the pair surfaces across all regions (the curated
    // winner); the row withheld by stable curation must not reappear in
    // recent_decisions / in_progress.
    const occurrences = (t: string): number =>
      [...stableTitles, ...dynamicTitles].filter((x) => x === t).length;
    expect(occurrences(keep.title) + occurrences(duplicate.title)).toBe(1);
  });
});
