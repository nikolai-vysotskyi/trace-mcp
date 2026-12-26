import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import {
  DONE_HINT,
  PACK_ANSWER_HINT,
  PACK_PATCH_HINT,
  PACK_STOP_MESSAGE,
  RELATIONSHIP_HINT,
  ROUTING_HINT,
  buildCompactionContext,
  buildFirstPromptHint,
  projectHash,
  readFreshSnapshot,
  snapshotCandidates,
} from '../plugin/lib/context.ts';

function tempProject() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-context-home-'));
  const root = path.join(home, 'repo');
  fs.mkdirSync(root, { recursive: true });
  return { home, root };
}

describe('routing hints', () => {
  it('builds the first-prompt hint and adds relationship routing when relevant', () => {
    const plain = buildFirstPromptHint('add a helper');
    assert.match(plain ?? '', /get_task_context/);
    assert.match(plain ?? '', /mode:"pack"/);
    assert.match(plain ?? '', /verify_patch/);
    assert.doesNotMatch(plain ?? '', /Relationship question|relationship question/);
    const rel = buildFirstPromptHint('who calls parseConfig?');
    assert.match(rel ?? '', /relationship question/i);
    assert.match(rel ?? '', /find_usages/);
    assert.match(RELATIONSHIP_HINT, /get_call_graph/);
    assert.match(ROUTING_HINT, /tools\.trace\./);
    assert.match(ROUTING_HINT, /verify_patch/);
  });

  it('provides compact post-pack stop hints for comprehension and edit packs', () => {
    assert.match(PACK_ANSWER_HINT, /Answer now from the pack/);
    assert.match(PACK_ANSWER_HINT, /no more tool calls/);
    assert.match(PACK_PATCH_HINT, /verify_patch/);
    assert.match(PACK_PATCH_HINT, /single-line `old` anchors/);
    assert.match(PACK_PATCH_HINT, /apply_on_pass:true/);
    assert.match(PACK_STOP_MESSAGE, /Pack already delivered/);
    assert.match(PACK_STOP_MESSAGE, /no more tool calls/);
    assert.match(PACK_STOP_MESSAGE, /Answer now from the pack/);
    assert.match(PACK_STOP_MESSAGE, /verify_patch/);
    assert.match(PACK_STOP_MESSAGE, /apply_on_pass:true/);
    assert.match(PACK_STOP_MESSAGE, /single-line `old` anchors/);
    assert.match(DONE_HINT, /verify_patch applied/);
    assert.match(DONE_HINT, /STOP/);
  });
});

describe('snapshots and compaction context', () => {
  it('finds the snapshot under TRACE_MCP_DATA_DIR or ~/.trace-mcp', () => {
    const { home, root } = tempProject();
    const candidates = snapshotCandidates(root, { home, env: {} });
    assert.ok(
      candidates.includes(
        path.join(home, '.trace-mcp', 'sessions', `${projectHash(root)}-snapshot.json`),
      ),
    );
    const override = snapshotCandidates(root, {
      home,
      env: { TRACE_MCP_DATA_DIR: '/custom/trace' },
    });
    assert.ok(
      override.includes(
        path.join('/custom/trace', 'sessions', `${projectHash(root)}-snapshot.json`),
      ),
    );
  });

  it('reads a fresh snapshot and ignores stale ones', () => {
    const { home, root } = tempProject();
    const dir = path.join(home, '.trace-mcp', 'sessions');
    fs.mkdirSync(dir, { recursive: true });
    const file = path.join(dir, `${projectHash(root)}-snapshot.json`);
    const now = Date.now();
    fs.writeFileSync(
      file,
      JSON.stringify({ markdown: '# Session\nConsulted get_outline on src/a.ts' }),
    );
    fs.utimesSync(file, new Date(now - 1000), new Date(now - 1000));

    const fresh = readFreshSnapshot(root, { home, env: {}, now: () => now });
    assert.ok(fresh);
    assert.match(fresh?.markdown ?? '', /Consulted get_outline/);
    assert.equal(fresh?.path, file);

    const stale = readFreshSnapshot(root, {
      home,
      env: {},
      now: () => now + 20 * 60 * 1000,
    });
    assert.equal(stale, null);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('truncates oversized snapshots', () => {
    const { home, root } = tempProject();
    const dir = path.join(home, '.trace-mcp', 'sessions');
    fs.mkdirSync(dir, { recursive: true });
    const file = path.join(dir, `${projectHash(root)}-snapshot.json`);
    fs.writeFileSync(file, JSON.stringify({ markdown: 'x'.repeat(10_000) }));
    const snap = readFreshSnapshot(root, { home, env: {}, now: () => Date.now() });
    assert.ok(snap?.truncated);
    assert.ok((snap?.markdown.length ?? 0) < 7000);
    assert.match(snap?.markdown ?? '', /snapshot truncated/);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('builds compaction context with static guidance, consulted files and snapshot', () => {
    const { home, root } = tempProject();
    const dir = path.join(home, '.trace-mcp', 'sessions');
    fs.mkdirSync(dir, { recursive: true });
    const file = path.join(dir, `${projectHash(root)}-snapshot.json`);
    fs.writeFileSync(file, JSON.stringify({ markdown: 'snapshot body' }));

    const ctx = buildCompactionContext({
      projectRoot: root,
      home,
      env: {},
      consultedFiles: ['src/a.ts', '/repo/src/b.ts', 'src/a.ts'],
    });
    assert.equal(ctx.length, 3);
    assert.match(ctx[0], /trace-mcp was used/);
    assert.match(ctx[0], /After compaction/);
    assert.match(ctx[0], /get_task_context.*first/);
    assert.match(ctx[0], /mode: "pack"/);
    assert.match(ctx[0], /verify_patch/);
    assert.match(ctx[1], /src\/a\.ts/);
    assert.match(ctx[1], /\/repo\/src\/b\.ts/);
    assert.equal(ctx[1].match(/src\/a\.ts/g)?.length, 1);
    assert.match(ctx[2], /snapshot body/);

    const noSnap = buildCompactionContext({
      projectRoot: root,
      home,
      env: {},
      includeSnapshot: false,
    });
    assert.equal(noSnap.length, 1);
    fs.rmSync(home, { recursive: true, force: true });
  });
});
