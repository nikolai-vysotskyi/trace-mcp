import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  canonicalMarkerKey,
  classifyBash,
  extractCodeModeTraceCalls,
  extractConsultedFiles,
  extractPromptText,
  isCodePath,
  isCodeWritePath,
  isExploratoryShell,
  isNonCodePath,
  isSensitiveEnvPath,
  isSensitiveEnvToken,
  looksLikeEditTask,
  looksLikeRelationshipQuestion,
  matchTraceTool,
  mentionsSensitiveEnv,
  normalizeToolName,
  splitShellTokens,
  toProjectRelative,
  writesSourceViaShell,
} from '../plugin/lib/policy.ts';

describe('matchTraceTool', () => {
  it('matches bare, server-prefixed and mcp-prefixed trace tool names', () => {
    for (const name of [
      'search',
      'get_outline',
      'trace_search',
      'trace_get_outline',
      'trace-mcp_search',
      'trace-mcp:get_symbol',
      'mcp__trace__find_usages',
      'verify_patch',
      'trace_verify_patch',
      'trace-mcp:verify_patch',
      'TRACE_GET_OUTLINE',
    ]) {
      const res = matchTraceTool(name);
      assert.equal(res.matched, true, `${name} should match`);
      assert.ok(res.bare);
    }
  });

  it('does not match native tools or unrelated MCP tools', () => {
    for (const name of [
      'read',
      'grep',
      'glob',
      'bash',
      'edit',
      'write',
      'other_search',
      'github_search',
    ]) {
      assert.equal(matchTraceTool(name).matched, false, `${name} should not match`);
    }
  });

  it('respects custom server names', () => {
    assert.equal(matchTraceTool('trace-mcp_search').matched, true);
    assert.equal(matchTraceTool('codesearch_search', ['codesearch']).matched, true);
    assert.equal(matchTraceTool('trace_search', ['codesearch']).matched, false);
  });

  it('normalizes names', () => {
    assert.equal(normalizeToolName('  Read_FILE '), 'read_file');
  });
});

describe('path classification', () => {
  it('detects sensitive env files but allows templates', () => {
    assert.equal(isSensitiveEnvPath('.env'), true);
    assert.equal(isSensitiveEnvPath('apps/api/.env.local'), true);
    assert.equal(isSensitiveEnvPath('.env.production'), true);
    assert.equal(isSensitiveEnvPath('.env.example'), false);
    assert.equal(isSensitiveEnvPath('.env.sample'), false);
    assert.equal(isSensitiveEnvPath('config/env.ts'), false);
  });

  it('classifies code and non-code extensions', () => {
    assert.equal(isCodePath('src/a.ts'), true);
    assert.equal(isCodePath('app/Http/Controllers/UserController.php'), true);
    assert.equal(isCodePath('resources/js/App.vue'), true);
    assert.equal(isCodePath('README.md'), false);
    assert.equal(isNonCodePath('README.md'), true);
    assert.equal(isNonCodePath('config.yaml'), true);
    assert.equal(isNonCodePath('src/a.ts'), false);
  });

  it('computes project-relative paths and canonical marker keys', () => {
    assert.equal(toProjectRelative('/repo/src/a.ts', '/repo'), 'src/a.ts');
    assert.equal(toProjectRelative('./src/a.ts', '/repo'), 'src/a.ts');
    assert.equal(canonicalMarkerKey('/repo/src/a.ts', '/repo'), 'src/a.ts');
    assert.equal(canonicalMarkerKey('./src/a.ts', '/repo'), 'src/a.ts');
    assert.equal(canonicalMarkerKey('repo/src/a.ts', '/repo'), 'src/a.ts');
  });
});

describe('looksLikeRelationshipQuestion', () => {
  it('matches relationship shapes in EN and RU', () => {
    assert.equal(looksLikeRelationshipQuestion('who calls parseConfig?'), true);
    assert.equal(looksLikeRelationshipQuestion('what breaks if I change parseConfig'), true);
    assert.equal(looksLikeRelationshipQuestion('which tests cover the auth flow'), true);
    assert.equal(looksLikeRelationshipQuestion('all usages of getSymbol'), true);
    assert.equal(looksLikeRelationshipQuestion('кто вызывает parseConfig'), true);
    assert.equal(looksLikeRelationshipQuestion('какие тесты покрывают auth'), true);
  });

  it('does not match ordinary prompts', () => {
    assert.equal(looksLikeRelationshipQuestion('add a button to the settings page'), false);
    assert.equal(looksLikeRelationshipQuestion('fix the failing build'), false);
  });
});

describe('classifyBash', () => {
  it('flags code exploration commands', () => {
    assert.equal(classifyBash('grep -rn foo src/').violation, 'grep-cat');
    assert.equal(classifyBash('cat src/app.ts').violation, 'grep-cat');
    assert.equal(classifyBash('rg "handler" src').violation, 'grep-cat');
    assert.equal(classifyBash('ls src').violation, 'ls-find');
    assert.equal(classifyBash('find src -name "*.ts"').violation, 'ls-find');
    assert.equal(classifyBash('git show HEAD:src/app.ts').violation, 'git-show');
    assert.equal(classifyBash('git blame src/app.ts').violation, 'git-show');
    assert.equal(classifyBash('git log -p -- src/app.ts').violation, 'git-log-p');
    assert.equal(classifyBash('git diff src/app.ts').violation, 'git-diff');
    assert.equal(classifyBash('cat .env').violation, 'env');
    assert.equal(classifyBash('sed -n 1,20p src/app.ts').violation, 'grep-cat');
    assert.equal(classifyBash('ast-grep --pattern "foo" src').violation, 'ast-grep');
  });

  it('allows builds, tests, git status, non-code files and safe roots', () => {
    for (const cmd of [
      'npm test',
      'pnpm build',
      'git status',
      'git log --oneline -5',
      'git diff --stat',
      'cat README.md',
      'cat .env.example',
      'grep -rn foo README.md',
      'ls',
      'ls .',
      'ls /tmp',
      'cat package.json',
      'node --test tests/a.test.ts',
      'rg foo node_modules/',
    ]) {
      assert.equal(classifyBash(cmd).violation, null, `${cmd} should be allowed`);
    }
  });

  it('extracts path-looking tokens', () => {
    assert.deepEqual(classifyBash('cat src/a.ts src/b.ts').files, ['src/a.ts', 'src/b.ts']);
  });

  it('detects .env access per shell token with trailing args, pipes and redirects', () => {
    assert.deepEqual(splitShellTokens('cat .env && echo done'), ['cat', '.env', 'echo', 'done']);
    assert.equal(isSensitiveEnvToken('.env.local'), true);
    assert.equal(isSensitiveEnvToken('process.env.HOME'), false);
    for (const cmd of [
      'cat .env.local | grep DB',
      'cat .env && echo done',
      'diff .env .env.example',
      'cat ".env"',
      'node --env-file=.env run',
      'cat .env*',
      'cat config/.env.production',
      'cat > /tmp/x < .env',
    ]) {
      assert.equal(classifyBash(cmd).violation, 'env', `${cmd} should be env`);
    }
  });

  it('allows template-only commands and non-path env mentions', () => {
    for (const cmd of [
      'cat .env.example',
      'cat .env.sample',
      'diff .env.example .env.sample',
      'node -e "console.log(process.env.HOME)"',
    ]) {
      assert.equal(classifyBash(cmd).violation, null, `${cmd} should be allowed`);
    }
  });

  it('flags globs that mention .env but not template globs', () => {
    assert.equal(mentionsSensitiveEnv('.env*'), true);
    assert.equal(mentionsSensitiveEnv('**/.env.*'), true);
    assert.equal(mentionsSensitiveEnv('**/.env'), true);
    assert.equal(mentionsSensitiveEnv('**/.env.example'), false);
    assert.equal(mentionsSensitiveEnv('*.ts'), false);
  });

  it('does not flag heredoc bodies or non-code write targets', () => {
    for (const cmd of [
      "cat <<'EOF'\nconst a = 1;\nEOF",
      "cat > notes.md <<'EOF'\ngrep -rn foo src/\nEOF",
      "node <<'EOF'\nconsole.log('hi')\nEOF",
      "cat <<-'EOF'\n\tsrc/app.ts\n\tEOF",
    ]) {
      assert.equal(classifyBash(cmd).violation, null, `${cmd} should be allowed`);
    }
    // Command line reads are still flagged; .env on the command line still blocks.
    assert.equal(
      classifyBash("cat > src/app.ts <<'EOF'\nconst x = 1;\nEOF").violation,
      'shell-write',
    );
    assert.equal(classifyBash("cat src/app.ts <<'EOF'\nbody\nEOF").violation, 'grep-cat');
    assert.equal(classifyBash("grep -rn foo src <<'EOF'\nbody\nEOF").violation, 'grep-cat');
    assert.equal(classifyBash("cat .env <<'EOF'\nbody\nEOF").violation, 'env');
    // .env accessed by commands executed from a heredoc script still blocks.
    assert.equal(classifyBash("bash <<'EOF'\ncat .env\nEOF").violation, 'env');
    assert.equal(classifyBash("sh <<'EOF'\nsource .env.local\nEOF").violation, 'env');
    assert.equal(classifyBash("bash <<'EOF'\ncat .env.example\nEOF").violation, null);
  });

  it('does not treat << inside quotes, comments or arithmetic as a heredoc', () => {
    for (const cmd of [
      'node -e "\nconsole.log(1 << shift)\n"\ngrep -rn foo src',
      'echo "a << b"\ngrep -rn foo src',
      "echo 'a << b'\ngrep -rn foo src",
      'echo hi # comment <<EOF\ngrep -rn foo src',
      '# <<EOF\ngrep -rn foo src',
      'x=$((1 << bits))\ngrep -rn foo src',
      '((x = 1 << bits))\ngrep -rn foo src',
    ]) {
      assert.equal(classifyBash(cmd).violation, 'grep-cat', `${cmd} should be flagged`);
    }
    // A real heredoc still strips its body, and multiple heredocs close in order.
    assert.equal(
      classifyBash("cat <<A <<'B'\nbody one\nA\nbody two\nB\ngrep -rn foo src").violation,
      'grep-cat',
    );
    assert.equal(classifyBash("cat <<'A' <<'B'\ngrep -rn foo src\nA\nbody\nB").violation, null);
  });
});

describe('extractConsultedFiles', () => {
  it('extracts paths, file_path and symbol ids', () => {
    assert.deepEqual(extractConsultedFiles('get_outline', { path: 'src/a.ts' }), ['src/a.ts']);
    assert.deepEqual(extractConsultedFiles('get_symbol', { fqn: 'src/a.ts::Foo#function' }), [
      'src/a.ts',
    ]);
    assert.deepEqual(
      extractConsultedFiles('get_context_bundle', { symbol_ids: ['src/a.ts::A', 'src/b.ts::B'] }),
      ['src/a.ts', 'src/b.ts'],
    );
    assert.deepEqual(extractConsultedFiles('register_edit', { file_path: 'src/a.ts' }), [
      'src/a.ts',
    ]);
    assert.deepEqual(
      extractConsultedFiles('get_task_context', { mode: 'pack', files: ['src/a.ts', 'app.js'] }),
      ['src/a.ts', 'app.js'],
    );
    assert.deepEqual(
      extractConsultedFiles('verify_patch', {
        pack_id: 'abc',
        patch: {
          files: { 'app.js': 'x' },
          edits: [{ file: 'src/a.ts', old: 'a', new: 'b' }],
        },
      }),
      ['app.js', 'src/a.ts'],
    );
  });

  it('recurses into batch calls and resolves server-prefixed tool names', () => {
    assert.deepEqual(
      extractConsultedFiles('batch', {
        calls: [
          { tool: 'get_outline', args: { path: 'src/a.ts' } },
          { tool: 'trace_get_symbol', args: { fqn: 'src/b.ts::B#function' } },
          { tool: 'search', args: { query: 'handler' } },
        ],
      }),
      ['src/a.ts', 'src/b.ts'],
    );
    assert.deepEqual(
      extractConsultedFiles('trace_batch', {
        calls: [
          {
            tool: 'batch',
            args: { calls: [{ tool: 'get_outline', args: { path: 'src/c.ts' } }] },
          },
        ],
      }),
      ['src/c.ts'],
    );
    assert.deepEqual(extractConsultedFiles('batch', { calls: 'ignored' }), []);
  });
});

describe('extractCodeModeTraceCalls', () => {
  it('parses bracket and dot namespaces with object-literal args', () => {
    const bracket = extractCodeModeTraceCalls(
      `const r = await tools["trace"].get_outline({ path: "src/app.ts", detail_level: "full" }); return r;`,
    );
    assert.deepEqual(bracket, [
      { tool: 'get_outline', args: { path: 'src/app.ts', detail_level: 'full' } },
    ]);
    const dot = extractCodeModeTraceCalls(
      `return await tools.trace.get_symbol({ fqn: 'src/b.ts::B' })`,
    );
    assert.deepEqual(dot, [{ tool: 'get_symbol', args: { fqn: 'src/b.ts::B' } }]);
  });

  it('parses destructured aliases, single quotes, trailing commas and nested calls', () => {
    const code = `
      const { trace: t } = tools;
      const r = await t.batch({
        calls: [
          { tool: 'get_outline', args: { path: 'src/a.ts' } },
          { tool: 'find_usages', args: { path: 'src/b.ts' } },
        ],
      });
      return r;
    `;
    const calls = extractCodeModeTraceCalls(code);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].tool, 'batch');
    assert.deepEqual(calls[0].args.calls, [
      { tool: 'get_outline', args: { path: 'src/a.ts' } },
      { tool: 'find_usages', args: { path: 'src/b.ts' } },
    ]);
  });

  it('supports custom server names and ignores unrelated namespaces or tools', () => {
    assert.equal(extractCodeModeTraceCalls('tools.other.get_outline({ path: "x" })').length, 0);
    assert.equal(
      extractCodeModeTraceCalls('tools["trace"].get_outline({ path: "x" })', ['code']).length,
      0,
    );
    assert.deepEqual(
      extractCodeModeTraceCalls('const { code } = tools; return code.search({ query: "x" })', [
        'code',
      ]),
      [{ tool: 'search', args: { query: 'x' } }],
    );
    assert.equal(
      extractCodeModeTraceCalls('return tools["trace"].search({ query: "x" })', ['trace'])[0].tool,
      'search',
    );
    assert.deepEqual(extractCodeModeTraceCalls('return await tools["trace"].get_project_map()'), [
      { tool: 'get_project_map', args: {} },
    ]);
  });

  it('parses one-shot pack + verify_patch calls including Promise.allSettled', () => {
    const code = `
      const [ctx, verified] = await Promise.allSettled([
        tools["trace"].get_task_context({ task: "fix bug", mode: "pack" }),
        tools["trace"].verify_patch({
          pack_id: pack.packId,
          patch: { files: { "app.js": "x" }, edits: [{ file: "src/a.ts", old: "a", new: "b" }] },
          apply_on_pass: true,
        }),
      ]);
      return { ctx, verified };
    `;
    const calls = extractCodeModeTraceCalls(code);
    assert.equal(calls.length, 2);
    assert.deepEqual(calls[0], {
      tool: 'get_task_context',
      args: { task: 'fix bug', mode: 'pack' },
    });
    assert.deepEqual(calls[1], {
      tool: 'verify_patch',
      args: {
        patch: {
          files: { 'app.js': 'x' },
          edits: [{ file: 'src/a.ts', old: 'a', new: 'b' }],
        },
        apply_on_pass: true,
      },
    });
    // Contract v1 teaches dot syntax inside execute; parser accepts both forms.
    const dotCalls = extractCodeModeTraceCalls(`
      const [ctx, verified] = await Promise.allSettled([
        tools.trace.get_task_context({ task: "fix bug", mode: "pack" }),
        tools.trace.verify_patch({
          pack_id: "abc123",
          patch: { files: { "app.js": "x" } },
          apply_on_pass: true,
        }),
      ]);
      return { ctx, verified };
    `);
    assert.equal(dotCalls.length, 2);
    assert.equal(dotCalls[0].tool, 'get_task_context');
    assert.equal(dotCalls[1].tool, 'verify_patch');
    assert.equal(dotCalls[1].args.apply_on_pass, true);
  });

  it('parses pack + verify_patch nested inside a batch call', () => {
    const calls = extractCodeModeTraceCalls(`
      return await tools["trace"].batch({
        calls: [
          { tool: "get_task_context", args: { task: "x", mode: "pack" } },
          { tool: "verify_patch", args: { pack_id: "p", patch: { files: { "app.js": "x" } }, apply_on_pass: true } },
        ],
      });
    `);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].tool, 'batch');
    assert.deepEqual(calls[0].args.calls, [
      { tool: 'get_task_context', args: { task: 'x', mode: 'pack' } },
      {
        tool: 'verify_patch',
        args: { pack_id: 'p', patch: { files: { 'app.js': 'x' } }, apply_on_pass: true },
      },
    ]);
  });

  it('keeps parsed literal values and tolerates unresolved expressions', () => {
    const dynamic = extractCodeModeTraceCalls('return await tools["trace"].get_outline(opts)');
    assert.deepEqual(dynamic, [{ tool: 'get_outline', args: {} }]);
    const mixed = extractCodeModeTraceCalls(
      `return await tools["trace"].get_outline({ path: file, detail_level: "full", nested: { a: [1, 2, null, true] } })`,
    );
    assert.deepEqual(mixed[0].args, {
      detail_level: 'full',
      nested: { a: [1, 2, null, true] },
    });
  });

  it('terminates on unbalanced closers and regex values in object literals', () => {
    const cases: Array<[string, Record<string, unknown>]> = [
      ['tools["trace"].get_outline({ path: "src/a.ts" ) })', { path: 'src/a.ts' }],
      ['tools["trace"].get_outline({ path: "src/a.ts", ) })', { path: 'src/a.ts' }],
      ['tools["trace"].get_outline({ path: "src/a.ts", nested: /)/ })', { path: 'src/a.ts' }],
      ['tools["trace"].get_outline({ path: "src/a.ts", re: /\\]/ })', { path: 'src/a.ts' }],
      ['tools["trace"].get_outline({ path: "src/a.ts" ] })', { path: 'src/a.ts' }],
      ['tools["trace"].get_outline({ path: "src/a.ts", ...rest ) })', { path: 'src/a.ts' }],
      ['tools["trace"].get_outline({ path: "src/a.ts", arr: [1, 2) })', {}],
    ];
    for (const [code, args] of cases) {
      const calls = extractCodeModeTraceCalls(code);
      assert.equal(calls.length, 1);
      assert.equal(calls[0].tool, 'get_outline');
      assert.deepEqual(calls[0].args, args);
    }
  });
});

describe('extractPromptText', () => {
  it('joins text parts and ignores non-text parts', () => {
    const text = extractPromptText([
      { type: 'text', text: 'who calls parseConfig' },
      { type: 'file', url: 'file:///x' },
      { type: 'text', text: 'and get_change_impact' },
    ]);
    assert.equal(text, 'who calls parseConfig\nand get_change_impact');
    assert.equal(extractPromptText('plain'), 'plain');
    assert.equal(extractPromptText(null), '');
  });
});

describe('writesSourceViaShell', () => {
  it('flags redirections into source files and ignores docs/tmp', () => {
    assert.equal(writesSourceViaShell("cat > src/app.ts <<'EOF'\nx\nEOF"), true);
    assert.equal(writesSourceViaShell('echo "x" > index.html'), true);
    assert.equal(writesSourceViaShell('echo "x" >> style.css'), true);
    assert.equal(writesSourceViaShell('echo "x" > /tmp/out.js'), false);
    assert.equal(writesSourceViaShell('git status > /tmp/status.txt'), false);
    assert.equal(writesSourceViaShell('echo hi > notes.md'), false);
    assert.equal(classifyBash("cat > src/app.ts <<'EOF'\nx\nEOF").violation, 'shell-write');
  });
});

describe('isCodeWritePath', () => {
  it('gates source and web files but not docs/config', () => {
    for (const file of ['src/app.ts', 'index.html', 'style.css', 'src/app.tsx', 'main.py']) {
      assert.equal(isCodeWritePath(file), true, file);
    }
    for (const file of ['README.md', 'package.json', 'config.yaml', '.env', 'notes.txt']) {
      assert.equal(isCodeWritePath(file), false, file);
    }
  });
});

describe('isExploratoryShell', () => {
  it('flags shell reads/searches of source and source dirs', () => {
    for (const cmd of [
      'cat src/app.ts',
      'head -50 src/app.ts',
      'grep -rn foo src/',
      'rg "handler" src',
      'sed -n 1,20p src/app.ts',
      'ls src',
      'find src -name "*.ts"',
      'git show HEAD:src/app.ts',
      'git diff src/app.ts',
      'git log -p src/app.ts',
      'git ls-files',
      "cat > src/app.ts <<'EOF'\nconst x = 1;\nEOF",
    ]) {
      assert.equal(isExploratoryShell(cmd), true, cmd);
    }
  });

  it('leaves builds, git status, root listings and non-code reads alone', () => {
    for (const cmd of [
      'npm test',
      'node --check app.js',
      'git status',
      'ls -la',
      'cat README.md',
      'cat package.json',
      'git log --oneline -5',
      'ls src/app.ts',
    ]) {
      assert.equal(isExploratoryShell(cmd), false, cmd);
    }
  });

  it('ignores build-like ancestor segments of the workspace root', () => {
    const root = '/Users/me/build/app';
    assert.equal(isExploratoryShell(`cat ${root}/src/main.ts`, root), true);
    assert.equal(classifyBash(`cat ${root}/src/main.ts`, root).violation, 'grep-cat');
    assert.equal(classifyBash(`ls ${root}/src`, root).violation, 'ls-find');
    assert.equal(classifyBash(`grep -rn foo ${root}/src`, root).violation, 'grep-cat');
    assert.equal(writesSourceViaShell(`echo x > ${root}/src/main.ts`, root), true);
    assert.equal(classifyBash(`echo x > ${root}/src/main.ts`, root).violation, 'shell-write');
    // Directories inside the repo are still excluded.
    assert.equal(isExploratoryShell(`cat ${root}/dist/out.js`, root), false);
    assert.equal(classifyBash(`cat ${root}/dist/out.js`, root).violation, null);
    assert.equal(writesSourceViaShell(`echo x > ${root}/dist/out.js`, root), false);
    assert.equal(writesSourceViaShell(`echo x > ${root}/node_modules/x/a.js`, root), false);
  });

  it('allows safe runner output piped through read filters', () => {
    for (const cmd of [
      'npx vitest run src/app.test.ts 2>&1 | tail -30',
      'npm test 2>&1 | tail -20',
      'pnpm vitest run src/a.test.ts | head -40',
      'node script.js | grep foo',
    ]) {
      assert.equal(isExploratoryShell(cmd), false, `${cmd} (isExploratoryShell)`);
      assert.equal(classifyBash(cmd).violation, null, `${cmd} (classifyBash)`);
    }
    // Reads of source piped to filters are still exploration.
    assert.equal(isExploratoryShell('cat src/app.ts | head -20'), true);
    assert.equal(classifyBash('cat src/app.ts | head -20').violation, 'grep-cat');
    // A read chained after a safe runner is still exploration.
    assert.equal(isExploratoryShell('npm test && cat src/app.ts'), true);
    assert.equal(classifyBash('npm test && cat src/app.ts').violation, 'grep-cat');
  });

  it('recognises framework source directories outside src/app', () => {
    for (const cmd of ['ls routes', 'ls database', 'ls templates', 'grep -rn foo config']) {
      assert.equal(isExploratoryShell(cmd), true, `${cmd} (isExploratoryShell)`);
    }
    assert.equal(classifyBash('ls routes').violation, 'ls-find');
    assert.equal(classifyBash('grep -rn foo templates').violation, 'grep-cat');
    // Non-code paths and excluded trees stay allowed.
    assert.equal(isExploratoryShell('cat config.json'), false);
    assert.equal(isExploratoryShell('ls node_modules'), false);
  });
});

describe('looksLikeEditTask', () => {
  it('detects edit requests (EN + RU) and keeps comprehension questions as answers', () => {
    for (const prompt of [
      'add a helper to TicketController',
      'fix the DiscountHelper clamp bug',
      'update the ticket access gate and add a test',
      'исправь баг в DiscountHelper',
      'добавь константу AVITO в EventTicket',
      'refactor the controller',
      // Common edit verbs beyond the original list.
      'Replace the timeout in Config with 30',
      'Make the handler return 404',
      'Set the timeout to 30',
      'Ensure the response includes the status',
      'Move the helper into src/utils.ts',
      'Return 404 when the ticket is missing',
      'Allow admins to read contacts',
      'Enable the clockwork flag',
      'Disable the legacy route',
      'Extract the validation into a helper',
      'Handle the empty payload',
      'Drop the unused column',
      'Register the new source',
      'убери лишнюю проверку',
      'сделай обработчик возвращающим 404',
      'переделай гейт доступа',
      'вынеси логику в трейт',
    ]) {
      assert.equal(looksLikeEditTask(prompt), true, prompt);
    }
    for (const prompt of [
      'explain how the ticket access gate works',
      'why does DiscountHelper clamp values?',
      'ничего не меняй, объясни работу гейта',
      'explain the gate, do not modify any files',
      'only explain how access_source is computed',
      // Word boundaries: substrings inside ordinary nouns must not match.
      'explain how the address validation works',
      'what does the prefix flag do',
      'where is the DiscountHelper fixture defined',
      'which class extends the base model',
      'how are created_at and updated_at set',
      'which payment providers are supported',
      'где настройки подключения',
      'где реализация метода',
      // Bare English verbs are not enough without imperative context.
      'Which languages does trace-mcp support?',
      'How does the patch verification work?',
      'Where is the update pipeline defined?',
      'What does create() do?',
      'How does the app extend plugins?',
      'Why does DiscountHelper clamp values?',
      'Where does add get called?',
      'Is add() called before update()?',
      'How do I add a new source?',
      'Note: how does the update pipeline work?',
      'Why does it also update the cache?',
      'Why did we just delete the row?',
      'Where do we then fix the clamp?',
      'How do they now change the gate?',
      // Russian how-to infinitives are questions too.
      'как настроить подключение?',
      'как создать миграцию?',
      'как добавить новую роль?',
      'как расширить гейт?',
      'как сделать миграцию?',
      'как убрать лишнюю проверку?',
      // Expanded verb list still needs imperative context.
      'How does the handler return 404?',
      'Why does it allow access?',
      'What does make do?',
      'Where is the set defined?',
      'How do you ensure the token stays valid?',
      'Why did we drop the table?',
      'How does the system handle retries?',
      'What does register do?',
    ]) {
      assert.equal(looksLikeEditTask(prompt), false, prompt);
    }
  });

  it('still detects edit requests with imperative cues and task-spec prefixes', () => {
    for (const prompt of [
      'Please add a helper to TicketController',
      'Can you update the ticket access gate?',
      'I need you to implement the admin branch',
      'We should rename the constant',
      'also add a feature test for the admin role',
      '- fix the clamp in DiscountHelper',
      '1. update the gate and add a test',
      'DiscountHelper::calculateDiscountedPrice: clamp 0-100%, price >= 0',
      'Target: extend the access gate with role=admin',
      'How do I... update the gate to allow admins',
      // Header plus multi-line bullet/numbered list.
      'Task:\n- add a helper to TicketController\n- update the tests',
      'Steps:\n1. add a route\n2. fix the handler',
      'Task:\n  - also add a feature test\n  - then update the docs',
      'Also add a helper to the gate',
      'Then fix the handler in TicketController',
      'Just update the clamp in DiscountHelper',
      'Task:\nadd a helper to TicketController',
      // Request marker followed by a connector.
      'Please also add a helper to the gate',
      'Can you also update the access gate?',
      'Could you just fix the clamp?',
      'We should also add a test',
      'I need you to also update the docs',
      'Please, also add a helper',
    ]) {
      assert.equal(looksLikeEditTask(prompt), true, prompt);
    }
  });

  it('lets an explicit no-change instruction override edit verbs', () => {
    assert.equal(looksLikeEditTask('add a note, do not change code'), false);
    assert.equal(looksLikeEditTask('no code changes, just explain the fix'), false);
    assert.equal(looksLikeEditTask('ничего не меняй, только объясни, как исправить'), false);
  });
});
