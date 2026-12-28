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
  it('routes the first code read to trace-mcp by default (hard routing)', () => {
    const { read } = makeGuard();
    const denied = read();
    assert.equal(denied.action, 'deny');
    assert.equal(denied.category, 'read');
    assert.match(denied.message ?? '', /get_task_context/);
    assert.match(denied.message ?? '', /get_outline/);
  });

  it('allows navigationMin-1 code reads with a custom streak, then routes', () => {
    const { read } = makeGuard({ navigationMin: 3 });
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
    const { guard, read } = makeGuard({ navigationMin: 3 });
    read();
    read();
    assert.equal(read().action, 'deny');
    guard.onPrompt('s1', 'now add a small helper');
    assert.equal(read().action, 'allow');
  });
});

describe('guard: grep, glob, list and bash', () => {
  it('routes code grep by default and allows non-code includes', () => {
    const hard = makeGuard();
    const first = hard.guard.beforeTool('s1', 'grep', { pattern: 'handler', path: 'src' });
    assert.equal(first.action, 'deny');
    assert.equal(first.category, 'grep');
    assert.match(first.message ?? '', /find_usages/);
    assert.equal(
      hard.guard.beforeTool('s1', 'grep', { pattern: 'foo', include: '*.md' }).action,
      'allow',
    );

    const { guard } = makeGuard({ navigationMin: 3 });
    const grep = () => guard.beforeTool('s1', 'grep', { pattern: 'handler', path: 'src' });
    assert.equal(grep().action, 'allow');
    assert.equal(grep().action, 'allow');
    const denied = grep();
    assert.equal(denied.action, 'deny');
    assert.equal(denied.category, 'grep');
    assert.match(denied.message ?? '', /find_usages/);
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

  it('routes code-exploration bash before any consultation and allows builds/tests', () => {
    const { guard, trace } = makeGuard();
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'npm test' }).action, 'allow');
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'git status' }).action, 'allow');
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'ls -la' }).action, 'allow');
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'cat README.md' }).action, 'allow');

    // First read/search of source is routed to get_task_context.
    const denied = guard.beforeTool('s1', 'bash', { command: 'cat src/app.ts' });
    assert.equal(denied.action, 'deny');
    assert.equal(denied.category, 'bash');
    assert.match(denied.message ?? '', /get_task_context/);
    const lsSrc = guard.beforeTool('s2', 'bash', { command: 'ls src' });
    assert.equal(lsSrc.action, 'deny');
    const gitShow = guard.beforeTool('s3', 'bash', { command: 'git show HEAD:src/app.ts' });
    assert.equal(gitShow.action, 'deny');

    // A trace consultation does not unlock shell reads of source.
    trace('trace_search', { query: 'app' });
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'cat src/app.ts' }).action, 'deny');
  });

  it('gates code-exploration bash after a custom streak once consulted', () => {
    const { guard, trace } = makeGuard({ navigationMin: 3 });
    trace('trace_search', { query: 'app' });
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'cat src/app.ts' }).action, 'allow');
    assert.equal(guard.beforeTool('s1', 'bash', { command: 'grep -rn foo src/' }).action, 'allow');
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
    assert.match(initial.message ?? '', /Use trace-mcp for code reading — FIRST get_task_context/);
    assert.match(initial.message ?? '', /get_outline/);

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

  it('.env stays blocked after a pack and source shell writes route to verify_patch', () => {
    const { guard, read, trace } = makeGuard({ navigationMin: 0 });
    trace('get_task_context', { task: 'add a helper', mode: 'pack' });
    const env = read('s1', { filePath: path.join(ROOT, '.env') });
    assert.equal(env.action, 'deny');
    assert.equal(env.category, 'env');
    assert.match(env.message ?? '', /get_env_vars/);
    const heredoc = guard.beforeTool('s1', 'bash', {
      command: "cat > src/app.ts <<'EOF'\nconst x = 1;\nEOF",
    });
    assert.equal(heredoc.action, 'deny');
    assert.equal(heredoc.category, 'bash');
    assert.match(heredoc.message ?? '', /verify_patch/);
    // Non-code redirection stays allowed.
    assert.equal(
      guard.beforeTool('s1', 'bash', { command: 'git status > /tmp/status.txt' }).action,
      'allow',
    );
  });
});

describe('guard: hard routing for edits and post-apply stop', () => {
  it('routes native code writes to verify_patch; non-code writes stay allowed', () => {
    const { guard, trace } = makeGuard();
    const write = (filePath: string) => guard.beforeTool('s1', 'write', { filePath, content: 'x' });

    // Before any consultation: direct to the one-shot pack flow.
    const beforePack = write(CODE);
    assert.equal(beforePack.action, 'deny');
    assert.equal(beforePack.category, 'edit');
    assert.match(beforePack.message ?? '', /get_task_context/);
    assert.match(beforePack.message ?? '', /verify_patch/);

    // Non-code files (docs, config) are never gated.
    assert.equal(write(path.join(ROOT, 'README.md')).action, 'allow');
    assert.equal(write(path.join(ROOT, 'package.json')).action, 'allow');

    // After a pack, native edit is still routed to verify_patch.
    trace('get_task_context', { task: 'add a helper', mode: 'pack' });
    const afterPack = write(CODE);
    assert.equal(afterPack.action, 'deny');
    assert.equal(afterPack.category, 'edit');
    assert.match(afterPack.message ?? '', /trace-mcp verify_patch/);
    assert.match(afterPack.message ?? '', /not native write\/edit/);
    // `edit` with the OpenCode argument shape (path/oldString/newString).
    const edit = guard.beforeTool('s1', 'edit', { path: CODE, oldString: 'a', newString: 'b' });
    assert.equal(edit.action, 'deny');
  });

  it('gates patch/apply_patch payloads and extracts their target paths', () => {
    const { guard, trace } = makeGuard();
    const applyPatch = guard.beforeTool('s1', 'apply_patch', {
      input: '*** Begin Patch\n*** Update File: src/app.ts\n@@\n-a\n+b\n*** End Patch',
    });
    assert.equal(applyPatch.action, 'deny');
    assert.equal(applyPatch.category, 'edit');
    assert.match(applyPatch.message ?? '', /src\/app\.ts/);

    const patchText = guard.beforeTool('s1', 'patch', {
      patchText: '--- a/src/app.ts\n+++ b/src/app.ts\n@@\n-a\n+b\n',
    });
    assert.equal(patchText.action, 'deny');
    assert.equal(patchText.category, 'edit');

    // Unparseable patch payloads are gated rather than silently allowed.
    const opaque = guard.beforeTool('s1', 'patch', { unknown: 'payload' });
    assert.equal(opaque.action, 'deny');
    assert.equal(opaque.category, 'edit');
    assert.match(opaque.message ?? '', /source patch/);

    // Non-code patch payloads stay allowed.
    const readme = guard.beforeTool('s1', 'apply_patch', {
      input: '*** Begin Patch\n*** Update File: README.md\n@@\n-a\n+b\n*** End Patch',
    });
    assert.equal(readme.action, 'allow');

    // After a pack the same patch is still routed to verify_patch.
    trace('get_task_context', { task: 'add a helper', mode: 'pack' });
    const afterPack = guard.beforeTool('s1', 'apply_patch', {
      input: '*** Begin Patch\n*** Update File: src/app.ts\n@@\n-a\n+b\n*** End Patch',
    });
    assert.equal(afterPack.action, 'deny');
    assert.equal(afterPack.category, 'edit');
  });

  it('excludes only directories inside the repo, not build-like workspace ancestors', () => {
    const root = '/Users/me/build/app';
    const code = `${root}/src/main.ts`;
    const { guard, trace } = makeGuard({}, root);
    const read = (filePath: string) => guard.beforeTool('s1', 'read', { path: filePath });
    const write = (filePath: string) =>
      guard.beforeTool('s1', 'write', { path: filePath, content: 'x' });

    // An ancestor named `build` must not make repo source read/write exempt.
    const readDenied = read(code);
    assert.equal(readDenied.action, 'deny');
    assert.equal(readDenied.category, 'read');
    const writeDenied = write(code);
    assert.equal(writeDenied.action, 'deny');
    assert.equal(writeDenied.category, 'edit');
    const listed = guard.beforeTool('s1', 'list', { path: `${root}/src` });
    assert.equal(listed.action, 'deny');
    assert.equal(
      guard.beforeTool('s1', 'grep', { pattern: 'x', path: `${root}/src` }).action,
      'deny',
    );
    assert.equal(
      guard.beforeTool('s1', 'glob', { pattern: '**/*.ts', path: `${root}/src` }).action,
      'deny',
    );

    // Real excluded dirs inside the repo stay allowed.
    assert.equal(read(`${root}/dist/out.js`).action, 'allow');
    assert.equal(read(`${root}/node_modules/pkg/index.js`).action, 'allow');
    assert.equal(write(`${root}/dist/out.js`).action, 'allow');

    // Fresh guard for shell/post-pack paths (the five denials above trip auto-degrade).
    const second = makeGuard({}, root);
    assert.equal(second.guard.beforeTool('s1', 'bash', { command: `cat ${code}` }).action, 'deny');
    assert.equal(
      second.guard.beforeTool('s1', 'bash', { command: `echo x > ${code}` }).action,
      'deny',
    );

    // After a pack, source writes in a build-rooted workspace still route to verify_patch.
    second.trace('get_task_context', { task: 'edit main', mode: 'pack' });
    const afterPack = second.guard.beforeTool('s1', 'write', { path: code, content: 'x' });
    assert.equal(afterPack.action, 'deny');
    assert.equal(afterPack.category, 'edit');
  });

  it('auto-degrade also passes exploratory shell commands (trace tooling unavailable)', () => {
    const { guard } = makeGuard({ navigationMin: 1, autoDegradeDenies: 2 });
    const cmd = { command: 'cat src/app.ts' };
    assert.equal(guard.beforeTool('s1', 'bash', cmd).action, 'deny');
    assert.equal(guard.beforeTool('s1', 'bash', cmd).action, 'deny');
    const degraded = guard.beforeTool('s1', 'bash', cmd);
    assert.equal(degraded.action, 'allow');
    assert.equal(degraded.category, 'auto-degrade');
    // Subsequent exploratory shell calls stay allowed through the window.
    const after = guard.beforeTool('s1', 'bash', { command: 'grep -rn foo src/' });
    assert.equal(after.action, 'allow');
    assert.equal(after.category, 'auto-degrade');
    // .env protection still blocks during auto-degrade.
    const env = guard.beforeTool('s1', 'bash', { command: 'cat .env' });
    assert.equal(env.action, 'deny');
    assert.equal(env.category, 'env');
  });

  it('auto-degrades native code edits after repeated denials (trace tooling unavailable escape)', () => {
    const { guard, trace } = makeGuard({ autoDegradeDenies: 3 });
    trace('get_task_context', { task: 'add a helper', mode: 'pack' });
    const write = () => guard.beforeTool('s1', 'write', { path: CODE, content: 'x' });
    assert.equal(write().action, 'deny');
    assert.equal(write().action, 'deny');
    const degraded = write();
    assert.equal(degraded.action, 'allow');
    assert.equal(degraded.category, 'auto-degrade');
    assert.match(degraded.message ?? '', /Auto-degraded/);
  });

  it('stops after verify_patch applies: native and trace calls are blocked until the next prompt', () => {
    const { guard, read, trace } = makeGuard();
    trace('get_task_context', { task: 'add a helper', mode: 'pack' });
    const verify = guard.beforeTool('s1', 'verify_patch', {
      pack_id: 'abc',
      patch: { files: { 'src/app.ts': 'export const a = 2;\n' } },
      apply_on_pass: true,
    });
    assert.equal(verify.action, 'allow');
    // Not applied yet: pack reads still pass.
    assert.equal(read().action, 'allow');

    guard.afterTool(
      's1',
      'verify_patch',
      { pack_id: 'abc', patch: { files: { 'src/app.ts': 'x' } }, apply_on_pass: true },
      JSON.stringify({ ok: true, applied: true, next: 'done' }),
    );
    assert.equal(guard.snapshot('s1')?.verifyApplied, true);
    assert.match(guard.consumeGuidance('s1').join('\n'), /verify_patch applied/);

    const postRead = read();
    assert.equal(postRead.action, 'deny');
    assert.equal(postRead.category, 'post-apply');
    assert.match(postRead.message ?? '', /STOP/);
    const postWrite = guard.beforeTool('s1', 'write', { path: CODE, content: 'x' });
    assert.equal(postWrite.action, 'deny');
    assert.equal(postWrite.category, 'post-apply');
    const postExecute = guard.beforeTool('s1', 'execute', {
      code: 'return await tools.trace.get_task_context({ task: "x", mode: "pack" });',
    });
    assert.equal(postExecute.action, 'deny');
    assert.equal(postExecute.category, 'post-apply');
    const postTrace = guard.beforeTool('s1', 'trace_get_task_context', { task: 'x' });
    assert.equal(postTrace.action, 'deny');

    // A corrective verify_patch (e.g. replacing a probe patch) is still allowed.
    const corrective = guard.beforeTool('s1', 'execute', {
      code: 'return await tools.trace.verify_patch({ pack_id: "abc", patch: { files: { "src/app.ts": "export const a = 3;\\n" } }, apply_on_pass: true });',
    });
    assert.equal(corrective.action, 'allow');
    const correctiveDirect = guard.beforeTool('s1', 'verify_patch', {
      pack_id: 'abc',
      patch: { files: {} },
      apply_on_pass: true,
    });
    assert.equal(correctiveDirect.action, 'allow');

    // A new user prompt starts a new task and re-arms the guard.
    guard.onPrompt('s1', 'now change the title');
    assert.equal(guard.snapshot('s1')?.verifyApplied, false);
    assert.equal(
      guard.beforeTool('s1', 'trace_get_task_context', { task: 'x', mode: 'pack' }).action,
      'allow',
    );
  });

  it('detects a successful verify_patch returned through Code Mode execute', () => {
    const { guard } = makeGuard();
    guard.beforeTool('s1', 'execute', {
      code: 'return await tools.trace.get_task_context({ task: "add", mode: "pack" });',
    });
    const code =
      'return await tools.trace.verify_patch({ pack_id: "p", patch: { files: {} }, apply_on_pass: true });';
    guard.afterTool(
      's1',
      'execute',
      { code },
      '{"ok":true,"packId":"p","attempt":1,"applied":true,"next":"done"}',
    );
    assert.equal(guard.snapshot('s1')?.verifyApplied, true);
    const post = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(post.action, 'deny');
    assert.equal(post.category, 'post-apply');
  });

  it('failed verify_patch results do not trigger the post-apply stop', () => {
    const { guard } = makeGuard();
    guard.afterTool(
      's1',
      'verify_patch',
      { pack_id: 'p', patch: { files: {} }, apply_on_pass: true },
      '{"ok":false,"applied":false,"errors":[{"message":"x"}]}',
    );
    assert.equal(guard.snapshot('s1')?.verifyApplied, false);
  });

  it('persists the pack budget: 4000 for small edits, 8000 for comprehension and test/feature edits', () => {
    const { guard } = makeGuard();
    guard.onPrompt('s1', 'add a helper to src/app.ts');
    assert.equal(guard.snapshot('s1')?.editIntent, true);
    assert.equal(guard.snapshot('s1')?.packBudget, 4000);

    guard.onPrompt('s1', 'add a feature test for the ticket access gate');
    assert.equal(guard.snapshot('s1')?.packBudget, 8000);

    guard.onPrompt('s1', 'explain how the ticket access gate works');
    assert.equal(guard.snapshot('s1')?.editIntent, false);
    assert.equal(guard.snapshot('s1')?.packBudget, 8000);

    // Substrings in ordinary prompts do not flip comprehension to 4000/edit.
    guard.onPrompt('s1', 'explain how the address validation works with the prefix flag');
    assert.equal(guard.snapshot('s1')?.editIntent, false);
    assert.equal(guard.snapshot('s1')?.packBudget, 8000);
    guard.onPrompt('s1', 'где настройки подключения и где реализация метода');
    assert.equal(guard.snapshot('s1')?.editIntent, false);
    assert.equal(guard.snapshot('s1')?.packBudget, 8000);

    // Explicit no-change instructions win over edit verbs.
    guard.onPrompt('s1', 'add a helper but do not change files, only explain');
    assert.equal(guard.snapshot('s1')?.editIntent, false);
    assert.equal(guard.snapshot('s1')?.packBudget, 8000);

    // Unclear prompts default to the large budget.
    guard.onPrompt('s1', 'please review the gate behaviour');
    assert.equal(guard.snapshot('s1')?.editIntent, false);
    assert.equal(guard.snapshot('s1')?.packBudget, 8000);
  });

  it('stops comprehension sessions after a pack returns a packId', () => {
    const { guard } = makeGuard({ stopAfterPack: true, navigationMin: 0 });
    guard.onPrompt('s1', 'explain how the ticket access gate works');
    const packCode =
      'return await tools.trace.get_task_context({ task: "explain", mode: "pack", token_budget: 8000 });';
    assert.equal(guard.beforeTool('s1', 'execute', { code: packCode }).action, 'allow');
    const noteResult = guard.afterTool(
      's1',
      'execute',
      { code: packCode },
      '{"packId":"abcdef123456"}',
    );
    assert.equal(guard.snapshot('s1')?.packDone, true);
    assert.equal(guard.snapshot('s1')?.packKind, 'answer');
    assert.match(noteResult.note ?? '', /Pack already delivered/);
    assert.match(noteResult.note ?? '', /Answer now from the pack/);
    assert.match(noteResult.note ?? '', /verify_patch/);
    // The system hint is injected once from the packDone snapshot; the pack
    // note must not also be queued into guidance.
    assert.doesNotMatch(guard.consumeGuidance('s1').join('\n'), /Pack already delivered/);

    const blockRead = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(blockRead.action, 'deny');
    assert.equal(blockRead.category, 'post-apply');
    assert.match(blockRead.message ?? '', /Pack already delivered/);
    assert.match(blockRead.message ?? '', /no more tool calls/);
    assert.match(blockRead.message ?? '', /verify_patch/);
    const blockTrace = guard.beforeTool('s1', 'trace_get_symbol', { fqn: 'A' });
    assert.equal(blockTrace.action, 'deny');
    const blockExecute = guard.beforeTool('s1', 'execute', {
      code: 'return await tools.trace.get_symbol({ fqn: "A" });',
    });
    assert.equal(blockExecute.action, 'deny');
    assert.match(blockExecute.message ?? '', /no more tool calls/);
    // Even in a comprehension pack, verify_patch remains possible (a missed
    // edit intent must not trap an edit prompt in the answer branch).
    const verify = guard.beforeTool('s1', 'execute', {
      code: 'return await tools.trace.verify_patch({ pack_id: "abcdef123456", patch: { files: {} }, apply_on_pass: true });',
    });
    assert.equal(verify.action, 'allow');
    assert.equal(
      guard.beforeTool('s1', 'verify_patch', {
        pack_id: 'abcdef123456',
        patch: { files: {} },
        apply_on_pass: true,
      }).action,
      'allow',
    );
  });

  it('post-pack stop is non-blocking in advisory mode', () => {
    const { guard } = makeGuard({ mode: 'advisory', stopAfterPack: true, navigationMin: 0 });
    guard.onPrompt('s1', 'explain how the ticket access gate works');
    const packCode =
      'return await tools.trace.get_task_context({ task: "explain", mode: "pack" });';
    guard.beforeTool('s1', 'execute', { code: packCode });
    guard.afterTool('s1', 'execute', { code: packCode }, '{"packId":"abcdef123456"}');
    const read = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(read.action, 'warn');
    assert.equal(read.category, 'post-apply');
    assert.match(read.message ?? '', /Pack already delivered/);
    // verify_patch is allowed in advisory mode too.
    assert.equal(
      guard.beforeTool('s1', 'verify_patch', {
        pack_id: 'abcdef123456',
        patch: { files: {} },
        apply_on_pass: true,
      }).action,
      'allow',
    );
  });

  it('post-pack denials count toward auto-degrade after the consultation window', () => {
    const { guard, advance } = makeGuard({ stopAfterPack: true, navigationMin: 0 });
    guard.onPrompt('s1', 'explain how the ticket access gate works');
    const packCode =
      'return await tools.trace.get_task_context({ task: "explain", mode: "pack" });';
    guard.beforeTool('s1', 'execute', { code: packCode });
    guard.afterTool('s1', 'execute', { code: packCode }, '{"packId":"abcdef123456"}');
    advance(6 * 60 * 1000);
    for (let i = 0; i < 5; i++) {
      assert.equal(
        guard.beforeTool('s1', 'read', { filePath: CODE }).action,
        'deny',
        `denial ${i}`,
      );
    }
    const degraded = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(degraded.action, 'allow');
    assert.equal(degraded.category, 'auto-degrade');
  });

  it('keeps edit sessions flowing after a pack: only verify_patch is allowed', () => {
    const { guard } = makeGuard({ stopAfterPack: true, navigationMin: 0 });
    guard.onPrompt('s1', 'add a helper to src/app.ts');
    const packCode =
      'return await tools.trace.get_task_context({ task: "add", mode: "pack", token_budget: 4000 });';
    assert.equal(guard.beforeTool('s1', 'execute', { code: packCode }).action, 'allow');
    // Nested trace event and outer execute event both return the note; the
    // note is not also queued into guidance (systemHints injects it once).
    const nested = guard.afterTool(
      's1',
      'trace_get_task_context',
      { task: 'add', mode: 'pack' },
      '{"packId":"abcdef123456"}',
    );
    assert.match(nested.note ?? '', /verify_patch/);
    assert.match(nested.note ?? '', /single-line `old` anchors/);
    const outer = guard.afterTool('s1', 'execute', { code: packCode }, '{"packId":"abcdef123456"}');
    assert.match(outer.note ?? '', /verify_patch/);
    assert.equal(
      guard.consumeGuidance('s1').filter((g) => /Pack already delivered/.test(g)).length,
      0,
    );
    assert.equal(guard.snapshot('s1')?.packKind, 'patch');

    const blockRead = guard.beforeTool('s1', 'read', { filePath: CODE });
    assert.equal(blockRead.action, 'deny');
    assert.match(blockRead.message ?? '', /Pack already delivered/);
    assert.match(blockRead.message ?? '', /verify_patch/);
    const blockSymbol = guard.beforeTool('s1', 'execute', {
      code: 'return await tools.trace.get_symbol({ fqn: "A" });',
    });
    assert.equal(blockSymbol.action, 'deny');
    const verify = guard.beforeTool('s1', 'execute', {
      code: 'return await tools.trace.verify_patch({ pack_id: "abcdef123456", patch: { files: {} }, apply_on_pass: true });',
    });
    assert.equal(verify.action, 'allow');
    const directVerify = guard.beforeTool('s1', 'verify_patch', {
      pack_id: 'abcdef123456',
      patch: { files: {} },
      apply_on_pass: true,
    });
    assert.equal(directVerify.action, 'allow');
  });

  it('post-pack gate is identical for edit-classified and question prompts', () => {
    const cases = [
      ['Please also add a helper', true, 4000, 'patch'],
      ['Can you also update the gate?', true, 4000, 'patch'],
      ['We should also add a test', true, 8000, 'patch'],
      ['Replace the timeout in Config with 30', true, 4000, 'patch'],
      ['Make the handler return 404', true, 4000, 'patch'],
      ['убери лишнюю проверку', true, 4000, 'patch'],
      ['сделай обработчик возвращающим 404', true, 4000, 'patch'],
      ['переделай гейт доступа', true, 4000, 'patch'],
      ['How does the patch verification work?', false, 8000, 'answer'],
    ] as const;
    for (const [prompt, editIntent, budget, packKind] of cases) {
      const { guard } = makeGuard({ stopAfterPack: true, navigationMin: 0 });
      guard.onPrompt('s1', prompt);
      assert.equal(guard.snapshot('s1')?.editIntent, editIntent, prompt);
      assert.equal(guard.snapshot('s1')?.packBudget, budget, prompt);
      const packCode =
        'return await tools.trace.get_task_context({ task: "t", mode: "pack", token_budget: 8000 });';
      assert.equal(guard.beforeTool('s1', 'execute', { code: packCode }).action, 'allow', prompt);
      const packRes = guard.afterTool(
        's1',
        'execute',
        { code: packCode },
        '{"packId":"abcdef123456"}',
      );
      assert.equal(guard.snapshot('s1')?.packKind, packKind, prompt);
      // The note is unified and always offers both answer and verify_patch.
      assert.match(packRes.note ?? '', /Pack already delivered/, prompt);
      assert.match(packRes.note ?? '', /Answer now from the pack/, prompt);
      assert.match(packRes.note ?? '', /verify_patch/, prompt);
      const read = guard.beforeTool('s1', 'read', { filePath: CODE });
      assert.equal(read.action, 'deny', prompt);
      assert.match(read.message ?? '', /Pack already delivered/, prompt);
      assert.match(read.message ?? '', /verify_patch/, prompt);
      assert.equal(
        guard.beforeTool('s1', 'bash', { command: 'cat src/app.ts' }).action,
        'deny',
        prompt,
      );
      assert.equal(guard.beforeTool('s1', 'trace_get_symbol', { fqn: 'A' }).action, 'deny', prompt);
      assert.equal(
        guard.beforeTool('s1', 'execute', {
          code: 'return await tools.trace.verify_patch({ pack_id: "abcdef123456", patch: { files: {} }, apply_on_pass: true });',
        }).action,
        'allow',
        prompt,
      );
      assert.equal(
        guard.beforeTool('s1', 'verify_patch', {
          pack_id: 'abcdef123456',
          patch: { files: {} },
          apply_on_pass: true,
        }).action,
        'allow',
        prompt,
      );
    }
  });

  it('allows repeated verify_patch attempts after a pack until one applies', () => {
    const { guard } = makeGuard({ stopAfterPack: true, navigationMin: 0 });
    guard.onPrompt('s1', 'Please also add a helper');
    const packCode = 'return await tools.trace.get_task_context({ task: "t", mode: "pack" });';
    guard.beforeTool('s1', 'execute', { code: packCode });
    guard.afterTool('s1', 'execute', { code: packCode }, '{"packId":"abcdef123456"}');
    const verifyArgs = {
      code: 'return await tools.trace.verify_patch({ pack_id: "abcdef123456", patch: { files: {} }, apply_on_pass: true });',
    };
    for (let i = 0; i < 3; i++) {
      assert.equal(guard.beforeTool('s1', 'execute', verifyArgs).action, 'allow', `attempt ${i}`);
      guard.afterTool('s1', 'execute', verifyArgs, '{"ok":false,"applied":false}');
      assert.equal(guard.snapshot('s1')?.verifyApplied, false);
      assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
    }
    assert.equal(guard.beforeTool('s1', 'execute', verifyArgs).action, 'allow');
    guard.afterTool(
      's1',
      'execute',
      verifyArgs,
      '{"ok":true,"packId":"abcdef123456","attempt":1,"applied":true,"next":"done"}',
    );
    assert.equal(guard.snapshot('s1')?.verifyApplied, true);
    assert.equal(guard.beforeTool('s1', 'read', { filePath: CODE }).action, 'deny');
    assert.equal(guard.beforeTool('s1', 'execute', verifyArgs).action, 'allow');
    assert.equal(
      guard.beforeTool('s1', 'execute', {
        code: 'return await tools.trace.get_symbol({ fqn: "A" });',
      }).action,
      'deny',
    );
  });

  it('keeps benchmark prompts on sensible soft budgets and notes', () => {
    const cases = [
      [
        'p1',
        'Где и как реализован гейт доступа организатора к контактам тикета (объяснение; код не менять)',
        false,
        8000,
        /Answer now from the pack/,
      ],
      [
        'p2',
        'Расширь гейт доступа к контактам тикетов: role=admin, access_source (subscription/vip/admin/none), feature-тест на админа, php -l',
        true,
        8000,
        /verify_patch/,
      ],
      [
        'rv1',
        'EventTicket: добавь SOURCE_AVITO и подпись Avito в getSourceLabelAttribute(), остальное не менять, php -l',
        true,
        4000,
        /verify_patch/,
      ],
      [
        'bug1',
        'DiscountHelper::calculateDiscountedPrice: clamp 0-100%, price >= 0, normal cases unchanged',
        true,
        4000,
        /verify_patch/,
      ],
    ] as const;
    for (const [name, prompt, editIntent, budget, noteRe] of cases) {
      const { guard } = makeGuard({ stopAfterPack: true, navigationMin: 0 });
      guard.onPrompt('s1', prompt);
      assert.equal(guard.snapshot('s1')?.editIntent, editIntent, name);
      assert.equal(guard.snapshot('s1')?.packBudget, budget, name);
      const packCode = 'return await tools.trace.get_task_context({ task: "t", mode: "pack" });';
      guard.beforeTool('s1', 'execute', { code: packCode });
      const res = guard.afterTool('s1', 'execute', { code: packCode }, '{"packId":"abcdef123456"}');
      assert.match(res.note ?? '', /Pack already delivered/, name);
      assert.match(res.note ?? '', /Answer now from the pack/, name);
      assert.match(res.note ?? '', /verify_patch/, name);
      assert.match(res.note ?? '', noteRe, name);
    }
  });

  it('does not apply the post-pack stop when stopAfterPack is off (default)', () => {
    const { guard } = makeGuard();
    guard.onPrompt('s1', 'explain how the ticket access gate works');
    const packCode =
      'return await tools.trace.get_task_context({ task: "explain", mode: "pack" });';
    guard.beforeTool('s1', 'execute', { code: packCode });
    const res = guard.afterTool('s1', 'execute', { code: packCode }, '{"packId":"abcdef123456"}');
    assert.equal(res.note, undefined);
    assert.equal(guard.beforeTool('s1', 'trace_get_symbol', { fqn: 'A' }).action, 'allow');
  });

  it('denies targeted source reads when allowTargetedReads is false', () => {
    const { read } = makeGuard({ navigationMin: 0, allowTargetedReads: false });
    const targeted = read('s1', { filePath: CODE, offset: 10, limit: 20 });
    assert.equal(targeted.action, 'deny');
    assert.equal(targeted.category, 'read');
    const legacy = makeGuard({ navigationMin: 0 });
    assert.equal(legacy.read('s1', { filePath: CODE, offset: 10, limit: 20 }).action, 'allow');
  });

  it('recognises framework source trees outside src/app for listings and searches', () => {
    const { guard } = makeGuard({ navigationMin: 1 });
    const list = (dir: string) => guard.beforeTool('s1', 'list', { path: path.join(ROOT, dir) });
    assert.equal(list('routes').action, 'deny');
    assert.equal(list('database').action, 'deny');
    assert.equal(list('resources').action, 'deny');
    const wt = makeGuard({ navigationMin: 1 });
    assert.equal(
      wt.guard.beforeTool('s1', 'grep', { pattern: 'x', path: path.join(ROOT, 'templates') })
        .action,
      'deny',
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
