import type { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { z } from 'zod';
import type { ServerContext } from '../../server/types.js';
import { verifyPatch } from '../verification/verify-patch.js';

export function registerVerificationTools(server: McpServer, ctx: ServerContext): void {
  const { config, projectRoot, j } = ctx;

  // `verify.enabled: false` (or a user who turned verification off) takes the
  // tool off the surface entirely; config defaults to enabled.
  if (config.verify?.enabled === false) return;

  server.tool(
    'verify_patch',
    'Apply a patch in an isolated copy, run detected/configured checks, and return compact results. Optionally applies to the workspace only if all checks pass.',
    {
      pack_id: z.string().min(1).max(128).describe('Pack id from get_task_context(mode:"pack")'),
      patch: z
        .object({
          files: z
            .record(z.string(), z.string())
            .optional()
            .describe('Map of relative path -> full new content'),
          edits: z
            .array(
              z.object({
                file: z.string().describe('Relative path within the pack allowlist'),
                old: z.string().describe('Exact text occurring once (unique match)'),
                new: z.string().describe('Replacement text'),
              }),
            )
            .optional()
            .describe('Exact unique string replacements'),
        })
        .describe('Patch to apply and verify'),
      apply_on_pass: z
        .boolean()
        .optional()
        .describe('Apply to the real workspace only when every check passes'),
    },
    async ({ pack_id, patch, apply_on_pass }) => {
      const result = await verifyPatch(
        { packId: pack_id, patch, applyOnPass: apply_on_pass },
        { projectRoot, config },
      );
      return { content: [{ type: 'text', text: j(result) }] };
    },
  );
}
