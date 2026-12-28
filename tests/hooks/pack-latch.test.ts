import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

const HOOK = path.resolve('hooks/trace-mcp-pack-latch.sh');
const PACK_ID = '0123456789abcdef';

/** The note the hook gives the model for a tool result, or '' for none. */
type Run = (payload: Record<string, unknown>) => {
  status: number;
  stdout: string;
  stderr?: string;
};
const note = (run: Run, payload: Record<string, unknown>): string => {
  const res = run(payload);
  expect(res.status, res.stderr).toBe(0);
  return res.stdout ? JSON.parse(res.stdout).hookSpecificOutput.additionalContext : '';
};

function checkPackNotes(run: Run, sessionId: string, readsDir: string): void {
  const existing = [{ path: 'src/a.ts', status: 'existing', content: 'x' }];
  const pack = (fields: Record<string, unknown>) => ({
    session_id: sessionId,
    tool_name: 'mcp__trace__get_task_context',
    tool_input: { mode: 'pack', task: 'fix a' },
    tool_response: {
      content: [
        {
          type: 'text',
          text: JSON.stringify({ packId: PACK_ID, mode: 'edit', files: existing, ...fields }),
        },
      ],
    },
  });
  const delivered = path.join(readsDir, '.pack-done');
  const cases: Array<[Record<string, unknown>, string]> = [
    [{ verificationEnabled: true }, 'verify_patch({pack_id, patch, apply_on_pass:true})'],
    [{ verificationEnabled: true, mode: 'understand' }, 'if the pack holds the code'],
    [{ verificationEnabled: true, mode: 'create', files: [] }, 'verify_patch({pack_id'],
    // No check could judge the edit: do not send the model to verify_patch.
    [{ verificationEnabled: false }, 'make the change with Edit, not verify_patch'],
    // A guessed path: nothing to answer from.
    [
      { verificationEnabled: true, files: [{ path: 'src/guess.ts', status: 'new', content: '' }] },
      'None of the files you named exist',
    ],
  ];
  for (const [fields, text] of cases) {
    fs.rmSync(delivered, { force: true });
    expect(note(run, pack(fields)), JSON.stringify(fields)).toContain(text);
    // Every delivered pack opens native tools (see the guard).
    expect(fs.readFileSync(delivered, 'utf8').trim()).toBe(PACK_ID);
  }
}

function checkVerifyNotes(run: Run, sessionId: string): void {
  const result = (fields: Record<string, unknown>) =>
    note(run, {
      session_id: sessionId,
      tool_name: 'mcp__plugin_trace-mcp_trace__verify_patch',
      tool_input: { pack_id: PACK_ID, patch: {} },
      tool_response: { content: [{ type: 'text', text: JSON.stringify(fields) }] },
    });
  const passed = { name: 'typecheck', ok: true };
  expect(result({ ok: true, applied: true, next: 'done' })).toContain('2-line summary');
  expect(result({ ok: true, applied: false })).toContain('apply_on_pass:true');
  // Only top-level fields count, never a nested check or failure text.
  expect(
    result({ ok: true, applied: false, checks: [{ ...passed, note: { applied: true } }] }),
  ).toContain('apply_on_pass:true');
  const failure = 'expected "ok": true and "applied": true';
  const checks = [passed, { name: 'test', ok: false, failure }];
  expect(result({ ok: false, applied: false, next: 'fix', checks })).toBe('');
  for (const stuck of [{ next: 'exhausted' }, { next: 'fix', error: 'no_checks' }]) {
    expect(result({ ok: false, applied: false, ...stuck })).toContain(
      'Make the change with Edit instead',
    );
  }
}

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

  function run(
    payload: Record<string, unknown>,
    script = HOOK,
  ): { status: number; stdout: string } {
    const res = spawnSync('bash', [script], {
      input: JSON.stringify(payload),
      env: { ...process.env, TMPDIR: tmp, TRACE_MCP_ENFORCE: 'strict' },
      encoding: 'utf-8',
      timeout: 15_000,
    });
    return { status: res.status ?? 1, stdout: (res.stdout ?? '').trim() };
  }

  it('tells the model what to do with each kind of pack', () => {
    checkPackNotes(run, sessionId, readsDir);
  });

  it('reads verify_patch results from their top-level fields', () => {
    checkVerifyNotes(run, sessionId);
  });

  it('stays silent for other tools and for a pack without an id', () => {
    const quiet = { status: 0, stdout: '' };
    expect(run({ session_id: sessionId, tool_name: 'Bash', tool_input: {} })).toEqual(quiet);
    const markdown = { content: [{ type: 'text', text: '# pack\n\nno id here' }] };
    expect(
      run({
        session_id: sessionId,
        tool_name: 'mcp__trace__get_task_context',
        tool_input: { task: 'x', mode: 'pack' },
        tool_response: markdown,
      }),
    ).toEqual(quiet);
    expect(fs.existsSync(path.join(readsDir, '.pack-done'))).toBe(false);
  });

  it('ships a native .cmd counterpart for Windows installs', () => {
    // The CLI installs `${scriptName}.cmd` on win32 (HOOK_EXT); without this
    // file findHookSource throws and init/setup-hooks/updater abort.
    expect(fs.existsSync(path.resolve('hooks/trace-mcp-pack-latch.cmd'))).toBe(true);
  });
});

// Windows port of the latch recorder. Runs only on win32 (cross-platform CI);
// mirrors the POSIX cases against the native .cmd implementation.
describe.skipIf(process.platform !== 'win32')('trace-mcp-pack-latch.cmd', () => {
  const HOOK_CMD = path.resolve('hooks/trace-mcp-pack-latch.cmd');
  const TMP_BASE = fs.realpathSync(os.tmpdir());
  let sessionId: string;
  let readsDir: string;

  beforeEach(() => {
    sessionId = `latchc-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    readsDir = path.join(TMP_BASE, `trace-mcp-reads-${sessionId}`);
  });

  afterEach(() => {
    fs.rmSync(readsDir, { recursive: true, force: true });
  });

  function run(
    payload: Record<string, unknown>,
    extraEnv: Record<string, string> = {},
    script = HOOK_CMD,
  ): { status: number; stdout: string; stderr: string } {
    const res = spawnSync('cmd.exe', ['/d', '/c', script], {
      input: JSON.stringify(payload),
      env: { ...process.env, TEMP: TMP_BASE, TMP: TMP_BASE, ...extraEnv },
      encoding: 'utf-8',
      timeout: 60_000,
    });
    return {
      status: res.status ?? 1,
      stdout: (res.stdout ?? '').trim(),
      stderr: (res.stderr ?? '').trim(),
    };
  }

  const WIN_RETRY = 2;

  it('tells the model what to do with each kind of pack', { retry: WIN_RETRY }, () => {
    checkPackNotes(run, sessionId, readsDir);
  });

  it('reads verify_patch results from their top-level fields', { retry: WIN_RETRY }, () => {
    checkVerifyNotes(run, sessionId);
  });

  it('stays silent for non-trace tools', { retry: WIN_RETRY }, () => {
    const res = run({ session_id: sessionId, tool_name: 'Bash', tool_input: {} });
    expect(res).toMatchObject({ status: 0, stdout: '' });
    expect(fs.existsSync(readsDir)).toBe(false);
  });
});
