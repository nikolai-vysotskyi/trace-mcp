/**
 * Lazy runtime for the inline `serve` command. Loaded by `src/cli.ts` only
 * when the default stdio-serve command actually runs, so help/version and
 * every other CLI command never evaluate the session/daemon/config tree.
 *
 * SnapshotBackend and setupProject are loaded separately, on demand:
 * snapshot only when an indexed DB exists, setup only for an unregistered root.
 */
export { installProcessSafetyNet } from '../server/process-safety-net.js';
export { loadConfig, loadGlobalConfigRaw } from '../config.js';
export { runStdioSession, StdioSession } from '../daemon/router/session.js';
export { DEFAULT_DAEMON_PORT } from '../global.js';
export { attachFileLogging, logger } from '../logger.js';
export { findProjectRoot, resolveServeRoots } from '../project-root.js';
export { getProject, resolveDbPath } from '../registry.js';
export { scheduleBackgroundUpdate } from '../updater.js';
export { startServeGcPolicy } from '../daemon/gc-policy.js';
