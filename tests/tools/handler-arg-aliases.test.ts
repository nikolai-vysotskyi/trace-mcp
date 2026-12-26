/**
 * Regression tests for the argument-shape bugs a Codex benchmark surfaced.
 *
 * `batch` dispatches tool handlers directly, bypassing each tool's zod
 * schema, so `scan_security` and `register_edit` must tolerate the alias
 * shapes models actually send (`{path}`, `{file, path}`, `{files}`, …):
 *
 *  - `scan_security` crashed in `resolveRules` when `rules` was undefined
 *    (`Cannot read properties of undefined (reading 'includes')`) — 6/6
 *    benchmark calls failed that way.
 *  - `register_edit` threw `TypeError` reading `paths[1]` on `{file, path}` —
 *    3/3 benchmark calls failed.
 */
import { execFileSync } from 'node:child_process';
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import type { ServerContext } from '../../src/server/types.js';
import { baseCtx } from '../../src/tools/register/__tests__/_capture-tools.js';
import { registerCoreTools } from '../../src/tools/register/core.js';
import { registerGitTools } from '../../src/tools/register/git.js';
import { registerQualityTools } from '../../src/tools/register/quality.js';
import { normalizeSecurityRules } from '../../src/tools/quality/security-scan.js';
import { createTestStore } from '../test-utils.js';
import { collectRegisterEditPaths } from '../../src/tools/register/core.js';
import type { Store } from '../../src/db/store.js';

type ToolHandler = (args: Record<string, unknown>) => Promise<{
  content: Array<{ type: string; text: string }>;
  isError?: boolean;
}>;

/** Capture a tool's real handler by standing in for the McpServer. */
function captureHandlers(register: (server: never) => void): Map<string, ToolHandler> {
  const handlers = new Map<string, ToolHandler>();
  const server = {
    tool: (name: string, _desc: string, _schema: unknown, handler: ToolHandler) => {
      handlers.set(name, handler);
    },
    resource: () => undefined,
    prompt: () => undefined,
  };
  register(server as never);
  return handlers;
}

function parse(result: { content: Array<{ text: string }> }): Record<string, unknown> {
  return JSON.parse(result.content[0].text) as Record<string, unknown>;
}

describe('scan_security — legacy argument shapes', () => {
  const dir = path.join(tmpdir(), `trace-mcp-scan-args-${process.pid}`);
  let store: Store;
  let handler: ToolHandler;

  beforeEach(() => {
    rmSync(dir, { recursive: true, force: true });
    mkdirSync(path.join(dir, 'src'), { recursive: true });
    writeFileSync(
      path.join(dir, 'src/route.ts'),
      'function h(req: any) {\n  db.query(`SELECT * FROM u WHERE id = ${req.params.id}`);\n}\n',
    );
    writeFileSync(path.join(dir, 'src/util.ts'), 'export const answer = 42;\n');
    store = createTestStore();
    store.insertFile('src/route.ts', 'typescript', 'h1', 100);
    store.insertFile('src/util.ts', 'typescript', 'h2', 30);
    handler = captureHandlers((server) => {
      const ctx = baseCtx({
        store,
        projectRoot: dir,
        j: (v: unknown) => JSON.stringify(v),
      }) as unknown as ServerContext;
      registerGitTools(server, ctx);
    }).get('scan_security')!;
    expect(handler).toBeDefined();
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  it('normalizeSecurityRules accepts valid names and drops invalid ones', () => {
    expect(normalizeSecurityRules(undefined)).toEqual([]);
    expect(normalizeSecurityRules('')).toEqual([]);
    expect(normalizeSecurityRules(['not_a_rule'])).toEqual([]);
    expect(normalizeSecurityRules('sql_injection, xss')).toEqual(['sql_injection', 'xss']);
    expect(normalizeSecurityRules(['all'])).toEqual(['all']);
  });

  it('{path} with no rules scans that file instead of crashing', async () => {
    const res = await handler({ path: 'src/route.ts' });
    expect(res.isError).toBeFalsy();
    const data = parse(res);
    expect(data.files_scanned).toBe(1);
    const findings = data.findings as Array<{ rule_id: string; file: string }>;
    expect(findings.some((f) => f.rule_id === 'CWE-89' && f.file === 'src/route.ts')).toBe(true);
  });

  it('undefined rules + scope:"changed" with an explicit file_path scans that file', async () => {
    const res = await handler({ file_path: 'src/route.ts', scope: 'changed' });
    expect(res.isError).toBeFalsy();
    expect(parse(res).files_scanned).toBeGreaterThanOrEqual(1);
  });

  it('scope:"changed" with no changed files scans nothing and warns (never widens to whole project)', async () => {
    // Non-git dir → gitChangedFiles returns []. Previously the restriction
    // was dropped and the whole project was scanned, so findings from
    // untouched files looked like findings on the change.
    const res = await handler({ scope: 'changed' });
    expect(res.isError).toBeFalsy();
    const data = parse(res);
    expect(data.files_scanned).toBe(0);
    expect(data.findings).toEqual([]);
    const warnings = data._warnings as string[];
    expect(Array.isArray(warnings)).toBe(true);
    expect(warnings.some((w) => w.includes('no git-changed files'))).toBe(true);
  });

  it('{file, files, scope:"file"} restricts the scan to those files', async () => {
    const res = await handler({ file: 'src/util.ts', files: ['src/route.ts'], scope: 'file' });
    expect(res.isError).toBeFalsy();
    expect(parse(res).files_scanned).toBe(2);
  });

  it('rules as a comma-separated string is accepted', async () => {
    const res = await handler({ path: 'src/route.ts', rules: 'sql_injection' });
    expect(res.isError).toBeFalsy();
    const findings = parse(res).findings as Array<{ rule_id: string }>;
    expect(findings.every((f) => f.rule_id === 'CWE-89')).toBe(true);
  });
});

describe('scan_security — scope:"changed" on a clean git worktree', () => {
  const dir = path.join(tmpdir(), `trace-mcp-scan-git-${process.pid}`);
  let store: Store;
  let handler: ToolHandler;

  const git = (args: string[]) =>
    execFileSync('git', ['-C', dir, ...args], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
      env: {
        ...process.env,
        GIT_AUTHOR_NAME: 'Test',
        GIT_AUTHOR_EMAIL: 'test@test.com',
        GIT_COMMITTER_NAME: 'Test',
        GIT_COMMITTER_EMAIL: 'test@test.com',
        GIT_CONFIG_NOSYSTEM: '1',
      },
    });

  beforeEach(() => {
    rmSync(dir, { recursive: true, force: true });
    mkdirSync(path.join(dir, 'src'), { recursive: true });
    writeFileSync(
      path.join(dir, 'src/route.ts'),
      'function h(req: any) {\n  db.query(`SELECT * FROM u WHERE id = ${req.params.id}`);\n}\n',
    );
    git(['init', '-q']);
    git(['add', '.']);
    git(['commit', '-q', '-m', 'init']);
    store = createTestStore();
    store.insertFile('src/route.ts', 'typescript', 'h1', 100);
    handler = captureHandlers((server) => {
      const ctx = baseCtx({
        store,
        projectRoot: dir,
        j: (v: unknown) => JSON.stringify(v),
      }) as unknown as ServerContext;
      registerGitTools(server, ctx);
    }).get('scan_security')!;
    expect(handler).toBeDefined();
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
  });

  it('scans nothing with a warning when the worktree is clean, then the modified file after an edit', async () => {
    const clean = await handler({ scope: 'changed' });
    expect(clean.isError).toBeFalsy();
    const cleanData = parse(clean);
    expect(cleanData.files_scanned).toBe(0);
    expect(cleanData.findings).toEqual([]);
    expect((cleanData._warnings as string[]).some((w) => w.includes('no git-changed files'))).toBe(
      true,
    );

    // Now change the tracked file: scope:"changed" must scan exactly that file.
    writeFileSync(
      path.join(dir, 'src/route.ts'),
      'function h(req: any) {\n  db.query(`SELECT * FROM u WHERE id = ${req.params.id}`);\n}\n// touched\n',
    );
    const dirty = await handler({ scope: 'changed' });
    const dirtyData = parse(dirty);
    expect(dirtyData.files_scanned).toBe(1);
    expect(
      (dirtyData.findings as Array<{ rule_id: string; file: string }>).some(
        (f) => f.rule_id === 'CWE-89' && f.file === 'src/route.ts',
      ),
    ).toBe(true);
    expect((dirtyData._warnings as string[] | undefined) ?? []).toEqual([]);
  });
});

describe('check_quality_gates — no gates / scope advisory', () => {
  let handler: ToolHandler;

  beforeEach(() => {
    const store = createTestStore();
    handler = captureHandlers((server) => {
      const ctx = baseCtx({
        store,
        projectRoot: '/proj',
        j: (v: unknown) => JSON.stringify(v),
        jh: (_t: string, v: unknown) => JSON.stringify(v),
      }) as unknown as ServerContext;
      registerQualityTools(server, ctx);
    }).get('check_quality_gates')!;
    expect(handler).toBeDefined();
  });

  it('returns NO_GATES_CONFIGURED with a warning that names use_default_gates', async () => {
    const res = await handler({ scope: 'project' });
    const data = parse(res);
    expect((data.summary as { result: string }).result).toBe('NO_GATES_CONFIGURED');
    const warnings = data._warnings as string[];
    expect(warnings[0]).toContain('use_default_gates');
  });

  it('scope:"changed" is advisory: warns that gates run project-wide, no silent ignore', async () => {
    const res = await handler({ scope: 'changed', use_default_gates: true });
    expect(res.isError).toBeFalsy();
    const data = parse(res);
    expect(data._defaults_used).toBe(true);
    const warnings = data._warnings as string[];
    expect(warnings.some((w) => w.includes('whole project'))).toBe(true);
  });

  it('scope:"project" adds no scope advisory', async () => {
    const res = await handler({ scope: 'project', use_default_gates: true });
    const warnings = (parse(res)._warnings as string[]) ?? [];
    expect(warnings.some((w) => w.includes('whole project'))).toBe(false);
  });
});

describe('register_edit — legacy argument shapes', () => {
  let handler: ToolHandler;

  beforeEach(() => {
    handler = captureHandlers((server) => {
      const ctx = baseCtx({
        projectRoot: '/proj',
        j: (v: unknown) => JSON.stringify(v),
        jh: (_t: string, v: unknown) => JSON.stringify(v),
        // Short-circuit reindexing: the handler returns guardPath's response
        // unchanged, which is enough to observe which path was normalized.
        guardPath: (p: string) => ({
          content: [{ type: 'text' as const, text: `blocked:${p}` }],
          isError: true,
        }),
      }) as unknown as ServerContext;
      registerCoreTools(server, ctx);
    }).get('register_edit')!;
    expect(handler).toBeDefined();
  });

  it('collectRegisterEditPaths accepts file/path/filePath/files/edits and dedups', () => {
    expect(collectRegisterEditPaths({ file: 'a.ts', path: 'a.ts' })).toEqual(['a.ts']);
    expect(collectRegisterEditPaths({ file_path: 'a.ts', filePath: 'b.ts' })).toEqual([
      'a.ts',
      'b.ts',
    ]);
    expect(collectRegisterEditPaths({ files: ['a.ts', ' b.ts '] })).toEqual(['a.ts', 'b.ts']);
    expect(
      collectRegisterEditPaths({ edits: [{ file: 'c.ts' }, { path: 'd.ts' }, 'e.ts'] }),
    ).toEqual(['c.ts', 'd.ts', 'e.ts']);
    expect(collectRegisterEditPaths({})).toEqual([]);
  });

  it('a string files/edits value is ONE path, not iterated character by character', () => {
    // batch bypasses zod, so `files: "src/a.ts"` reaches the normalizer as a
    // string; iterating it reindexed "s", "r", "c", "/", … instead of the file.
    expect(collectRegisterEditPaths({ files: 'src/a.ts' })).toEqual(['src/a.ts']);
    expect(collectRegisterEditPaths({ edits: 'src/a.ts' })).toEqual(['src/a.ts']);
    // Non-string junk entries in the arrays are skipped, not thrown on.
    expect(
      collectRegisterEditPaths({ files: [null, 'src/a.ts', 7] as unknown as string[] }),
    ).toEqual(['src/a.ts']);
  });

  it('{files: "src/a.ts"} / {edits: "src/b.ts"} from batch reindex the named file', async () => {
    const res = await handler({ files: 'src/a.ts' });
    expect(res.isError).toBe(true);
    expect(res.content[0].text).toBe('blocked:src/a.ts');
    const edits = await handler({ edits: 'src/b.ts' });
    expect(edits.isError).toBe(true);
    expect(edits.content[0].text).toBe('blocked:src/b.ts');
  });

  it('{file, path} (the benchmark failure) reindexes the path instead of throwing', async () => {
    const res = await handler({ file: 'src/a.ts', path: 'src/a.ts' });
    expect(res.isError).toBe(true);
    expect(res.content[0].text).toBe('blocked:src/a.ts');
  });

  it('{files: [...]} returns a per-file result list', async () => {
    const res = await handler({ files: ['src/a.ts', 'src/b.ts'] });
    const data = parse(res);
    expect(data.status).toBe('partial');
    expect(data.files).toEqual(['src/a.ts', 'src/b.ts']);
    expect(data.results).toHaveLength(2);
  });

  it('{edits:[{file, path}]} picks up both aliases', async () => {
    const res = await handler({ edits: [{ file: 'src/a.ts' }, { path: 'src/b.ts' }] });
    expect(parse(res).files).toEqual(['src/a.ts', 'src/b.ts']);
  });

  it('missing/blank path returns an actionable error', async () => {
    const res = await handler({});
    expect(res.isError).toBe(true);
    expect(res.content[0].text).toContain('needs a file path');
    const blank = await handler({ path: '   ' });
    expect(blank.isError).toBe(true);
  });
});
