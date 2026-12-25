/**
 * End-to-end daemon HTTP check for auto-pruning missing-folder projects:
 * a registered root whose folder is gone is removed from GET /api/projects,
 * registry.json and the index DB family on the next list request.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { spawnTestDaemon, type TestDaemonInstance } from '../helpers/test-daemon.js';

interface RegistryFile {
  version: number;
  projects: Record<string, { dbPath: string; [key: string]: unknown }>;
}

function seedRegistryEntry(dataDir: string, root: string, dbPath: string): RegistryFile {
  const registryPath = path.join(dataDir, 'registry.json');
  const registry = JSON.parse(fs.readFileSync(registryPath, 'utf-8')) as RegistryFile;
  registry.projects[root] = {
    name: path.basename(root),
    root,
    dbPath,
    lastIndexed: null,
    addedAt: new Date().toISOString(),
  };
  fs.writeFileSync(registryPath, JSON.stringify(registry, null, 2));
  fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  fs.writeFileSync(dbPath, 'fake-db');
  fs.writeFileSync(`${dbPath}-wal`, 'fake-wal');
  return registry;
}

function readRegistry(dataDir: string): RegistryFile {
  return JSON.parse(fs.readFileSync(path.join(dataDir, 'registry.json'), 'utf-8')) as RegistryFile;
}

async function listProjects(baseUrl: string): Promise<Array<{ root: string; status: string }>> {
  const res = await fetch(`${baseUrl}/api/projects`, { signal: AbortSignal.timeout(5_000) });
  expect(res.ok).toBe(true);
  const body = (await res.json()) as { projects?: Array<{ root: string; status: string }> };
  return body.projects ?? [];
}

describe('daemon HTTP missing-root pruning', () => {
  let daemon: TestDaemonInstance | null = null;
  let fixtureRoot = '';

  beforeAll(async () => {
    fixtureRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-missing-root-http-'));
    daemon = await spawnTestDaemon();
  }, 60_000);

  afterAll(async () => {
    try {
      await daemon?.stop();
    } finally {
      daemon = null;
      if (fixtureRoot) fs.rmSync(fixtureRoot, { recursive: true, force: true });
    }
  }, 30_000);

  it('prunes a missing root on the project-list request', async () => {
    if (!daemon) throw new Error('daemon not spawned');
    const baseUrl = daemon.baseUrl;
    const dataDir = daemon.dataDir;

    const gone = path.join(fixtureRoot, 'gone-project');
    const goneDb = path.join(dataDir, 'index', 'gone-project.db');
    seedRegistryEntry(dataDir, gone, goneDb);

    const afterPrune = await listProjects(baseUrl);
    expect(afterPrune.some((p) => p.root === gone)).toBe(false);
    expect(readRegistry(dataDir).projects[gone]).toBeUndefined();
    expect(fs.existsSync(goneDb)).toBe(false);
    expect(fs.existsSync(`${goneDb}-wal`)).toBe(false);
  });
});
