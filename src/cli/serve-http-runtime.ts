/**
 * Lazy runtime for the inline `serve-http` daemon command. `src/cli.ts`
 * imports this module only inside that command's action, so the daemon's
 * manager/pipeline/API/tool-family tree is never evaluated while listing
 * help, running a small CLI command, or booting the stdio proxy path.
 */
export { installProcessSafetyNet } from '../server/process-safety-net.js';
export { armBoundedExit, DAEMON_SHUTDOWN_DEADLINE_MS } from '../server/bounded-shutdown.js';
export { trackHttpConnections } from '../server/http-connection-tracker.js';
export {
  clearOwnDaemonPidFile,
  checkDaemonRuntimeIntact,
  describeStopContext,
  ephemeralServeHttpRefusal,
  getLaunchdLastExit,
  logPreviousExit,
  PID_REASSERT_INTERVAL_MS,
  reassertOwnDaemonPidFile,
  startDaemonLogRotation,
  writeOwnDaemonPidFile,
} from '../daemon/lifecycle.js';
export {
  installDaemonExitBreadcrumb,
  noteDaemonShutdownReason,
} from '../daemon/exit-breadcrumb.js';
export { multicaTaskDaemonRefusal } from '../daemon/multica-task-guard.js';
export {
  logUncleanStopDiagnosis,
  readRecentOomCrashesWithDiagnostics,
  readRecentStallAlerts,
  STALL_ALERTS_FILENAME,
  summarizeStallAlerts,
} from '../daemon/unclean-stop.js';
export { startHeapGuard } from '../daemon/heap-guard.js';
export { startServeGcPolicy } from '../daemon/gc-policy.js';
export {
  readDaemonReliabilityCounters,
  recordDaemonCleanStop,
  recordDaemonStart,
} from '../telemetry/usage-ping.js';
export { StreamableHTTPServerTransport } from '@modelcontextprotocol/sdk/server/streamableHttp.js';
export { stripRedundantSchemaKeyword } from '../server/schema-shim.js';
export { isInitializeRequest } from '@modelcontextprotocol/sdk/types.js';
export { aiTracker } from '../ai/index.js';
export { detectCoverageRecursive } from '../analytics/tech-detector.js';
export { sweepOrphanStatusSentinels, sweepTopLevelOrphanDbs } from './prune.js';
export {
  sweepMissingRoots,
  getProject,
  listProjects,
  pruneStaleProjects,
  resolveRegisteredAncestor,
  sweepEphemeralDbs,
  updateLastIndexed,
} from '../registry.js';
export {
  findForbiddenSettingsChanges,
  loadConfig,
  loadGlobalConfigRaw,
  redactSettingsSecrets,
  stripRedactedSettingsSecrets,
  validateConfigUpdate,
} from '../config.js';
export {
  saveGlobalSettingsJsonc,
  updateLocalProjectSecurityJsonc,
  updateProjectSecurityJsonc,
} from '../config-jsonc.js';
export {
  raisedByteLimit,
  raisedFileLimit,
  resolveLimitPolicy,
} from '../shared/limits.js';
export {
  daemonTokenPath,
  ensureDaemonToken,
  readDaemonToken,
} from '../daemon/daemon-token.js';
export {
  APP_RENDERER_ORIGIN,
  buildMcpAllowedHosts,
  evaluateHttpBoundary,
  evaluatePreflight,
  isAllowedOrigin,
} from '../daemon/http-boundary.js';
export { buildHealthPayload, withMissingRoots } from '../daemon/health-payload.js';
export { buildApiProjectsList } from '../daemon/api-projects-payload.js';
export { DaemonIdleMonitor } from '../daemon/idle-monitor.js';
export { MemoryScheduler } from '../memory/scheduler/memory-scheduler.js';
export { ProjectManager } from '../daemon/project-manager.js';
export { createDaemonProjectRelay } from '../daemon/project-relay.js';
export {
  acceptReindexFile,
  beginReindex,
  countReindexingProjects,
  handleReindexFile,
  isProjectStopping,
  isReindexing,
  markProjectStopping,
} from '../daemon/reindex-file-handler.js';
export { startVitalsLog } from '../daemon/vitals-log.js';
export { armStartupWatchdog } from '../daemon/startup-watchdog.js';
export { getDroppedEventStats } from '../indexer/watcher.js';
export { Store } from '../db/store.js';
export {
  DAEMON_LOG_PATH,
  DEFAULT_DAEMON_PORT,
  ensureGlobalDirs,
  EPHEMERAL_INDEX_DIR,
  getAutoRegisterMode,
  GLOBAL_CONFIG_PATH,
  INDEX_DIR,
  TOPOLOGY_DB_PATH,
} from '../global.js';
export { DecisionStore } from '../memory/decision-store.js';
export { sweepOrphanedSessionDbs } from '../daemon/router/session-db.js';
export { readIndexTruncation } from '../indexer/pipeline.js';
export { IndexAbortedError } from '../indexer/index-abort.js';
export { logger } from '../logger.js';
export { ensureInitialized, warmUpGrammars } from '../parser/tree-sitter.js';
export { checkBindHost, isLoopbackHost } from '../daemon/bind-host.js';
export { findProjectRoot, hasRootMarkers } from '../project-root.js';
export { sweepEphemeralTopology } from '../daemon/project-artifacts.js';
export { isKnownSubproject, resolveDeepestKnownRoot } from '../subproject/resolve.js';
export {
  getWorktreeDelta,
  resolveWorktreeLink,
  summarizeWorktreeDelta,
} from '../worktree-delta.js';
export { resolveWorktreeIndexSettings, WorktreeIndexManager } from '../daemon/worktree-index.js';
export {
  buildProjectNotFoundError,
  buildResolutionFailureError,
  extractRpcId,
} from '../daemon/mcp-error-response.js';
export { resolveProjectForMcpRequest } from '../daemon/mcp-project-router.js';
export { handleGraphSmellsRequest } from '../daemon/rest/graph-smells-routes.js';
export { recordUnresolvableResolution } from '../daemon/resolution-telemetry.js';
export {
  collectIdleSessions,
  dropSessionBookkeeping,
  resolveSessionIdleMs,
  teardownProjectBookkeeping as teardownProjectBookkeepingImpl,
} from '../daemon/project-bookkeeping.js';
export {
  clearKeyForTerminalEvent as clearProgressKeyForTerminalEvent,
  maybePruneOnHighWatermark as maybePruneProgressThrottle,
  shouldEmitThrottledEvent as shouldEmitProgressEvent,
} from '../daemon/progress-throttle.js';
export { handleAskSessionsRequest } from '../api/ask-sessions-routes.js';
export { handleDashboardRequest } from '../api/dashboard-routes.js';
export { handleJournalStatsRequest } from '../api/journal-stats-routes.js';
export { handleMemoryRequest } from '../api/memory-routes.js';
export { handleProjectStatsRequest } from '../api/project-stats-routes.js';
export { buildProjectFilesQuery } from '../api/project-files-query.js';
export { parseProjectSecurityQuery } from '../api/project-security-query.js';
export { parseProjectSmellsQuery } from '../api/project-smells-query.js';
export { parseProjectCoverageQuery } from '../api/project-coverage-query.js';
export {
  getCachedCoverage,
  setCachedCoverage,
  invalidateCoverageCache,
} from '../api/coverage-cache.js';
export { buildSymbolsSearchQuery } from '../api/symbols-search-query.js';
export { buildMemoryReport } from '../daemon/memory-report.js';
export { getTreeCacheStats } from '../parser/tree-cache.js';
export { buildJournalEvent, buildJournalSnapshot } from '../server/journal-broadcast.js';
export { createServer } from '../server/server.js';
export { SubprojectManager } from '../subproject/manager.js';
export { buildGraphData, generateHtml } from '../tools/analysis/visualize.js';
export { scanCodeSmells } from '../tools/quality/code-smells.js';
export { scanSecurity } from '../tools/quality/security-scan.js';
export { TopologyStore } from '../topology/topology-db.js';
export { checkAndInstallUpdate, scheduleBackgroundUpdate, semverGt } from '../updater.js';
export { EventLoopLagMonitor, yieldToEventLoopFair } from '../utils/event-loop.js';
export { StallWatchdog } from '../utils/stall-watchdog.js';
export { sqliteUtcToIso } from '../utils/sqlite-time.js';
export { ProjectResourcePool } from '../daemon/resource-pool.js';
export { ActivityStore } from '../session/activity-store.js';
export { isDangerousProjectRoot } from '../dangerous-root.js';
export {
  getQuarantineStore,
  ProjectQuarantinedError,
  QuarantineStore,
  quarantineHeapPressureRoots,
  resetHeapPressureQuarantine,
  type QuarantineEntry,
  type QuarantineReason,
} from '../daemon/quarantine.js';
export { ProjectLimitExceededError } from '../daemon/project-limits.js';
