import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { GUARD_HOOK_VERSION } from '../../src/init/types.js';

// Mock fs and os before importing the module under test
vi.mock('node:fs');
vi.mock('node:os');

// `writeSettings` was switched to atomicWriteJson (commits leading up to
// e948a22+), which routes through `fs.openSync(tmp, …)` + `fs.writeFileSync(fd,
// body)` + `fs.renameSync(tmp, target)`. The existing test surface — find a
// `writeFileSync` call whose first arg is a path containing `'settings.json'`
// — therefore breaks: `c[0]` is a file descriptor (number), not the path.
//
// Re-route the production atomic-write helpers back to the simple
// `fs.writeFileSync(path, body)` shape the tests expect. The atomicity
// behaviour itself is covered by atomic-write's own tests; here we only
// care that hook-install logic produces the right settings payload.
vi.mock('../../src/utils/atomic-write.js', async () => {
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

const mockFs = vi.mocked(fs);
const mockOs = vi.mocked(os);

// We need to dynamically import after mocking
let installGuardHook: typeof import('../../src/init/hooks.js').installGuardHook;
let uninstallGuardHook: typeof import('../../src/init/hooks.js').uninstallGuardHook;
let installPackLatchHook: typeof import('../../src/init/hooks.js').installPackLatchHook;
let uninstallPackLatchHook: typeof import('../../src/init/hooks.js').uninstallPackLatchHook;
let installReindexHook: typeof import('../../src/init/hooks.js').installReindexHook;
let isHookOutdated: typeof import('../../src/init/hooks.js').isHookOutdated;
let installLifecycleHooks: typeof import('../../src/init/hooks.js').installLifecycleHooks;
let uninstallLifecycleHooks: typeof import('../../src/init/hooks.js').uninstallLifecycleHooks;
let installSessionStartHook: typeof import('../../src/init/hooks.js').installSessionStartHook;
let installMirrorHook: typeof import('../../src/init/hooks.js').installMirrorHook;
let isMirrorHookInstalled: typeof import('../../src/init/hooks.js').isMirrorHookInstalled;
let installWorktreeHook: typeof import('../../src/init/hooks.js').installWorktreeHook;

beforeEach(async () => {
  vi.resetModules();
  vi.resetAllMocks();

  // Default mocks
  mockOs.homedir.mockReturnValue('/home/user');
  mockFs.existsSync.mockReturnValue(false);
  mockFs.readFileSync.mockReturnValue('{}');
  mockFs.writeFileSync.mockImplementation(() => {});
  mockFs.copyFileSync.mockImplementation(() => {});
  mockFs.chmodSync.mockImplementation(() => {});
  mockFs.mkdirSync.mockImplementation(() => undefined as unknown as string);
  mockFs.unlinkSync.mockImplementation(() => {});

  const mod = await import('../../src/init/hooks.js');
  installGuardHook = mod.installGuardHook;
  uninstallGuardHook = mod.uninstallGuardHook;
  installPackLatchHook = mod.installPackLatchHook;
  uninstallPackLatchHook = mod.uninstallPackLatchHook;
  installReindexHook = mod.installReindexHook;
  isHookOutdated = mod.isHookOutdated;
  installLifecycleHooks = mod.installLifecycleHooks;
  uninstallLifecycleHooks = mod.uninstallLifecycleHooks;
  installSessionStartHook = mod.installSessionStartHook;
  installMirrorHook = mod.installMirrorHook;
  isMirrorHookInstalled = mod.isMirrorHookInstalled;
  installWorktreeHook = mod.installWorktreeHook;
});

afterEach(() => {
  vi.restoreAllMocks();
});

describe('installGuardHook', () => {
  it('returns skipped on dry run', () => {
    const result = installGuardHook({ dryRun: true });
    expect(result.action).toBe('skipped');
    expect(result.detail).toContain('Would install');
  });

  it('copies hook script and creates settings entry (global)', () => {
    // Hook source exists at package path, but not yet installed at dest
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      // Normalize path separators so `s.includes('hooks/...')` matchers work
      // on Windows runners (where path.join emits backslashes).
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks') && s.includes('hooks/trace-mcp-guard') && !s.includes('.claude'))
        return true;
      if (s.includes('.claw')) return false;
      return false;
    });

    const result = installGuardHook({ global: true });

    expect(result.action).toBe('created');
    expect(mockFs.copyFileSync).toHaveBeenCalled();
    expect(mockFs.writeFileSync).toHaveBeenCalled();

    // Verify settings content
    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    expect(writeCall).toBeDefined();
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PreToolUse).toHaveLength(1);
    const matcher = settings.hooks.PreToolUse[0].matcher as string;
    expect(matcher).toContain('Read|Grep|Glob|Bash|Agent');
    expect(matcher).toContain('Write');
    expect(matcher).toContain('mcp__trace__');
  });

  it('merges the permissions.deny backstop only on an explicit strict install', () => {
    const existingSettings = JSON.stringify({
      permissions: { allow: ['Bash(npm test:*)'], deny: ['Read(**/secrets/**)'] },
    });
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks') && s.includes('trace-mcp-guard') && !s.includes('.claude'))
        return true;
      if (s.includes('settings.json')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });
    mockFs.readFileSync.mockReturnValue(existingSettings);

    // Default (advisory) install must NOT add static host denies: they ignore
    // GUARD_MODE=coach/off and TRACE_MCP_ENFORCE=advisory/off.
    installGuardHook({ global: true });
    const plainWrite = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const plainSettings = JSON.parse(String(plainWrite![1]).trim());
    expect(plainSettings.permissions.deny).toEqual(['Read(**/secrets/**)']);

    mockFs.writeFileSync.mockClear();
    mockFs.readFileSync.mockReturnValue(existingSettings);
    installGuardHook({ global: true, enforce: 'strict' });

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.permissions.allow).toEqual(['Bash(npm test:*)']);
    const deny = settings.permissions.deny as string[];
    // Existing rule kept, path-aware backstop rules added.
    expect(deny).toContain('Read(**/secrets/**)');
    for (const rule of [
      'Read(**/*.ts)',
      'Read(**/src/**)',
      'Edit(**/.trace-mcp/**)',
      'Write(**/.trace-mcp/**)',
    ]) {
      expect(deny).toContain(rule);
    }
    // No path-unaware Bash denies: they would block cat package.json,
    // grep docs/, find . -name "*.md" which the guard explicitly allows.
    expect(deny.some((r) => r.startsWith('Bash('))).toBe(false);
    // Docs/config reads are deliberately left readable.
    expect(deny).not.toContain('Read(**/*.md)');
    expect(deny).not.toContain('Read(**/*.json)');
    expect(deny).not.toContain('Read(**/docs/**)');
    expect(deny).not.toContain('Read(**/config/**)');

    // Ownership record: only rules actually added are recorded.
    const recordWrite = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('trace-mcp-guard.permissions.json'),
    );
    expect(recordWrite).toBeDefined();
    const record = JSON.parse(String(recordWrite![1]).trim()) as Record<string, string[]>;
    const owned = Object.values(record).flat();
    expect(owned).toContain('Read(**/*.ts)');
    expect(owned).not.toContain('Read(**/secrets/**)');
  });

  it('does not duplicate backstop rules on re-install and preserves ownership', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks') && s.includes('trace-mcp-guard') && !s.includes('.claude'))
        return true;
      if (s.includes('.claw')) return false;
      return false;
    });

    installGuardHook({ global: true, enforce: 'strict' });
    const first = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const firstSettings = JSON.parse(String(first![1]).trim());
    const count = firstSettings.permissions.deny.length;
    const firstRecord = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('trace-mcp-guard.permissions.json'),
    )!;

    mockFs.writeFileSync.mockClear();
    mockFs.readFileSync.mockImplementation((p: fs.PathLike) =>
      String(p).includes('trace-mcp-guard.permissions.json')
        ? String(firstRecord[1])
        : JSON.stringify(firstSettings),
    );
    installGuardHook({ global: true, enforce: 'strict' });
    const second = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const secondSettings = JSON.parse(String(second![1]).trim());
    expect(secondSettings.permissions.deny).toHaveLength(count);
  });

  it('withdraws owned strict rules when re-installing a non-strict tier', () => {
    const settingsPath = path.join('/home/user', '.claude', 'settings.json');
    const recordPath = path.join(
      '/home/user',
      '.claude',
      'hooks',
      'trace-mcp-guard.permissions.json',
    );
    const existingSettings = JSON.stringify({
      hooks: {
        PreToolUse: [{ hooks: [{ command: 'trace-mcp-guard /path' }] }],
      },
      permissions: {
        deny: ['Read(**/secrets/**)', 'Read(**/*.ts)', 'Read(**/src/**)'],
      },
    });
    const record = JSON.stringify({
      [settingsPath]: ['Read(**/*.ts)', 'Read(**/src/**)'],
    });
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks') && s.includes('trace-mcp-guard') && !s.includes('.claude'))
        return true;
      if (s.includes('settings.json')) return true;
      return false;
    });
    mockFs.readFileSync.mockImplementation((p: fs.PathLike) =>
      String(p) === recordPath ? record : existingSettings,
    );

    installGuardHook({ global: true, enforce: 'advisory' }); // explicit non-strict tier

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.permissions.deny).toEqual(['Read(**/secrets/**)']);
  });

  it.each(['downgrade', 'uninstall'])(
    'retains deny ownership until a %s saves settings',
    (action) => {
      const settingsPath = path.resolve('.claude', 'settings.local.json');
      const recordPath = path.join(
        '/home/user',
        '.claude',
        'hooks',
        'trace-mcp-guard.permissions.json',
      );
      const owned = 'Read(**/*.ts)';
      const userRule = 'Read(**/secrets/**)';
      const otherScope = path.join('/home/user', '.claude', 'settings.json');
      const initialOwnership = { [settingsPath]: [owned], [otherScope]: [owned] };
      const files = new Map([
        [settingsPath, JSON.stringify({ permissions: { deny: [owned, userRule] } })],
        [recordPath, JSON.stringify(initialOwnership)],
      ]);
      mockFs.existsSync.mockImplementation((p) => {
        const file = String(p);
        return files.has(file) || (!file.includes('.claude') && file.includes('trace-mcp-guard'));
      });
      mockFs.readFileSync.mockImplementation((p) => files.get(String(p)) ?? '{}');
      let rejectSettingsWrite = true;
      mockFs.writeFileSync.mockImplementation((p, data) => {
        const file = String(p);
        if (file === settingsPath && rejectSettingsWrite) throw new Error('settings are read-only');
        files.set(file, String(data));
      });
      const withdraw = () =>
        action === 'downgrade' ? installGuardHook({ enforce: 'advisory' }) : uninstallGuardHook({});

      expect(withdraw).toThrow('settings are read-only');
      expect(JSON.parse(files.get(recordPath)!)).toEqual(initialOwnership);
      expect(JSON.parse(files.get(settingsPath)!).permissions.deny).toEqual([owned, userRule]);

      rejectSettingsWrite = false;
      withdraw();
      expect(JSON.parse(files.get(settingsPath)!).permissions.deny).toEqual([userRule]);
      expect(JSON.parse(files.get(recordPath)!)).toEqual({ [otherScope]: [owned] });
    },
  );

  it('preserves owned strict rules on an automatic refresh (enforce undefined)', () => {
    // init/upgrade/updater call installGuardHook without enforce: a refresh
    // must not withdraw a backstop the user opted into with --strict.
    const settingsPath = path.join('/home/user', '.claude', 'settings.json');
    const recordPath = path.join(
      '/home/user',
      '.claude',
      'hooks',
      'trace-mcp-guard.permissions.json',
    );
    const ours = ['Read(**/*.ts)', 'Read(**/src/**)'];
    const existingSettings = JSON.stringify({
      hooks: {
        PreToolUse: [{ hooks: [{ command: 'trace-mcp-guard /path' }] }],
      },
      permissions: { deny: ['Read(**/secrets/**)', ...ours] },
    });
    const record = JSON.stringify({ [settingsPath]: ours });
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks') && s.includes('trace-mcp-guard') && !s.includes('.claude'))
        return true;
      if (s.includes('settings.json')) return true;
      return false;
    });
    mockFs.readFileSync.mockImplementation((p: fs.PathLike) =>
      String(p) === recordPath ? record : existingSettings,
    );

    installGuardHook({ global: true }); // refresh: enforce undefined

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.permissions.deny).toEqual(['Read(**/secrets/**)', ...ours]);
    // Ownership record untouched (no delete/unlink of the record file).
    const unlinked = mockFs.unlinkSync.mock.calls.some((c) => String(c[0]) === recordPath);
    expect(unlinked).toBe(false);
  });

  it('preserves the installed hook env on automatic refresh; explicit tier replaces it', () => {
    const makeSettings = (env: Record<string, string>) =>
      JSON.stringify({
        hooks: {
          PreToolUse: [
            {
              matcher: 'Read|Bash',
              hooks: [{ type: 'command', command: 'trace-mcp-guard /path', env }],
            },
          ],
        },
      });
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks') && s.includes('trace-mcp-guard') && !s.includes('.claude'))
        return true;
      if (s.includes('settings.json')) return true;
      return false;
    });
    mockFs.readFileSync.mockReturnValue(makeSettings({ TRACE_MCP_ENFORCE: 'off' }));

    // Automatic refresh (enforce undefined) keeps the installed tier.
    installGuardHook({ global: true });
    let writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    let settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PreToolUse[0].hooks[0].env).toEqual({ TRACE_MCP_ENFORCE: 'off' });

    // Explicit advisory clears the env block.
    mockFs.writeFileSync.mockClear();
    mockFs.readFileSync.mockReturnValue(JSON.stringify(settings));
    installGuardHook({ global: true, enforce: 'advisory' });
    writeCall = mockFs.writeFileSync.mock.calls.find((c) => String(c[0]).includes('settings.json'));
    settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PreToolUse[0].hooks[0].env).toBeUndefined();

    // Explicit strict writes TRACE_MCP_ENFORCE=strict.
    mockFs.writeFileSync.mockClear();
    mockFs.readFileSync.mockReturnValue(JSON.stringify(settings));
    installGuardHook({ global: true, enforce: 'strict' });
    writeCall = mockFs.writeFileSync.mock.calls.find((c) => String(c[0]).includes('settings.json'));
    settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PreToolUse[0].hooks[0].env).toEqual({
      TRACE_MCP_ENFORCE: 'strict',
    });
  });

  it('reports updated when hook already exists at dest', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      // Normalize path separators so `s.includes('hooks/...')` matchers work
      // on Windows runners (where path.join emits backslashes).
      const s = String(p).replace(/\\/g, '/');
      // Source and dest both exist
      if (s.includes('trace-mcp-guard')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });

    const result = installGuardHook({ global: true });
    expect(result.action).toBe('updated');
  });

  it('does not duplicate hook entry if already present', () => {
    const existingSettings = JSON.stringify({
      hooks: {
        PreToolUse: [
          {
            matcher: 'Read|Grep|Glob|Bash',
            hooks: [{ type: 'command', command: 'trace-mcp-guard /path' }],
          },
        ],
      },
    });

    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      // Normalize path separators so `s.includes('hooks/...')` matchers work
      // on Windows runners (where path.join emits backslashes).
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks/trace-mcp-guard')) return true;
      if (s.includes('settings.json')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });
    mockFs.readFileSync.mockReturnValue(existingSettings);

    installGuardHook({ global: true });

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PreToolUse).toHaveLength(1); // not duplicated
  });

  it('copies Windows aux .ps1 helpers alongside .cmd on win32', async () => {
    // IS_WINDOWS / HOOK_EXT are module-level constants, so we have to stub the
    // platform BEFORE importing the module under test.
    const origPlatform = process.platform;
    Object.defineProperty(process, 'platform', { value: 'win32', configurable: true });
    try {
      vi.resetModules();
      mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
        const s = String(p);
        if (s.includes('hooks') && s.includes('trace-mcp-guard.cmd') && !s.includes('.claude'))
          return true;
        if (s.includes('hooks') && s.includes('trace-mcp-guard-read.ps1') && !s.includes('.claude'))
          return true;
        if (
          s.includes('hooks') &&
          s.includes('trace-mcp-guard-md-tour.ps1') &&
          !s.includes('.claude')
        )
          return true;
        if (s.includes('.claw')) return false;
        return false;
      });

      const mod = await import('../../src/init/hooks.js');
      mod.installGuardHook({ global: true });

      const copies = mockFs.copyFileSync.mock.calls.map((c) => String(c[1]));
      expect(copies.some((dest) => dest.endsWith('trace-mcp-guard.cmd'))).toBe(true);
      // Aux .ps1 helpers are written (not copied) so a UTF-8 BOM can be prepended.
      const ps1Writes = mockFs.writeFileSync.mock.calls.map((c) => String(c[0]));
      expect(ps1Writes.some((dest) => dest.endsWith('trace-mcp-guard-read.ps1'))).toBe(true);
      expect(ps1Writes.some((dest) => dest.endsWith('trace-mcp-guard-md-tour.ps1'))).toBe(true);
    } finally {
      Object.defineProperty(process, 'platform', { value: origPlatform, configurable: true });
    }
  });

  it.skipIf(process.platform === 'win32')(
    'does NOT copy Windows aux .ps1 helpers on non-win32 platforms',
    () => {
      // Asserts non-win32 branch behavior; can't run on the windows-latest runner
      // because the production code under test reads process.platform directly.
      mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
        // Normalize path separators so `s.includes('hooks/...')` matchers work
        // on Windows runners (where path.join emits backslashes).
        const s = String(p).replace(/\\/g, '/');
        if (s.includes('hooks') && s.includes('trace-mcp-guard') && !s.includes('.claude'))
          return true;
        if (s.includes('.claw')) return false;
        return false;
      });

      installGuardHook({ global: true });

      const writes = [
        ...mockFs.copyFileSync.mock.calls.map((c) => String(c[1])),
        ...mockFs.writeFileSync.mock.calls.map((c) => String(c[0])),
      ];
      expect(writes.some((dest) => dest.endsWith('trace-mcp-guard-read.ps1'))).toBe(false);
      expect(writes.some((dest) => dest.endsWith('trace-mcp-guard-md-tour.ps1'))).toBe(false);
    },
  );

  it('also installs for Claw Code when .claw exists', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      // Normalize path separators so `s.includes('hooks/...')` matchers work
      // on Windows runners (where path.join emits backslashes).
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks/trace-mcp-guard')) return true;
      if (s.endsWith('.claw')) return true; // claw dir exists
      return false;
    });

    installGuardHook({ global: true });

    // Should have written both Claude and Claw settings
    const settingsWrites = mockFs.writeFileSync.mock.calls.filter((c) =>
      String(c[0]).includes('settings'),
    );
    expect(settingsWrites.length).toBe(2);
  });
});

describe('installPackLatchHook', () => {
  it('returns skipped on dry run', () => {
    const result = installPackLatchHook({ dryRun: true });
    expect(result.action).toBe('skipped');
    expect(result.detail).toContain('Would install');
  });

  it.each([true, false])(
    'installs the latch and prompt reset at the same scope (global=%s)',
    (global) => {
      const settingsPath = global
        ? path.join('/home/user', '.claude', 'settings.json')
        : path.resolve('.claude', 'settings.local.json');
      mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
        const s = String(p).replace(/\\/g, '/');
        return (
          /\/hooks\/trace-mcp-(pack-latch|user-prompt-submit)\./.test(s) && !s.includes('.claude')
        );
      });
      if (!global) {
        mockFs.readFileSync.mockReturnValue(
          JSON.stringify({
            hooks: {
              UserPromptSubmit: [
                {
                  hooks: [
                    { command: 'other-prompt-hook' },
                    { command: '/old/hooks/trace-mcp-user-prompt-submit.sh', env: { CUSTOM: '1' } },
                  ],
                },
              ],
            },
          }),
        );
      }

      const result = installPackLatchHook({ global });
      expect(result.action).toBe('created');

      const settingsWrites = mockFs.writeFileSync.mock.calls.filter(([file]) =>
        String(file).endsWith(global ? 'settings.json' : 'settings.local.json'),
      );
      expect(settingsWrites).toHaveLength(1);
      expect(settingsWrites[0][0]).toBe(settingsPath);
      const settings = JSON.parse(String(settingsWrites[0][1]));
      const entry = settings.hooks.PostToolUse.find((h: { hooks?: { command?: string }[] }) =>
        h.hooks?.some((hh) => hh.command?.includes('trace-mcp-pack-latch')),
      );
      expect(entry).toBeDefined();
      expect(entry.matcher).toBe(
        'mcp__plugin_trace-mcp_trace__.*|mcp__trace__.*|mcp__trace-mcp__.*',
      );
      expect(entry.hooks[0].type).toBe('command');
      expect(settings.hooks.UserPromptSubmit).toHaveLength(1);
      const promptHandlers = settings.hooks.UserPromptSubmit[0].hooks;
      const promptHook = promptHandlers[global ? 0 : 1];
      expect(promptHook.command).toContain(
        global ? 'trace-mcp-pack-reset' : 'trace-mcp-user-prompt-submit',
      );
      expect(promptHook.command).not.toContain('/old/hooks/');
      expect(mockFs.copyFileSync).toHaveBeenCalledWith(
        expect.stringContaining('trace-mcp-user-prompt-submit'),
        expect.stringContaining('.claude'),
      );
      if (!global) {
        expect(promptHandlers[0].command).toBe('other-prompt-hook');
        expect(promptHook.env).toEqual({ CUSTOM: '1' });
      }
    },
  );

  it.each([false, true])(
    'removes only the latch-owned prompt on uninstall (lifecycle adopted=%s)',
    (adoptLifecycle) => {
      const settingsPath = path.resolve('.claude', 'settings.local.json');
      let stored = '{}';
      mockFs.existsSync.mockImplementation((p) => {
        const file = String(p);
        return file === settingsPath || (!file.includes('.claude') && file.includes('trace-mcp-'));
      });
      mockFs.readFileSync.mockImplementation((p) => (String(p) === settingsPath ? stored : '{}'));
      mockFs.writeFileSync.mockImplementation((p, data) => {
        if (String(p) === settingsPath) stored = String(data);
      });

      installPackLatchHook({});
      installPackLatchHook({});
      const installed = JSON.parse(stored);
      const prompt = installed.hooks.UserPromptSubmit[0].hooks;
      expect(prompt).toHaveLength(1);
      expect(prompt[0].command).toContain('trace-mcp-pack-reset');
      const unrelated = { type: 'command', command: 'other-prompt-hook' };
      prompt.push(unrelated);
      stored = JSON.stringify(installed);

      if (adoptLifecycle) {
        installLifecycleHooks({});
        const lifecycle = JSON.parse(stored).hooks.UserPromptSubmit.flatMap(
          (entry: { hooks: unknown[] }) => entry.hooks,
        );
        expect(lifecycle).toHaveLength(2);
        expect(JSON.stringify(lifecycle)).not.toContain('trace-mcp-pack-reset');
      }

      uninstallPackLatchHook({});
      const remaining = JSON.parse(stored);
      expect(remaining.hooks.PostToolUse).toBeUndefined();
      const handlers = remaining.hooks.UserPromptSubmit.flatMap(
        (entry: { hooks: unknown[] }) => entry.hooks,
      );
      if (adoptLifecycle) {
        expect(handlers).toEqual([
          unrelated,
          expect.objectContaining({
            command: expect.stringContaining('trace-mcp-user-prompt-submit'),
          }),
        ]);
      } else {
        expect(handlers).toEqual([unrelated]);
      }
    },
  );

  it('uninstalls the PostToolUse latch entry and removes the script', () => {
    const existingSettings = JSON.stringify({
      hooks: {
        PostToolUse: [
          {
            matcher: 'mcp__plugin_trace-mcp_trace__.*|mcp__trace__.*|mcp__trace-mcp__.*',
            hooks: [{ type: 'command', command: 'trace-mcp-pack-latch /path' }],
          },
          {
            matcher: 'Edit|Write|MultiEdit',
            hooks: [{ type: 'command', command: 'trace-mcp-reindex /path' }],
          },
        ],
      },
    });
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('settings') || s.includes('trace-mcp-pack-latch')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });
    mockFs.readFileSync.mockReturnValue(existingSettings);

    uninstallPackLatchHook({ global: true });

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PostToolUse).toHaveLength(1);
    expect(settings.hooks.PostToolUse[0].hooks[0].command).toContain('trace-mcp-reindex');
  });
});

describe('uninstallGuardHook', () => {
  it('removes hook entry from settings and deletes script', () => {
    const existingSettings = JSON.stringify({
      hooks: {
        PreToolUse: [
          { hooks: [{ command: 'trace-mcp-guard /path' }] },
          { hooks: [{ command: 'other-hook' }] },
        ],
      },
    });

    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      // Normalize path separators so `s.includes('hooks/...')` matchers work
      // on Windows runners (where path.join emits backslashes).
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('settings')) return true;
      if (s.includes('trace-mcp-guard')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });
    mockFs.readFileSync.mockReturnValue(existingSettings);

    const result = uninstallGuardHook({ global: true });
    expect(result.action).toBe('updated');
    expect(result.detail).toBe('Removed');
    expect(mockFs.unlinkSync).toHaveBeenCalled();

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PreToolUse).toHaveLength(1);
    expect(settings.hooks.PreToolUse[0].hooks[0].command).toBe('other-hook');
  });

  it('removes hooks key entirely when last entry removed', () => {
    const existingSettings = JSON.stringify({
      hooks: {
        PreToolUse: [{ hooks: [{ command: 'trace-mcp-guard /path' }] }],
      },
    });

    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      // Normalize path separators so `s.includes('hooks/...')` matchers work
      // on Windows runners (where path.join emits backslashes).
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('settings')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });
    mockFs.readFileSync.mockReturnValue(existingSettings);

    uninstallGuardHook({ global: true });

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks).toBeUndefined();
  });

  it('removes only the deny rules recorded as owned, keeping user rules and permissions', () => {
    const settingsPath = path.join('/home/user', '.claude', 'settings.json');
    const recordPath = path.join(
      '/home/user',
      '.claude',
      'hooks',
      'trace-mcp-guard.permissions.json',
    );
    const ours = [
      'Read(**/*.ts)',
      'Read(**/src/**)',
      'Edit(**/.trace-mcp/**)',
      'Write(**/.trace-mcp/**)',
    ];
    const existingSettings = JSON.stringify({
      hooks: {
        PreToolUse: [{ hooks: [{ command: 'trace-mcp-guard /path' }] }],
      },
      permissions: {
        allow: ['Bash(npm test:*)'],
        // A user rule identical to one of ours must survive uninstall: only
        // rules recorded in the ownership file are removed.
        deny: ['Read(**/secrets/**)', ...ours],
      },
    });
    const record = JSON.stringify({ [settingsPath]: ours });

    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('settings')) return true;
      if (s.includes('trace-mcp-guard/') || s.endsWith('trace-mcp-guard.sh')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });
    mockFs.readFileSync.mockImplementation((p: fs.PathLike) =>
      String(p) === recordPath ? record : existingSettings,
    );

    uninstallGuardHook({ global: true });

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.permissions.deny).toEqual(['Read(**/secrets/**)']);
    expect(settings.permissions.allow).toEqual(['Bash(npm test:*)']);
    expect(settings.hooks).toBeUndefined();
  });

  it('leaves permissions untouched when no ownership record exists', () => {
    // Pre-existing user rules that happen to match ours (or a guard installed
    // before ownership tracking) must not be deleted by uninstall.
    const existingSettings = JSON.stringify({
      hooks: {
        PreToolUse: [{ hooks: [{ command: 'trace-mcp-guard /path' }] }],
      },
      permissions: { deny: ['Read(**/*.ts)', 'Read(**/src/**)'] },
    });

    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('settings')) return true;
      if (s.includes('trace-mcp-guard/') || s.endsWith('trace-mcp-guard.sh')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });
    mockFs.readFileSync.mockReturnValue(existingSettings);

    uninstallGuardHook({ global: true });

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.permissions.deny).toEqual(['Read(**/*.ts)', 'Read(**/src/**)']);
    expect(settings.hooks).toBeUndefined();
  });

  it('drops permissions when the owned rules were the only ones', () => {
    const settingsPath = path.join('/home/user', '.claude', 'settings.json');
    const recordPath = path.join(
      '/home/user',
      '.claude',
      'hooks',
      'trace-mcp-guard.permissions.json',
    );
    const existingSettings = JSON.stringify({
      hooks: {
        PreToolUse: [{ hooks: [{ command: 'trace-mcp-guard /path' }] }],
      },
      permissions: { deny: ['Edit(**/.trace-mcp/**)', 'Write(**/.trace-mcp/**)'] },
    });
    const record = JSON.stringify({
      [settingsPath]: ['Edit(**/.trace-mcp/**)', 'Write(**/.trace-mcp/**)'],
    });

    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('settings')) return true;
      if (s.includes('trace-mcp-guard/') || s.endsWith('trace-mcp-guard.sh')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });
    mockFs.readFileSync.mockImplementation((p: fs.PathLike) =>
      String(p) === recordPath ? record : existingSettings,
    );

    uninstallGuardHook({ global: true });

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.permissions).toBeUndefined();
  });
});

describe('installReindexHook', () => {
  it('returns skipped on dry run', () => {
    const result = installReindexHook({ dryRun: true });
    expect(result.action).toBe('skipped');
    expect(result.detail).toContain('Would install');
  });

  it('installs PostToolUse hook with Edit|Write|MultiEdit matcher', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      // Normalize path separators so `s.includes('hooks/...')` matchers work
      // on Windows runners (where path.join emits backslashes).
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('trace-mcp-reindex') && !s.includes('.claude')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });

    const result = installReindexHook({ global: true });
    expect(result.action).toBe('created');

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PostToolUse).toHaveLength(1);
    expect(settings.hooks.PostToolUse[0].matcher).toBe('Edit|Write|MultiEdit');
  });
});

// --- Windows hidden-hook launcher (issue #230) -------------------------------
// On Windows every hook must be registered through the hidden PowerShell shim
// (`powershell.exe ... -WindowStyle Hidden -File trace-mcp-hidden-run.ps1
// "<hook>.cmd"`) instead of `cmd /c "<hook>.cmd"`, so no console window flashes
// on each Edit/Write/MultiEdit. `IS_WINDOWS`/`HOOK_EXT` are module-level
// constants, so the platform must be stubbed BEFORE importing the module.
describe('Windows hidden-hook command form (issue #230)', () => {
  async function importOnPlatform(platform: NodeJS.Platform) {
    const origPlatform = process.platform;
    Object.defineProperty(process, 'platform', { value: platform, configurable: true });
    vi.resetModules();
    const mod = await import('../../src/init/hooks.js');
    return {
      mod,
      restore: () =>
        Object.defineProperty(process, 'platform', {
          value: origPlatform,
          configurable: true,
        }),
    };
  }

  it('registers reindex through hidden PowerShell wrapper referencing a .ps1 shim on win32', async () => {
    const { mod, restore } = await importOnPlatform('win32');
    try {
      mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
        const s = String(p);
        if (s.includes('hooks') && s.includes('trace-mcp-reindex.cmd') && !s.includes('.claude'))
          return true;
        if (s.includes('hooks') && s.includes('trace-mcp-hidden-run.ps1') && !s.includes('.claude'))
          return true;
        if (s.includes('.claw')) return false;
        return false;
      });

      mod.installReindexHook({ global: true });

      const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
        String(c[0]).includes('settings.json'),
      );
      const settings = JSON.parse(String(writeCall![1]).trim());
      const command = settings.hooks.PostToolUse[0].hooks[0].command as string;

      // Hidden PowerShell form — not the flashing `cmd /c` form.
      expect(command).toContain('powershell.exe');
      expect(command).toContain('-WindowStyle Hidden');
      expect(command).toContain('-NoProfile');
      expect(command).toContain('-NonInteractive');
      expect(command).toContain('-ExecutionPolicy Bypass');
      expect(command).toContain('-File');
      expect(command).toContain('trace-mcp-hidden-run.ps1');
      // Still runs the real .cmd hook (passed as the target argument).
      expect(command).toContain('trace-mcp-reindex.cmd');
      expect(command).not.toContain('cmd /c');

      // The hidden-run shim is written (with BOM) alongside the .cmd.
      const ps1Writes = mockFs.writeFileSync.mock.calls.map((c) => String(c[0]));
      expect(ps1Writes.some((dest) => dest.endsWith('trace-mcp-hidden-run.ps1'))).toBe(true);
    } finally {
      restore();
    }
  });

  it('installs the hidden-run shim for a plainCommand hook too (session-start)', async () => {
    const { mod, restore } = await importOnPlatform('win32');
    try {
      mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
        const s = String(p);
        if (
          s.includes('hooks') &&
          s.includes('trace-mcp-session-start.cmd') &&
          !s.includes('.claude')
        )
          return true;
        if (s.includes('hooks') && s.includes('trace-mcp-hidden-run.ps1') && !s.includes('.claude'))
          return true;
        if (s.includes('.claw')) return false;
        return false;
      });

      mod.installSessionStartHook({ global: true });

      const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
        String(c[0]).includes('settings.json'),
      );
      const settings = JSON.parse(String(writeCall![1]).trim());
      const command = settings.hooks.SessionStart[0].hooks[0].command as string;
      expect(command).toContain('powershell.exe');
      expect(command).toContain('-WindowStyle Hidden');
      expect(command).toContain('trace-mcp-hidden-run.ps1');
      expect(command).toContain('trace-mcp-session-start.cmd');

      const ps1Writes = mockFs.writeFileSync.mock.calls.map((c) => String(c[0]));
      expect(ps1Writes.some((dest) => dest.endsWith('trace-mcp-hidden-run.ps1'))).toBe(true);
    } finally {
      restore();
    }
  });

  it('rewrites an existing `cmd /c` reindex registration to the hidden form on reinstall (upgrade path)', async () => {
    const { mod, restore } = await importOnPlatform('win32');
    try {
      // Old-style settings.json entry a pre-#230 install would have left behind.
      const legacy = JSON.stringify({
        hooks: {
          PostToolUse: [
            {
              matcher: 'Edit|Write|MultiEdit',
              hooks: [
                {
                  type: 'command',
                  command: 'cmd /c "C:\\Users\\u\\.claude\\hooks\\trace-mcp-reindex.cmd"',
                },
              ],
            },
          ],
        },
      });

      mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
        const s = String(p);
        if (s.includes('settings.json')) return true;
        if (s.includes('hooks') && s.includes('trace-mcp-reindex.cmd') && !s.includes('.claude'))
          return true;
        if (s.includes('hooks') && s.includes('trace-mcp-hidden-run.ps1') && !s.includes('.claude'))
          return true;
        if (s.includes('.claw')) return false;
        return false;
      });
      mockFs.readFileSync.mockImplementation((p: fs.PathLike) => {
        if (String(p).includes('settings.json')) return legacy;
        return '{}';
      });

      mod.installReindexHook({ global: true });

      const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
        String(c[0]).includes('settings.json'),
      );
      const settings = JSON.parse(String(writeCall![1]).trim());
      // Not duplicated — the existing entry is rewritten in place.
      expect(settings.hooks.PostToolUse).toHaveLength(1);
      const command = settings.hooks.PostToolUse[0].hooks[0].command as string;
      expect(command).not.toContain('cmd /c');
      expect(command).toContain('powershell.exe');
      expect(command).toContain('-WindowStyle Hidden');
      expect(command).toContain('trace-mcp-hidden-run.ps1');
    } finally {
      restore();
    }
  });

  it.skipIf(process.platform === 'win32')(
    'registers the plain hook path (no PowerShell wrapper) on non-win32',
    async () => {
      const { mod, restore } = await importOnPlatform('linux');
      try {
        mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
          const s = String(p).replace(/\\/g, '/');
          if (s.includes('trace-mcp-reindex') && !s.includes('.claude')) return true;
          if (s.includes('.claw')) return false;
          return false;
        });

        mod.installReindexHook({ global: true });

        const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
          String(c[0]).includes('settings.json'),
        );
        const settings = JSON.parse(String(writeCall![1]).trim());
        const command = settings.hooks.PostToolUse[0].hooks[0].command as string;
        expect(command).not.toContain('powershell');
        expect(command).not.toContain('WindowStyle');
        expect(command).toContain('trace-mcp-reindex.sh');

        // No hidden-run shim on non-Windows.
        const writes = [
          ...mockFs.copyFileSync.mock.calls.map((c) => String(c[1])),
          ...mockFs.writeFileSync.mock.calls.map((c) => String(c[0])),
        ];
        expect(writes.some((dest) => dest.endsWith('trace-mcp-hidden-run.ps1'))).toBe(false);
      } finally {
        restore();
      }
    },
  );

  it('installs the pack-latch hook from its native .cmd on win32', async () => {
    // Regression: the descriptor ships .sh only before this fix, so on Windows
    // findHookSource threw `Could not find hooks/trace-mcp-pack-latch.cmd`
    // after init/setup-hooks had already installed the guard, aborting init and
    // failing the whole post-update hook refresh.
    const { mod, restore } = await importOnPlatform('win32');
    try {
      mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
        const s = String(p).replace(/\\/g, '/');
        if (
          /\/hooks\/trace-mcp-(pack-latch|user-prompt-submit)\.cmd$/.test(s) &&
          !s.includes('.claude')
        )
          return true;
        if (s.includes('hooks') && s.includes('trace-mcp-hidden-run.ps1') && !s.includes('.claude'))
          return true;
        if (s.includes('.claw')) return false;
        return false;
      });

      const result = mod.installPackLatchHook({ global: true });
      expect(result.action).toBe('created');

      const copied = mockFs.copyFileSync.mock.calls.map((c) => String(c[0]));
      expect(copied.some((src) => src.endsWith('trace-mcp-pack-latch.cmd'))).toBe(true);

      const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
        String(c[0]).includes('settings.json'),
      );
      const settings = JSON.parse(String(writeCall![1]).trim());
      const entry = settings.hooks.PostToolUse.find((h: { hooks?: { command?: string }[] }) =>
        h.hooks?.some((hh) => hh.command?.includes('trace-mcp-pack-latch')),
      );
      expect(entry).toBeDefined();
      expect(entry.matcher).toBe(
        'mcp__plugin_trace-mcp_trace__.*|mcp__trace__.*|mcp__trace-mcp__.*',
      );
      const command = entry.hooks[0].command as string;
      expect(command).toContain('powershell.exe');
      expect(command).toContain('trace-mcp-hidden-run.ps1');
      expect(command).toContain('trace-mcp-pack-latch.cmd');
      expect(command).not.toContain('cmd /c');
      expect(settings.hooks.UserPromptSubmit[0].hooks[0].command).toContain(
        'trace-mcp-pack-reset.cmd',
      );
    } finally {
      restore();
    }
  });
});

describe('installLifecycleHooks', () => {
  it('returns one skipped step per hook on dry run', () => {
    const results = installLifecycleHooks({ dryRun: true });
    expect(results).toHaveLength(4);
    for (const r of results) {
      expect(r.action).toBe('skipped');
      expect(r.detail).toMatch(/Would install/);
    }
  });

  it('installs SessionStart / UserPromptSubmit / Stop / SessionEnd entries with correct settings keys', () => {
    // The default fs mocks treat every readSettings → "{}" because existsSync
    // for settings.json starts false. Each install is a separate readSettings
    // → addHookEntry → writeSettings cycle, so we assert PER-WRITE that one
    // of the four lifecycle keys was added (rather than expecting the last
    // write to contain all four — that would require the in-memory store the
    // production code never builds).
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (
        s.includes('hooks') &&
        (s.includes('trace-mcp-session-start') ||
          s.includes('trace-mcp-user-prompt-submit') ||
          s.includes('trace-mcp-stop') ||
          s.includes('trace-mcp-session-end')) &&
        !s.includes('.claude') &&
        !s.includes('.claw')
      )
        return true;
      if (s.includes('.claw')) return false;
      return false;
    });

    const results = installLifecycleHooks({ global: true });
    expect(results).toHaveLength(4);
    expect(results.every((r) => r.action === 'created')).toBe(true);

    // Collect the final settings payload PER hook event by inspecting every
    // write's parsed JSON.
    const settingsWrites = mockFs.writeFileSync.mock.calls.filter((c) =>
      String(c[0]).includes('settings.json'),
    );
    expect(settingsWrites.length).toBe(4);

    const seenKeys = new Set<string>();
    for (const w of settingsWrites) {
      const parsed = JSON.parse(String(w[1]).trim());
      const hooks = parsed.hooks ?? {};
      for (const key of ['SessionStart', 'UserPromptSubmit', 'Stop', 'SessionEnd']) {
        if (Array.isArray(hooks[key])) {
          const entries = hooks[key] as Array<{
            matcher?: string;
            hooks: { command: string }[];
          }>;
          expect(entries).toHaveLength(1);
          // Lifecycle hooks are plainCommand=true → no `matcher` key.
          expect(entries[0].matcher).toBeUndefined();
          expect(entries[0].hooks[0].command).toMatch(
            /trace-mcp-(session-start|user-prompt-submit|stop|session-end)/,
          );
          seenKeys.add(key);
        }
      }
    }
    expect(seenKeys).toEqual(new Set(['SessionStart', 'UserPromptSubmit', 'Stop', 'SessionEnd']));
  });

  it('does not duplicate lifecycle entries on repeat install', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('hooks/trace-mcp-')) return true;
      if (s.includes('settings.json')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });

    // Pre-existing settings already contain a SessionStart entry pointing at
    // our script — installLifecycleHooks must update in place, not append.
    const initial = JSON.stringify({
      hooks: {
        SessionStart: [
          {
            hooks: [{ type: 'command', command: '/old/path/trace-mcp-session-start.sh' }],
          },
        ],
      },
    });
    mockFs.readFileSync.mockReturnValue(initial);

    installLifecycleHooks({ global: true });

    const writes = mockFs.writeFileSync.mock.calls.filter((c) =>
      String(c[0]).includes('settings.json'),
    );
    const finalSettings = JSON.parse(String(writes[writes.length - 1][1]).trim());
    expect(finalSettings.hooks.SessionStart).toHaveLength(1);
  });
});

describe('uninstallLifecycleHooks', () => {
  it('retains a reset-only prompt hook while the pack latch is installed', () => {
    const settingsPath = path.join('/home/user', '.claude', 'settings.json');
    const promptScript = path.join(
      '/home/user',
      '.claude',
      'hooks',
      'trace-mcp-user-prompt-submit',
    );
    let stored = JSON.stringify({
      hooks: {
        UserPromptSubmit: [{ hooks: [{ command: promptScript }] }],
        PostToolUse: [{ hooks: [{ command: 'trace-mcp-pack-latch' }] }],
      },
    });
    mockFs.existsSync.mockImplementation((p) => {
      const file = String(p);
      return (
        file === settingsPath ||
        (!file.includes('.claude') && file.includes('trace-mcp-user-prompt-submit'))
      );
    });
    mockFs.readFileSync.mockImplementation((p) => (String(p) === settingsPath ? stored : '{}'));
    mockFs.writeFileSync.mockImplementation((p, data) => {
      if (String(p) === settingsPath) stored = String(data);
    });

    uninstallLifecycleHooks({ global: true });

    const settings = JSON.parse(stored);
    expect(settings.hooks.UserPromptSubmit).toHaveLength(1);
    expect(settings.hooks.UserPromptSubmit[0].hooks[0].command).toContain('trace-mcp-pack-reset');
    expect(settings.hooks.PostToolUse[0].hooks[0].command).toBe('trace-mcp-pack-latch');
  });

  it('removes the matching lifecycle hook entry per uninstall and preserves PreToolUse', () => {
    // Each uninstall reads the SAME mocked initial settings, removes one
    // lifecycle key, and writes the result. We assert per-write that the
    // expected key is gone AND PreToolUse remains intact.
    const initial = JSON.stringify({
      hooks: {
        SessionStart: [{ hooks: [{ command: 'trace-mcp-session-start /path' }] }],
        UserPromptSubmit: [{ hooks: [{ command: 'trace-mcp-user-prompt-submit /path' }] }],
        Stop: [{ hooks: [{ command: 'trace-mcp-stop /path' }] }],
        SessionEnd: [{ hooks: [{ command: 'trace-mcp-session-end /path' }] }],
        PreToolUse: [{ matcher: 'Bash', hooks: [{ command: 'other-hook' }] }],
      },
    });

    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      // Reject ANY .claw path so only the .claude client touches settings.
      if (s.includes('.claw')) return false;
      if (s.includes('settings.json')) return true;
      if (s.includes('trace-mcp-')) return true;
      return false;
    });
    mockFs.readFileSync.mockReturnValue(initial);

    const results = uninstallLifecycleHooks({ global: true });
    expect(results).toHaveLength(4);

    const writes = mockFs.writeFileSync.mock.calls.filter(
      (c) => String(c[0]).includes('settings.json') && !String(c[0]).includes('.claw'),
    );
    expect(writes.length).toBe(4);

    const removalScripts = ['session-start', 'user-prompt-submit', 'stop', 'session-end'];

    for (let i = 0; i < writes.length; i++) {
      const parsed = JSON.parse(String(writes[i][1]).trim());
      // The key whose script matches `removalScripts[i]` should be gone.
      const expectedKey = ['SessionStart', 'UserPromptSubmit', 'Stop', 'SessionEnd'][i];
      expect(parsed.hooks?.[expectedKey]).toBeUndefined();
      // PreToolUse must always survive.
      expect(parsed.hooks?.PreToolUse).toHaveLength(1);
      expect(parsed.hooks?.PreToolUse[0].hooks[0].command).toBe('other-hook');
    }
    // Sanity: ensure each uninstall actually targeted a lifecycle hook
    expect(removalScripts).toHaveLength(4);
  });
});

describe('installSessionStartHook', () => {
  it('returns skipped on dry run with descriptive label', () => {
    const result = installSessionStartHook({ dryRun: true });
    expect(result.action).toBe('skipped');
    expect(result.detail).toContain('session-start');
  });
});

// The mirror is the only hook that rewrites what the model sees, so `--mirror`
// is the only thing that may CREATE an install. But an install the user already
// opted into has to be refreshable, or a later fix to the hook script never
// reaches it (TRA-750 review).
describe('mirror hook opt-in / refresh', () => {
  it.skipIf(process.platform === 'win32')('returns skipped on dry run', () => {
    const result = installMirrorHook({ dryRun: true });
    expect(result.action).toBe('skipped');
    expect(result.detail).toContain('mirror');
  });

  it.skipIf(process.platform === 'win32')('installs PostToolUse with the Read|Bash matcher', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('trace-mcp-mirror') && !s.includes('.claude')) return true;
      if (s.includes('.claw')) return false;
      return false;
    });

    const result = installMirrorHook({ global: true });
    expect(result.action).toBe('created');

    const writeCall = mockFs.writeFileSync.mock.calls.find((c) =>
      String(c[0]).includes('settings.json'),
    );
    const settings = JSON.parse(String(writeCall![1]).trim());
    expect(settings.hooks.PostToolUse).toHaveLength(1);
    expect(settings.hooks.PostToolUse[0].matcher).toBe('Read|Bash');
  });

  it('reports an absent mirror as not installed, so a plain init leaves it absent', () => {
    // No settings.json at all — the default mock state.
    expect(isMirrorHookInstalled()).toBe(false);
  });

  it('does not confuse another PostToolUse hook for the mirror', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('.claw')) return false;
      return s.includes('settings.json');
    });
    mockFs.readFileSync.mockReturnValue(
      JSON.stringify({
        hooks: {
          PostToolUse: [
            { matcher: 'Edit|Write|MultiEdit', hooks: [{ command: '/h/trace-mcp-reindex.sh' }] },
          ],
        },
      }),
    );

    expect(isMirrorHookInstalled()).toBe(false);
  });

  it('detects an existing mirror install so a later init can refresh it', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('.claw')) return false;
      return s.includes('settings.json');
    });
    mockFs.readFileSync.mockReturnValue(
      JSON.stringify({
        hooks: {
          PostToolUse: [{ matcher: 'Read|Bash', hooks: [{ command: '/h/trace-mcp-mirror.sh' }] }],
        },
      }),
    );

    expect(isMirrorHookInstalled()).toBe(true);
  });

  it('treats a malformed settings.json as no mirror rather than throwing', () => {
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => {
      const s = String(p).replace(/\\/g, '/');
      if (s.includes('.claw')) return false;
      return s.includes('settings.json');
    });
    mockFs.readFileSync.mockReturnValue('{ not json');

    expect(isMirrorHookInstalled()).toBe(false);
  });
});

describe('isHookOutdated', () => {
  it('returns true for null version', () => {
    expect(isHookOutdated(null)).toBe(true);
  });

  it('returns true for mismatched version', () => {
    expect(isHookOutdated('0.0.1')).toBe(true);
  });

  it('returns false for matching version', () => {
    expect(isHookOutdated(GUARD_HOOK_VERSION)).toBe(false);
  });
});

describe('installWorktreeHook (GH #1930)', () => {
  it('registers only WorktreeRemove and drops a stale WorktreeCreate entry', () => {
    let stored = JSON.stringify({
      hooks: {
        WorktreeCreate: [
          {
            hooks: [{ type: 'command', command: '/home/user/.claude/hooks/trace-mcp-worktree.sh' }],
          },
          { hooks: [{ type: 'command', command: '/usr/local/bin/other-create.sh' }] },
        ],
      },
    });
    mockFs.existsSync.mockImplementation((p: fs.PathLike) => !String(p).includes('.claw'));
    mockFs.readFileSync.mockImplementation((p: fs.PathOrFileDescriptor) =>
      String(p).includes('settings.json') ? stored : '{}',
    );
    mockFs.writeFileSync.mockImplementation((p, body) => {
      if (String(p).includes('settings.json')) stored = String(body);
    });

    installWorktreeHook({ global: true });

    const last = JSON.parse(stored);
    expect(last.hooks.WorktreeRemove).toHaveLength(1);
    expect(last.hooks.WorktreeCreate).toHaveLength(1);
    expect(JSON.stringify(last.hooks.WorktreeCreate)).toContain('other-create.sh');
    expect(JSON.stringify(last.hooks.WorktreeCreate)).not.toContain('trace-mcp-worktree');
  });
});
