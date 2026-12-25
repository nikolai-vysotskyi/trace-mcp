/**
 * Explicit project removal must stick across restarts: it clears the registry
 * row AND the persisted `.config.json` `projects[<root>]` section.
 */
import fs from 'node:fs';
import path from 'node:path';
import { parse } from 'jsonc-parser';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { removeTmpDir, tmpRootOutsideTaskDir } from '../../../tests/test-utils.js';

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

describe('ProjectManager.removeProject clears persisted config section', () => {
  let tmpHome: string;
  let tmpProjects: string;
  let pmRef: { shutdown(): Promise<void> } | undefined;

  beforeEach(() => {
    tmpHome = tmpRootOutsideTaskDir('remove-config-home-');
    tmpProjects = tmpRootOutsideTaskDir('remove-config-proj-');
    vi.stubEnv('TRACE_MCP_DATA_DIR', tmpHome);
    vi.resetModules();
    pmRef = undefined;
  });

  afterEach(async () => {
    if (pmRef) {
      await pmRef.shutdown();
      pmRef = undefined;
    }
    vi.unstubAllEnvs();
    vi.resetModules();
    removeTmpDir(tmpHome);
    removeTmpDir(tmpProjects);
  });

  it('removes the registry row and .config.json section while staying removed on reload', async () => {
    const { ProjectManager } = await import('../project-manager.js');
    const { getProject, listProjects } = await import('../../registry.js');
    const { GLOBAL_CONFIG_PATH } = await import('../../global.js');

    const projectRoot = path.join(tmpProjects, 'app');
    fs.mkdirSync(projectRoot, { recursive: true });
    fs.writeFileSync(path.join(projectRoot, 'package.json'), '{"name":"app"}');

    const readPersistedProjects = (): Record<string, unknown> => {
      const parsed = parse(fs.readFileSync(GLOBAL_CONFIG_PATH, 'utf8')) as {
        projects?: Record<string, unknown>;
      };
      return parsed?.projects ?? {};
    };

    const pm = new ProjectManager();
    pmRef = pm;
    await pm.addProject(projectRoot, { watch: false });
    expect(getProject(projectRoot)).not.toBeNull();
    // Assert on the parsed `projects[<root>]` section, not a raw substring:
    // JSON escapes Windows backslashes (`C:\\Users\\...`), so the literal
    // regex/contains check only works for POSIX root spellings.
    expect(Object.keys(readPersistedProjects())).toContain(projectRoot);

    await pm.removeProject(projectRoot, { keepDbFiles: false });
    expect(getProject(projectRoot)).toBeNull();
    expect(listProjects()).toEqual([]);
    expect(Object.keys(readPersistedProjects())).not.toContain(projectRoot);

    // Simulated restart: reloading from disk does not resurrect the project.
    await pm.shutdown();
    pmRef = undefined;
    vi.resetModules();
    const { ProjectManager: FreshManager } = await import('../project-manager.js');
    const { listProjects: listFresh } = await import('../../registry.js');
    const fresh = new FreshManager();
    pmRef = fresh;
    await fresh.loadAllRegistered();
    expect(listFresh()).toEqual([]);
    expect(fresh.getProject(projectRoot)).toBeUndefined();
    expect(Object.keys(readPersistedProjects())).not.toContain(projectRoot);
  });
});
