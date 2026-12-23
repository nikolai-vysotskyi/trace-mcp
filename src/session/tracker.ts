/**
 * Session tracker — re-exports SavingsTracker as SessionTracker.
 * Matches the import expected by server.ts.
 */

export type {
  ConfidenceOutcome,
  EvidenceOutcome,
  FreshnessOutcome,
  PersistentSavings,
  QualityCallEvent,
  QualityClient,
  QualityLedgerEntry,
  QualityLedgerReport,
  QualityReceipt,
  QualityReceiptOptions,
  QualityReportOptions,
  SavingsQualityDefaults,
  SavingsQualityMeta,
  SessionStats,
  ToolCallRecord,
} from '../savings.js';
export { SavingsTracker as SessionTracker } from '../savings.js';
