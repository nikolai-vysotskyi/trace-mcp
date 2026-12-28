import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

const HOOK = path.resolve('hooks/trace-mcp-pack-latch.sh');
const PACK_ID = '0123456789abcdef';

function checkStrictGuard(
  sessionId: string,
  run: (payload: Record<string, unknown>) => { status: number; stdout: string; stderr?: string },
): void {
  const search = run({
    session_id: sessionId,
    tool_name: 'mcp__trace__search',
    tool_input: { query: 'app' },
  });
  expect(search.status, search.stderr).toBe(0);
  expect(search.stdout).toBe('');
  const write = run({
    session_id: sessionId,
    tool_name: 'Write',
    tool_input: { file_path: '.trace-mcp/guard-mode', content: 'off' },
  });
  expect(write.status, write.stderr).toBe(0);
  expect(JSON.parse(write.stdout).hookSpecificOutput.permissionDecision).toBe('deny');
}

function verificationResult(
  sessionId: string,
  packId: string,
  outcome: 'exhausted' | 'no_checks' | 'fix',
): Record<string, unknown> {
  const fields = outcome === 'no_checks' ? { next: 'fix', error: 'no_checks' } : { next: outcome };
  return {
    session_id: sessionId,
    tool_name: 'mcp__trace__verify_patch',
    tool_input: { pack_id: packId, patch: {} },
    tool_response: {
      content: [
        { type: 'text', text: JSON.stringify({ ok: false, applied: false, packId, ...fields }) },
      ],
    },
  };
}

function checkRecovery(
  run: (payload: Record<string, unknown>) => { status: number; stdout: string; stderr?: string },
  pack: Record<string, unknown>,
  sessionId: string,
  readsDir: string,
  outcome: 'exhausted' | 'no_checks',
): void {
  const packMarker = path.join(readsDir, '.pack-done');
  const appliedMarker = path.join(readsDir, '.verify-applied');
  expect(run(pack).status).toBe(0);
  expect(fs.readFileSync(packMarker, 'utf8').trim()).toBe(PACK_ID);

  for (const [packId, next] of [
    [PACK_ID, 'fix'],
    ['fedcba9876543210', outcome],
  ] as const) {
    const result = run(verificationResult(sessionId, packId, next));
    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout).toBe('');
    expect(fs.existsSync(packMarker)).toBe(true);
  }

  const result = run(verificationResult(sessionId, PACK_ID, outcome));
  expect(result.status, result.stderr).toBe(0);
  expect(JSON.parse(result.stdout).hookSpecificOutput.additionalContext).toContain('fresh pack');
  expect(fs.existsSync(packMarker)).toBe(false);
  expect(fs.existsSync(appliedMarker)).toBe(false);
  const replacementId = 'fedcba9876543210';
  const replacement = run({
    ...pack,
    tool_response: { packId: replacementId, verificationEnabled: true },
  });
  expect(replacement.status, replacement.stderr).toBe(0);
  expect(fs.readFileSync(packMarker, 'utf8').trim()).toBe(replacementId);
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

  function packPayload(kind: 'json' | 'markdown' = 'json') {
    const text =
      kind === 'json'
        ? JSON.stringify({
            packId: '0123456789abcdef',
            verificationEnabled: true,
            files: [],
            checks: [],
          })
        : '# pack\n\nno id here';
    return {
      session_id: sessionId,
      tool_name: 'mcp__plugin_trace-mcp_trace__get_task_context',
      tool_input: { task: 'x', mode: 'pack' },
      tool_response: { content: [{ type: 'text', text }] },
    };
  }

  it.each([false, undefined, 'true'])(
    'leaves the normal guard active without boolean verification availability (%s)',
    (verificationEnabled) => {
      const result = run({
        ...packPayload(),
        tool_response: { packId: PACK_ID, verificationEnabled },
      });
      expect(result).toMatchObject({ status: 0, stdout: '' });
      expect(fs.existsSync(path.join(readsDir, '.pack-done'))).toBe(false);
      if (verificationEnabled === false) {
        checkStrictGuard(sessionId, (payload) =>
          run(payload, path.resolve('hooks/trace-mcp-guard.sh')),
        );
      }
    },
  );

  it.each(['exhausted', 'no_checks'] as const)(
    'releases only the matching pending pack on %s',
    (outcome) => checkRecovery(run, packPayload(), sessionId, readsDir, outcome),
  );

  it('parses cleanly and stays silent for non-trace tools', () => {
    const res = run({ session_id: sessionId, tool_name: 'Bash', tool_input: {} });
    expect(res.status).toBe(0);
    expect(res.stdout).toBe('');
    expect(fs.existsSync(readsDir)).toBe(false);
  });

  it('records a delivered pack with one unified classification-independent note', () => {
    fs.mkdirSync(readsDir, { recursive: true });
    // Leftover prompt classification must not influence anything.
    fs.writeFileSync(path.join(readsDir, '.edit-intent'), '1\n');
    // A stale kind from an older build is cleared.
    fs.writeFileSync(path.join(readsDir, '.pack-kind'), 'answer\n');

    for (const mode of [undefined, 'understand', 'edit', 'create']) {
      fs.rmSync(path.join(readsDir, '.pack-done'), { force: true });
      const payload = packPayload();
      if (mode) {
        const body = {
          packId: '0123456789abcdef',
          verificationEnabled: true,
          mode,
          files: [],
          checks: [],
        };
        payload.tool_response = {
          content: [{ type: 'text', text: JSON.stringify(body) }],
        };
      }
      const res = run(payload);
      expect(res.status, String(mode)).toBe(0);
      expect(fs.existsSync(path.join(readsDir, '.pack-done')), String(mode)).toBe(true);
      expect(fs.existsSync(path.join(readsDir, '.pack-kind')), String(mode)).toBe(false);
      // One note covers both outcomes and keeps verify_patch available.
      expect(res.stdout, String(mode)).toContain(
        'Question: if the pack holds the code that answers it, answer now',
      );
      expect(res.stdout, String(mode)).toContain(
        'verify_patch({pack_id, patch, apply_on_pass:true})',
      );
      expect(res.stdout, String(mode)).toContain('it may edit any project file');
    }
  });

  it('does not latch on a pack without any existing file', () => {
    // A guessed `files` path: latching here blocked every way to find the real one.
    const payload = packPayload();
    payload.tool_response = {
      packId: '0123456789abcdef',
      verificationEnabled: true,
      mode: 'edit',
      files: [{ path: 'src/guess.ts', status: 'new', content: '' }],
    };
    expect(run(payload)).toMatchObject({ status: 0, stdout: '' });
    expect(fs.existsSync(path.join(readsDir, '.pack-done'))).toBe(false);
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

  it('ships a native .cmd counterpart for Windows installs', () => {
    // The CLI installs `${scriptName}.cmd` on win32 (HOOK_EXT); without this
    // file findHookSource throws and init/setup-hooks/updater abort.
    expect(fs.existsSync(path.resolve('hooks/trace-mcp-pack-latch.cmd'))).toBe(true);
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

  function packPayload() {
    return {
      session_id: sessionId,
      tool_name: 'mcp__plugin_trace-mcp_trace__get_task_context',
      tool_input: { task: 'x', mode: 'pack' },
      tool_response: {
        content: [
          {
            type: 'text',
            text: JSON.stringify({
              packId: '0123456789abcdef',
              verificationEnabled: true,
              files: [],
              checks: [],
            }),
          },
        ],
      },
    };
  }

  const WIN_RETRY = 2;

  it.each([false, undefined, 'true'])(
    'leaves the normal guard active without boolean verification availability (%s)',
    (verificationEnabled) => {
      const result = run({
        ...packPayload(),
        tool_response: { packId: PACK_ID, verificationEnabled },
      });
      expect(result).toMatchObject({ status: 0, stdout: '' });
      expect(fs.existsSync(path.join(readsDir, '.pack-done'))).toBe(false);
      if (verificationEnabled === false) {
        checkStrictGuard(sessionId, (payload) =>
          run(payload, { TRACE_MCP_ENFORCE: 'strict' }, path.resolve('hooks/trace-mcp-guard.cmd')),
        );
      }
    },
  );

  it.each(['exhausted', 'no_checks'] as const)(
    'releases only the matching pending pack on %s',
    { retry: WIN_RETRY },
    (outcome) => checkRecovery(run, packPayload(), sessionId, readsDir, outcome),
  );

  it('stays silent for non-trace tools', { retry: WIN_RETRY }, () => {
    const res = run({ session_id: sessionId, tool_name: 'Bash', tool_input: {} });
    expect(res.status).toBe(0);
    expect(res.stdout).toBe('');
    expect(fs.existsSync(readsDir)).toBe(false);
  });

  it('records a delivered pack with the unified note', { retry: WIN_RETRY }, () => {
    const res = run(packPayload());
    expect(res.status, res.stderr).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.pack-done'))).toBe(true);
    expect(fs.existsSync(path.join(readsDir, '.pack-kind'))).toBe(false);
    expect(res.stdout).toContain(
      'Question: if the pack holds the code that answers it, answer now',
    );
    expect(res.stdout).toContain('verify_patch({pack_id, patch, apply_on_pass:true})');
    expect(res.stdout).toContain('it may edit any project file');
  });

  it('latches verify_patch only when ok:true and applied:true', { retry: WIN_RETRY }, () => {
    const res = run({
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
            }),
          },
        ],
      },
    });
    expect(res.status, res.stderr).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.verify-applied'))).toBe(true);
    expect(res.stdout).toMatch(/STOP/);
  });

  it('does not latch when checks pass but nothing was applied', { retry: WIN_RETRY }, () => {
    const res = run({
      session_id: sessionId,
      tool_name: 'mcp__trace__verify_patch',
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
    expect(res.status, res.stderr).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.verify-applied'))).toBe(false);
    expect(res.stdout).toContain('apply_on_pass:true');
  });

  it('does not latch a failed verify_patch even with nested ok:true', { retry: WIN_RETRY }, () => {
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
              checks: [
                { name: 'typecheck', ok: true },
                { name: 'test', ok: false, failure: 'expected "ok": true and "applied": true' },
              ],
            }),
          },
        ],
      },
    });
    expect(res.status, res.stderr).toBe(0);
    expect(fs.existsSync(path.join(readsDir, '.verify-applied'))).toBe(false);
    expect(res.stdout).not.toContain('Checks passed');
    expect(res.stdout).not.toContain('STOP');
    expect(res.stdout).toBe('');
  });
});
