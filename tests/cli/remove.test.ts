/**
 * Behavioral tests for src/cli/remove.ts — `trace-mcp remove [dir]`.
 *
 * Drives the real `removeCommand` (a commander.js Command) through
 * `.parseAsync`, with every collaborator mocked: registry lookups, config
 * removal, topology cleanup, filesystem, and the @clack/prompts confirm
 * dialog. This exercises the actual option-parsing + branching logic
 * (not-registered / single-project / multi-root with 0, 1, or 2+ remaining
 * children / --force / --keep-db / --json) without touching a real project,
 * DB file, or terminal prompt.
 */
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('node:fs', async (importOriginal) => {
  const actual = await importOriginal<typeof fs>();
  return {
    ...actual,
    default: { ...actual, existsSync: vi.fn(), statSync: vi.fn(), unlinkSync: vi.fn() },
    existsSync: vi.fn(),
    statSync: vi.fn(),
    unlinkSync: vi.fn(),
  };
});

vi.mock('../../src/config-jsonc.js', () => ({
  removeProjectConfigJsonc: vi.fn(),
}));

vi.mock('../../src/project-root.js', () => ({
  findProjectRoot: vi.fn(),
}));

vi.mock('../../src/registry.js', () => ({
  findParentProject: vi.fn(),
  getProject: vi.fn(),
  listProjects: vi.fn(() => []),
  unregisterProject: vi.fn(),
}));

vi.mock('../../src/db-holders.js', () => ({
  hasLiveHolderOrUnknown: vi.fn(() => false),
  releaseDbHolder: vi.fn(),
  removeHoldersDir: vi.fn(),
}));

vi.mock('../../src/topology/topology-db.js', () => ({
  TopologyStore: vi.fn(function TopologyStore() {
    return {
      removeByRepoRoot: vi.fn(() => ({ subprojects: 0, services: 0 })),
      close: vi.fn(),
    };
  }),
}));

vi.mock('@clack/prompts', () => ({
  intro: vi.fn(),
  outro: vi.fn(),
  note: vi.fn(),
  cancel: vi.fn(),
  isCancel: vi.fn(() => false),
  confirm: vi.fn(async () => true),
  log: { warn: vi.fn(), info: vi.fn() },
}));

const { removeCommand } = await import('../../src/cli/remove.js');
const { findProjectRoot } = await import('../../src/project-root.js');
const { findParentProject, getProject, listProjects, unregisterProject } = await import(
  '../../src/registry.js'
);
const { hasLiveHolderOrUnknown, releaseDbHolder } = await import('../../src/db-holders.js');
const { removeProjectConfigJsonc: removeProjectConfig } = await import('../../src/config-jsonc.js');
const p = await import('@clack/prompts');

const mockExistsSync = vi.mocked(fs.existsSync);
const mockStatSync = vi.mocked(fs.statSync);
const mockUnlinkSync = vi.mocked(fs.unlinkSync);
const mockFindProjectRoot = vi.mocked(findProjectRoot);
const mockFindParentProject = vi.mocked(findParentProject);
const mockGetProject = vi.mocked(getProject);
const mockListProjects = vi.mocked(listProjects);
const mockHasLiveHolder = vi.mocked(hasLiveHolderOrUnknown);
const mockReleaseHolder = vi.mocked(releaseDbHolder);
const mockUnregisterProject = vi.mocked(unregisterProject);
const mockRemoveProjectConfig = vi.mocked(removeProjectConfig);

async function run(args: string[]): Promise<void> {
  await removeCommand.parseAsync(['node', 'trace-mcp-remove', ...args]);
}

let logSpy: ReturnType<typeof vi.spyOn>;
let errorSpy: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  vi.clearAllMocks();
  mockExistsSync.mockReturnValue(true);
  mockStatSync.mockReturnValue({ size: 1024, mtimeMs: 0 } as fs.Stats);
  mockFindParentProject.mockReturnValue(null);
  mockListProjects.mockReturnValue([]);
  mockHasLiveHolder.mockReturnValue(false);
  logSpy = vi.spyOn(console, 'log').mockImplementation(() => {});
  errorSpy = vi.spyOn(console, 'error').mockImplementation(() => {});
});

afterEach(() => {
  logSpy.mockRestore();
  errorSpy.mockRestore();
  vi.mocked(p.confirm)
    .mockReset()
    .mockImplementation(async () => true);
  vi.mocked(p.isCancel).mockReset().mockReturnValue(false);
});

describe('remove — not registered', () => {
  it('emits a not_registered JSON payload and does not touch fs/registry', async () => {
    mockFindProjectRoot.mockReturnValue('/proj/unregistered');
    mockGetProject.mockReturnValue(null);

    await run(['/proj/unregistered', '--json']);

    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"status":"not_registered"');
    expect(mockUnregisterProject).not.toHaveBeenCalled();
    expect(mockUnlinkSync).not.toHaveBeenCalled();
  });

  it('falls back to the resolved dir when findProjectRoot throws', async () => {
    mockFindProjectRoot.mockImplementation(() => {
      throw new Error('no root markers');
    });
    mockGetProject.mockReturnValue(null);

    await run(['/proj/no-markers', '--json']);

    // remove.ts's fallback uses `resolvedDir = path.resolve(dir)`, not the raw
    // arg — on win32 `path.resolve('/proj/...')` rewrites the leading "/" onto
    // the current drive, so the expectation must go through the same resolve()
    // the SUT applies (TRA-73).
    expect(mockGetProject).toHaveBeenCalledWith(path.resolve('/proj/no-markers'));
  });
});

describe('remove — single project', () => {
  const entry = {
    name: 'myapp',
    root: '/proj/myapp',
    dbPath: '/idx/myapp-abc123.db',
    lastIndexed: null,
    addedAt: 'x',
  };

  beforeEach(() => {
    mockFindProjectRoot.mockReturnValue('/proj/myapp');
    mockGetProject.mockReturnValue(entry);
  });

  it('--force --json removes without prompting and deletes the DB', async () => {
    await run(['/proj/myapp', '--force', '--json']);

    expect(p.confirm).not.toHaveBeenCalled();
    expect(mockUnlinkSync).toHaveBeenCalledWith(entry.dbPath);
    // TRA-1864: the whole DB family goes, not just the base .db.
    expect(mockUnlinkSync).toHaveBeenCalledWith(`${entry.dbPath}-wal`);
    expect(mockUnlinkSync).toHaveBeenCalledWith(`${entry.dbPath}-shm`);
    expect(mockRemoveProjectConfig).toHaveBeenCalledWith(entry.root);
    expect(mockUnregisterProject).toHaveBeenCalledWith(entry.root);

    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"status": "removed"');
    expect(printed).toContain('"dbDeleted": true');
  });

  it('--keep-db skips deleting the database file', async () => {
    await run(['/proj/myapp', '--force', '--keep-db', '--json']);

    expect(mockUnlinkSync).not.toHaveBeenCalled();
    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"dbDeleted": false');
  });

  it('respects a declined confirmation prompt (non-JSON, no --force)', async () => {
    vi.mocked(p.confirm).mockResolvedValue(false);

    await run(['/proj/myapp']);

    expect(mockUnregisterProject).not.toHaveBeenCalled();
    expect(mockUnlinkSync).not.toHaveBeenCalled();
    expect(p.cancel).toHaveBeenCalled();
  });

  it('treats an isCancel() prompt result as a cancellation', async () => {
    vi.mocked(p.isCancel).mockReturnValue(true);

    await run(['/proj/myapp']);

    expect(mockUnregisterProject).not.toHaveBeenCalled();
  });

  it('proceeds without prompting when --force is set, even without --json', async () => {
    await run(['/proj/myapp', '--force']);

    expect(p.confirm).not.toHaveBeenCalled();
    expect(mockUnregisterProject).toHaveBeenCalledWith(entry.root);
  });

  it('does not unlink the DB when it does not exist on disk', async () => {
    mockExistsSync.mockReturnValue(false);

    await run(['/proj/myapp', '--force', '--json']);

    expect(mockUnlinkSync).not.toHaveBeenCalled();
    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"dbDeleted": false');
  });
});

describe('remove — multi-root child', () => {
  const parent = {
    name: 'monorepo',
    root: '/proj/monorepo',
    dbPath: '/idx/monorepo-abc123.db',
    type: 'multi-root',
    children: ['/proj/monorepo/a', '/proj/monorepo/b'],
  };

  it('removing the entire multi-root when 0 children remain', async () => {
    mockFindProjectRoot.mockReturnValue('/proj/monorepo/a');
    mockFindParentProject.mockReturnValue({
      ...parent,
      children: ['/proj/monorepo/a'],
    });

    await run(['/proj/monorepo/a', '--force', '--json']);

    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"status": "removed_multi_root"');
    expect(mockUnregisterProject).toHaveBeenCalledWith(parent.root);
  });

  it('converts to a single project when exactly 1 child remains', async () => {
    mockFindProjectRoot.mockReturnValue('/proj/monorepo/a');
    mockFindParentProject.mockReturnValue(parent);

    await run(['/proj/monorepo/a', '--force', '--json']);

    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"status": "excluded_from_multi_root"');
    expect(printed).toContain('"remaining": "b"');
    expect(printed).toMatch(/trace-mcp add \/proj\/monorepo\/b/);
  });

  it('keeps the multi-root registered (with a re-add hint) when 2+ children remain', async () => {
    mockFindProjectRoot.mockReturnValue('/proj/monorepo/a');
    mockFindParentProject.mockReturnValue({
      ...parent,
      children: ['/proj/monorepo/a', '/proj/monorepo/b', '/proj/monorepo/c'],
    });

    await run(['/proj/monorepo/a', '--force', '--json']);

    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"status": "excluded_from_multi_root"');
    expect(printed).toMatch(/"remaining": \[\s*"b",\s*"c"\s*\]/);
    // Parent is unregistered either way — user must re-add.
    expect(mockUnregisterProject).toHaveBeenCalledWith(parent.root);
  });

  it('respects a declined confirmation for multi-root removal (non-JSON)', async () => {
    mockFindProjectRoot.mockReturnValue('/proj/monorepo/a');
    mockFindParentProject.mockReturnValue(parent);
    vi.mocked(p.confirm).mockResolvedValue(false);

    await run(['/proj/monorepo/a']);

    expect(mockUnregisterProject).not.toHaveBeenCalled();
  });
});

describe('remove — shared dbPath (TRA-1887 / GH#1371 edge 2)', () => {
  const canonical = {
    name: 'myapp',
    root: '/proj/myapp',
    dbPath: '/idx/myapp-abc123.db',
    lastIndexed: null,
    addedAt: 'x',
  };
  const clone = {
    name: 'myapp',
    root: '/tmp/clone-myapp',
    dbPath: '/idx/myapp-abc123.db',
    lastIndexed: null,
    addedAt: 'y',
  };

  beforeEach(() => {
    mockFindProjectRoot.mockReturnValue(clone.root);
    mockFindParentProject.mockReturnValue(null);
    mockGetProject.mockReturnValue(clone);
  });

  it('clone sharing canonical dbPath unregisters clone but keeps the DB file', async () => {
    // Another registry entry still points at the same dbPath.
    mockListProjects.mockReturnValue([clone, canonical]);
    mockHasLiveHolder.mockReturnValue(false);

    await run([clone.root, '--force', '--json']);

    expect(mockUnlinkSync).not.toHaveBeenCalled();
    expect(mockReleaseHolder).toHaveBeenCalledWith(clone.dbPath, clone.root);
    expect(mockRemoveProjectConfig).toHaveBeenCalledWith(clone.root);
    expect(mockUnregisterProject).toHaveBeenCalledWith(clone.root);

    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"status": "removed"');
    expect(printed).toContain('"dbDeleted": false');
    expect(printed).toContain('"dbKept": true');
    expect(printed).toContain('"dbShared": true');
    expect(printed).toContain('"dbSharedReason": "sibling"');
  });

  it('keeps the DB while a live holder claims it, even with no sibling row', async () => {
    mockListProjects.mockReturnValue([clone]);
    mockHasLiveHolder.mockReturnValue(true);

    await run([clone.root, '--force', '--json']);

    expect(mockUnlinkSync).not.toHaveBeenCalled();
    expect(mockUnregisterProject).toHaveBeenCalledWith(clone.root);

    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"dbSharedReason": "holder"');
  });

  it('deletes the DB when nobody else shares or holds it', async () => {
    mockListProjects.mockReturnValue([clone]);
    mockHasLiveHolder.mockReturnValue(false);

    await run([clone.root, '--force', '--json']);

    expect(mockUnlinkSync).toHaveBeenCalledWith(clone.dbPath);
    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"dbDeleted": true');
    expect(printed).toContain('"dbShared": false');
  });

  it('multi-root parent with shared dbPath keeps the DB on child exclude', async () => {
    const parent = {
      name: 'monorepo',
      root: '/proj/monorepo',
      dbPath: '/idx/shared-abc123.db',
      type: 'multi-root',
      children: ['/proj/monorepo/a', '/proj/monorepo/b'],
    };
    mockFindProjectRoot.mockReturnValue('/proj/monorepo/a');
    mockFindParentProject.mockReturnValue(parent);
    mockGetProject.mockReturnValue(null);
    // A sibling single-root entry shares the parent's dbPath.
    mockListProjects.mockReturnValue([
      parent,
      { name: 'other', root: '/proj/other', dbPath: parent.dbPath },
    ]);
    mockHasLiveHolder.mockReturnValue(false);

    await run(['/proj/monorepo/a', '--force', '--json']);

    expect(mockUnlinkSync).not.toHaveBeenCalled();
    expect(mockUnregisterProject).toHaveBeenCalledWith(parent.root);
    const printed = logSpy.mock.calls.map((c) => c.join(' ')).join('\n');
    expect(printed).toContain('"dbShared": true');
  });
});
