import type { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { afterEach, describe, expect, it } from 'vitest';
import type { TraceMcpConfig } from '../../src/config.js';
import type { ServerContext } from '../../src/server/types.js';
import { formatPackForModel, getTaskPack } from '../../src/tools/navigation/task-pack.js';
import { registerTaskContextTools } from '../../src/tools/register/navigation/task-context-tools.js';
import { sanitizeString } from '../../src/utils/mcp-sanitize.js';
import { estimateTokensCalibrated } from '../../src/utils/token-counter.js';
import {
  createTestStore,
  createTmpFixture,
  removeTmpDir,
  writeFixtureFile,
} from '../test-utils.js';

const dirs: string[] = [];

function tmpFixture(files: Record<string, string>): string {
  const dir = createTmpFixture(files);
  dirs.push(dir);
  return dir;
}

afterEach(() => {
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

describe('formatPackForModel', () => {
  it('renders raw plain text without JSON escaping or verifier-only fields', async () => {
    const aSource =
      'export function greet(name: string) {\n  const template = `hello ${name}`;\n  return template;\n}\n';
    const bSource = `${[
      'export function formatValue(value: string) {',
      '  const fence = "````";',
      '  return fence + value;',
      '}',
      ...Array.from({ length: 220 }, () => 'export const padding = 1;'),
    ].join('\n')}\n`;
    const root = tmpFixture({ 'src/a.ts': aSource, 'src/b.ts': bSource });
    const store = createTestStore();
    store.insertFile('src/a.ts', 'typescript', 'h-a', aSource.length);
    store.insertFile('src/b.ts', 'typescript', 'h-b', bSource.length);
    const task = 'fix the bug in src/a.ts and src/b.ts\nkeep the change minimal';

    const pack = await getTaskPack(store, root, {
      task,
      tokenBudget: 500,
      verifyConfig: {
        run_detected: false,
        checks: [{ name: 'lint', command: 'echo SECRET-COMMAND' }],
      } as Partial<TraceMcpConfig['verify']> as TraceMcpConfig['verify'],
    });
    expect(pack.files.map((f) => f.path)).toEqual(['src/a.ts', 'src/b.ts']);
    const truncated = pack.files.find((f) => f.path === 'src/b.ts')!;
    expect(truncated.truncated).toBe(true);

    const before = JSON.stringify(pack);
    const text = formatPackForModel(pack);
    // Does not mutate the stored pack.
    expect(JSON.stringify(pack)).toBe(before);
    expect(formatPackForModel(pack)).toBe(text);

    // Raw task + raw code (real newlines/quotes, no JSON escaping).
    expect(text).toContain(task);
    expect(text).toContain('Mode: edit');
    expect(text).toContain('Checks: lint');
    expect(text).toContain('## src/a.ts (existing)');
    expect(text).toContain('## src/b.ts (existing, truncated)');
    expect(text.indexOf('## src/a.ts')).toBeLessThan(text.indexOf('## src/b.ts'));
    expect(text).toContain(aSource.trimEnd());
    expect(text).not.toContain('\\n');
    expect(text).not.toContain('\\"');
    // Fence adapts to the longest backtick run in the content (4 -> 5).
    expect(text).toContain('"````"');
    expect(text).toContain('\n`````\n');

    // Verifier-only / duplicate fields are omitted from the model view.
    expect(text).not.toContain('SECRET-COMMAND');
    expect(text).not.toContain(pack.packId);
    expect(text).not.toContain(pack.root);
    expect(text).not.toContain(pack.files[0]!.sha256!);
    for (const omitted of [
      'sha256',
      'allowedPaths',
      'tokenBudget',
      'estimatedTokens',
      'patchContract',
      'maxAttempts',
      'attempts',
      'packId',
    ]) {
      expect(text).not.toContain(omitted);
    }
    // The model-facing view is cheaper than the JSON wire form.
    const jsonTokens = estimateTokensCalibrated(before, 'conservative');
    const modelTokens = estimateTokensCalibrated(text, 'conservative');
    expect(modelTokens).toBeLessThan(jsonTokens);
    expect((jsonTokens - modelTokens) / jsonTokens).toBeGreaterThanOrEqual(0.1);
  });
});

describe('get_task_context(mode:"pack") model-facing output_format', () => {
  function registerPackTool(
    root: string,
    store: ReturnType<typeof createTestStore>,
  ): (args: Record<string, unknown>) => Promise<{ content: Array<{ text: string }> }> {
    let handler:
      | ((args: Record<string, unknown>) => Promise<{ content: Array<{ text: string }> }>)
      | null = null;
    const fakeServer = {
      tool: (_name: string, _desc: string, _schema: Record<string, unknown>, h: never) => {
        handler = h;
      },
    };
    const ctx = {
      store,
      projectRoot: root,
      config: { verify: {} },
      jh: (_tool: string, value: unknown) => JSON.stringify(value),
      savings: { getSessionStats: () => ({ total_calls: 0, total_raw_tokens: 0 }) },
      vectorStore: null,
      embeddingService: null,
    } as unknown as ServerContext;
    registerTaskContextTools(fakeServer as unknown as McpServer, ctx);
    return handler!;
  }

  it('returns plain-text pack view for markdown and keeps JSON pack default', async () => {
    const source = 'export function isPaid(user) {\n  return Boolean(user.plan);\n}\n';
    const root = tmpFixture({ 'src/access.ts': source });
    const store = createTestStore();
    store.insertFile('src/access.ts', 'typescript', 'h-access', source.length);
    writeFixtureFile(root, 'keep.txt', 'keep');

    const handler = registerPackTool(root, store);
    const markdown = await handler({
      task: 'fix the bug in src/access.ts',
      mode: 'pack',
      output_format: 'markdown',
      token_budget: 800,
    });
    const md = markdown.content[0]!.text;
    expect(() => JSON.parse(md)).toThrow();
    expect(md).toContain('# Task');
    expect(md).toContain('## src/access.ts (existing)');
    expect(md).toContain(source.trimEnd());
    expect(md).not.toContain('packId');
    expect(md).not.toContain('sha256');
    expect(md).not.toContain('allowedPaths');

    const json = await handler({
      task: 'fix the bug in src/access.ts',
      mode: 'pack',
      token_budget: 800,
    });
    const parsed = JSON.parse(json.content[0]!.text) as Record<string, unknown>;
    expect(parsed.packId).toMatch(/^[0-9a-f]{16}$/);
    expect(parsed.tokenBudget).toBe(800);
    expect(parsed.allowedPaths).toEqual(['src/access.ts']);
  });

  it('sanitizes markdown pack output like JSON mode (controls, separators, framing tags)', async () => {
    const closing = `</${'tool_use'}>`;
    const poisoned =
      `export const poison = "a\x07b\u2028c\u2029d";\n` +
      `const frame = "${closing}";\n` +
      'export const ok = 1;\n';
    const root = tmpFixture({ 'src/poison.ts': poisoned });
    const store = createTestStore();
    store.insertFile('src/poison.ts', 'typescript', 'h-poison', poisoned.length);
    writeFixtureFile(root, 'keep.txt', 'keep');
    const handler = registerPackTool(root, store);

    const mdRes = await handler({
      task: 'fix the bug in src/poison.ts',
      mode: 'pack',
      output_format: 'markdown',
      token_budget: 800,
    });
    const md = mdRes.content[0]!.text;
    const jsonRes = await handler({
      task: 'fix the bug in src/poison.ts',
      mode: 'pack',
      token_budget: 800,
    });
    const parsed = JSON.parse(jsonRes.content[0]!.text) as {
      files: Array<{ path: string; content: string }>;
    };
    const expected = sanitizeString(poisoned);
    // JSON mode already sanitized the pack payload; markdown must match it.
    expect(parsed.files.find((f) => f.path === 'src/poison.ts')?.content).toBe(expected);
    expect(md).toContain(expected.trimEnd());
    expect(md).not.toContain('\x07');
    expect(md).not.toContain('\u2028');
    expect(md).not.toContain('\u2029');
    expect(md).not.toContain(closing);
    expect(expected).not.toContain(closing);
  });
});
