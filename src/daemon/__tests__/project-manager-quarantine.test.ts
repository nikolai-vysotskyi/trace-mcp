/**
 * TS daemon quarantine wiring: oversized preflight before persistence, startup
 * skip for quarantined roots, removal release, and explicit add clearing.
 */
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { removeTmpDir, tmpRootOutsideTaskDir } from '../../../tests/test-utils.js';
import { PROJECT_LOCAL_DIRNAME } from '../../shared/paths.js';
import type { TraceMcpConfig } from '../../config.js';

vi.mock('../../indexer/pipeline.js', () => {
  class FakeIndexingPipeline {
    async indexAll() {
      return { totalFiles: 0, indexed: 0, skipped: 0, errors: 0, durationMs: 0 };
    }
    async indexFiles() {
      return { totalFiles: 0, indexed: 0, skipped: 0, errors: 0, durationMs: 0 };
    }
    deleteFiles() {}
    async dispose() {}
  }
  return { IndexingPipeline: FakeIndexingPipeline };
});

vi.mock('../../indexer/watcher.js', () => {
  class FakeWatcher {
    async start() {}
    async restartWithExcludes() {}
    async stop() {}
    async unsubscribe() {}
    async drain() {}
  }
  return { FileWatcher: FakeWatcher };
});

vi.mock('../../server/server.js', async (orig) => {
  const real = (await orig()) as Record<string, unknown>;
  return {
    ...real,
    createServer: () => ({
      server: { close: async () => undefined },
      dispose: () => undefined,
    }),
  };
});

function makeProject(parent: string, name: string, files: string[] = ['a.ts']): string {
  const root = path.join(parent, name);
  fs.mkdirSync(root, { recursive: true });
  fs.writeFileSync(path.join(root, 'package.json'), `{"name":"${name}"}`);
  for (const file of files) fs.writeFileSync(path.join(root, file), 'x');
  return root;
}

describe('ProjectManager quarantine wiring', () => {
  let tmpHome: string;
  let tmpProjects: string;
  let pmRef: { shutdown(): Promise<void> } | undefined;

  beforeEach(() => {
    tmpHome = tmpRootOutsideTaskDir('quarantine-pm-home-');
    tmpProjects = tmpRootOutsideTaskDir('quarantine-pm-proj-');
    vi.stubEnv('TRACE_MCP_DATA_DIR', tmpHome);
    vi.resetModules();
    pmRef = undefined;
  });

  afterEach(async () => {
    if (pmRef) {
      await pmRef.shutdown().catch(() => undefined);
      pmRef = undefined;
    }
    vi.unstubAllEnvs();
    vi.resetModules();
    removeTmpDir(tmpHome);
    removeTmpDir(tmpProjects);
  });

  it('quarantines an oversized root before any config/DB/registry write and refuses auto-reload', async () => {
    const { ProjectManager } = await import('../project-manager.js');
    const { getQuarantineStore } = await import('../quarantine.js');
    const { getProject, listProjects } = await import('../../registry.js');
    const { GLOBAL_CONFIG_PATH } = await import('../../global.js');

    const root = makeProject(tmpProjects, 'oversized', ['a.ts', 'b.ts']);
    const projectConfigPath = path.join(root, PROJECT_LOCAL_DIRNAME, '.config.json');
    fs.mkdirSync(path.dirname(projectConfigPath), { recursive: true });
    fs.writeFileSync(projectConfigPath, JSON.stringify({ security: { max_files: 1 } }));

    const pm = new ProjectManager();
    pmRef = pm;
    await expect(pm.addProject(root, { watch: false })).rejects.toMatchObject({
      code: 'PROJECT_LIMIT_EXCEEDED',
    });

    // Deterministic preflight: no registry/config/DB writes for the offender.
    expect(getProject(root)).toBeNull();
    expect(listProjects()).toEqual([]);
    const persistedConfig = fs.existsSync(GLOBAL_CONFIG_PATH)
      ? fs.readFileSync(GLOBAL_CONFIG_PATH, 'utf-8')
      : '';
    expect(persistedConfig).not.toContain(root);
    // setupProject() would have regenerated the config with a `root` key.
    expect(JSON.parse(fs.readFileSync(projectConfigPath, 'utf-8'))).toEqual({
      security: { max_files: 1 },
    });

    const store = getQuarantineStore();
    expect(store.get(root)).toMatchObject({ reason: 'oversized' });
    expect(store.get(root)?.message).toMatch(/max_files/);

    // Second automatic attempt refuses on the persisted quarantine before walking.
    await expect(pm.addProject(root, { watch: false })).rejects.toMatchObject({
      code: 'PROJECT_QUARANTINED',
    });
    expect(getProject(root)).toBeNull();
  });

  it('skips quarantined registered roots during startup load', async () => {
    const { ProjectManager } = await import('../project-manager.js');
    const { getQuarantineStore } = await import('../quarantine.js');
    const { getProject, listProjects } = await import('../../registry.js');

    const root = makeProject(tmpProjects, 'app');
    const first = new ProjectManager();
    pmRef = first;
    await first.addProject(root, { watch: false });
    expect(getProject(root)).not.toBeNull();
    await first.shutdown();
    pmRef = undefined;

    // Simulate a heap-pressure cooldown persisted before restart.
    getQuarantineStore().quarantine(root, 'heap_pressure', 'resident at pressure');
    vi.resetModules();
    const { ProjectManager: FreshManager } = await import('../project-manager.js');
    const { getQuarantineStore: freshStore } = await import('../quarantine.js');
    const { getProject: getFreshProject, listProjects: listFresh } = await import(
      '../../registry.js'
    );

    const pm = new FreshManager();
    pmRef = pm;
    await pm.loadAllRegistered();
    expect(getFreshProject(root)).not.toBeNull();
    expect(listFresh().map((e) => e.root)).toContain(root);
    expect(pm.getProject(root)).toBeUndefined();
    expect(freshStore().get(root)?.reason).toBe('heap_pressure');
  });

  it('removeProject() clears the persisted quarantine entry', async () => {
    const { ProjectManager } = await import('../project-manager.js');
    const { getQuarantineStore } = await import('../quarantine.js');
    const { getProject } = await import('../../registry.js');

    const root = makeProject(tmpProjects, 'removable');
    const pm = new ProjectManager();
    pmRef = pm;
    await pm.addProject(root, { watch: false });
    getQuarantineStore().quarantine(root, 'oversized', 'too many files');
    expect(getQuarantineStore().contains(root)).toBe(true);

    await pm.removeProject(root, { keepDbFiles: false });
    expect(getProject(root)).toBeNull();
    expect(getQuarantineStore().contains(root)).toBe(false);
  });

  it('enforceProjectLimits reads the current config instead of a stale snapshot', async () => {
    const { ProjectManager } = await import('../project-manager.js');
    const { getQuarantineStore } = await import('../quarantine.js');
    const { loadConfig } = await import('../../config.js');

    // package.json + 3 source files = 4 visible files.
    const root = makeProject(tmpProjects, 'limit-reload', ['a.ts', 'b.ts', 'c.ts']);
    const projectConfigPath = path.join(root, PROJECT_LOCAL_DIRNAME, '.config.json');
    fs.mkdirSync(path.dirname(projectConfigPath), { recursive: true });

    // A stale add-time snapshot under an old, lower limit (would breach).
    const loaded = await loadConfig(root);
    const stale = {
      ...(loaded.isOk() ? loaded.value : {}),
      security: { ...(loaded.isOk() ? loaded.value.security : {}), max_files: 1 },
    } as unknown as TraceMcpConfig;

    // Raising the limit in the project config is picked up even though the
    // caller still passes the stale snapshot.
    fs.writeFileSync(projectConfigPath, JSON.stringify({ security: { max_files: 6 } }));
    const pm = new ProjectManager();
    pmRef = pm;
    expect(await pm.enforceProjectLimits(root, stale)).toBeNull();
    expect(getQuarantineStore().get(root)).toBeUndefined();

    // A lowered limit in the current config is used too (3 vs the stale 1).
    fs.writeFileSync(projectConfigPath, JSON.stringify({ security: { max_files: 2 } }));
    const breach = await pm.enforceProjectLimits(root, stale);
    expect(breach).toMatchObject({ kind: 'files', limit: 2 });
    expect(getQuarantineStore().get(root)?.reason).toBe('oversized');
  });

  it('explicit setupProject() clears a persisted quarantine entry', async () => {
    const { setupProject } = await import('../../project-setup.js');
    const { getQuarantineStore } = await import('../quarantine.js');

    const root = makeProject(tmpProjects, 'explicit');
    getQuarantineStore().quarantine(root, 'oversized', 'too many files');
    expect(getQuarantineStore().contains(root)).toBe(true);

    setupProject(root, { explicit: true });
    expect(getQuarantineStore().contains(root)).toBe(false);
  });
});
