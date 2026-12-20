import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { detectMcpClients } from '../mcp-detector';

let home: string;

function writeAmpSettings(content: string): void {
  const dir = path.join(home, '.config', 'amp');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'settings.jsonc'), content, 'utf-8');
}

function ampClient() {
  return detectMcpClients(undefined, home).find((c) => c.name === 'amp');
}

beforeEach(() => {
  home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-detector-'));
  // Zed honors $XDG_CONFIG_HOME on Linux — pin it empty so the user path
  // resolves to the sandbox default no matter what the CI host exports.
  // Without this the zed rows below vanish on hosts that export XDG.
  vi.stubEnv('XDG_CONFIG_HOME', '');
  // Zed resolves %APPDATA%\Zed on Windows — sandbox it so a Windows run
  // never touches the real roaming profile (same TRA-73 lesson as the
  // root suite's APPDATA stub).
  vi.stubEnv('APPDATA', path.join(home, 'AppData', 'Roaming'));
  // Never let a real Orchestrator install in the host PATH be executed by a
  // detector test; individual tests opt in with their own fake bin dir.
  vi.stubEnv('PATH', path.join(home, 'empty-path'));
  vi.stubEnv('AO_INSTALL_BIN_DIR', '');
  vi.stubEnv('TRACE_MCP_AO_BIN', '');
  vi.stubEnv('AO_DATA_DIR', path.join(home, '.ao', 'data'));
});

function fakeAo(binDir: string, connectors: unknown[]): string {
  fs.mkdirSync(binDir, { recursive: true });
  const scriptPath = path.join(binDir, 'fake-ao.cjs');
  fs.writeFileSync(
    scriptPath,
    `process.stdout.write(${JSON.stringify(JSON.stringify({ connectors }))});\n`,
  );
  if (process.platform === 'win32') {
    const binPath = path.join(binDir, 'ao.cmd');
    fs.writeFileSync(binPath, `@"${process.execPath}" "${scriptPath}" %*\r\n`);
    return binPath;
  }
  const binPath = path.join(binDir, 'ao');
  fs.writeFileSync(
    binPath,
    `#!/bin/sh\nexec '${process.execPath.replace(/'/g, `'\\''`)}' '${scriptPath.replace(/'/g, `'\\''`)}' "$@"\n`,
    { mode: 0o755 },
  );
  fs.chmodSync(binPath, 0o755);
  return binPath;
}

function zedUserDir(): string {
  if (process.platform === 'win32') {
    return path.join(home, 'AppData', 'Roaming', 'Zed');
  }
  return path.join(home, '.config', 'zed');
}

afterEach(() => {
  vi.unstubAllEnvs();
  fs.rmSync(home, { recursive: true, force: true });
});

it('reads a configured amp.mcpServers entry out of JSONC with comments', () => {
  writeAmpSettings(`{
  // Sourcegraph AMP settings
  "amp.mcpServers": {
    "trace-mcp": { "command": "trace-mcp", "args": ["serve"] }
  }
}
`);
  expect(ampClient()).toEqual({
    name: 'amp',
    configPath: path.join(home, '.config', 'amp', 'settings.jsonc'),
    hasTraceMcp: true,
  });
});

it('does not count a commented-out entry as a configured server', () => {
  writeAmpSettings(`{
  // "amp.mcpServers": { "trace-mcp": { "command": "trace-mcp" } }
  "amp.notifications.enabled": true
}
`);
  expect(ampClient()?.hasTraceMcp).toBe(false);
});

it('does not count a mention of the key inside a string value', () => {
  writeAmpSettings(`{
  "amp.note": "amp.mcpServers is where trace-mcp would go"
}
`);
  expect(ampClient()?.hasTraceMcp).toBe(false);
});

it('ignores legacy ~/.gemini/settings.json (deprecated Gemini CLI, TRA-1931)', () => {
  fs.mkdirSync(path.join(home, '.gemini'), { recursive: true });
  fs.writeFileSync(
    path.join(home, '.gemini', 'settings.json'),
    JSON.stringify({ mcpServers: { trace: { command: 'x', args: ['serve'] } } }),
    'utf-8',
  );
  const clients = detectMcpClients(undefined, home);
  expect(clients.some((c) => c.configPath.endsWith(path.join('.gemini', 'settings.json')))).toBe(
    false,
  );
  expect(clients.find((c) => c.name === 'antigravity')).toBeUndefined();
});

it('detects antigravity at ~/.gemini/config/mcp_config.json (TRA-1659)', () => {
  fs.mkdirSync(path.join(home, '.gemini', 'config'), { recursive: true });
  fs.writeFileSync(
    path.join(home, '.gemini', 'config', 'mcp_config.json'),
    JSON.stringify({ mcpServers: { trace: { command: 'x', args: ['serve'] } } }),
    'utf-8',
  );
  const clients = detectMcpClients(undefined, home);
  expect(clients.find((c) => c.name === 'antigravity')?.hasTraceMcp).toBe(true);
});

it('detects minimax-code at ~/.minimax/mcp.json (TRA-1670)', () => {
  fs.mkdirSync(path.join(home, '.minimax'), { recursive: true });
  fs.writeFileSync(
    path.join(home, '.minimax', 'mcp.json'),
    JSON.stringify({ mcpServers: { trace: { command: 'x', args: ['serve'] } } }),
    'utf-8',
  );
  expect(
    detectMcpClients(undefined, home).find((c) => c.name === 'minimax-code'),
  ).toEqual({
    name: 'minimax-code',
    configPath: path.join(home, '.minimax', 'mcp.json'),
    hasTraceMcp: true,
  });
});

it('detects minimax-code at the legacy ~/.mavis path, primary winning when both exist (TRA-1670)', () => {
  fs.mkdirSync(path.join(home, '.mavis', 'mcp'), { recursive: true });
  fs.writeFileSync(
    path.join(home, '.mavis', 'mcp', 'mcp.json'),
    JSON.stringify({ mcpServers: { trace: { command: 'x', args: ['serve'] } } }),
    'utf-8',
  );
  const legacyOnly = detectMcpClients(undefined, home).filter((c) => c.name === 'minimax-code');
  expect(legacyOnly).toHaveLength(1);
  expect(legacyOnly[0].configPath).toBe(path.join(home, '.mavis', 'mcp', 'mcp.json'));

  fs.mkdirSync(path.join(home, '.minimax'), { recursive: true });
  fs.writeFileSync(
    path.join(home, '.minimax', 'mcp.json'),
    JSON.stringify({ mcpServers: {} }),
    'utf-8',
  );
  const both = detectMcpClients(undefined, home).filter((c) => c.name === 'minimax-code');
  expect(both).toHaveLength(1);
  expect(both[0].configPath).toBe(path.join(home, '.minimax', 'mcp.json'));
});

it('detects zed at the user settings.json via context_servers (TRA-1658)', () => {
  fs.mkdirSync(zedUserDir(), { recursive: true });
  fs.writeFileSync(
    path.join(zedUserDir(), 'settings.json'),
    JSON.stringify({
      context_servers: { trace: { source: 'custom', command: 'x', args: ['serve'] } },
    }),
    'utf-8',
  );
  expect(detectMcpClients(undefined, home).find((c) => c.name === 'zed')).toEqual({
    name: 'zed',
    configPath: path.join(zedUserDir(), 'settings.json'),
    hasTraceMcp: true,
  });
});

it('does not read mcpServers as a zed entry (TRA-1658)', () => {
  fs.mkdirSync(zedUserDir(), { recursive: true });
  fs.writeFileSync(
    path.join(zedUserDir(), 'settings.json'),
    JSON.stringify({ mcpServers: { trace: { command: 'x', args: ['serve'] } } }),
    'utf-8',
  );
  expect(
    detectMcpClients(undefined, home).find((c) => c.name === 'zed')?.hasTraceMcp,
  ).toBe(false);
});

describe.skipIf(process.platform === 'win32')('Orchestrator (Orchestrator / AO) detection', () => {
  it('detects ao at ~/.local/bin/ao and reports a trace connector', () => {
    const binPath = fakeAo(path.join(home, '.local', 'bin'), [
      { key: 'trace', transport: 'stdio', command: '/x/trace', args: ['serve'] },
    ]);
    expect(detectMcpClients(undefined, home).find((c) => c.name === 'orchestrator')).toEqual({
      name: 'orchestrator',
      configPath: binPath,
      hasTraceMcp: true,
    });
  });

  it('counts a legacy trace-mcp connector as configured', () => {
    fakeAo(path.join(home, '.local', 'bin'), [
      { key: 'trace-mcp', transport: 'stdio', command: '/old/trace', args: ['serve'] },
    ]);
    expect(
      detectMcpClients(undefined, home).find((c) => c.name === 'orchestrator')?.hasTraceMcp,
    ).toBe(true);
  });

  it('detects an installed ao with no trace connector yet', () => {
    fakeAo(path.join(home, '.local', 'bin'), [
      { key: 'other', transport: 'stdio', command: '/x/other', args: [] },
    ]);
    const orchestrator = detectMcpClients(undefined, home).find(
      (c) => c.name === 'orchestrator',
    );
    expect(orchestrator?.hasTraceMcp).toBe(false);
  });

  it('finds ao on PATH and honors the ~/.ao/host install layout', () => {
    const pathBin = path.join(home, 'custom-bin');
    const pathAo = fakeAo(pathBin, []);
    vi.stubEnv('PATH', pathBin);
    expect(
      detectMcpClients(undefined, home).find((c) => c.name === 'orchestrator')?.configPath,
    ).toBe(pathAo);

    vi.stubEnv('PATH', path.join(home, 'empty-path'));
    fs.rmSync(pathBin, { recursive: true, force: true });
    const hostAo = fakeAo(path.join(home, '.ao', 'host'), []);
    expect(
      detectMcpClients(undefined, home).find((c) => c.name === 'orchestrator')?.configPath,
    ).toBe(hostAo);
  });

  it('adds no orchestrator row when ao is not installed', () => {
    expect(
      detectMcpClients(undefined, home).find((c) => c.name === 'orchestrator'),
    ).toBeUndefined();
  });
});
