/**
 * Codex CLI installer: execpolicy rules backstop, guard-mode=strict seed,
 * AGENTS.md routing block, and hook trust seeding from `codex app-server`
 * `hooks/list`. Every test runs against temp dirs only — never ~/.codex.
 */
import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  CODEX_AGENTS_BLOCK,
  CODEX_RULES_TEMPLATE,
  ensureCodexGuardStrict,
  fetchCodexHooks,
  installCodexAgentsMd,
  installCodexRules,
  installCodexSetup,
  isTraceMcpHook,
  parseCodexHooksList,
  renderCodexHookTrustToml,
  seedCodexHookTrust,
  upsertCodexHookTrust,
} from '../../src/init/codex.js';

const REPO_ROOT = path.resolve(__dirname, '../..');

let tmp: string;
let codexHome: string;
let projectRoot: string;

beforeEach(() => {
  tmp = mkdtempSync(path.join(tmpdir(), 'trace-mcp-codex-init-'));
  codexHome = path.join(tmp, 'codex-home');
  projectRoot = path.join(tmp, 'project');
  mkdirSync(codexHome, { recursive: true });
  mkdirSync(projectRoot, { recursive: true });
});

afterEach(() => {
  rmSync(tmp, { recursive: true, force: true });
});

describe('templates stay in sync with the shipped plugin', () => {
  it('CODEX_RULES_TEMPLATE is byte-identical to .codex-plugin/rules/trace-mcp.rules', () => {
    const shipped = readFileSync(
      path.join(REPO_ROOT, '.codex-plugin/rules/trace-mcp.rules'),
      'utf8',
    );
    expect(CODEX_RULES_TEMPLATE).toBe(shipped);
  });

  it('CODEX_AGENTS_BLOCK matches the fenced block in .codex-plugin/AGENTS.md', () => {
    const md = readFileSync(path.join(REPO_ROOT, '.codex-plugin/AGENTS.md'), 'utf8');
    const match = md.match(/```md\n([\s\S]*?)\n```/);
    expect(match).not.toBeNull();
    expect(match![1]).toBe(CODEX_AGENTS_BLOCK);
  });
});

describe('ablation A2: Codex guidance is routing-core only', () => {
  // Calls the benchmark found dead every run: NO_GATES_CONFIGURED quality
  // gates, empty/error test lookups, scanning noise and post-edit bookkeeping.
  const DEAD_POST_EDIT_TOOLS =
    /\b(scan_security|check_quality_gates|get_tests_for|register_edit|check_duplication)\b/;

  it('keeps the routing core and A1 preset numbers, without the dead post-edit checklist', () => {
    for (const token of [
      'get_project_map({ summary_only: true })',
      'get_task_context',
      'get_outline',
      'get_symbol',
      'batch',
      'find_usages',
      'get_call_graph',
      'get_change_impact',
      '11 tools',
      '~2.3K tokens',
      'minimal',
    ]) {
      expect(CODEX_AGENTS_BLOCK, token).toContain(token);
    }
    expect(CODEX_AGENTS_BLOCK).not.toMatch(DEAD_POST_EDIT_TOOLS);
  });

  it('main trace-mcp skill is an optional short reference with valid frontmatter', () => {
    const md = readFileSync(
      path.join(REPO_ROOT, '.codex-plugin/skills/trace-mcp/SKILL.md'),
      'utf8',
    );
    expect(md).toMatch(/^---\nname: trace-mcp\ndescription: .+\n---\n/);
    expect(md).toMatch(/optional/i);
    expect(md).toMatch(/do not (spend a tool call reading|read this file)/i);
    expect(Buffer.byteLength(md)).toBeLessThan(2_000);
    expect(md).not.toMatch(DEAD_POST_EDIT_TOOLS);
  });

  it('SessionStart context stays compact and carries the routing core', () => {
    const out = execFileSync(
      'bash',
      [path.join(REPO_ROOT, '.codex-plugin/hooks/trace-mcp-session-start.sh')],
      {
        input:
          '{"session_id":"a2-test","hook_event_name":"SessionStart","cwd":"/tmp","source":"startup"}',
        encoding: 'utf8',
        env: { ...process.env, TRACE_MCP_SESSION_START_OFF: '0' },
      },
    );
    const ctx = JSON.parse(out).hookSpecificOutput.additionalContext as string;
    expect(ctx.trim().split(/\s+/).length).toBeLessThanOrEqual(250);
    for (const token of [
      'get_project_map',
      'get_task_context',
      'get_outline',
      'get_symbol',
      'batch',
      'find_usages',
      'get_call_graph',
      'get_change_impact',
      '11 tools',
      '~2.3K tokens',
      'minimal',
    ]) {
      expect(ctx, token).toContain(token);
    }
    expect(ctx).not.toMatch(DEAD_POST_EDIT_TOOLS);
  });

  it('docs/clients/codex.md mirrors the trimmed guidance', () => {
    const doc = readFileSync(path.join(REPO_ROOT, 'docs/clients/codex.md'), 'utf8');
    expect(doc).not.toContain('After changes:');
    expect(doc).not.toContain('after a native non-code edit, call');
    expect(doc).not.toContain('points to skills instead of duplicating');
    expect(doc).toContain('11 tools, ~2.3K tokens');
    expect(doc).toContain('244 tokens');
  });
});

describe('installCodexRules', () => {
  it('creates $CODEX_HOME/rules/trace-mcp.rules and is idempotent', () => {
    const target = path.join(codexHome, 'rules', 'trace-mcp.rules');
    const first = installCodexRules({ codexHome });
    expect(first.action).toBe('created');
    expect(first.target).toBe(target);
    expect(readFileSync(target, 'utf8')).toContain('decision="forbidden"');

    const second = installCodexRules({ codexHome });
    expect(second.action).toBe('already_configured');
  });

  it('updates a drifted rules file', () => {
    mkdirSync(path.join(codexHome, 'rules'), { recursive: true });
    writeFileSync(path.join(codexHome, 'rules', 'trace-mcp.rules'), '# outdated\n');
    const res = installCodexRules({ codexHome });
    expect(res.action).toBe('updated');
    expect(readFileSync(path.join(codexHome, 'rules', 'trace-mcp.rules'), 'utf8')).toBe(
      CODEX_RULES_TEMPLATE,
    );
  });

  it('dryRun reports without writing', () => {
    const res = installCodexRules({ codexHome, dryRun: true });
    expect(res.action).toBe('skipped');
    expect(res.detail).toContain('Would create');
    expect(() => readFileSync(path.join(codexHome, 'rules', 'trace-mcp.rules'))).toThrow();
  });
});

describe('installCodexAgentsMd', () => {
  it('creates AGENTS.md with the codex block', () => {
    const res = installCodexAgentsMd(projectRoot);
    expect(res.action).toBe('created');
    const content = readFileSync(path.join(projectRoot, 'AGENTS.md'), 'utf8');
    expect(content).toContain('trace-mcp routing (Codex, enforced)');
    expect(content).toContain('verify_patch');
  });

  it('replaces the generic trace block (shared markers) with the Codex block', () => {
    writeFileSync(
      path.join(projectRoot, 'AGENTS.md'),
      '# Repo notes\n\n<!-- trace:start -->\n## trace Tool Routing\nold generic block\n<!-- trace:end -->\n',
    );
    const res = installCodexAgentsMd(projectRoot);
    expect(res.action).toBe('updated');
    const content = readFileSync(path.join(projectRoot, 'AGENTS.md'), 'utf8');
    expect(content).toContain('# Repo notes');
    expect(content).toContain('## trace-mcp routing (Codex, enforced)');
    expect(content).not.toContain('old generic block');
  });
});

describe('ensureCodexGuardStrict', () => {
  it('writes strict when no guard-mode exists', () => {
    const res = ensureCodexGuardStrict(projectRoot);
    expect(res.action).toBe('created');
    expect(readFileSync(path.join(projectRoot, '.trace-mcp', 'guard-mode'), 'utf8').trim()).toBe(
      'strict',
    );
  });

  it('respects an existing coach choice', () => {
    mkdirSync(path.join(projectRoot, '.trace-mcp'), { recursive: true });
    writeFileSync(path.join(projectRoot, '.trace-mcp', 'guard-mode'), 'coach\n');
    const res = ensureCodexGuardStrict(projectRoot);
    expect(res.action).toBe('skipped');
    expect(readFileSync(path.join(projectRoot, '.trace-mcp', 'guard-mode'), 'utf8')).toBe(
      'coach\n',
    );
  });

  it('reports already_configured for strict', () => {
    ensureCodexGuardStrict(projectRoot);
    expect(ensureCodexGuardStrict(projectRoot).action).toBe('already_configured');
  });
});

const HOOKS_LIST_RESULT = {
  jsonrpc: '2.0',
  id: 2,
  result: {
    data: [
      {
        hooks: [
          {
            key: '/plugins/trace-mcp/3.48.1/hooks/trace-mcp-guard.sh:pre_tool_use:0:0',
            currentHash: 'sha256:aaa111',
            eventName: 'pre_tool_use',
            matcher: null,
            source: 'plugin',
            sourcePath: '/plugins/trace-mcp/3.48.1/hooks/trace-mcp-guard.sh',
            pluginId: 'trace-mcp@trace-mcp',
            command: 'bash "${PLUGIN_ROOT}/hooks/trace-mcp-guard.sh"',
          },
          {
            key: '/plugins/trace-mcp/3.48.1/hooks/trace-mcp-post-tool.sh:post_tool_use:0:0',
            currentHash: 'sha256:bbb222',
            eventName: 'post_tool_use',
            source: 'plugin',
            sourcePath: '/plugins/trace-mcp/3.48.1/hooks/trace-mcp-post-tool.sh',
            pluginId: 'trace-mcp@trace-mcp',
          },
        ],
      },
      {
        hooks: [
          {
            key: '/home/u/.codex/hooks/lint.sh:pre_tool_use:0:0',
            currentHash: 'sha256:ccc333',
            eventName: 'pre_tool_use',
            source: 'user',
            sourcePath: '/home/u/.codex/hooks/lint.sh',
            command: 'bash lint.sh',
          },
        ],
      },
    ],
  },
};

describe('hooks/list parsing and trust seeding', () => {
  it('parses NDJSON with noisy log lines', () => {
    const out = [
      '2026-12-26 WARN something on stderr-ish',
      JSON.stringify({ jsonrpc: '2.0', method: 'account/rateLimits/updated', params: {} }),
      JSON.stringify(HOOKS_LIST_RESULT),
      '',
    ].join('\n');
    const hooks = parseCodexHooksList(out);
    expect(hooks).toHaveLength(3);
    expect(hooks[0]).toMatchObject({
      key: '/plugins/trace-mcp/3.48.1/hooks/trace-mcp-guard.sh:pre_tool_use:0:0',
      currentHash: 'sha256:aaa111',
      eventName: 'pre_tool_use',
      pluginId: 'trace-mcp@trace-mcp',
    });
    expect(hooks.map(isTraceMcpHook)).toEqual([true, true, false]);
  });

  it('renders [hooks.state."<key>"] tables and normalises a bare hash', () => {
    const toml = renderCodexHookTrustToml([
      { key: '/a/hook.sh:pre_tool_use:0:0', currentHash: 'deadbeef' },
      { key: '/b/"quoted".sh:session_start:0:0', currentHash: 'sha256:cafe' },
    ]);
    expect(toml).toContain(
      '[hooks.state."/a/hook.sh:pre_tool_use:0:0"]\ntrusted_hash = "sha256:deadbeef"',
    );
    expect(toml).toContain(
      '[hooks.state."/b/\\"quoted\\".sh:session_start:0:0"]\ntrusted_hash = "sha256:cafe"',
    );
  });

  it('uses only the first component of a composite currentHash (Codex 0.179)', () => {
    // 0.179 hooks/list returns "sha256:<content>/sha256:<hooks.json>"; storing
    // the composite makes Codex report trustStatus "modified", the first
    // component alone makes it "trusted".
    const toml = renderCodexHookTrustToml([
      {
        key: 'trace-mcp@trace-mcp:hooks/hooks.json:pre_tool_use:0:0',
        currentHash: 'sha256:aaaa1111/sha256:bbbb2222',
      },
    ]);
    expect(toml).toBe(
      '[hooks.state."trace-mcp@trace-mcp:hooks/hooks.json:pre_tool_use:0:0"]\ntrusted_hash = "sha256:aaaa1111"',
    );
  });

  it('upsert seeds trust, replaces stale trace-mcp entries, keeps user config', () => {
    const configPath = path.join(codexHome, 'config.toml');
    writeFileSync(
      configPath,
      [
        'model = "gpt-5"',
        '',
        '[hooks.state."/old/cache/trace-mcp/hooks/trace-mcp-guard.sh:pre_tool_use:0:0"]',
        'trusted_hash = "sha256:stale"',
        '',
        '[hooks.state."/home/u/.codex/hooks/lint.sh:pre_tool_use:0:0"]',
        'trusted_hash = "sha256:ccc333"',
        '',
      ].join('\n'),
    );
    const hooks = parseCodexHooksList(JSON.stringify(HOOKS_LIST_RESULT)).filter(isTraceMcpHook);
    const res = upsertCodexHookTrust(configPath, hooks);
    expect(res.action).toBe('updated');
    const after = readFileSync(configPath, 'utf8');
    expect(after).toContain('model = "gpt-5"');
    expect(after).not.toContain('sha256:stale');
    expect(after).toContain('[hooks.state."/home/u/.codex/hooks/lint.sh:pre_tool_use:0:0"]');
    expect(after).toContain('trusted_hash = "sha256:ccc333"');
    expect(after).toContain(
      '[hooks.state."/plugins/trace-mcp/3.48.1/hooks/trace-mcp-guard.sh:pre_tool_use:0:0"]',
    );
    expect(after).toContain('trusted_hash = "sha256:aaa111"');
    expect(after).toContain('trusted_hash = "sha256:bbb222"');

    // Second run is a no-op.
    expect(upsertCodexHookTrust(configPath, hooks).action).toBe('already_configured');
  });

  it('removes stale trace-mcp tables with their whole body (no orphaned keys)', () => {
    const configPath = path.join(codexHome, 'config.toml');
    writeFileSync(
      configPath,
      [
        'model = "gpt-5"',
        '',
        '[hooks.state."/old/cache/trace-mcp/hooks/trace-mcp-guard.sh:pre_tool_use:0:0"]',
        'trusted_hash = "sha256:stale"',
        'enabled = true',
        '',
        '[hooks.state."/old/cache/trace-mcp/hooks/gone.sh:session_end:0:0"]',
        'trusted_hash = "sha256:gone"',
        '',
        '[hooks.state."/home/u/.codex/hooks/lint.sh:pre_tool_use:0:0"]',
        'trusted_hash = "sha256:ccc333"',
        'enabled = true',
        '',
      ].join('\n'),
    );
    const hooks = parseCodexHooksList(JSON.stringify(HOOKS_LIST_RESULT)).filter(isTraceMcpHook);
    expect(upsertCodexHookTrust(configPath, hooks).action).toBe('updated');
    const after = readFileSync(configPath, 'utf8');
    expect(after).not.toContain('sha256:stale');
    expect(after).not.toContain('sha256:gone');
    // The orphaned body field of the removed trace-mcp table is gone too.
    expect(after.match(/enabled = true/g)).toHaveLength(1);
    // The user's own multi-key table is preserved intact.
    expect(after).toContain(
      '[hooks.state."/home/u/.codex/hooks/lint.sh:pre_tool_use:0:0"]\ntrusted_hash = "sha256:ccc333"\nenabled = true',
    );
    expect(after).toContain('trusted_hash = "sha256:aaa111"');
  });

  it('creates config.toml when none exists', () => {
    const configPath = path.join(codexHome, 'config.toml');
    const hooks = parseCodexHooksList(JSON.stringify(HOOKS_LIST_RESULT)).filter(isTraceMcpHook);
    const res = upsertCodexHookTrust(configPath, hooks);
    expect(res.action).toBe('created');
    expect(readFileSync(configPath, 'utf8')).toContain('trusted_hash = "sha256:aaa111"');
  });

  it('skips when there are no trace-mcp hooks to trust', () => {
    const configPath = path.join(codexHome, 'config.toml');
    expect(upsertCodexHookTrust(configPath, []).action).toBe('skipped');
  });
});

/** Write a fake `codex` executable that speaks the app-server hooks/list flow. */
function writeFakeCodex(dir: string, mode: 'ok' | 'empty' | 'garbage' = 'ok'): string {
  const bin = path.join(dir, 'fake-codex.mjs');
  const body =
    mode === 'ok'
      ? `#!/usr/bin/env node
let buf = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (c) => {
  buf += c;
  let i;
  while ((i = buf.indexOf('\\n')) !== -1) {
    const line = buf.slice(0, i).trim();
    buf = buf.slice(i + 1);
    if (!line) continue;
    const msg = JSON.parse(line);
    if (msg.id === 1) {
      console.log(JSON.stringify({ jsonrpc: '2.0', id: 1, result: { userAgent: 'fake' } }));
    } else if (msg.id === 2) {
      console.log(JSON.stringify(${JSON.stringify(HOOKS_LIST_RESULT)}));
    }
  }
});
`
      : mode === 'empty'
        ? `#!/usr/bin/env node
process.stdin.resume();
process.stdin.on('data', () => {
  setTimeout(() => process.exit(0), 10);
});
`
        : `#!/usr/bin/env node
console.log('not json at all');
process.exit(1);
`;
  writeFileSync(bin, body);
  chmodSync(bin, 0o755);
  return bin;
}

describe('fetchCodexHooks / seedCodexHookTrust', () => {
  it('queries codex app-server and seeds trusted_hash from hooks/list', async () => {
    const bin = writeFakeCodex(tmp, 'ok');
    const configPath = path.join(codexHome, 'config.toml');
    const res = await seedCodexHookTrust({ codexHome, codexBin: bin, timeoutMs: 5000 });
    expect(res.action).toBe('created');
    const config = readFileSync(configPath, 'utf8');
    expect(config).toContain('trusted_hash = "sha256:aaa111"');
    expect(config).not.toContain('sha256:ccc333'); // unrelated user hook not trusted by us
  });

  it('returns [] (no throw) when codex emits nothing', async () => {
    const bin = writeFakeCodex(tmp, 'empty');
    const hooks = await fetchCodexHooks({ codexHome, codexBin: bin, timeoutMs: 250 });
    expect(hooks).toEqual([]);
    const res = await seedCodexHookTrust({ codexHome, codexBin: bin, timeoutMs: 250 });
    expect(res.action).toBe('skipped');
    expect(res.detail).toContain('no trace-mcp hooks');
  });

  it('returns [] (no throw) for a broken codex binary', async () => {
    const bin = writeFakeCodex(tmp, 'garbage');
    expect(await fetchCodexHooks({ codexHome, codexBin: bin, timeoutMs: 1000 })).toEqual([]);
    expect(
      await fetchCodexHooks({
        codexHome,
        codexBin: path.join(tmp, 'missing-codex'),
        timeoutMs: 250,
      }),
    ).toEqual([]);
  });
});

describe('installCodexSetup', () => {
  it('runs rules + guard-mode + hook trust + AGENTS.md together', async () => {
    const bin = writeFakeCodex(tmp, 'ok');
    const steps = await installCodexSetup(projectRoot, {
      codexHome,
      codexBin: bin,
      timeoutMs: 5000,
    });
    const targets = steps.map((s) => path.basename(s.target));
    expect(targets).toEqual(['AGENTS.md', 'trace-mcp.rules', 'guard-mode', 'config.toml']);
    expect(steps.every((s) => s.action !== 'skipped')).toBe(true);
    expect(readFileSync(path.join(codexHome, 'config.toml'), 'utf8')).toContain('sha256:aaa111');
    expect(readFileSync(path.join(projectRoot, '.trace-mcp', 'guard-mode'), 'utf8').trim()).toBe(
      'strict',
    );
  });

  it('installHooks:false writes only the AGENTS.md block', async () => {
    const steps = await installCodexSetup(projectRoot, { codexHome, installHooks: false });
    expect(steps).toHaveLength(1);
    expect(path.basename(steps[0].target)).toBe('AGENTS.md');
    expect(() => readFileSync(path.join(codexHome, 'rules', 'trace-mcp.rules'))).toThrow();
  });

  it('dryRun writes nothing', async () => {
    const steps = await installCodexSetup(projectRoot, { codexHome, dryRun: true });
    expect(steps.every((s) => s.action === 'skipped')).toBe(true);
    expect(() => readFileSync(path.join(codexHome, 'rules', 'trace-mcp.rules'))).toThrow();
    expect(() => readFileSync(path.join(projectRoot, 'AGENTS.md'))).toThrow();
  });
});
