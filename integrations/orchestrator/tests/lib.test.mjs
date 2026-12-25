import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, it } from 'node:test';
import {
  CONNECTOR_ARGS,
  CONNECTOR_KEY,
  connectorMatches,
  installSkillTarget,
  parseConnectorList,
  pinpointConnectorDrift,
  readLauncherEnv,
  resolveAoCli,
  resolveEngine,
  resolveSkillTargets,
  resolveTraceCommand,
  runConnectorTest,
  runMcpHandshake,
  skillTargetStatus,
  summarizeSkillTargets,
  uninstallSkillTarget,
} from '../lib.mjs';

let home;

beforeEach(() => {
  home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-orchestrator-lib-'));
});

afterEach(() => {
  fs.rmSync(home, { recursive: true, force: true });
});

function writeFile(file, content, mode = 0o755) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content, { mode });
  return file;
}

describe('parseConnectorList', () => {
  it('accepts envelope and bare array and filters malformed entries', () => {
    assert.deepEqual(
      parseConnectorList(JSON.stringify({ connectors: [{ key: 'trace' }, { nope: 1 }] })),
      { ok: true, connectors: [{ key: 'trace' }] },
    );
    assert.deepEqual(parseConnectorList(JSON.stringify([{ key: 'a' }])), {
      ok: true,
      connectors: [{ key: 'a' }],
    });
    assert.equal(parseConnectorList('not json').ok, false);
    assert.equal(parseConnectorList(JSON.stringify({ connectors: 'nope' })).ok, false);
  });
});

describe('resolveAoCli', () => {
  it('prefers env override, then known home paths, then PATH', () => {
    const override = writeFile(path.join(home, 'override', 'ao'), '#!/bin/sh\n');
    const local = writeFile(path.join(home, '.local', 'bin', 'ao'), '#!/bin/sh\n');
    const pathDir = path.join(home, 'pathbin');
    writeFile(path.join(pathDir, 'ao'), '#!/bin/sh\n');
    assert.equal(
      resolveAoCli({ home, env: { PATH: pathDir, TRACE_MCP_AO_BIN: override }, platform: 'linux' }),
      override,
    );
    assert.equal(resolveAoCli({ home, env: { PATH: pathDir }, platform: 'linux' }), local);
    fs.rmSync(local);
    assert.equal(
      resolveAoCli({ home, env: { PATH: pathDir }, platform: 'linux' }),
      path.join(pathDir, 'ao'),
    );
  });

  it('honors AO_INSTALL_BIN_DIR and ignores .cmd shims on Windows', () => {
    const custom = writeFile(path.join(home, 'custom', 'ao'), '#!/bin/sh\n');
    assert.equal(
      resolveAoCli({ home, env: { AO_INSTALL_BIN_DIR: path.dirname(custom) }, platform: 'darwin' }),
      custom,
    );
    const binDir = path.join(home, 'winbin');
    writeFile(path.join(binDir, 'ao.cmd'), '@echo off\r\n');
    assert.equal(resolveAoCli({ home, env: { PATH: binDir }, platform: 'win32' }), null);
    const exe = writeFile(path.join(binDir, 'ao.exe'), 'MZ');
    assert.equal(resolveAoCli({ home, env: { PATH: binDir }, platform: 'win32' }), exe);
  });
});

describe('resolveTraceCommand', () => {
  it('prefers the stable launcher and honors TRACE_MCP_HOME', () => {
    const stable = writeFile(path.join(home, '.trace', 'bin', 'trace'), '#!/bin/sh\n');
    assert.equal(resolveTraceCommand({ home, env: {}, platform: 'darwin' }).command, stable);
    assert.equal(
      resolveTraceCommand({ home, env: {}, platform: 'darwin' }).source,
      'stable-launcher',
    );

    const customHome = writeFile(path.join(home, 'custom-trace', 'bin', 'trace'), '#!/bin/sh\n');
    const resolved = resolveTraceCommand({
      home,
      env: { TRACE_MCP_HOME: path.join(home, 'custom-trace') },
      platform: 'darwin',
    });
    assert.equal(resolved.command, customHome);
    assert.equal(resolved.source, 'TRACE_MCP_HOME');
  });

  it('never resolves a bare trace from PATH (macOS /usr/bin/trace conflict)', () => {
    const pathDir = path.join(home, 'pathbin');
    fs.mkdirSync(pathDir, { recursive: true });
    const systemTrace = writeFile(path.join(pathDir, 'trace'), '#!/bin/sh\n');
    assert.equal(
      resolveTraceCommand({ home, env: { PATH: pathDir }, platform: 'darwin' }).command,
      null,
    );
    const traceMcp = writeFile(path.join(pathDir, 'trace-mcp'), '#!/bin/sh\n');
    assert.equal(
      resolveTraceCommand({ home, env: { PATH: pathDir }, platform: 'darwin' }).command,
      traceMcp,
    );
  });

  it('falls back to the legacy launcher path', () => {
    const legacy = writeFile(path.join(home, '.trace-mcp', 'bin', 'trace-mcp'), '#!/bin/sh\n');
    const resolved = resolveTraceCommand({ home, env: {}, platform: 'darwin' });
    assert.equal(resolved.command, legacy);
    assert.equal(resolved.source, 'legacy-launcher');
  });
});

describe('connector matching', () => {
  const launcher = '/home/u/.trace/bin/trace';
  const base = {
    key: CONNECTOR_KEY,
    transport: 'stdio',
    command: launcher,
    args: CONNECTOR_ARGS,
    enabled: true,
  };

  it('matches enabled canonical connectors and rejects disabled or drifted ones', () => {
    assert.equal(connectorMatches(base, launcher, ['serve']), true);
    assert.equal(connectorMatches({ ...base, enabled: undefined }, launcher, ['serve']), true);
    assert.equal(connectorMatches({ ...base, enabled: false }, launcher, ['serve']), false);
    assert.equal(
      pinpointConnectorDrift({ ...base, enabled: false }, launcher, ['serve']),
      'enabled',
    );
    assert.equal(connectorMatches({ ...base, command: '/x' }, launcher, ['serve']), false);
    assert.equal(
      pinpointConnectorDrift({ ...base, command: '/x' }, launcher, ['serve']),
      'command',
    );
    assert.equal(
      connectorMatches({ ...base, args: ['serve', '--json'] }, launcher, ['serve']),
      false,
    );
    assert.equal(
      pinpointConnectorDrift({ ...base, args: ['serve', '--json'] }, launcher, ['serve']),
      'args',
    );
    assert.equal(connectorMatches({ ...base, transport: 'http' }, launcher, ['serve']), false);
    assert.equal(
      pinpointConnectorDrift({ ...base, transport: 'http' }, launcher, ['serve']),
      'fields',
    );
  });
});

describe('launcher.env and engine resolution', () => {
  it('parses comments and one quote layer', () => {
    const file = path.join(home, '.trace', 'launcher.env');
    writeFile(
      file,
      '# comment\nTRACE_MCP_ENGINE="rust"\nTRACE_MCP_RUST_CLI="/x/trace-mcp"\n',
      0o600,
    );
    const env = readLauncherEnv(home, {});
    assert.equal(env.exists, true);
    assert.equal(env.parsed.TRACE_MCP_ENGINE, 'rust');
    assert.equal(env.parsed.TRACE_MCP_RUST_CLI, '/x/trace-mcp');
  });

  it('follows NO_RUST → env → launcher.env → ts precedence', () => {
    const rustBin = writeFile(path.join(home, 'bin', 'trace-mcp'), '#!/bin/sh\n');
    writeFile(
      path.join(home, '.trace', 'launcher.env'),
      `TRACE_MCP_ENGINE="auto"\nTRACE_MCP_RUST_CLI="${rustBin}"\n`,
      0o600,
    );

    const persisted = resolveEngine({ home, env: {}, platform: 'darwin' });
    assert.equal(persisted.configured, 'auto');
    assert.equal(persisted.source, 'launcher.env');
    assert.equal(persisted.effective, 'rust');
    assert.equal(persisted.fallback, false);
    assert.equal(persisted.rustBin.path, rustBin);

    const envOverride = resolveEngine({
      home,
      env: { TRACE_MCP_ENGINE: 'ts' },
      platform: 'darwin',
    });
    assert.equal(envOverride.configured, 'ts');
    assert.equal(envOverride.source, 'TRACE_MCP_ENGINE');
    assert.equal(envOverride.effective, 'ts');

    const short = resolveEngine({ home, env: { TRACE_ENGINE: 'bogus' }, platform: 'darwin' });
    assert.equal(short.configured, 'ts');
    assert.equal(short.source, 'TRACE_ENGINE');

    const noRust = resolveEngine({
      home,
      env: { TRACE_MCP_ENGINE: 'rust', TRACE_MCP_NO_RUST: '1' },
      platform: 'darwin',
    });
    assert.equal(noRust.configured, 'ts');
    assert.equal(noRust.source, 'TRACE_MCP_NO_RUST');
  });

  it('defaults to rust and falls back to ts when no binary is usable', () => {
    const missing = resolveEngine({ home, env: {}, platform: 'darwin' });
    assert.equal(missing.configured, 'rust');
    assert.equal(missing.source, 'default');
    assert.equal(missing.effective, 'ts');
    assert.equal(missing.fallback, true);
    assert.match(missing.note, /no usable Rust binary/);

    // A default (no engine key) install resolves to rust when the binary
    // recorded in launcher.env exists.
    const rustBin = writeFile(path.join(home, 'bin', 'trace-mcp'), '#!/bin/sh\n');
    writeFile(
      path.join(home, '.trace', 'launcher.env'),
      `TRACE_MCP_RUST_CLI="${rustBin}"\n`,
      0o600,
    );
    const resolved = resolveEngine({ home, env: {}, platform: 'darwin' });
    assert.equal(resolved.configured, 'rust');
    assert.equal(resolved.source, 'default');
    assert.equal(resolved.effective, 'rust');
    assert.equal(resolved.fallback, false);
    assert.equal(resolved.rustBin.path, rustBin);

    // Persisted ts remains an opt-out even with a usable binary present.
    writeFile(
      path.join(home, '.trace', 'launcher.env'),
      `TRACE_MCP_ENGINE="ts"\nTRACE_MCP_RUST_CLI="${rustBin}"\n`,
      0o600,
    );
    const optedOut = resolveEngine({ home, env: {}, platform: 'darwin' });
    assert.equal(optedOut.configured, 'ts');
    assert.equal(optedOut.effective, 'ts');
    assert.equal(optedOut.fallback, false);
  });

  it('treats a present-but-invalid persisted engine value as ts, never arming rust', () => {
    const rustBin = writeFile(path.join(home, 'bin', 'trace-mcp'), '#!/bin/sh\n');
    writeFile(
      path.join(home, '.trace', 'launcher.env'),
      `TRACE_MCP_ENGINE="node"\nTRACE_MCP_RUST_CLI="${rustBin}"\n`,
      0o600,
    );
    const invalid = resolveEngine({ home, env: {}, platform: 'darwin' });
    assert.equal(invalid.configured, 'ts');
    assert.equal(invalid.source, 'launcher.env');
    assert.equal(invalid.effective, 'ts');
    assert.equal(invalid.fallback, false);
    assert.match(invalid.note, /invalid persisted engine value "node" treated as ts/);
  });

  it('reports fallback when rust is requested without a usable binary', () => {
    const missing = path.join(home, 'missing-trace-mcp');
    const resolved = resolveEngine({
      home,
      env: { TRACE_MCP_ENGINE: 'rust', TRACE_MCP_RUST_BIN: missing },
      platform: 'darwin',
    });
    assert.equal(resolved.configured, 'rust');
    assert.equal(resolved.effective, 'ts');
    assert.equal(resolved.fallback, true);
    assert.equal(resolved.rustBin.exists, false);
  });
});

describe('skill installation', () => {
  it('resolves user targets with and without ~/.claude, and project targets', () => {
    fs.mkdirSync(path.join(home, '.agents', 'skills'), { recursive: true });
    assert.deepEqual(resolveSkillTargets({ scope: 'user', home, env: {} }), [
      path.join(home, '.agents', 'skills', 'trace-mcp'),
    ]);
    fs.mkdirSync(path.join(home, '.claude'), { recursive: true });
    assert.deepEqual(resolveSkillTargets({ scope: 'user', home, env: {} }), [
      path.join(home, '.agents', 'skills', 'trace-mcp'),
      path.join(home, '.claude', 'skills', 'trace-mcp'),
    ]);
    const project = path.join(home, 'project');
    assert.deepEqual(
      resolveSkillTargets({ scope: 'project', projectDir: project, home, env: {} }),
      [path.join(project, '.agents', 'skills', 'trace-mcp')],
    );
    assert.deepEqual(resolveSkillTargets({ dir: path.join(home, 'skills-root'), home, env: {} }), [
      path.join(home, 'skills-root', 'trace-mcp'),
    ]);
  });

  it('installs, updates, protects foreign folders and uninstalls only owned ones', () => {
    const target = path.join(home, '.agents', 'skills', 'trace-mcp');

    // Foreign folder with different content is refused without --force.
    fs.mkdirSync(target, { recursive: true });
    fs.writeFileSync(path.join(target, 'SKILL.md'), 'foreign');
    const refused = installSkillTarget(target, { force: false });
    assert.equal(refused.action, 'skipped-foreign');
    assert.equal(fs.readFileSync(path.join(target, 'SKILL.md'), 'utf8'), 'foreign');
    assert.equal(skillTargetStatus(target).status, 'foreign');

    // --force replaces it and writes the ownership marker.
    const forced = installSkillTarget(target, { force: true });
    assert.equal(forced.action, 'updated');
    assert.equal(skillTargetStatus(target).status, 'installed');
    const installed = installSkillTarget(target, { force: false });
    assert.equal(installed.action, 'already_installed');

    // Uninstall removes owned folder and is idempotent.
    assert.equal(uninstallSkillTarget(target).action, 'removed');
    assert.equal(uninstallSkillTarget(target).action, 'already_absent');

    // Fresh install creates and summarizes.
    const fresh = installSkillTarget(target, { force: false });
    assert.equal(fresh.action, 'created');
    const summary = summarizeSkillTargets([skillTargetStatus(target)]);
    assert.equal(summary.allInstalled, true);
    assert.equal(summary.allMissing, false);
    assert.equal(summary.anyForeign, false);
  });
});

describe('runMcpHandshake', () => {
  it('performs initialize, tools/list and reads get_preset_info', async () => {
    const script = writeFile(
      path.join(home, 'fake-mcp.cjs'),
      `let buf = '';
process.stdin.on('data', (chunk) => {
  buf += chunk.toString();
  let nl;
  while ((nl = buf.indexOf('\\n')) >= 0) {
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    if (!line) continue;
    const msg = JSON.parse(line);
    if (msg.method === 'initialize') {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0', id: msg.id,
        result: { protocolVersion: '2024-11-05', serverInfo: { name: 'trace', version: 'test' } }
      }) + '\\n');
    } else if (msg.method === 'tools/list') {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0', id: msg.id,
        result: { tools: [{ name: 'search' }, { name: 'batch' }, { name: 'get_preset_info' }] }
      }) + '\\n');
    } else if (msg.method === 'tools/call' && msg.params?.name === 'get_preset_info') {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0', id: msg.id,
        result: { content: [{ type: 'text', text: JSON.stringify({
          active_preset: 'minimal', registered_tools: 19,
          available_presets: [{ name: 'minimal' }, { name: 'router' }]
        }) }] }
      }) + '\\n');
    }
  }
});
`,
    );
    const result = await runMcpHandshake({
      command: process.execPath,
      args: [script],
      env: process.env,
      timeoutMs: 10_000,
    });
    assert.equal(result.ok, true, result.error);
    assert.equal(result.serverInfo.name, 'trace');
    assert.deepEqual(result.tools, ['search', 'batch', 'get_preset_info']);
    assert.equal(result.presetInfo.active_preset, 'minimal');
    assert.equal(result.presetInfo.registered_tools, 19);
  });

  it('reports a missing command as failed instead of throwing', async () => {
    const result = await runMcpHandshake({
      command: path.join(home, 'does-not-exist'),
      args: ['serve'],
      timeoutMs: 2000,
    });
    assert.equal(result.ok, false);
  });
});

describe('runConnectorTest', () => {
  it('parses connected tool lists and error hints from a fake ao CLI', () => {
    const script = writeFile(
      path.join(home, 'fake-ao.cjs'),
      `const args = process.argv.slice(2);
if (args[0] === 'connector' && args[1] === 'test') {
  if (args[2] === 'ok') {
    process.stdout.write(JSON.stringify({ connector: { key: 'trace', status: 'connected', tools: ['search', 'batch'] } }));
    process.exit(0);
  }
  process.stdout.write(JSON.stringify({ connector: { key: 'trace', status: 'unavailable', tools: [] } }));
  process.stderr.write(JSON.stringify({ error: { message: 'connector trace is not connected', hint: 'run ao connector test' } }));
  process.exit(1);
}
process.exit(2);
`,
    );
    const wrapper = writeFile(
      path.join(home, 'ao'),
      `#!/bin/sh\nexec '${process.execPath.replace(/'/g, `'\\''`)}' '${script.replace(/'/g, `'\\''`)}' "$@"\n`,
    );
    const good = runConnectorTest(wrapper, 'ok', { env: process.env, timeoutMs: 10_000 });
    assert.equal(good.ok, true);
    assert.deepEqual(good.tools, ['search', 'batch']);
    const bad = runConnectorTest(wrapper, 'bad', { env: process.env, timeoutMs: 10_000 });
    assert.equal(bad.ok, false);
    assert.match(bad.error, /not connected/);
  });
});
