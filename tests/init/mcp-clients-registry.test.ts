/**
 * Registry-driven client coverage: the 2026 expansion (standard JSON clients
 * plus the dedicated Muse / Vibe / Goose / Crush / Grok / OpenCode-v2 writers)
 * and the manual-only rows that must never pretend to write a file.
 */
import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import fs from 'node:fs';
import YAML from 'yaml';
import os from 'node:os';
import path from 'node:path';
import {
  ALL_MCP_CLIENT_NAMES as REGISTRY_CLIENT_NAMES,
  MCP_CLIENT_PICKUP as REGISTRY_PICKUP,
  MCP_CLIENT_SPECS,
} from '../../packages/app/src/shared/mcp-detector-registry.js';

let sandbox: string;
let fakeHome: string;
let projectRoot: string;

let configureMcpClients: typeof import('../../src/init/mcp-client.js').configureMcpClients;
let removeMcpClients: typeof import('../../src/init/mcp-client.js').removeMcpClients;
let getMcpClientStatuses: typeof import('../../src/init/mcp-client.js').getMcpClientStatuses;
let getConfigPath: typeof import('../../src/init/mcp-client.js').getConfigPath;
let getLauncherPath: typeof import('../../src/init/launcher.js').getLauncherPath;

beforeEach(async () => {
  sandbox = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-registry-'));
  fakeHome = path.join(sandbox, 'home');
  projectRoot = path.join(sandbox, 'project');
  fs.mkdirSync(fakeHome, { recursive: true });
  fs.mkdirSync(projectRoot, { recursive: true });

  vi.stubEnv('HOME', fakeHome);
  vi.stubEnv('USERPROFILE', fakeHome);
  vi.stubEnv('APPDATA', path.join(fakeHome, 'AppData', 'Roaming'));
  vi.stubEnv('XDG_CONFIG_HOME', '');
  vi.stubEnv('COPILOT_HOME', '');
  vi.stubEnv('VIBE_HOME', '');
  vi.stubEnv('HERMES_HOME', '');
  vi.stubEnv('PATH', path.join(sandbox, 'empty-path'));
  vi.stubEnv('AO_INSTALL_BIN_DIR', '');
  vi.stubEnv('TRACE_MCP_AO_BIN', '');
  vi.spyOn(os, 'homedir').mockReturnValue(fakeHome);
  vi.resetModules();
  ({ configureMcpClients, removeMcpClients, getMcpClientStatuses, getConfigPath } = await import(
    '../../src/init/mcp-client.js'
  ));
  ({ getLauncherPath } = await import('../../src/init/launcher.js'));
});

afterEach(() => {
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
  fs.rmSync(sandbox, { recursive: true, force: true });
});

function write(file: string, content: string): void {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content);
}

function vscodeUserDir(): string {
  if (process.platform === 'darwin') {
    return path.join(fakeHome, 'Library', 'Application Support', 'Code', 'User');
  }
  if (process.platform === 'win32') {
    return path.join(fakeHome, 'AppData', 'Roaming', 'Code', 'User');
  }
  return path.join(fakeHome, '.config', 'Code', 'User');
}

function goosePath(): string {
  if (process.platform === 'win32') {
    return path.join(fakeHome, 'AppData', 'Roaming', 'Block', 'goose', 'config', 'config.yaml');
  }
  return path.join(fakeHome, '.config', 'goose', 'config.yaml');
}

function statusOf(
  name: (typeof REGISTRY_CLIENT_NAMES)[number],
  scope: 'global' | 'project' = 'global',
): ReturnType<typeof getMcpClientStatuses>[number] {
  return getMcpClientStatuses(projectRoot, scope, [name])[0];
}

describe('shared client registry', () => {
  it('lists every client once and has a distinct label for each', () => {
    expect(new Set(REGISTRY_CLIENT_NAMES).size).toBe(REGISTRY_CLIENT_NAMES.length);
    const labels = MCP_CLIENT_SPECS.map((spec) => spec.label);
    expect(new Set(labels).size).toBe(labels.length);
    for (const spec of MCP_CLIENT_SPECS) {
      expect(spec.description.length).toBeGreaterThan(20);
      expect(spec.label.length).toBeGreaterThan(0);
    }
  });

  it('marks manual-only clients with no global path and no pickup requirement', () => {
    const manual = MCP_CLIENT_SPECS.filter((spec) => spec.manual);
    expect(manual.map((spec) => spec.name)).toEqual([
      'jetbrains-ai',
      'warp',
      'trae',
      'aider',
      'openhands',
      'gemini-cli',
      'docker-agent',
    ]);
    for (const spec of manual) {
      expect(spec.pickup, `${spec.name} pickup`).toBeNull();
      expect(spec.globalPath, `${spec.name} globalPath`).toBeNull();
      expect(REGISTRY_PICKUP[spec.name]).toBeNull();
    }
  });

  it('covers every registry name with pickup metadata in init', async () => {
    const { ALL_MCP_CLIENT_NAMES, MCP_CLIENT_PICKUP } = await import(
      '../../src/init/mcp-client.js'
    );
    expect([...ALL_MCP_CLIENT_NAMES]).toEqual([...REGISTRY_CLIENT_NAMES]);
    for (const name of REGISTRY_CLIENT_NAMES) {
      expect(name in MCP_CLIENT_PICKUP, `${name} pickup`).toBe(true);
    }
  });
});

describe('new standard mcpServers JSON clients', () => {
  const globalCases: Array<{
    name: (typeof REGISTRY_CLIENT_NAMES)[number];
    file: () => string;
  }> = [
    { name: 'qwen-code', file: () => path.join(fakeHome, '.qwen', 'settings.json') },
    {
      name: 'copilot-cli',
      file: () => path.join(fakeHome, '.copilot', 'mcp-config.json'),
    },
    { name: 'kiro', file: () => path.join(fakeHome, '.kiro', 'settings', 'mcp.json') },
    { name: 'auggie', file: () => path.join(fakeHome, '.augment', 'settings.json') },
    { name: 'omp', file: () => path.join(fakeHome, '.omp', 'agent', 'mcp.json') },
    { name: 'pi', file: () => path.join(fakeHome, '.pi', 'agent', 'mcp.json') },
    { name: 'command-code', file: () => path.join(fakeHome, '.commandcode', 'mcp.json') },
    {
      name: 'roo-code',
      file: () =>
        path.join(
          vscodeUserDir(),
          'globalStorage',
          'rooveterinaryinc.roo-cline',
          'settings',
          'cline_mcp_settings.json',
        ),
    },
    { name: 'amazon-q', file: () => path.join(fakeHome, '.aws', 'amazonq', 'mcp.json') },
  ];

  for (const { name, file } of globalCases) {
    it(`${name}: writes, reports up_to_date, and removes`, () => {
      const target = file();
      expect(getConfigPath(name, projectRoot, 'global')).toBe(target);

      const [step] = configureMcpClients([name], projectRoot, { scope: 'global' });
      expect(step.action).toBe('created');
      expect(step.target).toBe(target);
      const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
      expect(parsed.mcpServers?.trace).toMatchObject({
        command: getLauncherPath(),
        args: ['serve'],
      });
      expect(statusOf(name).status).toBe('up_to_date');

      const [again] = configureMcpClients([name], projectRoot, { scope: 'global' });
      expect(again.action).toBe('already_configured');

      const [removed] = removeMcpClients([name], projectRoot, { scope: 'global' });
      expect(removed.action).toBe('removed');
      expect(statusOf(name).status).toBe('missing');
    });
  }

  it('devin: resolves the platform config dir and keeps other settings', () => {
    const target =
      process.platform === 'win32'
        ? path.join(fakeHome, 'AppData', 'Roaming', 'devin', 'mcp_config.json')
        : path.join(fakeHome, '.config', 'devin', 'mcp_config.json');
    write(target, JSON.stringify({ mcpServers: { other: { command: 'x', args: [] } } }));
    expect(getConfigPath('devin', projectRoot, 'global')).toBe(target);
    configureMcpClients(['devin'], projectRoot, { scope: 'global' });
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.mcpServers.other).toBeDefined();
    expect(parsed.mcpServers.trace.args).toEqual(['serve']);
    expect(statusOf('devin').status).toBe('up_to_date');
  });

  it('preserves unrelated keys in JSONC settings.json (qwen-code)', () => {
    const target = path.join(fakeHome, '.qwen', 'settings.json');
    write(
      target,
      `// Qwen settings\n{\n  "theme": "dark",\n  "mcpServers": { "other": { "command": "x", "args": [] } }\n}\n`,
    );
    configureMcpClients(['qwen-code'], projectRoot, { scope: 'global' });
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.theme).toBe('dark');
    expect(parsed.mcpServers.other).toBeDefined();
    expect(parsed.mcpServers.trace.args).toEqual(['serve']);
    expect(statusOf('qwen-code').status).toBe('up_to_date');
  });

  it('project-scope file paths and cwd rules', () => {
    const projectCases: Array<{
      name: (typeof REGISTRY_CLIENT_NAMES)[number];
      file: string;
      expectsCwd: boolean;
    }> = [
      {
        name: 'qwen-code',
        file: path.join(projectRoot, '.qwen', 'settings.json'),
        expectsCwd: true,
      },
      {
        name: 'kiro',
        file: path.join(projectRoot, '.kiro', 'settings', 'mcp.json'),
        expectsCwd: true,
      },
      {
        name: 'auggie',
        file: path.join(projectRoot, '.augment', 'settings.json'),
        expectsCwd: true,
      },
      {
        name: 'devin',
        file: path.join(projectRoot, '.devin', 'mcp_config.json'),
        expectsCwd: true,
      },
      { name: 'omp', file: path.join(projectRoot, '.omp', 'mcp.json'), expectsCwd: true },
      { name: 'pi', file: path.join(projectRoot, '.pi', 'mcp.json'), expectsCwd: true },
      { name: 'roo-code', file: path.join(projectRoot, '.roo', 'mcp.json'), expectsCwd: true },
      { name: 'amazon-q', file: path.join(projectRoot, '.amazonq', 'mcp.json'), expectsCwd: true },
      { name: 'trae', file: path.join(projectRoot, '.trae', 'mcp.json'), expectsCwd: true },
    ];
    for (const c of projectCases) {
      expect(getConfigPath(c.name, projectRoot, 'project'), `${c.name} path`).toBe(c.file);
      const [step] = configureMcpClients([c.name], projectRoot, { scope: 'project' });
      expect(step.action, `${c.name} action`).toBe('created');
      const entry = JSON.parse(fs.readFileSync(c.file, 'utf-8')).mcpServers.trace;
      expect(entry.command).toBe(getLauncherPath());
      expect(entry.args).toEqual(['serve']);
      if (c.expectsCwd) expect(entry.cwd, `${c.name} cwd`).toBe(projectRoot);
    }
  });
});

describe('OpenCode v2 and MiMo Code', () => {
  it('writes under mcp.servers when the file already uses the v2 shape', () => {
    const target = path.join(fakeHome, '.config', 'opencode', 'opencode.jsonc');
    write(
      target,
      `// opencode v2\n{\n  "mcp": {\n    "servers": {\n      "exa": { "type": "remote", "url": "https://x" }\n    }\n  }\n}\n`,
    );
    const [step] = configureMcpClients(['opencode'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8').replace(/^\s*\/\/.*$/gm, ''));
    expect(parsed.mcp.servers.trace).toEqual({
      type: 'local',
      command: [getLauncherPath(), 'serve'],
      enabled: true,
    });
    expect(parsed.mcp.servers.exa).toEqual({ type: 'remote', url: 'https://x' });
    expect(parsed.mcp.trace).toBeUndefined();
    expect(statusOf('opencode').status).toBe('up_to_date');
    expect(configureMcpClients(['opencode'], projectRoot, { scope: 'global' })[0].action).toBe(
      'already_configured',
    );
    removeMcpClients(['opencode'], projectRoot, { scope: 'global' });
    const after = JSON.parse(fs.readFileSync(target, 'utf-8').replace(/^\s*\/\/.*$/gm, ''));
    expect(after.mcp.servers.trace).toBeUndefined();
    expect(after.mcp.servers.exa).toBeDefined();
    expect(statusOf('opencode').status).toBe('missing');
  });

  it('migrates a leftover v1 mcp.trace on a v2 file instead of reporting up_to_date', () => {
    const target = path.join(fakeHome, '.config', 'opencode', 'opencode.json');
    write(
      target,
      JSON.stringify({
        mcp: {
          trace: { type: 'local', command: ['/old/trace', 'serve'], enabled: true },
          servers: { exa: { type: 'remote', url: 'https://x' } },
        },
      }),
    );
    expect(statusOf('opencode').status).toBe('stale');
    const [step] = configureMcpClients(['opencode'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.mcp.trace).toBeUndefined();
    expect(parsed.mcp.servers.trace).toEqual({
      type: 'local',
      command: [getLauncherPath(), 'serve'],
      enabled: true,
    });
    expect(parsed.mcp.servers.exa).toEqual({ type: 'remote', url: 'https://x' });
    expect(statusOf('opencode').status).toBe('up_to_date');
  });

  it('rewrites when both v2 trace and a stray v1 mcp.trace exist', () => {
    const target = path.join(fakeHome, '.config', 'opencode', 'opencode.json');
    const entry = { type: 'local', command: [getLauncherPath(), 'serve'], enabled: true };
    write(target, JSON.stringify({ mcp: { trace: entry, servers: { trace: entry } } }));
    const status = statusOf('opencode');
    expect(status.status).toBe('stale');
    expect(status.staleReason).toBe('legacy-key');
    const [step] = configureMcpClients(['opencode'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.mcp.trace).toBeUndefined();
    expect(parsed.mcp.servers.trace).toEqual(entry);
    expect(statusOf('opencode').status).toBe('up_to_date');
  });

  it('mimo-code: migrates a v1-only entry in a file that already has mcp.servers', () => {
    const target = path.join(fakeHome, '.config', 'mimocode', 'mimocode.jsonc');
    write(
      target,
      JSON.stringify({
        mcp: {
          trace: { type: 'local', command: ['/old', 'serve'], enabled: true },
          servers: { other: { type: 'local', command: ['node'], enabled: true } },
        },
      }),
    );
    expect(statusOf('mimo-code').status).toBe('stale');
    const [step] = configureMcpClients(['mimo-code'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.mcp.trace).toBeUndefined();
    expect(parsed.mcp.servers.trace).toEqual({
      type: 'local',
      command: [getLauncherPath(), 'serve'],
      enabled: true,
    });
    expect(parsed.mcp.servers.other).toBeDefined();
  });

  it('removes both v1 and v2 keys from a mixed file', () => {
    const target = path.join(fakeHome, '.config', 'opencode', 'opencode.json');
    write(
      target,
      JSON.stringify({
        mcp: {
          trace: { type: 'local', command: ['x', 'serve'], enabled: true },
          'trace-mcp': { type: 'local', command: ['y', 'serve'], enabled: true },
          servers: {
            trace: { type: 'local', command: ['x', 'serve'], enabled: true },
            'trace-mcp': { type: 'local', command: ['y', 'serve'], enabled: true },
            other: { type: 'remote', url: 'https://x' },
          },
        },
      }),
    );
    const [step] = removeMcpClients(['opencode'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('removed');
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.mcp.trace).toBeUndefined();
    expect(parsed.mcp['trace-mcp']).toBeUndefined();
    expect(parsed.mcp.servers.trace).toBeUndefined();
    expect(parsed.mcp.servers['trace-mcp']).toBeUndefined();
    expect(parsed.mcp.servers.other).toBeDefined();
  });

  it('mimo-code: writes mimocode.jsonc with the mcp map and no cwd in a project', () => {
    const globalFile = path.join(fakeHome, '.config', 'mimocode', 'mimocode.jsonc');
    expect(getConfigPath('mimo-code', projectRoot, 'global')).toBe(globalFile);
    configureMcpClients(['mimo-code'], projectRoot, { scope: 'global' });
    const parsed = JSON.parse(fs.readFileSync(globalFile, 'utf-8'));
    expect(parsed.mcp.trace.type).toBe('local');
    expect(parsed.mcp.trace.command).toEqual([getLauncherPath(), 'serve']);
    expect(statusOf('mimo-code').status).toBe('up_to_date');

    const projectFile = path.join(projectRoot, '.mimocode', 'mimocode.jsonc');
    configureMcpClients(['mimo-code'], projectRoot, { scope: 'project' });
    const projectEntry = JSON.parse(fs.readFileSync(projectFile, 'utf-8')).mcp.trace;
    expect(projectEntry.cwd).toBeUndefined();
    expect(statusOf('mimo-code', 'project').status).toBe('up_to_date');
  });
});

describe('Grok CLI (TOML)', () => {
  it('writes [mcp_servers.trace] globally and in a project without cwd', () => {
    const globalFile = path.join(fakeHome, '.grok', 'config.toml');
    const [step] = configureMcpClients(['grok'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('created');
    expect(step.target).toBe(globalFile);
    const content = fs.readFileSync(globalFile, 'utf-8');
    expect(content).toContain('[mcp_servers.trace]');
    expect(content).toContain(`command = "${getLauncherPath()}"`);
    expect(content).toContain('args = ["serve"]');
    expect(content).not.toContain('cwd =');
    expect(statusOf('grok').status).toBe('up_to_date');
    expect(configureMcpClients(['grok'], projectRoot, { scope: 'global' })[0].action).toBe(
      'already_configured',
    );

    const projectFile = path.join(projectRoot, '.grok', 'config.toml');
    configureMcpClients(['grok'], projectRoot, { scope: 'project' });
    const projectContent = fs.readFileSync(projectFile, 'utf-8');
    expect(projectContent).toContain('[mcp_servers.trace]');
    expect(projectContent).not.toContain('cwd =');

    removeMcpClients(['grok'], projectRoot, { scope: 'global' });
    expect(statusOf('grok').status).toBe('missing');
    expect(removeMcpClients(['grok'], projectRoot, { scope: 'global' })[0].action).toBe(
      'already_absent',
    );
  });
});

describe('Mistral Vibe (TOML [[mcp_servers]])', () => {
  it('appends the trace array table, preserves other blocks, and removes only trace', () => {
    const target = path.join(fakeHome, '.vibe', 'config.toml');
    write(
      target,
      [
        'model = "devstral"',
        '',
        '[[mcp_servers]]',
        'name = "other"',
        'transport = "stdio"',
        'command = "/bin/other"',
        'args = []',
        '',
      ].join('\n'),
    );
    const [step] = configureMcpClients(['vibe'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const content = fs.readFileSync(target, 'utf-8');
    expect(content).toContain('model = "devstral"');
    expect(content).toContain('name = "other"');
    expect(content).toContain('[[mcp_servers]]\nname = "trace"\ntransport = "stdio"');
    expect(content).toContain(`command = "${getLauncherPath()}"`);
    expect(content).toContain('args = ["serve"]');
    expect(statusOf('vibe').status).toBe('up_to_date');
    expect(configureMcpClients(['vibe'], projectRoot, { scope: 'global' })[0].action).toBe(
      'already_configured',
    );

    const [removed] = removeMcpClients(['vibe'], projectRoot, { scope: 'global' });
    expect(removed.action).toBe('removed');
    const after = fs.readFileSync(target, 'utf-8');
    expect(after).toContain('name = "other"');
    expect(after).toContain('model = "devstral"');
    expect(after).not.toContain('name = "trace"');
    expect(statusOf('vibe').status).toBe('missing');
  });

  it('reports a legacy trace-mcp block as stale and migrates it on write', () => {
    const target = path.join(fakeHome, '.vibe', 'config.toml');
    write(
      target,
      [
        '[[mcp_servers]]',
        'name = "trace-mcp"',
        'transport = "stdio"',
        'command = "/old/trace-mcp"',
        'args = ["serve"]',
        '',
      ].join('\n'),
    );
    const status = statusOf('vibe');
    expect(status.status).toBe('stale');
    expect(status.staleReason).toBe('legacy-key');
    configureMcpClients(['vibe'], projectRoot, { scope: 'global' });
    const content = fs.readFileSync(target, 'utf-8');
    expect(content).not.toContain('name = "trace-mcp"');
    expect(content).toContain('name = "trace"');
    expect(statusOf('vibe').status).toBe('up_to_date');
  });

  it('project file lives at .vibe/config.toml and omits cwd', () => {
    const target = path.join(projectRoot, '.vibe', 'config.toml');
    configureMcpClients(['vibe'], projectRoot, { scope: 'project' });
    const content = fs.readFileSync(target, 'utf-8');
    expect(content).toContain('name = "trace"');
    expect(content).not.toContain('cwd =');
  });
});

describe('Goose (YAML extensions map)', () => {
  it('writes extensions.trace as a stdio extension and preserves other config', () => {
    const target = goosePath();
    write(target, 'GOOSE_PROVIDER: anthropic\n# keep this comment\n');
    const [step] = configureMcpClients(['goose'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const raw = fs.readFileSync(target, 'utf-8');
    expect(raw).toContain('# keep this comment');
    const parsed = YAMLParse(raw);
    expect(parsed.GOOSE_PROVIDER).toBe('anthropic');
    expect(parsed.extensions.trace).toMatchObject({
      type: 'stdio',
      name: 'trace',
      enabled: true,
      cmd: getLauncherPath(),
      args: ['serve'],
      timeout: 300,
    });
    expect(statusOf('goose').status).toBe('up_to_date');
    expect(configureMcpClients(['goose'], projectRoot, { scope: 'global' })[0].action).toBe(
      'already_configured',
    );

    const [removed] = removeMcpClients(['goose'], projectRoot, { scope: 'global' });
    expect(removed.action).toBe('removed');
    const afterRaw = fs.readFileSync(target, 'utf-8');
    expect(afterRaw).toContain('# keep this comment');
    expect(YAMLParse(afterRaw).extensions?.trace).toBeUndefined();
    expect(statusOf('goose').status).toBe('missing');
  });

  it('writes a fresh config.yaml with extensions.trace', () => {
    const target = goosePath();
    const [step] = configureMcpClients(['goose'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('created');
    const parsed = YAMLParse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.extensions.trace.cmd).toBe(getLauncherPath());
  });
});

describe('Crush (legacy JSON mcp map)', () => {
  it('writes ~/.config/crush/crush.json, preserves other keys, and removes', () => {
    const target = path.join(fakeHome, '.config', 'crush', 'crush.json');
    write(
      target,
      JSON.stringify({
        providers: { x: { api_key: 'k' } },
        mcp: { other: { type: 'stdio', command: 'y', args: [] } },
      }),
    );
    const [step] = configureMcpClients(['crush'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.providers.x.api_key).toBe('k');
    expect(parsed.mcp.other).toBeDefined();
    expect(parsed.mcp.trace).toEqual({
      type: 'stdio',
      command: getLauncherPath(),
      args: ['serve'],
    });
    expect(statusOf('crush').status).toBe('up_to_date');

    removeMcpClients(['crush'], projectRoot, { scope: 'global' });
    const after = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(after.mcp.trace).toBeUndefined();
    expect(after.mcp.other).toBeDefined();
    expect(statusOf('crush').status).toBe('missing');
  });

  it('project scope prefers an existing .crush.json and has no cwd', () => {
    const legacyCrush = path.join(projectRoot, '.crush.json');
    write(legacyCrush, JSON.stringify({ mcp: {} }));
    expect(getConfigPath('crush', projectRoot, 'project')).toBe(legacyCrush);
    configureMcpClients(['crush'], projectRoot, { scope: 'project' });
    const entry = JSON.parse(fs.readFileSync(legacyCrush, 'utf-8')).mcp.trace;
    expect(entry.type).toBe('stdio');
    expect(entry.cwd).toBeUndefined();
    expect(statusOf('crush', 'project').status).toBe('up_to_date');
  });
});

describe('Muse Code (settings.json with schema_version)', () => {
  it('adds schema_version: 1 and mcpServers, preserves existing settings, and removes', () => {
    const target = path.join(fakeHome, '.config', 'muse', 'settings.json');
    write(
      target,
      JSON.stringify({
        theme: 'dark',
        mcpServers: { other: { command: 'x', args: [] } },
      }),
    );
    const [step] = configureMcpClients(['muse'], projectRoot, { scope: 'global' });
    expect(step.action).toBe('updated');
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.schema_version).toBe(1);
    expect(parsed.theme).toBe('dark');
    expect(parsed.mcpServers.other).toBeDefined();
    expect(parsed.mcpServers.trace).toMatchObject({
      command: getLauncherPath(),
      args: ['serve'],
    });
    expect(statusOf('muse').status).toBe('up_to_date');

    removeMcpClients(['muse'], projectRoot, { scope: 'global' });
    const after = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(after.schema_version).toBe(1);
    expect(after.theme).toBe('dark');
    expect(after.mcpServers.other).toBeDefined();
    expect(after.mcpServers.trace).toBeUndefined();
    expect(statusOf('muse').status).toBe('missing');
  });

  it('creates a new file with schema_version: 1', () => {
    const target = path.join(fakeHome, '.config', 'muse', 'settings.json');
    configureMcpClients(['muse'], projectRoot, { scope: 'global' });
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.schema_version).toBe(1);
    expect(parsed.mcpServers.trace.args).toEqual(['serve']);
  });

  it('migrates a legacy mcp_servers trace entry to mcpServers', () => {
    const target = path.join(fakeHome, '.config', 'muse', 'settings.json');
    write(
      target,
      JSON.stringify({
        schema_version: 1,
        mcp_servers: { trace: { transport: 'stdio', command: '/old/x', args: ['serve'] } },
      }),
    );
    expect(statusOf('muse').status).toBe('stale');
    configureMcpClients(['muse'], projectRoot, { scope: 'global' });
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.mcp_servers.trace).toBeUndefined();
    expect(parsed.mcpServers.trace.command).toBe(getLauncherPath());
    expect(statusOf('muse').status).toBe('up_to_date');
  });
});

describe('Trae and manual-only clients', () => {
  it('trae: global is manual, project .trae/mcp.json is one-click', () => {
    expect(getConfigPath('trae', projectRoot, 'global')).toBeNull();
    expect(statusOf('trae').status).toBe('unmanageable');
    const [globalStep] = configureMcpClients(['trae'], projectRoot, { scope: 'global' });
    expect(globalStep.action).toBe('skipped');
    expect(globalStep.detail).toMatch(/Trae/);

    const target = path.join(projectRoot, '.trae', 'mcp.json');
    const [projectStep] = configureMcpClients(['trae'], projectRoot, { scope: 'project' });
    expect(projectStep.action).toBe('created');
    expect(projectStep.target).toBe(target);
    const parsed = JSON.parse(fs.readFileSync(target, 'utf-8'));
    expect(parsed.mcpServers.trace.args).toEqual(['serve']);
    expect(statusOf('trae', 'project').status).toBe('up_to_date');
    removeMcpClients(['trae'], projectRoot, { scope: 'project' });
    expect(statusOf('trae', 'project').status).toBe('missing');
  });

  for (const name of [
    'jetbrains-ai',
    'warp',
    'aider',
    'openhands',
    'gemini-cli',
    'docker-agent',
  ] as const) {
    it(`${name}: never pretends to write a config file`, () => {
      expect(getConfigPath(name, projectRoot, 'global')).toBeNull();
      expect(statusOf(name).status).toBe('unmanageable');
      const [configure] = configureMcpClients([name], projectRoot, { scope: 'global' });
      expect(configure.action).toBe('skipped');
      expect(configure.detail).toBeTruthy();
      const [remove] = removeMcpClients([name], projectRoot, { scope: 'global' });
      expect(remove.action).toBe('skipped');
    });
  }

  it('gemini-cli does not write the deprecated ~/.gemini/settings.json', () => {
    configureMcpClients(['gemini-cli'], projectRoot, { scope: 'global' });
    expect(fs.existsSync(path.join(fakeHome, '.gemini', 'settings.json'))).toBe(false);
  });
});

describe('Windsurf config path', () => {
  it('uses ~/.codeium/windsurf/mcp_config.json when present', () => {
    const codeium = path.join(fakeHome, '.codeium', 'windsurf', 'mcp_config.json');
    write(codeium, JSON.stringify({ mcpServers: { other: { command: 'x', args: [] } } }));
    expect(getConfigPath('windsurf', projectRoot, 'global')).toBe(codeium);
    const [step] = configureMcpClients(['windsurf'], projectRoot, { scope: 'global' });
    expect(step.target).toBe(codeium);
    const parsed = JSON.parse(fs.readFileSync(codeium, 'utf-8'));
    expect(parsed.mcpServers.other).toBeDefined();
    expect(parsed.mcpServers.trace.args).toEqual(['serve']);
    expect(fs.existsSync(path.join(fakeHome, '.windsurf', 'mcp.json'))).toBe(false);
    expect(statusOf('windsurf').status).toBe('up_to_date');
  });

  it('keeps the legacy ~/.windsurf/mcp.json path when that is the only file', () => {
    const legacy = path.join(fakeHome, '.windsurf', 'mcp.json');
    write(legacy, JSON.stringify({ mcpServers: {} }));
    expect(getConfigPath('windsurf', projectRoot, 'global')).toBe(legacy);
    configureMcpClients(['windsurf'], projectRoot, { scope: 'global' });
    expect(JSON.parse(fs.readFileSync(legacy, 'utf-8')).mcpServers.trace).toBeDefined();
    expect(fs.existsSync(path.join(fakeHome, '.codeium', 'windsurf', 'mcp_config.json'))).toBe(
      false,
    );
  });
});

function YAMLParse(raw: string): Record<string, any> {
  return YAML.parse(raw) as Record<string, any>;
}
