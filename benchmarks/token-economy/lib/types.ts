/**
 * Shared data model for the token-economy benchmark artifact.
 *
 * Everything the `run` subcommand measures lands in one JSON document so a
 * baseline can be committed, diffed, and re-checked by `check` / `compare`
 * without re-deriving any number from logs.
 */

import type { NetClassification } from './toon-compare.js';

export type Engine = 'ts' | 'rust';

export type BasketCategory =
  | 'navigation'
  | 'search'
  | 'context'
  | 'quality'
  | 'memory'
  | 'analysis'
  | 'session';

export interface SurfaceRow {
  engine: Engine;
  preset: string;
  /** Host profile measured via the `clientInfo.name` sent in `initialize`. */
  profile: string;
  compactSchemas: boolean;
  tools: number;
  schemaChars: number;
  schemaTokens: number;
  instructionsChars: number;
  instructionsTokens: number;
  totalChars: number;
  totalTokens: number;
}

export interface BasketRow {
  engine: Engine;
  category: BasketCategory;
  label: string;
  tool: string;
  status: 'ok' | 'error' | 'missing' | 'unsupported';
  chars: number;
  bytes: number;
  tokens: number;
  note?: string;
}

export interface BasketTotals {
  tokens: number;
  chars: number;
  okRows: number;
  totalRows: number;
}

export type FormatClassification =
  | 'reduced'
  | 'worse'
  | 'no_effect'
  | 'error'
  | 'missing_tool'
  | 'schema_no_toon';

export interface FormatRow {
  tool: string;
  label: string;
  baseTokens: number;
  altTokens: number;
  baseChars: number;
  altChars: number;
  /** Raw percent change of alt vs base; negative means fewer tokens. */
  deltaPct: number;
  classification: FormatClassification;
  /** Base tokens with dropped top-level keys / array wrapper removed. */
  comparableBaseTokens: number;
  comparableDeltaPct: number;
  netClassification: NetClassification;
  droppedKeys: string[];
  addedNullColumns?: boolean;
  decodeOk?: boolean;
  exactMatch?: boolean;
  valuesPreserved?: boolean;
  inflationAdjusted?: boolean;
  sameText?: boolean;
  error?: string;
}

export interface ToonResult {
  rows: FormatRow[];
  jsonTotalTokens: number;
  toonTotalTokens: number;
  deltaPct: number;
  /** Sum of `comparableBaseTokens` over comparable rows. */
  comparableJsonTotalTokens: number;
  netDeltaPct: number;
  reducedCount: number;
  worseCount: number;
  errorCount: number;
  noEffectCount: number;
  netReducedCount: number;
  netWorseCount: number;
  inflationAdjustedCount: number;
  valuesPreservedCount: number;
  decodeFailureCount: number;
  /** Comparable rows whose TOON output was actually decoded and compared. */
  analyzedCount: number;
  /** Case asked for TOON on a tool whose advertised schema has no `toon` enum. */
  schemaNoToonCount: number;
  /** Case tool not advertised at all by the engine. */
  missingToolCount: number;
}

export interface CompactArmRow {
  tool: string;
  label: string;
  jsonTokens: number;
  compactTokens: number;
  autoTokens: number;
  compactDeltaPct: number;
  autoDeltaPct: number;
  /** True when the response carried the `{"__wire":"compact-v1"}` envelope. */
  compactWrapped: boolean;
  autoWrapped: boolean;
}

export interface CompactResult {
  /** False on engines without a `default_format` / compact wire format. */
  supported: boolean;
  rows: CompactArmRow[];
  jsonTotalTokens: number;
  compactTotalTokens: number;
  autoTotalTokens: number;
  compactDeltaPct: number;
  autoDeltaPct: number;
  note?: string;
}

export interface FormatsResult {
  toon: ToonResult;
  compact: CompactResult;
}

export interface DeterminismRow {
  engine: Engine;
  label: string;
  tool: string;
  tokensA: number;
  tokensB: number;
  normalizedTokensA: number;
  normalizedTokensB: number;
  charsA: number;
  charsB: number;
  exactEqual: boolean;
  normalizedEqual: boolean;
  tokenDelta: number;
  /** Raw text differs after normalization only in volatile fields (timestamps/floats). */
  rawTokensVolatile: boolean;
}

export interface SurfaceDeterminismRow {
  engine: Engine;
  preset: string;
  profile: string;
  toolsListIdentical: boolean;
  instructionsIdentical: boolean;
  tools: number;
}

export interface CachePrefixResult {
  engine: Engine;
  sessions: number;
  toolsListIdentical: boolean;
  instructionsIdentical: boolean;
  toolOrderStable: boolean;
  /** Every preset's tool-name order is a subsequence of the `full` order. */
  presetToolOrder: Record<string, { tools: number; subsequenceOfFull: boolean }>;
}

export interface DeterminismResult {
  surfaces: SurfaceDeterminismRow[];
  basket: DeterminismRow[];
  totalRows: number;
  exactEqualRows: number;
  /** Tokenizer counts of the normalized responses match across fresh sessions. */
  allNormalizedTokenCountsIdentical: boolean;
  allNormalizedEqual: boolean;
  /** Tools whose exact bytes differ across fresh sessions. */
  exactDiffTools: string[];
  /** Tools whose raw token count differs because of volatile fields. */
  rawVolatileTools: string[];
  maxRawTokenDelta: number;
  cachePrefix: Partial<Record<Engine, CachePrefixResult>>;
}

export interface EnvBudgetRow {
  tool: string;
  label: string;
  trimmable: boolean;
  tokens: number;
  chars: number;
  underBudget: boolean;
  overByPct: number;
  hasTruncated: boolean;
  hasContinuation: boolean;
  warningCount: number;
  /** Warnings whose text mentions the response-token budget (not content hints). */
  budgetWarningCount: number;
  status: 'ok' | 'error' | 'missing';
  error?: string;
}

export interface EnvBudgetResult {
  /** True when every ok trimmable row came back <= budget (the env knob took effect). */
  supported: boolean;
  budget: number;
  note?: string;
  rows: EnvBudgetRow[];
  allUnderBudget: boolean;
  trimmableRows: number;
  trimmableUnderBudget: number;
  /** Rows over budget that carry a warning (documented exception path). */
  overBudgetWithWarning: string[];
  compliantRows: number;
  totalRows: number;
}

export interface TruncationCaseResult {
  case: string;
  tool: string;
  tokens: number;
  chars: number;
  status: 'ok' | 'error' | 'missing';
  passed: boolean;
  details: string;
}

export interface BudgetResult {
  envBudget: EnvBudgetResult;
  truncation: TruncationCaseResult[];
  truncationAllPassed: boolean;
}

export interface EngineResults {
  surfaces: SurfaceRow[];
  basket: BasketRow[];
  basketTotals: BasketTotals;
  formats: FormatsResult;
  budgets: BudgetResult;
}

export interface RunArtifact {
  schema: 'token-economy-bench/v1';
  generatedAt: string;
  commit?: string;
  build: {
    node: string;
    tokenizer: string;
    fixtureFiles: number;
  };
  engines: Record<Engine, EngineResults>;
  determinism: DeterminismResult;
}

export interface Thresholds {
  schema: 'token-economy-thresholds/v1';
  regression: {
    surfacePct: number;
    basketPct: number;
    formatPct: number;
  };
  hardCaps: {
    /** Keyed `surface:<engine>:<preset>:<profile>[:compact]`; tokens. */
    surfaces: Record<string, number>;
    /** Keyed `<engine>`; sum of basket tokens. */
    basketTotals: Record<string, number>;
    /** Keyed `basket:<engine>:<label>`; tokens. */
    keyBasketTools: Record<string, number>;
  };
  assertions: {
    expectedStatuses: boolean;
    determinism: boolean;
    /** Tools allowed to have different raw bytes across fresh sessions. */
    volatileTools: string[];
    /** Largest raw token-count drift allowed on volatile tools. */
    maxRawTokenDelta: number;
    /** Top-level keys TOON is allowed to omit from the JSON payload. */
    allowedDroppedKeys: string[];
    toon: Record<
      Engine,
      {
        minReducedTools: number;
        maxWorseTools: number;
        maxErrorTools: number;
        maxNoEffectTools: number;
        maxSchemaNoToon: number;
        maxMissingTools: number;
        /** Reduced tools required after removing keys TOON dropped from the base. */
        minNetReducedTools: number;
        /** Max rows whose claimed saving disappears on the comparable baseline. */
        maxInflationAdjusted: number;
      }
    >;
    compact: {
      requireSupported: boolean;
      maxWorseTools: number;
      requireAutoNotWorse: boolean;
    };
    budget: {
      envBudget: number;
      maxOverPctWithWarning: number;
      requireRustEnvBudgetUnsupported: boolean;
      requireTruncationCases: boolean;
    };
  };
}

export interface MetricDelta {
  key: string;
  before: number;
  after: number;
  delta: number;
  deltaPct: number;
  allowedPct: number;
}

export interface CompareResult {
  rows: MetricDelta[];
  regressions: MetricDelta[];
  improvements: MetricDelta[];
  unchanged: number;
}

export interface CheckReport {
  ok: boolean;
  failures: string[];
  checks: number;
}
