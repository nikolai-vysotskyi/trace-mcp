/** Lazy runtime for the inline `index-file` command (loaded only when it runs). */
export {
  describeIndexFileOutcome,
  dispatchIndexFile,
  indexFilePathForProject,
  resolveIndexFileProjectRoot,
} from './index-file.js';
export { loadConfig } from '../config.js';
export { isDaemonRunning } from '../daemon/client.js';
export { initializeDatabase } from '../db/schema.js';
export { Store } from '../db/store.js';
export { DEFAULT_DAEMON_PORT, ensureGlobalDirs } from '../global.js';
export { IndexingPipeline } from '../indexer/pipeline.js';
export { PluginRegistry } from '../plugin-api/registry.js';
export { getProject, resolveDbPath } from '../registry.js';
