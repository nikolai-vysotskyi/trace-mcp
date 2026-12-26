import fs from 'node:fs';
import path from 'node:path';
import type { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { z } from 'zod';
import { optionalNonEmptyString } from '../_zod-helpers.js';
import { formatToolError, notFound, validationError } from '../../../errors.js';
import { LOCKS_DIR, projectHash } from '../../../global.js';
import { IndexingPipeline } from '../../../indexer/pipeline.js';
import { decisionsForImpact } from '../../../memory/enrichment.js';
import { computeFileFreshness } from '../../../scoring/freshness.js';
import type { ServerContext } from '../../../server/types.js';
import { normalizeToProjectRelative, validatePath } from '../../../utils/security.js';
import { withLock } from '../../../utils/pid-lock.js';
import { getChangeImpact } from '../../analysis/impact.js';
import { getFileOutline, getSymbol } from '../../navigation/navigation.js';
import { getRelatedSymbols } from '../../navigation/related.js';
import {
  OBSERVATION_FIRST_PAGE_ITEMS,
  OBSERVATION_THRESHOLD_BYTES,
  pageItems,
  parseBundleHandle,
  recallObservation,
  storeObservation,
} from '../../../observation-pack.js';
import { emptyIndexHint, fallbackOutline } from '../../navigation/zero-index.js';
import { isBinaryFile } from '../../../shared/binary-extensions.js';
import { isDangerousProjectRoot } from '../../../dangerous-root.js';
import {
  listProjects,
  resolveFileInRegisteredProjects,
  resolveRegisteredAncestor,
} from '../../../registry.js';
import { markToolConsultation } from '../../../server/consultation-markers.js';
import { CHANGE_IMPACT_METHODOLOGY } from '../../shared/confidence.js';
import { buildEmptyResultNote } from '../../shared/empty-note.js';
import { compactOutlineSymbols, DetailLevelSchema, isMinimal } from '../../_common/detail-level.js';
import { OutputFormatSchema, encodeToolResponse } from '../../_common/output-format.js';
import { capOutlinePayload, capSymbolPayload } from '../../_common/result-caps.js';
import {
  baseSignals,
  lookupErrorSignals,
  mergeVerdictMeta,
  readStoreCoverage,
} from '../../_common/result-verdict.js';

/**
 * On a get_outline miss, the file may simply not be indexed yet (new/renamed
 * file, cold start). Rather than surface a bare NOT_FOUND that pushes the
 * caller to a full Read, parse just this one file on demand — the same
 * single-file path `register_edit` already uses — and retry. Returns true
 * when the retry is worth attempting (the file exists on disk).
 */
async function autoIndexOnDemand(ctx: ServerContext, filePath: string): Promise<boolean> {
  const checked = validatePath(filePath, ctx.projectRoot);
  if (checked.isErr()) return false;
  if (!fs.existsSync(checked.value)) return false;
  try {
    const pipeline = new IndexingPipeline(ctx.store, ctx.registry, ctx.config, ctx.projectRoot);
    await withLock(
      {
        lockDir: LOCKS_DIR,
        name: `${projectHash(ctx.projectRoot)}-reindex`,
        op: 'get_outline-autoindex',
      },
      () => pipeline.indexFiles([filePath]),
    );
  } catch {
    // Best-effort: fall through and let the caller re-check the store.
  }
  return true;
}

/**
 * Registers direct symbol/file lookup tools: `get_symbol`, `get_outline`,
 * `get_related_symbols`, and `get_change_impact`. These are the "point
 * queries" of the navigation surface — given an id/path, return its
 * source/signature/impact, as opposed to the open-ended `search` tool.
 */
export function registerLookupTools(server: McpServer, ctx: ServerContext): void {
  const { store, projectRoot, guardPath, j, jh, markExplored, decisionStore } = ctx;

  server.tool(
    'get_symbol',
    'Look up one symbol by symbol_id or FQN and return its source. Use instead of Read for a single function, class, or method; for multiple symbols prefer get_context_bundle. Read-only. `max_lines` caps output. `_meta.verdict` says found|absent|partial|degraded.',
    {
      symbol_id: optionalNonEmptyString(512).describe('The symbol_id to look up'),
      fqn: optionalNonEmptyString(512).describe('The fully qualified name to look up'),
      max_lines: z
        .number()
        .int()
        .min(1)
        .max(10000)
        .optional()
        .describe('Truncate source to this many lines (omit for full source)'),
      full: z.boolean().optional().describe('Return the full source without the 4k response cap'),
      verify_against_git: z
        .boolean()
        .optional()
        .describe(
          'Compare the indexed source against the current git HEAD slice; mismatches set `git_mismatch: true` in the response (index may be stale). Read-only. Silently skipped when git is unavailable or the file is untracked.',
        ),
    },
    async ({ symbol_id, fqn, max_lines, full, verify_against_git }) => {
      let result = getSymbol(store, projectRoot, {
        symbolId: symbol_id,
        fqn,
        maxLines: max_lines,
        verifyAgainstGit: verify_against_git,
      });

      let errorRawFile: string | null = null;
      if (result.isErr()) {
        const input = symbol_id ?? fqn;
        if (input) {
          const sep = input.indexOf('::');
          const rawFile =
            sep >= 0
              ? input.slice(0, sep)
              : input.includes('/') || input.includes('\\')
                ? input
                : null;
          errorRawFile = rawFile;
          const rest = sep >= 0 ? input.slice(sep + 2) : null;

          // 1. Check if file belongs to a registered descendant project
          if (rawFile) {
            const absPath = path.isAbsolute(rawFile)
              ? path.resolve(rawFile)
              : path.resolve(projectRoot, rawFile);
            const descendant = resolveRegisteredAncestor(absPath);
            if (descendant && path.resolve(descendant.root) !== path.resolve(projectRoot)) {
              const descendantRelPath = path.relative(descendant.root, absPath);
              if (ctx.projectRelay) {
                try {
                  const targetServer = await ctx.projectRelay.openProject(descendant.root);
                  const handler = targetServer?.toolHandlers?.get('get_symbol');
                  if (handler) {
                    const relayedId = rest ? `${descendantRelPath}::${rest}` : descendantRelPath;
                    const relayed = await handler({
                      symbol_id: symbol_id ? relayedId : undefined,
                      fqn: fqn ? relayedId : undefined,
                      max_lines,
                      full,
                      verify_against_git,
                    });
                    if (relayed && !relayed.isError) {
                      markToolConsultation(descendant.root, 'get_symbol', {
                        path: descendantRelPath,
                        symbol_id: relayedId,
                      });
                      return relayed;
                    }
                  }
                } catch {
                  /* best-effort relay */
                }
              }
            }
          }

          // 2. Root session or empty store: try candidate registered projects where file exists
          const stats = store.getStats();
          const isRootSession = projectRoot === '/' || isDangerousProjectRoot(projectRoot) !== null;
          if (isRootSession || stats.totalFiles === 0) {
            if (rawFile) {
              const candidate = resolveFileInRegisteredProjects(rawFile, projectRoot);
              const resolved =
                candidate && validatePath(candidate.relPath, candidate.projectRoot).isOk()
                  ? candidate
                  : null;
              if (resolved && ctx.projectRelay) {
                try {
                  const targetServer = await ctx.projectRelay.openProject(resolved.projectRoot);
                  const handler = targetServer?.toolHandlers?.get('get_symbol');
                  if (handler) {
                    const relayedId = rest ? `${resolved.relPath}::${rest}` : resolved.relPath;
                    const relayed = await handler({
                      symbol_id: symbol_id ? relayedId : undefined,
                      fqn: fqn ? relayedId : undefined,
                      max_lines,
                      full,
                      verify_against_git,
                    });
                    if (relayed && !relayed.isError) {
                      markToolConsultation(resolved.projectRoot, 'get_symbol', {
                        path: resolved.relPath,
                        symbol_id: relayedId,
                      });
                      return relayed;
                    }
                  }
                } catch {
                  /* best-effort relay */
                }
              }
            } else if (ctx.projectRelay) {
              // Dotted path like 'thewed-ai-detector.build_pangram_dataset.pangram' or repo-prefixed bare names
              for (const proj of listProjects()) {
                const base = path.basename(proj.root);
                let subInput: string | undefined;
                if (input.startsWith(`${base}.`) || input.startsWith(`${base}/`)) {
                  subInput = input.slice(base.length + 1);
                }
                if (subInput) {
                  try {
                    const targetServer = await ctx.projectRelay.openProject(proj.root);
                    const handler = targetServer?.toolHandlers?.get('get_symbol');
                    if (handler) {
                      const relayed = await handler({
                        symbol_id: symbol_id ? subInput : undefined,
                        fqn: fqn ? subInput : undefined,
                        max_lines,
                        full,
                        verify_against_git,
                      });
                      if (relayed && !relayed.isError) {
                        markToolConsultation(proj.root, 'get_symbol', {
                          symbol_id: subInput,
                        });
                        return relayed;
                      }
                    }
                  } catch {
                    /* best-effort relay */
                  }
                }
              }
            }
          }

          // 3. Auto-index on demand if the file exists on disk locally but isn't indexed
          if (rawFile) {
            const normalizedPath = normalizeToProjectRelative(rawFile, projectRoot);
            const exists = await autoIndexOnDemand(ctx, normalizedPath);
            if (exists) {
              result = getSymbol(store, projectRoot, {
                symbolId: symbol_id,
                fqn,
                maxLines: max_lines,
                verifyAgainstGit: verify_against_git,
              });
            }
          }
        }
      }

      if (result.isErr()) {
        const stats = store.getStats();
        const storeCoverage = readStoreCoverage(store);
        const isRootSession = projectRoot === '/' || isDangerousProjectRoot(projectRoot) !== null;
        if (isRootSession && stats.totalFiles === 0) {
          const registered = listProjects().map((p) => p.root);
          const rootSignals = baseSignals(storeCoverage, {
            matchCount: 0,
            stale: null,
          });
          return {
            content: [
              {
                type: 'text',
                text: j({
                  error: 'Symbol not found (session root has empty index)',
                  symbol_id,
                  fqn,
                  projectRoot,
                  indexFiles: 0,
                  reason: 'filesystem_root_session',
                  message: `Session is running at filesystem root ('${projectRoot}'). Relative paths cannot be resolved because no repository is bound to this session.`,
                  registeredProjects: registered,
                  help: 'Use call_project_tool(project=..., tool="get_symbol", args={ symbol_id: ... }), or configure your client with a project directory.',
                  _meta: mergeVerdictMeta(undefined, rootSignals),
                }),
              },
            ],
            isError: true,
          };
        }

        const error =
          result.error.code === 'NOT_FOUND' && !result.error.reason
            ? notFound(result.error.id, result.error.candidates, 'unknown_symbol')
            : result.error;
        const errorSignals = lookupErrorSignals(store, projectRoot, {
          rawFile: errorRawFile,
          ambiguous:
            (error.code === 'NOT_FOUND' &&
              Array.isArray((error as { candidates?: unknown }).candidates) &&
              (error as { candidates?: unknown[] }).candidates!.length > 0) ||
            false,
          coverage: storeCoverage,
        });
        const errorPayload: Record<string, unknown> = {
          ...(formatToolError(error, {
            projectRoot,
            totalFiles: store.getStats().totalFiles,
          }) as Record<string, unknown>),
        };
        errorPayload._meta = mergeVerdictMeta(errorPayload._meta, errorSignals);
        return {
          content: [
            {
              type: 'text',
              text: j(errorPayload),
            },
          ],
          isError: true,
        };
      }
      const { symbol, file, source, truncated, git_mismatch } = result.value;
      markExplored(file.path);
      markToolConsultation(projectRoot, 'get_symbol', {
        path: file.path,
        symbol_id: symbol.symbol_id,
      });
      // Phase 4a: attribute this read to a recent ranked retrieval event when possible.
      ctx.rankingLedger?.recordAcceptance(projectRoot, symbol.symbol_id);
      const freshness = computeFileFreshness(projectRoot, file);
      const buildSymbolPayload = (capped: boolean): Record<string, unknown> => {
        const successSignals = baseSignals(readStoreCoverage(store), {
          matchCount: 1,
          truncated: !!truncated || capped,
          stale: freshness !== 'fresh',
        });
        return {
          symbol_id: symbol.symbol_id,
          name: symbol.name,
          kind: symbol.kind,
          fqn: symbol.fqn,
          signature: symbol.signature,
          summary: symbol.summary,
          file: file.path,
          line_start: symbol.line_start,
          line_end: symbol.line_end,
          source,
          ...(truncated ? { truncated: true } : {}),
          ...(git_mismatch ? { git_mismatch: true } : {}),
          _freshness: freshness,
          _meta: mergeVerdictMeta(undefined, successSignals),
        };
      };
      const symbolPayload = capSymbolPayload(buildSymbolPayload(false), {
        full,
        rebuildMeta: () =>
          mergeVerdictMeta(
            undefined,
            baseSignals(readStoreCoverage(store), {
              matchCount: 1,
              truncated: true,
              stale: freshness !== 'fresh',
            }),
          ),
      });
      return {
        content: [
          {
            type: 'text',
            text: j(symbolPayload),
          },
        ],
      };
    },
  );

  server.tool(
    'get_outline',
    'Signatures for every symbol in a file — cheaper than Read before editing. Follow up with get_symbol for the source of one symbol; `nested: true` expands large top-level symbols into inner declarations (max depth 3). Read-only. `detail_level` and `output_format: "toon"` supported. `_meta.verdict` says found|absent|partial|degraded.',
    {
      path: z.string().max(512).describe('Relative file path from project root (or absolute path)'),
      detail_level: DetailLevelSchema,
      nested: z
        .boolean()
        .optional()
        .describe(
          'Walk the body of each top-level symbol past min_loc_for_nesting and emit inner declarations as extra rows carrying `parentId` + `depth`. Default false.',
        ),
      min_loc_for_nesting: z
        .number()
        .int()
        .min(10)
        .max(10000)
        .optional()
        .describe(
          'Minimum (line_end - line_start) for a top-level symbol to be expanded when nested=true. Default 100.',
        ),
      output_format: OutputFormatSchema.describe(
        '"json" (default), "toon" (lossless), or "auto" (TOON when smaller). "markdown" behaves as json.',
      ),
    },
    async ({ path: filePath, detail_level, nested, min_loc_for_nesting, output_format }) => {
      // Cap every outline response (including zero-index fallbacks) unless the
      // caller explicitly asked for the full shape.
      const encode = (payload: unknown): string => {
        const shaped =
          payload !== null && typeof payload === 'object' && !Array.isArray(payload)
            ? capOutlinePayload(payload as Record<string, unknown>, {
                full: detail_level === 'full',
              })
            : payload;
        return encodeToolResponse(shaped, output_format, () => jh('get_outline', shaped));
      };
      const withVerdict = <T extends Record<string, unknown>>(
        payload: T,
        signals: Parameters<typeof mergeVerdictMeta>[1],
      ): T => ({
        ...payload,
        _meta: mergeVerdictMeta(payload._meta, signals, {
          minimal: isMinimal(detail_level),
        }),
      });
      // TRA-1660: agents pass absolute paths — fold to the indexed relative
      // spelling up front so auto-index, fallback extraction, and explored
      // tracking all operate on one canonical form.
      // The daemon binds a linked worktree session to its canonical index.
      // Only the verified worktree hint may provide an alternate absolute root.
      const worktreePath =
        path.isAbsolute(filePath) && ctx.worktreeRoot
          ? normalizeToProjectRelative(filePath, ctx.worktreeRoot)
          : filePath;
      const normalizedPath = normalizeToProjectRelative(worktreePath, projectRoot);
      const blocked = guardPath(normalizedPath);
      if (blocked) return blocked;

      // Zero-index fallback: if index is empty, use regex-based extraction
      const stats = store.getStats();
      if (stats.totalFiles === 0) {
        const zeroCoverage = readStoreCoverage(store);
        try {
          const fbResult = fallbackOutline(projectRoot, normalizedPath);
          markToolConsultation(projectRoot, 'get_outline', { path: normalizedPath });
          return {
            content: [
              {
                type: 'text',
                text: encode(
                  withVerdict(
                    {
                      ...fbResult,
                      _hint: emptyIndexHint(projectRoot, 'full symbol extraction'),
                    },
                    baseSignals(zeroCoverage, {
                      matchCount: fbResult.symbols.length,
                      fallbackScan: true,
                      stale: null,
                    }),
                  ),
                ),
              },
            ],
          };
        } catch {
          // Direct read failed (e.g. session started at '/' with relative path)
        }

        const isRootSession = projectRoot === '/' || isDangerousProjectRoot(projectRoot) !== null;

        // Try candidate registered projects where filePath exists, ONLY if this is a root session.
        // Legitimate project roots with 0 indexed files must not leak files from other projects.
        const candidate = isRootSession
          ? resolveFileInRegisteredProjects(filePath, projectRoot)
          : null;
        // Defense-in-depth: ensure candidate's relPath is strictly confined to candidate's projectRoot
        const resolved =
          candidate && validatePath(candidate.relPath, candidate.projectRoot).isOk()
            ? candidate
            : null;
        if (resolved) {
          if (ctx.projectRelay) {
            try {
              const targetServer = await ctx.projectRelay.openProject(resolved.projectRoot);
              const handler = targetServer?.toolHandlers?.get('get_outline');
              if (handler) {
                const relayed = await handler({
                  path: resolved.relPath,
                  detail_level,
                  nested,
                  min_loc_for_nesting,
                  output_format,
                });
                if (relayed && !relayed.isError) {
                  markToolConsultation(resolved.projectRoot, 'get_outline', {
                    path: resolved.relPath,
                  });
                  return relayed;
                }
              }
            } catch {
              /* best-effort relay */
            }
          }

          try {
            const fbResult = fallbackOutline(resolved.projectRoot, resolved.relPath);
            markToolConsultation(resolved.projectRoot, 'get_outline', { path: resolved.relPath });
            return {
              content: [
                {
                  type: 'text',
                  text: encode(
                    withVerdict(
                      {
                        ...fbResult,
                        _hint: `Resolved path to registered project '${resolved.projectRoot}'. Empty index for session root '${projectRoot}' (0 files). Use call_project_tool or connect directly to '${resolved.projectRoot}'.`,
                      },
                      baseSignals(zeroCoverage, {
                        matchCount: fbResult.symbols.length,
                        fallbackScan: true,
                        stale: null,
                      }),
                    ),
                  ),
                },
              ],
            };
          } catch {
            /* fall through */
          }
        }
        const registered = listProjects().map((p) => p.root);
        return {
          content: [
            {
              type: 'text',
              text: j({
                error: 'File not found or unreadable (index is empty)',
                path: filePath,
                projectRoot,
                indexFiles: 0,
                ...(isRootSession
                  ? {
                      reason: 'filesystem_root_session',
                      message: `Session is running at filesystem root ('${projectRoot}'). Relative paths cannot be resolved because no repository is bound to this session.`,
                      registeredProjects: registered,
                      help: 'Provide an absolute file path, or call list_projects and use call_project_tool(project=..., tool="get_outline", args={ path: ... }), or configure your client with a project directory.',
                    }
                  : {
                      help: 'Empty index for this project. Run reindex, or verify that the file exists relative to the project root.',
                    }),
                _meta: mergeVerdictMeta(
                  undefined,
                  baseSignals(zeroCoverage, { matchCount: 0, stale: null }),
                ),
              }),
            },
          ],
          isError: true,
        };
      }

      const outlineOpts = {
        nested: nested === true,
        minLocForNesting: min_loc_for_nesting,
        projectRoot,
      };
      let result = await getFileOutline(store, normalizedPath, outlineOpts);
      let autoIndexed = false;
      let existsOnDisk = false;
      if (result.isErr() && result.error.code === 'NOT_FOUND') {
        // Check if path belongs to a registered descendant project
        const absPath = path.isAbsolute(filePath)
          ? path.resolve(filePath)
          : path.resolve(projectRoot, normalizedPath);
        const descendant = resolveRegisteredAncestor(absPath);
        if (descendant && path.resolve(descendant.root) !== path.resolve(projectRoot)) {
          const descendantRelPath = path.relative(descendant.root, absPath);
          if (ctx.projectRelay) {
            try {
              const targetServer = await ctx.projectRelay.openProject(descendant.root);
              const handler = targetServer?.toolHandlers?.get('get_outline');
              if (handler) {
                const relayed = await handler({
                  path: descendantRelPath,
                  detail_level,
                  nested,
                  min_loc_for_nesting,
                  output_format,
                });
                if (relayed && !relayed.isError) {
                  markToolConsultation(descendant.root, 'get_outline', { path: descendantRelPath });
                  return relayed;
                }
              }
            } catch {
              /* best-effort relay */
            }
          }

          if (fs.existsSync(absPath)) {
            try {
              const fbResult = fallbackOutline(descendant.root, descendantRelPath);
              markToolConsultation(descendant.root, 'get_outline', { path: descendantRelPath });
              return {
                content: [
                  {
                    type: 'text',
                    text: encode(
                      withVerdict(
                        {
                          ...fbResult,
                          _hint: `File belongs to registered descendant project '${descendant.root}'. Use call_project_tool(project="${descendant.root}", tool="get_outline", args={ path: "${descendantRelPath}" }) for indexed symbols.`,
                        },
                        baseSignals(readStoreCoverage(store), {
                          matchCount: fbResult.symbols.length,
                          notIndexed: true,
                          fallbackScan: true,
                          stale: null,
                        }),
                      ),
                    ),
                  },
                ],
              };
            } catch {
              /* fall through */
            }
          }

          return {
            content: [
              {
                type: 'text',
                text: j({
                  error: {
                    code: 'DESCENDANT_PROJECT',
                    message: `File '${normalizedPath}' belongs to registered descendant project '${descendant.root}'.`,
                    descendantRoot: descendant.root,
                    path: descendantRelPath,
                    help: `Use call_project_tool(project="${descendant.root}", tool="get_outline", args={ path: "${descendantRelPath}" })`,
                  },
                  _meta: mergeVerdictMeta(
                    undefined,
                    baseSignals(readStoreCoverage(store), {
                      matchCount: 0,
                      notIndexed: true,
                      stale: null,
                    }),
                  ),
                }),
              },
            ],
            isError: true,
          };
        }

        existsOnDisk = await autoIndexOnDemand(ctx, normalizedPath);
        if (existsOnDisk) {
          result = await getFileOutline(store, normalizedPath, outlineOpts);
          autoIndexed = result.isOk();
        }
      }
      if (result.isErr()) {
        if (existsOnDisk) {
          const absPath = path.isAbsolute(filePath)
            ? path.resolve(filePath)
            : path.resolve(projectRoot, normalizedPath);
          if (!isBinaryFile(absPath)) {
            try {
              const stat = fs.statSync(absPath);
              if (stat.isFile() && stat.size <= 1024 * 1024) {
                const fbResult = fallbackOutline(projectRoot, normalizedPath);
                markExplored(normalizedPath);
                markToolConsultation(projectRoot, 'get_outline', { path: normalizedPath });
                return {
                  content: [
                    {
                      type: 'text',
                      text: encode(
                        withVerdict(
                          {
                            ...fbResult,
                            _hint: `File '${normalizedPath}' is not indexed in project '${projectRoot}'. Extracted outline on-the-fly. Run reindex or adjust include/exclude to index it permanently.`,
                          },
                          baseSignals(readStoreCoverage(store), {
                            matchCount: fbResult.symbols.length,
                            notIndexed: true,
                            fallbackScan: true,
                            stale: null,
                          }),
                        ),
                      ),
                    },
                  ],
                };
              }
            } catch {
              /* fall through to NOT_FOUND error */
            }
          }
        }

        const error =
          result.error.code === 'NOT_FOUND' && !result.error.reason
            ? notFound(
                result.error.id,
                result.error.candidates,
                existsOnDisk ? 'not_indexed' : 'not_found',
              )
            : result.error;
        const errorPayload = {
          ...(formatToolError(error, { projectRoot, totalFiles: stats.totalFiles }) as Record<
            string,
            unknown
          >),
        };
        errorPayload._meta = mergeVerdictMeta(
          errorPayload._meta,
          lookupErrorSignals(store, projectRoot, { rawFile: normalizedPath }),
          { minimal: isMinimal(detail_level) },
        );
        return {
          content: [
            {
              type: 'text',
              text: j(errorPayload),
            },
          ],
          isError: true,
        };
      }
      markExplored(normalizedPath);
      markToolConsultation(projectRoot, 'get_outline', { path: normalizedPath });
      // A suffix-resolved path was consulted under its canonical name too, so a
      // follow-up Read of either spelling counts as consulted.
      if (result.value.path !== normalizedPath) {
        markExplored(result.value.path);
        markToolConsultation(projectRoot, 'get_outline', { path: result.value.path });
      }
      const fileRow = store.getFile(result.value.path);
      const freshness = fileRow ? computeFileFreshness(projectRoot, fileRow) : 'fresh';
      const projectedSymbols = isMinimal(detail_level)
        ? compactOutlineSymbols(result.value.symbols)
        : result.value.symbols;
      let unsupportedLanguage = false;
      if (result.value.symbols.length === 0) {
        if (!result.value.language) {
          unsupportedLanguage = true;
        } else if (ctx.registry && !ctx.registry.getLanguagePluginForFile(result.value.path)) {
          unsupportedLanguage = true;
        }
      }
      const outlineSignals = baseSignals(readStoreCoverage(store), {
        matchCount: result.value.symbols.length,
        stale: fileRow ? freshness !== 'fresh' : null,
        unsupportedLanguage,
      });
      const outlineWithFreshness = withVerdict(
        {
          path: result.value.path,
          language: result.value.language,
          symbols: projectedSymbols,
          ...(autoIndexed ? { _auto_indexed: true } : {}),
          ...(isMinimal(detail_level)
            ? { detail_level: 'minimal' as const }
            : { _freshness: freshness }),
        },
        outlineSignals,
      );
      const cappedOutline = capOutlinePayload(outlineWithFreshness, {
        full: detail_level === 'full',
        rebuildMeta: (kept) =>
          mergeVerdictMeta(
            undefined,
            baseSignals(readStoreCoverage(store), {
              matchCount: kept,
              truncated: true,
              stale: fileRow ? freshness !== 'fresh' : null,
              unsupportedLanguage,
            }),
            { minimal: isMinimal(detail_level) },
          ),
      });
      return { content: [{ type: 'text', text: encode(cappedOutline) }] };
    },
  );

  server.tool(
    'get_change_impact',
    'Change impact report: risk score, breaking changes, enriched dependents, module groups, affected tests, co-change couplings. Use before modifying code; `symbol_ids` scopes it, `compact` pages, `bundle` recalls, `depth`/`max_dependents` cap it. Use get_call_graph for who-calls-what. Read-only.',
    {
      file_path: optionalNonEmptyString(512).describe('Relative file path to analyze'),
      symbol_id: optionalNonEmptyString(512).describe('Symbol ID to analyze'),
      fqn: z
        .string()
        .max(512)
        .optional()
        .describe('Fully qualified name to analyze (alternative to symbol_id)'),
      symbol_ids: z
        .array(z.string().max(512))
        .max(50)
        .optional()
        .describe(
          'Diff-aware: only analyze impact of these specific symbols (e.g. from get_changed_symbols)',
        ),
      decorator_filter: z
        .string()
        .max(256)
        .optional()
        .describe(
          'Filter dependents to only those with this decorator/annotation/attribute (e.g. "Route", "Transactional", "csrf_protect")',
        ),
      depth: z.number().int().min(1).max(20).optional().describe('Max traversal depth (default 3)'),
      max_dependents: z
        .number()
        .int()
        .min(1)
        .max(5000)
        .optional()
        .describe('Cap on returned dependents (default 200)'),
      compact: z.boolean().optional().describe('Paged recall (opt-in).'),
      bundle: z.string().optional().describe('Handle; @N = page N.'),
    },
    async ({
      file_path,
      symbol_id,
      fqn,
      symbol_ids,
      decorator_filter,
      depth,
      max_dependents,
      compact,
      bundle,
    }) => {
      // Recall path: serve an exact page from the local archive. The handle
      // carries an optional cursor suffix (`obs_<24hex>@25`); without it the
      // first page is served. Fail-open means failing LOUD here (re-run the
      // query) rather than fabricating.
      if (bundle) {
        let handle: string;
        let offset: number;
        try {
          ({ id: handle, offset } = parseBundleHandle(bundle));
        } catch (error) {
          return {
            content: [
              {
                type: 'text',
                text: j(
                  formatToolError(
                    validationError(
                      error instanceof Error ? error.message : 'Observation recall failed',
                    ),
                  ),
                ),
              },
            ],
            isError: true,
          };
        }
        try {
          const page = recallObservation(handle, offset, OBSERVATION_FIRST_PAGE_ITEMS);
          return {
            content: [
              {
                type: 'text',
                text: jh('get_change_impact', {
                  bundle: handle,
                  dependents: page.items,
                  bundle_offset: page.offset,
                  next_offset: page.nextOffset,
                  eof: page.eof,
                  total_dependents: page.total,
                }),
              },
            ],
          };
        } catch (error) {
          return {
            content: [
              {
                type: 'text',
                text: j(
                  formatToolError(
                    validationError(
                      error instanceof Error ? error.message : 'Observation recall failed',
                    ),
                  ),
                ),
              },
            ],
            isError: true,
          };
        }
      }
      if (file_path) {
        const blocked = guardPath(file_path);
        if (blocked) return blocked;
      }
      const result = getChangeImpact(
        store,
        {
          filePath: file_path,
          symbolId: symbol_id,
          fqn,
          symbolIds: symbol_ids,
          decoratorFilter: decorator_filter,
          // Compact needs the full ranked list to archive; the default path
          // keeps the 25-item budget slice 1:1.
          emitAllDependents: compact === true,
        },
        depth ?? 3,
        max_dependents ?? 200,
        projectRoot,
      );
      if (result.isErr()) {
        return {
          content: [{ type: 'text', text: j(formatToolError(result.error)) }],
          isError: true,
        };
      }
      const includeMethodology =
        result.value.totalAffected === 0 ||
        result.value.risk?.level === 'high' ||
        result.value.risk?.level === 'critical';
      const payload: Record<string, unknown> = includeMethodology
        ? { ...result.value, _methodology: CHANGE_IMPACT_METHODOLOGY }
        : { ...result.value };
      // TRA-1700 compact: archive the full dependents list and serve the first
      // page + handle. Under the threshold (or on any archive failure) the
      // response stays the legacy shape — fail-open, never lose evidence.
      if (compact === true && result.value.totalAffected > 0) {
        try {
          const fullJson = JSON.stringify(result.value.dependents);
          if (Buffer.byteLength(fullJson, 'utf8') > OBSERVATION_THRESHOLD_BYTES) {
            const queryKey =
              symbol_id ?? fqn ?? file_path ?? (symbol_ids ?? []).join(',') ?? 'unknown';
            const stored = storeObservation('get_change_impact', queryKey, result.value.dependents);
            const { page, nextOffset, eof } = pageItems(
              result.value.dependents,
              0,
              OBSERVATION_FIRST_PAGE_ITEMS,
            );
            payload.dependents = page;
            payload.observation = {
              id: stored.id,
              tool: 'get_change_impact',
              total_dependents: stored.totalItems,
              next_offset: nextOffset,
              eof,
              recall:
                'Large result archived locally. Recall page N with get_change_impact {"bundle": "<id>@N"}.',
            };
          } else {
            // Under the threshold there is nothing to page: serve the first
            // 25 of the ranked list. Note this may order small results
            // differently than the default path (which only sorts past 25) —
            // same set, impact-ranked. Byte-parity is guaranteed for the
            // default no-flags path only.
            payload.dependents = pageItems(
              result.value.dependents,
              0,
              OBSERVATION_FIRST_PAGE_ITEMS,
            ).page;
          }
        } catch {
          // Fail-open: archive failure keeps the full ranked list in `payload`
          // as computed above — the agent loses nothing.
        }
      }
      if (result.value.totalAffected === 0) {
        const note = buildEmptyResultNote(store, projectRoot, result.value.target.path);
        if (note) payload.empty_result_note = note;
      }
      // Enrich with linked decisions (code-aware memory)
      if (decisionStore) {
        const linkedDecisions = decisionsForImpact(
          decisionStore,
          projectRoot,
          { symbolId: symbol_id ?? fqn, filePath: file_path },
          result.value.dependents?.map((d) => d.path),
          undefined,
          undefined,
          store,
        );
        if (linkedDecisions.length > 0) {
          payload.linked_decisions = linkedDecisions;
        }
      }
      return { content: [{ type: 'text', text: jh('get_change_impact', payload) }] };
    },
  );

  server.tool(
    'get_related_symbols',
    'Find symbols related via co-location (same file), shared importers, and name similarity. Use when exploring a symbol to discover sibling code. For call-graph relationships use get_call_graph instead; for all usages use find_usages. Read-only. Returns JSON: { related: [{ symbol_id, name, kind, file, relation_type, score }] }.',
    {
      symbol_id: z.string().max(512).describe('Symbol ID to find related symbols for'),
      max_results: z.number().int().min(1).max(100).optional().describe('Max results (default 20)'),
    },
    async ({ symbol_id, max_results }) => {
      const result = getRelatedSymbols(store, {
        symbolId: symbol_id,
        maxResults: max_results ?? 20,
      });
      if (result.isErr()) {
        return {
          content: [{ type: 'text', text: j(formatToolError(result.error)) }],
          isError: true,
        };
      }
      return { content: [{ type: 'text', text: jh('get_related_symbols', result.value) }] };
    },
  );
}
