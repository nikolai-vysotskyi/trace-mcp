import { describe, expect, it } from 'vitest';
import { describeCliFailure } from '../cli-failure';

const info = [
  JSON.stringify({ level: 30, msg: 'Schema migration applied' }),
  JSON.stringify({ level: 30, msg: 'Detected implicit workspaces' }),
].join('\n');

describe('CLI failures shown in the desktop app', () => {
  it('reports the timeout when stderr only contains progress logs', () => {
    const error = Object.assign(new Error(`Command failed\n${info}`), {
      killed: true,
      signal: 'SIGTERM' as const,
    });
    expect(describeCliFailure(error, '', info)).toBe('The trace-mcp CLI timed out. Try again.');
  });

  it('shows the exception message without the stack or the progress logs', () => {
    const diagnostic = 'Error: Could not write MCP configuration.';
    expect(describeCliFailure({ code: 1 }, '', `${info}\n${diagnostic}\n    at writeConfig`)).toBe(diagnostic);
  });

  it('shows the structured error from preflight with its recovery hint', () => {
    const stdout = JSON.stringify({ preflight: [
      { severity: 'warn', message: 'No clients detected.' },
      { severity: 'error', message: 'Config directory is read-only.', hint: 'Check its permissions.' },
    ] });
    expect(describeCliFailure({ code: 1 }, stdout, info)).toBe(
      'Config directory is read-only. Check its permissions.',
    );
  });
});
