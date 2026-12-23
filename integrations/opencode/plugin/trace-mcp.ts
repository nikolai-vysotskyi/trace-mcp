/**
 * trace-mcp OpenCode plugin entry (dual v1 + v2 module).
 *
 * OpenCode 1.x (classic plugin API) accepts a default object with a `server`
 * method returning hooks; OpenCode 2.x (`@opencode/plugin@2.x`) reads the
 * default object's `id` and `setup(context)` and ignores `server`.
 *
 *   v1: { id, server(input, options?) → { config, "tool.execute.before", ... } }
 *   v2: { id, setup(context) → cleanup }
 *
 * Keep this file's default export shape stable: OpenCode's plugin loaders key
 * off it. Implementation lives in lib/v1.ts and lib/v2.ts.
 */

import { createTraceMcpPlugin } from './lib/v1.ts';
import { setupTraceMcpV2 } from './lib/v2.ts';
import { integrationRootFrom } from './lib/engine.ts';
import type { TraceMcpPluginOptions } from './lib/config.ts';

const assetRoot = integrationRootFrom(import.meta.url);

export default {
  id: 'trace-mcp.opencode',

  /** Classic (v1) plugin factory. */
  async server(input: Record<string, unknown> = {}, options: TraceMcpPluginOptions = {}) {
    return createTraceMcpPlugin(input, options, { assetRoot }, import.meta.url);
  },

  /** Current (v2) setup handler; resolves to a cleanup function. */
  async setup(context: Record<string, unknown>) {
    return setupTraceMcpV2(context, { assetRoot });
  },
};
