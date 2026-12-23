import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

// trace-mcp-guard.sh v0.21 robustness: degrade silently on unusable input,
// emit valid JSON for arbitrary tool input, and narrow the routing rules
// (non-code Grep paths, .mts/.cts, token-based .env detection, Agent verb
// allowlist). These run the real hook in a stripped, hermetic environment so
// the host's CLI install, HOME or TMPDIR cannot influence the result.

const HOOK = path.resolve('hooks/trace-mcp-guard.sh');
const SAFE_PATH = '/usr/bin:/bin:/usr/sbin:/sbin';
const TMP_BASE = fs.realpathSync(os.tmpdir());

interface Decision {
  raw: string;
  json: { hookSpecificOutput?: Record<string, string> } | null;
  allowed: boolean;
  reason?: string;
  context?: string;
}

describe.skipIf(process.platform === 'win32')('trace-mcp-guard.sh robustness (v0.21)', () => {
  let tmpRoot: string;
  let tmpHome: string;
  let dataDir: string;
  let projectDir: string;
  let sessionId: string;

  function baseEnv(extra: Record<string, string> = {}): Record<string, string> {
    return {
      PATH: SAFE_PATH,
      HOME: tmpHome,
      TMPDIR: path.join(tmpRoot, 'tmp'),
      TRACE_MCP_DATA_DIR: dataDir,
      TRACE_MCP_GUARD_NAV_MIN: '1',
      ...extra,
    };
  }

  function runRaw(toolName: string, toolInput: Record<string, unknown>): Decision {
    const payload = JSON.stringify({
      tool_name: toolName,
      session_id: sessionId,
      tool_input: toolInput,
    });
    const r = spawnSync('/bin/bash', [HOOK], {
      input: payload,
      cwd: projectDir,
      env: baseEnv({ CLAUDE_TOOL_NAME: toolName }),
      encoding: 'utf-8',
      timeout: 30_000,
    });
    if (r.status !== 0) {
      throw new Error(`guard exited ${r.status}\nstdout: ${r.stdout}\nstderr: ${r.stderr}`);
    }
    const raw = (r.stdout ?? '').trim();
    if (raw.length === 0) return { raw, json: null, allowed: true };
    const json = JSON.parse(raw) as Decision['json'];
    const out = json?.hookSpecificOutput ?? {};
    return {
      raw,
      json,
      allowed: out.permissionDecision !== 'deny',
      reason: out.permissionDecisionReason,
      context: out.additionalContext,
    };
  }

  beforeEach(() => {
    tmpRoot = fs.mkdtempSync(path.join(TMP_BASE, 'trace-mcp-guard-robust-'));
    tmpHome = path.join(tmpRoot, 'home');
    dataDir = path.join(tmpRoot, 'data');
    projectDir = path.join(tmpRoot, 'proj');
    const statusDir = path.join(dataDir, 'status');
    fs.mkdirSync(tmpHome, { recursive: true });
    fs.mkdirSync(path.join(tmpRoot, 'tmp'), { recursive: true });
    fs.mkdirSync(statusDir, { recursive: true });
    fs.mkdirSync(projectDir, { recursive: true });
    sessionId = `robust-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;

    // A live server heartbeat for this project (strict mode stays active).
    const real = fs.realpathSync(projectDir);
    const hash = crypto.createHash('sha256').update(real).digest('hex').slice(0, 12);
    fs.writeFileSync(path.join(statusDir, `trace-mcp-alive-${hash}`), String(Date.now()));
  });

  afterEach(() => {
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  });

  it('exits silently when jq is unavailable instead of emitting shell errors', () => {
    const emptyBin = path.join(tmpRoot, 'empty-bin');
    fs.mkdirSync(emptyBin);
    const r = spawnSync('/bin/bash', [HOOK], {
      input: JSON.stringify({
        tool_name: 'Read',
        session_id: sessionId,
        tool_input: { file_path: path.join(projectDir, 'src', 'a.ts') },
      }),
      cwd: projectDir,
      env: { PATH: emptyBin, HOME: tmpHome, TRACE_MCP_DATA_DIR: dataDir },
      encoding: 'utf-8',
      timeout: 30_000,
    });
    expect(r.status).toBe(0);
    expect(r.stdout).toBe('');
    expect(r.stderr).toBe('');
  });

  it('exits silently on malformed stdin JSON', () => {
    const r = spawnSync('/bin/bash', [HOOK], {
      input: '{"tool_name": "Read", "tool_input": {',
      cwd: projectDir,
      env: baseEnv(),
      encoding: 'utf-8',
      timeout: 30_000,
    });
    expect(r.status).toBe(0);
    expect(r.stdout).toBe('');
    expect(r.stderr).toBe('');
  });

  it('exits silently when tool_name is missing or the tool is not guarded', () => {
    for (const payload of [
      JSON.stringify({ session_id: sessionId, tool_input: { file_path: '/x.ts' } }),
      JSON.stringify({ tool_name: 'WebFetch', tool_input: { url: 'https://example.com' } }),
    ]) {
      const r = spawnSync('/bin/bash', [HOOK], {
        input: payload,
        cwd: projectDir,
        env: baseEnv(),
        encoding: 'utf-8',
        timeout: 30_000,
      });
      expect(r.status).toBe(0);
      expect(r.stdout).toBe('');
    }
  });

  it('emits valid JSON when a Grep pattern contains quotes, backslashes and newlines', () => {
    const pattern = 'foo"bar \\d\nbaz';
    const decision = runRaw('Grep', { pattern });
    expect(decision.allowed).toBe(false);
    expect(decision.json).not.toBeNull();
    expect(decision.json?.hookSpecificOutput?.permissionDecision).toBe('deny');
    expect(decision.context).toContain('foo"bar \\d\nbaz');
  });

  it('emits valid JSON when a Read path contains a double quote', () => {
    const file = path.join(projectDir, 'weird "name".ts');
    fs.writeFileSync(file, 'export const x = 1;\n');
    const decision = runRaw('Read', { file_path: file });
    expect(decision.allowed).toBe(false);
    expect(decision.json).not.toBeNull();
    expect(decision.context).toContain('get_outline');
  });

  it('treats .mts and .cts as code, and non-code extensions as allowed', () => {
    for (const name of ['a.mts', 'b.cts']) {
      const file = path.join(projectDir, name);
      fs.writeFileSync(file, 'export const x = 1;\n');
      expect(runRaw('Read', { file_path: file }).allowed, name).toBe(false);
    }
    const mdx = path.join(projectDir, 'notes.mdx');
    fs.writeFileSync(mdx, '# notes\n');
    expect(runRaw('Read', { file_path: mdx }).allowed).toBe(true);
  });

  it('allows Grep narrowed to a non-code path, an excluded dir or out-of-repo', () => {
    const readme = path.join(projectDir, 'README.md');
    fs.writeFileSync(readme, '# readme\n');
    expect(runRaw('Grep', { pattern: 'hello', path: readme }).raw).toBe('');
    expect(
      runRaw('Grep', { pattern: 'hello', path: path.join(projectDir, 'dist', 'x.ts') }).raw,
    ).toBe('');
    expect(runRaw('Grep', { pattern: 'hello', path: '/etc/hosts' }).raw).toBe('');
    expect(runRaw('Grep', { pattern: 'hello', glob: '**/*.md' }).raw).toBe('');
    expect(runRaw('Grep', { pattern: 'hello', type: 'md' }).raw).toBe('');
  });

  it('blocks .env shell access even when a template file trails the command', () => {
    for (const command of [
      'cat .env .env.example',
      'diff .env.example .env',
      'cat .env | grep SECRET',
      'LC_ALL=C cat .env',
      'cat .envrc',
    ]) {
      const decision = runRaw('Bash', { command });
      if (command === 'cat .envrc') {
        expect(decision.allowed, command).toBe(true);
      } else {
        expect(decision.allowed, command).toBe(false);
      }
    }
  });

  it('allows Agent(general-purpose) only with an explicit action verb', () => {
    expect(
      runRaw('Agent', { subagent_type: 'Explore', description: 'find the parser' }).allowed,
    ).toBe(false);
    expect(
      runRaw('Agent', { subagent_type: 'general-purpose', description: 'explore the codebase' })
        .allowed,
    ).toBe(false);
    expect(
      runRaw('Agent', {
        subagent_type: 'general-purpose',
        description: 'fix the failing parser tests',
      }).allowed,
    ).toBe(true);
  });
});
