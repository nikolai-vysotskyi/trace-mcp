import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';

const TESTS_DIR = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(TESTS_DIR, '..', '..', '..');
const CONNECT = path.join(REPO_ROOT, 'scripts', 'orchestrator-connect.mjs');
const VERIFY = path.join(REPO_ROOT, 'scripts', 'orchestrator-verify.mjs');
const SKILL = path.join(REPO_ROOT, 'scripts', 'orchestrator-skill.mjs');
const SKIP_ON_WIN = process.platform === 'win32';

let sandbox;

function writeExec(file, content) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content, { mode: 0o755 });
  fs.chmodSync(file, 0o755);
  return file;
}

function shellWrap(scriptNodePath) {
  const q = (s) => `'${s.replace(/'/g, `'\\''`)}'`;
  return `#!/bin/sh\nexec ${q(process.execPath)} ${q(scriptNodePath)} "$@"\n`;
}

const FAKE_AO_SCRIPT = `const fs = require('node:fs');
const path = require('node:path');
const STATE = process.env.FAKE_AO_STATE;
function read() {
  try {
    return JSON.parse(fs.readFileSync(STATE, 'utf8'));
  } catch {
    return { connectors: [], calls: [], secrets: {} };
  }
}
function save(state) {
  fs.writeFileSync(STATE, JSON.stringify(state, null, 2));
}
function fail(message, hint) {
  process.stderr.write(JSON.stringify({ error: { message, hint: hint || '' } }));
  process.exit(1);
}
const rawArgs = process.argv.slice(2);
const state = read();
state.calls.push(rawArgs);
const sep = rawArgs.indexOf('--');
const beforeRaw = sep >= 0 ? rawArgs.slice(0, sep) : rawArgs.slice();
const after = sep >= 0 ? rawArgs.slice(sep + 1) : [];
const before = beforeRaw.filter((a) => a !== '--json');
if (before[0] !== 'connector') {
  save(state);
  fail('unsupported args', before.join(' '));
}
const sub = before[1];
if (sub === 'list') {
  save(state);
  process.stdout.write(JSON.stringify({ connectors: state.connectors }));
  process.exit(0);
}
if (sub === 'test') {
  const key = before[2];
  const connector = state.connectors.find((c) => c.key === key);
  if (!connector) fail('CONNECTOR_NOT_FOUND');
  const env = (state.secrets[key] && state.secrets[key].env) || {};
  const preset = env.TRACE_MCP_PRESET || 'minimal';
  const tools =
    preset === 'router'
      ? ['batch', 'load_tools', 'get_preset_info']
      : ['search', 'get_symbol', 'get_outline', 'batch', 'get_preset_info'];
  connector.status = 'connected';
  connector.tools = tools;
  delete connector.statusDetail;
  save(state);
  process.stdout.write(JSON.stringify({ connector }));
  process.exit(0);
}
const key = before[2];
if (sub === 'add') {
  if (!key) fail('missing key');
  if (!state.connectors) state.connectors = [];
  if (!state.secrets) state.secrets = {};
  if (state.connectors.some((c) => c.key === key)) fail('CONNECTOR_KEY_EXISTS');
  if (after.length === 0) fail('missing command');
  const connector = {
    key,
    name: key,
    transport: 'stdio',
    command: after[0],
    args: after.slice(1),
    envKeys: [],
    headerKeys: [],
    enabled: true,
    status: 'unchecked',
    tools: [],
  };
  const secrets = { env: {} };
  for (let i = 3; i < before.length; i += 1) {
    const flag = before[i];
    const value = before[i + 1];
    if (flag === '--name') {
      connector.name = value;
      i += 1;
    } else if (flag === '--env') {
      const eq = value.indexOf('=');
      const name = value.slice(0, eq);
      const envValue = value.slice(eq + 1);
      secrets.env[name] = envValue;
      if (!connector.envKeys.includes(name)) connector.envKeys.push(name);
      i += 1;
    } else if (flag === '--project') {
      connector.projectIds = [...(connector.projectIds || []), value];
      connector.projectId = value;
      i += 1;
    } else if (flag === '--exclude-project') {
      connector.excludedProjectIds = [...(connector.excludedProjectIds || []), value];
      i += 1;
    }
  }
  state.connectors.push(connector);
  state.secrets[key] = secrets;
  save(state);
  process.stdout.write(JSON.stringify({ connector }));
  process.exit(0);
}
if (sub === 'remove') {
  if (!state.connectors.some((c) => c.key === key)) fail('CONNECTOR_NOT_FOUND');
  state.connectors = state.connectors.filter((c) => c.key !== key);
  if (state.secrets) delete state.secrets[key];
  save(state);
  process.stdout.write(JSON.stringify({ key, removed: true }));
  process.exit(0);
}
if (sub === 'enable' || sub === 'disable') {
  const connector = state.connectors.find((c) => c.key === key);
  if (!connector) fail('CONNECTOR_NOT_FOUND');
  connector.enabled = sub === 'enable';
  save(state);
  process.stdout.write(JSON.stringify({ connector }));
  process.exit(0);
}
save(state);
fail('unsupported args', before.join(' '));
`;

const FAKE_TRACE_SCRIPT = `let buf = '';
process.stdin.on('data', (chunk) => {
  buf += chunk.toString();
  let nl;
  while ((nl = buf.indexOf('\\n')) >= 0) {
    const line = buf.slice(0, nl).trim();
    buf = buf.slice(nl + 1);
    if (!line) continue;
    let msg;
    try { msg = JSON.parse(line); } catch { continue; }
    if (msg.method === 'initialize') {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0', id: msg.id,
        result: {
          protocolVersion: '2024-11-05',
          serverInfo: { name: 'trace', version: 'test-fixture' },
        },
      }) + '\\n');
    } else if (msg.method === 'tools/list') {
      const preset = process.env.TRACE_MCP_PRESET || 'minimal';
      const tools = preset === 'router'
        ? ['batch', 'load_tools', 'get_preset_info']
        : ['search', 'get_symbol', 'get_outline', 'batch', 'get_preset_info'];
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0', id: msg.id,
        result: { tools: tools.map((name) => ({ name })) },
      }) + '\\n');
    } else if (msg.method === 'tools/call' && msg.params && msg.params.name === 'get_preset_info') {
      const preset = process.env.TRACE_MCP_PRESET || 'minimal';
      const tools = preset === 'router'
        ? ['batch', 'load_tools', 'get_preset_info']
        : ['search', 'get_symbol', 'get_outline', 'batch', 'get_preset_info'];
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0', id: msg.id,
        result: {
          content: [{
            type: 'text',
            text: JSON.stringify({
              active_preset: preset,
              registered_tools: tools.length,
              tool_names: tools,
              available_presets: [
                { name: 'router', toolCount: 0 },
                { name: 'minimal', toolCount: 20 },
              ],
              deferred_tools: [],
            }),
          }],
        },
      }) + '\\n');
    }
  }
});
`;

function setupSandbox() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-orchestrator-scripts-'));
  const statePath = path.join(home, 'ao-state.json');
  const fakeAo = writeExec(path.join(home, 'fake-ao.cjs'), FAKE_AO_SCRIPT);
  writeExec(path.join(home, '.local', 'bin', 'ao'), shellWrap(fakeAo));
  const fakeTrace = writeExec(path.join(home, 'fake-trace.cjs'), FAKE_TRACE_SCRIPT);
  const tracePath = writeExec(path.join(home, '.trace', 'bin', 'trace'), shellWrap(fakeTrace));
  fs.writeFileSync(statePath, JSON.stringify({ connectors: [], calls: [], secrets: {} }));
  const env = {
    PATH: process.env.PATH ?? '/usr/bin:/bin',
    HOME: home,
    TMPDIR: process.env.TMPDIR ?? os.tmpdir(),
    LANG: process.env.LANG ?? 'en_US.UTF-8',
    FAKE_AO_STATE: statePath,
  };
  return {
    home,
    statePath,
    tracePath,
    env,
    readState: () => JSON.parse(fs.readFileSync(statePath, 'utf8')),
    writeState: (state) => fs.writeFileSync(statePath, JSON.stringify(state, null, 2)),
  };
}

function run(script, args, ctx, extraEnv = {}) {
  const result = spawnSync(process.execPath, [script, ...args], {
    encoding: 'utf8',
    env: { ...ctx.env, ...extraEnv },
    timeout: 30_000,
  });
  let json = null;
  if (args.includes('--json') && result.stdout.trim()) {
    try {
      json = JSON.parse(result.stdout);
    } catch {
      /* leave null */
    }
  }
  return { status: result.status, stdout: result.stdout, stderr: result.stderr, json };
}

beforeEach(() => {
  sandbox = setupSandbox();
});

afterEach(() => {
  fs.rmSync(sandbox.home, { recursive: true, force: true });
});

describe('orchestrator-connect script', { skip: SKIP_ON_WIN }, () => {
  it('reports status without mutating, then dry-runs an add', () => {
    const status = run(CONNECT, ['status', '--json'], sandbox);
    assert.equal(status.status, 0, status.stderr);
    assert.equal(status.json.connector, null);
    assert.equal(status.json.launcher.command, sandbox.tracePath);

    const dry = run(
      CONNECT,
      ['connect', '--dry-run', '--preset', 'router', '--engine', 'ts', '--json'],
      sandbox,
    );
    assert.equal(dry.status, 0, dry.stderr);
    assert.equal(dry.json.dryRun, true);
    assert.ok(dry.json.actions.some((a) => a.action === 'would-add'));
    assert.equal(sandbox.readState().connectors.length, 0);
  });

  it('adds trace with canonical command/serve and env-selected preset/engine, then verifies', () => {
    const connected = run(
      CONNECT,
      ['connect', '--preset', 'router', '--engine', 'ts', '--json'],
      sandbox,
    );
    assert.equal(connected.status, 0, connected.stderr);
    const state = sandbox.readState();
    assert.equal(state.connectors.length, 1);
    const connector = state.connectors[0];
    assert.equal(connector.key, 'trace');
    assert.equal(connector.command, sandbox.tracePath);
    assert.deepEqual(connector.args, ['serve']);
    assert.deepEqual(connector.envKeys, ['TRACE_MCP_PRESET', 'TRACE_MCP_NO_RUST']);
    assert.deepEqual(state.secrets.trace.env, {
      TRACE_MCP_PRESET: 'router',
      TRACE_MCP_NO_RUST: '1',
    });
    assert.equal(connector.status, 'connected');
    assert.equal(connected.json.test.ok, true);
    assert.equal(connected.json.test.toolCount, 3);

    const addCall = state.calls.find((call) => call[0] === 'connector' && call[1] === 'add');
    assert.ok(addCall.includes('--json'));
    assert.ok(addCall.indexOf('--json') < addCall.indexOf('--'));
    assert.deepEqual(addCall.slice(addCall.indexOf('--') + 1), [sandbox.tracePath, 'serve']);

    const verifyAligned = run(
      VERIFY,
      ['--json', '--preset', 'router', '--expect-preset', 'router', '--skip-skill'],
      sandbox,
    );
    assert.equal(verifyAligned.status, 0, verifyAligned.stderr);
    assert.equal(verifyAligned.json.ok, true);
    assert.equal(verifyAligned.json.checks.filter((c) => c.status === 'fail').length, 0);
    assert.equal(verifyAligned.json.direct.preset.active_preset, 'router');
    assert.equal(
      verifyAligned.json.checks.some((c) => c.name === 'preset-vs-connector'),
      false,
    );

    // Without --preset the direct handshake uses minimal while the connector
    // uses router: verify stays healthy but warns about the count mismatch.
    const verifyMismatch = run(VERIFY, ['--json', '--skip-skill'], sandbox);
    assert.equal(verifyMismatch.status, 0, verifyMismatch.stderr);
    assert.equal(verifyMismatch.json.direct.preset.active_preset, 'minimal');
    const mismatch = verifyMismatch.json.checks.find((c) => c.name === 'preset-vs-connector');
    assert.equal(mismatch?.status, 'warn');
    assert.match(mismatch.detail, /TRACE_MCP_PRESET/);
  });

  it('keeps user env on default re-run, enables disabled in place, and protects env loss on drift', () => {
    // Seed a canonical connector with extra stored env values.
    sandbox.writeState({
      connectors: [
        {
          key: 'trace',
          name: 'trace',
          transport: 'stdio',
          command: sandbox.tracePath,
          args: ['serve'],
          envKeys: ['TRACE_MCP_PRESET', 'TRACE_MCP_DATA_DIR'],
          enabled: true,
          status: 'connected',
          tools: ['search'],
        },
      ],
      calls: [],
      secrets: {
        trace: { env: { TRACE_MCP_PRESET: 'router', TRACE_MCP_DATA_DIR: '/tmp/data' } },
      },
    });

    // Default connect leaves a matching connector and its env alone.
    const again = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(again.status, 0, again.stderr);
    assert.ok(again.json.actions.some((a) => a.action === 'already_configured'));
    assert.deepEqual(sandbox.readState().secrets.trace.env, {
      TRACE_MCP_PRESET: 'router',
      TRACE_MCP_DATA_DIR: '/tmp/data',
    });

    // Disabled connector is re-enabled in place (no remove/add).
    const state = sandbox.readState();
    state.connectors[0].enabled = false;
    state.calls = [];
    sandbox.writeState(state);
    const enabled = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(enabled.status, 0, enabled.stderr);
    assert.ok(enabled.json.actions.some((a) => a.action === 'enabled'));
    const afterEnable = sandbox.readState();
    assert.equal(afterEnable.connectors[0].enabled, true);
    assert.ok(afterEnable.calls.some((c) => c[1] === 'enable'));
    assert.equal(
      afterEnable.calls.some((c) => c[1] === 'remove'),
      false,
    );

    // Drifted args: replacing would lose TRACE_MCP_DATA_DIR -> refused.
    const drifted = sandbox.readState();
    drifted.connectors[0].args = ['serve', '--json'];
    sandbox.writeState(drifted);
    const refused = run(CONNECT, ['connect', '--preset', 'router', '--no-test', '--json'], sandbox);
    assert.equal(refused.status, 1);
    assert.match(refused.json.error, /refusing to replace/);
    assert.match(refused.json.error, /TRACE_MCP_DATA_DIR/);
    assert.deepEqual(sandbox.readState().connectors[0].args, ['serve', '--json']);

    // --force replaces and drops unexposed values, restoring canonical args.
    const forced = run(
      CONNECT,
      ['connect', '--preset', 'router', '--no-test', '--force', '--json'],
      sandbox,
    );
    assert.equal(forced.status, 0, forced.stderr);
    const repaired = sandbox.readState();
    assert.deepEqual(repaired.connectors[0].args, ['serve']);
    assert.deepEqual(repaired.connectors[0].envKeys, ['TRACE_MCP_PRESET']);
    assert.deepEqual(repaired.secrets.trace.env, { TRACE_MCP_PRESET: 'router' });
  });

  it('--force updates preset/engine on a canonical enabled connector even with extra stored env', () => {
    const seed = () =>
      sandbox.writeState({
        connectors: [
          {
            key: 'trace',
            name: 'trace',
            transport: 'stdio',
            command: sandbox.tracePath,
            args: ['serve'],
            envKeys: ['TRACE_MCP_PRESET', 'TRACE_MCP_DATA_DIR'],
            enabled: true,
            status: 'connected',
            tools: ['search'],
          },
        ],
        calls: [],
        secrets: {
          trace: { env: { TRACE_MCP_PRESET: 'standard', TRACE_MCP_DATA_DIR: '/tmp/data' } },
        },
      });

    // Without --force the extra stored env still blocks the update.
    seed();
    const refused = run(CONNECT, ['connect', '--preset', 'router', '--no-test', '--json'], sandbox);
    assert.equal(refused.status, 1);
    assert.match(refused.json.error, /refusing to replace/);
    assert.deepEqual(sandbox.readState().secrets.trace.env, {
      TRACE_MCP_PRESET: 'standard',
      TRACE_MCP_DATA_DIR: '/tmp/data',
    });

    // With --force it actually replaces the connector and applies the preset.
    seed();
    const preset = run(
      CONNECT,
      ['connect', '--preset', 'router', '--no-test', '--force', '--json'],
      sandbox,
    );
    assert.equal(preset.status, 0, preset.stderr);
    assert.ok(preset.json.actions.some((a) => a.action === 'updated'));
    let state = sandbox.readState();
    assert.deepEqual(state.connectors[0].envKeys, ['TRACE_MCP_PRESET']);
    assert.deepEqual(state.secrets.trace.env, { TRACE_MCP_PRESET: 'router' });
    assert.equal(state.connectors[0].enabled, true);
    assert.deepEqual(state.connectors[0].args, ['serve']);

    seed();
    const engine = run(
      CONNECT,
      ['connect', '--engine', 'ts', '--no-test', '--force', '--json'],
      sandbox,
    );
    assert.equal(engine.status, 0, engine.stderr);
    assert.ok(engine.json.actions.some((a) => a.action === 'updated'));
    state = sandbox.readState();
    assert.deepEqual(state.connectors[0].envKeys, ['TRACE_MCP_NO_RUST']);
    assert.deepEqual(state.secrets.trace.env, { TRACE_MCP_NO_RUST: '1' });

    // Dry-run --force plans the update instead of reporting success unchanged.
    seed();
    const dry = run(
      CONNECT,
      ['connect', '--preset', 'router', '--dry-run', '--force', '--json'],
      sandbox,
    );
    assert.equal(dry.status, 0, dry.stderr);
    assert.ok(dry.json.actions.some((a) => a.action === 'would-update'));
    assert.deepEqual(sandbox.readState().secrets.trace.env, {
      TRACE_MCP_PRESET: 'standard',
      TRACE_MCP_DATA_DIR: '/tmp/data',
    });
  });

  it('preserves project scope and custom display name when re-adding the connector', () => {
    const seed = (connectors) => sandbox.writeState({ connectors, calls: [], secrets: {} });

    // Explicit --preset update on a project-scoped, custom-named connector.
    seed([
      {
        key: 'trace',
        name: 'My Trace',
        transport: 'stdio',
        command: sandbox.tracePath,
        args: ['serve'],
        envKeys: ['TRACE_MCP_PRESET'],
        enabled: true,
        status: 'connected',
        tools: ['search'],
        projectId: 'proj-a',
        projectIds: ['proj-a', 'proj-b'],
      },
    ]);
    const updated = run(CONNECT, ['connect', '--preset', 'router', '--no-test', '--json'], sandbox);
    assert.equal(updated.status, 0, updated.stderr);
    let connector = sandbox.readState().connectors[0];
    assert.equal(connector.name, 'My Trace');
    assert.deepEqual(connector.projectIds, ['proj-a', 'proj-b']);
    assert.equal(connector.command, sandbox.tracePath);
    assert.deepEqual(connector.args, ['serve']);

    // Explicit scope/name flags still override the preserved values.
    seed([
      {
        key: 'trace',
        name: 'My Trace',
        transport: 'stdio',
        command: sandbox.tracePath,
        args: ['serve'],
        envKeys: [],
        enabled: true,
        status: 'connected',
        tools: ['search'],
        excludedProjectIds: ['proj-x'],
      },
    ]);
    const overridden = run(
      CONNECT,
      [
        'connect',
        '--preset',
        'router',
        '--project',
        'proj-override',
        '--name',
        'Renamed',
        '--no-test',
        '--json',
      ],
      sandbox,
    );
    assert.equal(overridden.status, 0, overridden.stderr);
    connector = sandbox.readState().connectors[0];
    assert.equal(connector.name, 'Renamed');
    assert.deepEqual(connector.projectIds, ['proj-override']);
    assert.equal(connector.excludedProjectIds, undefined);

    // Exclude-project scope survives a preset re-add.
    seed([
      {
        key: 'trace',
        name: 'trace',
        transport: 'stdio',
        command: sandbox.tracePath,
        args: ['serve'],
        envKeys: [],
        enabled: true,
        status: 'connected',
        tools: ['search'],
        excludedProjectIds: ['proj-skip'],
      },
    ]);
    const excluded = run(
      CONNECT,
      ['connect', '--preset', 'router', '--no-test', '--json'],
      sandbox,
    );
    assert.equal(excluded.status, 0, excluded.stderr);
    assert.deepEqual(sandbox.readState().connectors[0].excludedProjectIds, ['proj-skip']);

    // Drift repair (needAdd path) preserves scope/name too.
    seed([
      {
        key: 'trace',
        name: 'Scoped Trace',
        transport: 'stdio',
        command: '/drifted',
        args: ['serve'],
        envKeys: [],
        enabled: true,
        status: 'unreachable',
        tools: [],
        projectId: 'proj-drift',
      },
    ]);
    const repaired = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(repaired.status, 0, repaired.stderr);
    connector = sandbox.readState().connectors[0];
    assert.equal(connector.command, sandbox.tracePath);
    assert.equal(connector.name, 'Scoped Trace');
    assert.deepEqual(connector.projectIds, ['proj-drift']);

    // Legacy migration preserves the legacy connector's scope/name.
    seed([
      {
        key: 'trace-mcp',
        name: 'Legacy Trace',
        transport: 'stdio',
        command: '/old',
        args: ['serve'],
        envKeys: [],
        enabled: true,
        status: 'unreachable',
        tools: [],
        projectIds: ['proj-legacy'],
      },
    ]);
    const migrated = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(migrated.status, 0, migrated.stderr);
    const migratedConnector = sandbox.readState().connectors.find((c) => c.key === 'trace');
    assert.equal(migratedConnector.name, 'Legacy Trace');
    assert.deepEqual(migratedConnector.projectIds, ['proj-legacy']);
  });

  it('applies --preset/--engine when the connector is disabled', () => {
    const seed = (envKeys, env) =>
      sandbox.writeState({
        connectors: [
          {
            key: 'trace',
            name: 'trace',
            transport: 'stdio',
            command: sandbox.tracePath,
            args: ['serve'],
            envKeys,
            enabled: false,
            status: 'connected',
            tools: ['search'],
          },
        ],
        calls: [],
        secrets: { trace: { env } },
      });

    seed(['TRACE_MCP_PRESET'], { TRACE_MCP_PRESET: 'standard' });
    const preset = run(CONNECT, ['connect', '--preset', 'router', '--no-test', '--json'], sandbox);
    assert.equal(preset.status, 0, preset.stderr);
    assert.ok(preset.json.actions.some((a) => a.action === 'updated'));
    let state = sandbox.readState();
    assert.equal(state.connectors[0].enabled, true);
    assert.deepEqual(state.connectors[0].envKeys, ['TRACE_MCP_PRESET']);
    assert.deepEqual(state.secrets.trace.env, { TRACE_MCP_PRESET: 'router' });

    seed([], {});
    const engine = run(CONNECT, ['connect', '--engine', 'ts', '--no-test', '--json'], sandbox);
    assert.equal(engine.status, 0, engine.stderr);
    state = sandbox.readState();
    assert.equal(state.connectors[0].enabled, true);
    assert.deepEqual(state.connectors[0].envKeys, ['TRACE_MCP_NO_RUST']);
    assert.deepEqual(state.secrets.trace.env, { TRACE_MCP_NO_RUST: '1' });
  });

  it('migrates legacy trace-mcp and disconnects idempotently', () => {
    sandbox.writeState({
      connectors: [
        {
          key: 'trace-mcp',
          transport: 'stdio',
          command: '/old',
          args: ['serve'],
          enabled: true,
          status: 'connected',
          tools: [],
        },
      ],
      calls: [],
      secrets: {},
    });

    const migrated = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(migrated.status, 0, migrated.stderr);
    assert.ok(
      migrated.json.actions.some((a) => a.action === 'removed-legacy' && a.key === 'trace-mcp'),
    );
    let keys = sandbox.readState().connectors.map((c) => c.key);
    assert.deepEqual(keys, ['trace']);

    const dry = run(CONNECT, ['disconnect', '--dry-run', '--json'], sandbox);
    assert.equal(dry.status, 0, dry.stderr);
    assert.ok(dry.json.actions.some((a) => a.action === 'would-remove'));
    assert.equal(sandbox.readState().connectors.length, 1);

    const removed = run(CONNECT, ['disconnect', '--json'], sandbox);
    assert.equal(removed.status, 0, removed.stderr);
    assert.deepEqual(sandbox.readState().connectors, []);

    const absent = run(CONNECT, ['disconnect', '--json'], sandbox);
    assert.equal(absent.status, 0, absent.stderr);
    assert.ok(absent.json.actions.some((a) => a.action === 'already_absent'));
  });

  it('removes lingering legacy trace-mcp even when trace already matches', () => {
    const seed = (overrides = {}) =>
      sandbox.writeState({
        connectors: [
          {
            key: 'trace',
            name: 'trace',
            transport: 'stdio',
            command: sandbox.tracePath,
            args: ['serve'],
            envKeys: [],
            enabled: true,
            status: 'connected',
            tools: ['search'],
            ...overrides,
          },
          {
            key: 'trace-mcp',
            name: 'trace-mcp',
            transport: 'stdio',
            command: '/old',
            args: ['serve'],
            envKeys: [],
            enabled: true,
            status: 'connected',
            tools: ['search'],
          },
        ],
        calls: [],
        secrets: {},
      });

    // Dry-run plans the legacy removal without touching state.
    seed();
    const dry = run(CONNECT, ['connect', '--dry-run', '--json'], sandbox);
    assert.equal(dry.status, 0, dry.stderr);
    assert.ok(
      dry.json.actions.some((a) => a.action === 'would-remove' && a.key === 'trace-mcp'),
      JSON.stringify(dry.json.actions),
    );
    assert.deepEqual(
      sandbox.readState().connectors.map((c) => c.key),
      ['trace', 'trace-mcp'],
    );

    // Matching canonical connector: remove legacy, keep trace untouched.
    seed();
    const cleaned = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(cleaned.status, 0, cleaned.stderr);
    assert.ok(cleaned.json.actions.some((a) => a.action === 'already_configured'));
    assert.ok(
      cleaned.json.actions.some((a) => a.action === 'removed-legacy' && a.key === 'trace-mcp'),
    );
    assert.deepEqual(
      sandbox.readState().connectors.map((c) => c.key),
      ['trace'],
    );

    // Disabled canonical connector: enable in place and still remove legacy.
    seed({ enabled: false });
    const enabled = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(enabled.status, 0, enabled.stderr);
    assert.ok(enabled.json.actions.some((a) => a.action === 'enabled'));
    assert.ok(enabled.json.actions.some((a) => a.action === 'removed-legacy'));
    assert.deepEqual(
      sandbox.readState().connectors.map((c) => c.key),
      ['trace'],
    );

    // Legacy connector with unexposed stored env is refused without --force,
    // leaving both connectors and the stored values untouched.
    seed();
    const before = sandbox.readState();
    before.connectors[1].envKeys = ['TRACE_MCP_DATA_DIR'];
    before.secrets = { 'trace-mcp': { env: { TRACE_MCP_DATA_DIR: '/tmp/legacy-data' } } };
    sandbox.writeState(before);
    const refused = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(refused.status, 1);
    assert.match(refused.json.error, /refusing to replace trace-mcp \(legacy\)/);
    assert.deepEqual(
      sandbox.readState().connectors.map((c) => c.key),
      ['trace', 'trace-mcp'],
    );
    assert.equal(
      sandbox.readState().secrets['trace-mcp'].env.TRACE_MCP_DATA_DIR,
      '/tmp/legacy-data',
    );

    // --force honors the migration and drops the legacy connector.
    const forced = run(CONNECT, ['connect', '--no-test', '--force', '--json'], sandbox);
    assert.equal(forced.status, 0, forced.stderr);
    assert.ok(forced.json.actions.some((a) => a.action === 'removed-legacy'));
    assert.deepEqual(
      sandbox.readState().connectors.map((c) => c.key),
      ['trace'],
    );
    assert.equal(sandbox.readState().secrets['trace-mcp'], undefined);
  });

  it('applies explicit --name/--project/--exclude-project on a matching connector', () => {
    const seed = (overrides = {}) =>
      sandbox.writeState({
        connectors: [
          {
            key: 'trace',
            name: 'trace',
            transport: 'stdio',
            command: sandbox.tracePath,
            args: ['serve'],
            envKeys: [],
            enabled: true,
            status: 'connected',
            tools: ['search'],
            ...overrides,
          },
        ],
        calls: [],
        secrets: {},
      });

    // --name alone triggers an update and is applied; args stay canonical.
    seed();
    const named = run(
      CONNECT,
      ['connect', '--name', 'Custom Trace', '--no-test', '--json'],
      sandbox,
    );
    assert.equal(named.status, 0, named.stderr);
    assert.ok(named.json.actions.some((a) => a.action === 'updated'));
    let connector = sandbox.readState().connectors[0];
    assert.equal(connector.name, 'Custom Trace');
    assert.deepEqual(connector.args, ['serve']);

    // --project triggers an update and sets the project scope.
    seed();
    const scoped = run(
      CONNECT,
      ['connect', '--project', 'proj-a', '--project', 'proj-b', '--no-test', '--json'],
      sandbox,
    );
    assert.equal(scoped.status, 0, scoped.stderr);
    assert.ok(scoped.json.actions.some((a) => a.action === 'updated'));
    connector = sandbox.readState().connectors[0];
    assert.deepEqual(connector.projectIds, ['proj-a', 'proj-b']);

    // --exclude-project triggers an update and sets the exclusion scope.
    seed();
    const excluded = run(
      CONNECT,
      ['connect', '--exclude-project', 'proj-x', '--no-test', '--json'],
      sandbox,
    );
    assert.equal(excluded.status, 0, excluded.stderr);
    assert.ok(excluded.json.actions.some((a) => a.action === 'updated'));
    connector = sandbox.readState().connectors[0];
    assert.deepEqual(connector.excludedProjectIds, ['proj-x']);
    assert.equal(connector.projectIds, undefined);

    // Disabled connector + explicit scope flag re-adds enabled with the scope.
    seed({ enabled: false });
    const enabledScoped = run(
      CONNECT,
      ['connect', '--project', 'proj-a', '--no-test', '--json'],
      sandbox,
    );
    assert.equal(enabledScoped.status, 0, enabledScoped.stderr);
    assert.ok(enabledScoped.json.actions.some((a) => a.action === 'updated'));
    connector = sandbox.readState().connectors[0];
    assert.equal(connector.enabled, true);
    assert.deepEqual(connector.projectIds, ['proj-a']);

    // Dry-run reports the planned update and changes nothing.
    seed();
    const dry = run(CONNECT, ['connect', '--name', 'Custom Trace', '--dry-run', '--json'], sandbox);
    assert.equal(dry.status, 0, dry.stderr);
    assert.ok(dry.json.actions.some((a) => a.action === 'would-update'));
    assert.equal(sandbox.readState().connectors[0].name, 'trace');
  });

  it('reports a missing ao CLI and unknown options with nonzero exit', () => {
    const missing = run(CONNECT, ['status', '--json'], sandbox, {
      HOME: path.join(sandbox.home, 'empty-home'),
      TRACE_MCP_AO_BIN: '/nonexistent/ao',
      PATH: '/nonexistent',
    });
    assert.equal(missing.status, 1);
    assert.match(missing.json.error, /Orchestrator CLI \(ao\) not found/);
    const bad = run(CONNECT, ['connect', '--preset', 'nope'], sandbox);
    assert.equal(bad.status, 2);
    assert.match(bad.stderr, /Unknown preset/);
  });
});

describe('orchestrator-verify script', { skip: SKIP_ON_WIN }, () => {
  it('fails when the connector is missing and when it is disabled', () => {
    const missing = run(VERIFY, ['--json', '--skip-mcp', '--skip-skill'], sandbox);
    assert.equal(missing.status, 1);
    assert.ok(missing.json.checks.some((c) => c.name === 'connector-list' && c.status === 'fail'));

    const connected = run(CONNECT, ['connect', '--no-test', '--json'], sandbox);
    assert.equal(connected.status, 0, connected.stderr);
    const state = sandbox.readState();
    state.connectors[0].enabled = false;
    sandbox.writeState(state);
    const disabled = run(
      VERIFY,
      ['--json', '--skip-connector-test', '--skip-mcp', '--skip-skill'],
      sandbox,
    );
    assert.equal(disabled.status, 1);
    assert.ok(
      disabled.json.checks.some((c) => c.name === 'connector-enabled' && c.status === 'fail'),
    );
  });

  it('supports direct-only verification and engine fallback diagnostics', () => {
    const direct = run(
      VERIFY,
      ['--json', '--direct-only', '--skip-skill', '--expect-preset', 'minimal'],
      sandbox,
    );
    assert.equal(direct.status, 0, direct.stderr);
    assert.ok(direct.json.checks.some((c) => c.name === 'ao-cli' && c.status === 'warn'));
    assert.equal(direct.json.direct.preset.active_preset, 'minimal');

    const rustFallback = run(
      VERIFY,
      ['--json', '--direct-only', '--skip-skill', '--expect-engine', 'rust'],
      sandbox,
      { TRACE_MCP_ENGINE: 'rust', TRACE_MCP_RUST_BIN: path.join(sandbox.home, 'missing-rust') },
    );
    assert.equal(rustFallback.status, 1);
    const engine = rustFallback.json.checks.find((c) => c.name === 'engine');
    assert.equal(engine.status, 'fail');
    assert.equal(engine.data.effective, 'ts');
    assert.equal(engine.data.fallback, true);

    const rustForcedTs = run(
      VERIFY,
      ['--json', '--direct-only', '--skip-skill', '--expect-engine', 'ts'],
      sandbox,
      {
        TRACE_MCP_ENGINE: 'rust',
        TRACE_MCP_RUST_BIN: path.join(sandbox.home, 'missing-rust'),
        TRACE_MCP_NO_RUST: '1',
      },
    );
    assert.equal(rustForcedTs.status, 0, rustForcedTs.stderr);
    const engineTs = rustForcedTs.json.checks.find((c) => c.name === 'engine');
    assert.equal(engineTs.data.source, 'TRACE_MCP_NO_RUST');
    assert.equal(engineTs.data.effective, 'ts');
  });
});

describe('orchestrator-skill script', { skip: SKIP_ON_WIN }, () => {
  it('installs, reports, protects foreign folders and prints instructions', () => {
    const status = run(SKILL, ['status', '--json'], sandbox);
    assert.equal(status.status, 0, status.stderr);
    assert.equal(status.json.summary.allMissing, true);

    const installed = run(SKILL, ['install', '--json'], sandbox);
    assert.equal(installed.status, 0, installed.stderr);
    assert.equal(installed.json.targets[0].action, 'created');
    const target = installed.json.targets[0].target;
    assert.ok(fs.existsSync(path.join(target, 'SKILL.md')));
    assert.ok(fs.existsSync(path.join(target, '.trace-mcp-managed')));

    const after = run(SKILL, ['status', '--json'], sandbox);
    assert.equal(after.json.summary.allInstalled, true);

    // A foreign folder with different content is skipped unless --force.
    fs.writeFileSync(path.join(target, 'SKILL.md'), 'foreign content');
    fs.writeFileSync(path.join(target, 'stale-notes.md'), 'leftover');
    fs.mkdirSync(path.join(target, 'references'), { recursive: true });
    fs.writeFileSync(path.join(target, 'references', 'old.md'), 'old reference');
    fs.rmSync(path.join(target, '.trace-mcp-managed'));
    const foreign = run(SKILL, ['install', '--json'], sandbox);
    assert.equal(foreign.status, 1);
    assert.equal(foreign.json.targets[0].action, 'skipped-foreign');
    assert.equal(fs.readFileSync(path.join(target, 'SKILL.md'), 'utf8'), 'foreign content');

    // --force replaces the whole folder (no merge), so stale files are gone
    // and a second --force converges to already_installed.
    const restored = run(SKILL, ['install', '--force', '--json'], sandbox);
    assert.equal(restored.status, 0, restored.stderr);
    assert.equal(restored.json.targets[0].action, 'updated');
    assert.equal(fs.existsSync(path.join(target, 'stale-notes.md')), false);
    assert.equal(fs.existsSync(path.join(target, 'references', 'old.md')), false);
    assert.match(fs.readFileSync(path.join(target, 'SKILL.md'), 'utf8'), /trace/);
    const converged = run(SKILL, ['install', '--json'], sandbox);
    assert.equal(converged.status, 0, converged.stderr);
    assert.equal(converged.json.targets[0].action, 'already_installed');
    assert.equal(run(SKILL, ['status', '--json'], sandbox).json.summary.allInstalled, true);

    // An owned folder that gained an extra file is repaired by a plain install.
    fs.writeFileSync(path.join(target, 'stray.txt'), 'extra');
    const outdated = run(SKILL, ['status', '--json'], sandbox);
    assert.equal(outdated.json.statuses[0].status, 'outdated');
    const repaired = run(SKILL, ['install', '--json'], sandbox);
    assert.equal(repaired.status, 0, repaired.stderr);
    assert.equal(repaired.json.targets[0].action, 'updated');
    assert.equal(fs.existsSync(path.join(target, 'stray.txt')), false);
    assert.equal(run(SKILL, ['status', '--json'], sandbox).json.summary.allInstalled, true);

    const uninstalled = run(SKILL, ['uninstall', '--json'], sandbox);
    assert.equal(uninstalled.status, 0, uninstalled.stderr);
    assert.equal(uninstalled.json.targets[0].action, 'removed');

    const instructions = run(SKILL, ['print-instructions', '--json'], sandbox);
    assert.equal(instructions.status, 0, instructions.stderr);
    assert.match(instructions.json.content, /<!-- trace-mcp:orchestrator:start -->/);
    assert.match(instructions.json.content, /trace-mcp:orchestrator:end/);
  });
});
