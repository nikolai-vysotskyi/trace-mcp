/**
 * Opportunistic V8 GC policy for long-lived serve/stdio processes
 * (resource-profile P2).
 *
 * Why this exists: the default V8 heap sizing lets committed garbage sit
 * until the heap approaches its ceiling. Measured on the stdio `serve` path,
 * 30 `get_task_context(mode:"pack")` calls grew RSS 206→306 MB with no
 * live-object leak — capping old space at 128 MB let all of it be reclaimed
 * and plateau at 209→235 MB over 60 calls. A runtime `--max-old-space-size`
 * change has no effect after isolate creation, so instead the long-lived
 * server opportunistically collects:
 *
 *   1. after a heavy tool response (e.g. a 54 KB pack response is normally
 *      followed by a burst of transient allocations), deferred via setTimeout
 *      so the response can flush first and throttled so a tight loop cannot
 *      turn GC into the workload;
 *   2. on a periodic timer when `heapUsed` crosses a soft threshold.
 *
 * `tryCollectGarbage()` from heap-guard.ts works without `--expose-gc` (it
 * dynamically exposes it) and returns false if GC is unavailable; every call
 * here degrades to a no-op, never throwing into a tool response.
 *
 * Tunables:
 *   TRACE_MCP_SERVE_GC=0        disable the policy
 *   TRACE_MCP_SERVE_GC_MB=<n>   soft heap threshold in MB (default 256; 0 disables)
 */
import { logger } from '../logger.js';
import { tryCollectGarbage } from './heap-guard.js';

/** Set to `0` to disable the serve/stdio GC policy. */
export const SERVE_GC_DISABLE_ENV_VAR = 'TRACE_MCP_SERVE_GC';

/** Soft heap threshold in MB; `0` also disables the policy. */
export const SERVE_GC_THRESHOLD_ENV_VAR = 'TRACE_MCP_SERVE_GC_MB';

/** Default soft heap threshold (MB) for the periodic check. */
export const DEFAULT_SERVE_GC_THRESHOLD_MB = 256;

/** How often the periodic check samples heapUsed (ms). */
export const SERVE_GC_INTERVAL_MS = 60_000;

/** Responses at or above this many text chars count as heavy (pack is ~54 KB). */
export const HEAVY_RESPONSE_MIN_CHARS = 16_384;

/** Minimum gap between heavy-response collections (ms). */
export const MIN_HEAVY_GC_INTERVAL_MS = 100;

export interface ServeGcPolicy {
  enabled: boolean;
  heapThresholdMb: number;
  periodicIntervalMs: number;
  heavyResponseMinChars: number;
  minIntervalMs: number;
}

/** Resolve the policy from env; invalid values fall back to safe defaults. */
export function resolveServeGcPolicy(env: NodeJS.ProcessEnv = process.env): ServeGcPolicy {
  let heapThresholdMb = DEFAULT_SERVE_GC_THRESHOLD_MB;
  const raw = env[SERVE_GC_THRESHOLD_ENV_VAR];
  if (raw != null && raw !== '') {
    const parsed = Number.parseInt(raw, 10);
    if (Number.isFinite(parsed) && parsed >= 0) heapThresholdMb = parsed;
  }
  const disabled = env[SERVE_GC_DISABLE_ENV_VAR] === '0' || heapThresholdMb <= 0;
  return {
    enabled: !disabled,
    heapThresholdMb,
    periodicIntervalMs: SERVE_GC_INTERVAL_MS,
    heavyResponseMinChars: HEAVY_RESPONSE_MIN_CHARS,
    minIntervalMs: MIN_HEAVY_GC_INTERVAL_MS,
  };
}

/** Total text length of an MCP tool response's content blocks. */
export function responseTextChars(result: unknown): number {
  if (!result || typeof result !== 'object') return 0;
  const content = (result as { content?: unknown }).content;
  if (!Array.isArray(content)) return 0;
  let chars = 0;
  for (const item of content) {
    if (item && typeof item === 'object') {
      const text = (item as { text?: unknown }).text;
      if (typeof text === 'string') chars += text.length;
    }
  }
  return chars;
}

/** Whether a tool response is large enough to justify a deferred GC. */
export function isHeavyToolResponse(
  result: unknown,
  minChars: number = HEAVY_RESPONSE_MIN_CHARS,
): boolean {
  return responseTextChars(result) >= minChars;
}

export interface ServeGcControllerOptions {
  policy?: ServeGcPolicy;
  /** Injectable collector for tests; defaults to tryCollectGarbage. */
  collectGarbage?: () => boolean;
  /** Injectable heap reader in MB for tests; defaults to process.memoryUsage. */
  readHeapMb?: () => number;
  /** Injectable clock (ms) for throttle tests; defaults to Date.now. */
  now?: () => number;
  /**
   * Deferral hook for tests; defaults to a zero-delay unref'd timer. Returns a
   * canceller (or undefined).
   */
  schedule?: (fn: () => void) => (() => void) | undefined;
}

export interface ServeGcController {
  readonly policy: ServeGcPolicy;
  /** Note a completed tool response; schedules GC when it is heavy. */
  noteToolResponse(result: unknown): void;
  /** Run one periodic check now (returns true when GC ran). Exposed for tests. */
  tick(): boolean;
  /** Stop timers/cancellers; idempotent. */
  stop(): void;
  /** Diagnostic counters. */
  stats(): { collections: number; lastCollectionAt: number | null };
}

function defaultReadHeapMb(): number {
  return Math.round(process.memoryUsage().heapUsed / (1024 * 1024));
}

let activeController: ServeGcController | null = null;

/**
 * Start the serve GC policy and make it the active one for tool responses.
 * Returns a controller with `stop()`; stopping is idempotent and also clears
 * the global hook only when this controller is still the active one.
 */
export function startServeGcPolicy(opts: ServeGcControllerOptions = {}): ServeGcController {
  const policy = opts.policy ?? resolveServeGcPolicy();
  const collect = opts.collectGarbage ?? tryCollectGarbage;
  const readHeapMb = opts.readHeapMb ?? defaultReadHeapMb;
  const now = opts.now ?? Date.now;
  const schedule =
    opts.schedule ??
    ((fn: () => void) => {
      const timer = setTimeout(fn, 0);
      timer.unref?.();
      return () => clearTimeout(timer);
    });

  let collections = 0;
  let lastCollectionAt: number | null = null;
  let stopped = false;
  let cancelPending: (() => void) | undefined;
  let timer: ReturnType<typeof setInterval> | undefined;

  const collectNow = (reason: string, respectThrottle: boolean): boolean => {
    if (stopped || !policy.enabled) return false;
    const at = now();
    if (
      respectThrottle &&
      lastCollectionAt !== null &&
      at - lastCollectionAt < policy.minIntervalMs
    ) {
      return false;
    }
    lastCollectionAt = at;
    let collected = false;
    try {
      collected = collect();
    } catch {
      collected = false;
    }
    if (collected) {
      collections++;
      let heapMb: number | null = null;
      try {
        heapMb = readHeapMb();
      } catch {
        /* diagnostics only */
      }
      logger.debug(
        { reason, heapUsedMb: heapMb, heapThresholdMb: policy.heapThresholdMb },
        'Serve GC completed',
      );
    }
    return collected;
  };

  const tick = (): boolean => {
    if (stopped || !policy.enabled || policy.periodicIntervalMs <= 0) return false;
    let heapMb: number;
    try {
      heapMb = readHeapMb();
    } catch {
      return false;
    }
    if (heapMb < policy.heapThresholdMb) return false;
    return collectNow('heap-threshold', false);
  };

  if (policy.enabled && policy.periodicIntervalMs > 0) {
    timer = setInterval(tick, policy.periodicIntervalMs);
    timer.unref?.();
  }

  const controller: ServeGcController = {
    policy,
    noteToolResponse(result: unknown): void {
      if (stopped || !policy.enabled) return;
      if (!isHeavyToolResponse(result, policy.heavyResponseMinChars)) return;
      if (cancelPending) return;
      cancelPending = schedule(() => {
        cancelPending = undefined;
        collectNow('heavy-tool-response', true);
      });
    },
    tick,
    stop(): void {
      if (stopped) return;
      stopped = true;
      if (timer) clearInterval(timer);
      timer = undefined;
      try {
        cancelPending?.();
      } catch {
        /* best-effort */
      }
      cancelPending = undefined;
      if (activeController === controller) activeController = null;
    },
    stats(): { collections: number; lastCollectionAt: number | null } {
      return { collections, lastCollectionAt };
    },
  };

  activeController = controller;
  logger.debug(
    {
      heapThresholdMb: policy.heapThresholdMb,
      periodicIntervalMs: policy.periodicIntervalMs,
      heavyResponseMinChars: policy.heavyResponseMinChars,
    },
    'Serve GC policy active',
  );
  return controller;
}

/**
 * Hook called by the tool gate after every response. A no-op until a serve
 * process starts the policy, so tests and short-lived CLI runs pay nothing.
 */
export function noteServeToolResponse(result: unknown): void {
  activeController?.noteToolResponse(result);
}
