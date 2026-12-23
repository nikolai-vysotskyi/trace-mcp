import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  parseSessionFile,
  type ParsedSession,
  type ToolCallEvent,
} from '../../src/analytics/log-parser.js';
import {
  parsedSessionToQualityEntries,
  parsedSessionToQualityEvents,
} from '../../src/analytics/quality-ingest.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

let tmpDir: string | null = null;

afterEach(() => {
  if (tmpDir) {
    removeTmpDir(tmpDir);
    tmpDir = null;
  }
});

function traceCall(
  toolId: string,
  shortName: string,
  input: Record<string, unknown> = {},
  overrides: Partial<ToolCallEvent> = {},
): ToolCallEvent {
  return {
    toolId,
    sessionId: 'sess-1',
    timestamp: '2026-04-01T10:00:00.000Z',
    model: 'claude-sonnet-4-6',
    toolName: `mcp__trace-mcp__${shortName}`,
    toolServer: 'trace-mcp',
    toolShortName: shortName,
    inputParams: input,
    inputSizeChars: JSON.stringify(input).length,
    ...overrides,
  };
}

function makeParsed(overrides: Partial<ParsedSession['summary']> = {}): ParsedSession {
  return {
    summary: {
      sessionId: 'sess-1',
      projectPath: '/Users/alice/secret-repo',
      startedAt: '2026-04-01T10:00:00.000Z',
      endedAt: '2026-04-01T10:30:00.000Z',
      model: 'claude-sonnet-4-6',
      usage: { inputTokens: 1000, outputTokens: 200, cacheReadTokens: 0, cacheCreateTokens: 0 },
      toolCallCount: 0,
      client: 'claude-code',
      ...overrides,
    },
    toolCalls: [],
    toolResults: new Map(),
  };
}

describe('parsedSessionToQualityEvents', () => {
  it('records trace-mcp calls with baseline, served tokens and saved tokens', () => {
    const parsed = makeParsed();
    parsed.toolCalls.push(traceCall('t1', 'search', { query: 'handleSubmit' }));
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 700,
      isError: false,
      semanticDegraded: false,
      evidence: 'strong',
      confidence: 'unknown',
      freshness: 'fresh',
    });

    const events = parsedSessionToQualityEvents(parsed);
    expect(events).toHaveLength(1);
    const e = events[0]!;
    expect(e.tool).toBe('search');
    expect(e.client).toBe('claude-code');
    expect(e.baseline_tokens).toBe(600);
    expect(e.served_tokens).toBe(200); // ceil(700 / 3.5)
    expect(e.tokens_saved).toBe(400);
    expect(e.failed).toBe(false);
    expect(e.retry).toBe(false);
    expect(e.evidence).toBe('strong');
    expect(e.freshness).toBe('fresh');
    expect(e.model).toBe('claude-sonnet-4-6');
  });

  it('excludes built-in file reads and other servers from the ledger', () => {
    const parsed = makeParsed();
    parsed.toolCalls.push(
      {
        toolId: 'r1',
        sessionId: 'sess-1',
        timestamp: '2026-04-01T10:00:00.000Z',
        model: 'claude-sonnet-4-6',
        toolName: 'Read',
        toolServer: 'builtin',
        toolShortName: 'Read',
        inputParams: { file_path: 'src/main.ts' },
        inputSizeChars: 30,
        targetFile: 'src/main.ts',
      },
      {
        toolId: 'p1',
        sessionId: 'sess-1',
        timestamp: '2026-04-01T10:01:00.000Z',
        model: 'claude-sonnet-4-6',
        toolName: 'mcp__phpstorm__read_file',
        toolServer: 'phpstorm',
        toolShortName: 'read_file',
        inputParams: { path: 'src/main.ts' },
        inputSizeChars: 30,
      },
      traceCall('t1', 'get_symbol', { symbol_id: 'src/main.ts::main#function' }),
    );
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 350,
      isError: false,
      semanticDegraded: false,
    });

    const events = parsedSessionToQualityEvents(parsed);
    expect(events.map((e) => e.tool)).toEqual(['get_symbol']);
  });

  it('credits zero baseline to no-baseline tools but keeps served tokens', () => {
    const parsed = makeParsed();
    parsed.toolCalls.push(traceCall('t1', 'register_edit', { file: 'src/a.ts' }));
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 1200,
      isError: false,
      semanticDegraded: false,
    });
    const [e] = parsedSessionToQualityEvents(parsed);
    expect(e!.baseline_tokens).toBe(0);
    expect(e!.served_tokens).toBeGreaterThan(0);
    expect(e!.tokens_saved).toBe(0);
  });

  it('marks failed calls with zero savings and low-confidence empty-evidence outcomes', () => {
    const parsed = makeParsed();
    parsed.toolCalls.push(traceCall('t1', 'get_outline', { path: 'src/a.ts' }));
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 80,
      isError: true,
      semanticDegraded: false,
    });
    const [e] = parsedSessionToQualityEvents(parsed);
    expect(e!.failed).toBe(true);
    expect(e!.tokens_saved).toBe(0);
    expect(e!.evidence).toBe('none');
    expect(e!.confidence).toBe('low');
  });

  it('uses semanticDegraded to weaken confidence/evidence when parser labels are absent', () => {
    const parsed = makeParsed();
    parsed.toolCalls.push(traceCall('t1', 'search', { query: 'x', semantic: 'on' }));
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 400,
      isError: false,
      semanticDegraded: true,
    });
    const [e] = parsedSessionToQualityEvents(parsed);
    expect(e!.confidence).toBe('low');
    expect(e!.evidence).toBe('weak');
  });

  it('treats an empty successful result as empty evidence + low confidence', () => {
    const parsed = makeParsed();
    parsed.toolCalls.push(traceCall('t1', 'search', { query: 'nothing' }));
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 0,
      isError: false,
      semanticDegraded: false,
    });
    const [e] = parsedSessionToQualityEvents(parsed);
    expect(e!.evidence).toBe('empty');
    expect(e!.confidence).toBe('low');
  });

  it('counts repeated fingerprints and same-tool calls after failure as retries', () => {
    const parsed = makeParsed();
    parsed.toolCalls.push(
      traceCall('t1', 'search', { query: 'same' }),
      traceCall('t2', 'search', { query: 'same' }), // duplicate
      traceCall('t3', 'get_outline', { path: 'a.ts' }),
      traceCall('t4', 'get_outline', { path: 'b.ts' }), // same tool after failure
      traceCall('t5', 'get_outline', { path: 'c.ts' }), // after success -> not retry
    );
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 100,
      isError: false,
      semanticDegraded: false,
    });
    parsed.toolResults.set('t2', {
      toolId: 't2',
      outputSizeChars: 100,
      isError: false,
      semanticDegraded: false,
    });
    parsed.toolResults.set('t3', {
      toolId: 't3',
      outputSizeChars: 10,
      isError: true,
      semanticDegraded: false,
    });
    parsed.toolResults.set('t4', {
      toolId: 't4',
      outputSizeChars: 100,
      isError: false,
      semanticDegraded: false,
    });
    parsed.toolResults.set('t5', {
      toolId: 't5',
      outputSizeChars: 100,
      isError: false,
      semanticDegraded: false,
    });

    const events = parsedSessionToQualityEvents(parsed);
    expect(events.map((e) => e.retry)).toEqual([false, true, false, true, false]);
  });

  it('attributes orchestrator from an orchestrator worktree path when no client is set', () => {
    const parsed = makeParsed({
      client: undefined,
      projectPath: '/Users/alice/.ao/data/worktrees/trace-mcp/trace-mcp-104',
    });
    parsed.toolCalls.push(traceCall('t1', 'search', { query: 'x' }));
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 100,
      isError: false,
      semanticDegraded: false,
    });
    expect(parsedSessionToQualityEvents(parsed)[0]!.client).toBe('orchestrator');
  });

  it('stores an opaque project hash and never leaks raw paths, params or query text', () => {
    const parsed = makeParsed({ projectPath: '/Users/alice/secret-repo' });
    parsed.toolCalls.push(
      traceCall('t1', 'search', { query: 'very-secret-query', path: 'secret/file.ts' }),
    );
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 200,
      isError: false,
      semanticDegraded: false,
    });
    const events = parsedSessionToQualityEvents(parsed);
    const serialized = JSON.stringify(events);
    expect(events[0]!.project_id).toMatch(/^[0-9a-f]{12}$/);
    expect(serialized).not.toContain('secret-repo');
    expect(serialized).not.toContain('very-secret-query');
    expect(serialized).not.toContain('secret/file.ts');
    expect(serialized).not.toContain('/Users/alice');
  });

  it('aggregates per session + tool entries', () => {
    const parsed = makeParsed();
    parsed.toolCalls.push(
      traceCall('t1', 'search', { query: 'a' }),
      traceCall('t2', 'search', { query: 'b' }),
      traceCall('t3', 'get_symbol', { symbol_id: 'x' }),
    );
    parsed.toolResults.set('t1', {
      toolId: 't1',
      outputSizeChars: 350,
      isError: false,
      semanticDegraded: false,
    });
    parsed.toolResults.set('t2', {
      toolId: 't2',
      outputSizeChars: 70,
      isError: true,
      semanticDegraded: false,
    });
    parsed.toolResults.set('t3', {
      toolId: 't3',
      outputSizeChars: 350,
      isError: false,
      semanticDegraded: false,
    });

    const entries = parsedSessionToQualityEntries(parsed);
    expect(entries).toHaveLength(2);
    const search = entries.find((e) => e.tool === 'search')!;
    expect(search.calls).toBe(2);
    expect(search.failures).toBe(1);
    expect(search.tokens_served).toBe(100 + 20);
    expect(search.baseline_tokens).toBe(1200);
    expect(search.tokens_saved).toBe(500); // first 600-100=500, failed 0
    expect(search.evidence).toEqual({ strong: 1, weak: 0, empty: 0, none: 1 });
    expect(search.confidence.low).toBe(1);
  });
});

describe('parseSessionFile quality outcomes', () => {
  it('derives freshness/confidence/evidence labels from result markers and passes client', () => {
    tmpDir = createTmpDir('quality-ingest-log-');
    const file = path.join(tmpDir, 'sess-quality.jsonl');
    const lines = [
      {
        type: 'assistant',
        timestamp: '2026-04-01T10:00:00.000Z',
        message: {
          model: 'claude-sonnet-4-6',
          usage: { input_tokens: 100, output_tokens: 20 },
          content: [
            {
              type: 'tool_use',
              id: 't1',
              name: 'mcp__trace-mcp__get_symbol',
              input: { symbol_id: 'src/a.ts::foo#function' },
            },
          ],
        },
      },
      {
        type: 'user',
        timestamp: '2026-04-01T10:00:01.000Z',
        message: {
          content: [
            {
              type: 'tool_result',
              tool_use_id: 't1',
              content: JSON.stringify({
                symbol_id: 'src/a.ts::foo#function',
                _freshness: 'edited_uncommitted',
                _meta: {
                  freshness: {
                    fresh: 0,
                    edited_uncommitted: 1,
                    stale_index: 0,
                    repo_is_stale: true,
                  },
                  confidence: 'high',
                },
              }),
            },
          ],
        },
      },
    ];
    fs.writeFileSync(file, lines.map((l) => JSON.stringify(l)).join('\n') + '\n', 'utf-8');

    const parsed = parseSessionFile(file, '/Users/alice/repo', 'claude-code');
    expect(parsed).not.toBeNull();
    expect(parsed!.summary.client).toBe('claude-code');
    const result = parsed!.toolResults.get('t1')!;
    expect(result.freshness).toBe('stale');
    expect(result.confidence).toBe('high');
    expect(result.evidence).toBe('weak');
  });
});
