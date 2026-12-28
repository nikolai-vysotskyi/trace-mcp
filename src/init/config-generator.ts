/**
 * Generate .trace-mcp.json from detection results.
 * Starts from the schema defaults; detection may only widen them.
 */

import { type TraceMcpConfig, TraceMcpConfigSchema } from '../config.js';
import type { DetectionResult } from './types.js';

export function generateConfig(detection: DetectionResult): TraceMcpConfig {
  const config = TraceMcpConfigSchema.parse({ root: '.' });
  // n8n workflows are JSON, which the defaults leave out.
  if (detection.frameworks.some((fw) => fw.name === 'n8n')) {
    config.include = [...config.include, '**/*.json'];
  }
  return config;
}
