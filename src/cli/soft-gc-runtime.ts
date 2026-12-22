/**
 * Lazy runtime for the soft-GC sweep (`softGcSweep` in `src/cli.ts`).
 *
 * The sweep runs after the session/daemon is already answering, so its
 * registry/config/prune dependencies do not belong on the startup import
 * path. Loaded on demand from the sweep helper.
 */
export { pruneIndexDir } from './prune.js';
export { sweepImplicitProjects, sweepMissingRoots } from '../registry.js';
export { pruneProjectConfigSections } from '../config-jsonc.js';
export {
  DECISIONS_DB_PATH,
  TOPOLOGY_DB_PATH,
  TRACE_MCP_HOME,
} from '../global.js';
export { sweepOrphanTmpFilesUnderHome } from '../utils/atomic-write.js';
export { sweepSessionFiles } from '../session/sweeper.js';
export { TopologyStore } from '../topology/topology-db.js';
export { DecisionStore } from '../memory/decision-store.js';
export { sweepOrphanDbSidecars } from '../utils/db-family.js';
export { logger } from '../logger.js';
