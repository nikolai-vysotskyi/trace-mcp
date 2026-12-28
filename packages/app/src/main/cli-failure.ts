import type { ExecFileException } from 'node:child_process';
import type { McpClientPickup } from '../shared/mcp-detector-registry';

export function readCliReport(stdout: string): {
  steps?: { action: string; detail?: string }[];
  preflight?: { severity: string; message: string; hint?: string }[];
  clientActions?: { client: string; pickup: McpClientPickup }[];
} {
  try {
    const report = JSON.parse(stdout);
    return {
      steps: Array.isArray(report?.steps) ? report.steps : undefined,
      preflight: Array.isArray(report?.preflight) ? report.preflight : undefined,
      clientActions: Array.isArray(report?.clientActions) ? report.clientActions : undefined,
    };
  } catch {
    return {};
  }
}

export function describeCliFailure(
  error: Pick<ExecFileException, 'code' | 'killed' | 'signal'>,
  stdout: string,
  stderr: string,
): string {
  const report = readCliReport(stdout);
  const refusal = report.steps?.find((step) => step.detail?.startsWith('Error:'))?.detail;
  if (refusal) return refusal;
  const preflight = report.preflight?.find((check) => check.severity === 'error');
  if (preflight) return [preflight.message, preflight.hint].filter(Boolean).join(' ');

  const diagnostics = stderr.trim().split(/\r?\n/).flatMap((line) => {
    const message = line.trim();
    if (!message) return [];
    try {
      const log = JSON.parse(message);
      return log?.level >= 50 && typeof log.msg === 'string' ? [log.msg] : [];
    } catch {
      // Ignore Chromium diagnostics and a JSON log cut off by the subprocess.
      return /^\[\d+\/\d+|^\{"level":/.test(message) ? [] : [message];
    }
  });
  if (diagnostics.some((line) => /^(?:error: )?unknown (?:command|option)\b/i.test(line))) {
    return 'The installed trace-mcp CLI is older than this app. Run `npm i -g trace-mcp` to update it.';
  }
  const diagnostic = diagnostics.find((line) => /^(?:\w*Error:|Failed\b)/i.test(line));
  if (diagnostic) return diagnostic;
  if (error.killed && error.signal === 'SIGTERM') return 'The trace-mcp CLI timed out. Try again.';
  if (error.code === 'ENOENT') return 'The trace-mcp CLI could not be found. Check the installation.';
  if (diagnostics.length > 0) return diagnostics[0]!;
  if (error.signal) return `The trace-mcp CLI stopped (${error.signal}).`;
  if (error.code != null) return `The trace-mcp CLI failed (${error.code}).`;
  return 'The trace-mcp CLI failed.';
}
