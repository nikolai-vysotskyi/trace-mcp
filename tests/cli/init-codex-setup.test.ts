/**
 * `trace-mcp init --mcp-client codex` must run the full Codex setup in
 * interactive mode too (PR #2202 review, init.ts P1).
 *
 * Two bugs were caught in review:
 *   - `selectedClients` was only seeded from `opts.mcpClient` in the
 *     non-interactive branch, but interactive Q1 is skipped when
 *     `--mcp-client` is set — so `selectedClients` stayed empty and step 4c
 *     (`installCodexSetup`) never ran for the documented interactive command.
 *   - the Codex step was gated on the Claude-only enforcement-level
 *     `installHooks` flag, which interactive mode forces to `false` for every
 *     non-Claude client — so selecting codex wrote only AGENTS.md and skipped
 *     the execpolicy rules, guard-mode=strict and hook-trust seeding.
 *
 * Drives the real `initCommand` through `.parseAsync` with every collaborator
 * mocked (no filesystem writes outside the OS temp dir, no prompts, no app
 * install).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { installCodexSetupMock, configureMcpClientsMock, updateAgentsMdMock } = vi.hoisted(() => ({
  installCodexSetupMock: vi.fn(async () => [
    { target: '~/.codex/rules/trace-mcp.rules', action: 'created', detail: 'rules' },
  ]),
  configureMcpClientsMock: vi.fn(() => []),
  updateAgentsMdMock: vi.fn(() => ({ target: 'AGENTS.md', action: 'skipped', detail: '' })),
}));

vi.mock('@clack/prompts', () => ({
  intro: vi.fn(),
  note: vi.fn(),
  outro: vi.fn(),
  select: vi.fn(async () => 'max'),
  multiselect: vi.fn(async () => ['claude-code']),
  // Q4 "Register and index current project?" → no.
  confirm: vi.fn(async () => false),
  spinner: vi.fn(() => ({ start: vi.fn(), stop: vi.fn() })),
  log: {
    error: vi.fn(),
    warn: vi.fn(),
    info: vi.fn(),
    message: vi.fn(),
    step: vi.fn(),
    success: vi.fn(),
  },
  cancel: vi.fn(),
  isCancel: vi.fn(() => false),
}));
vi.mock('../../src/init/codex.js', () => ({
  installCodexSetup: installCodexSetupMock,
}));
vi.mock('../../src/init/launcher.js', () => ({
  setupLauncher: vi.fn(() => []),
}));
vi.mock('../../src/init/mcp-client.js', () => ({
  configureMcpClients: configureMcpClientsMock,
}));
vi.mock('../../src/init/hooks.js', () => ({
  installGuardHook: vi.fn(() => ({ target: 'hook', action: 'skipped', detail: '' })),
  installMirrorHook: vi.fn(() => ({ target: 'mirror', action: 'skipped', detail: '' })),
  isMirrorHookInstalled: vi.fn(() => false),
  installReindexHook: vi.fn(() => ({ target: 'reindex', action: 'skipped', detail: '' })),
  installPrecompactHook: vi.fn(() => ({ target: 'precompact', action: 'skipped', detail: '' })),
  installPackLatchHook: vi.fn(() => ({ target: 'pack-latch', action: 'skipped', detail: '' })),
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
  detectTweakccPrompts: vi.fn(() => ({ installed: false })),
  TWEAKCC_SPEC: {},
}));
vi.mock('../../src/init/hermes-hooks.js', () => ({
  installHermesHooks: vi.fn(() => []),
}));
vi.mock('../../src/init/agents-md.js', () => ({
  updateAgentsMd: updateAgentsMdMock,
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
  getDbPath: vi.fn(() => '/tmp/trace-mcp-init-codex-test.db'),
}));
vi.mock('../../src/db/schema.js', () => ({
  initializeDatabase: vi.fn(() => ({ close: vi.fn() })),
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
    return { indexAll: vi.fn(async () => ({ indexed: 0, skipped: 0, errors: 0, durationMs: 1 })) };
  }),
}));

const { initCommand } = await import('../../src/cli/init.js');
const { confirm } = await import('@clack/prompts');

let logSpy: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  vi.clearAllMocks();
  delete process.env.TRACE_MCP_SLIM_PAYLOAD;
  logSpy = vi.spyOn(console, 'log').mockImplementation(() => {});
});
afterEach(() => {
  logSpy.mockRestore();
});

describe('trace-mcp init --mcp-client codex', () => {
  it('interactive mode: selects codex and runs the full Codex setup (not gated on Claude hooks)', async () => {
    await initCommand.parseAsync(['node', 'trace-mcp', '--mcp-client', 'codex', '--skip-app']);

    // Interactive mode really was active: Q4 (index?) ran.
    expect(confirm).toHaveBeenCalled();
    // selectedClients was seeded from --mcp-client, so the client + Codex steps ran.
    expect(configureMcpClientsMock).toHaveBeenCalledWith(
      ['codex'],
      expect.any(String),
      expect.objectContaining({ scope: 'global' }),
    );
    expect(installCodexSetupMock).toHaveBeenCalledTimes(1);
    expect(installCodexSetupMock).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ installHooks: true }),
    );
  });

  it('interactive mode with --skip-hooks: Codex receives installHooks=false (user opt-out only)', async () => {
    await initCommand.parseAsync([
      'node',
      'trace-mcp',
      '--mcp-client',
      'codex',
      '--skip-hooks',
      '--skip-app',
    ]);

    expect(installCodexSetupMock).toHaveBeenCalledTimes(1);
    expect(installCodexSetupMock).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ installHooks: false }),
    );
  });

  it('non-interactive --yes: full Codex setup (installHooks=true), no interactive prompts', async () => {
    await initCommand.parseAsync([
      'node',
      'trace-mcp',
      '--yes',
      '--mcp-client',
      'codex',
      '--skip-app',
    ]);

    expect(confirm).not.toHaveBeenCalled();
    expect(installCodexSetupMock).toHaveBeenCalledTimes(1);
    expect(installCodexSetupMock).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({ installHooks: true }),
    );
  });
});
