import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { InMemoryTransport } from '@modelcontextprotocol/sdk/inMemory.js';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { TraceMcpConfigSchema } from '../../src/config.js';
import { initializeDatabase } from '../../src/db/schema.js';
import { Store } from '../../src/db/store.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import { ProgressState } from '../../src/progress.js';
import { __resetConsultationMarkersForTests } from '../../src/server/consultation-markers.js';
import { createServer } from '../../src/server/server.js';

const HOOK_SCRIPT = path.resolve('hooks/trace-mcp-guard.sh');
const TMP_BASE = fs.realpathSync(os.tmpdir());

/**
 * Where a current server writes its sentinels: the state home, not $TMPDIR.
 * Mirrors STATUS_DIR in src/global.ts — the two processes must agree on this
 * path without agreeing on their environments (TRA-869).
 */
const stateStatusDir = process.env.TRACE_MCP_DATA_DIR
  ? path.join(path.resolve(process.env.TRACE_MCP_DATA_DIR), 'status')
  : null;

interface HookDecision {
  allowed: boolean;
  reason?: string;
  context?: string;
  updatedInput?: Record<string, unknown>;
}

function projectHash(projectRoot: string): string {
  return crypto.createHash('sha256').update(projectRoot).digest('hex').slice(0, 12);
}

function fileHash(p: string): string {
  return crypto.createHash('sha256').update(p).digest('hex');
}

/** Spawn the guard hook with the given tool input and return the decision. */
function runGuard(
  toolName: string,
  toolInput: Record<string, unknown>,
  sessionId: string,
  cwd: string,
  extraEnv: Record<string, string> = {},
): HookDecision {
  const payload = JSON.stringify({
    tool_name: toolName,
    session_id: sessionId,
    tool_input: toolInput,
  });

  const result = spawnSync('bash', [HOOK_SCRIPT], {
    input: payload,
    // Guard v2 (TRA-711) only intervenes from the third navigation call in a
    // session. Every test below drives a single call to pin one deny RULE, so
    // the gate is neutralised here; the gate itself is covered by its own
    // describe block, which sets the knob back.
    env: {
      ...process.env,
      CLAUDE_TOOL_NAME: toolName,
      TRACE_MCP_GUARD_NAV_MIN: '1',
      ...extraEnv,
    },
    cwd,
    encoding: 'utf-8',
    timeout: 30_000,
  });

  if (result.status !== 0) {
    throw new Error(`guard hook exited ${result.status}: ${result.stderr}`);
  }

  const stdout = result.stdout.trim();
  if (stdout.length === 0) {
    return { allowed: true };
  }

  const parsed = JSON.parse(stdout);
  const hookOut = parsed.hookSpecificOutput ?? {};
  return {
    allowed: hookOut.permissionDecision !== 'deny',
    reason: hookOut.permissionDecisionReason,
    context: hookOut.additionalContext,
    updatedInput: hookOut.updatedInput,
  };
}

/**
 * Write the heartbeat sentinel where a current server writes it: the state
 * home, not $TMPDIR. Returns the sentinel path.
 */
function setHeartbeatAliveInStateHome(cwd: string): string {
  const dir = stateStatusDir;
  if (!dir) throw new Error('test setup must isolate TRACE_MCP_DATA_DIR');
  fs.mkdirSync(dir, { recursive: true });
  const file = path.join(dir, `trace-mcp-alive-${projectHash(fs.realpathSync(cwd))}`);
  fs.writeFileSync(file, String(Date.now()));
  return file;
}

/** Simulate a live trace-mcp server: write a fresh heartbeat sentinel for `cwd`. */
function setHeartbeatAlive(cwd: string): string {
  const real = fs.realpathSync(cwd);
  const file = path.join(TMP_BASE, `trace-mcp-alive-${projectHash(real)}`);
  fs.writeFileSync(file, String(Date.now()));
  return file;
}

/** Simulate a stale server: write the sentinel with mtime far in the past. */
function setHeartbeatStale(cwd: string): string {
  const file = setHeartbeatAlive(cwd);
  const past = new Date(Date.now() - 120_000);
  fs.utimesSync(file, past, past);
  return file;
}

/** Simulate trace-mcp marking a file as consulted (e.g. via get_outline). */
function writeConsultationMarker(cwd: string, relPath: string): void {
  const real = fs.realpathSync(cwd);
  const dir = path.join(TMP_BASE, `trace-mcp-consulted-${projectHash(real)}`);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, fileHash(relPath)), '');
}

/** Path of the bypass sentinel for `cwd`. */
function bypassFile(cwd: string): string {
  const real = fs.realpathSync(cwd);
  return path.join(TMP_BASE, `trace-mcp-bypass-${projectHash(real)}`);
}

/** Write the manual bypass sentinel with mtime N seconds in the future. */
function setManualBypass(cwd: string, secondsAhead: number): string {
  const file = bypassFile(cwd);
  fs.writeFileSync(file, 'manual');
  const future = new Date(Date.now() + secondsAhead * 1000);
  fs.utimesSync(file, future, future);
  return file;
}

/** Write a status sentinel JSON simulating server state. */
function writeStatus(
  cwd: string,
  status: {
    tool_calls_total: number;
    last_successful_tool_call_at: string | null;
    mcp_sessions_active?: number;
    transport?: 'stdio' | 'http';
  },
): string {
  const real = fs.realpathSync(cwd);
  const file = path.join(TMP_BASE, `trace-mcp-status-${projectHash(real)}.json`);
  const { mcp_sessions_active = 1, transport = 'stdio', ...rest } = status;
  fs.writeFileSync(
    file,
    JSON.stringify({
      schema: 2,
      pid: 12345,
      transport,
      started_at: new Date().toISOString(),
      last_heartbeat_at: new Date().toISOString(),
      ...rest,
      last_failed_tool_call_at: null,
      tool_calls_failed: 0,
      mcp_sessions_active,
    }),
  );
  return file;
}

/** Write the daemon-global unresolvable-resolution snapshot (TRA-1791). */
function writeDaemonStatus(payload: Record<string, unknown>): string {
  const dir = stateStatusDir;
  if (!dir) throw new Error('test setup must isolate TRACE_MCP_DATA_DIR');
  fs.mkdirSync(dir, { recursive: true });
  const file = path.join(dir, 'trace-mcp-daemon.json');
  fs.writeFileSync(file, JSON.stringify(payload));
  return file;
}

function removeDaemonStatus(): void {
  if (!stateStatusDir) return;
  const file = path.join(stateStatusDir, 'trace-mcp-daemon.json');
  if (fs.existsSync(file)) fs.rmSync(file, { force: true });
}

/** Fresh daemon snapshot: sessions are failing to resolve *right now*. */
function freshDaemonPayload(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  const now = new Date().toISOString();
  return {
    schema: 1,
    pid: 12345,
    started_at: now,
    updated_at: now,
    unresolvable_total: 3,
    dangerous_hints_total: 3,
    last_unresolvable_at: now,
    last_resolution: 'ambiguous',
    last_hinted_root: '/',
    last_hint_reason: 'filesystem root',
    ...overrides,
  };
}

/** Write a project-level .mcp.json declaring trace-mcp's configured transport.
 * `key` defaults to the legacy "trace-mcp" server key; pass "trace" to
 * simulate a config produced by the post-rename "Migrate to trace" flow
 * (TRA-611/614) -- see TRA-641. */
function writeMcpJson(cwd: string, kind: 'stdio' | 'http', key = 'trace-mcp'): string {
  const file = path.join(cwd, '.mcp.json');
  const entry =
    kind === 'stdio'
      ? { command: 'trace-mcp', args: ['serve'] }
      : { type: 'http', url: 'http://127.0.0.1:3741/mcp' };
  fs.writeFileSync(file, JSON.stringify({ mcpServers: { [key]: entry } }));
  return file;
}

// The bash guard hook is the POSIX implementation — Windows agents use the
// .cmd variant in production. Running this suite under Git Bash on the
// windows-latest runner exposes shell/path quirks that don't reflect the
// actual Windows code path. Skip the whole describe on Windows; cover .cmd
// behavior with dedicated tests if needed.
describe.skipIf(process.platform === 'win32')('trace-mcp-guard.sh v0.7', () => {
  const projectDir = path.join(
    TMP_BASE,
    `trace-mcp-guard-test-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
  );
  let sessionId: string;
  let heartbeatFile: string;

  beforeEach(() => {
    __resetConsultationMarkersForTests();
    fs.mkdirSync(projectDir, { recursive: true });
    sessionId = `vitest-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
    // By default each test runs as if trace-mcp is alive — strict mode.
    heartbeatFile = setHeartbeatAlive(projectDir);
  });

  afterEach(() => {
    // State-home sentinels outlive the $TMPDIR ones — the state home is shared
    // by every test in this file, so a leftover here would make the next test's
    // "server is dead" setup silently see a live server.
    if (stateStatusDir && fs.existsSync(stateStatusDir)) {
      fs.rmSync(stateStatusDir, { recursive: true, force: true });
    }
    const readsDir = path.join(TMP_BASE, `trace-mcp-reads-${sessionId}`);
    if (fs.existsSync(readsDir)) fs.rmSync(readsDir, { recursive: true, force: true });
    if (fs.existsSync(projectDir)) {
      const real = fs.realpathSync(projectDir);
      const consultedDir = path.join(TMP_BASE, `trace-mcp-consulted-${projectHash(real)}`);
      if (fs.existsSync(consultedDir)) fs.rmSync(consultedDir, { recursive: true, force: true });
      const bp = path.join(TMP_BASE, `trace-mcp-bypass-${projectHash(real)}`);
      if (fs.existsSync(bp)) fs.rmSync(bp, { force: true });
      const statusFile = path.join(TMP_BASE, `trace-mcp-status-${projectHash(real)}.json`);
      if (fs.existsSync(statusFile)) fs.rmSync(statusFile, { force: true });
      fs.rmSync(projectDir, { recursive: true, force: true });
    }
    if (fs.existsSync(heartbeatFile)) fs.rmSync(heartbeatFile, { force: true });
  });

  // ─── Read: basic routing ────────────────────────────────────────

  it('allows Read on non-code files', () => {
    const file = path.join(projectDir, 'README.md');
    fs.writeFileSync(file, '# readme');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
  });

  it('allows Read on files in vendored dirs', () => {
    const vendored = path.join(projectDir, 'node_modules', 'pkg');
    fs.mkdirSync(vendored, { recursive: true });
    const file = path.join(vendored, 'index.ts');
    fs.writeFileSync(file, 'export {};');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
  });

  it('denies first Read on code files with "call get_outline first"', () => {
    const file = path.join(projectDir, 'foo.ts');
    fs.writeFileSync(file, 'export const x = 1;');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(false);
    expect(decision.reason).toContain('get_outline');
    // Critical: the deny message must NOT promise that retry will work.
    expect(decision.reason).not.toContain('retry');
    expect(decision.context ?? '').not.toContain('retry');
  });

  it('denies Read on .env files even with non-standard suffix', () => {
    const file = path.join(projectDir, '.env.local');
    fs.writeFileSync(file, 'SECRET=xxx');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(false);
    expect(decision.reason).toContain('get_env_vars');
  });

  it('allows Read on .env.example (template files)', () => {
    const file = path.join(projectDir, '.env.example');
    fs.writeFileSync(file, 'SECRET=placeholder');
    // .env.example doesn't match code/non-code regex; falls into the basename
    // branch and is allowed because it's not a code extension.
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
  });

  // ─── Read: retry-bypass loophole closure ────────────────────────

  it('denies a SECOND Read of the same code file when no consultation marker was written', () => {
    const file = path.join(projectDir, 'bar.ts');
    fs.writeFileSync(file, 'export const x = 1;');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
    // Critical: the v0.6 retry-bypass is gone. Without consultation, retry stays denied.
    const second = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(second.allowed).toBe(false);
    expect(second.reason).toContain('BLOCKED');
    expect(second.reason).toContain('attempt #2');
  });

  it('escalates the deny message on repeat attempts without consultation', () => {
    const file = path.join(projectDir, 'esc.ts');
    fs.writeFileSync(file, 'export {};');
    const a = runGuard('Read', { file_path: file }, sessionId, projectDir);
    const b = runGuard('Read', { file_path: file }, sessionId, projectDir);
    const c = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(a.reason).not.toContain('BLOCKED');
    expect(b.reason).toContain('BLOCKED');
    expect(c.reason).toContain('attempt #3');
  });

  it('allows Read after a consultation marker is written (simulating get_outline)', () => {
    const file = path.join(projectDir, 'baz.ts');
    fs.writeFileSync(file, 'export {};');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
    // Agent calls get_outline; server writes the marker.
    writeConsultationMarker(projectDir, 'baz.ts');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
  });

  it('allows Read after direct get_outline returns fallback symbols from an empty index (TRA-2495)', async () => {
    const git = spawnSync('git', ['init', '-q', projectDir], { encoding: 'utf-8' });
    expect(git.status).toBe(0);
    const rel = 'fallback.ts';
    const file = path.join(projectDir, rel);
    fs.writeFileSync(
      file,
      Array.from({ length: 11 }, (_, i) => `export function symbol${i}() { return ${i}; }`).join(
        '\n',
      ),
    );
    const db = initializeDatabase(':memory:');
    const store = new Store(db);
    const server = createServer(
      store,
      PluginRegistry.createWithDefaults(),
      TraceMcpConfigSchema.parse({ tools: { preset: 'full' } }),
      projectDir,
      new ProgressState(db),
    );
    const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
    const client = new Client({ name: 'guard-fallback-test', version: '1.0.0' });
    try {
      await Promise.all([server.server.connect(serverTransport), client.connect(clientTransport)]);
      expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
      const result = await client.callTool({ name: 'get_outline', arguments: { path: rel } });
      expect(result.isError).not.toBe(true);
      const body = JSON.parse((result.content[0] as { text: string }).text);
      expect(body.fallback).toBe(true);
      expect(body.symbols).toHaveLength(11);
      expect(body.error).toBeUndefined();
      expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
    } finally {
      await client.close().catch(() => {});
      server.dispose();
      db.close();
    }
  });

  it('allows Read after get_outline runs directly or as a batch sub-call', async () => {
    const db = initializeDatabase(':memory:');
    const store = new Store(db);
    for (const name of ['direct', 'batched']) {
      const rel = `${name}.ts`;
      fs.writeFileSync(path.join(projectDir, rel), `export function ${name}() {}`);
      const fileId = store.insertFile(rel, 'typescript', `h-${name}`, 30);
      store.insertSymbol(fileId, {
        symbolId: `${rel}::${name}#function`,
        name,
        kind: 'function',
        fqn: name,
        byteStart: 0,
        byteEnd: 30,
        lineStart: 1,
        lineEnd: 1,
      });
    }
    const server = createServer(
      store,
      PluginRegistry.createWithDefaults(),
      TraceMcpConfigSchema.parse({ tools: { preset: 'full' } }),
      projectDir,
      new ProgressState(db),
    );
    const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
    const client = new Client({ name: 'guard-batch-test', version: '1.0.0' });
    try {
      await Promise.all([server.server.connect(serverTransport), client.connect(clientTransport)]);
      for (const name of ['direct', 'batched']) {
        expect(
          runGuard(
            'Read',
            { file_path: path.join(projectDir, `${name}.ts`) },
            sessionId,
            projectDir,
          ).allowed,
        ).toBe(false);
      }

      const direct = await client.callTool({
        name: 'get_outline',
        arguments: { path: 'direct.ts' },
      });
      expect(direct.isError).not.toBe(true);
      const batch = await client.callTool({
        name: 'batch',
        arguments: { calls: [{ tool: 'get_outline', args: { path: 'batched.ts' } }] },
      });
      expect(batch.isError).not.toBe(true);
      const entries = JSON.parse((batch.content[0] as { text: string }).text).batch_results;
      expect(entries[0].error).toBeUndefined();

      const markerDir = path.join(TMP_BASE, `trace-mcp-consulted-${projectHash(projectDir)}`);
      for (const name of ['direct', 'batched']) {
        expect(fs.existsSync(path.join(markerDir, fileHash(`${name}.ts`)))).toBe(true);
        expect(
          runGuard(
            'Read',
            { file_path: path.join(projectDir, `${name}.ts`) },
            sessionId,
            projectDir,
          ).allowed,
        ).toBe(true);
      }
    } finally {
      await client.close().catch(() => {});
      server.dispose();
      db.close();
    }
  });

  // TRA-2426: An agent running in a child project / worktree calls get_outline
  // on a server attached to a container or parent session root. The follow-up Read
  // in the child project must be allowed by the guard hook.
  it('allows Read in child working directory after get_outline consulted file from container server session (TRA-2426)', async () => {
    const parentDir = path.join(projectDir, 'container-repo');
    const childDir = path.join(parentDir, 'sub-app');
    fs.mkdirSync(childDir, { recursive: true });
    const relFile = 'page.ts';
    const absFile = path.join(childDir, relFile);
    fs.writeFileSync(absFile, 'export function render() { return "hello"; }');

    // Child project has its own sentinel where the guard will probe
    const childSentinel = setHeartbeatAlive(childDir);

    const db = initializeDatabase(':memory:');
    const store = new Store(db);
    const fileId = store.insertFile(path.join('sub-app', relFile), 'typescript', 'h-sub', 40);
    store.insertSymbol(fileId, {
      symbolId: `${path.join('sub-app', relFile)}::render#function`,
      name: 'render',
      kind: 'function',
      fqn: 'render',
      byteStart: 0,
      byteEnd: 40,
      lineStart: 1,
      lineEnd: 1,
    });

    const server = createServer(
      store,
      PluginRegistry.createWithDefaults(),
      TraceMcpConfigSchema.parse({ tools: { preset: 'full' } }),
      parentDir,
      new ProgressState(db),
    );
    const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
    const client = new Client({ name: 'guard-tra2426-test', version: '1.0.0' });

    try {
      await Promise.all([server.server.connect(serverTransport), client.connect(clientTransport)]);

      // Before get_outline: Read in childDir is denied
      expect(runGuard('Read', { file_path: absFile }, sessionId, childDir).allowed).toBe(false);

      // Call get_outline from parent server
      const outlineRes = await client.callTool({
        name: 'get_outline',
        arguments: { path: path.join('sub-app', relFile) },
      });
      expect(outlineRes.isError).not.toBe(true);

      // After get_outline: Read in childDir is now allowed!
      const after = runGuard('Read', { file_path: absFile }, sessionId, childDir);
      expect(after.allowed).toBe(true);
    } finally {
      await client.close().catch(() => {});
      server.dispose();
      db.close();
      fs.rmSync(childSentinel, { force: true });
    }
  });

  it('clears deny escalation once consultation marker appears', () => {
    const file = path.join(projectDir, 'reset.ts');
    fs.writeFileSync(file, 'export {};');
    runGuard('Read', { file_path: file }, sessionId, projectDir);
    runGuard('Read', { file_path: file }, sessionId, projectDir); // BLOCKED #2
    writeConsultationMarker(projectDir, 'reset.ts');
    const after = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(after.allowed).toBe(true);
  });

  // TRA-1737: the server hashed the raw params.path while the hook hashed
  // its own spelling — `./x` never matched a marker written for `x`, so a
  // successful get_outline left the follow-up Read BLOCKED forever.
  it('matches consultation markers across ./ spellings of the same file', () => {
    const file = path.join(projectDir, 'spelled.ts');
    fs.writeFileSync(file, 'export {};');
    // Marker as a canonicalizing server writes it for `./spelled.ts`.
    writeConsultationMarker(projectDir, 'spelled.ts');
    const decision = runGuard('Read', { file_path: './spelled.ts' }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
  });

  it('matches consultation markers across project-dirname-prefixed spellings', () => {
    const file = path.join(projectDir, 'prefixed.ts');
    fs.writeFileSync(file, 'export {};');
    // Agent CWD is the parent, so the path carries the root dir name.
    writeConsultationMarker(projectDir, 'prefixed.ts');
    const decision = runGuard(
      'Read',
      { file_path: `${path.basename(projectDir)}/prefixed.ts` },
      sessionId,
      projectDir,
    );
    expect(decision.allowed).toBe(true);
  });

  // TRA-1737 case A: the server session root is a PARENT of the root the
  // hook resolves (sentinel walk stops at the nearer claim). The marker dir
  // then differs too, so the hook re-keys the file against ancestor roots.
  it('finds consultation markers recorded under a parent session root', () => {
    const parent = path.join(projectDir, 'parent-proj');
    const child = path.join(parent, 'child-proj');
    fs.mkdirSync(child, { recursive: true });
    const file = path.join(child, 'app.ts');
    fs.writeFileSync(file, 'export {};');
    // Hook resolves its root from the nearest fresh sentinel: the child.
    const childSentinel = setHeartbeatAlive(child);
    // Server rooted at the parent marks the parent-relative spelling.
    const realParent = fs.realpathSync(parent);
    const parentMarkerDir = path.join(TMP_BASE, `trace-mcp-consulted-${projectHash(realParent)}`);
    fs.mkdirSync(parentMarkerDir, { recursive: true });
    fs.writeFileSync(path.join(parentMarkerDir, fileHash('child-proj/app.ts')), '');
    try {
      const decision = runGuard('Read', { file_path: file }, sessionId, child);
      expect(decision.allowed).toBe(true);
    } finally {
      fs.rmSync(parentMarkerDir, { recursive: true, force: true });
      fs.rmSync(childSentinel, { force: true });
    }
  });

  // TRA-1737: from the third deny the message must diagnose (wrong root /
  // empty index + list_projects) instead of repeating the get_outline hint.
  it('diagnoses a probable root mismatch from the third deny without consultation', () => {
    const file = path.join(projectDir, 'diag.ts');
    fs.writeFileSync(file, 'export {};');
    runGuard('Read', { file_path: file }, sessionId, projectDir);
    runGuard('Read', { file_path: file }, sessionId, projectDir); // BLOCKED #2
    const third = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(third.allowed).toBe(false);
    expect(third.reason).toContain('attempt #3');
    expect(third.reason).toContain(fs.realpathSync(projectDir));
    expect(third.context).toContain('Diagnosis');
    expect(third.context).toContain('list_projects');
  });

  // ─── Read: heartbeat fallback ───────────────────────────────────

  it('allows Read with warning when heartbeat sentinel is missing', () => {
    fs.rmSync(heartbeatFile, { force: true });
    const file = path.join(projectDir, 'fallback.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
    expect(decision.context).toContain('not running');
  });

  // TRA-869: the writer (server, spawned by the MCP client) and this reader
  // (hook, spawned by the agent harness) do not share $TMPDIR. Observed live:
  // the server refreshed /var/folders/.../T/trace-mcp-alive-<hash> every 5s
  // while the hook looked in /tmp/multica-task-<id>/ and degraded every call.
  it("finds the sentinel in the state home when $TMPDIR differs from the server's", () => {
    fs.rmSync(heartbeatFile, { force: true });
    setHeartbeatAliveInStateHome(projectDir);
    const foreignTmp = fs.mkdtempSync(path.join(TMP_BASE, 'guard-foreign-tmp-'));
    const file = path.join(projectDir, 'cross-tmpdir.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TMPDIR: foreignTmp,
    });
    expect(decision.context ?? '').not.toContain('not running');
    expect(decision.allowed).toBe(false);
  });

  // A crashed current server leaves its state-home sentinel behind. Preferring
  // the state home unconditionally would then hide an older server that is
  // still refreshing the $TMPDIR copy, and report a live session as stale.
  it('prefers the fresher sentinel when a stale state-home one is left over', () => {
    const stale = setHeartbeatAliveInStateHome(projectDir);
    const past = new Date(Date.now() - 120_000);
    fs.utimesSync(stale, past, past);
    setHeartbeatAlive(projectDir); // live, in $TMPDIR, as an older server writes it
    const file = path.join(projectDir, 'fresher-wins.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.context ?? '').not.toContain('stale');
    expect(decision.allowed).toBe(false);
  });

  it('finds a consultation marker in $TMPDIR even when the state-home dir exists', () => {
    // An older server marks in $TMPDIR while an empty state-home directory
    // lingers from an earlier run — the marker must still count.
    fs.mkdirSync(
      path.join(
        stateStatusDir as string,
        `trace-mcp-consulted-${projectHash(fs.realpathSync(projectDir))}`,
      ),
      {
        recursive: true,
      },
    );
    const file = path.join(projectDir, 'legacy-marker.ts');
    fs.writeFileSync(file, 'export {};');
    runGuard('Read', { file_path: file }, sessionId, projectDir);
    runGuard('Read', { file_path: file }, sessionId, projectDir); // BLOCKED #2
    writeConsultationMarker(projectDir, 'legacy-marker.ts');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
  });

  it('allows Read with warning when heartbeat is stale', () => {
    setHeartbeatStale(projectDir);
    const file = path.join(projectDir, 'fallback2.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
    expect(decision.context).toContain('stale');
  });

  it('still blocks .env even when heartbeat is dead', () => {
    fs.rmSync(heartbeatFile, { force: true });
    const file = path.join(projectDir, '.env.local');
    fs.writeFileSync(file, 'SECRET=x');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
  });

  // ─── Read: repeat-read limit (after consultation) ───────────────

  it('denies excessive re-reads of an unchanged consulted file', () => {
    const file = path.join(projectDir, 'busy.ts');
    fs.writeFileSync(file, 'export {};');
    writeConsultationMarker(projectDir, 'busy.ts');
    // Reads 1..3 allowed, 4th denied (REPEAT_READ_LIMIT default = 3).
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
    const fourth = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(fourth.allowed).toBe(false);
    expect(fourth.reason).toContain('Already read');
  });

  it('resets read counter when file mtime changes (post-Edit)', () => {
    const file = path.join(projectDir, 'edited.ts');
    fs.writeFileSync(file, 'export {};');
    writeConsultationMarker(projectDir, 'edited.ts');
    runGuard('Read', { file_path: file }, sessionId, projectDir);
    runGuard('Read', { file_path: file }, sessionId, projectDir);
    runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
    const future = new Date(Date.now() + 2000);
    fs.utimesSync(file, future, future);
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
  });

  // ─── Modes (strict / coach / off) ───────────────────────────────

  it('off mode: hook is a no-op', () => {
    const file = path.join(projectDir, 'off-mode.ts');
    fs.writeFileSync(file, 'export {};');
    expect(
      runGuard('Read', { file_path: file }, sessionId, projectDir, {
        TRACE_MCP_GUARD_MODE: 'off',
      }).allowed,
    ).toBe(true);
  });

  it('per-project mode file overrides env (strict file beats coach env)', () => {
    const file = path.join(projectDir, 'pp.ts');
    fs.writeFileSync(file, 'export {};');
    const modeDir = path.join(projectDir, '.trace-mcp');
    fs.mkdirSync(modeDir, { recursive: true });
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'strict\n');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
    });
    expect(decision.allowed).toBe(false);
  });

  it('per-project mode file: off disables guard for that project', () => {
    const file = path.join(projectDir, 'ppoff.ts');
    fs.writeFileSync(file, 'export {};');
    const modeDir = path.join(projectDir, '.trace-mcp');
    fs.mkdirSync(modeDir, { recursive: true });
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'off');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
  });

  // TRA-341: coach is a 7-day onboarding grace period armed at registration.
  // The desktop app used to be the only thing that promoted it to strict on
  // expiry, so the hook now expires it too.
  it('coach mode: still coach while the grace period is unexpired', () => {
    const file = path.join(projectDir, 'young.ts');
    fs.writeFileSync(file, 'export {};');
    const modeDir = path.join(projectDir, '.trace-mcp');
    fs.mkdirSync(modeDir, { recursive: true });
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'coach\n');
    const oneDayAgo = Math.floor(Date.now() / 1000) - 24 * 60 * 60;
    fs.writeFileSync(path.join(modeDir, 'install-date'), `${oneDayAgo}\n`);

    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
    expect(fs.readFileSync(path.join(modeDir, 'guard-mode'), 'utf8').trim()).toBe('coach');
  });

  it('coach mode: promotes to strict once the 7-day grace period expires', () => {
    const file = path.join(projectDir, 'expired.ts');
    fs.writeFileSync(file, 'export {};');
    const modeDir = path.join(projectDir, '.trace-mcp');
    fs.mkdirSync(modeDir, { recursive: true });
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'coach\n');
    const eightDaysAgo = Math.floor(Date.now() / 1000) - 8 * 24 * 60 * 60;
    fs.writeFileSync(path.join(modeDir, 'install-date'), `${eightDaysAgo}\n`);

    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
    // Promotion is persisted and fires only once.
    expect(fs.readFileSync(path.join(modeDir, 'guard-mode'), 'utf8').trim()).toBe('strict');
    expect(fs.existsSync(path.join(modeDir, 'install-date'))).toBe(false);
  });

  it('coach mode: an expired grace period does not re-expire a manual coach switch', () => {
    const file = path.join(projectDir, 'manual.ts');
    fs.writeFileSync(file, 'export {};');
    const modeDir = path.join(projectDir, '.trace-mcp');
    fs.mkdirSync(modeDir, { recursive: true });
    // Manual switch back to coach writes no install-date — nothing to expire.
    fs.writeFileSync(path.join(modeDir, 'guard-mode'), 'coach\n');

    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(true);
    expect(fs.readFileSync(path.join(modeDir, 'guard-mode'), 'utf8').trim()).toBe('coach');
  });

  it('coach mode: never blocks, always emits hint context', () => {
    const file = path.join(projectDir, 'coach.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
    });
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain('[trace-mcp guard]');
    expect(decision.context ?? '').toContain('get_outline');
  });

  it('coach mode: blocks .env still (security override)', () => {
    const file = path.join(projectDir, '.env.local');
    fs.writeFileSync(file, 'SECRET=x');
    // Coach mode converts the .env deny into a hint, but still surfaces the
    // alternative — agent shouldn't simply Read .env contents. Check the
    // context contains the env-vars hint regardless of mode.
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
    });
    expect(decision.context ?? '').toContain('get_env_vars');
  });

  it('coach mode: Bash code-search becomes a hint', () => {
    const decision = runGuard('Bash', { command: 'grep -r foo src/*.ts' }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
    });
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain('[trace-mcp guard]');
  });

  // ─── Stall detection via status JSON ────────────────────────────

  it('stall detection: triggers when last successful call is older than threshold', () => {
    // Simulate: server worked at some point (total > 0), but the last call
    // was 6 minutes ago. Threshold default is 5 min.
    const sixMinAgo = new Date(Date.now() - 360_000).toISOString();
    writeStatus(projectDir, {
      tool_calls_total: 12,
      last_successful_tool_call_at: sixMinAgo,
    });
    const file = path.join(projectDir, 'stall.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain('stalled');
  });

  it('stall detection: does NOT trigger when calls are recent', () => {
    const now = new Date().toISOString();
    writeStatus(projectDir, {
      tool_calls_total: 3,
      last_successful_tool_call_at: now,
    });
    const file = path.join(projectDir, 'fresh.ts');
    fs.writeFileSync(file, 'export {};');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
  });

  it('stall detection: does NOT trigger before any successful call (server just started)', () => {
    writeStatus(projectDir, {
      tool_calls_total: 0,
      last_successful_tool_call_at: null,
    });
    const file = path.join(projectDir, 'cold.ts');
    fs.writeFileSync(file, 'export {};');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
  });

  // ─── No-client-connected / transport mismatch (GH #297) ─────────

  it('mcp_sessions_active=0 falls back to allow even with zero tool calls (no client ever connected)', () => {
    writeStatus(projectDir, {
      tool_calls_total: 0,
      last_successful_tool_call_at: null,
      mcp_sessions_active: 0,
    });
    const file = path.join(projectDir, 'noclient.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain('no MCP client is connected');
  });

  it('mcp_sessions_active > 0 does NOT trigger the no-client fallback', () => {
    writeStatus(projectDir, {
      tool_calls_total: 0,
      last_successful_tool_call_at: null,
      mcp_sessions_active: 1,
    });
    const file = path.join(projectDir, 'hasclient.ts');
    fs.writeFileSync(file, 'export {};');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
  });

  it('transport mismatch: serve-http heartbeat while .mcp.json configures stdio falls back to allow', () => {
    writeStatus(projectDir, {
      tool_calls_total: 5,
      last_successful_tool_call_at: new Date().toISOString(),
      mcp_sessions_active: 1,
      transport: 'http',
    });
    writeMcpJson(projectDir, 'stdio');
    const file = path.join(projectDir, 'mismatch.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain("'http'");
    expect(decision.context ?? '').toContain("'stdio'");
  });

  it('transport match: stdio heartbeat with .mcp.json configuring stdio still enforces strict', () => {
    writeStatus(projectDir, {
      tool_calls_total: 5,
      last_successful_tool_call_at: new Date().toISOString(),
      mcp_sessions_active: 1,
      transport: 'stdio',
    });
    writeMcpJson(projectDir, 'stdio');
    const file = path.join(projectDir, 'match.ts');
    fs.writeFileSync(file, 'export {};');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
  });

  // TRA-641: after the "Migrate to trace" one-click flow (TRA-614), a
  // user's .mcp.json keys the server as "trace" instead of "trace-mcp".
  // The transport-mismatch lookup must recognize the new key too, or the
  // check silently stops firing for every migrated user.
  it('transport mismatch: detects it under the post-migration "trace" key too', () => {
    writeStatus(projectDir, {
      tool_calls_total: 5,
      last_successful_tool_call_at: new Date().toISOString(),
      mcp_sessions_active: 1,
      transport: 'http',
    });
    writeMcpJson(projectDir, 'stdio', 'trace');
    const file = path.join(projectDir, 'mismatch-trace.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain("'http'");
    expect(decision.context ?? '').toContain("'stdio'");
  });

  it('transport match: "trace" key with matching transport still enforces strict', () => {
    writeStatus(projectDir, {
      tool_calls_total: 5,
      last_successful_tool_call_at: new Date().toISOString(),
      mcp_sessions_active: 1,
      transport: 'stdio',
    });
    writeMcpJson(projectDir, 'stdio', 'trace');
    const file = path.join(projectDir, 'match-trace.ts');
    fs.writeFileSync(file, 'export {};');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
  });

  it('no .mcp.json present: transport check is skipped, heartbeat trusted as-is', () => {
    writeStatus(projectDir, {
      tool_calls_total: 5,
      last_successful_tool_call_at: new Date().toISOString(),
      mcp_sessions_active: 1,
      transport: 'http',
    });
    const file = path.join(projectDir, 'nomcpjson.ts');
    fs.writeFileSync(file, 'export {};');
    expect(runGuard('Read', { file_path: file }, sessionId, projectDir).allowed).toBe(false);
  });

  // ─── Manual override ────────────────────────────────────────────

  it('TRACE_MCP_GUARD_OFF=1 fully bypasses the guard', () => {
    const file = path.join(projectDir, 'off.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_OFF: '1',
    });
    expect(decision.allowed).toBe(true);
  });

  // ─── Manual TTL bypass (scripts/trace-mcp-disable-guard.sh) ─────

  it('manual bypass sentinel allows Read with warning', () => {
    setManualBypass(projectDir, 600); // 10 min into future
    const file = path.join(projectDir, 'bypass.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
    expect(decision.context).toContain('manually bypassed');
  });

  it('expired manual bypass sentinel does NOT bypass', () => {
    // mtime in the past = expired; hook ignores and stays strict.
    const file = path.join(projectDir, 'expired.ts');
    fs.writeFileSync(file, 'export {};');
    const bp = bypassFile(projectDir);
    fs.writeFileSync(bp, 'manual');
    const past = new Date(Date.now() - 60_000);
    fs.utimesSync(bp, past, past);
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(decision.allowed).toBe(false);
  });

  // ─── Auto-degradation when MCP channel appears dead ─────────────

  it('auto-degrades after threshold denies with zero consultation markers', () => {
    // Heartbeat is alive (set in beforeEach), but no consultation markers
    // ever appear. Simulates "process up, MCP channel dead".
    // First 4 attempts get denied. 5th attempt trips auto-degrade and is
    // allowed with "auto-degraded" in the context. After that the bypass
    // sentinel takes over for subsequent attempts.
    const decisions = [];
    for (let i = 1; i <= 6; i++) {
      const f = path.join(projectDir, `auto-${i}.ts`);
      fs.writeFileSync(f, 'export {};');
      decisions.push(
        runGuard('Read', { file_path: f }, sessionId, projectDir, {
          TRACE_MCP_GUARD_AUTO_DENY: '5',
        }),
      );
    }
    // Pre-trip denies
    expect(decisions[0].allowed).toBe(false);
    expect(decisions[3].allowed).toBe(false);
    // The trip itself: 5th attempt flips to allowed with auto-degraded reason.
    expect(decisions[4].allowed).toBe(true);
    expect(decisions[4].context ?? '').toContain('auto-degraded');
    // Subsequent attempts continue to be allowed (now via the bypass sentinel).
    expect(decisions[5].allowed).toBe(true);
  });

  it('does NOT auto-degrade when consultation markers exist (channel works)', () => {
    // The agent successfully consulted some other file → MCP is alive.
    // Even if the agent then hammers Read on a different un-consulted file,
    // auto-degrade should not kick in.
    writeConsultationMarker(projectDir, 'something.ts');
    const file = path.join(projectDir, 'noauto.ts');
    fs.writeFileSync(file, 'export {};');
    for (let i = 0; i < 7; i++) {
      const d = runGuard('Read', { file_path: file }, sessionId, projectDir, {
        TRACE_MCP_GUARD_AUTO_DENY: '5',
      });
      expect(d.allowed).toBe(false);
    }
  });

  // ─── Grep / Glob ────────────────────────────────────────────────

  it('denies Grep on code with no filters', () => {
    const decision = runGuard('Grep', { pattern: 'foo' }, sessionId, projectDir);
    expect(decision.allowed).toBe(false);
    expect(decision.context).toContain('search');
  });

  it('allows Grep with type=md filter', () => {
    expect(runGuard('Grep', { pattern: 'foo', type: 'md' }, sessionId, projectDir).allowed).toBe(
      true,
    );
  });

  it('allows Grep when heartbeat is dead (fallback)', () => {
    fs.rmSync(heartbeatFile, { force: true });
    expect(runGuard('Grep', { pattern: 'foo' }, sessionId, projectDir).allowed).toBe(true);
  });

  it('denies Glob for code patterns', () => {
    expect(runGuard('Glob', { pattern: '**/*.ts' }, sessionId, projectDir).allowed).toBe(false);
  });

  it('allows Glob for .md patterns', () => {
    expect(runGuard('Glob', { pattern: '**/*.md' }, sessionId, projectDir).allowed).toBe(true);
  });

  it('denies Grep and Glob globs that sweep .env files (wildcards, braces, case)', () => {
    const patterns = [
      '.env*',
      '**/.env*',
      '*.env*',
      '*.env.local*',
      '*.env',
      '*.env.*',
      '.env-*',
      '.env_*',
      '.env?',
      '.env[ab]',
      '.env{,.local}',
      '*.env{,.prod}',
      '.ENV',
      '.ENV*',
      '.ENV.LOCAL',
    ];
    for (const glob of patterns) {
      const grep = runGuard('Grep', { pattern: 'SECRET=', glob }, sessionId, projectDir);
      expect(grep.allowed, `Grep glob ${glob}`).toBe(false);
      expect(grep.reason, `Grep glob ${glob}`).toContain('get_env_vars');
      const globDecision = runGuard('Glob', { pattern: glob }, sessionId, projectDir);
      expect(globDecision.allowed, `Glob ${glob}`).toBe(false);
      expect(globDecision.reason, `Glob ${glob}`).toContain('get_env_vars');
    }
  });

  it('keeps .env templates and lookalike patterns out of the .env deny', () => {
    const safe = [
      '.env.example',
      '.env.sample',
      '.env.template',
      '.env.dist',
      '.env.defaults',
      '.env.docs',
      '.env.{example,sample}',
      '*.env.example',
      '.environment.ts',
      '*.envrc',
      '.envrc',
    ];
    for (const glob of safe) {
      // type=md gets past the navigation deny so the assertion is specifically
      // that the .env rule did not fire.
      const grep = runGuard('Grep', { pattern: 'hello', glob, type: 'md' }, sessionId, projectDir);
      expect(grep.allowed, `Grep glob ${glob}`).toBe(true);
      const globDecision = runGuard('Glob', { pattern: glob }, sessionId, projectDir);
      expect(globDecision.reason ?? '', `Glob ${glob}`).not.toContain('get_env_vars');
    }
  });

  // ─── Bash ───────────────────────────────────────────────────────

  it('allows safe Bash commands (git, npm)', () => {
    expect(runGuard('Bash', { command: 'git status' }, sessionId, projectDir).allowed).toBe(true);
    expect(runGuard('Bash', { command: 'npm test' }, sessionId, projectDir).allowed).toBe(true);
  });

  it('allows env-prefixed safe commands', () => {
    expect(
      runGuard('Bash', { command: 'LC_ALL=C git status' }, sessionId, projectDir).allowed,
    ).toBe(true);
  });

  it('denies Bash grep over code files', () => {
    expect(
      runGuard('Bash', { command: 'grep -r foo src/*.ts' }, sessionId, projectDir).allowed,
    ).toBe(false);
  });

  // TRA-845: Read/Grep/Glob degraded to allow-with-warning when trace-mcp was
  // unreachable, but the Bash branch had no heartbeat check at all — a stopped
  // daemon hard-denied shell navigation with no working alternative.
  it('allows Bash code exploration when heartbeat is dead (fallback)', () => {
    fs.rmSync(heartbeatFile, { force: true });
    for (const command of [
      'grep -rn foo src/',
      'cat src/foo.ts',
      'ls src/',
      'git diff src/foo.ts',
      'git show HEAD:src/foo.ts',
      'git blame src/foo.ts',
      'git log -p src/foo.ts',
      'wc -l < src/foo.ts',
    ]) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, command).toBe(true);
      expect(decision.context, command).toContain('Allowing Bash as fallback');
    }
  });

  it('still blocks .env via Bash when heartbeat is dead', () => {
    fs.rmSync(heartbeatFile, { force: true });
    expect(runGuard('Bash', { command: 'cat .env' }, sessionId, projectDir).allowed).toBe(false);
  });

  it('blocks uppercase .ENV via Bash (case-insensitive filesystems)', () => {
    for (const command of ['cat .ENV', 'cat .ENV.local', 'grep SECRET .ENV', 'LC_ALL=C cat .ENV']) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, command).toBe(false);
      expect(decision.reason, command).toContain('get_env_vars');
    }
    // Templates stay allowed regardless of case.
    expect(runGuard('Bash', { command: 'cat .ENV.example' }, sessionId, projectDir).allowed).toBe(
      true,
    );
  });

  it('stays silent on safe Bash commands when heartbeat is dead', () => {
    fs.rmSync(heartbeatFile, { force: true });
    const decision = runGuard('Bash', { command: 'pnpm test' }, sessionId, projectDir);
    expect(decision.allowed).toBe(true);
    expect(decision.context).toBeUndefined();
  });

  it('denies env-prefixed grep on code files (no longer slips through)', () => {
    expect(
      runGuard('Bash', { command: 'LC_ALL=C grep -r foo src/foo.ts' }, sessionId, projectDir)
        .allowed,
    ).toBe(false);
  });

  // TRA-152: recursive/pathless grep-cat-find bypassed the extension-anchored
  // check because no filename with a code extension ever appears in the
  // command string. This is the dominant real-world shape (recursive search
  // over a directory), not an edge case.
  it('denies recursive/pathless grep on known source directories', () => {
    const cases = [
      "grep -rn 'foo' src/",
      "grep -rln -i 'avif' app/",
      'grep -r foo packages/',
      'find lib/ -name "*Service*"',
    ];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(false);
    }
  });

  it('denies grep/cat on code files even when the extension is not at the end of the command', () => {
    const cases = ['cat src/App.tsx | wc -l', "grep -n 'foo' src/foo.ts | head -5"];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(false);
    }
  });

  it('still allows grep/cat/find with no code extension and no source-dir argument', () => {
    const cases = [
      "grep -rn 'TODO' docs/",
      "grep -i 'foo' README.md",
      'cat package.json',
      'find . -name "*.md"',
    ];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(true);
    }
  });

  it('denies git show on code files', () => {
    expect(
      runGuard('Bash', { command: 'git show HEAD:src/foo.ts' }, sessionId, projectDir).allowed,
    ).toBe(false);
  });

  it('denies git blame on code files', () => {
    expect(
      runGuard('Bash', { command: 'git blame src/foo.ts' }, sessionId, projectDir).allowed,
    ).toBe(false);
  });

  it('denies git diff on code files', () => {
    expect(
      runGuard('Bash', { command: 'git diff src/foo.ts' }, sessionId, projectDir).allowed,
    ).toBe(false);
  });

  it('denies git log -p on code files', () => {
    expect(
      runGuard('Bash', { command: 'git log -p src/foo.ts' }, sessionId, projectDir).allowed,
    ).toBe(false);
  });

  it('denies viewers on code files (bat, code, view, subl)', () => {
    expect(runGuard('Bash', { command: 'bat src/foo.ts' }, sessionId, projectDir).allowed).toBe(
      false,
    );
  });

  it('denies input redirection from code files', () => {
    expect(
      runGuard('Bash', { command: 'grep foo < src/foo.ts' }, sessionId, projectDir).allowed,
    ).toBe(false);
  });

  // ─── Agent ──────────────────────────────────────────────────────

  it('denies Agent(Explore) regardless of description', () => {
    const decision = runGuard(
      'Agent',
      { subagent_type: 'Explore', description: 'find x' },
      sessionId,
      projectDir,
    );
    expect(decision.allowed).toBe(false);
  });

  it('denies Agent(general-purpose) without an action verb', () => {
    const cases = [
      'investigate the auth middleware',
      'understand how the auth flow works',
      'analyze the indexer module',
      'document the plugin registry',
      'find all callers of processRequest',
      'how does the guard hook work',
      'where is foo defined',
      'list all files in the tools directory',
    ];
    for (const description of cases) {
      const decision = runGuard(
        'Agent',
        { subagent_type: 'general-purpose', description },
        sessionId,
        projectDir,
      );
      expect(decision.allowed, `description: "${description}"`).toBe(false);
    }
  });

  // ─── .md "doc tour" detection (Second Brain pattern) ───────────

  it('allows README.md in repo root without any hint', () => {
    const file = path.join(projectDir, 'README.md');
    fs.writeFileSync(file, '# readme');
    for (let i = 0; i < 5; i++) {
      const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
      expect(decision.allowed).toBe(true);
      expect(decision.context ?? '').not.toContain('doc tour');
    }
  });

  it('allows .md files in docs/ without any hint', () => {
    const docs = path.join(projectDir, 'docs');
    fs.mkdirSync(docs, { recursive: true });
    for (let i = 0; i < 5; i++) {
      const file = path.join(docs, `chapter-${i}.md`);
      fs.writeFileSync(file, '# x');
      const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
      expect(decision.allowed).toBe(true);
      expect(decision.context ?? '').not.toContain('doc tour');
    }
  });

  it('emits doc-tour hint after threshold .md reads inside source dirs', () => {
    // Simulate the "Second Brain" layout: per-feature .md docs co-located
    // with code under src/pipelines/steps/<feature>/<feature>.md.
    const stepsDir = path.join(projectDir, 'src', 'pipelines', 'steps');
    const features = [
      'serp-analysis',
      'keyword-suggestions',
      'title-generation',
      'title-validation',
    ];
    fs.mkdirSync(stepsDir, { recursive: true });

    const decisions: HookDecision[] = [];
    for (const feature of features) {
      const dir = path.join(stepsDir, feature);
      fs.mkdirSync(dir, { recursive: true });
      const file = path.join(dir, `${feature}.md`);
      fs.writeFileSync(file, `# ${feature}`);
      decisions.push(runGuard('Read', { file_path: file }, sessionId, projectDir));
    }

    // All allowed (this is a hint, not a block).
    for (const d of decisions) expect(d.allowed).toBe(true);
    // First two clean, third+ carries the doc-tour hint.
    expect(decisions[0].context ?? '').not.toContain('doc tour');
    expect(decisions[1].context ?? '').not.toContain('doc tour');
    expect(decisions[2].context ?? '').toContain('doc tour');
    expect(decisions[2].context ?? '').toContain('get_feature_context');
    expect(decisions[3].context ?? '').toContain('doc tour');
  });

  it('doc-tour threshold is configurable via TRACE_MCP_GUARD_MD_HINT_THRESHOLD', () => {
    const dir = path.join(projectDir, 'packages', 'foo');
    fs.mkdirSync(dir, { recursive: true });
    const file = path.join(dir, 'a.md');
    fs.writeFileSync(file, '# a');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MD_HINT_THRESHOLD: '1',
    });
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain('doc tour');
  });

  it('non-.md files inside source dirs do not increment the .md tour counter', () => {
    // README.md reads outside source paths shouldn't count, JSON files inside
    // source paths shouldn't count either — only .md inside source dirs.
    const dir = path.join(projectDir, 'src', 'foo');
    fs.mkdirSync(dir, { recursive: true });
    for (let i = 0; i < 5; i++) {
      const file = path.join(dir, `cfg-${i}.json`);
      fs.writeFileSync(file, '{}');
      const decision = runGuard('Read', { file_path: file }, sessionId, projectDir);
      expect(decision.allowed).toBe(true);
      expect(decision.context ?? '').not.toContain('doc tour');
    }
  });

  // ─── Bash: ls on source-tree paths ──────────────────────────────

  it('denies `ls` on source-tree paths', () => {
    const cases = [
      'ls src/',
      'ls src/pipelines/steps/',
      'ls /Users/me/proj/server/src/pipelines/steps/',
      'ls packages/foo/',
      'ls foo/lib/bar',
      'ls -la apps/web/',
    ];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(false);
      expect(decision.reason ?? '', `command: "${command}"`).toContain('ls');
      expect(decision.context ?? '', `command: "${command}"`).toContain('get_project_map');
    }
  });

  it('allows `ls` on non-source paths', () => {
    const cases = [
      'ls',
      'ls .',
      'ls -la',
      'ls /tmp/',
      'ls dist/',
      'ls node_modules/x',
      'ls build/',
    ];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(true);
    }
  });

  it('denies `find` on source-tree paths even with no code extension', () => {
    // Pre-existing rule catches `find . -name "*.ts"` via the code-ext match.
    // The new rule additionally catches `find src -type f` etc. (no extension).
    const cases = [
      'find src -type f',
      'find packages/foo -name README',
      'find /Users/me/proj/server/src -type d',
    ];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(false);
    }
  });

  it('allows `find` on non-source paths', () => {
    const cases = ['find . -name package.json', 'find /tmp -type f', 'find dist/ -type d'];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(true);
    }
  });

  it('allows Agent(general-purpose) for explicit action work', () => {
    const cases = [
      'write the implementation of the new plugin',
      'run the test suite and fix failures',
      'refactor the auth module to use tokens',
      'fetch the latest docs for react-query',
      'plan the rollout of the new gate',
      'build a script that exports the index',
    ];
    for (const description of cases) {
      const decision = runGuard(
        'Agent',
        { subagent_type: 'general-purpose', description },
        sessionId,
        projectDir,
      );
      expect(decision.allowed, `description: "${description}"`).toBe(true);
    }
  });

  // ─── v0.10: expanded verb allowlist + multi-word descriptions ──

  it('v0.10: allows Agent with newly added action verbs', () => {
    // Real session bugs from PR feedback: these were flagged in v0.9.
    const cases = [
      'compare two retrieval modes head-to-head',
      'audit config drift across all repos',
      'benchmark the new hot path',
      'rewrite the daemon manager to use AbortController',
      'add empty-index warning to co_changes',
      'reduce fps in security/smell scanners',
      'measure token savings across tools',
      'verify the upgrade path for vitest 4',
      'evaluate the candidate weights against the ledger',
      'convert the JSON output to TOON',
      'expand the test matrix to cover python',
      'flip the default to fusion=true',
      'validate the new pin format',
      'inspect the live MCP channel',
      'extract the shared helper out of the plugin',
      'inline the trivial wrapper',
      'flatten the nested community config',
      'harden the bash whitelist',
      'remove the deprecated knob',
      'delete the dead exporter',
      'update node minimum to 22',
      'enable the new fallback path',
      'disable the experimental plugin by default',
      'wire the new metric into the daemon',
      'port the swift plugin from tree-sitter 0.20',
      'patch the regex to allow scoped packages',
      'bump composer to 2.7',
      'rename PluginRegistry to ServiceRegistry',
      'split the god class into 3 modules',
    ];
    for (const description of cases) {
      const decision = runGuard(
        'Agent',
        { subagent_type: 'general-purpose', description },
        sessionId,
        projectDir,
      );
      expect(decision.allowed, `description: "${description}"`).toBe(true);
    }
  });

  it('v0.10: still denies pure-exploration Agent descriptions', () => {
    // Safety-net: must NOT regress the core anti-exploration intent.
    const cases = [
      'explore the auth flow',
      'investigate what foo does',
      'understand how X works',
      'list all files in tools',
      'where is foo defined',
      'how does the indexer pipeline work',
      'research the latest LSP protocol',
    ];
    for (const description of cases) {
      const decision = runGuard(
        'Agent',
        { subagent_type: 'general-purpose', description },
        sessionId,
        projectDir,
      );
      expect(decision.allowed, `description: "${description}"`).toBe(false);
    }
  });

  // ─── v0.10: git stash workflow ─────────────────────────────────

  it('v0.10: allows git stash internals (list/show/pop/push/drop)', () => {
    const cases = [
      'git stash list',
      'git stash show -p stash@{0}',
      'git stash pop',
      'git stash push -m "wip"',
      'git stash drop stash@{1}',
      'git stash save "wip"',
      'git stash apply stash@{2}',
    ];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(true);
    }
  });

  it('v0.10: allows `git show stash@{N}:path.ts` stash extraction', () => {
    const cases = [
      'git show stash@{0}:src/foo.ts',
      'git show stash@{1}:src/server.ts > /tmp/server.ts',
      'git show stash@{2}:packages/foo/bar.ts',
    ];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(true);
    }
  });

  // ─── v0.10: ls/find on non-source dirs (explicit whitelist) ────

  it('v0.10: allows `ls` and `find` on /tmp, /var, ~, coverage/, .trace-mcp/', () => {
    const cases = [
      'ls /tmp/trace-mcp',
      'ls /var/folders',
      'ls /private/tmp',
      'ls ~/.trace-mcp',
      'ls coverage/',
      'ls .trace-mcp/',
      'find /tmp -name "*.json"',
      'find coverage -type f',
    ];
    for (const command of cases) {
      const decision = runGuard('Bash', { command }, sessionId, projectDir);
      expect(decision.allowed, `command: "${command}"`).toBe(true);
    }
  });

  // ─── v0.10: opt-in backoff (silent demotion after N hits) ──────

  it('v0.10: backoff demotes repeated same-category advice to silent', () => {
    // Opt in via env: limit=3 → first 3 hits emit denies, 4th+ silent.
    const decisions: HookDecision[] = [];
    for (let i = 0; i < 5; i++) {
      decisions.push(
        runGuard(
          'Agent',
          { subagent_type: 'general-purpose', description: `understand module ${i}` },
          sessionId,
          projectDir,
          { TRACE_MCP_GUARD_BACKOFF_LIMIT: '3' },
        ),
      );
    }
    expect(decisions[0].allowed).toBe(false);
    expect(decisions[1].allowed).toBe(false);
    expect(decisions[2].allowed).toBe(false);
    // 4th and 5th: silent exit, allowed with no payload.
    expect(decisions[3].allowed).toBe(true);
    expect(decisions[3].reason).toBeUndefined();
    expect(decisions[4].allowed).toBe(true);
  });

  it('v0.10: backoff is off by default (legacy loops keep firing)', () => {
    // No env override → unlimited (the legacy behaviour the suite depends on).
    const decisions: HookDecision[] = [];
    for (let i = 0; i < 6; i++) {
      decisions.push(
        runGuard(
          'Agent',
          { subagent_type: 'general-purpose', description: `understand other ${i}` },
          sessionId,
          projectDir,
        ),
      );
    }
    for (const d of decisions) expect(d.allowed).toBe(false);
  });

  // ─── v0.10: misleading "30s" message removed ───────────────────

  it('v0.10: escalated Read deny no longer promises "within 30s" fallback', () => {
    const file = path.join(projectDir, 'no30s.ts');
    fs.writeFileSync(file, 'export {};');
    runGuard('Read', { file_path: file }, sessionId, projectDir);
    const escalated = runGuard('Read', { file_path: file }, sessionId, projectDir);
    expect(escalated.allowed).toBe(false);
    expect(escalated.context ?? '').not.toContain('within 30s');
    expect(escalated.context ?? '').not.toContain('switch this hook to fallback mode');
    expect(escalated.context ?? '').toContain('fall back to native tools');
  });

  // ─── v0.11: TRACE_MCP_ENFORCE enforcement tier ─────────────────

  it('advisory: overrides strict GUARD_MODE — Read is allowed with hint context', () => {
    // TRACE_MCP_ENFORCE=advisory on top of GUARD_MODE=strict → allow + hint (no hard deny).
    const file = path.join(projectDir, 'enforce-advisory.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'strict',
      TRACE_MCP_ENFORCE: 'advisory',
    });
    expect(decision.allowed).toBe(true);
    // Advisory still surfaces the route recommendation.
    expect(decision.context ?? '').toContain('trace-mcp guard');
    expect(decision.context ?? '').toContain('get_outline');
  });

  it('TRACE_MCP_ENFORCE unset: existing GUARD_MODE=strict behavior unchanged (hard deny)', () => {
    // When TRACE_MCP_ENFORCE is not set, GUARD_MODE=strict continues to hard-deny.
    // This verifies no regression in the default code path.
    const file = path.join(projectDir, 'enforce-default.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'strict',
    });
    // Strict GUARD_MODE with no ENFORCE_TIER override → hard deny.
    expect(decision.allowed).toBe(false);
    expect(decision.reason ?? '').toContain('get_outline');
  });

  it('strict: overrides coach GUARD_MODE — Read on indexed-source code file is hard-denied', () => {
    // TRACE_MCP_ENFORCE=strict on top of GUARD_MODE=coach → hard deny (overrides coach's allow).
    const file = path.join(projectDir, 'enforce-strict.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
      TRACE_MCP_ENFORCE: 'strict',
    });
    expect(decision.allowed).toBe(false);
    // Denial message must name a trace-mcp route to use instead.
    const msg = (decision.reason ?? '') + (decision.context ?? '');
    expect(msg).toMatch(/get_outline|get_symbol|search|find_usages|search_text/);
  });

  it('strict: Grep on code paths is hard-denied (even when coach mode would allow)', () => {
    const decision = runGuard(
      'Grep',
      { pattern: 'myFunc', path: path.join(projectDir, 'src') },
      sessionId,
      projectDir,
      { TRACE_MCP_GUARD_MODE: 'coach', TRACE_MCP_ENFORCE: 'strict' },
    );
    expect(decision.allowed).toBe(false);
    expect(decision.reason ?? '').toMatch(/trace-mcp|search/i);
  });

  it('strict: allows Read with offset (targeted pre-Edit read — always exempt)', () => {
    // Read with offset/limit is a read-before-Edit and must never be blocked,
    // even when strict overrides coach.
    const file = path.join(projectDir, 'pre-edit.ts');
    fs.writeFileSync(file, 'export const x = 1;\nexport const y = 2;\n');
    const decision = runGuard(
      'Read',
      { file_path: file, offset: 1, limit: 10 },
      sessionId,
      projectDir,
      { TRACE_MCP_GUARD_MODE: 'coach', TRACE_MCP_ENFORCE: 'strict' },
    );
    expect(decision.allowed).toBe(true);
  });

  it('strict: allows Read with limit only (no offset)', () => {
    const file = path.join(projectDir, 'pre-edit-limit.ts');
    fs.writeFileSync(file, 'export const z = 3;\n');
    const decision = runGuard('Read', { file_path: file, limit: 5 }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
      TRACE_MCP_ENFORCE: 'strict',
    });
    expect(decision.allowed).toBe(true);
  });

  it('strict: allows Read on non-code files (always exempt)', () => {
    const file = path.join(projectDir, 'config.json');
    fs.writeFileSync(file, '{}');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
      TRACE_MCP_ENFORCE: 'strict',
    });
    expect(decision.allowed).toBe(true);
  });

  it('strict: allows Read on .md files (always exempt)', () => {
    const file = path.join(projectDir, 'README.md');
    fs.writeFileSync(file, '# readme');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
      TRACE_MCP_ENFORCE: 'strict',
    });
    expect(decision.allowed).toBe(true);
  });

  it('strict: allows Read on paths outside project root (not indexed)', () => {
    // A code file that lives in /tmp (outside the indexed repo) must not be blocked.
    const outsideFile = path.join(TMP_BASE, `outside-${Date.now()}.ts`);
    fs.writeFileSync(outsideFile, 'export {};');
    try {
      const decision = runGuard('Read', { file_path: outsideFile }, sessionId, projectDir, {
        TRACE_MCP_GUARD_MODE: 'coach',
        TRACE_MCP_ENFORCE: 'strict',
      });
      expect(decision.allowed).toBe(true);
    } finally {
      fs.rmSync(outsideFile, { force: true });
    }
  });

  it('strict: still allows Read when heartbeat is dead (MCP unavailable)', () => {
    // When trace-mcp is not running, the heartbeat-dead fallback applies first —
    // strict enforcement cannot block when the MCP server is unreachable.
    fs.rmSync(heartbeatFile, { force: true });
    const file = path.join(projectDir, 'strict-fallback.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'strict',
      TRACE_MCP_ENFORCE: 'strict',
    });
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain('not running');
  });

  it('off: completely silent — no JSON output, always allows', () => {
    const file = path.join(projectDir, 'enforce-off.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_ENFORCE: 'off',
    });
    expect(decision.allowed).toBe(true);
    // off must produce no additionalContext, no reason.
    expect(decision.context).toBeUndefined();
    expect(decision.reason).toBeUndefined();
  });

  it('off: Grep is silently allowed', () => {
    const decision = runGuard('Grep', { pattern: 'foo' }, sessionId, projectDir, {
      TRACE_MCP_ENFORCE: 'off',
    });
    expect(decision.allowed).toBe(true);
    expect(decision.context).toBeUndefined();
  });

  it('unknown TRACE_MCP_ENFORCE value does not escalate coach to strict (never hard-blocks on typo)', () => {
    // A typo like "XSTRICT" must not silently upgrade a coach-mode session to
    // hard-deny. Unknown values collapse to empty string → GUARD_MODE governs.
    const file = path.join(projectDir, 'enforce-typo.ts');
    fs.writeFileSync(file, 'export {};');
    const decision = runGuard('Read', { file_path: file }, sessionId, projectDir, {
      TRACE_MCP_GUARD_MODE: 'coach',
      TRACE_MCP_ENFORCE: 'XSTRICT', // typo — must not upgrade to strict
    });
    // coach + unknown ENFORCE → still soft (allow + hint), not hard-deny.
    expect(decision.allowed).toBe(true);
  });

  it('strict: Bash ls on source-tree path is denied', () => {
    const decision = runGuard('Bash', { command: 'ls src/tools/' }, sessionId, projectDir, {
      TRACE_MCP_ENFORCE: 'strict',
    });
    expect(decision.allowed).toBe(false);
    expect(decision.reason ?? '').toMatch(/trace-mcp|get_project_map/i);
  });

  it('advisory: Bash ls on source-tree path is allowed (with hint)', () => {
    const decision = runGuard('Bash', { command: 'ls src/tools/' }, sessionId, projectDir, {
      TRACE_MCP_ENFORCE: 'advisory',
    });
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain('trace-mcp guard');
  });
});

// ─── Guard v2: navigation streak gate (TRA-711) ─────────────────────
//
// TRA-705 measured a light navigation question costing 1.45x more through the
// trace path than a bare grep agent at identical correctness (27/30 vs 27/30);
// the advantage only shows on multi-step work. So the guard must be SILENT on
// an isolated navigation call and only intervene once the session is crawling.
// These tests drive the shipped default (no TRACE_MCP_GUARD_NAV_MIN override),
// which is why they call runGuard with the knob explicitly unset.
describe.skipIf(process.platform === 'win32')('navigation streak gate (TRA-711)', () => {
  const projectDir = path.join(
    TMP_BASE,
    `trace-mcp-navgate-test-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
  );
  let sessionId: string;
  let heartbeatFile: string;

  /** runGuard with the shipped nav-gate default, not the suite-wide override. */
  function nav(
    toolName: string,
    toolInput: Record<string, unknown>,
    extraEnv: Record<string, string> = {},
  ): HookDecision {
    return runGuard(toolName, toolInput, sessionId, projectDir, {
      TRACE_MCP_GUARD_NAV_MIN: '3',
      ...extraEnv,
    });
  }

  function readsDir(): string {
    return path.join(TMP_BASE, `trace-mcp-reads-${sessionId}`);
  }

  beforeEach(() => {
    fs.mkdirSync(projectDir, { recursive: true });
    sessionId = `vitest-nav-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
    heartbeatFile = setHeartbeatAlive(projectDir);
  });

  afterEach(() => {
    if (fs.existsSync(readsDir())) fs.rmSync(readsDir(), { recursive: true, force: true });
    if (fs.existsSync(projectDir)) {
      const real = fs.realpathSync(projectDir);
      for (const p of [
        path.join(TMP_BASE, `trace-mcp-consulted-${projectHash(real)}`),
        path.join(TMP_BASE, `trace-mcp-bypass-${projectHash(real)}`),
        path.join(TMP_BASE, `trace-mcp-status-${projectHash(real)}.json`),
      ]) {
        if (fs.existsSync(p)) fs.rmSync(p, { recursive: true, force: true });
      }
      fs.rmSync(projectDir, { recursive: true, force: true });
    }
    if (fs.existsSync(heartbeatFile)) fs.rmSync(heartbeatFile, { force: true });
  });

  it('stays silent on the first isolated Grep — the measured regression case', () => {
    const decision = nav('Grep', { pattern: 'handleRequest' });
    expect(decision.allowed).toBe(true);
    expect(decision.context).toBeUndefined();
  });

  it('intervenes from the third navigation call in a session', () => {
    expect(nav('Grep', { pattern: 'one' }).allowed).toBe(true);
    expect(nav('Grep', { pattern: 'two' }).allowed).toBe(true);
    const third = nav('Grep', { pattern: 'three' });
    expect(third.allowed).toBe(false);
    expect(third.reason ?? '').toMatch(/trace-mcp/i);
  });

  it('counts navigation attempts across tools, not per tool', () => {
    expect(nav('Grep', { pattern: 'one' }).allowed).toBe(true);
    expect(nav('Glob', { pattern: 'src/**/*.ts' }).allowed).toBe(true);
    expect(nav('Bash', { command: 'grep -rn foo src/' }).allowed).toBe(false);
  });

  it('routes from the FIRST call when a relationship question is flagged', () => {
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(readsDir(), '.nav-force'), '');
    const decision = nav('Grep', { pattern: 'handleRequest' });
    expect(decision.allowed).toBe(false);
    expect(decision.reason ?? '').toMatch(/trace-mcp/i);
  });

  it('resets the streak after a quiet window', () => {
    expect(nav('Grep', { pattern: 'one' }).allowed).toBe(true);
    expect(nav('Grep', { pattern: 'two' }).allowed).toBe(true);
    // Backdate the streak past the window — the next call starts over.
    const streak = path.join(readsDir(), '.nav-streak');
    const stale = Math.floor(Date.now() / 1000) - 600;
    fs.writeFileSync(streak, `2 ${stale}\n`);
    expect(nav('Grep', { pattern: 'three' }, { TRACE_MCP_GUARD_NAV_WINDOW: '300' }).allowed).toBe(
      true,
    );
  });

  it('never gates .env access — that rule is security, not navigation cost', () => {
    const envFile = path.join(projectDir, '.env');
    fs.writeFileSync(envFile, 'SECRET=1');
    const decision = nav('Read', { file_path: envFile });
    expect(decision.allowed).toBe(false);
    expect(decision.reason ?? '').toMatch(/get_env_vars/i);
  });

  it('never gates Agent(Explore) — a 50K-token subagent is not a light lookup', () => {
    const decision = nav('Agent', { subagent_type: 'Explore', description: 'look around' });
    expect(decision.allowed).toBe(false);
    expect(decision.reason ?? '').toMatch(/Agent\(Explore\)/);
  });
});

/**
 * StateEngine discovery hint (TRA-763). The trace_state_* tools are off the
 * default `minimal` preset because TRA-724 measured them losing below ~turn
 * 28 — which also makes them unreachable in the long sessions where the same
 * measurement puts them 33-69% ahead. The guard closes that gap with one
 * advisory nudge, so what matters is that it fires exactly once and only past
 * the threshold.
 */
describe.skipIf(process.platform === 'win32')('guard StateEngine hint (TRA-763)', () => {
  const projectDir = path.join(TMP_BASE, `trace-mcp-state-hint-${Date.now()}`);
  let sessionId: string;

  beforeEach(() => {
    fs.mkdirSync(projectDir, { recursive: true });
    sessionId = `vitest-state-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
    setHeartbeatAlive(projectDir);
  });

  afterEach(() => {
    const readsDir = path.join(TMP_BASE, `trace-mcp-reads-${sessionId}`);
    if (fs.existsSync(readsDir)) fs.rmSync(readsDir, { recursive: true, force: true });
    if (fs.existsSync(projectDir)) {
      const real = fs.realpathSync(projectDir);
      fs.rmSync(path.join(TMP_BASE, `trace-mcp-alive-${projectHash(real)}`), { force: true });
      fs.rmSync(projectDir, { recursive: true, force: true });
    }
  });

  /** One ordinary, non-navigational Bash call — silent unless the hint fires. */
  function call(extraEnv: Record<string, string> = {}): HookDecision {
    return runGuard('Bash', { command: 'echo hi' }, sessionId, projectDir, {
      TRACE_MCP_STATE_HINT_TURNS: '3',
      ...extraEnv,
    });
  }

  it('stays silent below the threshold and nudges once at it', () => {
    expect(call().context).toBeUndefined();
    expect(call().context).toBeUndefined();

    const hinted = call();
    expect(hinted.allowed).toBe(true);
    expect(hinted.context ?? '').toMatch(/load_tools/);
    expect(hinted.context ?? '').toMatch(/trace_state_init/);

    // One shot: the next calls are silent again.
    expect(call().context).toBeUndefined();
    expect(call().context).toBeUndefined();
  });

  it('says nothing when the session already advertises the state tools', () => {
    for (let i = 0; i < 5; i++) {
      expect(call({ TRACE_MCP_PRESET: 'state' }).context).toBeUndefined();
    }
  });

  it('falls back to the default threshold when the knob is not a number', () => {
    // Under `set -u` a non-numeric value inside (( )) aborts the hook with no
    // JSON on stdout, which fails open for every remaining guarded call in the
    // session — a typo in the knob must not disable the guard.
    for (let i = 0; i < 3; i++) {
      expect(call({ TRACE_MCP_STATE_HINT_TURNS: 'not-a-number' }).context).toBeUndefined();
    }
    // The default (30) is in force, so the guard is still routing: a
    // navigational call is still denied.
    const nav = runGuard('Grep', { pattern: 'foo', glob: '*.ts' }, sessionId, projectDir, {
      TRACE_MCP_STATE_HINT_TURNS: 'not-a-number',
    });
    expect(nav.allowed).toBe(false);
  });

  it('is disabled by setting the threshold to zero', () => {
    for (let i = 0; i < 5; i++) {
      expect(call({ TRACE_MCP_STATE_HINT_TURNS: '0' }).context).toBeUndefined();
    }
  });
});

// The server hashes the root the MCP CLIENT launched it with; this hook hashed
// its own cwd. Any `cd` into a subdirectory — a checked-out repo, a monorepo
// package — made the two disagree, so the guard called a live session dead and
// waved Read/Grep through: the exact fallback trace-mcp exists to replace.
// Reproduced on the maintainer's machine, mid-session, against a server the
// same instant `claude mcp list` reported as connected (TRA-1088).
describe.skipIf(process.platform === 'win32')('guard: sentinel lookup from a subdirectory', () => {
  const projectDir = path.join(
    TMP_BASE,
    `trace-mcp-guard-subdir-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
  );
  const nested = path.join(projectDir, 'packages', 'app');
  let sessionId: string;
  let heartbeatFile: string;

  beforeEach(() => {
    fs.mkdirSync(nested, { recursive: true });
    sessionId = `vitest-sub-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
    // Live server, rooted at the session root the client launched — nothing
    // ever writes a sentinel for the nested directory.
    heartbeatFile = setHeartbeatAlive(projectDir);
  });

  afterEach(() => {
    if (stateStatusDir && fs.existsSync(stateStatusDir)) {
      fs.rmSync(stateStatusDir, { recursive: true, force: true });
    }
    const readsDir = path.join(TMP_BASE, `trace-mcp-reads-${sessionId}`);
    if (fs.existsSync(readsDir)) fs.rmSync(readsDir, { recursive: true, force: true });
    if (fs.existsSync(heartbeatFile)) fs.rmSync(heartbeatFile, { force: true });
    if (fs.existsSync(projectDir)) fs.rmSync(projectDir, { recursive: true, force: true });
  });

  it('keeps routing from a nested dir served by the session root', () => {
    const decision = runGuard('Grep', { pattern: 'foo', glob: '*.ts' }, sessionId, nested, {
      TRACE_MCP_GUARD_NAV_MIN: '1',
    });
    expect(decision.context ?? '').not.toContain('no heartbeat sentinel');
    expect(decision.allowed).toBe(false);
  });

  // Found in review of #1062. `startHeartbeat` writes a sentinel for whatever
  // cwd it was handed, with no isDangerousProjectRoot gate, so a server started
  // from $HOME or / leaves a live one there. Those sit on the walk of every
  // path below them, so honouring one would force-deny Read/Grep across the
  // whole machine with nothing behind it — worse than the bug being fixed.
  it('ignores a sentinel on a shared ancestor like $HOME or /', () => {
    fs.rmSync(heartbeatFile, { force: true });
    const shared = [os.homedir(), '/', '/tmp', TMP_BASE];
    const planted = shared.map((dir) => {
      const f = path.join(TMP_BASE, `trace-mcp-alive-${projectHash(dir)}`);
      fs.writeFileSync(f, String(Date.now()));
      return f;
    });
    try {
      const decision = runGuard('Grep', { pattern: 'foo', glob: '*.ts' }, sessionId, nested, {
        TRACE_MCP_GUARD_NAV_MIN: '1',
      });
      expect(decision.allowed).toBe(true);
      expect(decision.context ?? '').toContain('no heartbeat sentinel');
    } finally {
      for (const f of planted) fs.rmSync(f, { force: true });
    }
  });

  // Also found in review of #1062. Stopping on the first match regardless of
  // freshness re-admits the bug: a package once opened as its own project keeps
  // a sentinel, and once it goes stale it would mask the live monorepo root one
  // level up.
  it('walks past a stale sentinel to a live one further up', () => {
    const staleFile = path.join(
      TMP_BASE,
      `trace-mcp-alive-${projectHash(fs.realpathSync(nested))}`,
    );
    fs.writeFileSync(staleFile, String(Date.now()));
    const past = new Date(Date.now() - 120_000);
    fs.utimesSync(staleFile, past, past);
    try {
      const decision = runGuard('Grep', { pattern: 'foo', glob: '*.ts' }, sessionId, nested, {
        TRACE_MCP_GUARD_NAV_MIN: '1',
      });
      expect(decision.context ?? '').not.toContain('stale');
      expect(decision.allowed).toBe(false);
    } finally {
      fs.rmSync(staleFile, { force: true });
    }
  });

  // The nearest stale match is still used when nothing fresher exists, so the
  // staleness diagnostic stays reachable instead of collapsing to "not running".
  it('falls back to the nearest stale sentinel when nothing is live', () => {
    fs.rmSync(heartbeatFile, { force: true });
    const staleFile = path.join(
      TMP_BASE,
      `trace-mcp-alive-${projectHash(fs.realpathSync(nested))}`,
    );
    fs.writeFileSync(staleFile, String(Date.now()));
    const past = new Date(Date.now() - 120_000);
    fs.utimesSync(staleFile, past, past);
    try {
      const decision = runGuard('Grep', { pattern: 'foo', glob: '*.ts' }, sessionId, nested, {
        TRACE_MCP_GUARD_NAV_MIN: '1',
      });
      expect(decision.allowed).toBe(true);
      expect(decision.context ?? '').toContain('stale');
    } finally {
      fs.rmSync(staleFile, { force: true });
    }
  });

  it('still reports a dead server when no ancestor has a sentinel', () => {
    fs.rmSync(heartbeatFile, { force: true });
    const decision = runGuard('Grep', { pattern: 'foo', glob: '*.ts' }, sessionId, nested, {
      TRACE_MCP_GUARD_NAV_MIN: '1',
    });
    expect(decision.allowed).toBe(true);
    expect(decision.context ?? '').toContain('no heartbeat sentinel');
  });
});

describe.skipIf(process.platform === 'win32')(
  'guard unresolvable-session fallback (TRA-1791)',
  () => {
    const projectDir = path.join(
      TMP_BASE,
      `trace-mcp-guard-unres-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
    );
    let sessionId: string;
    let heartbeatFile: string;

    beforeEach(() => {
      fs.mkdirSync(projectDir, { recursive: true });
      sessionId = `vitest-unres-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
      heartbeatFile = setHeartbeatAlive(projectDir);
      // A daemon file leaked by another test would arm the fallback here.
      removeDaemonStatus();
    });

    afterEach(() => {
      removeDaemonStatus();
      const readsDir = path.join(TMP_BASE, `trace-mcp-reads-${sessionId}`);
      if (fs.existsSync(readsDir)) fs.rmSync(readsDir, { recursive: true, force: true });
      if (fs.existsSync(projectDir)) {
        const real = fs.realpathSync(projectDir);
        const consultedDir = path.join(TMP_BASE, `trace-mcp-consulted-${projectHash(real)}`);
        if (fs.existsSync(consultedDir)) fs.rmSync(consultedDir, { recursive: true, force: true });
        fs.rmSync(projectDir, { recursive: true, force: true });
      }
      if (heartbeatFile && fs.existsSync(heartbeatFile)) fs.rmSync(heartbeatFile, { force: true });
    });

    function codeFile(name: string): string {
      const file = path.join(projectDir, name);
      fs.writeFileSync(file, 'export const x = 1;');
      return file;
    }

    function readCode(file: string): HookDecision {
      return runGuard('Read', { file_path: file }, sessionId, projectDir);
    }

    it('keeps the first denies strict while daemon telemetry is fresh', () => {
      writeDaemonStatus(freshDaemonPayload());
      const file = codeFile('unres1.ts');
      const first = readCode(file);
      expect(first.allowed).toBe(false);
      expect(first.reason).toContain('get_outline');
      const second = readCode(file);
      expect(second.allowed).toBe(false);
      expect(second.reason).toContain('BLOCKED');
    });

    it('allows with warning from the third deny while telemetry is fresh', () => {
      writeDaemonStatus(freshDaemonPayload());
      const file = codeFile('unres2.ts');
      expect(readCode(file).allowed).toBe(false);
      expect(readCode(file).allowed).toBe(false);
      const third = readCode(file);
      expect(third.allowed).toBe(true);
      expect(third.context ?? '').toContain('cannot resolve a project');
      expect(third.context ?? '').toContain("hinted root '/'");
    });

    it('stays strict when the daemon telemetry is stale', () => {
      writeDaemonStatus(
        freshDaemonPayload({
          last_unresolvable_at: new Date(Date.now() - 3_600_000).toISOString(),
        }),
      );
      const file = codeFile('unres3.ts');
      for (let i = 0; i < 3; i += 1) {
        expect(readCode(file).allowed).toBe(false);
      }
    });

    it('stays strict when the daemon writes no telemetry at all', () => {
      const file = codeFile('unres4.ts');
      expect(readCode(file).allowed).toBe(false);
      expect(readCode(file).allowed).toBe(false);
      expect(readCode(file).allowed).toBe(false);
    });

    it('ignores malformed daemon telemetry', () => {
      const dir = stateStatusDir;
      if (!dir) throw new Error('test setup must isolate TRACE_MCP_DATA_DIR');
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(path.join(dir, 'trace-mcp-daemon.json'), '{not json');
      const file = codeFile('unres5.ts');
      const decision = readCode(file);
      expect(decision.allowed).toBe(false);
      expect(decision.reason).toContain('get_outline');
    });

    it('latches the session usable after telemetry goes quiet, and heals on markers', () => {
      writeDaemonStatus(freshDaemonPayload());
      const file = codeFile('unres6.ts');
      expect(readCode(file).allowed).toBe(false);
      expect(readCode(file).allowed).toBe(false);
      expect(readCode(file).allowed).toBe(true);
      // The daemon goes quiet (e.g. the agent stopped calling trace tools):
      // the latched session stays usable instead of re-blocking.
      removeDaemonStatus();
      const fourth = readCode(file);
      expect(fourth.allowed).toBe(true);
      expect(fourth.context ?? '').toContain('cannot reach a project');
      // A consultation marker proves the channel healed: silent marker path resumes.
      writeConsultationMarker(projectDir, 'unres6.ts');
      const fifth = readCode(file);
      expect(fifth.allowed).toBe(true);
      expect(fifth.context ?? '').toBe('');
    });

    it('does not trip when markers already exist', () => {
      writeDaemonStatus(freshDaemonPayload());
      const file = codeFile('unres7.ts');
      writeConsultationMarker(projectDir, 'unres7.ts');
      const decision = readCode(file);
      expect(decision.allowed).toBe(true);
      expect(decision.context ?? '').toBe('');
    });
  },
);

// ─── Claude Code forcing profile (benchmark follow-up) ──────────────
//
// A fresh Claude Code plugin install ran the guard in `coach` (never denied),
// with the navigation gate at 3 (first two native calls free) and a Bash
// classifier blind to repo-root `grep ... . --exclude-dir=.git`. These tests
// pin the forcing defaults: enforce from the FIRST native call, close the
// exclude-dir leak, protect guard state, and run the one-shot pack flow.
describe.skipIf(process.platform === 'win32')('Claude Code forcing defaults', () => {
  const projectDir = path.join(
    TMP_BASE,
    `trace-mcp-forcing-test-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
  );
  let sessionId: string;
  let heartbeatFile: string;

  function readsDir(): string {
    return path.join(TMP_BASE, `trace-mcp-reads-${sessionId}`);
  }

  /** runGuard with the shipped nav default (empty env var → `${VAR:-1}`). */
  function forcing(
    toolName: string,
    toolInput: Record<string, unknown>,
    extraEnv: Record<string, string> = {},
  ): HookDecision {
    return runGuard(toolName, toolInput, sessionId, projectDir, {
      TRACE_MCP_GUARD_NAV_MIN: '',
      ...extraEnv,
    });
  }

  beforeEach(() => {
    fs.mkdirSync(path.join(projectDir, 'src'), { recursive: true });
    fs.writeFileSync(path.join(projectDir, 'src', 'demo.ts'), 'export const demoFunc = () => 1;\n');
    fs.writeFileSync(path.join(projectDir, 'README.md'), '# demo\n');
    sessionId = `vitest-forcing-${Date.now()}-${Math.random().toString(36).slice(2, 10)}`;
    heartbeatFile = setHeartbeatAlive(projectDir);
  });

  afterEach(() => {
    if (fs.existsSync(readsDir())) fs.rmSync(readsDir(), { recursive: true, force: true });
    if (fs.existsSync(projectDir)) {
      const real = fs.realpathSync(projectDir);
      fs.rmSync(path.join(TMP_BASE, `trace-mcp-consulted-${projectHash(real)}`), {
        recursive: true,
        force: true,
      });
      fs.rmSync(path.join(TMP_BASE, `trace-mcp-bypass-${projectHash(real)}`), { force: true });
      fs.rmSync(projectDir, { recursive: true, force: true });
    }
    if (fs.existsSync(heartbeatFile)) fs.rmSync(heartbeatFile, { force: true });
  });

  it('denies the FIRST native code Read (nav gate defaults to 1, not 3)', () => {
    const file = path.join(projectDir, 'src', 'demo.ts');
    const decision = forcing('Read', { file_path: file });
    expect(decision.allowed).toBe(false);
    expect(decision.reason ?? '').toMatch(/get_outline|trace-mcp/i);
  });

  it('denies the FIRST Bash cat/grep on code (no free native calls)', () => {
    expect(forcing('Bash', { command: 'cat src/demo.ts' }).allowed).toBe(false);
    expect(forcing('Bash', { command: 'grep -rn demoFunc src' }).allowed).toBe(false);
  });

  it('still allows docs/config reads and non-code searches', () => {
    expect(forcing('Read', { file_path: path.join(projectDir, 'README.md') }).allowed).toBe(true);
    expect(forcing('Bash', { command: "grep -rn 'TODO' docs/" }).allowed).toBe(true);
    expect(forcing('Bash', { command: 'find . -name "*.md"' }).allowed).toBe(true);
  });

  it('closes the --exclude-dir repo-root grep leak (the exact Claude shape)', () => {
    const command = 'grep -rnI "demoFunc" . --exclude-dir=.git --exclude-dir=.trace-mcp';
    const decision = forcing('Bash', { command });
    expect(decision.allowed).toBe(false);
    expect(decision.reason ?? '').toMatch(/trace-mcp|shell commands/i);
    // Variants without the trailing flags and with rg also deny.
    expect(forcing('Bash', { command: 'grep -rn demoFunc .' }).allowed).toBe(false);
    expect(forcing('Bash', { command: 'rg -n demoFunc . --glob "!.git"' }).allowed).toBe(false);
    // A repo-root search scoped to a non-source dir stays allowed.
    expect(forcing('Bash', { command: 'grep -rn TODO ./docs' }).allowed).toBe(true);
  });

  it('allows read-only shell access to docs/config and only non-code files in source dirs', () => {
    const allowed = [
      'cat config/app.yaml',
      'grep -rn db config/',
      "grep -rn 'TODO' docs/",
      'find . -name "*.md"',
      'cat templates/page.yaml',
      'cat templates/page.html',
      'cat public/robots.txt',
      'grep -rn x public/robots.txt',
      'grep -rn TODO . --include="*.md"',
      'rg -n TODO . -g "*.md"',
      'grep -rn key src/ --include="*.json"',
      'rg -n flow src/ -g "*.yaml"',
    ];
    for (const command of allowed) {
      const decision = forcing('Bash', { command });
      expect(decision.allowed, `command should stay allowed: ${command}`).toBe(true);
    }
    // Code behind a source dir with an extension is still denied.
    expect(forcing('Bash', { command: 'cat templates/page.blade.php' }).allowed).toBe(false);
    expect(forcing('Bash', { command: 'grep -rn foo templates' }).allowed).toBe(false);
    // A non-code extension mentioned anywhere must not clear a scan that
    // still targets code: source dir + README, or repo root with a negated glob.
    expect(forcing('Bash', { command: 'grep -rn foo src/ README.md' }).allowed).toBe(false);
    expect(forcing('Bash', { command: 'grep -rn foo src README.md' }).allowed).toBe(false);
    expect(forcing('Bash', { command: 'rg -n foo . -g "!*.md"' }).allowed).toBe(false);
    expect(forcing('Bash', { command: 'rg -n foo . --glob "!*.html"' }).allowed).toBe(false);
    expect(forcing('Bash', { command: 'grep -rn foo src/README.md src/app.ts' }).allowed).toBe(
      false,
    );
  });

  it('blocks Write/Edit of .trace-mcp guard state but allows normal edits', () => {
    const guardFile = path.join(projectDir, '.trace-mcp', 'guard-mode');
    expect(forcing('Write', { file_path: guardFile, content: 'off\n' }).allowed).toBe(false);
    expect(
      forcing('Edit', { file_path: guardFile, old_string: 'x', new_string: 'y' }).allowed,
    ).toBe(false);
    expect(
      forcing('Write', { file_path: path.join(projectDir, 'src', 'new.ts'), content: 'x' }).allowed,
    ).toBe(true);
  });

  it('blocks shell writes to .trace-mcp/guard-mode', () => {
    expect(forcing('Bash', { command: 'echo coach > .trace-mcp/guard-mode' }).allowed).toBe(false);
    expect(forcing('Bash', { command: 'rm -f .trace-mcp/guard-mode' }).allowed).toBe(false);
  });

  it('gives every pack the full budget ceiling and forces JSON output', () => {
    const decision = forcing('mcp__trace__get_task_context', {
      task: 'fix clamp',
      mode: 'pack',
      token_budget: 4000,
      output_format: 'markdown',
    });
    expect(decision.updatedInput).toMatchObject({
      mode: 'pack',
      token_budget: 14000,
      output_format: 'json',
    });
  });

  it('leaves a non-pack get_task_context call untouched', () => {
    const decision = forcing('mcp__trace__get_task_context', { task: 'explain auth' });
    expect(decision.allowed).toBe(true);
    expect(decision.updatedInput).toBeUndefined();
  });

  it('after a delivered pack uses one unified classification-independent note', () => {
    // No .pack-kind is written any more; a stale one from an older build must
    // not change the message. A question ("explain how add and delete work",
    // "explain the create and update flows") and an edit both get the same
    // note: answer from the pack OR call verify_patch, which stays allowed.
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(readsDir(), '.pack-done'), '');
    fs.writeFileSync(path.join(readsDir(), '.pack-kind'), 'answer\n');

    const unified = (decision: { reason?: string }) => {
      expect(decision.reason ?? '').toContain(
        'Question: if the pack holds the code that answers it, answer now',
      );
      expect(decision.reason ?? '').toContain('verify_patch({pack_id, patch, apply_on_pass:true})');
      expect(decision.reason ?? '').toContain('it may edit any project file');
    };

    // Three lookups pass without a reminder. Native ones never reach secrets:
    // no globs, no directories, no non-code files.
    expect(forcing('Read', { file_path: path.join(projectDir, 'src', 'demo.ts') }).allowed).toBe(
      true,
    );
    expect(forcing('mcp__trace__find_usages', { fqn: 'demo' }).allowed).toBe(true);
    expect(forcing('mcp__trace__get_outline', { path: 'src/demo.ts' }).allowed).toBe(true);

    // verify_patch stays open in both cases (question or edit).
    expect(
      forcing('mcp__trace__verify_patch', { pack_id: '0123456789abcdef', patch: {} }).allowed,
    ).toBe(true);

    // Then one reminder, after which the latch opens: retrieval can miss, and an
    // agent locked to the wrong pack gives up on the task.
    const fourth = forcing('mcp__trace__search', { query: 'demo' });
    expect(fourth.allowed).toBe(false);
    unified(fourth);
    expect(forcing('mcp__trace__search', { query: 'demo' }).allowed).toBe(true);
    expect(fs.existsSync(path.join(readsDir(), '.pack-done'))).toBe(false);
  });

  it.each([
    ['Bash', { command: 'npm test' }],
    ['Grep', { pattern: 'KEY', path: '.env' }],
    ['Glob', { pattern: '**/*' }],
    ['mcp__trace__batch', { calls: [] }],
    ['mcp__trace__get_task_context', { task: 'x', mode: 'pack' }],
  ])('reminds once after a pack on %s', (tool, input) => {
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(readsDir(), '.pack-done'), '0123456789abcdef\n');
    const first = forcing(tool, input);
    expect(first.allowed).toBe(false);
    expect(first.reason ?? '').toContain('Pack delivered');
    expect(forcing(tool, input).reason ?? '').not.toContain('Pack delivered');
  });

  it('an open latch still leaves the secret rules in force', () => {
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(projectDir, '.env'), 'KEY=1\n');
    fs.writeFileSync(path.join(readsDir(), '.pack-done'), '0123456789abcdef\n');
    for (let i = 0; i < 3; i++) {
      expect(forcing('Read', { file_path: path.join(projectDir, '.env') }).allowed).toBe(false);
    }
  });

  it('after an applied verify_patch: reminds once, then lets the rest of the task continue', () => {
    fs.mkdirSync(readsDir(), { recursive: true });
    fs.writeFileSync(path.join(readsDir(), '.verify-applied'), '');

    const read = forcing('Read', { file_path: path.join(projectDir, 'src', 'demo.ts') });
    expect(read.allowed).toBe(false);
    expect(read.reason ?? '').toMatch(/STOP/);

    expect(forcing('mcp__trace__search', { query: 'demo' }).allowed).toBe(true);
    expect(fs.existsSync(path.join(readsDir(), '.verify-applied'))).toBe(false);

    expect(
      forcing('mcp__trace__verify_patch', { pack_id: '0123456789abcdef', patch: {} }).allowed,
    ).toBe(true);
  });
});
