/**
 * TRA-3186: `trace-mcp split` registers already-detected implicit workspaces
 * (sibling package.json dirs) under an oversized container as their own
 * projects, then force-reindexes the container so nothing is counted twice.
 * Isolated via TRACE_MCP_DATA_DIR, same pattern as doctor-registry.test.ts.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

describe('trace-mcp split (TRA-3186)', () => {
  let tmpHome: string;
  let registry: typeof import('../../src/registry.js');
  let split: typeof import('../../src/cli/split.js');

  beforeEach(async () => {
    tmpHome = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-split-'));
    vi.stubEnv('TRACE_MCP_DATA_DIR', tmpHome);
    vi.resetModules();
    registry = await import('../../src/registry.js');
    split = await import('../../src/cli/split.js');
  });

  afterEach(() => {
    vi.unstubAllEnvs();
    vi.resetModules();
    fs.rmSync(tmpHome, { recursive: true, force: true });
  });

  function makeDir(...segments: string[]): string {
    const dir = path.join(tmpHome, ...segments);
    fs.mkdirSync(dir, { recursive: true });
    return dir;
  }

  function makePackage(dir: string, name: string): void {
    fs.writeFileSync(path.join(dir, 'package.json'), JSON.stringify({ name, version: '0.0.0' }));
    fs.writeFileSync(path.join(dir, 'index.js'), `module.exports = '${name}';\n`);
  }

  /** `general`-shaped fixture: a container with no manifest of its own, holding
   *  one already-registered child (`a`) and two not-yet-registered ones (`b`, `c`). */
  function makeContainer(): { container: string; a: string; b: string; c: string } {
    const container = makeDir('general');
    const a = makeDir('general', 'a');
    const b = makeDir('general', 'b');
    const c = makeDir('general', 'c');
    makePackage(a, 'a');
    makePackage(b, 'b');
    makePackage(c, 'c');
    return { container, a, b, c };
  }

  it('lists not-yet-registered workspaces as candidates, excludes the already-registered one', () => {
    const { container, a } = makeContainer();
    registry.registerProject(container);
    registry.registerProject(a);

    const plan = split.planSplit(container);
    if ('error' in plan) throw new Error(`expected a plan, got error: ${plan.error}`);

    expect(plan.alreadyRegistered).toEqual(['a']);
    expect(plan.candidates.map((c) => c.relPath).sort()).toEqual(['b', 'c']);
    expect(plan.candidates.every((c) => c.fileCount > 0)).toBe(true);
    expect(plan.candidates.every((c) => c.unexpectedOverlapWith === undefined)).toBe(true);
  });

  it('errors when the directory is not registered', () => {
    const { container } = makeContainer();
    const plan = split.planSplit(container);
    expect(plan).toEqual({ error: 'not_registered', dir: container });
  });

  it('errors on a multi-root project — different, already-merged mechanism', () => {
    const { container, b, c } = makeContainer();
    registry.registerProject(container, { type: 'multi-root', children: [b, c] });

    const plan = split.planSplit(container);
    expect(plan).toEqual({ error: 'multi_root', dir: container });
  });

  it('does not touch the registry in dry-run (planSplit is read-only)', () => {
    const { container, a } = makeContainer();
    registry.registerProject(container);
    registry.registerProject(a);

    split.planSplit(container);

    expect(
      registry
        .listProjects()
        .map((e) => e.root)
        .sort(),
    ).toEqual([a, container].sort());
  });

  it('--apply registers every candidate, backs up the registry, and the container reindex excludes them', async () => {
    const { container, a, b, c } = makeContainer();
    registry.registerProject(container);
    registry.registerProject(a);

    const plan = split.planSplit(container);
    if ('error' in plan) throw new Error(`expected a plan, got error: ${plan.error}`);

    const result = await split.applySplit(plan);

    expect(result.failed).toEqual([]);
    expect(result.skippedUnsafe).toEqual([]);
    expect(result.registered.map((r) => r.path).sort()).toEqual([b, c].sort());
    for (const r of result.registered) {
      // each child's own index covers its one file — coverage preserved
      expect(r.indexed).toBeGreaterThan(0);
    }

    expect(registry.getProject(b)?.root).toBe(b);
    expect(registry.getProject(c)?.root).toBe(c);

    // No double indexing: the container's reindex now excludes a, b and c
    // (a was already registered before --apply; b and c just got registered).
    expect(registry.descendantExcludeGlobs(container).sort()).toEqual(
      ['a/**', 'b/**', 'c/**'].sort(),
    );
    expect(result.containerReindexed).not.toBeNull();

    // Rollback plan: a registry.json backup exists and restores the pre-apply state.
    expect(result.backupPath).not.toBeNull();
    const backedUp = JSON.parse(fs.readFileSync(result.backupPath as string, 'utf-8'));
    expect(Object.keys(backedUp.projects).sort()).toEqual([a, container].sort());
  });

  it('--apply is a no-op (nothing to register) once every workspace is already registered', async () => {
    const { container, a, b, c } = makeContainer();
    registry.registerProject(container);
    registry.registerProject(a);
    registry.registerProject(b);
    registry.registerProject(c);

    const plan = split.planSplit(container);
    if ('error' in plan) throw new Error(`expected a plan, got error: ${plan.error}`);

    expect(plan.candidates).toEqual([]);

    const result = await split.applySplit(plan);
    expect(result.registered).toEqual([]);
    expect(result.containerReindexed).toBeNull();
    expect(result.backupPath).toBeNull();
  });

  it('skips a candidate that unexpectedly overlaps a third registered project instead of double-registering it', () => {
    const { container, a, b } = makeContainer();
    registry.registerProject(container);
    registry.registerProject(a);
    // `b` itself already has a registered descendant under it — registering
    // `b` on top would be the same kind of overlap `add` warns about, just
    // one hop further down than the container/child case every candidate has.
    const bNested = path.join(b, 'nested');
    fs.mkdirSync(bNested, { recursive: true });
    registry.registerProject(bNested);

    const plan = split.planSplit(container);
    if ('error' in plan) throw new Error(`expected a plan, got error: ${plan.error}`);

    const bCandidate = plan.candidates.find((c) => c.relPath === 'b');
    expect(bCandidate?.unexpectedOverlapWith).toBe(bNested);
  });
});
