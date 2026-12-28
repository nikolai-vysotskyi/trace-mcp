import type { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { z } from 'zod';
import type { ServerContext } from '../../server/types.js';
import { verifyPatch } from '../verification/verify-patch.js';
import { compactVerifyPatchResponse } from '../_common/result-caps.js';

export function registerVerificationTools(server: McpServer, ctx: ServerContext): void {
  const { config, projectRoot, j } = ctx;

  // `verify.enabled: false` (or a user who turned verification off) takes the
  // tool off the surface entirely; config defaults to enabled.
  if (config.verify?.enabled === false) return;

  server.tool(
    'verify_patch',
    'Apply a patch (any project file, not only the pack) in an isolated copy, run detected/configured checks, and return compact results. Optionally applies to the workspace only if all checks pass; checks that already fail without the patch are skipped and listed.',
    {
      pack_id: z.string().min(1).describe('Task pack id returned by get_task_context mode:pack'),
      patch: z.object({
        files: z.record(z.string(), z.string()).optional(),
        edits: z
          .array(
            z.object({
              file: z.string(),
              old: z.string(),
              new: z.string(),
            }),
          )
          .optional(),
      }),
      apply_on_pass: z
        .boolean()
        .optional()
        .describe('Apply the patch to the real workspace only if all checks pass (default false)'),
    },
    async ({ pack_id, patch, apply_on_pass }) => {
      const result = await verifyPatch(
        { packId: pack_id, patch, applyOnPass: apply_on_pass },
        { projectRoot, config, skipFailingBaseline: true, anyProjectFile: true },
      );
      // Failure responses carry only the failing anchor/diagnostic; passing
      // checks and changed-file lists are dropped at the MCP boundary.
      const shaped = compactVerifyPatchResponse(result as unknown as Record<string, unknown>);
      return { content: [{ type: 'text', text: j(shaped) }] };
    },
  );
}
