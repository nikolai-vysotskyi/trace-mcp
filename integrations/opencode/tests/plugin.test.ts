import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import traceMcpEntry from '../plugin/trace-mcp.ts';
import { createTraceMcpPlugin, defaultAssetPaths, type OpenCodeHooks } from '../plugin/lib/v1.ts';
import traceMcpPluginV1 from '../plugin/lib/v1.ts';

function tempEnv() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-opencode-plugin-'));
  const repo = path.join(home, 'repo');
  fs.mkdirSync(path.join(repo, 'src'), { recursive: true });
  fs.writeFileSync(path.join(repo, 'src', 'app.ts'), 'export const a = 1;\n');
  fs.writeFileSync(path.join(repo, '.env'), 'SECRET=1\n');
  return { home, repo, tmp: path.join(home, 'tmp') };
}

async function makeHooks(env = tempEnv(), options = {}) {
  return createTraceMcpPlugin({ directory: env.repo }, options, {
    home: env.home,
    tmpdir: env.tmp,
    env: {},
    now: () => 1_700_000_000_000,
  });
}

async function before(
  hooks: OpenCodeHooks,
  sessionID: string,
  tool: string,
  args: Record<string, unknown>,
  callID = 'call-1',
) {
  return hooks['tool.execute.before']!({ sessionID, tool, callID }, { args });
}

describe('classic plugin: module shape and config hook', () => {
  it('default export is a dual v1/v2 plugin object and asset paths exist', async () => {
    assert.equal(typeof traceMcpEntry, 'object');
    assert.equal(traceMcpEntry.id, 'trace-mcp.opencode');
    assert.equal(typeof traceMcpEntry.server, 'function');
    assert.equal(typeof traceMcpEntry.setup, 'function');
    assert.equal(typeof traceMcpPluginV1, 'function');
    const paths = defaultAssetPaths(import.meta.url);
    assert.ok(paths.instructionsPath && fs.existsSync(paths.instructionsPath));
    assert.match(paths.instructionsPath, /instructions\/trace-mcp\.md$/);
    assert.ok(
      paths.skillsPath && fs.existsSync(path.join(paths.skillsPath, 'trace-mcp', 'SKILL.md')),
    );
  });

  it('config hook registers the trace MCP entry with the minimal preset plus instructions', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env);
    const config: Record<string, unknown> = { theme: 'dark' };
    await hooks.config!(config);
    const mcp = config.mcp as any;
    assert.deepEqual(mcp.trace, {
      type: 'local',
      command: ['trace-mcp', 'serve', '--preset', 'minimal'],
      enabled: true,
    });
    assert.equal(config.theme, 'dark');
    assert.ok(Array.isArray(config.instructions));
    assert.match((config.instructions as string[])[0], /instructions\/trace-mcp\.md$/);
    assert.ok(Array.isArray((config.skills as any).paths));
  });

  it('config hook is idempotent and preserves existing config', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env);
    const config: Record<string, unknown> = {
      mcp: {
        trace: {
          type: 'local',
          command: ['trace-mcp', 'serve', '--preset', 'router'],
          enabled: true,
        },
      },
    };
    await hooks.config!(config);
    assert.deepEqual((config.mcp as any).trace.command, [
      'trace-mcp',
      'serve',
      '--preset',
      'router',
    ]);
  });
});

describe('classic plugin: prompt and system hints', () => {
  it('chat.message analysis queues a first-prompt hint into the system transform', async () => {
    const hooks = await makeHooks();
    await hooks['chat.message']!(
      { sessionID: 's1' },
      { parts: [{ type: 'text', text: 'add a helper' }] },
    );
    const out: { system: string[] } = { system: [] };
    await hooks['experimental.chat.system.transform']!({ sessionID: 's1' }, out);
    const joined = out.system.join('\n');
    assert.match(joined, /trace-mcp connected/);
    assert.match(joined, /trace_get_task_context/);
    assert.match(joined, /mode:"pack"/);
    assert.match(joined, /trace_verify_patch/);
    assert.match(joined, /apply_on_pass:true/);
    assert.match(joined, /no project_map\/outline\/search\/read\/grep\/shell first/);
    // v1 installs expose flat trace_ tools, never Code Mode syntax
    assert.doesNotMatch(joined, /tools\["trace"\]|tools\.trace\.|\bexecute\b|In Code Mode/);
    // queued hint consumed once; routing hint remains
    const out2: { system: string[] } = { system: [] };
    await hooks['experimental.chat.system.transform']!({ sessionID: 's1' }, out2);
    assert.ok(out2.system.length >= 1);
    assert.doesNotMatch(
      out2.system.join('\n'),
      /no project_map\/outline\/search\/read\/grep\/shell first/,
    );
  });

  it('relationship prompts add relationship guidance to the system prompt', async () => {
    const hooks = await makeHooks();
    await hooks['chat.message']!(
      { sessionID: 's1' },
      { parts: [{ type: 'text', text: 'who calls parseConfig?' }] },
    );
    const out: { system: string[] } = { system: [] };
    await hooks['experimental.chat.system.transform']!({ sessionID: 's1' }, out);
    const joined = out.system.join('\n');
    assert.match(joined, /trace_find_usages/);
    assert.doesNotMatch(joined, /tools\["trace"\]|tools\.trace\.|\bexecute\b/);
  });
});

describe('classic plugin: tool guard', () => {
  it('routes the first code read and code write to get_task_context / verify_patch by default', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env);
    const file = path.join(env.repo, 'src', 'app.ts');
    await assert.rejects(before(hooks, 's1', 'read', { path: file }, 'c1'), /get_task_context/);
    await assert.rejects(
      before(hooks, 's1', 'write', { path: file, content: 'x' }, 'w1'),
      /verify_patch/,
    );
    // Non-code writes stay allowed.
    await before(hooks, 's1', 'write', { path: path.join(env.repo, 'README.md') }, 'w2');
  });

  it('allows navigationMin-1 code reads and blocks the next with get_outline guidance', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env, { guardOptions: { navigationMin: 3 } });
    const file = path.join(env.repo, 'src', 'app.ts');
    await before(hooks, 's1', 'read', { filePath: file }, 'c1');
    await before(hooks, 's1', 'read', { filePath: file }, 'c2');
    await assert.rejects(before(hooks, 's1', 'read', { filePath: file }, 'c3'), /get_outline/);
  });

  it('unlocks a read after a trace tool consults the file, then enforces repeat-read limit', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env, { guardOptions: { navigationMin: 0 } });
    const file = path.join(env.repo, 'src', 'app.ts');
    await before(hooks, 's1', 'trace_get_outline', { path: 'src/app.ts' }, 't1');
    await before(hooks, 's1', 'read', { filePath: file }, 'r1');
    await before(hooks, 's1', 'read', { filePath: file }, 'r2');
    await before(hooks, 's1', 'read', { filePath: file }, 'r3');
    await assert.rejects(before(hooks, 's1', 'read', { filePath: file }, 'r4'), /get_symbol/);
  });

  it('blocks .env reads immediately and points to get_env_vars', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env);
    await assert.rejects(
      before(hooks, 's1', 'read', { filePath: path.join(env.repo, '.env') }, 'e1'),
      /get_env_vars/,
    );
  });

  it('relationship chat.message routes the first read immediately', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env);
    await hooks['chat.message']!(
      { sessionID: 's1' },
      { parts: [{ type: 'text', text: 'what breaks if I change parseConfig?' }] },
    );
    await assert.rejects(
      before(hooks, 's1', 'read', { filePath: path.join(env.repo, 'src', 'app.ts') }, 'c1'),
      /find_usages/,
    );
  });

  it('advisory mode allows the call and appends the warning to the tool output', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env, {
      guard: 'advisory',
      guardOptions: { navigationMin: 0 },
    });
    await before(hooks, 's1', 'read', { filePath: path.join(env.repo, 'src', 'app.ts') }, 'c1');
    const afterOut = { output: 'file contents' };
    await hooks['tool.execute.after']!(
      { sessionID: 's1', tool: 'read', callID: 'c1', args: {} },
      afterOut,
    );
    assert.match(afterOut.output, /file contents/);
    assert.match(afterOut.output, /trace-mcp guard/);
    assert.match(afterOut.output, /get_outline/);
  });

  it('off mode disables the guard entirely', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env, { guard: 'off', guardOptions: { navigationMin: 0 } });
    await before(hooks, 's1', 'read', { filePath: path.join(env.repo, '.env') }, 'e1');
    await before(hooks, 's1', 'bash', { command: 'cat src/app.ts' }, 'b1');
  });
});

describe('classic plugin: compaction and session events', () => {
  it('adds compaction guidance and the fresh snapshot', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env);
    const sessions = path.join(env.home, '.trace-mcp', 'sessions');
    fs.mkdirSync(sessions, { recursive: true });
    // project hash is sha256(path.resolve(repo))[:12]
    const { createHash } = await import('node:crypto');
    const hash = createHash('sha256').update(path.resolve(env.repo)).digest('hex').slice(0, 12);
    fs.writeFileSync(
      path.join(sessions, `${hash}-snapshot.json`),
      JSON.stringify({ markdown: 'snapshot: get_outline src/app.ts' }),
    );
    const out: { context: string[] } = { context: [] };
    await hooks['experimental.session.compacting']!({ sessionID: 's1' }, out);
    assert.ok(out.context.length >= 1);
    assert.match(out.context.join('\n'), /trace-mcp was used/);
    assert.match(out.context.join('\n'), /get_task_context.*first/);
    assert.match(out.context.join('\n'), /mode: "pack"/);
    assert.match(out.context.join('\n'), /verify_patch/);
    assert.match(out.context.join('\n'), /snapshot: get_outline/);
  });

  it('cleans up per-session state on session.deleted', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env, { guardOptions: { navigationMin: 0 } });
    const file = path.join(env.repo, 'src', 'app.ts');
    await assert.rejects(before(hooks, 's1', 'read', { filePath: file }, 'c1'), /get_outline/);
    await hooks.event!({ event: { type: 'session.deleted', properties: { info: { id: 's1' } } } });
    // fresh state: the guard must deny again rather than stay auto-degraded
    await assert.rejects(before(hooks, 's1', 'read', { filePath: file }, 'c2'), /get_outline/);
  });

  it('queues a reminder after session.compacted', async () => {
    const env = tempEnv();
    const hooks = await makeHooks(env);
    await hooks.event!({ event: { type: 'session.compacted', properties: { sessionID: 's1' } } });
    const out: { system: string[] } = { system: [] };
    await hooks['experimental.chat.system.transform']!({ sessionID: 's1' }, out);
    assert.match(out.system.join('\n'), /compacted/);
    assert.match(out.system.join('\n'), /trace_get_task_context/);
    assert.match(out.system.join('\n'), /trace_verify_patch/);
  });
});
