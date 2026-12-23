/** Lazy runtime for the inline `index` command (loaded only when it runs). */
export { loadConfig } from '../config.js';
export { initializeDatabase } from '../db/schema.js';
export { Store } from '../db/store.js';
export { ensureGlobalDirs } from '../global.js';
export { IndexingPipeline } from '../indexer/pipeline.js';
export { logger } from '../logger.js';
export { PluginRegistry } from '../plugin-api/registry.js';
export { resolveDbPath, updateLastIndexed } from '../registry.js';
export { getQuarantineStore } from '../daemon/quarantine.js';
export { isDangerousProjectRoot } from '../dangerous-root.js';
