import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

const HOOK = path.resolve('hooks/trace-mcp-pack-latch.sh');

describe.skipIf(process.platform === 'win32')('trace-mcp-pack-latch.sh', () => {
  let tmp: string;
  let sessionId: string;
  let readsDir: string;

  beforeEach(() => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-pack-latch-'));
    sessionId = `latch-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    readsDir = path.join(tmp, `trace-mcp-reads-${sessionId}`);
  });

  afterEach(() => {
    fs.rmSync(tmp, { recursive: true, force: true });
  });

  function run(payload: Record<string, unknown>): { status: number; stdout: string } {
    const res = spawnSync('bash', [HOOK], {
      input: JSON.stringify(payload),
      env: { ...process.env, TMPDIR: tmp },
      encoding: 'utf-8',
      timeout: 15_000,
    });
    return { status: res.status ?? 1, stdout: (res.stdout ?? '').trim() };
  }

  function packPayload(kind: 'json' | 'markdown' = 'json') {
    const text =
      kind === 'json'
        ? JSON.stringify({ packId: '0123456789abcdef', files: [], checks: [] })
        : '# pack\n\nno id here';
    return {
      session_id: sessionId,
      tool_name: 'mcp__plugin_trace-mcp_trace__get_task_context',
      tool_input: { task: 'x', mode: 'pack' },
      tool_response: { content: [{ type: 'text', text }] },
    };
  }

  it('parses cleanly and stays silent for non-trace tools', () => {
    const res = run({ session_id: sessionId, tool_name: 'Bash', tool_input: {} });
    expect(res.status).toBe(0);
    expect(res.stdout).toBe('');
    expect(fs.existsSync(readsDir)).toBe(false);
  });

  it('records a delivered pack as edit when the prompt edit-intent is 1', () => {
    fs.mkdirSync(readsDir, { recursive: true });
    fs.writeFileSync(path.join(readsDir, '.edit-intent'), '1\n');

    const res = run(packPayload());
    expect(res.status).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.pack-done'))).toBe(true);
    expect(fs.readFileSync(path.join(readsDir, '.pack-kind'), 'utf8').trim()).toBe('edit');
    expect(res.stdout).toContain('verify_patch');
  });

  it('records a delivered pack as answer for comprehension prompts', () => {
    const res = run(packPayload());
    expect(res.status).toBe(0);
    expect(fs.readFileSync(path.join(readsDir, '.pack-kind'), 'utf8').trim()).toBe('answer');
    expect(res.stdout).toMatch(/Answer now/i);
  });

  it('trusts the pack mode over the prompt heuristic', () => {
    fs.mkdirSync(readsDir, { recursive: true });
    // Prompt heuristic wrongly says edit, pack says understand → answer latch.
    fs.writeFileSync(path.join(readsDir, '.edit-intent'), '1\n');
    const understand = run({
      session_id: sessionId,
      tool_name: 'mcp__plugin_trace-mcp_trace__get_task_context',
      tool_input: { task: 'explain the flow', mode: 'pack' },
      tool_response: {
        content: [
          {
            type: 'text',
            text: JSON.stringify({
              packId: '0123456789abcdef',
              mode: 'understand',
              files: [],
              checks: [],
            }),
          },
        ],
      },
    });
    expect(understand.status).toBe(0);
    expect(fs.readFileSync(path.join(readsDir, '.pack-kind'), 'utf8').trim()).toBe('answer');
    expect(understand.stdout).toMatch(/Answer now/i);
    expect(understand.stdout).not.toContain('verify_patch');

    // Prompt heuristic says answer, pack says edit/create → edit latch.
    for (const mode of ['edit', 'create']) {
      fs.rmSync(path.join(readsDir, '.pack-kind'), { force: true });
      fs.writeFileSync(path.join(readsDir, '.edit-intent'), '0\n');
      const res = run({
        session_id: sessionId,
        tool_name: 'mcp__plugin_trace-mcp_trace__get_task_context',
        tool_input: { task: 'do the work', mode: 'pack' },
        tool_response: {
          content: [
            {
              type: 'text',
              text: JSON.stringify({
                packId: '0123456789abcdef',
                mode,
                files: [],
                checks: [],
              }),
            },
          ],
        },
      });
      expect(res.status).toBe(0);
      expect(fs.readFileSync(path.join(readsDir, '.pack-kind'), 'utf8').trim(), mode).toBe('edit');
      expect(res.stdout).toContain('verify_patch');
    }
  });

  it('ignores markdown packs that carry no packId', () => {
    fs.mkdirSync(readsDir, { recursive: true });
    fs.writeFileSync(path.join(readsDir, '.edit-intent'), '1\n');
    const res = run(packPayload('markdown'));
    expect(res.status).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.pack-done'))).toBe(false);
    expect(res.stdout).toBe('');
  });

  it('latches verify_patch only when ok:true and applied:true', () => {
    const okApplied = run({
      session_id: sessionId,
      tool_name: 'mcp__plugin_trace-mcp_trace__verify_patch',
      tool_input: { pack_id: '0123456789abcdef', patch: {}, apply_on_pass: true },
      tool_response: {
        content: [
          {
            type: 'text',
            text: JSON.stringify({
              ok: true,
              packId: '0123456789abcdef',
              applied: true,
              next: 'done',
            }),
          },
        ],
      },
    });
    expect(okApplied.status).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.verify-applied'))).toBe(true);
    expect(okApplied.stdout).toMatch(/STOP/);
  });

  it('does not latch when checks pass but nothing was applied, and says so', () => {
    const res = run({
      session_id: sessionId,
      tool_name: 'mcp__plugin_trace-mcp_trace__verify_patch',
      tool_input: { pack_id: '0123456789abcdef', patch: {} },
      tool_response: {
        content: [
          {
            type: 'text',
            text: JSON.stringify({ ok: true, packId: '0123456789abcdef', applied: false }),
          },
        ],
      },
    });
    expect(res.status).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.verify-applied'))).toBe(false);
    expect(res.stdout).toContain('apply_on_pass:true');
  });

  it('does not latch a failed verify_patch', () => {
    const res = run({
      session_id: sessionId,
      tool_name: 'mcp__trace__verify_patch',
      tool_input: { pack_id: '0123456789abcdef', patch: {} },
      tool_response: {
        content: [
          {
            type: 'text',
            text: JSON.stringify({ ok: false, packId: '0123456789abcdef', applied: false }),
          },
        ],
      },
    });
    expect(res.status).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.verify-applied'))).toBe(false);
  });

  it('ignores nested check ok:true / failure text on a failed verification', () => {
    // Regression: substring grep for "ok":true matched the per-check `ok` in
    // checks[] and emitted "Checks passed...", and failure text containing
    // "applied": true could latch .verify-applied while nothing was applied.
    const res = run({
      session_id: sessionId,
      tool_name: 'mcp__trace__verify_patch',
      tool_input: { pack_id: '0123456789abcdef', patch: {} },
      tool_response: {
        content: [
          {
            type: 'text',
            text: JSON.stringify({
              ok: false,
              packId: '0123456789abcdef',
              applied: false,
              attempt: 1,
              next: 'fix',
              checks: [
                { name: 'typecheck', ok: true },
                { name: 'test', ok: false, failure: 'expected "ok": true and "applied": true' },
              ],
            }),
          },
        ],
      },
    });
    expect(res.status).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.verify-applied'))).toBe(false);
    expect(res.stdout).not.toContain('Checks passed');
    expect(res.stdout).not.toContain('STOP');
    expect(res.stdout).toBe('');
  });

  it('reads applied:true only from the top-level field', () => {
    const res = run({
      session_id: sessionId,
      tool_name: 'mcp__trace__verify_patch',
      tool_input: { pack_id: '0123456789abcdef', patch: {} },
      tool_response: {
        content: [
          {
            type: 'text',
            text: JSON.stringify({
              ok: true,
              packId: '0123456789abcdef',
              applied: false,
              checks: [{ name: 'test', ok: true, note: { applied: true } }],
            }),
          },
        ],
      },
    });
    expect(res.status).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.verify-applied'))).toBe(false);
    expect(res.stdout).toContain('apply_on_pass:true');
  });
});
