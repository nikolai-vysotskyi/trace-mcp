/**
 * App-readable helpers over the persisted quality-economy ledger.
 *
 * API routes / desktop app surfaces should call these rather than composing
 * SQL or aggregation themselves:
 *   - `readQualityLedger(store, opts)`        → rows
 *   - `readQualityLedgerReport(store, opts)`  → full per-client/tool/session report
 *   - `readQualityReceipt(store, opts)`       → compact bounded receipt
 *
 * No side effects beyond the read; callers own the AnalyticsStore lifecycle.
 */

import type { AnalyticsStore, QualityLedgerQuery } from './analytics-store.js';
import {
  buildQualityLedgerReport,
  buildQualityReceipt,
  type QualityLedgerEntry,
  type QualityLedgerReport,
  type QualityReceipt,
  type QualityReceiptOptions,
  type QualityReportOptions,
} from './quality-ledger.js';

export interface QualityLedgerSource {
  getQualityLedger(opts?: QualityLedgerQuery): QualityLedgerEntry[];
}

export type QualityReportReadOptions = QualityLedgerQuery & QualityReportOptions;
export type QualityReceiptReadOptions = QualityLedgerQuery & QualityReceiptOptions;

function queryOf(opts: QualityLedgerQuery): QualityLedgerQuery {
  return {
    ...(opts.sessionId !== undefined ? { sessionId: opts.sessionId } : {}),
    ...(opts.client !== undefined ? { client: opts.client } : {}),
    ...(opts.projectId !== undefined ? { projectId: opts.projectId } : {}),
    ...(opts.since !== undefined ? { since: opts.since } : {}),
    ...(opts.until !== undefined ? { until: opts.until } : {}),
    ...(opts.limit !== undefined ? { limit: opts.limit } : {}),
  };
}

/** Read raw ledger rows with optional session/client/project/time filters. */
export function readQualityLedger(
  store: Pick<AnalyticsStore, 'getQualityLedger'> | QualityLedgerSource,
  query: QualityLedgerQuery = {},
): QualityLedgerEntry[] {
  return store.getQualityLedger(queryOf(query));
}

/** Read filtered rows and aggregate them into the full app report. */
export function readQualityLedgerReport(
  store: Pick<AnalyticsStore, 'getQualityLedger'> | QualityLedgerSource,
  opts: QualityReportReadOptions = {},
): QualityLedgerReport {
  const { sessionId, client, projectId, since, until, limit, ...reportOpts } = opts;
  const rows = store.getQualityLedger(
    queryOf({ sessionId, client, projectId, since, until, limit }),
  );
  return buildQualityLedgerReport(rows, reportOpts);
}

/** Read filtered rows and build the compact bounded receipt. */
export function readQualityReceipt(
  store: Pick<AnalyticsStore, 'getQualityLedger'> | QualityLedgerSource,
  opts: QualityReceiptReadOptions = {},
): QualityReceipt {
  const { projectId, since, until, limit, ...rest } = opts;
  const rows = store.getQualityLedger(
    queryOf({ sessionId: opts.sessionId, client: opts.client, projectId, since, until, limit }),
  );
  return buildQualityReceipt(rows, rest);
}
