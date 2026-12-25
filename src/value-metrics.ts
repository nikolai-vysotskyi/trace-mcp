/**
 * The desktop app's value metrics: what trace-mcp has actually given back to
 * this install beyond the single savings percentage.
 *
 * Every number here is read from a store trace-mcp already writes — no new
 * counters, no second accounting path:
 *
 *   measured / estimated tokens  PersistentSavings.measured and .total_tokens_saved
 *   calls saved                  measured calls behind the figure
 *   per-tool breakdown           PersistentSavings.per_tool
 *   packs used                   task_packs/<packId>.json written by get_task_context
 *   verify_patch results         pack.attempts + pack.lastResult written by verify_patch
 *
 * Missing or unreadable storage degrades to zeros/empty lists so an old install
 * reads as "nothing recorded yet", never as an error.
 */
import fs from 'node:fs';
import path from 'node:path';
import { type PersistentSavings } from './savings.js';
import { TASK_PACKS_DIR } from './tools/verification/pack-store.js';

export interface ValueToolRow {
  tool: string;
  calls: number;
  tokens_saved: number;
  /** Share of all tracked per-tool savings, 1 decimal. */
  share_pct: number;
}

export interface ValueMetrics {
  /** Tokens saved by calls whose responses were actually measured. */
  measured_tokens_saved: number;
  /** All-time estimate including calls recorded before measurement existed. */
  estimated_tokens_saved: number;
  /** Measured calls answered from the code graph instead of raw file reads. */
  calls_saved: number;
  /** Task packs built by get_task_context(mode: "pack"). */
  packs_used: number;
  /** Packs verify_patch has run against at least once. */
  packs_verified: number;
  /** Packs whose latest verify_patch result passed. */
  verify_passed: number;
  /** Packs whose latest verify_patch result failed. */
  verify_failed: number;
  /** Total verify_patch attempts across packs. */
  verify_attempts: number;
  /** Per-tool tracked savings, largest first. Empty when none exist. */
  per_tool: ValueToolRow[];
}

export interface BuildValueMetricsOptions {
  /** Override task_packs directory for tests. */
  packsDir?: string;
}

function toNonNegInt(value: unknown): number {
  const n = typeof value === 'number' ? value : Number(value);
  return Number.isFinite(n) && n > 0 ? Math.trunc(n) : 0;
}

interface PackSummary {
  attempts: number;
  passed: boolean;
  failed: boolean;
}

function readPackSummaries(dir: string): PackSummary[] {
  let names: string[];
  try {
    names = fs.readdirSync(dir).filter((name) => name.endsWith('.json'));
  } catch {
    return [];
  }
  const out: PackSummary[] = [];
  for (const name of names) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(fs.readFileSync(path.join(dir, name), 'utf8'));
    } catch {
      continue;
    }
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) continue;
    const pack = parsed as {
      attempts?: unknown;
      attempt?: unknown;
      lastResult?: { ok?: unknown } | null;
    };
    const attempts = toNonNegInt(pack.attempts ?? pack.attempt ?? 0);
    const hasResult = !!pack.lastResult && typeof pack.lastResult === 'object';
    const ok = hasResult ? (pack.lastResult as { ok?: unknown }).ok === true : false;
    out.push({
      attempts,
      passed: hasResult && ok,
      failed: hasResult && !ok && attempts > 0,
    });
  }
  return out;
}

/** Build value metrics from the persistent savings store and task packs. */
export function buildValueMetrics(
  store: PersistentSavings | null = null,
  options: BuildValueMetricsOptions = {},
): ValueMetrics {
  const measured = store?.measured;
  const measuredTokens = Math.max(0, Math.round(measured?.tokens_saved ?? 0));
  const estimatedTokens = Math.max(0, Math.round(store?.total_tokens_saved ?? 0));
  const callsSaved = Math.max(0, Math.round(measured?.calls ?? 0));

  let perToolTotal = 0;
  const rows: Array<{ tool: string; calls: number; tokens_saved: number }> = [];
  for (const [tool, rec] of Object.entries(store?.per_tool ?? {})) {
    const calls = toNonNegInt(rec?.calls);
    const tokensSaved = Math.max(0, Math.round(Number(rec?.tokens_saved) || 0));
    if (calls === 0 && tokensSaved === 0) continue;
    perToolTotal += tokensSaved;
    rows.push({ tool, calls, tokens_saved: tokensSaved });
  }
  rows.sort(
    (a, b) => b.tokens_saved - a.tokens_saved || b.calls - a.calls || a.tool.localeCompare(b.tool),
  );
  const perTool: ValueToolRow[] = rows.map((row) => ({
    ...row,
    share_pct: perToolTotal > 0 ? Math.round((row.tokens_saved / perToolTotal) * 1000) / 10 : 0,
  }));

  const packs = readPackSummaries(options.packsDir ?? TASK_PACKS_DIR);

  return {
    measured_tokens_saved: measuredTokens,
    estimated_tokens_saved: estimatedTokens,
    calls_saved: callsSaved,
    packs_used: packs.length,
    packs_verified: packs.filter((p) => p.attempts > 0 || p.passed || p.failed).length,
    verify_passed: packs.filter((p) => p.passed).length,
    verify_failed: packs.filter((p) => p.failed).length,
    verify_attempts: packs.reduce((sum, p) => sum + p.attempts, 0),
    per_tool: perTool,
  };
}
