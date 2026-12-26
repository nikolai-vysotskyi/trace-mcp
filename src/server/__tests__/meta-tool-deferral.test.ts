/**
 * Ablation A1: the shipped default (`minimal`) surface defers the eight
 * on-demand meta-tools, keeping only `batch` and `load_tools` advertised.
 *
 * Driven over a real McpServer + Client pair so the assertions are about the
 * wire (tools/list, tools/call), not just the gate's data structures:
 * `tools.exclude` still blocks, `load_tools` really enables a deferred
 * meta-tool and fires one list-changed, and `full`/`standard` keep the whole
 * ungated meta surface.
 */
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { InMemoryTransport } from '@modelcontextprotocol/sdk/inMemory.js';
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { ToolListChangedNotificationSchema } from '@modelcontextprotocol/sdk/types.js';
import { describe, expect, it, vi } from 'vitest';
import { z } from 'zod';
import type { TraceMcpConfig } from '../../config.js';
import {
  ALWAYS_ADVERTISED_META_TOOLS,
  DEFERRED_META_TOOLS,
  resolveSessionPreset,
  UNGATED_META_TOOLS,
} from '../tool-filter.js';
import { installToolGate } from '../tool-gate.js';
import { runLoadTools } from '../tool-load.js';

function gateStubs() {
  return {
    savings: {
      recordCall: () => {},
      recordActualTokens: () => {},
      recordFailedCall: () => {},
      recordLatency: () => {},
      getSessionStats: () => ({ total_calls: 0, total_raw_tokens: 0 }),
    },
    journal: {
      checkDuplicate: () => null,
      record: () => {},
      getOptimizationHint: () => undefined,
      getEntries: () => [],
      recordDedupSaving: () => {},
    },
  };
}

async function harness(tools: Record<string, unknown> = { preset: 'minimal' }) {
  const config = { tools } as unknown as TraceMcpConfig;
  const server = new McpServer({ name: 'test', version: '0.0.0' });
  const { savings, journal } = gateStubs();
  const resolved = resolveSessionPreset(config);
  const gate = installToolGate(
    server,
    config,
    resolved.tools,
    savings as never,
    journal as never,
    (v) => JSON.stringify(v),
    () => 0,
    () => undefined,
    () => {},
    undefined,
    undefined,
    undefined,
    undefined,
    undefined,
    undefined,
    resolved.name,
  );

  server.tool('search', 'Run search.', { q: z.string() }, async () => ({
    content: [{ type: 'text' as const, text: 'search ran' }],
  }));

  for (const name of UNGATED_META_TOOLS) {
    if (name === 'load_tools') {
      gate._originalTool(
        name,
        'Load tools deferred by the current preset.',
        {
          preset: z.string().optional(),
          tools: z.array(z.string()).optional(),
        },
        async (args: { preset?: string; tools?: string[] }) => {
          const payload = runLoadTools(
            {
              deferredTools: gate.deferredTools,
              toolHandlers: gate.toolHandlers,
              registeredToolNames: gate.registeredToolNames,
              isExcluded: (n) => (config.tools?.exclude ?? []).includes(n),
              notifyListChanged: () => server.sendToolListChanged(),
            },
            args ?? {},
          );
          return { content: [{ type: 'text' as const, text: JSON.stringify(payload) }] };
        },
      );
      continue;
    }
    gate._originalTool(name, `Meta ${name}.`, {}, async () => ({
      content: [{ type: 'text' as const, text: `meta:${name}` }],
    }));
  }

  const [clientTransport, serverTransport] = InMemoryTransport.createLinkedPair();
  const client = new Client({ name: 'test-client', version: '0.0.0' });
  const listChanged = vi.fn();
  client.setNotificationHandler(ToolListChangedNotificationSchema, listChanged);
  await Promise.all([server.connect(serverTransport), client.connect(clientTransport)]);

  const names = async () => (await client.listTools()).tools.map((t) => t.name).sort();

  const callText = async (name: string, args: Record<string, unknown> = {}) => {
    const result = await client.callTool({ name, arguments: args });
    const content = result.content as Array<{ text?: string }>;
    return { isError: !!result.isError, text: content?.[0]?.text ?? '' };
  };

  const loadTools = async (args: { preset?: string; tools?: string[] }) => {
    const { text } = await callText('load_tools', args);
    return JSON.parse(text) as Record<string, unknown>;
  };

  return { server, client, gate, names, callText, loadTools, listChanged };
}

describe('default minimal surface defers the eight on-demand meta-tools (ablation A1)', () => {
  it('advertises search, batch and load_tools — not the eight deferred meta-tools', async () => {
    const h = await harness();
    const names = await h.names();
    expect(names).toEqual(['batch', 'load_tools', 'search']);
    expect(DEFERRED_META_TOOLS.size).toBe(8);
    for (const name of DEFERRED_META_TOOLS) expect(names).not.toContain(name);
    for (const name of ALWAYS_ADVERTISED_META_TOOLS) expect(names).toContain(name);
    await h.client.close();
  });

  it('keeps the deferred meta-tools registered-but-disabled with handlers, not deleted', async () => {
    const h = await harness();
    expect([...h.gate.deferredTools.keys()].sort()).toEqual([...DEFERRED_META_TOOLS].sort());
    for (const name of DEFERRED_META_TOOLS) {
      expect(h.gate.deferredTools.get(name)?.handler, name).toBeTypeOf('function');
      // Advertising meta-tools are in toolHandlers (and therefore batch-reachable).
      expect(h.gate.toolHandlers.has(name), name).toBe(false);
    }
    expect(h.gate.toolHandlers.has('batch')).toBe(true);
    expect(h.gate.toolHandlers.has('load_tools')).toBe(true);
    await h.client.close();
  });

  it('rejects a direct tools/call for a deferred meta-tool until it is loaded', async () => {
    const h = await harness();
    const call = await h.callText('get_preset_info');
    expect(call.isError).toBe(true);
    expect(call.text).toContain('get_preset_info');
    expect(call.text).toMatch(/disabled/i);
    await h.client.close();
  });

  it('lists the deferred meta-tools in the no-argument load_tools discovery call', async () => {
    const h = await harness();
    const discovery = (await h.loadTools({})) as { deferred_tools: string[]; loaded: string[] };
    expect(discovery.loaded).toEqual([]);
    for (const name of DEFERRED_META_TOOLS) {
      expect(discovery.deferred_tools, name).toContain(name);
    }
    expect(discovery.deferred_tools).not.toContain('search');
    expect(discovery.deferred_tools).not.toContain('batch');
    expect(discovery.deferred_tools).not.toContain('load_tools');
    await h.client.close();
  });

  it('load_tools enables a deferred meta-tool: schema returned, listed, callable, one notification', async () => {
    const h = await harness();
    const result = (await h.loadTools({ tools: ['get_preset_info'] })) as {
      loaded: string[];
      tools: Array<{ name: string; description?: string; input_schema?: unknown }>;
    };
    expect(result.loaded).toEqual(['get_preset_info']);
    expect(result.tools[0]).toMatchObject({ name: 'get_preset_info' });
    expect(result.tools[0].input_schema).toBeDefined();

    expect(await h.names()).toContain('get_preset_info');
    const call = await h.callText('get_preset_info');
    expect(call.isError).toBe(false);
    expect(call.text).toBe('meta:get_preset_info');
    expect(h.gate.toolHandlers.has('get_preset_info')).toBe(true);

    await h.client.listTools();
    expect(h.listChanged).toHaveBeenCalledTimes(1);
    await h.client.close();
  });

  it('load_tools({preset:"full"}) pulls in all eight deferred meta-tools', async () => {
    const h = await harness();
    const result = (await h.loadTools({ preset: 'full' })) as { loaded: string[] };
    for (const name of DEFERRED_META_TOOLS) expect(result.loaded).toContain(name);
    const names = await h.names();
    for (const name of UNGATED_META_TOOLS) expect(names).toContain(name);
    await h.client.close();
  });

  it('honours tools.include for a deferred meta-tool', async () => {
    const h = await harness({ preset: 'minimal', include: ['plan_turn'] });
    expect(await h.names()).toContain('plan_turn');
    expect(h.gate.deferredTools.has('plan_turn')).toBe(false);
    const result = (await h.loadTools({ tools: ['plan_turn'] })) as { already_loaded: string[] };
    expect(result.already_loaded).toEqual(['plan_turn']);
    await h.client.close();
  });

  it('never escalates a tools.exclude entry — exclusion stays a hard restriction', async () => {
    const h = await harness({
      preset: 'minimal',
      exclude: ['get_preset_info'],
    });
    const result = (await h.loadTools({ preset: 'full' })) as {
      blocked: string[];
      loaded: string[];
    };
    expect(result.blocked).toEqual(['get_preset_info']);
    expect(result.loaded).not.toContain('get_preset_info');
    expect(await h.names()).not.toContain('get_preset_info');
    const call = await h.callText('get_preset_info');
    expect(call.isError).toBe(true);
    await h.client.close();
  });

  for (const preset of ['standard', 'full'] as const) {
    it(`keeps all ten ungated meta-tools advertised on the "${preset}" preset`, async () => {
      const h = await harness({ preset });
      const names = await h.names();
      for (const name of UNGATED_META_TOOLS) expect(names, name).toContain(name);
      await h.client.close();
    });
  }
});
