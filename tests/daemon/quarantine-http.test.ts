/**
 * End-to-end daemon HTTP contract for the bounded preflight and persisted
 * quarantine: reindexing a project that grew past its limits quarantines it
 * (status error in /health and /api/projects, no resident runtime), and an
 * explicit reindex after shrinking clears the quarantine and loads it again.
 *
 * Uses the isolated test-daemon harness (ephemeral port + throwaway data dir),
 * never the live daemon.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { spawnTestDaemon, type TestDaemonInstance } from '../helpers/test-daemon.js';

interface HealthProject {
  root: string;
  status: string;
  resident?: boolean;
  error?: string;
  warning?: string;
}

async function getHealth(baseUrl: string): Promise<HealthProject[]> {
  const res = await fetch(`${baseUrl}/health`, { signal: AbortSignal.timeout(5_000) });
  expect(res.ok).toBe(true);
  const body = (await res.json()) as { projects?: HealthProject[] };
  return body.projects ?? [];
}

async function getProjects(baseUrl: string): Promise<HealthProject[]> {
  const res = await fetch(`${baseUrl}/api/projects`, { signal: AbortSignal.timeout(5_000) });
  expect(res.ok).toBe(true);
  const body = (await res.json()) as { projects?: HealthProject[] };
  return body.projects ?? [];
}

async function waitForHealthProject(
  baseUrl: string,
  root: string,
  predicate: (project: HealthProject | undefined) => boolean,
  timeoutMs = 30_000,
): Promise<HealthProject | undefined> {
  const deadline = Date.now() + timeoutMs;
  let last: HealthProject | undefined;
  while (Date.now() < deadline) {
    try {
      const projects = await getHealth(baseUrl);
      last = projects.find((p) => p.root === root);
      if (predicate(last)) return last;
    } catch {
      /* daemon busy/restarting — retry */
    }
    await new Promise((r) => setTimeout(r, 150));
  }
  throw new Error(`Timed out waiting for health project ${root}; last=${JSON.stringify(last)}`);
}

describe('daemon HTTP quarantine contract', () => {
  let daemon: TestDaemonInstance | null = null;
  let projectRoot = '';

  beforeAll(async () => {
    projectRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-quarantine-http-'));
    // index.ts is the only indexable file at registration (1 <= max_files 1).
    // package.json is not matched by default include globs, so the filtered
    // preflight (like the indexer) does not count it.
    fs.writeFileSync(path.join(projectRoot, 'package.json'), '{"name":"quarantine-http"}');
    fs.writeFileSync(path.join(projectRoot, 'index.ts'), 'export const one = 1;\n');
    // A local `.trace.json` override survives setupProject()'s generated
    // `.trace-mcp/.config.json` (cosmiconfig searches `.trace.json` first).
    fs.writeFileSync(
      path.join(projectRoot, '.trace.json'),
      JSON.stringify({ security: { max_files: 1 } }),
    );
    daemon = await spawnTestDaemon();
  }, 60_000);

  afterAll(async () => {
    try {
      await daemon?.stop();
    } finally {
      daemon = null;
      if (projectRoot) fs.rmSync(projectRoot, { recursive: true, force: true });
    }
  }, 30_000);

  it('quarantines on reindex when oversized, surfaces error, and recovers on explicit reindex', async () => {
    if (!daemon) throw new Error('daemon not spawned');
    const baseUrl = daemon.baseUrl;

    const added = await fetch(`${baseUrl}/api/projects`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Trace-Token': daemon.token },
      body: JSON.stringify({ root: projectRoot }),
    });
    expect(added.status).toBe(201);

    const ready = await waitForHealthProject(
      baseUrl,
      projectRoot,
      (p) => p?.status === 'ready' && p.resident === true,
    );
    expect(ready?.root).toBe(projectRoot);

    // Grow the root past security.max_files = 1, then explicitly reindex.
    fs.writeFileSync(path.join(projectRoot, 'extra.ts'), 'export const extra = 1;\n');
    const reindexRes = await fetch(
      `${baseUrl}/api/projects/reindex?project=${encodeURIComponent(projectRoot)}`,
      { method: 'POST', headers: { 'X-Trace-Token': daemon.token } },
    );
    expect([202, 503]).toContain(reindexRes.status);

    const errored = await waitForHealthProject(
      baseUrl,
      projectRoot,
      (p) => p?.status === 'error' && Boolean(p.error),
    );
    expect(errored?.resident).toBe(false);
    expect(errored?.error).toMatch(/max_files/);

    // Both payload builders surface the same error detail.
    const apiProjects = await getProjects(baseUrl);
    expect(apiProjects.find((p) => p.root === projectRoot)).toMatchObject({
      status: 'error',
      resident: false,
    });
    expect(apiProjects.find((p) => p.root === projectRoot)?.error).toMatch(/max_files/);

    // Registered (still removable) and persisted in quarantine.json.
    const registry = JSON.parse(
      fs.readFileSync(path.join(daemon.dataDir, 'registry.json'), 'utf-8'),
    ) as { projects?: Record<string, unknown> };
    expect(Object.keys(registry.projects ?? {})).toContain(projectRoot);
    const quarantine = JSON.parse(
      fs.readFileSync(path.join(daemon.dataDir, 'quarantine.json'), 'utf-8'),
    ) as { version: number; entries: Record<string, { root: string; reason: string }> };
    expect(quarantine.version).toBe(1);
    expect(quarantine.entries[projectRoot]).toMatchObject({
      root: projectRoot,
      reason: 'oversized',
    });

    // Fix the tree and explicitly reindex: the quarantine is cleared, the root
    // reloads, and it becomes ready again.
    fs.rmSync(path.join(projectRoot, 'extra.ts'));
    const recoverRes = await fetch(
      `${baseUrl}/api/projects/reindex?project=${encodeURIComponent(projectRoot)}`,
      { method: 'POST', headers: { 'X-Trace-Token': daemon.token } },
    );
    expect([202, 503]).toContain(recoverRes.status);
    const recovered = await waitForHealthProject(
      baseUrl,
      projectRoot,
      (p) => p?.status === 'ready' && p.resident === true,
    );
    expect(recovered?.error).toBeUndefined();
    const quarantineAfter = JSON.parse(
      fs.readFileSync(path.join(daemon.dataDir, 'quarantine.json'), 'utf-8'),
    ) as { entries: Record<string, unknown> };
    expect(quarantineAfter.entries[projectRoot]).toBeUndefined();
  }, 60_000);

  it('raises the project limit and reindexes via /api/projects/raise-limit', async () => {
    if (!daemon) throw new Error('daemon not spawned');
    const baseUrl = daemon.baseUrl;

    // Grow past the local .trace.json security.max_files = 1 and quarantine.
    fs.writeFileSync(path.join(projectRoot, 'extra.ts'), 'export const extra = 1;\n');
    const reindexRes = await fetch(
      `${baseUrl}/api/projects/reindex?project=${encodeURIComponent(projectRoot)}`,
      { method: 'POST', headers: { 'X-Trace-Token': daemon.token } },
    );
    expect([202, 503]).toContain(reindexRes.status);
    const errored = await waitForHealthProject(
      baseUrl,
      projectRoot,
      (p) => p?.status === 'error' && Boolean(p.error),
    );
    expect(errored?.error).toMatch(/max_files/);

    // One-click recovery: raise the limit, clear quarantine and force reindex.
    const raised = await fetch(
      `${baseUrl}/api/projects/raise-limit?project=${encodeURIComponent(projectRoot)}`,
      { method: 'POST', headers: { 'X-Trace-Token': daemon.token } },
    );
    expect(raised.status).toBe(202);
    const body = (await raised.json()) as {
      status: string;
      project: string;
      limits: { max_files: number; max_total_bytes: number };
    };
    expect(body.status).toBe('reindex_started');
    expect(body.limits.max_files).toBeGreaterThanOrEqual(100_000);

    const ready = await waitForHealthProject(
      baseUrl,
      projectRoot,
      (p) => p?.status === 'ready' && p.resident === true,
      60_000,
    );
    expect(ready?.error).toBeUndefined();

    // The local override that caused the quarantine was raised too; the
    // unbreached byte limit stayed unset (no unwanted explicit override).
    const local = JSON.parse(fs.readFileSync(path.join(projectRoot, '.trace.json'), 'utf-8')) as {
      security?: { max_files?: number; max_total_bytes?: number };
    };
    expect(local.security?.max_files).toBe(100_000);
    expect(local.security?.max_total_bytes).toBeUndefined();
    const quarantineAfter = JSON.parse(
      fs.readFileSync(path.join(daemon.dataDir, 'quarantine.json'), 'utf-8'),
    ) as { entries: Record<string, unknown> };
    expect(quarantineAfter.entries[projectRoot]).toBeUndefined();
  }, 60_000);
});
