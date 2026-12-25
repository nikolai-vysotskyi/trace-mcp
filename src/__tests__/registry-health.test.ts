import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

// Issue #168: a deleted project folder (a stale registry.json row) surfaced as
// "Project not found" at runtime, and a corrupt registry.json was silently
// treated as empty. These tests pin the registry resilience + cleanup the
// `doctor`/`prune` commands rely on, using an isolated TRACE_MCP_DATA_DIR so no
// real ~/.trace-mcp state is touched.

describe('registry health (#168)', () => {
  let tmpHome: string;
  let registry: typeof import('../registry.js');
  let REGISTRY_PATH: string;

  beforeEach(async () => {
    tmpHome = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-registry-'));
    vi.stubEnv('TRACE_MCP_DATA_DIR', tmpHome);
    vi.resetModules();
    registry = await import('../registry.js');
    ({ REGISTRY_PATH } = await import('../global.js'));
  });

  afterEach(() => {
    vi.unstubAllEnvs();
    vi.resetModules();
    fs.rmSync(tmpHome, { recursive: true, force: true });
  });

  function makeProjectDir(name: string): string {
    const dir = path.join(tmpHome, name);
    fs.mkdirSync(dir, { recursive: true });
    return dir;
  }

  // TRA-337 (CodeQL js/prototype-polluting-assignment): registry.json is
  // hand-editable and the daemon holds the parsed `projects` map for its whole
  // life, so a `__proto__` key in the file must never reach Object.prototype.
  it('drops prototype-polluting keys when loading registry.json', () => {
    fs.mkdirSync(path.dirname(REGISTRY_PATH), { recursive: true });
    fs.writeFileSync(
      REGISTRY_PATH,
      '{"version":1,"projects":{"__proto__":{"polluted":true},"constructor":{"polluted":true}}}',
      'utf-8',
    );

    expect(registry.listProjects()).toEqual([]);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
  });

  describe('inspectRegistry', () => {
    it('reports a missing registry as empty (not corrupt)', () => {
      const r = registry.inspectRegistry();
      expect(r.exists).toBe(false);
      expect(r.corrupt).toBe(false);
      expect(r.entries).toEqual([]);
    });

    it('flags an unparseable registry.json as corrupt', () => {
      fs.mkdirSync(path.dirname(REGISTRY_PATH), { recursive: true });
      fs.writeFileSync(REGISTRY_PATH, '{ this is not valid json', 'utf-8');

      const r = registry.inspectRegistry();
      expect(r.exists).toBe(true);
      expect(r.corrupt).toBe(true);
      expect(r.entries).toEqual([]);
      // The lossy loader must not crash on corrupt input — it degrades to empty.
      expect(() => registry.listProjects()).not.toThrow();
      expect(registry.listProjects()).toEqual([]);
    });

    it('returns parsed entries for a valid registry', () => {
      const a = makeProjectDir('alpha');
      registry.registerProject(a);

      const r = registry.inspectRegistry();
      expect(r.exists).toBe(true);
      expect(r.corrupt).toBe(false);
      expect(r.entries.map((e) => e.root)).toContain(a);
    });
  });

  describe('pruneStaleProjects', () => {
    // The #168 acceptance scenario: register 3 projects, delete one folder,
    // prune removes only the dead one and leaves the two live projects intact.
    it('removes only entries whose root folder no longer exists', () => {
      const a = makeProjectDir('alpha');
      const b = makeProjectDir('beta');
      const gone = makeProjectDir('gamma');
      registry.registerProject(a);
      registry.registerProject(b);
      registry.registerProject(gone);

      // Physically delete one project folder.
      fs.rmSync(gone, { recursive: true, force: true });

      const removed = registry.pruneStaleProjects();
      expect(removed).toEqual([gone]);

      const remaining = registry
        .listProjects()
        .map((e) => e.root)
        .sort();
      expect(remaining).toEqual([a, b].sort());
    });

    it('is a no-op when every registered folder still exists', () => {
      const a = makeProjectDir('alpha');
      registry.registerProject(a);

      expect(registry.pruneStaleProjects()).toEqual([]);
      expect(registry.listProjects()).toHaveLength(1);
    });
  });

  // TRA-36: registry.json otherwise accumulates one dead entry per ephemeral
  // Multica container workdir forever — sweepMissingRoots is the automatic,
  // unattended counterpart to pruneStaleProjects that daemon startup runs.
  describe('sweepMissingRoots', () => {
    it('does not remove a root missing for the first time — only timestamps it', () => {
      const gone = makeProjectDir('gamma');
      registry.registerProject(gone);
      fs.rmSync(gone, { recursive: true, force: true });

      const result = registry.sweepMissingRoots(7);
      expect(result.removed).toEqual([]);
      expect(result.newlyMissing).toEqual([gone]);
      expect(registry.listProjects().map((e) => e.root)).toEqual([gone]);
      expect(registry.getProject(gone)?.missingRootSince).toBeTruthy();
    });

    it('clears missingRootSince if the root reappears', () => {
      const flaky = makeProjectDir('flaky');
      registry.registerProject(flaky);
      fs.rmSync(flaky, { recursive: true, force: true });
      registry.sweepMissingRoots(7);
      expect(registry.getProject(flaky)?.missingRootSince).toBeTruthy();

      fs.mkdirSync(flaky, { recursive: true });
      registry.sweepMissingRoots(7);
      expect(registry.getProject(flaky)?.missingRootSince).toBeUndefined();
    });

    it('removes the entry and deletes its DB once the grace period has elapsed', () => {
      const gone = makeProjectDir('gamma');
      const entry = registry.registerProject(gone);
      fs.mkdirSync(path.dirname(entry.dbPath), { recursive: true });
      fs.writeFileSync(entry.dbPath, 'fake-db');
      fs.writeFileSync(`${entry.dbPath}-wal`, 'fake-wal');
      fs.rmSync(gone, { recursive: true, force: true });

      // Simulate the grace period already having elapsed.
      registry.sweepMissingRoots(7);
      const reg = JSON.parse(fs.readFileSync(REGISTRY_PATH, 'utf-8'));
      reg.projects[gone].missingRootSince = new Date(
        Date.now() - 8 * 24 * 60 * 60 * 1000,
      ).toISOString();
      fs.writeFileSync(REGISTRY_PATH, JSON.stringify(reg));

      const result = registry.sweepMissingRoots(7);
      expect(result.removed).toEqual([gone]);
      expect(registry.listProjects()).toEqual([]);
      expect(fs.existsSync(entry.dbPath)).toBe(false);
      expect(fs.existsSync(`${entry.dbPath}-wal`)).toBe(false);
    });

    it('is a no-op when every registered folder still exists', () => {
      const a = makeProjectDir('alpha');
      registry.registerProject(a);

      expect(registry.sweepMissingRoots(7)).toEqual({ removed: [], newlyMissing: [] });
      expect(registry.listProjects()).toHaveLength(1);
    });

    it.skipIf(process.platform === 'win32')(
      'preserves a missing root on an unmounted volume past the grace period',
      () => {
        const root = path.join('/Volumes', `trace-mcp-unmounted-${process.pid}`, 'project');
        fs.mkdirSync(path.dirname(REGISTRY_PATH), { recursive: true });
        fs.writeFileSync(
          REGISTRY_PATH,
          JSON.stringify({
            version: 1,
            projects: {
              [root]: {
                name: 'project',
                root,
                dbPath: path.join(tmpHome, 'unmounted-volume.db'),
                addedAt: new Date().toISOString(),
                // Long past the 7-day grace — the drive being absent still
                // means the row (and its DB) must survive.
                missingRootSince: new Date(Date.now() - 30 * 86_400_000).toISOString(),
              },
            },
          }),
        );

        const result = registry.sweepMissingRoots(7);
        expect(result.removed).toEqual([]);
        expect(registry.listProjects().map((p) => p.root)).toEqual([root]);
      },
    );

    it('keeps missing rows when prune_missing_projects is disabled', () => {
      const gone = makeProjectDir('gamma');
      registry.registerProject(gone);
      fs.rmSync(gone, { recursive: true, force: true });
      vi.stubEnv('TRACE_MCP_PRUNE_MISSING_PROJECTS', '0');

      const result = registry.sweepMissingRoots(7);
      expect(result.removed).toEqual([]);
      expect(registry.listProjects().map((e) => e.root)).toEqual([gone]);
      vi.unstubAllEnvs();
    });
  });

  // #209: an umbrella root registered alongside its child repos double-indexed
  // every child file (parent DB + child DB), pinning the daemon in reindex churn
  // that starved idle MCP sessions into "Session expired". The most-specific
  // registered project must own a path; the ancestor skips a descendant's files.
  describe('registeredDescendantRoots / descendantExcludeGlobs', () => {
    it('returns registered roots strictly inside the umbrella, not siblings or self', () => {
      const umbrella = makeProjectDir('ws');
      const child = makeProjectDir('ws/the');
      const grandchild = makeProjectDir('ws/the/front');
      const sibling = makeProjectDir('other');
      for (const p of [umbrella, child, grandchild, sibling]) registry.registerProject(p);

      const descendants = registry.registeredDescendantRoots(umbrella).sort();
      expect(descendants).toEqual([child, grandchild].sort());
      expect(descendants).not.toContain(umbrella);
      expect(descendants).not.toContain(sibling);
    });

    it('emits POSIX child-relative ignore globs', () => {
      const umbrella = makeProjectDir('ws');
      const child = makeProjectDir('ws/the');
      registry.registerProject(umbrella);
      registry.registerProject(child);

      expect(registry.descendantExcludeGlobs(umbrella)).toEqual(['the/**']);
      // A leaf project with no registered descendants excludes nothing.
      expect(registry.descendantExcludeGlobs(child)).toEqual([]);
    });

    it('is most-specific: a child excludes its own registered descendants only', () => {
      const umbrella = makeProjectDir('ws');
      const child = makeProjectDir('ws/cryptochase');
      const grandchild = makeProjectDir('ws/cryptochase/laravel');
      for (const p of [umbrella, child, grandchild]) registry.registerProject(p);

      expect(registry.descendantExcludeGlobs(child)).toEqual(['laravel/**']);
    });

    it('does not exclude a declared multi-root child (intentional overlap)', () => {
      const umbrella = makeProjectDir('mono');
      const pkg = makeProjectDir('mono/packages/app');
      registry.registerProject(umbrella, { type: 'multi-root', children: [pkg] });
      registry.registerProject(pkg);

      expect(registry.registeredDescendantRoots(umbrella)).toEqual([]);
      expect(registry.descendantExcludeGlobs(umbrella)).toEqual([]);
    });

    // TRA-1863: the descendant-wake path needs ALL registered roots under an
    // ancestor — including declared multi-root children, which the exclusion
    // list above deliberately leaves out.
    it('registeredNestedRoots includes declared multi-root children', () => {
      const umbrella = makeProjectDir('mono');
      const declared = makeProjectDir('mono/packages/app');
      const plain = makeProjectDir('mono/other');
      const sibling = makeProjectDir('sibling');
      registry.registerProject(umbrella, { type: 'multi-root', children: [declared] });
      for (const p of [declared, plain, sibling]) registry.registerProject(p);

      expect(registry.registeredNestedRoots(umbrella).sort()).toEqual([declared, plain].sort());
      // A leaf project with no registered descendants nests nothing.
      expect(registry.registeredNestedRoots(declared)).toEqual([]);
    });
  });
});
