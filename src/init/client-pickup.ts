import {
  MCP_CLIENT_DISPLAY_NAMES,
  MCP_CLIENT_PICKUP,
  type McpClientName,
  type McpClientPickup,
} from '../../packages/app/src/shared/mcp-detector-registry.js';
import type { InitStepResult } from './types.js';

export function clientPickupActions(targets: string[], steps: InitStepResult[], dryRun?: boolean) {
  if (dryRun) return [];
  const writes = steps.filter((step) => step.action === 'created' || step.action === 'updated');
  const claudeSetupChanged = writes.some(
    ({ target, detail }) =>
      /[/\\]\.claude[/\\](?:hooks[/\\]|CLAUDE\.md$|settings\.json$)/.test(target) ||
      target === 'tweakcc --apply' ||
      detail?.startsWith('tools.agent_behavior:'),
  );
  return targets.flatMap((client) => {
    const pickup = MCP_CLIENT_PICKUP[client as McpClientName];
    const prefix = `${client} (`;
    const wrote = writes.some((step) => step.detail?.startsWith(prefix));
    const needsClaudeRestart =
      claudeSetupChanged &&
      ['claude-code', 'claw-code'].includes(client) &&
      steps.some((step) => step.action === 'already_configured' && step.detail?.startsWith(prefix));
    return (wrote || needsClaudeRestart) && pickup && pickup !== 'hot-reload'
      ? [{ client, pickup }]
      : [];
  });
}

export function formatPickupHint(client: string, pickup: McpClientPickup): string {
  const label = MCP_CLIENT_DISPLAY_NAMES[client as McpClientName] ?? client;
  switch (pickup) {
    case 'restart-app':
      return `Restart ${label} to apply the changes.`;
    case 'restart-session':
      return `Restart the ${label} session to apply the changes.`;
    case 'reload-window':
      return `Reload the ${label} window to apply the changes.`;
    case 'hot-reload':
      return '';
  }
}
