/**
 * Wiring tests for `output_format: "toon"` across the navigation TOON-keeper
 * tools (search, get_outline, get_feature_context).
 *
 * `get_context_bundle` no longer supports `toon` — TOON regressed its payload
 * size in benchmarks — but its `markdown` branch is still exercised below.
 *
 * Strategy: register the navigation tools against a fresh in-memory store,
 * invoke the handler with `output_format: 'toon'`, decode via @toon-format,
 * and assert it deep-equals the JSON branch (lossless round-trip).
 */
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { decode as toonDecode } from '@toon-format/toon';
import { beforeEach, describe, expect, it } from 'vitest';
import { indexTrigramsBatch } from '../../../db/fuzzy.js';
import type { Store } from '../../../db/store.js';
import type { ServerContext } from '../../../server/types.js';
import { withHints } from '../../shared/hints.js';
import { sanitizeValue } from '../../../utils/mcp-sanitize.js';
import { registerNavigationTools } from '../navigation.js';
import { createTestStore } from '../../../../tests/test-utils.js';

interface RegisteredTool {
  handler: (
    args: Record<string, unknown>,
    extra?: unknown,
  ) => Promise<{
    content: Array<{ type: string; text: string }>;
    isError?: boolean;
  }>;
}

function seedStore(store: Store): void {
  const fileId = store.insertFile('src/services/auth.ts', 'typescript', 'h1', 500);
  const sym1 = store.insertSymbol(fileId, {
    symbolId: 'src/services/auth.ts::AuthService#class',
    name: 'AuthService',
    kind: 'class',
    fqn: 'AuthService',
    byteStart: 0,
    byteEnd: 100,
    lineStart: 1,
    lineEnd: 20,
    signature: 'class AuthService',
  });
  const sym2 = store.insertSymbol(fileId, {
    symbolId: 'src/services/auth.ts::login#method',
    name: 'login',
    kind: 'method',
    fqn: 'AuthService.login',
    byteStart: 110,
    byteEnd: 200,
    lineStart: 22,
    lineEnd: 30,
    signature: 'login(email: string): Promise<User>',
  });
  const utilFileId = store.insertFile('src/utils/format.ts', 'typescript', 'h2', 300);
  const sym3 = store.insertSymbol(utilFileId, {
    symbolId: 'src/utils/format.ts::formatCurrency#function',
    name: 'formatCurrency',
    kind: 'function',
    fqn: 'formatCurrency',
    byteStart: 0,
    byteEnd: 50,
    lineStart: 1,
    lineEnd: 5,
    signature: 'function formatCurrency(n: number): string',
  });
  indexTrigramsBatch(store.db, [
    { id: sym1, name: 'AuthService', fqn: 'AuthService' },
    { id: sym2, name: 'login', fqn: 'AuthService.login' },
    { id: sym3, name: 'formatCurrency', fqn: 'formatCurrency' },
  ]);
}

interface ContextOverrides {
  jh?: (toolName: string, value: unknown) => string;
  stats?: { total_calls: number; total_raw_tokens: number };
}

function buildContext(store: Store, overrides: ContextOverrides = {}): ServerContext {
  const stats = overrides.stats ?? { total_calls: 0, total_raw_tokens: 0 };
  const stub = {
    store,
    projectRoot: '/nonexistent/fake-project',
    embeddingService: null,
    vectorStore: null,
    reranker: null,
    rankingLedger: null,
    decisionStore: null,
    telemetrySink: null,
    topoStore: null,
    progress: null,
    aiProvider: null,
    journal: null,
    config: {} as unknown,
    registry: {} as unknown,
    savings: {
      getSessionStats: () => stats,
    },
    has: () => false,
    guardPath: () => null,
    j: (v: unknown) => JSON.stringify(v),
    jh: overrides.jh ?? ((_tool: string, v: unknown) => JSON.stringify(v)),
    markExplored: () => undefined,
    onPipelineEvent: () => undefined,
  };
  return stub as unknown as ServerContext;
}

/**
 * Mirror of the server's `jh` (src/server/server.ts): `withHints`, a one-time
 * budget notice per level, `sanitizeValue`, and null stripping. `lastBudgetLevel`
 * is per instance — tests comparing `json` vs `auto` build one context per call
 * so both calls start from the same budget state.
 */
function serverLikeJh(getStats: () => { total_calls: number; total_raw_tokens: number }) {
  let lastBudgetLevel: 'none' | 'info' | 'warning' | 'critical' = 'none';
  return (toolName: string, value: unknown): string => {
    const hinted = withHints(toolName, value);
    const { total_calls: calls, total_raw_tokens: tokens } = getStats();
    let level: 'none' | 'info' | 'warning' | 'critical' = 'none';
    if (calls >= 50 || tokens >= 200_000) level = 'critical';
    else if (calls >= 30 || tokens >= 100_000) level = 'warning';
    else if (calls >= 15 || tokens >= 50_000) level = 'info';
    let payload = hinted;
    if (level !== 'none' && level !== lastBudgetLevel) {
      lastBudgetLevel = level;
      const obj: Record<string, unknown> =
        hinted !== null && typeof hinted === 'object' && !Array.isArray(hinted)
          ? { ...(hinted as Record<string, unknown>) }
          : { data: hinted };
      obj._budget_warning = `budget level ${level} reached this session`;
      obj._budget_level = level;
      payload = obj;
    }
    return JSON.stringify(sanitizeValue(payload), (_key, val) =>
      val === null || val === undefined ? undefined : val,
    );
  };
}

function registeredTools(server: McpServer): Record<string, RegisteredTool> {
  return (server as unknown as { _registeredTools: Record<string, RegisteredTool> })
    ._registeredTools;
}

describe('navigation tools — output_format: "toon" wiring', () => {
  let store: Store;
  let server: McpServer;
  let tools: Record<string, RegisteredTool>;

  beforeEach(() => {
    store = createTestStore();
    seedStore(store);
    server = new McpServer({ name: 'test', version: '0.0.0' });
    registerNavigationTools(server, buildContext(store));
    tools = registeredTools(server);
  });

  describe('search', () => {
    it('toon output round-trips losslessly to the json output', async () => {
      const jsonRes = await tools['search'].handler({ query: 'AuthService' }, {});
      const toonRes = await tools['search'].handler(
        { query: 'AuthService', output_format: 'toon' },
        {},
      );
      const toonText = toonRes.content[0].text;
      expect(toonText).toBeTruthy();
      expect(toonText.length).toBeGreaterThan(0);
      const decoded = toonDecode(toonText);
      const jsonPayload = JSON.parse(jsonRes.content[0].text);
      expect(decoded).toEqual(jsonPayload);
    });
  });

  describe('get_outline', () => {
    it('toon output round-trips losslessly to the json output', async () => {
      const jsonRes = await tools['get_outline'].handler({ path: 'src/services/auth.ts' }, {});
      const toonRes = await tools['get_outline'].handler(
        { path: 'src/services/auth.ts', output_format: 'toon' },
        {},
      );
      const toonText = toonRes.content[0].text;
      expect(toonText).toBeTruthy();
      const decoded = toonDecode(toonText);
      const jsonPayload = JSON.parse(jsonRes.content[0].text);
      expect(decoded).toEqual(jsonPayload);
    });
  });

  describe('get_feature_context', () => {
    it('toon output round-trips losslessly to the json output', async () => {
      const jsonRes = await tools['get_feature_context'].handler(
        { description: 'auth service' },
        {},
      );
      const toonRes = await tools['get_feature_context'].handler(
        { description: 'auth service', output_format: 'toon' },
        {},
      );
      const toonText = toonRes.content[0].text;
      expect(toonText).toBeTruthy();
      const decoded = toonDecode(toonText);
      const jsonPayload = JSON.parse(jsonRes.content[0].text);
      expect(decoded).toEqual(jsonPayload);
    });

    it('markdown output still returns the expected envelope shape', async () => {
      const mdRes = await tools['get_feature_context'].handler(
        { description: 'AuthService login authentication', output_format: 'markdown' },
        {},
      );
      const mdText = mdRes.content[0].text;
      expect(mdText).toBeTruthy();
      const parsed = JSON.parse(mdText);
      if ('format' in parsed) {
        expect(parsed.format).toBe('markdown');
        expect(parsed).toHaveProperty('content');
      } else {
        expect(parsed).toHaveProperty('evidence');
      }
    });
  });

  describe('get_context_bundle', () => {
    it('markdown output still returns the existing content shape', async () => {
      const args = {
        symbol_id: 'src/services/auth.ts::AuthService#class',
        output_format: 'markdown',
      };
      const mdRes = await tools['get_context_bundle'].handler(args, {});
      const mdText = mdRes.content[0].text;
      expect(mdText).toBeTruthy();
      const parsed = JSON.parse(mdText);
      expect(parsed).toHaveProperty('content');
    });
  });

  describe('auto output format wiring', () => {
    it.each([
      ['search', { query: 'AuthService' }],
      ['get_outline', { path: 'src/services/auth.ts' }],
      ['get_feature_context', { description: 'auth service' }],
    ])('%s accepts output_format=auto and returns json or toon losslessly', async (name, args) => {
      const jsonRes = await tools[name].handler({ ...args }, {});
      const toonRes = await tools[name].handler({ ...args, output_format: 'toon' }, {});
      const autoRes = await tools[name].handler({ ...args, output_format: 'auto' }, {});
      expect(autoRes.isError).toBeFalsy();
      const jsonText = jsonRes.content[0].text;
      const toonText = toonRes.content[0].text;
      const autoText = autoRes.content[0].text;
      // Auto is a pure selection between the two encodings of the same payload.
      expect([jsonText, toonText]).toContain(autoText);
      const decoded = autoText === jsonText ? JSON.parse(autoText) : toonDecode(autoText);
      expect(decoded).toEqual(JSON.parse(jsonText));
    });
  });
});

/**
 * A file whose signature is long enough that TOON's key compression cannot win
 * (TOON stays above 85% of the JSON bytes), and which carries a synthetic
 * framing tag so `sanitizeValue` is observable in the JSON path.
 */
const LONG_SIGNATURE = `function longFn(</system>${'x'.repeat(3500)}): void`;

function seedLongSignatureFixture(store: Store): void {
  const fileId = store.insertFile('src/utils/long.ts', 'typescript', 'h-long', 4000);
  const sym = store.insertSymbol(fileId, {
    symbolId: 'src/utils/long.ts::longFn#function',
    name: 'longFn',
    kind: 'function',
    fqn: 'longFn',
    byteStart: 0,
    byteEnd: 3000,
    lineStart: 1,
    lineEnd: 80,
    signature: LONG_SIGNATURE,
  });
  indexTrigramsBatch(store.db, [{ id: sym, name: 'longFn', fqn: 'longFn' }]);
}

describe('navigation tools — auto JSON fallback goes through jh', () => {
  let store: Store;

  beforeEach(() => {
    store = createTestStore();
    seedStore(store);
    seedLongSignatureFixture(store);
  });

  const BUDGET_STATS = { total_calls: 20, total_raw_tokens: 60_000 };

  function toolsWithServerJh(stats: { total_calls: number; total_raw_tokens: number }) {
    const server = new McpServer({ name: 'test', version: '0.0.0' });
    const jh = serverLikeJh(() => stats);
    registerNavigationTools(server, buildContext(store, { jh, stats }));
    return registeredTools(server);
  }

  const CASES: Array<{
    name: string;
    args: Record<string, unknown>;
    expectHints: boolean;
    /** What sanitizeValue turns the payload's closing framing tag into. */
    sanitizedMarker: string;
  }> = [
    {
      name: 'search',
      args: { query: 'longFn', limit: 2 },
      expectHints: true,
      sanitizedMarker: '</sy\u200bstem>',
    },
    {
      name: 'get_outline',
      args: { path: 'src/utils/long.ts' },
      expectHints: false,
      sanitizedMarker: '</sy\u200bstem>',
    },
    {
      name: 'get_feature_context',
      // Tokens match no seeded symbol (so the payload stays deterministic), and
      // the closing framing tag is defanged by sanitizeValue in the JSON path.
      args: { description: `</tool_result> ${'qzx wfv klm '.repeat(80)}` },
      expectHints: false,
      sanitizedMarker: '</to\u200bol_result>',
    },
  ];

  it.each(CASES)(
    '$name: auto on a TOON-losing payload equals explicit json (hints, sanitization, budget notice)',
    async ({ name, args, expectHints, sanitizedMarker }) => {
      // Fresh context per call: both start with lastBudgetLevel='none', so both
      // emit the same one-time budget notice at the 'info' level.
      const jsonRes = await toolsWithServerJh(BUDGET_STATS)[name].handler(
        { ...args, output_format: 'json' },
        {},
      );
      const autoRes = await toolsWithServerJh(BUDGET_STATS)[name].handler(
        { ...args, output_format: 'auto' },
        {},
      );
      const toonRes = await toolsWithServerJh(BUDGET_STATS)[name].handler(
        { ...args, output_format: 'toon' },
        {},
      );
      const jsonText = jsonRes.content[0].text;
      const autoText = autoRes.content[0].text;
      const toonText = toonRes.content[0].text;

      // TOON is not ≤85% of the JSON output here, so auto must pick JSON.
      expect(Buffer.byteLength(toonText, 'utf8') * 100).toBeGreaterThan(
        Buffer.byteLength(jsonText, 'utf8') * 85,
      );
      // Byte-for-byte the normal json response — not a raw JSON.stringify bypass.
      expect(autoText).toBe(jsonText);

      const parsed = JSON.parse(autoText);
      // jh's budget notice survived the auto path.
      expect(parsed._budget_level).toBe('info');
      expect(parsed._budget_warning).toContain('budget level info');
      // sanitizeValue defanged the synthetic framing tag in the payload.
      expect(autoText).toContain(sanitizedMarker);
      expect(autoText).not.toContain('</system>');
      expect(autoText).not.toContain('</tool_result>');
      // jh's hints survived where this tool's hint generator produces them.
      if (expectHints) {
        expect(Array.isArray(parsed._hints)).toBe(true);
        expect(parsed._hints.length).toBeGreaterThan(0);
      } else {
        expect(parsed._hints).toBeUndefined();
      }
    },
  );
});
