/**
 * Shared root-policy guard: temp/system trees, state-dir ancestors, direct
 * registry registration and unregistering a multi-root child.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { isDangerousProjectRoot } from '../dangerous-root.js';

const TEST_CONTEXT_KEYS = [
  'TRACE_MCP_MANAGED_BY',
  'VITEST',
  'NODE_ENV',
  'TRACE_MCP_ALLOW_TEST_ROOTS',
] as const;

type SavedEnv = Partial<Record<string, string>>;

function withoutTestContext(): () => void {
  const saved: SavedEnv = {};
  for (const key of TEST_CONTEXT_KEYS) {
    saved[key] = process.env[key];
    delete process.env[key];
  }
  return () => {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  };
}

const tmpRoots: string[] = [];

function makeTmp(tag: string): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), `trace-${tag}-`));
  tmpRoots.push(root);
  return root;
}

afterEach(() => {
  vi.unstubAllEnvs();
  vi.resetModules();
  for (const root of tmpRoots.splice(0)) {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

describe('isDangerousProjectRoot temp/system policy', () => {
  it('rejects every descendant of an OS temp tree on a live daemon', () => {
    const restore = withoutTestContext();
    try {
      for (const root of [
        '/private/var/folders/ab/cd/T/multica-probe-xyz',
        '/var/folders/ab/cd/T/multica-probe-xyz',
        '/tmp/agent-scratch/probe',
        '/private/tmp/agent-scratch/probe',
        '/var/tmp/agent-scratch/probe',
        '/private/var/tmp/agent-scratch/probe',
        '/private/var/db/whatever',
      ]) {
        expect(isDangerousProjectRoot(root), root).toBe('system directory');
      }
      // A normal project workspace still passes.
      expect(isDangerousProjectRoot('/Users/someone/work/app')).toBeNull();
    } finally {
      restore();
    }
  });

  it('keeps the specific fixture message for fixture-named paths', () => {
    const restore = withoutTestContext();
    try {
      expect(isDangerousProjectRoot('/tmp/trace-mcp-tra2941-isolated')).toBe(
        'test fixture path on live daemon',
      );
    } finally {
      restore();
    }
  });

  it('allows temp fixtures in an isolated test context', () => {
    const restore = withoutTestContext();
    try {
      vi.stubEnv('TRACE_MCP_ALLOW_TEST_ROOTS', '1');
      expect(isDangerousProjectRoot('/private/var/folders/ab/cd/T/probe')).toBeNull();
      vi.stubEnv('TRACE_MCP_ALLOW_TEST_ROOTS', '');
      vi.stubEnv('TRACE_MCP_MANAGED_BY', 'test');
      expect(isDangerousProjectRoot('/tmp/probe')).toBeNull();
    } finally {
      restore();
    }
  });

  it('rejects an ancestor that contains the configured state directory', () => {
    const tmp = makeTmp('guard-state');
    const parent = path.join(tmp, 'workspace');
    const dataDir = path.join(parent, '.trace-state');
    fs.mkdirSync(dataDir, { recursive: true });
    vi.stubEnv('TRACE_MCP_DATA_DIR', dataDir);
    const restore = withoutTestContext();
    try {
      expect(isDangerousProjectRoot(parent)).toBe('contains trace state directory');
      // The sibling is outside the state dir but still inside the temp tree.
      expect(isDangerousProjectRoot(path.join(tmp, 'sibling'))).toBe('system directory');
    } finally {
      restore();
    }
    // Isolated test context: fixture HOME/state dirs live inside temp roots,
    // so containment is exempt (the temp-tree rule still applies on live daemons).
    vi.stubEnv('TRACE_MCP_MANAGED_BY', 'test');
    expect(isDangerousProjectRoot(parent)).toBeNull();
  });
});

describe('registry guard and unregister cleanup', () => {
  it('registerProject refuses a dangerous root even when called directly', async () => {
    const tmp = makeTmp('guard-registry');
    vi.stubEnv('TRACE_MCP_DATA_DIR', path.join(tmp, 'state'));
    const restore = withoutTestContext();
    try {
      vi.resetModules();
      const registry = await import('../registry.js');
      expect(() => registry.registerProject('/private/var/folders/ab/cd/T/multica-probe')).toThrow(
        /Refusing to register/,
      );
      expect(fs.existsSync(path.join(tmp, 'state', 'registry.json'))).toBe(false);
    } finally {
      restore();
    }
  });

  it('setupProject refuses a dangerous existing row instead of returning it', async () => {
    const tmp = makeTmp('guard-setup');
    const dataDir = path.join(tmp, 'state');
    fs.mkdirSync(dataDir, { recursive: true });
    vi.stubEnv('TRACE_MCP_DATA_DIR', dataDir);
    vi.resetModules();
    const registry = await import('../registry.js');
    const setup = await import('../project-setup.js');
    // The project root is the filesystem root (dangerous in every context) and
    // is seeded in the registry: the guard must run before the existing-entry
    // early return.
    const root = path.parse(tmp).root;
    fs.writeFileSync(
      path.join(dataDir, 'registry.json'),
      JSON.stringify({
        version: 1,
        projects: {
          [root]: {
            name: 'root',
            root,
            dbPath: path.join(dataDir, 'index', 'root.db'),
            lastIndexed: null,
            addedAt: new Date().toISOString(),
            explicit: true,
          },
        },
      }),
    );
    expect(registry.getProject(root)).not.toBeNull();
    expect(() => setup.setupProject(root, { explicit: true })).toThrow(/filesystem root/);
  });

  it('unregisterProject strips the removed child from a multi-root parent', async () => {
    const tmp = makeTmp('guard-unregister');
    vi.stubEnv('TRACE_MCP_DATA_DIR', path.join(tmp, 'state'));
    vi.resetModules();
    const registry = await import('../registry.js');
    const parent = path.join(tmp, 'monorepo');
    const child = path.join(parent, 'packages', 'app');
    fs.mkdirSync(child, { recursive: true });
    registry.registerProject(parent, { type: 'multi-root', children: [child] });
    registry.registerProject(child);
    expect(registry.getProject(parent)?.children).toEqual([child]);

    registry.unregisterProject(child);
    expect(registry.getProject(child)).toBeNull();
    expect(registry.getProject(parent)?.children).toEqual([]);
  });
});
