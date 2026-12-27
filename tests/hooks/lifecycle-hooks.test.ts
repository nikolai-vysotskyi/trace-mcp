/**
 * Smoke tests for the four lifecycle hook scripts (SessionStart,
 * UserPromptSubmit, Stop, SessionEnd).
 *
 * The scripts shell out to the `trace-mcp` CLI; we replace it with a tiny
 * stub on $PATH so the tests don't depend on a built dist or a running
 * daemon. Each test asserts:
 *   - parse-clean (`bash -n`)
 *   - non-zero exit codes never bubble up
 *   - structured output matches Claude Code's hookSpecificOutput envelope
 *     when the upstream call yields data
 *   - silent exit (no stdout) when there is nothing to inject
 */

import { execSync, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

const HOOKS_DIR = path.resolve('hooks');
const SESSION_START = path.join(HOOKS_DIR, 'trace-mcp-session-start.sh');
const USER_PROMPT_SUBMIT = path.join(HOOKS_DIR, 'trace-mcp-user-prompt-submit.sh');
const STOP_HOOK = path.join(HOOKS_DIR, 'trace-mcp-stop.sh');
const SESSION_END_HOOK = path.join(HOOKS_DIR, 'trace-mcp-session-end.sh');

function makeStub(stubDir: string, output: string, exitCode = 0): string {
  fs.mkdirSync(stubDir, { recursive: true });
  const stubPath = path.join(stubDir, 'trace-mcp');
  // Stub reads its own argv to support multiple subcommands. Tests pass the
  // expected stdout via output. The stub always exits with exitCode so we can
  // simulate failure paths.
  const body = `#!/usr/bin/env bash
cat <<'__TRACEMCP_STUB_OUTPUT__'
${output}
__TRACEMCP_STUB_OUTPUT__
exit ${exitCode}
`;
  fs.writeFileSync(stubPath, body);
  fs.chmodSync(stubPath, 0o755);
  return stubPath;
}

function runHook(
  script: string,
  stdin: string,
  opts: { stubDir: string; cwd: string; env?: Record<string, string> } = {
    stubDir: '',
    cwd: process.cwd(),
  },
): { stdout: string; status: number } {
  // Prepend the stub dir to PATH so `trace-mcp` resolves to our stub. The
  // caller's `env.PATH` (when provided) wins — that's how the "CLI missing"
  // tests sanitize node_modules out of PATH.
  const callerEnv = opts.env ?? {};
  const basePath = opts.stubDir
    ? `${opts.stubDir}:${process.env.PATH ?? ''}`
    : (process.env.PATH ?? '');
  const envOverlay: Record<string, string | undefined> = {
    ...process.env,
    PATH: basePath,
    ...callerEnv,
  };
  if (callerEnv.PATH && opts.stubDir) {
    envOverlay.PATH = `${opts.stubDir}:${callerEnv.PATH}`;
  }
  try {
    const stdout = execSync(`bash ${script}`, {
      input: stdin,
      cwd: opts.cwd,
      env: envOverlay,
      encoding: 'utf-8',
      timeout: 20_000,
    });
    return { stdout, status: 0 };
  } catch (e) {
    const err = e as { status?: number; stdout?: Buffer | string };
    return {
      stdout: err.stdout ? err.stdout.toString() : '',
      status: err.status ?? 1,
    };
  }
}

describe.skipIf(process.platform === 'win32')('lifecycle hook scripts (POSIX)', () => {
  let tmpRoot: string;
  let stubDir: string;
  let projectDir: string;

  beforeEach(() => {
    tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-lifecycle-test-'));
    stubDir = path.join(tmpRoot, 'bin');
    projectDir = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-lifecycle-proj-'));
  });

  afterEach(() => {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
    fs.rmSync(projectDir, { recursive: true, force: true });
  });

  describe('parses cleanly', () => {
    it('every lifecycle hook script passes `bash -n`', () => {
      for (const script of [SESSION_START, USER_PROMPT_SUBMIT, STOP_HOOK, SESSION_END_HOOK]) {
        // Throws if the script has a syntax error.
        execSync(`bash -n ${script}`, { encoding: 'utf-8' });
      }
    });
  });

  describe('trace-mcp-session-start.sh', () => {
    it('emits SessionStart additionalContext when wake-up returns JSON', () => {
      const wakeUpJson = JSON.stringify({
        project: { name: 'demo', root: projectDir },
        decisions: {
          total_active: 2,
          recent: [
            {
              id: 1,
              title: 'Use Pinia for state',
              type: 'tech_choice',
              symbol: 'src/stores/index.ts::Store#class',
              when: '2026-01-01T00:00:00Z',
            },
            {
              id: 2,
              title: 'Postgres over MySQL',
              type: 'tech_choice',
              when: '2026-01-02T00:00:00Z',
            },
          ],
        },
        memory: { total_decisions: 2, sessions_mined: 5, sessions_indexed: 1, by_type: {} },
        estimated_tokens: 60,
      });
      makeStub(stubDir, wakeUpJson, 0);

      const { stdout, status } = runHook(SESSION_START, JSON.stringify({ session_id: 's1' }), {
        stubDir,
        cwd: projectDir,
      });
      expect(status).toBe(0);
      const envelope = JSON.parse(stdout.trim());
      expect(envelope.hookSpecificOutput.hookEventName).toBe('SessionStart');
      expect(envelope.hookSpecificOutput.additionalContext).toContain('[trace-mcp]');
      expect(envelope.hookSpecificOutput.additionalContext).toContain('demo');
      expect(envelope.hookSpecificOutput.additionalContext).toContain('Use Pinia for state');
      expect(envelope.hookSpecificOutput.additionalContext).toContain('Postgres over MySQL');
      // Slim block: no memory counters, no tip line.
      expect(envelope.hookSpecificOutput.additionalContext).not.toContain('Tip: call');
      expect(envelope.hookSpecificOutput.additionalContext).not.toContain('sessions mined');
    });

    it('exits silently when the trace-mcp CLI is missing entirely', () => {
      // Empty stubDir + fake HOME → no trace-mcp shim. Build an isolated
      // PATH that contains only directories proven NOT to ship a `trace-mcp`
      // binary on this machine — that way the hook's `command -v trace-mcp`
      // probe genuinely fails. We seed PATH with /bin and /usr/bin (POSIX
      // coreutils for jq/sha256sum/cat) and explicitly skip any segment
      // that already resolves trace-mcp.
      const fakeHome = path.join(tmpRoot, 'home');
      fs.mkdirSync(fakeHome);

      const baseDirs = ['/bin', '/usr/bin', '/usr/local/bin', '/opt/homebrew/bin'];
      const cleanDirs = baseDirs.filter((d) => {
        if (!fs.existsSync(d)) return false;
        try {
          fs.accessSync(path.join(d, 'trace-mcp'));
          // trace-mcp present here — skip this dir.
          return false;
        } catch {
          return true;
        }
      });
      // Bash itself must be reachable.
      expect(cleanDirs.length).toBeGreaterThan(0);
      const sanitizedPath = cleanDirs.join(path.delimiter);

      const { stdout, status } = runHook(SESSION_START, '{}', {
        stubDir: '',
        cwd: projectDir,
        env: { HOME: fakeHome, PATH: sanitizedPath },
      });
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
    });

    it('exits silently when wake-up CLI errors out', () => {
      makeStub(stubDir, 'oops not json', 1);
      const { stdout, status } = runHook(SESSION_START, '{}', { stubDir, cwd: projectDir });
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
    });

    it('respects TRACE_MCP_SESSION_START_OFF=1 opt-out', () => {
      makeStub(
        stubDir,
        '{"project":{"name":"x","root":"/x"},"decisions":{"total_active":0,"recent":[]},"memory":{"total_decisions":0,"sessions_mined":0,"sessions_indexed":0,"by_type":{}},"estimated_tokens":1}',
        0,
      );
      const { stdout, status } = runHook(SESSION_START, '{}', {
        stubDir,
        cwd: projectDir,
        env: { TRACE_MCP_SESSION_START_OFF: '1' },
      });
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
    });

    it('appends the startup-watch notice when the CLI reports growth (TRA-865)', () => {
      const wakeUpJson = JSON.stringify({
        project: { name: 'demo', root: projectDir },
        decisions: { total_active: 0, recent: [] },
        memory: { total_decisions: 0, sessions_mined: 0, sessions_indexed: 0, by_type: {} },
        estimated_tokens: 40,
        startupWatch: {
          deltaTokens: 4300,
          previousTokens: 18000,
          currentTokens: 22300,
          sinceDays: 12,
          message:
            'trace-mcp: startup block grew by +4,300 tokens. Run get_startup_context_audit for details.',
        },
      });
      makeStub(stubDir, wakeUpJson, 0);

      const { stdout, status } = runHook(SESSION_START, '{}', { stubDir, cwd: projectDir });
      expect(status).toBe(0);
      const envelope = JSON.parse(stdout.trim());
      expect(envelope.hookSpecificOutput.additionalContext).toContain(
        'trace-mcp: startup block grew by +4,300 tokens. Run get_startup_context_audit for details.',
      );
    });

    it('emits nothing when there are no decisions (the ~735-char empty block is gone)', () => {
      const wakeUpJson = JSON.stringify({
        project: { name: 'demo', root: projectDir },
        decisions: { total_active: 0, recent: [] },
        memory: { total_decisions: 0, sessions_mined: 5, sessions_indexed: 1, by_type: {} },
        estimated_tokens: 40,
        startupWatch: null,
      });
      makeStub(stubDir, wakeUpJson, 0);

      const { stdout, status } = runHook(SESSION_START, '{}', { stubDir, cwd: projectDir });
      expect(status).toBe(0);
      // The old block printed project, 0 decisions, "No recent decisions yet…",
      // Memory counters and a tip — 733+ chars on every fresh session.
      expect(stdout.trim()).toBe('');
    });
  });

  describe('trace-mcp-user-prompt-submit.sh', () => {
    it('emits UserPromptSubmit additionalContext when decisions are returned', () => {
      const decisionsJson = JSON.stringify([
        {
          id: 7,
          type: 'preference',
          title: 'Always strict mode',
          content: 'TypeScript strict mode is required for all new code.',
          symbol_id: 'tsconfig.json',
        },
        {
          id: 8,
          type: 'convention',
          title: 'No default exports',
          content: 'Use named exports everywhere.',
          file_path: 'src/index.ts',
        },
      ]);
      makeStub(stubDir, decisionsJson, 0);

      const { stdout, status } = runHook(
        USER_PROMPT_SUBMIT,
        JSON.stringify({ prompt: 'Should I use default exports?', session_id: 'p1' }),
        { stubDir, cwd: projectDir },
      );
      expect(status).toBe(0);
      const envelope = JSON.parse(stdout.trim());
      expect(envelope.hookSpecificOutput.hookEventName).toBe('UserPromptSubmit');
      expect(envelope.hookSpecificOutput.additionalContext).toContain('Always strict mode');
      expect(envelope.hookSpecificOutput.additionalContext).toContain('No default exports');
      expect(envelope.hookSpecificOutput.additionalContext).toContain('relevant decision');
    });

    it('exits silently on empty decisions array', () => {
      makeStub(stubDir, '[]', 0);
      const { stdout, status } = runHook(
        USER_PROMPT_SUBMIT,
        JSON.stringify({ prompt: 'anything', session_id: 'p2' }),
        { stubDir, cwd: projectDir },
      );
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
    });

    it('exits silently when prompt is missing', () => {
      makeStub(stubDir, '[]', 0);
      const { stdout, status } = runHook(USER_PROMPT_SUBMIT, JSON.stringify({}), {
        stubDir,
        cwd: projectDir,
      });
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
    });

    it('exits silently when CLI errors', () => {
      makeStub(stubDir, '', 1);
      const { stdout, status } = runHook(USER_PROMPT_SUBMIT, JSON.stringify({ prompt: 'x' }), {
        stubDir,
        cwd: projectDir,
      });
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
    });

    // Guard v2 routing signal (TRA-711). These assertions are about the files
    // the hook leaves in the guard's per-session state dir, not its stdout —
    // the PreToolUse guard is the consumer.
    describe('guard v2 routing signal', () => {
      const readsDir = (sessionId: string) =>
        path.join(process.env.TMPDIR ?? '/tmp', `trace-mcp-reads-${sessionId}`);

      function submit(prompt: string, sessionId: string) {
        makeStub(stubDir, '[]', 0);
        const r = runHook(USER_PROMPT_SUBMIT, JSON.stringify({ prompt, session_id: sessionId }), {
          stubDir,
          cwd: projectDir,
        });
        expect(r.status).toBe(0);
      }

      let sessionId: string;
      beforeEach(() => {
        sessionId = `ups-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
      });
      afterEach(() => {
        fs.rmSync(readsDir(sessionId), { recursive: true, force: true });
      });

      it('flags relationship questions so the guard routes from the first call', () => {
        submit('who calls resolvePreset?', sessionId);
        expect(fs.existsSync(path.join(readsDir(sessionId), '.nav-force'))).toBe(true);
      });

      it('flags "what breaks" and test-coverage questions too', () => {
        submit('what breaks if I change the Store constructor', sessionId);
        expect(fs.existsSync(path.join(readsDir(sessionId), '.nav-force'))).toBe(true);
        submit('which tests cover the indexer pipeline', sessionId);
        expect(fs.existsSync(path.join(readsDir(sessionId), '.nav-force'))).toBe(true);
      });

      it('clears the flag on a plain navigation question', () => {
        submit('who calls resolvePreset?', sessionId);
        submit('where is resolvePreset defined', sessionId);
        expect(fs.existsSync(path.join(readsDir(sessionId), '.nav-force'))).toBe(false);
      });

      it('resets the navigation streak on every new prompt', () => {
        fs.mkdirSync(readsDir(sessionId), { recursive: true });
        fs.writeFileSync(path.join(readsDir(sessionId), '.nav-streak'), '5 12345\n');
        submit('now do something else entirely', sessionId);
        expect(fs.existsSync(path.join(readsDir(sessionId), '.nav-streak'))).toBe(false);
      });
    });

    describe('one-shot pack flow: edit intent, pack budget, latch reset', () => {
      const readsDir = (sessionId: string) =>
        path.join(process.env.TMPDIR ?? '/tmp', `trace-mcp-reads-${sessionId}`);

      function submit(prompt: string, sessionId: string) {
        makeStub(stubDir, '[]', 0);
        const r = runHook(USER_PROMPT_SUBMIT, JSON.stringify({ prompt, session_id: sessionId }), {
          stubDir,
          cwd: projectDir,
        });
        expect(r.status).toBe(0);
      }

      let sessionId: string;
      beforeEach(() => {
        sessionId = `one-shot-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
      });
      afterEach(() => {
        fs.rmSync(readsDir(sessionId), { recursive: true, force: true });
      });

      const read = (name: string) =>
        fs.readFileSync(path.join(readsDir(sessionId), name), 'utf8').trim();

      it('gives an edit-intent prompt the 4000 budget (leading verb or short edit)', () => {
        for (const prompt of [
          'fix the crash',
          'update the config',
          'fix the clamp bug in DiscountHelper',
          'fix the bug where the parser crashes',
          'please fix the typo',
          'I need you to update the config',
          'исправь баг в парсере',
        ]) {
          submit(prompt, sessionId);
          expect(read('.edit-intent'), prompt).toBe('1');
          expect(read('.pack-budget'), prompt).toBe('4000');
        }
      });

      it('keeps 8000 for test/feature and long multi-part edits', () => {
        for (const prompt of [
          'add tests for X',
          'can you add tests for the parser',
          `extend the access gate ${'and more '.repeat(30)}`,
        ]) {
          submit(prompt, sessionId);
          expect(read('.edit-intent'), prompt).toBe('1');
          expect(read('.pack-budget'), prompt).toBe('8000');
        }
      });

      it('defaults explanation, question and non-edit prompts to 8000', () => {
        for (const prompt of [
          'explain how add and delete files work',
          'explain the create and update methods',
          'explain the flow, fix the crash',
          'what does add() do',
          'explain how the lead access gate works',
          'explain how add and delete work',
          'explain the create and update flows',
          'what do create, update, and delete do',
          'explain the root cause and fix the bug',
          'explain the bug; add a regression test',
          'can you explain how add works',
          'объясни, как исправить баг',
        ]) {
          submit(prompt, sessionId);
          expect(read('.edit-intent'), prompt).toBe('0');
          expect(read('.pack-budget'), prompt).toBe('8000');
        }
        // Short edit window is capped at 140 chars; longer non-leading text
        // containing an edit verb stays at the default 8000.
        const longPrompt = `${'context '.repeat(20)}fix the bug`;
        expect(longPrompt.length).toBeGreaterThan(140);
        submit(longPrompt, sessionId);
        expect(read('.edit-intent')).toBe('0');
        expect(read('.pack-budget')).toBe('8000');
      });

      it('delegates an edit request to one-shot only when opted in', () => {
        const run = (prompt: string, delegate: string) =>
          execFileSync('bash', ['hooks/trace-mcp-user-prompt-submit.sh'], {
            input: JSON.stringify({ prompt, session_id: sessionId }),
            env: { ...process.env, TRACE_MCP_DELEGATE: delegate, TMPDIR: os.tmpdir() },
            encoding: 'utf8',
          });
        expect(run('fix the crash', '1')).toContain('trace-mcp oneshot --via claude');
        expect(run('fix the crash', '')).not.toContain('oneshot');
        expect(run('what does add() do', '1')).not.toContain('oneshot');
      });

      it('in auto mode delegates only when the CLI decides for one-shot', () => {
        const run = (cliOutput: string, exitCode = 0) => {
          makeStub(stubDir, cliOutput, exitCode);
          return runHook(
            USER_PROMPT_SUBMIT,
            JSON.stringify({ prompt: 'fix the crash', session_id: sessionId }),
            { stubDir, cwd: projectDir, env: { TRACE_MCP_DELEGATE: 'auto' } },
          ).stdout;
        };
        expect(run('{"route":"oneshot","reason":"x"}')).toContain('trace-mcp oneshot --via claude');
        expect(run('{"route":"agent","reason":"x"}')).not.toContain('oneshot --via');
        // An older CLI without --decide, or a crash, leaves the task to the agent.
        expect(run("error: unknown option '--decide'", 1)).not.toContain('oneshot --via');
      });

      it('lets an explicit no-change instruction override an edit verb (EN + RU)', () => {
        submit('add a note, do not change code', sessionId);
        expect(read('.edit-intent')).toBe('0');
        expect(read('.pack-budget')).toBe('8000');
        submit('ничего не меняй, только объясни, как исправить', sessionId);
        expect(read('.edit-intent')).toBe('0');
        expect(read('.pack-budget')).toBe('8000');
      });

      it('keeps word boundaries: substrings are not edit verbs', () => {
        for (const prompt of [
          'explain the dispatch table',
          'what does the address field store',
          'explain the fixture setup',
          'where is the parser defined',
          'which file defines the guard',
          'why does the guard deny this call',
          'who calls resolvePreset',
        ]) {
          submit(prompt, sessionId);
          expect(read('.edit-intent'), prompt).toBe('0');
          expect(read('.pack-budget'), prompt).toBe('8000');
        }
      });

      it('resets the previous pack/verify latches on every new prompt', () => {
        const dir = readsDir(sessionId);
        fs.mkdirSync(dir, { recursive: true });
        for (const f of ['.pack-done', '.verify-applied']) {
          fs.writeFileSync(path.join(dir, f), 'x\n');
        }
        submit('where is the parser defined', sessionId);
        for (const f of ['.pack-done', '.verify-applied']) {
          expect(fs.existsSync(path.join(dir, f)), f).toBe(false);
        }
      });

      it.each([false, true])(
        'resets the latch without lifecycle context (reset hook=%s)',
        (resetOnly) => {
          const dir = path.join(tmpRoot, `trace-mcp-reads-${sessionId}`);
          fs.mkdirSync(dir, { recursive: true });
          fs.writeFileSync(path.join(dir, '.pack-done'), '0123456789abcdef\n');
          const resetHook = path.join(tmpRoot, 'trace-mcp-pack-reset.sh');
          if (resetOnly) fs.copyFileSync(USER_PROMPT_SUBMIT, resetHook);
          makeStub(
            stubDir,
            JSON.stringify([{ title: 'Do not inject', content: 'Decision fixture' }]),
          );
          const result = runHook(
            resetOnly ? resetHook : USER_PROMPT_SUBMIT,
            JSON.stringify({ prompt: 'Next task', session_id: sessionId }),
            {
              stubDir,
              cwd: projectDir,
              env: { TMPDIR: tmpRoot, TRACE_MCP_USER_PROMPT_OFF: resetOnly ? '0' : '1' },
            },
          );
          expect(result).toEqual({ status: 0, stdout: '' });
          expect(fs.existsSync(path.join(dir, '.pack-done'))).toBe(false);
          expect(fs.existsSync(path.join(dir, '.pack-budget'))).toBe(resetOnly);
        },
      );
    });
  });

  describe('trace-mcp-stop.sh', () => {
    it('exits within ~1s and spawns a detached miner', () => {
      // Stub `trace-mcp memory mine` to sleep briefly so we can observe the lock file.
      const stubBody = `#!/usr/bin/env bash
sleep 2
echo "mined ok"
`;
      fs.mkdirSync(stubDir, { recursive: true });
      fs.writeFileSync(path.join(stubDir, 'trace-mcp'), stubBody);
      fs.chmodSync(path.join(stubDir, 'trace-mcp'), 0o755);

      const start = Date.now();
      const { stdout, status } = runHook(STOP_HOOK, '{}', { stubDir, cwd: projectDir });
      const elapsed = Date.now() - start;

      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
      // The hook must NEVER block the agent's turn — give a generous bound to
      // avoid CI flake but assert non-blocking behaviour.
      expect(elapsed).toBeLessThan(1500);
    });

    it('records the child PID in the single-flight lock and skips a concurrent mine', () => {
      const stubBody = `#!/usr/bin/env bash
sleep 2
echo "mined ok"
`;
      fs.mkdirSync(stubDir, { recursive: true });
      fs.writeFileSync(path.join(stubDir, 'trace-mcp'), stubBody);
      fs.chmodSync(path.join(stubDir, 'trace-mcp'), 0o755);

      const stopTmp = path.join(tmpRoot, 'stop-tmp');
      fs.mkdirSync(stopTmp, { recursive: true });

      const first = runHook(STOP_HOOK, '{}', {
        stubDir,
        cwd: projectDir,
        env: { TMPDIR: stopTmp },
      });
      expect(first.status).toBe(0);
      expect(first.stdout.trim()).toBe('');

      // The parent writes `$!` before returning; under bash 3.2 the old
      // BASHPID-based code left this file empty so the lock was never held.
      const lockFiles = fs
        .readdirSync(stopTmp)
        .filter((f) => f.startsWith('trace-mcp-stop-mining-') && f.endsWith('.pid'));
      expect(lockFiles.length).toBe(1);
      const lockPath = path.join(stopTmp, lockFiles[0]);
      const pid = fs.readFileSync(lockPath, 'utf8').trim();
      expect(pid).toMatch(/^[0-9]+$/);
      expect(Number(pid)).toBeGreaterThan(0);

      const second = runHook(STOP_HOOK, '{}', {
        stubDir,
        cwd: projectDir,
        env: { TMPDIR: stopTmp },
      });
      expect(second.status).toBe(0);
      expect(fs.readFileSync(lockPath, 'utf8').trim()).toBe(pid);
    });

    it('respects TRACE_MCP_STOP_OFF=1 opt-out', () => {
      makeStub(stubDir, '', 0);
      const { stdout, status } = runHook(STOP_HOOK, '{}', {
        stubDir,
        cwd: projectDir,
        env: { TRACE_MCP_STOP_OFF: '1' },
      });
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
    });
  });

  describe('trace-mcp-session-end.sh', () => {
    it('appends to the project journal and cleans up per-session reads dir', () => {
      const fakeHome = path.join(tmpRoot, 'home');
      fs.mkdirSync(fakeHome, { recursive: true });

      // Pre-create a session reads dir that the hook should remove.
      const sessionId = 'sid-end-test-12345';
      const fakeTmp = path.join(tmpRoot, 'tmp');
      fs.mkdirSync(fakeTmp);
      const readsDir = path.join(fakeTmp, `trace-mcp-reads-${sessionId}`);
      fs.mkdirSync(readsDir);
      fs.writeFileSync(path.join(readsDir, 'marker'), 'x');

      const { stdout, status } = runHook(
        SESSION_END_HOOK,
        JSON.stringify({ session_id: sessionId }),
        {
          stubDir: '',
          cwd: projectDir,
          env: {
            HOME: fakeHome,
            TMPDIR: fakeTmp,
            // The hook resolves its journal under the shared state home.
            TRACE_MCP_DATA_DIR: path.join(fakeHome, '.trace'),
          },
        },
      );
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
      expect(fs.existsSync(readsDir)).toBe(false);

      const journalDir = path.join(fakeHome, '.trace', 'sessions');
      expect(fs.existsSync(journalDir)).toBe(true);
      const files = fs.readdirSync(journalDir).filter((f) => f.endsWith('-end.log'));
      expect(files.length).toBe(1);
      const journal = fs.readFileSync(path.join(journalDir, files[0]!), 'utf-8');
      expect(journal).toContain(sessionId);
    });

    it('handles missing session_id without crashing', () => {
      const fakeHome = path.join(tmpRoot, 'home');
      fs.mkdirSync(fakeHome, { recursive: true });
      const { stdout, status } = runHook(SESSION_END_HOOK, '{}', {
        stubDir: '',
        cwd: projectDir,
        env: { HOME: fakeHome, TMPDIR: tmpRoot },
      });
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
    });

    it('respects TRACE_MCP_SESSION_END_OFF=1 opt-out', () => {
      const fakeHome = path.join(tmpRoot, 'home');
      fs.mkdirSync(fakeHome, { recursive: true });
      const { stdout, status } = runHook(
        SESSION_END_HOOK,
        JSON.stringify({ session_id: 'sid-off' }),
        {
          stubDir: '',
          cwd: projectDir,
          env: {
            HOME: fakeHome,
            TMPDIR: tmpRoot,
            TRACE_MCP_DATA_DIR: path.join(fakeHome, '.trace'),
            TRACE_MCP_SESSION_END_OFF: '1',
          },
        },
      );
      expect(status).toBe(0);
      expect(stdout.trim()).toBe('');
      // Journal directory must NOT have been created.
      expect(fs.existsSync(path.join(fakeHome, '.trace', 'sessions'))).toBe(false);
    });
  });
});
