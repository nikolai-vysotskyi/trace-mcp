/**
 * Pure builder for the daemon's `GET /health` response.
 *
 * Split out of cli.ts so it can be unit-tested without spinning up an HTTP
 * server. The daemon binds its listener BEFORE startup indexing begins
 * (see the `serve-http` action), so `/health` answers from the first
 * millisecond — but during the initial reindex of all registered projects the
 * daemon is alive yet not fully warmed. Clients must be able to tell
 * "starting up" apart from "dead" so they wait/back off instead of respawning
 * a perfectly live daemon (issue #237 — the restart-war root cause).
 *
 * Contract:
 *   - `startupComplete === false` → `status: "starting"`, `phase: "startup_index"`.
 *     Clients treat this as ALIVE.
 *   - `startupComplete === true`  → `status: "ok"`.
 */

export type HealthStatus = 'ok' | 'starting';

export interface HealthProject {
  root: string;
  status: string;
  /**
   * Error detail for a registered root that cannot be auto-loaded (dangerous
   * root or persisted quarantine). Mirrors the Rust daemon's `error` field.
   */
  error?: string;
  /**
   * Whether the project is currently resident in daemon memory (TRA-1996).
   * `GET /health` reports *residency*: idle-unloaded roots show
   * `status: "unloaded", resident: false`. `GET /api/projects` reports
   * *index-readiness* instead (same root shows `status: "ready"` there as
   * its last-known state, TRA-1052) — correlate the two surfaces via this
   * flag, not via `status`.
   */
  resident?: boolean;
}

export interface HealthPayload {
  status: HealthStatus;
  transport: 'http';
  version?: string;
  /**
   * Absolute state home (`TRACE_MCP_HOME` / `TRACE_MCP_DATA_DIR`) of the
   * running daemon. A stdio session may only proxy to a daemon whose data dir
   * matches its own — an isolated `TRACE_MCP_DATA_DIR` must never attach to
   * the live default-home daemon on the same port.
   */
  dataDir: string;
  uptime: number;
  pid: number;
  projects: HealthProject[];
  /** Present only while `status === "starting"`. */
  phase?: 'startup_index';
  /** Present only while `status === "starting"`: cheap per-project progress. */
  progress?: {
    projectsReady: number;
    projectsTotal: number;
  };
}

export interface BuildHealthPayloadInput {
  startupComplete: boolean;
  version?: string;
  dataDir: string;
  uptimeSeconds: number;
  pid: number;
  projects: HealthProject[];
}

/**
 * Overlay `missing` onto a loaded project list for roots that no longer
 * exist on disk (TRA-1715: deleted task workdir, unmounted volume). No
 * FSEvents drop may ever fire for such a root, so the rescan guard may
 * never run — the existence check here is the backstop that keeps /health
 * from advertising `ready` for a dead root. Pure: the filesystem predicate
 * is injected (production passes `fs.existsSync`), so this stays unit-
 * testable. Same `missing` vocabulary as the dashboard project health.
 */
export function withMissingRoots(
  projects: HealthProject[],
  exists: (root: string) => boolean,
): HealthProject[] {
  return projects.map((p) => (exists(p.root) ? p : { ...p, status: 'missing' }));
}
/**
 * Build the `/health` payload. Pure — no I/O, fully unit-testable.
 *
 * `projectsReady` counts projects whose status is `ready`; anything else
 * (starting/indexing/error/unloaded) is not yet ready. This is derived from
 * the project list the caller already assembled, so it costs nothing extra.
 */
export function buildHealthPayload(input: BuildHealthPayloadInput): HealthPayload {
  const { startupComplete, version, dataDir, uptimeSeconds, pid, projects } = input;

  const base: HealthPayload = {
    status: startupComplete ? 'ok' : 'starting',
    transport: 'http',
    version,
    dataDir,
    uptime: uptimeSeconds,
    pid,
    projects,
  };

  if (!startupComplete) {
    base.phase = 'startup_index';
    base.progress = {
      projectsReady: projects.filter((p) => p.status === 'ready').length,
      projectsTotal: projects.length,
    };
  }

  return base;
}
