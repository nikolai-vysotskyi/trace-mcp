import type { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { z } from 'zod';
import { computeAdaptiveBudget } from '../../../scoring/adaptive-budget.js';
import { enrichItemsWithFreshness } from '../../../scoring/freshness.js';
import { renderSectionsMarkdown } from '../../../scoring/markdown-render.js';
import { computeRetrievalConfidence } from '../../../scoring/retrieval-confidence.js';
import type { ServerContext } from '../../../server/types.js';
import { getTaskContext } from '../../navigation/task-context.js';
import { getTaskPack, formatPackForModel } from '../../navigation/task-pack.js';
import { sanitizeString, sanitizeValue } from '../../../utils/mcp-sanitize.js';
import { compactContextItems, DetailLevelSchema, isMinimal } from '../../_common/detail-level.js';
import { COMPREHENSION_PACK_CAP_CHARS, capComprehensionPack } from '../../_common/result-caps.js';

/**
 * Registers `get_task_context` — the all-in-one dev-task context assembler
 * (execution paths, tests, entry points). Split out from context-tools.ts
 * on its own since it alone carries enough branching (task-type detection,
 * markdown rendering, adaptive budget, freshness enrichment) to keep other
 * context-assembly tools under the per-file complexity target.
 */
export function registerTaskContextTools(server: McpServer, ctx: ServerContext): void {
  const { store, projectRoot, jh, savings, vectorStore, embeddingService } = ctx;

  server.tool(
    'get_task_context',
    'Everything needed to answer a code question or make an edit, in one call. Use as your FIRST call on a new task, before any search, with `mode:"pack"`: core files in full, the methods they call, their routes, and a pack_id for verify_patch. The default mode returns symbol snippets only; for narrower feature-code lookup use get_feature_context. Read-only. `token_budget`, `detail_level`, and `output_format` supported; pack markdown is display-only (use json for verify_patch).',
    {
      task: z
        .string()
        .min(1)
        .max(2000)
        .describe("The user's request, copied verbatim: names and wording drive the ranking"),
      token_budget: z
        .number()
        .int()
        .min(100)
        .max(100000)
        .optional()
        .describe(
          'Max tokens (default 8000; pack mode default 16000 for existing repos, 3000 for new projects)',
        ),
      focus: z
        .enum(['minimal', 'broad', 'deep'])
        .optional()
        .describe(
          'Context strategy: minimal (fast, essential only), broad (default, wide net), deep (follow full execution chains)',
        ),
      include_tests: z.boolean().optional().describe('Include relevant test files (default true)'),
      mode: z
        .enum(['context', 'pack'])
        .optional()
        .describe(
          '"pack" (whole files; answer or edit from it) or "context" (default, snippets only)',
        ),
      files: z
        .array(z.string().max(512))
        .max(64)
        .optional()
        .describe('Allowed paths override for pack mode'),
      detail_level: DetailLevelSchema,
      output_format: z
        .enum(['json', 'markdown'])
        .optional()
        .describe(
          '"json" (default, structured) or "markdown" (LLM-optimized; pack mode: plain-text model view).',
        ),
    },
    async ({
      task,
      token_budget,
      focus,
      include_tests,
      detail_level,
      output_format,
      mode,
      files,
    }) => {
      if (mode === 'pack') {
        const pack = await getTaskPack(store, projectRoot, {
          task,
          tokenBudget: token_budget,
          files,
          verifyConfig: ctx.config?.verify,
          verificationCallable: ctx.isToolCallable?.('verify_patch'),
        });
        if (output_format === 'markdown') {
          return {
            content: [{ type: 'text', text: sanitizeString(formatPackForModel(pack)) }],
          };
        }
        return { content: [{ type: 'text', text: JSON.stringify(sanitizeValue(pack)) }] };
      }
      const budgetState = {
        totalCalls: savings.getSessionStats().total_calls,
        totalRawTokens: savings.getSessionStats().total_raw_tokens,
      };
      const adaptive = computeAdaptiveBudget('get_task_context', budgetState, token_budget);
      const result = await getTaskContext(
        store,
        projectRoot,
        {
          task,
          tokenBudget: adaptive.budget,
          focus: focus ?? 'broad',
          includeTests: include_tests ?? true,
        },
        { vectorStore, embeddingService },
      );
      let output: Record<string, unknown> =
        typeof result === 'object' && result !== null
          ? { ...(result as unknown as Record<string, unknown>) }
          : { data: result };
      if (adaptive.reduced) {
        output._budget_adaptive = { budget: adaptive.budget, reason: adaptive.reason };
      }
      if (isMinimal(detail_level) && output.sections && typeof output.sections === 'object') {
        const sections = output.sections as Record<string, unknown[]>;
        for (const key of Object.keys(sections)) {
          sections[key] = compactContextItems(
            sections[key] as Parameters<typeof compactContextItems>[0],
          );
        }
        output.detail_level = 'minimal';
      }
      // Per-symbol _freshness + summary in _meta
      if (Array.isArray(output.symbols) && (output.symbols as unknown[]).length > 0) {
        const symItems = output.symbols as Array<{
          file: string;
          name?: string;
          fqn?: string | null;
        }>;
        const freshened = enrichItemsWithFreshness(store, projectRoot, symItems);
        output.symbols = freshened.items;
        const top = freshened.items[0];
        const confidence = computeRetrievalConfidence({
          scores: freshened.items.map(() => 1),
          topName: top?.name ?? null,
          topFqn: top?.fqn ?? null,
          query: task,
          freshnessSummary: freshened.summary,
        });
        output._meta = {
          ...((output._meta as Record<string, unknown> | undefined) ?? {}),
          freshness: freshened.summary,
          ...(confidence
            ? { confidence: confidence.confidence, confidence_signals: confidence.signals }
            : {}),
        };
      }
      // Comprehension (non-edit) packs have a hard ~15k-char envelope; edit
      // intents keep their token-budgeted shape for verify_patch work.
      output = capComprehensionPack(output, {
        intent: typeof output.intent === 'string' ? output.intent : undefined,
      });
      if (output_format === 'markdown') {
        // Render the assembled sections (not an empty header): markdown is the
        // format agents request for the benchmark prompt, so dropping the pack
        // here made the tool useless.
        type SrcItem = {
          name?: string;
          file?: string;
          filePath?: string;
          symbol_id?: string;
          symbolId?: string;
          source?: string;
          content?: string;
        };
        const toMd = (i: SrcItem) => ({
          name: i.name ?? null,
          file: i.file ?? i.filePath ?? null,
          symbol_id: i.symbol_id ?? i.symbolId ?? null,
          source: i.source ?? i.content ?? null,
        });
        const sections = (output.sections as Record<string, SrcItem[]> | undefined) ?? {};
        const capTrimmed =
          output.truncated === true &&
          (output._truncated as { kind?: unknown } | undefined)?.kind === 'comprehension_pack';
        const omitted = Number(
          (output._truncated as { omitted?: unknown } | undefined)?.omitted ?? 0,
        );
        const capFooter = capTrimmed
          ? `\n\n> Context capped at ~${COMPREHENSION_PACK_CAP_CHARS} chars: ${
              omitted > 0 ? `${omitted} lowest-priority item(s) omitted. ` : ''
            }Call with \`output_format: "json"\` to inspect \`_truncated\`/\`_hint\`, or narrow the task / use \`focus: "minimal"\`.\n`
          : '';
        const md =
          renderSectionsMarkdown({
            title: `Task context: ${task}`,
            subtitle:
              typeof output.intent === 'string'
                ? `_Detected task type: ${output.intent}_`
                : undefined,
            groups: [
              { title: 'Primary Symbols', items: (sections.primary ?? []).map(toMd) },
              { title: 'Dependencies', items: (sections.dependencies ?? []).map(toMd) },
              { title: 'Callers', items: (sections.callers ?? []).map(toMd) },
              { title: 'Tests', items: (sections.tests ?? []).map(toMd) },
              { title: 'Types', items: (sections.types ?? []).map(toMd) },
            ],
          }) + capFooter;
        const mdOutput = {
          content: md,
          format: 'markdown' as const,
          ...(capTrimmed
            ? {
                truncated: true,
                ...(output._truncated ? { _truncated: output._truncated } : {}),
                ...(typeof output._hint === 'string' ? { _hint: output._hint } : {}),
              }
            : {}),
          ...(output._budget_adaptive ? { _budget_adaptive: output._budget_adaptive } : {}),
        };
        return { content: [{ type: 'text', text: jh('get_task_context', mdOutput) }] };
      }
      return { content: [{ type: 'text', text: jh('get_task_context', output) }] };
    },
  );
}
