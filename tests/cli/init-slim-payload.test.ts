/**
 * Slim Rust-staged app payloads ship no `dist/grammars`, so the trimmed TS CLI
 * must not run `init`'s automatic upgrade reindex. The app bridge sets
 * `TRACE_MCP_SLIM_PAYLOAD=1` when delegating `init` to the TS CLI; init still
 * applies DB migrations but skips `pipeline.indexAll()`.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { indexAllMock, closeMock } = vi.hoisted(() => ({
  indexAllMock: vi.fn(async () => ({ indexed: 3, skipped: 0, errors: 0, durationMs: 1 })),
  closeMock: vi.fn(),
}));

vi.mock('../../src/init/launcher.js', () => ({
  setupLauncher: vi.fn(() => []),
}));
vi.mock('../../src/init/mcp-client.js', () => ({
  configureMcpClients: vi.fn(() => []),
}));
vi.mock('../../src/init/hooks.js', () => ({
  installGuardHook: vi.fn(() => ({ target: 'hook', action: 'skipped', detail: '' })),
  installPackLatchHook: vi.fn(() => ({ target: 'pack-latch', action: 'skipped', detail: '' })),
  installMirrorHook: vi.fn(() => ({ target: 'mirror', action: 'skipped', detail: '' })),
  isMirrorHookInstalled: vi.fn(() => false),
  installReindexHook: vi.fn(() => ({ target: 'reindex', action: 'skipped', detail: '' })),
  installPrecompactHook: vi.fn(() => ({ target: 'precompact', action: 'skipped', detail: '' })),
  installWorktreeHook: vi.fn(() => []),
  installLifecycleHooks: vi.fn(() => []),
  cleanupLegacyHooks: vi.fn(() => []),
  migrateLegacyToolPrefix: vi.fn(() => []),
}));
vi.mock('../../src/init/ide-rules.js', () => ({
  installCursorRules: vi.fn(() => []),
  installWindsurfRules: vi.fn(() => []),
}));
vi.mock('../../src/init/tweakcc.js', () => ({
  installTweakccPrompts: vi.fn(() => []),
  detectTweakccPrompts: vi.fn(() => []),
  TWEAKCC_SPEC: {},
}));
vi.mock('../../src/init/hermes-hooks.js', () => ({
  installHermesHooks: vi.fn(() => []),
}));
vi.mock('../../src/init/agents-md.js', () => ({
  updateAgentsMd: vi.fn(() => ({ target: 'AGENTS.md', action: 'skipped', detail: '' })),
}));
vi.mock('../../src/init/claude-md.js', () => ({
  updateClaudeMd: vi.fn(() => ({ target: 'CLAUDE.md', action: 'skipped', detail: '' })),
}));
vi.mock('../../src/init/version-stamp.js', () => ({
  writeStampedVersion: vi.fn(),
}));
vi.mock('../../src/init/conflict-detector.js', () => ({
  detectConflicts: vi.fn(() => ({ conflicts: [] })),
}));
vi.mock('../../src/init/conflict-resolver.js', () => ({
  fixAllConflicts: vi.fn(() => []),
}));
vi.mock('../../src/init/detector.js', () => ({
  detectGuardHook: vi.fn(() => ({ hasGuardHook: false, guardHookVersion: null })),
  detectMcpClients: vi.fn(() => []),
  detectProject: vi.fn(() => ({})),
}));
vi.mock('../../src/cli/preflight.js', () => ({
  runPreflight: vi.fn(() => ({ ok: true, checks: [] })),
}));
vi.mock('../../src/cli/daemon.js', () => ({
  ensureDaemonRunning: vi.fn(async () => false),
}));
vi.mock('../../src/cli/install-app.js', () => ({
  installGuiApp: vi.fn(async () => ({ installed: false })),
  isAppInstalled: vi.fn(() => true),
  isAppOutdated: vi.fn(() => false),
}));
vi.mock('../../src/project-root.js', () => ({
  discoverChildProjects: vi.fn(() => []),
  findProjectRoot: vi.fn(() => {
    throw new Error('no project root');
  }),
  hasRootMarkers: vi.fn(() => false),
}));
vi.mock('../../src/project-setup.js', () => ({
  setupProject: vi.fn(() => ({ entry: { name: 'demo' } })),
}));
vi.mock('../../src/registry.js', () => ({
  getProject: vi.fn(() => null),
  listProjects: vi.fn(() => []),
  registerProject: vi.fn(),
  unregisterProject: vi.fn(),
  updateLastIndexed: vi.fn(),
}));
vi.mock('../../src/config.js', () => ({
  loadConfig: vi.fn(async () => ({ isErr: () => false, value: {} })),
}));
vi.mock('../../src/config-jsonc.js', () => ({
  migrateGlobalConfig: vi.fn(() => ({ changed: false })),
  readGlobalConfigText: vi.fn(() => '{}'),
  modifyGlobalConfigJsonc: vi.fn(),
  removeProjectConfigJsonc: vi.fn(),
  saveProjectConfigJsonc: vi.fn(),
}));
vi.mock('../../src/global.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/global.js')>()),
  ensureGlobalDirs: vi.fn(),
  getDbPath: vi.fn(() => '/tmp/trace-mcp-init-test.db'),
}));
vi.mock('../../src/db/schema.js', () => ({
  initializeDatabase: vi.fn(() => ({ close: closeMock })),
}));
vi.mock('../../src/db/store.js', () => ({
  Store: vi.fn(function Store() {
    return {};
  }),
}));
vi.mock('../../src/plugin-api/registry.js', () => ({
  PluginRegistry: { createWithDefaults: vi.fn(() => ({})) },
}));
vi.mock('../../src/indexer/pipeline.js', () => ({
  IndexingPipeline: vi.fn(function IndexingPipeline() {
    return { indexAll: indexAllMock };
  }),
}));

const { initCommand } = await import('../../src/cli/init.js');
const { listProjects } = await import('../../src/registry.js');
const { initializeDatabase } = await import('../../src/db/schema.js');
const { setupProject } = await import('../../src/project-setup.js');
const { configureMcpClients } = await import('../../src/init/mcp-client.js');
const { readGlobalConfigText } = await import('../../src/config-jsonc.js');

const tempDirs: string[] = [];
beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(listProjects).mockReturnValue([]);
});
afterEach(() => {
  delete process.env.TRACE_MCP_SLIM_PAYLOAD;
  for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

describe('trace-mcp init in a slim Rust payload', () => {
  it('applies migrations but skips the upgrade reindex', async () => {
    const projectRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-init-slim-'));
    tempDirs.push(projectRoot);
    vi.mocked(listProjects).mockReturnValue([{ root: projectRoot, name: 'demo' } as never]);
    process.env.TRACE_MCP_SLIM_PAYLOAD = '1';
    const logSpy = vi.spyOn(console, 'log').mockImplementation(() => {});
    try {
      await initCommand.parseAsync([
        'node',
        'trace-mcp',
        '--yes',
        '--skip-hooks',
        '--skip-mcp-client',
        '--skip-claude-md',
        '--skip-app',
      ]);

      expect(initializeDatabase).toHaveBeenCalledTimes(1);
      expect(closeMock).toHaveBeenCalledTimes(1);
      expect(indexAllMock).not.toHaveBeenCalled();
      const output = logSpy.mock.calls.map((call) => call.join(' ')).join('\n');
      expect(output).toContain('reindex skipped in slim Rust payload');
    } finally {
      logSpy.mockRestore();
    }
  });

  it('refuses the --index register-and-index step without touching the pipeline', async () => {
    process.env.TRACE_MCP_SLIM_PAYLOAD = '1';
    const logSpy = vi.spyOn(console, 'log').mockImplementation(() => {});
    try {
      await initCommand.parseAsync([
        'node',
        'trace-mcp',
        '--yes',
        '--index',
        '--skip-hooks',
        '--skip-mcp-client',
        '--skip-claude-md',
        '--skip-app',
      ]);

      expect(setupProject).not.toHaveBeenCalled();
      expect(indexAllMock).not.toHaveBeenCalled();
      const output = logSpy.mock.calls.map((call) => call.join(' ')).join('\n');
      expect(output).toContain('Skipped indexing: slim Rust payload');
    } finally {
      logSpy.mockRestore();
    }
  });
});

it.each(['created', 'already_configured'] as const)(
  'reports pickup for client action %s without opening registered project databases',
  async (action) => {
    if (action === 'already_configured') {
      vi.mocked(readGlobalConfigText).mockReturnValueOnce('{"tools":{"agent_behavior":"strict"}}');
    }
    vi.mocked(configureMcpClients).mockReturnValueOnce([
      {
        target: '.claude.json',
        action,
        detail: action === 'already_configured' ? 'claude-code' : 'claude-code (global)',
      },
    ]);
    const logSpy = vi.spyOn(console, 'log').mockImplementation(() => {});
    try {
      await initCommand.parseAsync([
        'node',
        'trace-mcp',
        '--json',
        '--mcp-client',
        'claude-code',
        '--skip-hooks',
        '--skip-app',
        '--skip-upgrade',
      ]);
      expect(configureMcpClients).toHaveBeenCalledWith(
        ['claude-code'],
        expect.any(String),
        expect.any(Object),
      );
      expect(listProjects).not.toHaveBeenCalled();
      expect(initializeDatabase).not.toHaveBeenCalled();
      expect(indexAllMock).not.toHaveBeenCalled();
      expect(JSON.parse(logSpy.mock.calls.at(-1)![0]).clientActions).toEqual([
        { client: 'claude-code', pickup: 'restart-session' },
      ]);
    } finally {
      logSpy.mockRestore();
    }
  },
);
