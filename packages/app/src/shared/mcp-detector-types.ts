import type { McpClientName } from './mcp-detector-registry';

export type DetectedMcpClientName = McpClientName;

export interface DetectedMcpClient {
  name: DetectedMcpClientName;
  configPath: string;
  hasTraceMcp: boolean;
}

// Re-exported here so existing app imports keep working. New code can import
// the registry directly (`mcp-detector-registry`).
export { MCP_CLIENT_DISPLAY_NAMES } from './mcp-detector-registry';
