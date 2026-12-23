/**
 * Code-link validation for decisions.
 *
 * `decision-verification.ts` answers the git-aware question "does the linked
 * symbol still resolve / is its source unchanged since capture?". This module
 * adds the cheap, deterministic link sanity layer that runs without git:
 *
 *   - `unlinked`       — no symbol/file anchor at all (not stale, just loose)
 *   - `invalid_symbol` — whitespace / control-character symbol id
 *   - `invalid_path`   — blank or malformed file_path
 *   - `path_escape`    — relative path resolves outside project_root (or an
 *                        absolute path points outside it)
 *   - `file_missing`   — the linked file no longer exists on disk (only when
 *                        project_root itself exists, so fixtures/fake paths
 *                        fail open)
 *   - `symbol_missing` / `code_changed` — forwarded from the git verifier or
 *                        pre-computed row annotations (`stale` / `verification`)
 *
 * Everything is fail-open: an FS or index error never marks a decision stale.
 * No schema/storage change is involved.
 */

import fs from 'node:fs';
import path from 'node:path';
import type { Store } from '../db/store.js';
import type { DecisionRow } from './decision-types.js';
import { verifyDecision } from './decision-verification.js';

export type CodeLinkStatus =
  | 'ok'
  | 'unlinked'
  | 'invalid_symbol'
  | 'invalid_path'
  | 'path_escape'
  | 'file_missing'
  | 'symbol_missing'
  | 'code_changed';

export interface CodeLinkValidation {
  status: CodeLinkStatus;
  /** True when the link is definitely broken/meaningless and should be penalised. */
  stale: boolean;
  /** All applicable issues (most severe first). Empty when ok/unlinked. */
  reasons: string[];
  /** True when the row carries a symbol_id or file_path anchor. */
  anchored: boolean;
}

export interface CodeLinkValidationOptions {
  /** Absolute project root used for path containment + on-disk existence checks. */
  projectRoot?: string;
  /** Optional code index. When supplied and the row has a symbol_id, the
   *  git-aware verifier runs (using pre-computed annotations when present). */
  store?: Store | null;
  /** Set false for pure path-syntax validation (no fs stat). Default true. */
  checkFilesystem?: boolean;
}

type AnnotatedDecisionRow = DecisionRow & {
  verification?: string;
  stale?: boolean;
};

const STATUS_SEVERITY: Record<CodeLinkStatus, number> = {
  symbol_missing: 7,
  code_changed: 6,
  path_escape: 5,
  invalid_path: 4,
  invalid_symbol: 3,
  file_missing: 2,
  ok: 1,
  unlinked: 0,
};

const STALE_STATUSES = new Set<CodeLinkStatus>([
  'symbol_missing',
  'code_changed',
  'path_escape',
  'invalid_path',
  'invalid_symbol',
  'file_missing',
]);

/** True only for a real parent-directory escape (not `..hidden/file.ts`). */
function escapesRoot(rel: string): boolean {
  return rel === '..' || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel);
}

function rootExists(projectRoot: string): boolean {
  try {
    return fs.statSync(projectRoot).isDirectory();
  } catch {
    return false;
  }
}

/**
 * Validate a single decision's code link. Pure/fail-open apart from optional
 * `fs.statSync` / injected `Store` reads. Never throws.
 */
export function validateDecisionCodeLink(
  row: Pick<DecisionRow, 'symbol_id' | 'file_path' | 'created_at' | 'project_root'> &
    Partial<Pick<AnnotatedDecisionRow, 'verification' | 'stale'>>,
  opts: CodeLinkValidationOptions = {},
): CodeLinkValidation {
  const statuses: CodeLinkStatus[] = [];
  const reasons: string[] = [];
  const symbolId = (row.symbol_id ?? '').trim();
  const filePath = (row.file_path ?? '').trim();
  const anchored = symbolId.length > 0 || filePath.length > 0;

  // Forward pre-computed git verification annotations (verifyDecisions/compact)
  // before doing our own work — callers already paid for that answer.
  const annotation = (row as AnnotatedDecisionRow).verification;
  if (annotation === 'symbol_missing') {
    statuses.push('symbol_missing');
    reasons.push('symbol_missing');
  } else if (annotation === 'code_changed') {
    statuses.push('code_changed');
    reasons.push('code_changed');
  } else if ((row as AnnotatedDecisionRow).stale === true) {
    statuses.push('code_changed');
    reasons.push('code_changed');
  }

  if (!anchored) {
    if (statuses.length > 0) {
      return finalize(statuses, reasons, false);
    }
    return { status: 'unlinked', stale: false, reasons: [], anchored: false };
  }

  // ── Symbol id sanity ───────────────────────────────────────────────
  if (symbolId) {
    if (/[\u0000-\u001f\u007f]/.test(symbolId)) {
      statuses.push('invalid_symbol');
      reasons.push('invalid_symbol');
    }
  }

  // ── File path syntax + containment + on-disk existence ─────────────
  let resolvedPath: string | null = null;
  let rootResolved: string | null = null;
  if (filePath) {
    if (/[\u0000-\u001f\u007f]/.test(filePath)) {
      statuses.push('invalid_path');
      reasons.push('invalid_path');
    } else {
      const projectRoot = opts.projectRoot ?? row.project_root ?? '';
      const hasRoot = typeof projectRoot === 'string' && projectRoot.trim().length > 0;
      if (hasRoot) {
        try {
          rootResolved = path.resolve(projectRoot);
        } catch {
          rootResolved = null;
        }
      }

      if (path.isAbsolute(filePath)) {
        resolvedPath = path.resolve(filePath);
        if (rootResolved) {
          const rel = path.relative(rootResolved, resolvedPath);
          if (escapesRoot(rel)) {
            statuses.push('path_escape');
            reasons.push('path_escape');
            resolvedPath = null;
          }
        }
      } else if (rootResolved) {
        resolvedPath = path.resolve(rootResolved, filePath);
        const rel = path.relative(rootResolved, resolvedPath);
        if (escapesRoot(rel)) {
          statuses.push('path_escape');
          reasons.push('path_escape');
          resolvedPath = null;
        }
      } else {
        // No root to resolve against; a normalized path that still leads with
        // a parent traversal is structurally invalid as a repo-relative anchor.
        const normalized = path.normalize(filePath);
        if (
          normalized === '..' ||
          normalized.startsWith(`..${path.sep}`) ||
          path.isAbsolute(normalized)
        ) {
          statuses.push('path_escape');
          reasons.push('path_escape');
        }
      }

      if (
        opts.checkFilesystem !== false &&
        resolvedPath &&
        rootResolved &&
        rootExists(rootResolved)
      ) {
        try {
          fs.statSync(resolvedPath);
        } catch (err) {
          // Fail open: only a definitively absent entry (ENOENT/ENOTDIR) is
          // `file_missing`. Permission/IO errors must not mark a row stale.
          const code = (err as NodeJS.ErrnoException | undefined)?.code;
          if (code === 'ENOENT' || code === 'ENOTDIR') {
            statuses.push('file_missing');
            reasons.push('file_missing');
          }
        }
      }
    }
  }

  // ── Optional git-aware symbol verification ─────────────────────────
  if (symbolId && opts.store && statuses.length === 0) {
    try {
      const v = verifyDecision(
        {
          symbol_id: symbolId,
          file_path: filePath || null,
          created_at: row.created_at,
        },
        opts.store,
        opts.projectRoot ?? row.project_root,
      );
      if (v.verification === 'symbol_missing') {
        statuses.push('symbol_missing');
        reasons.push('symbol_missing');
      } else if (v.verification === 'code_changed') {
        statuses.push('code_changed');
        reasons.push('code_changed');
      }
    } catch {
      /* fail-open */
    }
  }

  if (statuses.length === 0) {
    return { status: 'ok', stale: false, reasons: [], anchored: true };
  }
  return finalize(statuses, reasons, anchored);
}

function finalize(
  statuses: CodeLinkStatus[],
  reasons: string[],
  anchored: boolean,
): CodeLinkValidation {
  const uniqueReasons = [...new Set(reasons)];
  const uniqueStatuses = [...new Set(statuses)];
  let best: CodeLinkStatus = uniqueStatuses[0] ?? 'ok';
  for (const s of uniqueStatuses) {
    if (STATUS_SEVERITY[s] > STATUS_SEVERITY[best]) best = s;
  }
  return {
    status: best,
    stale: uniqueStatuses.some((s) => STALE_STATUSES.has(s)),
    reasons: uniqueReasons,
    anchored,
  };
}

/** Batch wrapper preserving input order. */
export function validateDecisionCodeLinks(
  rows: Array<
    Pick<DecisionRow, 'symbol_id' | 'file_path' | 'created_at' | 'project_root'> &
      Partial<Pick<AnnotatedDecisionRow, 'verification' | 'stale'>>
  >,
  opts: CodeLinkValidationOptions = {},
): CodeLinkValidation[] {
  return rows.map((row) => validateDecisionCodeLink(row, opts));
}
