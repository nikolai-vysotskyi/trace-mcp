/**
 * Bridge between parsed session logs and the quality-economy ledger.
 *
 * Only trace-mcp's own tool calls enter the ledger: the baseline question
 * ("what would a naive file read have cost?") has no meaning for a native Read
 * — that *is* the baseline. Retry detection and outcome labels are derived
 * here from fields the parser already extracted; no raw file paths, params or
 * result text are copied into ledger events.
 */

import { createHash } from 'node:crypto';
import path from 'node:path';
import { projectHash } from '../global.js';
import { resolveClientAttribution } from '../session/client-attribution.js';
import type { ParsedSession, ToolCallEvent } from './log-parser.js';
import { isTraceToolServer, rawCostFor } from './quality-baseline.js';
import {
  aggregateQualityEvents,
  analyzeResultOutcome,
  makeQualityCallEvent,
  type QualityCallEvent,
  type QualityLedgerEntry,
} from './quality-ledger.js';

/** Opaque dedup/retry fingerprint; the raw params never leave this function. */
function callFingerprint(tc: ToolCallEvent): string {
  let paramKey = '';
  try {
    paramKey = JSON.stringify(tc.inputParams ?? {});
  } catch {
    paramKey = '';
  }
  return createHash('sha256')
    .update(`${tc.toolName}\u0000${tc.targetFile ?? ''}\u0000${paramKey}`, 'utf8')
    .digest('hex')
    .slice(0, 12);
}

function projectIdFor(projectPath: string | undefined): string {
  if (!projectPath || !projectPath.trim()) return 'unknown';
  try {
    return projectHash(path.resolve(projectPath));
  } catch {
    return 'unknown';
  }
}

/**
 * Convert one parsed session into ledger call events.
 *
 * Client attribution uses the explicit client captured at log discovery
 * (`ParsedSession.summary.client`), then the provider id, then the Orchestrator
 * worktree path heuristic. The live process environment is deliberately NOT
 * consulted: it describes the current command, not a historical log file.
 */
export function parsedSessionToQualityEvents(parsed: ParsedSession): QualityCallEvent[] {
  const summary = parsed.summary;
  const projectId = projectIdFor(summary.projectPath);
  const client = resolveClientAttribution({
    clientName: summary.client,
    projectPath: summary.projectPath,
    env: {},
  });

  const events: QualityCallEvent[] = [];
  const seenFingerprints = new Set<string>();
  const lastFailedByTool = new Map<string, boolean>();

  for (const tc of parsed.toolCalls) {
    if (!isTraceToolServer(tc.toolServer)) continue;

    const tool = tc.toolShortName || tc.toolName || 'unknown';
    const result = parsed.toolResults.get(tc.toolId);
    const failed = !!result?.isError;
    const semanticDegraded = !!result?.semanticDegraded;

    // Prefer outcome labels extracted by the parser (which saw the result text);
    // fall back to structural flags when parsing older fixtures or records.
    const fallback = analyzeResultOutcome({
      outputSizeChars: result?.outputSizeChars ?? 0,
      isError: failed,
      semanticDegraded,
    });
    const evidence = result?.evidence ?? fallback.evidence;
    const confidence = result?.confidence ?? fallback.confidence;
    const freshness = result?.freshness ?? fallback.freshness;

    const outputChars = result?.outputSizeChars ?? 0;
    // Same chars/3.5 estimate tool_calls.output_tokens_estimate uses.
    const served = Math.ceil(outputChars / 3.5);

    const fingerprint = callFingerprint(tc);
    const priorSeen = seenFingerprints.has(fingerprint);
    const priorFailed = lastFailedByTool.get(tool) === true;
    const retry = priorSeen || priorFailed;
    seenFingerprints.add(fingerprint);
    lastFailedByTool.set(tool, failed);

    events.push(
      makeQualityCallEvent({
        tool,
        session_id: summary.sessionId,
        project_id: projectId,
        client,
        timestamp: tc.timestamp || summary.startedAt || undefined,
        model: tc.model || summary.model || null,
        served_tokens: served,
        baseline_tokens: rawCostFor(tool),
        failed,
        retry,
        evidence,
        confidence,
        freshness,
      }),
    );
  }

  return events;
}

/** Convenience: parsed session -> aggregated (session, tool) ledger rows. */
export function parsedSessionToQualityEntries(parsed: ParsedSession): QualityLedgerEntry[] {
  return aggregateQualityEvents(parsedSessionToQualityEvents(parsed));
}
