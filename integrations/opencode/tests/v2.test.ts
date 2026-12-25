import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import { setupTraceMcpV2 } from '../plugin/lib/v2.ts';
import { projectHash } from '../plugin/lib/context.ts';

interface HarnessOptions {
  options?: Record<string, unknown>;
  repo?: string;
  home?: string;
}

function makeV2Harness(opts: HarnessOptions = {}) {
  const home = opts.home ?? fs.mkdtempSync(path.join(os.tmpdir(), 'trace-v2-home-'));
  const repo = opts.repo ?? path.join(home, 'repo');
  fs.mkdirSync(path.join(repo, 'src'), { recursive: true });
  fs.writeFileSync(path.join(repo, 'src', 'app.ts'), 'export const a = 1;\n');
  fs.writeFileSync(path.join(repo, '.env'), 'SECRET=1\n');

  const hooks: Record<string, (event: any) => any> = {};
  const disposals: Array<() => void> = [];
  const eventQueue: any[] = [];
  let wake: (() => void) | null = null;
  let aborted = false;
  const subscriptions: Array<{ types?: string[]; signal?: AbortSignal }> = [];

  const context: any = {
    location: { directory: repo },
    options: opts.options ?? {},
    tool: {
      hook: async (name: string, cb: (e: any) => any) => {
        hooks[`tool:${name}`] = cb;
        return { dispose: () => disposals.push(() => {}) };
      },
    },
    session: {
      hook: async (name: string, cb: (e: any) => any) => {
        hooks[`session:${name}`] = cb;
        return { dispose: () => disposals.push(() => {}) };
      },
    },
    event: {
      subscribe: (o: { types?: string[]; signal?: AbortSignal } = {}) => {
        subscriptions.push(o);
        return (async function* () {
          for (;;) {
            if (o.signal?.aborted) {
              aborted = true;
              return;
            }
            if (eventQueue.length === 0) {
              await new Promise<void>((resolve) => {
                wake = resolve;
                if (o.signal) {
                  if (o.signal.aborted) resolve();
                  else o.signal.addEventListener('abort', () => resolve(), { once: true });
                }
              });
            }
            if (o.signal?.aborted) {
              aborted = true;
              return;
            }
            const ev = eventQueue.shift();
            if (ev) yield ev;
          }
        })();
      },
    },
  };

  const ready = setupTraceMcpV2(context, {
    home,
    tmpdir: path.join(home, 'tmp'),
    env: {},
    now: () => 1_700_000_000_000,
  });

  return {
    home,
    repo,
    hooks,
    context,
    ready,
    subscriptions,
    emit(event: any) {
      eventQueue.push(event);
      wake?.();
      wake = null;
    },
    get aborted() {
      return aborted;
    },
    disposals,
  };
}

describe('v2 plugin: hook registration and prompt/context hooks', () => {
  it('registers tool + session hooks and subscribes to lifecycle events', async () => {
    const h = makeV2Harness();
    const cleanup = await h.ready;
    assert.equal(typeof cleanup, 'function');
    assert.ok(h.hooks['tool:execute.before']);
    assert.ok(h.hooks['tool:execute.after']);
    assert.ok(h.hooks['session:prompt']);
    assert.ok(h.hooks['session:context']);
    assert.ok(h.hooks['session:compaction']);
    assert.ok(h.subscriptions.length === 1);
    assert.ok(h.subscriptions[0].types?.includes('session.compaction.ended'));
    assert.ok(h.subscriptions[0].signal instanceof AbortSignal);
    await cleanup();
    assert.equal(h.aborted, true);
  });

  it('prompt hook resets streak and context hook injects the routing hint', async () => {
    const h = makeV2Harness();
    await h.ready;
    h.hooks['session:prompt']({ sessionID: 's1', prompt: { text: 'add a helper' } });
    const event = { sessionID: 's1', system: [] as any[] };
    h.hooks['session:context'](event);
    const text = event.system.map((p: any) => p.text).join('\n');
    assert.equal(event.system[0].type, 'text');
    assert.match(text, /trace-mcp connected/);
    assert.match(text, /get_task_context/);
    assert.match(text, /mode:"pack"/);
    assert.match(text, /verify_patch/);
    assert.match(text, /no project_map\/outline\/search\/read\/grep\/shell first/);
    assert.match(text, /tools\.trace\./);
    assert.doesNotMatch(text, /trace_get_project_map/);
    // The queued first-prompt hint is consumed once.
    const event2 = { sessionID: 's1', system: [] as any[] };
    h.hooks['session:context'](event2);
    assert.doesNotMatch(
      event2.system.map((p: any) => p.text).join('\n'),
      /no project_map\/outline\/search\/read\/grep\/shell first/,
    );
  });

  it('relationship prompts inject relationship guidance into the system array', async () => {
    const h = makeV2Harness();
    await h.ready;
    h.hooks['session:prompt']({ sessionID: 's1', prompt: { text: 'who calls parseConfig?' } });
    const event = { sessionID: 's1', system: [{ type: 'text', text: 'base' }] };
    h.hooks['session:context'](event);
    const text = event.system.map((p: any) => p.text).join('\n');
    assert.match(text, /find_usages/);
    // pushes objects alongside existing object entries
    assert.equal(typeof event.system[1], 'object');
    assert.equal(event.system[1].type, 'text');
  });
});

describe('v2 plugin: tool guard', () => {
  it('routes the first native code read and allows after a trace tool consultation', async () => {
    const h = makeV2Harness({ options: { guardOptions: {} } });
    await h.ready;
    const file = path.join(h.repo, 'src', 'app.ts');
    const before = (tool: string, input: unknown, id = 'c1') =>
      h.hooks['tool:execute.before']({
        tool,
        sessionID: 's1',
        id,
        input,
        status: 'pending',
      });
    assert.throws(() => before('read', { path: file }, 'c1'), /get_task_context/);
    // consultation unlocks the file
    assert.doesNotThrow(() => before('trace_get_outline', { path: 'src/app.ts' }, 't1'));
    assert.doesNotThrow(() => before('read', { path: file }, 'c2'));
  });

  it('stops follow-up tool calls after a successful verify_patch', async () => {
    const h = makeV2Harness({ options: { guardOptions: {} } });
    await h.ready;
    const code =
      'const p = await tools.trace.get_task_context({ task: "add", mode: "pack" });\n' +
      'return await tools.trace.verify_patch({ pack_id: p.packId, patch: { files: {} }, apply_on_pass: true });';
    assert.doesNotThrow(() =>
      h.hooks['tool:execute.before']({
        tool: 'execute',
        sessionID: 's1',
        id: 'p1',
        input: { code },
      }),
    );
    h.hooks['tool:execute.after']({
      tool: 'execute',
      sessionID: 's1',
      id: 'p1',
      input: { code },
      status: 'completed',
      result: { output: '{"ok":true,"applied":true,"next":"done"}' },
    });
    assert.throws(
      () =>
        h.hooks['tool:execute.before']({
          tool: 'read',
          sessionID: 's1',
          id: 'r1',
          input: { path: path.join(h.repo, 'src', 'app.ts') },
        }),
      /STOP/,
    );
    // A corrective verify_patch is allowed after a passing apply.
    assert.doesNotThrow(() =>
      h.hooks['tool:execute.before']({
        tool: 'execute',
        sessionID: 's1',
        id: 'p2',
        input: {
          code: 'return await tools.trace.verify_patch({ pack_id: "p", patch: { files: {} }, apply_on_pass: true });',
        },
      }),
    );
    const ctx = { sessionID: 's1', system: [] as any[] };
    h.hooks['session:context'](ctx);
    assert.match(ctx.system.map((p: any) => p.text).join('\n'), /verify_patch already applied/);
  });

  it('records Code Mode execute trace calls and unlocks a later native read', async () => {
    const h = makeV2Harness({ options: { guardOptions: { navigationMin: 0 } } });
    await h.ready;
    assert.doesNotThrow(() =>
      h.hooks['tool:execute.before']({
        tool: 'execute',
        sessionID: 's1',
        id: 'x1',
        input: { code: 'return await tools["trace"].get_outline({ path: "src/app.ts" });' },
      }),
    );
    assert.doesNotThrow(() =>
      h.hooks['tool:execute.before']({
        tool: 'read',
        sessionID: 's1',
        id: 'r1',
        input: { path: path.join(h.repo, 'src', 'app.ts') },
      }),
    );
  });

  it('blocks .env immediately with get_env_vars guidance', async () => {
    const h = makeV2Harness({ options: { guardOptions: { navigationMin: 9 } } });
    await h.ready;
    assert.throws(
      () =>
        h.hooks['tool:execute.before']({
          tool: 'read',
          sessionID: 's1',
          id: 'e1',
          input: { path: path.join(h.repo, '.env') },
        }),
      /get_env_vars/,
    );
  });

  it('advisory mode appends warnings to the tool result in execute.after', async () => {
    const h = makeV2Harness({
      options: { guard: 'advisory', guardOptions: { navigationMin: 0 } },
    });
    await h.ready;
    const before = {
      tool: 'bash',
      sessionID: 's1',
      id: 'b1',
      input: { command: 'cat src/app.ts' },
    };
    assert.doesNotThrow(() => h.hooks['tool:execute.before'](before));
    const afterEvent = {
      ...before,
      status: 'completed',
      result: { output: 'file contents' },
    };
    h.hooks['tool:execute.after'](afterEvent);
    assert.match(afterEvent.result.output, /file contents/);
    assert.match(afterEvent.result.output, /trace-mcp guard/);
    assert.match(afterEvent.result.output, /get_outline|search/);
  });

  it('off mode passes everything through', async () => {
    const h = makeV2Harness({ options: { guard: 'off', guardOptions: { navigationMin: 0 } } });
    await h.ready;
    assert.doesNotThrow(() =>
      h.hooks['tool:execute.before']({
        tool: 'bash',
        sessionID: 's1',
        id: 'b1',
        input: { command: 'cat .env' },
      }),
    );
  });
});

describe('v2 plugin: compaction and events', () => {
  it('compaction hook injects guidance + snapshot into event.system', async () => {
    const h = makeV2Harness();
    await h.ready;
    const sessions = path.join(h.home, '.trace-mcp', 'sessions');
    fs.mkdirSync(sessions, { recursive: true });
    fs.writeFileSync(
      path.join(sessions, `${projectHash(h.repo)}-snapshot.json`),
      JSON.stringify({ markdown: 'v2 snapshot body' }),
    );
    const event = { sessionID: 's1', system: [] as any[] };
    h.hooks['session:compaction'](event);
    const text = event.system.map((p: any) => p.text).join('\n');
    assert.match(text, /trace-mcp was used/);
    assert.match(text, /get_task_context.*first/);
    assert.match(text, /mode: "pack"/);
    assert.match(text, /verify_patch/);
    assert.match(text, /v2 snapshot body/);
    assert.equal(event.system[0].type, 'text');
  });

  it('session.compaction.ended queues a recovery reminder and session.deleted cleans state', async () => {
    const h = makeV2Harness({ options: { guardOptions: { navigationMin: 0 } } });
    await h.ready;
    // generate some state: read denied then state cleaned
    assert.throws(() =>
      h.hooks['tool:execute.before']({
        tool: 'read',
        sessionID: 's1',
        id: 'c1',
        input: { path: path.join(h.repo, 'src', 'app.ts') },
      }),
    );
    h.emit({ type: 'session.compaction.ended', data: { sessionID: 's1', text: 'summary' } });
    await new Promise((r) => setTimeout(r, 10));
    const ctxEvent = { sessionID: 's1', system: [] as any[] };
    h.hooks['session:context'](ctxEvent);
    assert.match(ctxEvent.system.map((p: any) => p.text).join('\n'), /compacted|compaction/i);
    assert.match(ctxEvent.system.map((p: any) => p.text).join('\n'), /get_task_context/);
    assert.match(ctxEvent.system.map((p: any) => p.text).join('\n'), /verify_patch/);

    h.emit({ type: 'session.deleted', data: { sessionID: 's1' } });
    await new Promise((r) => setTimeout(r, 10));
    // state cleared: first read is denied again (streak reset, no latch)
    assert.throws(() =>
      h.hooks['tool:execute.before']({
        tool: 'read',
        sessionID: 's1',
        id: 'c2',
        input: { path: path.join(h.repo, 'src', 'app.ts') },
      }),
    );
  });
});
