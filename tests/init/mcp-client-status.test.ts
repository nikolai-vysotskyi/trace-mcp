import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ALL_MCP_CLIENT_NAMES, MCP_CLIENT_PICKUP } from '../../src/init/mcp-client.js';

// Same module-isolation dance as mcp-clients-extra.test.ts: HOME is captured
// at module load via `const HOME = os.homedir()`, so we reset modules between
// tests after stubbing the homedir spy.
let sandbox: string;
let fakeHome: string;
let projectRoot: string;

let getMcpClientStatuses: typeof import('../../src/init/mcp-client.js').getMcpClientStatuses;
let configureMcpClients: typeof import('../../src/init/mcp-client.js').configureMcpClients;
let getLauncherPath: typeof import('../../src/init/launcher.js').getLauncherPath;

beforeEach(async () => {
  sandbox = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-status-'));
  fakeHome = path.join(sandbox, 'home');
  projectRoot = path.join(sandbox, 'project');
  fs.mkdirSync(fakeHome, { recursive: true });
  fs.mkdirSync(projectRoot, { recursive: true });

  vi.stubEnv('HOME', fakeHome);
  vi.stubEnv('USERPROFILE', fakeHome);
  // Cline/KiloCode config paths resolve via `process.env.APPDATA` directly
  // (not HOME/os.homedir()), since that's the real Windows convention. On a
  // real Windows runner APPDATA is always set, so leaving it unstubbed makes
  // those clients read/write the CI machine's actual global VS Code
  // settings — outside the sandbox and leaking state across tests (TRA-73).
  vi.stubEnv('APPDATA', path.join(fakeHome, 'AppData', 'Roaming'));
  // Never resolve the host's real Orchestrator CLI from PATH in unit tests.
  vi.stubEnv('PATH', path.join(sandbox, 'empty-path'));
  vi.stubEnv('AO_INSTALL_BIN_DIR', '');
  vi.stubEnv('TRACE_MCP_AO_BIN', '');
  vi.stubEnv('AO_DATA_DIR', path.join(fakeHome, '.ao', 'data'));
  vi.spyOn(os, 'homedir').mockReturnValue(fakeHome);
  vi.resetModules();
  ({ getMcpClientStatuses, configureMcpClients } = await import('../../src/init/mcp-client.js'));
  ({ getLauncherPath } = await import('../../src/init/launcher.js'));
});

afterEach(() => {
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
  fs.rmSync(sandbox, { recursive: true, force: true });
});

describe('getMcpClientStatuses', () => {
  it('reports `missing` for every JSON-style client when no config exists', () => {
    const result = getMcpClientStatuses(projectRoot, 'global', [
      'claude-code',
      'cursor',
      'windsurf',
    ]);
    expect(result.map((s) => s.status)).toEqual(['missing', 'missing', 'missing']);
    // configPath is still reported so the UI can offer "create at <path>".
    expect(result.every((s) => typeof s.configPath === 'string')).toBe(true);
  });

  it('reports `unmanageable` for warp and jetbrains-ai (UI-only configs)', () => {
    const result = getMcpClientStatuses(projectRoot, 'global', ['warp', 'jetbrains-ai']);
    expect(result).toEqual([
      {
        client: 'warp',
        configPath: null,
        status: 'unmanageable',
        pickup: null,
        hook: 'na',
        level: null,
        configExists: false,
      },
      {
        client: 'jetbrains-ai',
        configPath: null,
        status: 'unmanageable',
        pickup: null,
        hook: 'na',
        level: null,
        configExists: false,
      },
    ]);
  });

  it('reports `up_to_date` immediately after configureMcpClients writes', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('up_to_date');
    expect(s.staleReason).toBeUndefined();
  });

  // TRA-501: a global registration must not depend on the directory the CLI
  // ran in. Before the fix, writing from one directory and asking for status
  // from another reported `drift: cwd` forever — and a repair run from the
  // wrong directory (the desktop app always is) wrote that directory back.
  it('keeps a global entry directory-independent across writer and status', () => {
    const otherRoot = path.join(sandbox, 'somewhere-else');
    fs.mkdirSync(otherRoot, { recursive: true });

    configureMcpClients(['cursor', 'factory-droid', 'amp'], projectRoot, { scope: 'global' });

    // Written from projectRoot, asked about from an unrelated root.
    const statuses = getMcpClientStatuses(otherRoot, 'global', ['cursor', 'factory-droid', 'amp']);
    expect(statuses.map((s) => s.status)).toEqual(['up_to_date', 'up_to_date', 'up_to_date']);

    const cursorEntry = JSON.parse(
      fs.readFileSync(path.join(fakeHome, '.cursor', 'mcp.json'), 'utf-8'),
    ).mcpServers['trace'];
    expect(cursorEntry.cwd).toBeUndefined();
  });

  it('flags an existing global entry that still carries a cwd as stale, and repairs it (TRA-501)', () => {
    configureMcpClients(['cursor'], projectRoot, { scope: 'global' });
    const configPath = path.join(fakeHome, '.cursor', 'mcp.json');
    const c = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    c.mcpServers['trace'].cwd = '/some/stale/path';
    fs.writeFileSync(configPath, JSON.stringify(c, null, 2));

    const [before] = getMcpClientStatuses(projectRoot, 'global', ['cursor']);
    expect(before.status).toBe('stale');
    expect(before.staleReason).toBe('cwd');

    configureMcpClients(['cursor'], projectRoot, { scope: 'global' });
    const [after] = getMcpClientStatuses(projectRoot, 'global', ['cursor']);
    expect(after.status).toBe('up_to_date');
    expect(
      JSON.parse(fs.readFileSync(configPath, 'utf-8')).mcpServers['trace'].cwd,
    ).toBeUndefined();
  });

  it('flags `stale` with reason="alwaysLoad" when the on-disk entry carries a stale flag (GH #354)', () => {
    // Simulate an installation done by a pre-#354 `init`, which used to
    // write `alwaysLoad: true`. init no longer writes it, so an entry that
    // still has it should now be flagged stale (not treated as healthy).
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const configPath = path.join(fakeHome, '.claude.json');
    const c = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    c.mcpServers['trace'].alwaysLoad = true;
    fs.writeFileSync(configPath, JSON.stringify(c, null, 2));

    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('stale');
    expect(s.staleReason).toBe('alwaysLoad');
  });

  it('flags `stale` with reason="command" when the launcher path drifts', () => {
    const configPath = path.join(fakeHome, '.claude.json');
    fs.writeFileSync(
      configPath,
      JSON.stringify(
        {
          mcpServers: {
            trace: {
              command: '/old/path/that/no/longer/matches',
              args: ['serve'],
              alwaysLoad: true,
            },
          },
        },
        null,
        2,
      ),
    );
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('stale');
    expect(s.staleReason).toBe('command');
  });

  it('flags `stale` reason="legacy-key" when only the pre-TRA-611 trace-mcp key is present', () => {
    const configPath = path.join(fakeHome, '.claude.json');
    fs.writeFileSync(
      configPath,
      JSON.stringify(
        { mcpServers: { 'trace-mcp': { command: '/some/launcher', args: ['serve'] } } },
        null,
        2,
      ),
    );
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('stale');
    expect(s.staleReason).toBe('legacy-key');

    // Re-running configureMcpClients migrates it: legacy key gone, new key written.
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const c = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    expect(c.mcpServers['trace-mcp']).toBeUndefined();
    expect(c.mcpServers.trace.command).toBeDefined();
    const [after] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(after.status).toBe('up_to_date');
  });

  it('flags `stale` reason="legacy-key" — not `up_to_date` — when both trace and a stale trace-mcp key are present', () => {
    // A correct `trace` entry sitting next to a leftover `trace-mcp` one (a
    // previous migration run interrupted partway, or a hand-edited config)
    // must not read as already_configured: the client would keep spawning
    // two copies of the same server until the stale key is actually removed.
    const configPath = path.join(fakeHome, '.claude.json');
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const c = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    c.mcpServers['trace-mcp'] = { command: '/stale/launcher', args: ['serve'] };
    fs.writeFileSync(configPath, JSON.stringify(c, null, 2));

    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('stale');
    expect(s.staleReason).toBe('legacy-key');

    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const after = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    expect(after.mcpServers['trace-mcp']).toBeUndefined();
    expect(after.mcpServers.trace.command).toBeDefined();
  });

  it('flags `stale` reason="args" when args change', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const configPath = path.join(fakeHome, '.claude.json');
    const c = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    c.mcpServers['trace'].args = ['serve', '--legacy'];
    fs.writeFileSync(configPath, JSON.stringify(c, null, 2));
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('stale');
    expect(s.staleReason).toBe('args');
  });

  it('reports `missing` when mcpServers exists but no trace entry is present', () => {
    const configPath = path.join(fakeHome, '.claude.json');
    fs.writeFileSync(
      configPath,
      JSON.stringify({ mcpServers: { 'other-server': { command: 'x', args: [] } } }, null, 2),
    );
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('missing');
  });

  /* TRA-479: `missing` folds two facts a reader acts on differently — a config
     sitting there without a trace entry is one click from working, an absent
     one usually means the client is not installed. The app's Clients screen
     rendered both as the same bare "Connect" row because this was the only
     place that knew, and it did not say. */
  it('distinguishes a config file that exists without a trace entry from no config at all', () => {
    fs.writeFileSync(
      path.join(fakeHome, '.claude.json'),
      JSON.stringify({ mcpServers: { 'other-server': { command: 'x', args: [] } } }, null, 2),
    );
    const [present, absent] = getMcpClientStatuses(projectRoot, 'global', [
      'claude-code',
      'cursor',
    ]);
    expect(present.status).toBe('missing');
    expect(present.configExists).toBe(true);
    expect(absent.status).toBe('missing');
    expect(absent.configExists).toBe(false);
  });

  it('does not set alwaysLoad on cursor, so a cursor entry without it is up_to_date', () => {
    configureMcpClients(['cursor'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['cursor']);
    expect(s.status).toBe('up_to_date');
    // Sanity: ensure the entry on disk indeed has no alwaysLoad field.
    const onDisk = JSON.parse(fs.readFileSync(s.configPath as string, 'utf-8'));
    expect(onDisk.mcpServers['trace'].alwaysLoad).toBeUndefined();
  });

  it('does not set alwaysLoad on claude-code either (GH #354)', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('up_to_date');
    const configPath = path.join(fakeHome, '.claude.json');
    const onDisk = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    expect(onDisk.mcpServers['trace'].alwaysLoad).toBeUndefined();
  });

  it('returns a status for every client when called with no name filter', () => {
    const all = getMcpClientStatuses(projectRoot, 'global');
    // We don't assert exact length to stay forward-compat as new clients
    // get added — just that every well-known client we expect is covered.
    const names = new Set(all.map((s) => s.client));
    for (const expected of [
      'claude-code',
      'claude-desktop',
      'cursor',
      'windsurf',
      'continue',
      'codex',
      'amp',
      'factory-droid',
      'hermes',
      'warp',
      'jetbrains-ai',
      'cline',
      'kilocode',
      'antigravity',
      'kimi',
      'opencode',
    ]) {
      expect(names.has(expected as never)).toBe(true);
    }
  });

  it('reports missing → up_to_date round-trip for cline, antigravity, minimax-code, zed, kimi', () => {
    const clients: Array<'cline' | 'antigravity' | 'minimax-code' | 'zed' | 'kimi'> = [
      'cline',
      'antigravity',
      'minimax-code',
      'zed',
      'kimi',
    ];
    // Missing before any write.
    for (const c of clients) {
      const [before] = getMcpClientStatuses(projectRoot, 'global', [c]);
      expect(before.status, `${c} should start missing`).toBe('missing');
      expect(typeof before.configPath).toBe('string');
    }
    // up_to_date immediately after write.
    for (const c of clients) {
      configureMcpClients([c], projectRoot, { scope: 'global' });
      const [after] = getMcpClientStatuses(projectRoot, 'global', [c]);
      expect(after.status, `${c} should be up_to_date`).toBe('up_to_date');
      expect(after.staleReason).toBeUndefined();
    }
  });

  it('flags cline `stale` reason="command" when the launcher path drifts', () => {
    configureMcpClients(['cline'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['cline']);
    const configPath = s.configPath as string;
    const c = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    c.mcpServers['trace'].command = '/old/launcher/path';
    fs.writeFileSync(configPath, JSON.stringify(c, null, 2));
    const [drifted] = getMcpClientStatuses(projectRoot, 'global', ['cline']);
    expect(drifted.status).toBe('stale');
    expect(drifted.staleReason).toBe('command');
  });

  it('flags opencode `stale` reason="command" when the launcher command drifts', () => {
    configureMcpClients(['opencode'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['opencode']);
    expect(s.status).toBe('up_to_date');

    const configPath = s.configPath as string;
    const c = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    c.mcp.trace.command = ['/old/launcher', 'serve'];
    fs.writeFileSync(configPath, JSON.stringify(c, null, 2));

    const [drifted] = getMcpClientStatuses(projectRoot, 'global', ['opencode']);
    expect(drifted.status).toBe('stale');
    expect(drifted.staleReason).toBe('command');
  });

  it('reports codex status correctly and flags drift', () => {
    configureMcpClients(['codex'], projectRoot, { scope: 'global' });
    const [initial] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    expect(initial.status).toBe('up_to_date');
    expect(initial.staleReason).toBeUndefined();

    const configPath = initial.configPath as string;

    // Command drift
    fs.writeFileSync(
      configPath,
      '[mcp_servers.trace]\ncommand = "/outdated/path"\nargs = ["serve"]\n',
    );
    const [cmdDrift] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    expect(cmdDrift.status).toBe('stale');
    expect(cmdDrift.staleReason).toBe('command');

    // Legacy key drift
    fs.writeFileSync(
      configPath,
      `[mcp_servers.trace-mcp]\ncommand = "${getLauncherPath()}"\nargs = ["serve"]\n`,
    );
    const [legacyDrift] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    expect(legacyDrift.status).toBe('stale');
    expect(legacyDrift.staleReason).toBe('legacy-key');
  });

  it('flags codex `stale` with per-field reasons (args/cwd/env) like the JSON clients', () => {
    configureMcpClients(['codex'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    const configPath = s.configPath as string;
    const pristine = fs.readFileSync(configPath, 'utf-8');

    // args drift
    fs.writeFileSync(
      configPath,
      pristine.replace('args = ["serve"]', 'args = ["serve", "--extra"]'),
    );
    const [argsDrift] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    expect(argsDrift.status).toBe('stale');
    expect(argsDrift.staleReason).toBe('args');

    // cwd drift — a global entry must carry no cwd (TRA-501)
    fs.writeFileSync(configPath, `${pristine.trimEnd()}\ncwd = "/stale/dir"\n`);
    const [cwdDrift] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    expect(cwdDrift.status).toBe('stale');
    expect(cwdDrift.staleReason).toBe('cwd');

    // env drift — expected entry has no env block
    fs.writeFileSync(configPath, `${pristine.trimEnd()}\n[mcp_servers.trace.env]\nFOO = "bar"\n`);
    const [envDrift] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    expect(envDrift.status).toBe('stale');
    expect(envDrift.staleReason).toBe('env');
  });

  it('flags codex `stale` reason="entry-missing" when the section has no command', () => {
    configureMcpClients(['codex'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    const configPath = s.configPath as string;
    fs.writeFileSync(configPath, '[mcp_servers.trace]\nargs = ["serve"]\n');
    const [drifted] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    expect(drifted.status).toBe('stale');
    expect(drifted.staleReason).toBe('entry-missing');
  });

  it('round-trips codex at project scope: missing → up_to_date with cwd pinned', () => {
    const [missing] = getMcpClientStatuses(projectRoot, 'project', ['codex']);
    expect(missing.status).toBe('missing');
    expect(missing.configPath).toBe(path.join(projectRoot, '.codex', 'config.toml'));

    configureMcpClients(['codex'], projectRoot, { scope: 'project' });
    const [s] = getMcpClientStatuses(projectRoot, 'project', ['codex']);
    expect(s.status).toBe('up_to_date');
    expect(s.staleReason).toBeUndefined();
  });

  it('flags a project-scoped codex legacy key and migrates it on update', () => {
    const configPath = path.join(projectRoot, '.codex', 'config.toml');
    fs.mkdirSync(path.dirname(configPath), { recursive: true });
    fs.writeFileSync(
      configPath,
      '[mcp_servers.trace-mcp]\ncommand = "/old/launcher"\nargs = ["serve"]\n',
    );
    const [before] = getMcpClientStatuses(projectRoot, 'project', ['codex']);
    expect(before.status).toBe('stale');
    expect(before.staleReason).toBe('legacy-key');

    // `clients update codex --scope project` is exactly this call.
    const [step] = configureMcpClients(['codex'], projectRoot, { scope: 'project' });
    expect(step.action).toBe('updated');
    const [after] = getMcpClientStatuses(projectRoot, 'project', ['codex']);
    expect(after.status).toBe('up_to_date');
  });

  it('repairs a drifted global codex entry via update and reports up_to_date', () => {
    configureMcpClients(['codex'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    const configPath = s.configPath as string;
    const pristine = fs.readFileSync(configPath, 'utf-8');
    fs.writeFileSync(
      configPath,
      pristine.replace('args = ["serve"]', 'args = ["serve", "--stale"]'),
    );
    expect(getMcpClientStatuses(projectRoot, 'global', ['codex'])[0].status).toBe('stale');

    // `clients update codex` is exactly this call.
    const [step] = configureMcpClients(['codex'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const [after] = getMcpClientStatuses(projectRoot, 'global', ['codex']);
    expect(after.status).toBe('up_to_date');
    expect(after.staleReason).toBeUndefined();
  });
});

// TRA-498: the level a client's config is already on, so the app's "Update"
// can refresh a drifted field without re-asking a setup question.
describe('getMcpClientStatuses — enforcement level', () => {
  /** Write the guard-hook entry `init` installs at Standard and above. */
  function installGuardHook(configDir: string): void {
    const settingsPath = path.join(fakeHome, configDir, 'settings.json');
    fs.mkdirSync(path.dirname(settingsPath), { recursive: true });
    fs.writeFileSync(
      settingsPath,
      JSON.stringify({
        hooks: {
          PreToolUse: [
            {
              matcher: 'Read|Grep|Glob|Bash|Agent',
              hooks: [
                {
                  type: 'command',
                  command: path.join(fakeHome, configDir, 'hooks', 'trace-mcp-guard.sh'),
                },
              ],
            },
          ],
        },
      }),
    );
  }

  /** Write the tweakcc system prompts `init` installs at Max only. */
  function installTweakccPrompts(): void {
    const dir = path.join(sandbox, 'tweakcc', 'system-prompts');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'tool-description-readfile.md'), 'x');
    vi.stubEnv('TWEAKCC_CONFIG_DIR', path.join(sandbox, 'tweakcc'));
  }

  it('is null when nothing is configured yet — the level is still a choice', () => {
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('missing');
    expect(s.level).toBeNull();
  });

  it('reports `base` for a configured client with no hooks', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.level).toBe('base');
  });

  it('reports `standard` once the guard hook is installed', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    installGuardHook('.claude');
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.level).toBe('standard');
  });

  it('reports `max` once the tweakcc prompts are there too', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    installGuardHook('.claude');
    installTweakccPrompts();
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.level).toBe('max');
  });

  it('reads claw-code from its own ~/.claw settings, not Claude Code’s', () => {
    configureMcpClients(['claude-code', 'claw-code'], projectRoot, { scope: 'global' });
    installGuardHook('.claude');
    const [cc, claw] = getMcpClientStatuses(projectRoot, 'global', ['claude-code', 'claw-code']);
    expect(cc.level).toBe('standard');
    expect(claw.level).toBe('base');
  });

  it('is null for non-Claude clients — they have no hooks or tweakcc to grade', () => {
    configureMcpClients(['cursor'], projectRoot, { scope: 'global' });
    installGuardHook('.claude');
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['cursor']);
    expect(s.status).toBe('up_to_date');
    expect(s.level).toBeNull();
  });

  it('survives a malformed settings.json instead of throwing', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const settingsPath = path.join(fakeHome, '.claude', 'settings.json');
    fs.mkdirSync(path.dirname(settingsPath), { recursive: true });
    fs.writeFileSync(settingsPath, '{ not json');
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.level).toBe('base');
  });
});

// TRA-1698: `clients status` must report the PreToolUse redirect (guard hook)
// per client — not just the MCP entry — so the app can stop calling a bare
// entry "Connected" while agents keep reading files directly.
describe('getMcpClientStatuses — redirect hook state', () => {
  /** Write the guard-hook entry `setup-hooks --global` installs. */
  function installRedirectHook(configDir: string): void {
    const settingsPath = path.join(fakeHome, configDir, 'settings.json');
    fs.mkdirSync(path.dirname(settingsPath), { recursive: true });
    fs.writeFileSync(
      settingsPath,
      JSON.stringify({
        hooks: {
          PreToolUse: [
            {
              matcher: 'Read|Grep|Glob|Bash|Agent',
              hooks: [
                {
                  type: 'command',
                  command: path.join(fakeHome, configDir, 'hooks', 'trace-mcp-guard.sh'),
                },
              ],
            },
          ],
        },
      }),
    );
  }

  it('reports `missing` for a configured Claude client without the hook', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.status).toBe('up_to_date');
    expect(s.hook).toBe('missing');
  });

  it('reports `active` once the redirect hook is wired in', () => {
    configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });
    installRedirectHook('.claude');
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['claude-code']);
    expect(s.hook).toBe('active');
  });

  it('reads claw-code from its own ~/.claw settings', () => {
    configureMcpClients(['claude-code', 'claw-code'], projectRoot, { scope: 'global' });
    installRedirectHook('.claude');
    const [cc, claw] = getMcpClientStatuses(projectRoot, 'global', ['claude-code', 'claw-code']);
    expect(cc.hook).toBe('active');
    expect(claw.hook).toBe('missing');
  });

  it("reports `na` for clients that don't run hooks", () => {
    configureMcpClients(['cursor'], projectRoot, { scope: 'global' });
    installRedirectHook('.claude');
    const [s] = getMcpClientStatuses(projectRoot, 'global', ['cursor']);
    expect(s.status).toBe('up_to_date');
    expect(s.hook).toBe('na');
  });
});

describe('configureMcpClients ↔ getMcpClientStatuses round-trip', () => {
  it('writes and immediately reads as up_to_date for every JSON-shape client', () => {
    const clients: Array<'claude-code' | 'cursor' | 'windsurf' | 'continue' | 'junie'> = [
      'claude-code',
      'cursor',
      'windsurf',
      'continue',
      'junie',
    ];
    for (const c of clients) {
      configureMcpClients([c], projectRoot, { scope: 'global' });
    }
    const statuses = getMcpClientStatuses(projectRoot, 'global', clients);
    for (const s of statuses) {
      expect(s.status, `${s.client} should be up_to_date`).toBe('up_to_date');
    }
  });
});

// TRA-650: `trace clients update` (the desktop app's "Migrate" button) calls
// configureMcpClients() directly and nothing else — it never routes through
// `trace init`'s migrateLegacyToolPrefix step. So the mcpServers rename and
// the settings.json tool-prefix rewrite must both happen inside
// configureMcpClients() itself, or clicking Migrate leaves an allowlisted
// tool re-prompting and a hook matcher silently dead.
describe('configureMcpClients migrates the settings.json tool-name prefix too', () => {
  it('rewrites a legacy permission allowlist entry and hook matcher alongside the mcpServers rename', () => {
    const settingsPath = path.join(fakeHome, '.claude', 'settings.json');
    fs.mkdirSync(path.dirname(settingsPath), { recursive: true });
    fs.writeFileSync(
      settingsPath,
      JSON.stringify({
        permissions: { allow: ['mcp__trace-mcp__search', 'Bash(git log)'] },
        hooks: {
          PreToolUse: [{ matcher: 'mcp__trace-mcp__search', hooks: [{ type: 'command' }] }],
        },
      }),
    );

    const results = configureMcpClients(['claude-code'], projectRoot, { scope: 'global' });

    const updated = JSON.parse(fs.readFileSync(settingsPath, 'utf8'));
    expect(updated.permissions.allow).toEqual(['mcp__trace__search', 'Bash(git log)']);
    expect(updated.hooks.PreToolUse[0].matcher).toBe('mcp__trace__search');
    expect(results.some((r) => r.target === settingsPath && r.action === 'updated')).toBe(true);
  });

  it('resolves the settings.json path against ~/.claude for claude-desktop even under --scope project', () => {
    // claude-desktop is ALWAYS_GLOBAL — its mcpServers entry and settings.json
    // both stay under HOME regardless of the requested scope. A regression
    // here would instead create/write <projectRoot>/.claude/settings.local.json.
    const globalSettingsPath = path.join(fakeHome, '.claude', 'settings.json');
    fs.mkdirSync(path.dirname(globalSettingsPath), { recursive: true });
    fs.writeFileSync(
      globalSettingsPath,
      JSON.stringify({ permissions: { allow: ['mcp__trace-mcp__search'] } }),
    );

    configureMcpClients(['claude-desktop'], projectRoot, { scope: 'project' });

    const updated = JSON.parse(fs.readFileSync(globalSettingsPath, 'utf8'));
    expect(updated.permissions.allow).toEqual(['mcp__trace__search']);
    expect(fs.existsSync(path.join(projectRoot, '.claude', 'settings.local.json'))).toBe(false);
  });
});

// TRA-1647: per-client pickup metadata — what the user must do after a write
// before the client picks it up. The matrix was verified against docs/code
// 2026-09-18; these tests pin it so a new client cannot ship without a
// pickup value and a correction cannot silently regress.
describe('MCP_CLIENT_PICKUP (TRA-1647)', () => {
  it('covers every known client', () => {
    for (const name of ALL_MCP_CLIENT_NAMES) {
      expect(name in MCP_CLIENT_PICKUP, `${name} has no pickup entry`).toBe(true);
    }
  });

  it('is null only for the manually-configured clients', () => {
    const nulls = (Object.entries(MCP_CLIENT_PICKUP) as Array<[string, string | null]>).filter(
      ([, v]) => v === null,
    );
    expect(nulls.map(([k]) => k).sort()).toEqual([
      'aider',
      'docker-agent',
      'gemini-cli',
      'jetbrains-ai',
      'openhands',
      'trae',
      'warp',
    ]);
  });

  // Cline watches cline_mcp_settings.json itself (McpHub + chokidar) — the
  // only client proven to hot-reload. Cursor looked like one until the docs
  // said otherwise ("Save the file and restart Cursor", cursor.com/docs/mcp).
  it('hot-reloads only on cline; cursor and claude-desktop need a full restart', () => {
    expect(MCP_CLIENT_PICKUP['cline']).toBe('hot-reload');
    expect(MCP_CLIENT_PICKUP['cursor']).toBe('restart-app');
    expect(MCP_CLIENT_PICKUP['claude-desktop']).toBe('restart-app');
  });

  it('ships the pickup code on every status getMcpClientStatuses reports', () => {
    configureMcpClients(['cursor', 'codex'], projectRoot, { scope: 'global' });
    const statuses = getMcpClientStatuses(projectRoot, 'global', ['cursor', 'codex', 'warp']);
    expect(statuses.map((s) => [s.client, s.pickup])).toEqual([
      ['cursor', 'restart-app'],
      ['codex', 'restart-session'],
      ['warp', null],
    ]);
  });
});
