/**
 * App detector coverage for the registry's new clients and formats — the
 * desktop app's fallback detection path must agree with init about where
 * each client keeps its config and whether trace is wired in.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { detectMcpClients } from '../mcp-detector';

let home: string;
let projectRoot: string;

beforeEach(() => {
  home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-detector-registry-'));
  projectRoot = path.join(home, 'project');
  fs.mkdirSync(projectRoot, { recursive: true });
  vi.stubEnv('XDG_CONFIG_HOME', '');
  vi.stubEnv('COPILOT_HOME', '');
  vi.stubEnv('VIBE_HOME', '');
  vi.stubEnv('HERMES_HOME', '');
  vi.stubEnv('AUTOHAND_HOME', '');
  vi.stubEnv('CODEWHALE_MCP_CONFIG', '');
  vi.stubEnv('DEEPSEEK_MCP_CONFIG', '');
  vi.stubEnv('APPDATA', path.join(home, 'AppData', 'Roaming'));
  vi.stubEnv('PATH', path.join(home, 'empty-path'));
  vi.stubEnv('AO_INSTALL_BIN_DIR', '');
  vi.stubEnv('TRACE_MCP_AO_BIN', '');
  vi.stubEnv('AO_DATA_DIR', path.join(home, '.ao', 'data'));
});

afterEach(() => {
  vi.unstubAllEnvs();
  fs.rmSync(home, { recursive: true, force: true });
});

function write(file: string, content: string): string {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content, 'utf-8');
  return file;
}

function detect(name: string) {
  return detectMcpClients(undefined, home).find((c) => c.name === name);
}

const TRACE_SERVERS = JSON.stringify({
  mcpServers: { trace: { command: '/x/trace', args: ['serve'] } },
});

describe('new standard JSON clients', () => {
  it('detects qwen-code at ~/.qwen/settings.json', () => {
    const file = write(path.join(home, '.qwen', 'settings.json'), TRACE_SERVERS);
    expect(detect('qwen-code')).toEqual({
      name: 'qwen-code',
      configPath: file,
      hasTraceMcp: true,
    });
  });

  it('detects legacy trace-mcp keys too', () => {
    write(
      path.join(home, '.kiro', 'settings', 'mcp.json'),
      JSON.stringify({ mcpServers: { 'trace-mcp': { command: '/x', args: ['serve'] } } }),
    );
    expect(detect('kiro')?.hasTraceMcp).toBe(true);
  });

  it('detects copilot-cli at ~/.copilot/mcp-config.json', () => {
    const file = write(path.join(home, '.copilot', 'mcp-config.json'), TRACE_SERVERS);
    expect(detect('copilot-cli')?.configPath).toBe(file);
    expect(detect('copilot-cli')?.hasTraceMcp).toBe(true);
  });

  it('reports false for an unconfigured file', () => {
    write(path.join(home, '.augment', 'settings.json'), JSON.stringify({ mcpServers: {} }));
    expect(detect('auggie')).toEqual({
      name: 'auggie',
      configPath: path.join(home, '.augment', 'settings.json'),
      hasTraceMcp: false,
    });
  });

  it('detects omp / pi / command-code / amazon-q / devin paths', () => {
    write(path.join(home, '.omp', 'agent', 'mcp.json'), TRACE_SERVERS);
    write(path.join(home, '.pi', 'agent', 'mcp.json'), TRACE_SERVERS);
    write(path.join(home, '.commandcode', 'mcp.json'), TRACE_SERVERS);
    write(path.join(home, '.aws', 'amazonq', 'mcp.json'), TRACE_SERVERS);
    const devinPath =
      process.platform === 'win32'
        ? path.join(home, 'AppData', 'Roaming', 'devin', 'mcp_config.json')
        : path.join(home, '.config', 'devin', 'mcp_config.json');
    write(devinPath, TRACE_SERVERS);
    for (const name of ['omp', 'pi', 'command-code', 'amazon-q', 'devin']) {
      expect(detect(name)?.hasTraceMcp, `${name} should be detected`).toBe(true);
    }
  });
});

describe('dedicated format clients', () => {
  it('detects grok TOML [mcp_servers.trace]', () => {
    const file = write(
      path.join(home, '.grok', 'config.toml'),
      '[mcp_servers.trace]\ncommand = "/x/trace"\nargs = ["serve"]\n',
    );
    expect(detect('grok')).toEqual({ name: 'grok', configPath: file, hasTraceMcp: true });
  });

  it('detects vibe [[mcp_servers]] blocks by name', () => {
    const file = write(
      path.join(home, '.vibe', 'config.toml'),
      'model = "x"\n\n[[mcp_servers]]\nname = "trace"\ntransport = "stdio"\ncommand = "/x"\nargs = ["serve"]\n',
    );
    expect(detect('vibe')).toEqual({ name: 'vibe', configPath: file, hasTraceMcp: true });
  });

  it('does not treat another vibe block as trace', () => {
    write(
      path.join(home, '.vibe', 'config.toml'),
      '[[mcp_servers]]\nname = "other"\ntransport = "stdio"\ncommand = "/x"\n',
    );
    expect(detect('vibe')?.hasTraceMcp).toBe(false);
  });

  it('detects goose YAML extensions.trace', () => {
    const gooseFile =
      process.platform === 'win32'
        ? path.join(home, 'AppData', 'Roaming', 'Block', 'goose', 'config', 'config.yaml')
        : path.join(home, '.config', 'goose', 'config.yaml');
    write(
      gooseFile,
      'GOOSE_PROVIDER: anthropic\nextensions:\n  trace:\n    type: stdio\n    cmd: /x\n    args:\n      - serve\n',
    );
    expect(detect('goose')).toEqual({
      name: 'goose',
      configPath: gooseFile,
      hasTraceMcp: true,
    });
  });

  it('detects crush legacy JSON mcp.trace', () => {
    const file = write(
      path.join(home, '.config', 'crush', 'crush.json'),
      JSON.stringify({ mcp: { trace: { type: 'stdio', command: '/x', args: ['serve'] } } }),
    );
    expect(detect('crush')).toEqual({ name: 'crush', configPath: file, hasTraceMcp: true });
  });

  it('detects muse mcpServers (and legacy mcp_servers) with schema_version', () => {
    const file = write(
      path.join(home, '.config', 'muse', 'settings.json'),
      JSON.stringify({
        schema_version: 1,
        mcpServers: { trace: { command: '/x', args: ['serve'] } },
      }),
    );
    expect(detect('muse')).toEqual({ name: 'muse', configPath: file, hasTraceMcp: true });
  });

  it('detects mastra-code standard mcpServers and memcode user-scope file', () => {
    const mastra = write(path.join(home, '.mastracode', 'mcp.json'), TRACE_SERVERS);
    const memcode = write(path.join(home, '.memcode', 'mcp.json'), TRACE_SERVERS);
    expect(detect('mastra-code')).toEqual({
      name: 'mastra-code',
      configPath: mastra,
      hasTraceMcp: true,
    });
    expect(detect('memcode')).toEqual({
      name: 'memcode',
      configPath: memcode,
      hasTraceMcp: true,
    });
  });

  it('detects open-interpreter TOML [mcp_servers.trace]', () => {
    const file = write(
      path.join(home, '.openinterpreter', 'config.toml'),
      '[mcp_servers.trace]\ncommand = "/x/trace"\nargs = ["serve"]\n',
    );
    expect(detect('open-interpreter')).toEqual({
      name: 'open-interpreter',
      configPath: file,
      hasTraceMcp: true,
    });
  });

  it('detects codewhale servers and its mcpServers alias', () => {
    const file = write(
      path.join(home, '.codewhale', 'mcp.json'),
      JSON.stringify({ servers: { trace: { command: '/x/trace', args: ['serve'] } } }),
    );
    expect(detect('codewhale')).toEqual({ name: 'codewhale', configPath: file, hasTraceMcp: true });
    write(
      file,
      JSON.stringify({
        mcpServers: { 'trace-mcp': { command: '/x/trace-mcp', args: ['serve'] } },
      }),
    );
    expect(detect('codewhale')?.hasTraceMcp).toBe(true);
  });

  it('detects autohand mcp.servers array entries by name', () => {
    const file = write(
      path.join(home, '.autohand', 'config.json'),
      JSON.stringify({
        mcp: {
          servers: [
            { name: 'other', transport: 'stdio', command: '/x/other', args: [] },
            { name: 'trace', transport: 'stdio', command: '/x/trace', args: ['serve'] },
          ],
        },
      }),
    );
    expect(detect('autohand')).toEqual({ name: 'autohand', configPath: file, hasTraceMcp: true });
    write(
      file,
      JSON.stringify({
        mcp: { servers: [{ name: 'trace-mcp', transport: 'stdio', command: '/x/old', args: [] }] },
      }),
    );
    expect(detect('autohand')?.hasTraceMcp).toBe(true);
    write(
      file,
      JSON.stringify({
        mcp: { servers: [{ name: 'other', transport: 'stdio', command: '/x/other', args: [] }] },
      }),
    );
    expect(detect('autohand')?.hasTraceMcp).toBe(false);
  });

  it('detects opencode v2 mcp.servers.trace', () => {
    const file = write(
      path.join(home, '.config', 'opencode', 'opencode.jsonc'),
      JSON.stringify({
        mcp: { servers: { trace: { type: 'local', command: ['/x', 'serve'] } } },
      }),
    );
    expect(detect('opencode')).toEqual({ name: 'opencode', configPath: file, hasTraceMcp: true });
  });

  it('detects mimo-code at ~/.config/mimocode/mimocode.jsonc', () => {
    const file = write(
      path.join(home, '.config', 'mimocode', 'mimocode.jsonc'),
      JSON.stringify({ mcp: { trace: { type: 'local', command: ['/x', 'serve'] } } }),
    );
    expect(detect('mimo-code')).toEqual({
      name: 'mimo-code',
      configPath: file,
      hasTraceMcp: true,
    });
  });
});

describe('project-scope and manual clients', () => {
  it('detects trae from project .trae/mcp.json only', () => {
    write(path.join(projectRoot, '.trae', 'mcp.json'), TRACE_SERVERS);
    const found = detectMcpClients(projectRoot, home).find((c) => c.name === 'trae');
    expect(found).toEqual({
      name: 'trae',
      configPath: path.join(projectRoot, '.trae', 'mcp.json'),
      hasTraceMcp: true,
    });
  });

  it('detects opencode project opencode.json when no global file exists', () => {
    const file = write(path.join(projectRoot, 'opencode.json'), TRACE_SERVERS);
    const found = detectMcpClients(projectRoot, home).find((c) => c.name === 'opencode');
    expect(found?.configPath).toBe(file);
    expect(found?.hasTraceMcp).toBe(false);
  });

  it('never reports manual-only clients as detected files', () => {
    write(
      path.join(home, '.gemini', 'settings.json'),
      JSON.stringify({ mcpServers: { trace: { command: '/x', args: ['serve'] } } }),
    );
    write(path.join(home, '.openhands', 'settings.json'), TRACE_SERVERS);
    const found = detectMcpClients(undefined, home);
    for (const name of ['gemini-cli', 'openhands', 'aider', 'docker-agent']) {
      expect(found.some((c) => c.name === name), `${name} must stay manual`).toBe(false);
    }
  });
});

describe('Windsurf / Roo Code paths', () => {
  it('detects windsurf at ~/.codeium/windsurf/mcp_config.json', () => {
    const file = write(path.join(home, '.codeium', 'windsurf', 'mcp_config.json'), TRACE_SERVERS);
    expect(detect('windsurf')).toEqual({ name: 'windsurf', configPath: file, hasTraceMcp: true });
  });

  it('detects roo-code at the VS Code globalStorage path', () => {
    const userDir =
      process.platform === 'darwin'
        ? path.join(home, 'Library', 'Application Support', 'Code', 'User')
        : process.platform === 'win32'
          ? path.join(home, 'AppData', 'Roaming', 'Code', 'User')
          : path.join(home, '.config', 'Code', 'User');
    const file = write(
      path.join(userDir, 'globalStorage', 'rooveterinaryinc.roo-cline', 'settings', 'cline_mcp_settings.json'),
      TRACE_SERVERS,
    );
    expect(detect('roo-code')).toEqual({
      name: 'roo-code',
      configPath: file,
      hasTraceMcp: true,
    });
  });
});
