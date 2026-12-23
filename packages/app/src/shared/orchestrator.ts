/**
 * Orchestrator (Orchestrator.inc / AO) connector helpers.
 *
 * Orchestrator is an MCP client host: its local daemon supervises parallel
 * coding-agent sessions and gives every session the connectors registered with
 * `ao connector`. Connectors are owned by that daemon, not a file trace-mcp
 * should edit, so list/add/remove all go through the `ao` CLI.
 *
 * Everything here takes the resolved home directory and process environment so
 * tests can point at a temp home + fake `ao` binary without touching a real
 * `~/.ao` data directory or live connectors.
 */

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

export interface OrchestratorConnector {
  key: string;
  name?: string;
  transport?: string;
  command?: string;
  args?: string[];
  url?: string;
  enabled?: boolean;
  [key: string]: unknown;
}

export interface OrchestratorCliResult {
  ok: boolean;
  stdout: string;
  error?: string;
}

function isFile(candidate: string): boolean {
  try {
    return fs.statSync(candidate).isFile();
  } catch {
    return false;
  }
}

function aoBinaryNames(platform: NodeJS.Platform): string[] {
  // Orchestrator ships a real `ao.exe` on Windows; the CLI installer is
  // macOS/Linux-only, and Windows gets the desktop app's bundled binary.
  // Deliberately no `.cmd` candidate: Node's execFileSync cannot spawn batch
  // files without a shell, so resolving one would guarantee every connector
  // command fails.
  return platform === 'win32' ? ['ao.exe'] : ['ao'];
}

/**
 * Default `ao` location when the CLI is not installed yet. Used only as a
 * display/config anchor for a missing client row; never executed.
 */
export function defaultOrchestratorCliPath(
  home: string,
  env: NodeJS.ProcessEnv = process.env,
  platform: NodeJS.Platform = process.platform,
): string {
  const installDir = env.AO_INSTALL_BIN_DIR?.trim();
  const binDir = installDir || path.join(home, '.local', 'bin');
  return path.join(binDir, platform === 'win32' ? 'ao.exe' : 'ao');
}

/**
 * Locate the `ao` binary. Checks an explicit test override, AO_INSTALL_BIN_DIR,
 * Orchestrator's known install locations under the given home, then PATH.
 * HOME-relative candidates come before PATH so a customHome test never picks
 * up an unrelated real install from the host's PATH.
 */
export function resolveOrchestratorCli(
  home: string,
  env: NodeJS.ProcessEnv = process.env,
  platform: NodeJS.Platform = process.platform,
): string | null {
  const names = aoBinaryNames(platform);
  const override = env.TRACE_MCP_AO_BIN?.trim() || env.TRACE_MCP_AO_CLI?.trim();
  if (override && isFile(override)) return override;

  const candidates: string[] = [];
  const installDir = env.AO_INSTALL_BIN_DIR?.trim();
  if (installDir) {
    for (const name of names) candidates.push(path.join(installDir, name));
  }
  // `~/.local/bin/ao` is the CLI installer's link; the desktop app links `ao`
  // onto PATH too. The CLI-only install keeps its host package under
  // `~/.ao/host` (current release at `~/.ao/host/current/resources/daemon/ao`).
  for (const name of names) {
    candidates.push(path.join(home, '.local', 'bin', name));
    candidates.push(path.join(home, '.ao', 'host'));
    candidates.push(path.join(home, '.ao', 'host', name));
    candidates.push(path.join(home, '.ao', 'host', 'bin', name));
    candidates.push(path.join(home, '.ao', 'host', 'current', 'resources', 'daemon', name));
    candidates.push(path.join(home, '.ao', 'host', 'current', name));
    candidates.push(path.join(home, '.ao', 'bin', name));
  }
  for (const candidate of candidates) {
    if (isFile(candidate)) return candidate;
  }

  const pathVar = env.PATH ?? env.Path ?? '';
  for (const dir of pathVar.split(path.delimiter)) {
    if (!dir) continue;
    for (const name of names) {
      const candidate = path.join(dir, name);
      if (isFile(candidate)) return candidate;
    }
  }
  return null;
}

/**
 * Run one `ao` command (arguments after the binary name). Returns a result
 * object rather than throwing so callers can map failures to the client-status
 * contract without losing the CLI's own error text.
 */
export function runOrchestratorCli(
  aoCli: string,
  args: string[],
  timeoutMs = 15_000,
): OrchestratorCliResult {
  try {
    const stdout = execFileSync(aoCli, args, {
      encoding: 'utf-8',
      timeout: timeoutMs,
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
      maxBuffer: 4 * 1024 * 1024,
    });
    return { ok: true, stdout: typeof stdout === 'string' ? stdout : String(stdout ?? '') };
  } catch (err) {
    const failure = err as NodeJS.ErrnoException & {
      stdout?: string | Buffer;
      stderr?: string | Buffer;
    };
    const stderr =
      typeof failure.stderr === 'string'
        ? failure.stderr
        : failure.stderr
          ? failure.stderr.toString()
          : '';
    const stdout =
      typeof failure.stdout === 'string'
        ? failure.stdout
        : failure.stdout
          ? failure.stdout.toString()
          : '';
    return {
      ok: false,
      stdout,
      error: stderr.trim() || failure.message || 'Orchestrator CLI failed',
    };
  }
}

/** Parse `ao connector list --json` output into a connector array. */
export function parseOrchestratorConnectorList(
  stdout: string,
): { ok: boolean; connectors: OrchestratorConnector[]; error?: string } {
  try {
    const parsed = JSON.parse(stdout) as unknown;
    const raw = Array.isArray(parsed)
      ? parsed
      : ((parsed as { connectors?: unknown } | null)?.connectors ?? []);
    if (!Array.isArray(raw)) {
      return { ok: false, connectors: [], error: 'Unexpected connector list shape' };
    }
    const connectors = raw.filter(
      (entry): entry is OrchestratorConnector =>
        Boolean(entry) &&
        typeof entry === 'object' &&
        typeof (entry as { key?: unknown }).key === 'string',
    );
    return { ok: true, connectors };
  } catch (err) {
    return {
      ok: false,
      connectors: [],
      error: `Could not parse Orchestrator connector list: ${(err as Error).message}`,
    };
  }
}

export function listOrchestratorConnectors(aoCli: string): {
  ok: boolean;
  connectors: OrchestratorConnector[];
  error?: string;
} {
  const result = runOrchestratorCli(aoCli, ['connector', 'list', '--json'], 10_000);
  if (!result.ok) {
    return { ok: false, connectors: [], error: result.error };
  }
  return parseOrchestratorConnectorList(result.stdout);
}

/** Whether a connector matches the trace-mcp stdio entry, ignoring the key. */
export function orchestratorConnectorMatches(
  connector: OrchestratorConnector,
  launcherPath: string,
  args: string[],
): boolean {
  if (!orchestratorConnectorEnabled(connector)) return false;
  if (connector.transport != null && connector.transport !== 'stdio') return false;
  if (connector.command !== launcherPath) return false;
  const currentArgs = Array.isArray(connector.args) ? connector.args : [];
  return JSON.stringify(currentArgs) === JSON.stringify(args);
}

/** Whether a connector is enabled for new sessions (omitted means enabled). */
export function orchestratorConnectorEnabled(
  connector: OrchestratorConnector | null | undefined,
): boolean {
  return connector?.enabled !== false;
}

/** Pinpoint the drifted field for the UI tooltip, mirroring other clients. */
export function pinpointOrchestratorConnectorDrift(
  connector: OrchestratorConnector,
  launcherPath: string,
  args: string[],
): string {
  if (!orchestratorConnectorEnabled(connector)) return 'enabled';
  if (connector.command !== launcherPath) return 'command';
  const currentArgs = Array.isArray(connector.args) ? connector.args : [];
  if (JSON.stringify(currentArgs) !== JSON.stringify(args)) return 'args';
  if (connector.transport != null && connector.transport !== 'stdio') return 'fields';
  return 'fields';
}
