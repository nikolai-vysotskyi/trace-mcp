import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

// ─── Guard v2 navigation gate, Windows port (TRA-757) ────────────────
//
// TRA-711 shipped the crawl detector, but only its POSIX half worked. The
// Windows guard counted navigation calls with nothing ever resetting the
// counter — no `.nav-force` bypass, no rolling window — and the Windows
// UserPromptSubmit hook wrote neither signal. From the third navigation call
// on, the guard intervened on every navigation call for the rest of the
// session: the inverse of the gate's purpose, and exactly the light-question
// regression TRA-705 priced at 1.45x.
//
// These mirror the POSIX tests in guard.test.ts / lifecycle-hooks.test.ts.
// They are the only coverage the .cmd hooks have, so every assertion runs
// against the real hook output string rather than a boolean — a failure on a
// Windows runner has to explain itself without a local repro.
//
// Windows CI runs on the `cross-platform` label, workflow_dispatch and the
// schedule (see .github/workflows/ci.yml).

const GUARD_CMD = path.resolve('hooks/trace-mcp-guard.cmd');
const PROMPT_CMD = path.resolve('hooks/trace-mcp-user-prompt-submit.cmd');
const TMP_BASE = fs.realpathSync(os.tmpdir());
const DENY = '"permissionDecision": "deny"';

// Host env must not leak guard knobs into the tests; each case sets what it needs.
const BASE_ENV = (() => {
  const env = { ...process.env };
  delete env.TRACE_MCP_ENFORCE;
  delete env.TRACE_MCP_GUARD_MODE;
  delete env.TRACE_MCP_GUARD_NAV_MIN;
  return env;
})();

interface HookDecision {
  allowed: boolean;
  reason?: string;
  context?: string;
  updatedInput?: Record<string, unknown>;
}

describe.skipIf(process.platform !== 'win32')('guard v2 navigation gate on Windows', () => {
  let projectDir: string;
  let sessionId: string;

  const readsDir = () => path.join(TMP_BASE, `trace-mcp-reads-${sessionId}`);

  function raw(
    script: string,
    payload: unknown,
    env: Record<string, string> = {},
  ): { status: number | null; stdout: string; stderr: string } {
    const r = spawnSync('cmd.exe', ['/d', '/c', script], {
      input: JSON.stringify(payload),
      env: { ...BASE_ENV, TEMP: TMP_BASE, TMP: TMP_BASE, ...env },
      cwd: projectDir,
      encoding: 'utf-8',
      timeout: 60_000,
    });
    return { status: r.status, stdout: r.stdout ?? '', stderr: (r.stderr ?? '').trim() };
  }

  /** Hook stdout, with exit status and stderr appended when either is unclean. */
  function run(script: string, payload: unknown, env: Record<string, string> = {}): string {
    const r = raw(script, payload, env);
    if (r.status === 0 && r.stderr.length === 0) return r.stdout;
    return `${r.stdout}\n[exit ${r.status}] ${r.stderr}`;
  }

  /** One guarded tool call through the PreToolUse guard, parsed. */
  function decide(
    toolName: string,
    toolInput: Record<string, unknown>,
    env: Record<string, string> = {},
  ): HookDecision {
    const r = raw(
      GUARD_CMD,
      { tool_name: toolName, session_id: sessionId, tool_input: toolInput },
      { CLAUDE_TOOL_NAME: toolName, ...env },
    );
    if (r.status !== 0 || r.stderr.length > 0) {
      throw new Error(`guard exited ${r.status}: ${r.stderr}`);
    }
    const stdout = r.stdout.trim();
    if (!stdout) return { allowed: true };
    const parsed = JSON.parse(stdout);
    const hookOut = parsed.hookSpecificOutput ?? {};
    return {
      allowed: hookOut.permissionDecision !== 'deny',
      reason: hookOut.permissionDecisionReason,
      context: hookOut.additionalContext,
      updatedInput: hookOut.updatedInput,
    };
  }

  function codeFile(name = 'demo.ts'): string {
    fs.mkdirSync(path.join(projectDir, 'src'), { recursive: true });
    const file = path.join(projectDir, 'src', name);
    fs.writeFileSync(file, 'export const demo = () => 1;\n');
    return file;
  }

  const readState = (name: string) => fs.readFileSync(path.join(readsDir(), name), 'utf8').trim();

  /** One navigation call through the guard, as the guard's own output. */
  function nav(pattern: string, env: Record<string, string> = {}): string {
    return run(
      GUARD_CMD,
      { tool_name: 'Grep', session_id: sessionId, tool_input: { pattern } },
      { CLAUDE_TOOL_NAME: 'Grep', TRACE_MCP_ENFORCE: 'strict', ...env },
    ).trim();
  }

  /** One user prompt through the UserPromptSubmit hook. */
  function prompt(text: string): string {
    return run(PROMPT_CMD, { prompt: text, session_id: sessionId }).trim();
  }

  /** Session state the two hooks share, as a directory listing. */
  function navState(): string[] {
    try {
      return fs.readdirSync(readsDir());
    } catch {
      // Name the directories that DO exist: a mismatch here is a %TEMP%
      // disagreement between the test and the hook, not a gate bug.
      return fs.readdirSync(TMP_BASE).filter((n) => n.startsWith('trace-mcp-reads-'));
    }
  }

  beforeEach(() => {
    sessionId = `vitest-navwin-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
    projectDir = path.join(TMP_BASE, `trace-mcp-navwin-${sessionId}`);
    fs.mkdirSync(projectDir, { recursive: true });
  });

  afterEach(() => {
    for (const p of [readsDir(), projectDir, path.join(TMP_BASE, `trace-mcp-guard-${sessionId}`)]) {
      fs.rmSync(p, { recursive: true, force: true });
    }
  });

  // TRA-1579: every test in this file spawns several cmd.exe/PowerShell
  // processes per hook call, so any single attempt can stall on a loaded
  // runner (see TRA-1571 below for the observed 60s hang). beforeEach mints
  // a fresh session per attempt, so a retry never sees the previous
  // attempt's state; a real gate regression fails every attempt and still
  // goes red.
  const WIN_RETRY = 2;

  it('records the navigation streak under the session reads dir (with the old gate)', {
    retry: WIN_RETRY,
  }, () => {
    nav('one', { TRACE_MCP_GUARD_NAV_MIN: '3' });
    expect(navState()).toContain('.nav-streak');
  });

  it('denies the FIRST native navigation call (forcing nav default 1)', {
    retry: WIN_RETRY,
  }, () => {
    expect(nav('one')).toContain(DENY);
  });

  it('keeps the old streak gate when TRACE_MCP_GUARD_NAV_MIN=3', { retry: WIN_RETRY }, () => {
    const gate = { TRACE_MCP_GUARD_NAV_MIN: '3' };
    expect(nav('one', gate)).toBe('');
    expect(nav('two', gate)).toBe('');
    expect(nav('three', gate)).toContain(DENY);
  });

  it('routes from the FIRST call when a relationship question is flagged', {
    retry: WIN_RETRY,
  }, () => {
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(readsDir(), '.nav-force'), '');
    // nav min 3 proves the flag is what bypasses the streak gate.
    expect(nav('handleRequest', { TRACE_MCP_GUARD_NAV_MIN: '3' })).toContain(DENY);
  });

  it('resets the streak after a quiet window', { retry: WIN_RETRY }, () => {
    const gate = { TRACE_MCP_GUARD_NAV_MIN: '3' };
    expect(nav('one', gate)).toBe('');
    expect(nav('two', gate)).toBe('');
    const stale = Math.floor(Date.now() / 1000) - 600;
    fs.writeFileSync(path.join(readsDir(), '.nav-streak'), `2 ${stale}\r\n`);
    expect(nav('three', { ...gate, TRACE_MCP_GUARD_NAV_WINDOW: '300' })).toBe('');
  });

  // TRA-1571: quarantined retry. Release 3.26.2's windows-latest run hung one
  // prompt hook for ~60s on a loaded runner (the decisions search had no
  // timeout then), so the streak was never cleared and this assertion failed
  // while every sibling passed in 1-7s. The hook is now bounded at 10s like
  // POSIX, but each call still spawns several PowerShell processes, so one
  // slow box can stall any single attempt. beforeEach mints a fresh session
  // per attempt, so a retry never sees the previous attempt's state; a real
  // gate regression fails every attempt and still goes red.
  it('a new user prompt clears the streak (with the old gate)', {
    retry: WIN_RETRY,
  }, () => {
    const gate = { TRACE_MCP_GUARD_NAV_MIN: '3' };
    expect(nav('one', gate)).toBe('');
    expect(nav('two', gate)).toBe('');
    prompt('rename the config loader');
    expect(navState()).not.toContain('.nav-streak');
    expect(nav('three', gate)).toBe('');
  });

  it('a relationship question makes the next navigation call route immediately', {
    retry: WIN_RETRY,
  }, () => {
    prompt('who calls handleRequest?');
    expect(navState()).toContain('.nav-force');
    expect(nav('handleRequest', { TRACE_MCP_GUARD_NAV_MIN: '3' })).toContain(DENY);
  });

  it('matches the Russian relationship shapes too', { retry: WIN_RETRY }, () => {
    // The .cmd carries these as \uXXXX escapes and decodes stdin as UTF-8, so a
    // non-ASCII prompt has to survive both hops to reach the regex.
    prompt('кто вызывает handleRequest?');
    expect(navState()).toContain('.nav-force');
    expect(nav('handleRequest', { TRACE_MCP_GUARD_NAV_MIN: '3' })).toContain(DENY);
  });

  it('a plain question clears the relationship flag', { retry: WIN_RETRY }, () => {
    prompt('who calls handleRequest?');
    prompt('rename the config loader');
    expect(navState()).not.toContain('.nav-force');
  });

  it('denies Agent(Explore) and verb-less Agent(general-purpose)', { retry: WIN_RETRY }, () => {
    const explore = run(
      GUARD_CMD,
      {
        tool_name: 'Agent',
        session_id: sessionId,
        tool_input: { subagent_type: 'Explore', description: 'find the parser' },
      },
      { CLAUDE_TOOL_NAME: 'Agent', TRACE_MCP_ENFORCE: 'strict' },
    ).trim();
    expect(explore).toContain(DENY);

    const blind = run(
      GUARD_CMD,
      {
        tool_name: 'Agent',
        session_id: sessionId,
        tool_input: { subagent_type: 'general-purpose', description: 'explore the codebase' },
      },
      { CLAUDE_TOOL_NAME: 'Agent', TRACE_MCP_ENFORCE: 'strict' },
    ).trim();
    expect(blind).toContain(DENY);
  });

  it('allows Agent(general-purpose) with an explicit action verb', { retry: WIN_RETRY }, () => {
    const out = run(
      GUARD_CMD,
      {
        tool_name: 'Agent',
        session_id: sessionId,
        tool_input: {
          subagent_type: 'general-purpose',
          description: 'fix the failing parser tests',
        },
      },
      { CLAUDE_TOOL_NAME: 'Agent', TRACE_MCP_ENFORCE: 'strict' },
    ).trim();
    expect(out).not.toContain(DENY);
  });

  it('treats Task like Agent: denies Explore and verb-less general-purpose', {
    retry: WIN_RETRY,
  }, () => {
    const explore = decide('Task', { subagent_type: 'Explore', description: 'find the parser' });
    expect(explore.allowed).toBe(false);
    expect(explore.reason ?? '').toContain('Explore');

    const blind = decide('Task', {
      subagent_type: 'general-purpose',
      description: 'explore the codebase',
    });
    expect(blind.allowed).toBe(false);

    const ok = decide('Task', {
      subagent_type: 'general-purpose',
      description: 'fix the failing parser tests',
    });
    expect(ok.allowed).toBe(true);
  });

  it('exits silently on malformed JSON input', { retry: WIN_RETRY }, () => {
    const r = spawnSync('cmd.exe', ['/d', '/c', GUARD_CMD], {
      input: '{"tool_name": "Read", "tool_input": {',
      env: { ...BASE_ENV, TEMP: TMP_BASE, TMP: TMP_BASE },
      cwd: projectDir,
      encoding: 'utf-8',
      timeout: 60_000,
    });
    expect(r.status).toBe(0);
    expect((r.stdout ?? '').trim()).toBe('');
  });

  // ─── One-shot pack flow + forcing defaults (Windows parity) ──────────

  it('honors .trace-mcp/guard-mode: strict is the default, off is silent, coach hints', {
    retry: WIN_RETRY,
  }, () => {
    const modeDir = path.join(projectDir, '.trace-mcp');
    fs.mkdirSync(modeDir, { recursive: true });

    // Fresh file per assertion: the Read helper allows a retry of the same file.
    // No env, no mode file: fresh projects default to strict (hard deny).
    expect(decide('Read', { file_path: codeFile('mode1.ts') }).allowed).toBe(false);

    // Env TRACE_MCP_GUARD_MODE=off -> silent allow (no JSON).
    expect(
      decide('Read', { file_path: codeFile('mode2.ts') }, { TRACE_MCP_GUARD_MODE: 'off' }).allowed,
    ).toBe(true);

    // Per-project mode file overrides env (strict file beats coach env).
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'strict\n');
    expect(
      decide('Read', { file_path: codeFile('mode3.ts') }, { TRACE_MCP_GUARD_MODE: 'coach' })
        .allowed,
    ).toBe(false);

    // Mode file coach -> soft allow with routing hint.
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'coach\n');
    const coach = decide('Read', { file_path: codeFile('mode4.ts') });
    expect(coach.allowed).toBe(true);
    expect(coach.context ?? '').toContain('[trace-mcp guard]');

    // TRACE_MCP_ENFORCE=advisory overrides strict with a hint.
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'strict\n');
    const advisory = decide(
      'Read',
      { file_path: codeFile('mode5.ts') },
      { TRACE_MCP_ENFORCE: 'advisory' },
    );
    expect(advisory.allowed).toBe(true);
    expect(advisory.context ?? '').toContain('trace-mcp guard');

    // Mode file off disables the guard for that project.
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'off\n');
    expect(decide('Read', { file_path: codeFile('mode6.ts') }).allowed).toBe(true);
  });

  it('expires the 7-day coach grace period via install-date', { retry: WIN_RETRY }, () => {
    const file = codeFile('grace.ts');
    const modeDir = path.join(projectDir, '.trace-mcp');
    fs.mkdirSync(modeDir, { recursive: true });
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'coach\n');
    const eightDaysAgo = Math.floor(Date.now() / 1000) - 8 * 24 * 60 * 60;
    fs.writeFileSync(path.join(modeDir, 'install-date'), `${eightDaysAgo}\r\n`);

    expect(decide('Read', { file_path: file }).allowed).toBe(false);
    expect(fs.readFileSync(path.join(modeDir, 'guard-mode'), 'utf8').trim()).toBe('strict');
    expect(fs.existsSync(path.join(modeDir, 'install-date'))).toBe(false);
  });

  // The extension lists used to be `echo "%FILE_PATH%" | findstr "\.ts$"`:
  // the closing quote defeated the $ anchor, so code Reads were never matched
  // and always fell through to allow.
  it('classifies Read targets by extension: code denied, config and md allowed', {
    retry: WIN_RETRY,
  }, () => {
    fs.writeFileSync(path.join(projectDir, 'package.json'), '{}\n');
    fs.writeFileSync(path.join(projectDir, 'README.md'), '# demo\n');

    expect(decide('Read', { file_path: path.join(projectDir, 'package.json') }).allowed).toBe(true);
    expect(decide('Read', { file_path: path.join(projectDir, 'README.md') }).allowed).toBe(true);
    expect(decide('Read', { file_path: codeFile('deep.ts') }).allowed).toBe(false);
  });

  it('blocks Write/Edit of .trace-mcp guard state but allows normal edits', {
    retry: WIN_RETRY,
  }, () => {
    const guardFile = path.join(projectDir, '.trace-mcp', 'guard-mode');
    expect(decide('Write', { file_path: guardFile, content: 'off\n' }).allowed).toBe(false);
    expect(decide('Edit', { file_path: guardFile, old_string: 'x', new_string: 'y' }).allowed).toBe(
      false,
    );
    expect(
      decide('Write', { file_path: path.join(projectDir, 'src', 'new.ts'), content: 'x' }).allowed,
    ).toBe(true);
  });

  it('blocks Bash commands that modify .trace-mcp guard state', { retry: WIN_RETRY }, () => {
    for (const command of [
      'echo off > .trace-mcp/guard-mode',
      'rm .trace-mcp/guard-mode',
      'Set-Content .trace-mcp/guard-mode off',
      'echo 0 > .trace-mcp\\install-date',
      'rmdir /s /q .trace-mcp',
    ]) {
      const decision = decide('Bash', { command });
      expect(decision.allowed, command).toBe(false);
      expect(decision.reason ?? '', command).toContain('guard state');
    }

    // Benign shell commands still pass.
    expect(decide('Bash', { command: 'echo hello' }).allowed).toBe(true);
  });

  it('rewrites get_task_context(mode:pack) budget to 8000 by default', {
    retry: WIN_RETRY,
  }, () => {
    const decision = decide('mcp__trace__get_task_context', {
      task: 'explain auth',
      mode: 'pack',
    });
    expect(decision.allowed).toBe(true);
    expect(decision.updatedInput).toMatchObject({ token_budget: 8000, mode: 'pack' });
  });

  it('rewrites the pack budget to 4000 for small edits and forces JSON output', {
    retry: WIN_RETRY,
  }, () => {
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(readsDir(), '.pack-budget'), '4000\n');
    const decision = decide('mcp__trace__get_task_context', {
      task: 'fix clamp',
      mode: 'pack',
      output_format: 'markdown',
    });
    expect(decision.updatedInput).toMatchObject({
      token_budget: 4000,
      output_format: 'json',
    });
  });

  it('rewrites a non-ASCII pack task without mangling it', { retry: WIN_RETRY }, () => {
    const task = 'исправь парсер конфигурации';
    const decision = decide('mcp__trace__get_task_context', { task, mode: 'pack' });
    expect(decision.allowed).toBe(true);
    expect(decision.updatedInput).toMatchObject({ task, mode: 'pack', token_budget: 8000 });
  });

  it('leaves a non-pack get_task_context call untouched', { retry: WIN_RETRY }, () => {
    const decision = decide('mcp__trace__get_task_context', { task: 'explain auth' });
    expect(decision.allowed).toBe(true);
    expect(decision.updatedInput).toBeUndefined();
  });

  it('after a delivered pack uses one unified note and allows verify_patch only', {
    retry: WIN_RETRY,
  }, () => {
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(readsDir(), '.pack-done'), '');

    const unified = (decision: HookDecision) => {
      expect(decision.allowed).toBe(false);
      expect(decision.reason ?? '').toContain(
        'If the task is a question, answer now from the pack with no further tool calls.',
      );
      expect(decision.reason ?? '').toContain('verify_patch({pack_id, patch, apply_on_pass:true})');
      expect(decision.reason ?? '').toContain('no other tool calls');
    };

    // Bash, globs and non-code reads never pass; two lookups on code do.
    const code = codeFile('packed.ts');
    unified(decide('Bash', { command: 'npm test' }));
    unified(decide('Glob', { pattern: '**/*' }));
    unified(decide('Grep', { pattern: 'KEY', path: projectDir }));
    unified(decide('Read', { file_path: path.join(projectDir, '.env') }));
    unified(decide('mcp__trace__get_task_context', { task: 'x', mode: 'pack' }));

    expect(decide('Read', { file_path: code }).allowed).toBe(true);
    expect(decide('mcp__trace__search', { query: 'demo' }).allowed).toBe(true);
    unified(decide('Read', { file_path: code }));

    // verify_patch stays open in both cases (question or edit).
    expect(
      decide('mcp__trace__verify_patch', { pack_id: '0123456789abcdef', patch: {} }).allowed,
    ).toBe(true);
  });

  it('after an applied verify_patch only a corrective verify_patch may run', {
    retry: WIN_RETRY,
  }, () => {
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(readsDir(), '.verify-applied'), '');

    const read = decide('Read', { file_path: codeFile('done.ts') });
    expect(read.allowed).toBe(false);
    expect(read.reason ?? '').toMatch(/STOP/);

    const other = decide('mcp__trace__search', { query: 'demo' });
    expect(other.allowed).toBe(false);
    expect(other.reason ?? '').toMatch(/STOP/);

    expect(
      decide('mcp__trace__verify_patch', { pack_id: '0123456789abcdef', patch: {} }).allowed,
    ).toBe(true);
  });

  it('new prompt resets latches and writes edit-intent/pack-budget', {
    retry: WIN_RETRY,
  }, () => {
    fs.mkdirSync(readsDir(), { recursive: true });
    for (const f of ['.pack-done', '.verify-applied', '.pack-kind']) {
      fs.writeFileSync(path.join(readsDir(), f), 'x\n');
    }

    prompt('explain how add and delete files work');
    expect(fs.existsSync(path.join(readsDir(), '.pack-done'))).toBe(false);
    expect(fs.existsSync(path.join(readsDir(), '.verify-applied'))).toBe(false);
    expect(fs.existsSync(path.join(readsDir(), '.pack-kind'))).toBe(false);
    expect(readState('.edit-intent')).toBe('0');
    expect(readState('.pack-budget')).toBe('8000');

    for (const text of ['fix the crash', 'update the config', 'исправь баг в парсере']) {
      prompt(text);
      expect(readState('.edit-intent'), text).toBe('1');
      expect(readState('.pack-budget'), text).toBe('4000');
    }

    prompt('add tests for X');
    expect(readState('.edit-intent')).toBe('1');
    expect(readState('.pack-budget')).toBe('8000');

    for (const text of ['what does add() do', 'add a note, do not change code']) {
      prompt(text);
      expect(readState('.edit-intent'), text).toBe('0');
      expect(readState('.pack-budget'), text).toBe('8000');
    }
  });

  it.each([false, true])(
    'resets the latch without lifecycle context (reset hook=%s)',
    { retry: WIN_RETRY },
    (resetOnly) => {
      fs.mkdirSync(readsDir(), { recursive: true });
      fs.writeFileSync(path.join(readsDir(), '.pack-done'), '0123456789abcdef\n');
      const resetHook = path.join(projectDir, 'trace-mcp-pack-reset.cmd');
      if (resetOnly) fs.copyFileSync(PROMPT_CMD, resetHook);
      const result = raw(
        resetOnly ? resetHook : PROMPT_CMD,
        { prompt: 'Next task', session_id: sessionId },
        {
          TRACE_MCP_USER_PROMPT_OFF: resetOnly ? '0' : '1',
        },
      );
      expect(result).toEqual({ status: 0, stdout: '', stderr: '' });
      expect(fs.existsSync(path.join(readsDir(), '.pack-done'))).toBe(false);
      expect(fs.existsSync(path.join(readsDir(), '.pack-budget'))).toBe(resetOnly);
    },
  );
});
