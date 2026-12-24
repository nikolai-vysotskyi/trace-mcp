import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import {
  createGuard,
  hasServerConsultationMarker,
  projectHash,
  resolveGuardMode,
} from '../plugin/lib/guard.ts';

const ROOT = '/tmp/trace-guard-repo';
const CODE = path.join(ROOT, 'src', 'app.ts');

function makeGuard(overrides: Record<string, unknown> = {}, root = ROOT) {
  let t = 1_000_000;
  const guard = createGuard(
    {
      root,
      now: () => t,
      hasServerMarker: () => false,
    },
    { mode: 'strict', ...overrides },
  );
  return {
    guard,
    advance(ms: number) {
      t += ms;
    },
    read: (session = 's1', args: Record<string, unknown> = { filePath: CODE }) =>
      guard.beforeTool(session, 'read', args),
    trace: (tool = 'trace_get_outline', args: Record<string, unknown> = { path: 'src/app.ts' }) =>
      guard.beforeTool('s1', tool, args),
  };
}

describe('guard: read gating', () => {
  it('allows navigationMin-1 code reads, then routes to trace-mcp', () => {
    const { read } = makeGuard();
    assert.equal(read().action, 'allow');
    assert.equal(read().action, 'allow');
    const denied = read();
    assert.equal(denied.action, 'deny');
    assert.equal(denied.category, 'read');
    assert.match(denied.message ?? '', /get_outline/);
  });

  it('always allows non-code files, targeted reads and out-of-repo files', () => {
    const { read } = makeGuard({ navigationMin: 0 });
    assert.equal(read('s1', { filePath: path.join(ROOT, 'README.md') }).action, 'allow');
    assert.equal(read('s1', { filePath: path.join(ROOT, 'package.json') }).action, 'allow');
    assert.equal(read('s1', { filePath: CODE, offset: 10, limit: 20 }).action, 'allow');
    assert.equal(read('s1', { filePath: '/etc/hosts' }).action, 'allow');
    // A targeted read did not arm the streak, so a normal read is still gated
    // with navigationMin 0.
    assert.equal(read('s1', { filePath: CODE }).action, 'deny');
  });

  it('allows a read after a trace tool consulted the same file', () => {
    const { read, trace } = makeGuard({ navigationMin: 0 });
    assert.equal(read().action, 'deny');
    const consult = trace('trace_get_outline', { path: 'src/app.ts' });
    assert.equal(consult.consultation, true);
    assert.equal(read().action, 'allow');
    assert.equal(read().action, 'allow');
    assert.equal(read().action, 'allow');
    const repeat = read();
    assert.equal(repeat.action, 'deny');
    assert.equal(repeat.category, 'repeat-read');
  });

  it('resets the repeat-read counter after an edit to the file', () => {
    const { guard, read, trace } = makeGuard({ navigationMin: 0 });
    trace('trace_get_outline', { path: 'src/app.ts' });
    read();
    read();
    read();
    assert.equal(read().action, 'deny');
    guard.afterTool('s1', 'edit', { filePath: CODE });
    // mtime is unchanged in this fixture, but the counter was reset
    assert.equal(read().action, 'allow');
  });

  it('records Code Mode execute trace calls (direct and nested batch) as consultations', () => {
    const { guard, read } = makeGuard({ navigationMin: 0 });
    assert.equal(read().action, 'deny');
    const direct = guard.beforeTool('s1', 'execute', {
      code: 'return await tools["trace"].get_outline({ path: "src/app.ts" });',
    });
    assert.equal(direct.consultation, true);
    assert.equal(direct.traceTool, 'get_outline');
    assert.equal(read().action, 'allow');
    assert.equal(read().action, 'allow');
    assert.equal(read().action, 'allow');
    assert.equal(read().action, 'deny');

    const batched = makeGuard({ navigationMin: 0 });
    const batch = batched.guard.beforeTool('s2', 'execute', {
      code: 'return await tools["trace"].batch({ calls: [{ tool: "get_outline", args: { path: "src/app.ts" } }] });',
    });
    assert.equal(batch.consultation, true);
    assert.equal(batched.read('s2').action, 'allow');

    const plain = makeGuard({ navigationMin: 0 });
    const noTrace = plain.guard.beforeTool('s3', 'execute', { code: 'return 1 + 1;' });
    assert.equal(noTrace.action, 'allow');
    assert.equal(noTrace.consultation, undefined);
    assert.equal(plain.read('s3').action, 'deny');
  });

  it('respects server-written consultation markers', () => {
    const home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-guard-home-'));
    const root = path.join(home, 'project');
    fs.mkdirSync(root, { recursive: true });
    const file = path.join(root, 'src', 'app.ts');
    const project = projectHash(root);
    const key = 'src/app.ts';
    const fileHash = crypto.createHash('sha256').update(key).digest('hex');
    const dir = path.join(home, '.trace', 'status', `trace-mcp-consulted-${project}`);
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, fileHash), '');

    assert.equal(
      hasServerConsultationMarker(file, {
        root,
        home,
        tmpdir: path.join(home, 'tmp'),
        env: {},
      }),
      true,
    );
    assert.equal(
      hasServerConsultationMarker(path.join(root, 'src', 'other.ts'), {
        root,
        home,
        tmpdir: path.join(home, 'tmp'),
        env: {},
      }),
      false,
    );

    const guard = createGuard(
      { root, home, tmpdir: path.join(home, 'tmp'), env: {} },
      { mode: 'strict', navigationMin: 0 },
    );
    assert.equal(guard.beforeTool('s', 'read', { filePath: file }).action, 'allow');
    fs.rmSync(home, { recursive: true, force: true });
  });
});

describe('guard: prompt routing and streak reset', () => {
  it('relationship prompts force routing on the first navigation call', () => {
    const { guard, read } = makeGuard();
    guard.onPrompt('s1', 'who calls parseConfig?');
    const denied = read();
    assert.equal(denied.action, 'deny');
    assert.match(denied.message ?? '', /find_usages/);
    const guidance = guard.consumeGuidance('s1');
    assert.ok(guidance.some((g) => /Relationship question/.test(g)));
    const joined = guidance.join('\n');
    assert.match(joined, /get_task_context/);
    assert.match(joined, /find_usages/);
    assert.match(joined, /get_change_impact/);
    assert.match(joined, /get_tests_for/);
    assert.doesNotMatch(joined, /verify_patch|apply_on_pass/);
  });

  it('a new ordinary prompt resets the navigation streak', () => {
    const { guard, read } = makeGuard();
    read();
    read();
    assert.equal(read().action, 'deny');
    guard.onPrompt('s1', 'now add a small helper');
    assert.equal(read().action, 'allow');
  });
});

describe('guard: grep, glob, list and bash', () => {
  it('gates grep on code after the streak, allows non-code globs', () => {
    const { guard } = makeGuard();
    const grep = () => guard.beforeTool('s1', 'grep', { pattern: 'handler', path: 'src' });
    assert.equal(grep().action, 'allow');
    assert.equal(grep().action, 'allow');
    const denied = grep();
    assert.equal(denied.action, 'deny');
    assert.equal(denied.category, 'grep');
    assert.match(denied.message ?? '', /find_usages/);
    assert.equal(
      guard.beforeTool('s1', 'grep', { pattern: 'foo', include: '*.md' }).action,
      'allow',
    );
  });

  it('gates glob after the streak but allows non-code patterns', () => {
    const { guard } = makeGuard({ navigationMin: 2 });
    assert.equal(guard.beforeTool('s1', 'glob', { pattern: '**/*.ts' }).action, 'allow');
    const denied = guard.beforeTool('s1', 'glob', { pattern: '**/*.ts' });
    assert.equal(denied.action, 'deny');
    assert.equal(denied.category, 'glob');
    assert.equal(guard.beforeTool('s1', 'glob', { pattern: '**/*.md' }).action, 'allow');
  });

  it('treats grep pattern as a search term, not as a file filter', () => {
    const { guard } = makeGuard({ navigationMin: 0 });
    // A search for env-looking terms is code search, not .env file access.
    const envTerm = guard.beforeTool('s1', 'grep', { pattern: 'process.env', path: 'src' });
    assert.equal(envTerm.category, 'grep');
    const dotEnvTerm = guard.beforeTool('s2', 'grep', { pattern: '.env', path: 'src' });
    assert.equal(dotEnvTerm.category, 'grep');
    // A non-code-looking search term must still gate code grep.
    const jsonTerm = guard.beforeTool('s3', 'grep', { pattern: 'package.json', path: 'src' });
    assert.equal(jsonTerm.action, 'deny');
    assert.equal(jsonTerm.category, 'grep');
  });

  it('blocks grep include globs that mention .env, except template globs', () => {
    const { guard } = makeGuard({ navigationMin: 3 });
    for (const include of ['.env*', '.env.*', '**/.env', '**/.env*', 'config/.env.*']) {
      const d = guard.beforeTool('s1', 'grep', { pattern: 'DB_', include });
      assert.equal(d.action, 'deny', `${include} should be denied`);
      assert.equal(d.category, 'env', `${include} should be env`);
    }
    // Template globs stay allowed even on the first navigation attempt.
    for (const include of ['**/.env.example', '.env.sample']) {
      const d = guard.beforeTool('s2', 'grep', { pattern: 'DB_', include });
      assert.equal(d.action, 'allow', `${include} should be allowed`);
    }
  });

  it('blocks glob patterns that mention .env, except template patterns', () => {
    const { guard } = makeGuard({ navigationMin: 3 });
    for (const pattern of ['.env*', '**/.env.*', '**/.env']) {
      const d = guard.beforeTool('s1', 'glob', { pattern });
      assert.equal(d.action, 'deny', `${pattern} should be denied`);
      assert.equal(d.category, 'env');
    }
    for (const pattern of ['**/.env.example', '*.env.sample']) {
      assert.equal(guard.beforeTool('s2', 'glob', { pattern }).action, 'allow');
    }
  });

  it('gates source-dir listings but not the repo root', () => {
    const { guard } = makeGuard({ navigationMin: 0 });
    assert.equal(guard.beforeTool('s1', 'list', { path: ROOT }).action, 'allow');
    assert.equal(guard.beforeTool('s1', 'list', { path: path.join(ROOT, 'docs') }).action, 'allow');
    const denied = guard.beforeTool('s1', 'list', { path: path.join(ROOT, 'src') });
    assert.equal(denied.action, 'deny');
    assert.equal(denied.category, 'list');
  });

  it('gates code-exploration bash after the streak and allows builds/tests', () => {
    const { guard, trace } = makeGuard();
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'npm test' }).action, 'allow');
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'cat README.md' }).action, 'allow');
    // streak now armed (2 attempts of 3): next two exploration commands pass, then deny
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'cat src/app.ts' }).action, 'allow');
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'grep -rn foo src/' }).action, 'allow');
    // 4th navigation attempt (npm test + README are not navigation? README cat IS grep-cat
    // only for code/source; README.md has neither -> no nav) -> 3rd nav is cat src/app.ts,
    // let's assert further exploration is denied.
    const denied = guard.beforeTool('s1', 'bash', { command: 'git diff src/app.ts' });
    assert.equal(denied.action, 'deny');
    assert.equal(denied.category, 'bash');
    // a trace call resets denials, but the streak stays armed
    trace('trace_search', { query: 'app' });
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'cat src/app.ts' }).action, 'deny');
  });
});

describe('guard: .env protection', () => {
  it('denies .env access immediately in every navigation tool', () => {
    const { guard } = makeGuard({ navigationMin: 99 });
    const cases: Array<[string, Record<string, unknown>]> = [
      ['read', { filePath: path.join(ROOT, '.env') }],
      ['read', { filePath: path.join(ROOT, '.env.local') }],
      ['grep', { pattern: 'secret', path: path.join(ROOT, '.env') }],
      ['glob', { pattern: '**/.env*' }],
      ['bash', { command: 'cat .env' }],
    ];
    for (const [tool, args] of cases) {
      const d = guard.beforeTool('s1', tool, args);
      assert.equal(d.action, 'deny', `${tool} ${JSON.stringify(args)} should be denied`);
      assert.equal(d.category, 'env');
      assert.match(d.message ?? '', /get_env_vars/);
    }
    // templates remain readable
    assert.equal(
      guard.beforeTool('s1', 'read', { filePath: path.join(ROOT, '.env.example') }).action,
      'allow',
    );
  });
});

describe('guard: one-shot pack + verify_patch flow', () => {
  it('pack mode covers its files so later reads are not blocked, without forced register_edit', () => {
    const { guard, read, trace } = makeGuard({ navigationMin: 0 });
    const initial = read();
    assert.equal(initial.action, 'deny');
    assert.equal(initial.category, 'read');
    assert.match(initial.message ?? '', /Use trace-mcp for code reading — call get_outline first/);

    const pack = trace('get_task_context', { task: 'add a helper', mode: 'pack' });
    assert.equal(pack.action, 'allow');
    assert.equal(pack.consultation, true);
    assert.equal(pack.traceTool, 'get_task_context');
    assert.equal(guard.snapshot('s1')?.packActive, true);
    // Guard does not block reads or try to force register_edit.
    for (let i = 0; i < 5; i++) {
      assert.equal(read().action, 'allow', `read ${i + 1} after pack should be allowed`);
    }
    assert.doesNotMatch(guard.consumeGuidance('s1').join('\n'), /register_edit/);

    // A new prompt starts a new task and clears pack coverage.
    guard.onPrompt('s1', 'now change another file');
    assert.equal(guard.snapshot('s1')?.packActive, false);
    assert.equal(read().action, 'deny');
  });

  it('plain get_task_context does not unlock unconsulted reads', () => {
    const { guard, read, trace } = makeGuard({ navigationMin: 0 });
    assert.equal(trace('get_task_context', { task: 'add a helper' }).consultation, true);
    assert.equal(guard.snapshot('s1')?.packActive, false);
    assert.equal(read().action, 'deny');
  });

  it('allows verify_patch as a consultation and records its patch files', () => {
    const { guard, read } = makeGuard({ navigationMin: 0 });
    assert.equal(read().action, 'deny');
    const res = guard.beforeTool('s1', 'verify_patch', {
      pack_id: 'abc123',
      patch: {
        files: { 'src/app.ts': 'export const a = 2;\n' },
        edits: [{ file: 'src/other.ts', old: 'a', new: 'b' }],
      },
      apply_on_pass: true,
    });
    assert.equal(res.action, 'allow');
    assert.equal(res.consultation, true);
    assert.equal(res.traceTool, 'verify_patch');
    const files = guard.snapshot('s1')?.consultedFiles ?? [];
    assert.ok(files.includes('src/app.ts'));
    assert.ok(files.includes('src/other.ts'));
    // Patched files are consulted, so reads are allowed up to the repeat limit.
    assert.equal(read().action, 'allow');
    assert.equal(read().action, 'allow');
    assert.equal(read().action, 'allow');
    assert.equal(read().category, 'repeat-read');
  });

  it('parses pack + verify_patch in Code Mode execute (Promise.allSettled)', () => {
    const { guard, read } = makeGuard({ navigationMin: 0 });
    assert.equal(read().action, 'deny');
    const res = guard.beforeTool('s1', 'execute', {
      code: `
        const r = await Promise.allSettled([
          tools["trace"].get_task_context({ task: "fix bug", mode: "pack" }),
          tools["trace"].verify_patch({
            pack_id: "abc",
            patch: { files: { "src/app.ts": "x" } },
            apply_on_pass: true,
          }),
        ]);
        return r;
      `,
    });
    assert.equal(res.action, 'allow');
    assert.equal(res.consultation, true);
    assert.equal(res.traceTool, 'get_task_context');
    assert.equal(guard.snapshot('s1')?.packActive, true);
    assert.ok(guard.snapshot('s1')?.consultedFiles.includes('src/app.ts'));
    assert.equal(read().action, 'allow');
  });

  it('parses pack + verify_patch nested in batch under execute', () => {
    const { guard, read } = makeGuard({ navigationMin: 0 });
    assert.equal(read().action, 'deny');
    const res = guard.beforeTool('s1', 'execute', {
      code: 'return await tools["trace"].batch({ calls: [{ tool: "get_task_context", args: { task: "x", mode: "pack" } }] });',
    });
    assert.equal(res.consultation, true);
    // batch itself is the outer tool, but the nested pack activates coverage.
    assert.equal(guard.snapshot('s1')?.packActive, true);
    assert.equal(read().action, 'allow');
  });

  it('.env stays blocked after a pack and heredoc writes are not flagged', () => {
    const { guard, read, trace } = makeGuard({ navigationMin: 0 });
    trace('get_task_context', { task: 'add a helper', mode: 'pack' });
    const env = read('s1', { filePath: path.join(ROOT, '.env') });
    assert.equal(env.action, 'deny');
    assert.equal(env.category, 'env');
    assert.match(env.message ?? '', /get_env_vars/);
    assert.equal(
      guard.beforeTool('s1', 'bash', {
        command: "cat > src/app.ts <<'EOF'\nconst x = 1;\nEOF",
      }).action,
      'allow',
    );
  });
});

describe('guard: modes, auto-degrade and guidance', () => {
  it('advisory mode never denies but queues guidance', () => {
    const { guard } = makeGuard({ mode: 'advisory', navigationMin: 0 });
    const d = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(d.action, 'warn');
    assert.equal(d.category, 'read');
    assert.match(guard.consumeGuidance('s1').join('\n'), /trace-mcp/);
  });

  it('off mode allows everything including .env', () => {
    const { guard } = makeGuard({ mode: 'off', navigationMin: 0 });
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'allow');
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'cat .env' }).action, 'allow');
  });

  it('auto-degrades after configured denials with no consultation', () => {
    const { guard } = makeGuard({ navigationMin: 0, autoDegradeDenies: 2 });
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
    const degraded = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(degraded.action, 'allow');
    assert.equal(degraded.category, 'auto-degrade');
    assert.match(degraded.message ?? '', /Auto-degraded/);
  });

  it('re-arms the guard after a trace tool call during auto-degrade', () => {
    const { guard } = makeGuard({ navigationMin: 0, autoDegradeDenies: 2 });
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
    const degraded = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(degraded.category, 'auto-degrade');
    // Still degraded before any trace call.
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).category, 'auto-degrade');
    // A trace call clears autoDegradeUntil and re-arms the gate.
    guard.beforeTool('s1', 'trace_search', { query: 'handler' });
    assert.equal(guard.snapshot('s1')?.autoDegradeUntil, 0);
    const afterTrace = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(afterTrace.action, 'deny');
    assert.notEqual(afterTrace.category, 'auto-degrade');
  });

  it('does not auto-degrade when a consultation is recent', () => {
    const { guard } = makeGuard({ navigationMin: 0, autoDegradeDenies: 2 });
    guard.beforeTool('s1', 'trace_search', { query: 'foo' });
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
  });

  it('emits the trace_state hint once after stateHintTurns guarded calls', () => {
    const { guard } = makeGuard({ navigationMin: 999, stateHintTurns: 2 });
    guard.beforeTool('s1', 'read', { filePath: CODE });
    guard.beforeTool('s1', 'read', { filePath: CODE });
    const hint = guard.consumeGuidance('s1').join('\n');
    assert.match(hint, /trace_state_init/);
    guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(guard.consumeGuidance('s1').length, 0);
  });

  it('isolates sessions and cleans them up', () => {
    const { guard } = makeGuard({ navigationMin: 2 });
    assert.equal(guard.beforeTool('a', 'read', { filePath: CODE }).action, 'allow');
    assert.equal(guard.beforeTool('a', 'read', { filePath: CODE }).action, 'deny');
    assert.equal(guard.beforeTool('b', 'read', { filePath: CODE }).action, 'allow');
    guard.endSession('a');
    assert.equal(guard.snapshot('a'), null);
    assert.deepEqual(guard.sessions(), ['b']);
  });

  it('resolves guard mode strings tolerantly', () => {
    assert.equal(resolveGuardMode('strict'), 'strict');
    assert.equal(resolveGuardMode('coach'), 'advisory');
    assert.equal(resolveGuardMode('advisory'), 'advisory');
    assert.equal(resolveGuardMode('off'), 'off');
    assert.equal(resolveGuardMode('bogus', 'advisory'), 'advisory');
    assert.equal(resolveGuardMode(undefined), 'strict');
  });
});
