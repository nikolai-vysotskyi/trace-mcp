import type { execFile as ExecFile } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

/**
 * Stub `child_process.execFile` with a canned result per invocation.
 * updater.ts shells out twice: `npm root -g` (or `$SHELL -lc 'npm root -g'`)
 * and `npm install -g trace-mcp@<v> --force`.
 */
function stubExecFile(
  execFileMock: typeof ExecFile,
  impl: (cmd: string, args: string[]) => { status: number; stdout?: string; stderr?: string },
): void {
  vi.mocked(execFileMock).mockImplementation(((
    cmd: string,
    args: string[],
    _opts: unknown,
    cb: (err: Error | null, stdout: string, stderr: string) => void,
  ) => {
    const r = impl(cmd, args);
    const err =
      r.status === 0
        ? null
        : Object.assign(new Error('command failed'), {
            code: r.status,
          });
    cb(err, r.stdout ?? '', r.stderr ?? '');
    return {} as ReturnType<typeof ExecFile>;
  }) as unknown as typeof ExecFile);
}

// Mock fs before importing the module under test
vi.mock('node:fs');
vi.mock('node:https');
vi.mock('node:child_process');

// `updater.ts` writes the update-check cache via `atomicWriteJson`, which
// internally goes through `fs.openSync(tmp,…)` + `fs.writeFileSync(fd,body)` +
// `fs.renameSync(tmp,target)`. The existing `getWrittenCache()` helper looks
// for `mockFs.writeFileSync` calls whose first arg equals CACHE_PATH — that
// won't match a file descriptor. Re-route the helper to the simpler
// `fs.writeFileSync(target, body)` shape so this test stays focused on cache
// payload semantics, not on atomic-write plumbing.
vi.mock('../src/utils/atomic-write.js', async () => {
  const fsMod = await import('node:fs');
  type Opts = { indent?: number; trailingNewline?: boolean };
  const finalize = (payload: string, opts?: Opts) => {
    const trailingNewline = opts?.trailingNewline ?? true;
    return trailingNewline && !payload.endsWith('\n') ? `${payload}\n` : payload;
  };
  return {
    atomicWriteString: (target: string, payload: string, opts?: Opts) => {
      fsMod.default.writeFileSync(target, finalize(payload, opts));
    },
    atomicWriteJson: (target: string, data: unknown, opts?: Opts) => {
      const indent = opts?.indent ?? 2;
      fsMod.default.writeFileSync(target, finalize(JSON.stringify(data, null, indent), opts));
    },
  };
});

// Mock all dynamic-import targets so runPostUpdateMigrations doesn't need real modules
vi.mock('../src/config-jsonc.js', () => ({
  migrateGlobalConfig: vi.fn(() => ({ changed: false, added: [] })),
}));
vi.mock('../src/init/detector.js', () => ({
  detectGuardHook: vi.fn(() => ({ hasGuardHook: true, guardHookVersion: '0.5.0' })),
}));
vi.mock('../src/init/hooks.js', () => ({
  installGuardHook: vi.fn(() => ({ target: 'guard', action: 'updated' })),
  installPackLatchHook: vi.fn(() => ({ target: 'pack-latch', action: 'updated' })),
  installReindexHook: vi.fn(() => ({ target: 'reindex', action: 'updated' })),
  installPrecompactHook: vi.fn(() => ({ target: 'precompact', action: 'updated' })),
  installWorktreeHook: vi.fn(() => [{ target: 'worktree', action: 'updated' }]),
  installMirrorHook: vi.fn(() => ({ target: 'mirror', action: 'updated' })),
  isMirrorHookInstalled: vi.fn(() => false),
  migrateLegacyToolPrefix: vi.fn(() => []),
}));
vi.mock('../src/init/claude-md.js', () => ({
  updateClaudeMd: vi.fn(() => ({ target: 'claude-md', action: 'updated' })),
}));
vi.mock('../src/registry.js', () => ({
  listProjects: vi.fn(() => []),
  updateLastIndexed: vi.fn(),
  markAllProjectsPendingReindex: vi.fn(() => 0),
  clearPendingReindex: vi.fn(),
  getProject: vi.fn(() => null),
}));
vi.mock('../src/global.js', () => ({
  TRACE_MCP_HOME: '/tmp/test-trace-mcp',
  ensureGlobalDirs: vi.fn(),
  getDbPath: vi.fn((root: string) => path.join(root, '.trace-mcp.db')),
}));
vi.mock('../src/logger.js', () => ({
  logger: {
    debug: vi.fn(),
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
  },
}));

const mockFs = vi.mocked(fs);

const CACHE_PATH = path.join('/tmp/test-trace-mcp', 'update-check.json');

// Helper to write a fake cache that readCache will return
function setupCache(cache: Record<string, unknown> | null) {
  mockFs.readdirSync.mockReturnValue([]);
  if (cache === null) {
    mockFs.existsSync.mockReturnValue(false);
  } else {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      if (String(p) === CACHE_PATH) return true;
      return false;
    });
    mockFs.readFileSync.mockImplementation((p: fs.PathOrFileDescriptor) => {
      if (String(p) === CACHE_PATH) return JSON.stringify(cache);
      return '{}';
    });
  }
}

// Track what was written to the cache (returns the LAST write)
function getWrittenCache(): Record<string, unknown> | null {
  let last: Record<string, unknown> | null = null;
  for (const call of mockFs.writeFileSync.mock.calls) {
    if (String(call[0]) === CACHE_PATH) {
      last = JSON.parse(String(call[1])) as Record<string, unknown>;
    }
  }
  return last;
}

describe('runPostUpdateMigrations', () => {
  let runPostUpdateMigrations: typeof import('../src/updater.js').runPostUpdateMigrations;

  beforeEach(async () => {
    vi.resetModules();
    vi.resetAllMocks();
    mockFs.writeFileSync.mockImplementation(() => {});

    // Inject a non-dev version so the function doesn't early-return
    (globalThis as Record<string, unknown>).PKG_VERSION_INJECTED = '2.0.0';
    const mod = await import('../src/updater.js');
    runPostUpdateMigrations = mod.runPostUpdateMigrations;
  });

  afterEach(() => {
    (globalThis as Record<string, unknown>).PKG_VERSION_INJECTED = undefined;
    vi.restoreAllMocks();
  });

  it('no-ops when cache file does not exist', async () => {
    setupCache(null);
    await runPostUpdateMigrations();
    // Should not write anything
    expect(mockFs.writeFileSync).not.toHaveBeenCalled();
  });

  it('stamps installedVersion on first run (no installedVersion in cache)', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0' });
    await runPostUpdateMigrations();
    const written = getWrittenCache();
    expect(written).not.toBeNull();
    expect(written!.installedVersion).toBe('2.0.0');
  });

  it('no-ops when installedVersion matches CURRENT_VERSION', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '2.0.0' });
    await runPostUpdateMigrations();
    // Should not import hooks or write cache
    const { migrateGlobalConfig } = await import('../src/config-jsonc.js');
    expect(migrateGlobalConfig).not.toHaveBeenCalled();
  });

  it('runs migrations when version changed', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.9.0' });
    await runPostUpdateMigrations();

    // Should have called migrateGlobalConfig
    const { migrateGlobalConfig } = await import('../src/config-jsonc.js');
    expect(migrateGlobalConfig).toHaveBeenCalled();

    // Should have called hook installers
    const {
      installGuardHook,
      installPackLatchHook,
      installReindexHook,
      installPrecompactHook,
      installWorktreeHook,
    } = await import('../src/init/hooks.js');
    expect(installGuardHook).toHaveBeenCalledWith({ global: true });
    expect(installPackLatchHook).toHaveBeenCalledWith({ global: true });
    expect(installReindexHook).toHaveBeenCalledWith({ global: true });
    expect(installPrecompactHook).toHaveBeenCalledWith({ global: true });
    expect(installWorktreeHook).toHaveBeenCalledWith({ global: true });

    // Should have called updateClaudeMd
    const { updateClaudeMd } = await import('../src/init/claude-md.js');
    expect(updateClaudeMd).toHaveBeenCalled();

    // Should have migrated the legacy tool-name prefix (TRA-650)
    const { migrateLegacyToolPrefix } = await import('../src/init/hooks.js');
    expect(migrateLegacyToolPrefix).toHaveBeenCalled();

    // Should stamp new version in cache
    const written = getWrittenCache();
    expect(written).not.toBeNull();
    expect(written!.installedVersion).toBe('2.0.0');
  });

  it('skips hooks when no guard hook is installed', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.9.0' });

    // Override detectGuardHook to return false
    const detector = await import('../src/init/detector.js');
    vi.mocked(detector.detectGuardHook).mockReturnValue({
      hasGuardHook: false,
      guardHookVersion: null,
    });

    await runPostUpdateMigrations();

    const { installGuardHook, migrateLegacyToolPrefix } = await import('../src/init/hooks.js');
    expect(installGuardHook).not.toHaveBeenCalled();

    // But CLAUDE.md should still be updated
    const { updateClaudeMd } = await import('../src/init/claude-md.js');
    expect(updateClaudeMd).toHaveBeenCalled();

    // The tool-prefix migration is NOT gated on the guard hook being
    // installed (TRA-650) — a permission allowlist entry can exist from a
    // user manually approving a tool call, with no guard hook at all.
    expect(migrateLegacyToolPrefix).toHaveBeenCalled();
  });

  // The mirror rewrites what the model sees, so an upgrade must never create
  // one the user never asked for — but it must refresh one they did, or a fix
  // to the hook script never reaches the machines running it (TRA-750 review).
  it('leaves an absent mirror hook absent across an upgrade', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.9.0' });

    await runPostUpdateMigrations();

    const { installMirrorHook } = await import('../src/init/hooks.js');
    expect(installMirrorHook).not.toHaveBeenCalled();
  });

  it('refreshes an existing mirror hook even with no guard hook installed', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.9.0' });

    const detector = await import('../src/init/detector.js');
    vi.mocked(detector.detectGuardHook).mockReturnValue({
      hasGuardHook: false,
      guardHookVersion: null,
    });
    const hooks = await import('../src/init/hooks.js');
    vi.mocked(hooks.isMirrorHookInstalled).mockReturnValue(true);

    await runPostUpdateMigrations();

    expect(hooks.installMirrorHook).toHaveBeenCalledWith({ global: true });
  });

  it('continues on hook install failure', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.9.0' });

    const hooks = await import('../src/init/hooks.js');
    vi.mocked(hooks.installGuardHook).mockImplementation(() => {
      throw new Error('hook fail');
    });

    // Should not throw
    await runPostUpdateMigrations();

    // Should still update CLAUDE.md and stamp installedVersion in cache
    const { updateClaudeMd } = await import('../src/init/claude-md.js');
    expect(updateClaudeMd).toHaveBeenCalled();
    const written = getWrittenCache();
    expect(written!.installedVersion).toBe('2.0.0');

    // But must NOT update last_init_version.txt stamp because hook refresh failed
    const stampCall = mockFs.writeFileSync.mock.calls.find(
      (call) => String(call[0]) === path.join('/tmp/test-trace-mcp', 'last_init_version.txt'),
    );
    expect(stampCall).toBeUndefined();
  });

  it('continues on tool-prefix migration failure', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.9.0' });

    const hooks = await import('../src/init/hooks.js');
    vi.mocked(hooks.migrateLegacyToolPrefix).mockImplementation(() => {
      throw new Error('tool-prefix migration fail');
    });

    // Should not throw
    await runPostUpdateMigrations();

    // Should still update CLAUDE.md and stamp version
    const { updateClaudeMd } = await import('../src/init/claude-md.js');
    expect(updateClaudeMd).toHaveBeenCalled();
    const written = getWrittenCache();
    expect(written!.installedVersion).toBe('2.0.0');

    // Hooks succeeded, so version stamp should still be refreshed
    const stampCall = mockFs.writeFileSync.mock.calls.find(
      (call) => String(call[0]) === path.join('/tmp/test-trace-mcp', 'last_init_version.txt'),
    );
    expect(stampCall).toBeDefined();
    expect(String(stampCall![1])).toBe('2.0.0\n');
  });

  it('continues on CLAUDE.md update failure', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.9.0' });

    const claudeMd = await import('../src/init/claude-md.js');
    vi.mocked(claudeMd.updateClaudeMd).mockImplementation(() => {
      throw new Error('claude-md fail');
    });

    await runPostUpdateMigrations();

    // Should still stamp version
    const written = getWrittenCache();
    expect(written!.installedVersion).toBe('2.0.0');
  });

  it('writes version stamp when version changes', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.0.0' });
    await runPostUpdateMigrations();

    const stampCall = mockFs.writeFileSync.mock.calls.find(
      (call) => String(call[0]) === path.join('/tmp/test-trace-mcp', 'last_init_version.txt'),
    );
    expect(stampCall).toBeDefined();
    expect(String(stampCall![1])).toBe('2.0.0\n');
  });

  it('does not touch version stamp when version did not change', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '2.0.0' });
    await runPostUpdateMigrations();

    const stampCall = mockFs.writeFileSync.mock.calls.find(
      (call) => String(call[0]) === path.join('/tmp/test-trace-mcp', 'last_init_version.txt'),
    );
    expect(stampCall).toBeUndefined();
  });

  it('does not touch version stamp when cache does not exist', async () => {
    setupCache(null);
    await runPostUpdateMigrations();

    const stampCall = mockFs.writeFileSync.mock.calls.find(
      (call) => String(call[0]) === path.join('/tmp/test-trace-mcp', 'last_init_version.txt'),
    );
    expect(stampCall).toBeUndefined();
  });

  it('does not refresh version stamp when hook install fails', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.0.0' });

    const hooks = await import('../src/init/hooks.js');
    vi.mocked(hooks.installGuardHook).mockImplementation(() => {
      throw new Error('hook fail');
    });

    await runPostUpdateMigrations();

    const stampCall = mockFs.writeFileSync.mock.calls.find(
      (call) => String(call[0]) === path.join('/tmp/test-trace-mcp', 'last_init_version.txt'),
    );
    expect(stampCall).toBeUndefined();
  });

  it('does not refresh version stamp when mirror hook install fails', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0', installedVersion: '1.0.0' });

    const hooks = await import('../src/init/hooks.js');
    vi.mocked(hooks.isMirrorHookInstalled).mockReturnValue(true);
    vi.mocked(hooks.installMirrorHook).mockImplementation(() => {
      throw new Error('mirror hook fail');
    });

    await runPostUpdateMigrations();

    const stampCall = mockFs.writeFileSync.mock.calls.find(
      (call) => String(call[0]) === path.join('/tmp/test-trace-mcp', 'last_init_version.txt'),
    );
    expect(stampCall).toBeUndefined();
  });
});

describe('checkAndInstallUpdate', () => {
  let checkAndInstallUpdate: typeof import('../src/updater.js').checkAndInstallUpdate;

  beforeEach(async () => {
    vi.resetModules();
    vi.resetAllMocks();
    mockFs.writeFileSync.mockImplementation(() => {});

    (globalThis as Record<string, unknown>).PKG_VERSION_INJECTED = '1.0.0';
    // Bypass isDevCheckout() — these tests run from a checkout that has
    // `.git` next to package.json, which would otherwise short-circuit
    // checkAndInstallUpdate before any install attempt. The escape hatch
    // exists for exactly this reason; see src/updater.ts::isDevCheckout.
    process.env.TRACE_MCP_FORCE_NOT_DEV_CHECKOUT = '1';
    // CI workflow sets TRACE_MCP_NO_AUTO_UPDATE=1 at env level so npm install
    // never triggers an auto-update during dependency setup. Strip it here so
    // these tests can drive checkAndInstallUpdate's actual install path.
    delete process.env.TRACE_MCP_NO_AUTO_UPDATE;
    const mod = await import('../src/updater.js');
    checkAndInstallUpdate = mod.checkAndInstallUpdate;
  });

  afterEach(() => {
    (globalThis as Record<string, unknown>).PKG_VERSION_INJECTED = undefined;
    delete process.env.TRACE_MCP_FORCE_NOT_DEV_CHECKOUT;
    vi.restoreAllMocks();
  });

  it('skips install when previous attempt for same version failed recently', async () => {
    const now = Date.now();
    // Cache records a recent failed install for the exact version we'd retry.
    setupCache({
      lastChecked: now,
      latestVersion: '2.0.0',
      lastFailedInstall: now - 60 * 1000, // 1 minute ago
      lastFailedVersion: '2.0.0',
    });

    const { execFile } = await import('node:child_process');
    stubExecFile(execFile, () => ({ status: 0 }));

    const result = await checkAndInstallUpdate({ checkIntervalHours: 24 });
    expect(result).toBe(false);
    // Must NOT have attempted npm install.
    const installCalls = vi
      .mocked(execFile)
      .mock.calls.filter((c) => Array.isArray(c[1]) && c[1].includes('install'));
    expect(installCalls).toHaveLength(0);
  });

  it('records lastFailedInstall when npm install fails', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '2.0.0' });

    const { execFile } = await import('node:child_process');
    // Every child process (npm root probe + install attempts) returns failure.
    stubExecFile(execFile, () => ({ status: 1, stderr: 'npm error something broke' }));

    const result = await checkAndInstallUpdate({ checkIntervalHours: 24 });
    expect(result).toBe(false);

    const written = getWrittenCache();
    expect(written).not.toBeNull();
    expect(written!.lastFailedVersion).toBe('2.0.0');
    expect(typeof written!.lastFailedInstall).toBe('number');
  });

  it('saves installedVersion in cache after successful update', async () => {
    // Cache says a newer version exists and interval expired
    setupCache({ lastChecked: 0, latestVersion: '2.0.0' });

    // Mock npm install success
    const { execFile } = await import('node:child_process');
    stubExecFile(execFile, () => ({ status: 0 }));

    // Mock fetchLatestVersion to return 2.0.0
    const https = await import('node:https');
    vi.mocked(https.get).mockImplementation((_url: unknown, _opts: unknown, cb: unknown) => {
      const callback = cb as (res: {
        on: (event: string, handler: (data?: string) => void) => void;
      }) => void;
      callback({
        on: (event: string, handler: (data?: string) => void) => {
          if (event === 'data') handler(JSON.stringify({ version: '2.0.0' }));
          if (event === 'end') handler();
        },
      });
      return { on: vi.fn(), destroy: vi.fn() } as unknown as ReturnType<typeof https.get>;
    });

    const result = await checkAndInstallUpdate({ checkIntervalHours: 0 });
    expect(result).toBe(true);

    // The cache should include installedVersion
    const written = getWrittenCache();
    expect(written).not.toBeNull();
    expect(written!.installedVersion).toBe('2.0.0');
  });

  it('skips install and syncs cache when launcher.env has a version >= latestVersion (TRA-2903)', async () => {
    // Cache has latestVersion 3.42.7, but launcher.env has 3.42.8
    setupCache({ lastChecked: Date.now(), latestVersion: '3.42.7' });

    const launcherEnvPath = path.join('/tmp/test-trace-mcp', 'launcher.env');
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const sp = String(p);
      return sp === CACHE_PATH || sp === launcherEnvPath;
    });
    mockFs.readFileSync.mockImplementation((p: fs.PathOrFileDescriptor) => {
      const sp = String(p);
      if (sp === CACHE_PATH) {
        return JSON.stringify({ lastChecked: Date.now(), latestVersion: '3.42.7' });
      }
      if (sp === launcherEnvPath) {
        return 'TRACE_MCP_VERSION="3.42.8"\nTRACE_MCP_NODE="/bin/node"\nTRACE_MCP_CLI="/lib/cli.js"\n';
      }
      return '{}';
    });

    const { execFile } = await import('node:child_process');
    stubExecFile(execFile, () => ({ status: 0 }));

    const result = await checkAndInstallUpdate({ checkIntervalHours: 24 });
    expect(result).toBe(false);

    // Must NOT execute npm install
    const installCalls = vi
      .mocked(execFile)
      .mock.calls.filter((c) => Array.isArray(c[1]) && c[1].includes('install'));
    expect(installCalls).toHaveLength(0);

    // Cache should be updated with the higher launcher version
    const written = getWrittenCache();
    expect(written).not.toBeNull();
    expect(written!.installedVersion).toBe('3.42.8');
  });

  it('skips install when global package on disk is already >= latestVersion (TRA-2903)', async () => {
    setupCache({ lastChecked: Date.now(), latestVersion: '3.42.7' });

    const npmRoot = '/fake/npm/root';
    const globalPkgJson = path.join(npmRoot, 'trace-mcp', 'package.json');

    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const sp = String(p);
      return sp === CACHE_PATH || sp === globalPkgJson;
    });
    mockFs.readFileSync.mockImplementation((p: fs.PathOrFileDescriptor) => {
      const sp = String(p);
      if (sp === CACHE_PATH) {
        return JSON.stringify({ lastChecked: Date.now(), latestVersion: '3.42.7' });
      }
      if (sp === globalPkgJson) {
        return JSON.stringify({ version: '3.42.8' });
      }
      return '{}';
    });

    const { execFile } = await import('node:child_process');
    stubExecFile(execFile, (cmd, args) => {
      if (args.includes('root') || args.some((a) => a.includes('npm root -g'))) {
        return { status: 0, stdout: `${npmRoot}\n` };
      }
      return { status: 0 };
    });

    const result = await checkAndInstallUpdate({ checkIntervalHours: 24 });
    expect(result).toBe(false);

    const installCalls = vi
      .mocked(execFile)
      .mock.calls.filter((c) => Array.isArray(c[1]) && c[1].includes('install'));
    expect(installCalls).toHaveLength(0);
  });

  // TRA-3165: a daemon kept alive across an out-of-band downgrade of the
  // package directory it loaded from (manual `npm install -g trace-mcp@<old>`,
  // or a registry mirror resolving "latest" to a stale release) must repair
  // disk even when the registry reports no release newer than what it's
  // already running — otherwise nothing ever re-syncs disk to memory, and the
  // daemon's own staleness watchdog just keeps refusing the mismatched
  // restart forever.
  // Windows: the fs/launcher.env path mocks below assume POSIX path resolution.
  it.skipIf(process.platform === 'win32')(
    'repairs disk when the installed package is older than the running daemon, even with no newer release (TRA-3165)',
    async () => {
      // CURRENT_VERSION is '1.0.0' (set in this describe's beforeEach). No newer
      // release exists — cache and registry both say latest is also '1.0.0'.
      setupCache({ lastChecked: Date.now(), latestVersion: '1.0.0' });

      const npmRoot = '/fake/npm/root';
      const globalPkgJson = `${npmRoot}/trace-mcp/package.json`;
      // launcher.env itself was never rewritten — only the physical package
      // directory it points at got overwritten externally. readInstalledPackageVersion()
      // follows TRACE_MCP_CLI to find that same package.json even before npmRoot
      // is resolved, which is what must surface the downgrade pre-lock.
      const launcherEnvPath = '/tmp/test-trace-mcp/launcher.env';
      const cliPath = `${npmRoot}/trace-mcp/dist/cli.js`;

      mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
        const sp = String(p).replace(/\\/g, '/');
        return (
          sp === CACHE_PATH.replace(/\\/g, '/') || sp === globalPkgJson || sp === launcherEnvPath
        );
      });
      mockFs.readFileSync.mockImplementation((p: fs.PathOrFileDescriptor) => {
        const sp = String(p).replace(/\\/g, '/');
        if (sp === CACHE_PATH.replace(/\\/g, '/')) {
          return JSON.stringify({ lastChecked: Date.now(), latestVersion: '1.0.0' });
        }
        if (sp === globalPkgJson) {
          // Disk was downgraded to an older release out of band.
          return JSON.stringify({ version: '0.9.0' });
        }
        if (sp === launcherEnvPath) {
          return `TRACE_MCP_VERSION="1.0.0"\nTRACE_MCP_NODE="/bin/node"\nTRACE_MCP_CLI="${cliPath}"\n`;
        }
        return '{}';
      });

      const { execFile } = await import('node:child_process');
      stubExecFile(execFile, (cmd, args) => {
        if (args.includes('root') || args.some((a) => a.includes('npm root -g'))) {
          return { status: 0, stdout: `${npmRoot}\n` };
        }
        return { status: 0 };
      });

      const result = await checkAndInstallUpdate({ checkIntervalHours: 24 });
      expect(result).toBe(true);

      // Must reinstall the version it is ALREADY running (not the stale "latest"),
      // so disk converges even though the registry has nothing newer to offer.
      const installCalls = vi
        .mocked(execFile)
        .mock.calls.filter((c) => Array.isArray(c[1]) && c[1].includes('install'));
      expect(installCalls).toHaveLength(1);
      expect(installCalls[0][1]).toContain('trace-mcp@1.0.0');

      const written = getWrittenCache();
      expect(written).not.toBeNull();
      expect(written!.installedVersion).toBe('1.0.0');
    },
  );
});
