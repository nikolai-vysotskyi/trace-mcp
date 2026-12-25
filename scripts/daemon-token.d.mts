export const DAEMON_TOKEN_FILENAME: string;

export function resolveTraceStateHome(env?: NodeJS.ProcessEnv, home?: string): string;
export function readDaemonToken(dataDir?: string): string | null;
export function daemonAuthHeaders(dataDir?: string): Record<string, string>;
