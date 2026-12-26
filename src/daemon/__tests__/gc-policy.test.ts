/**
 * Serve/stdio opportunistic GC policy (resource-profile P2).
 *
 * Pins: env threshold resolution, heavy-response detection (pack ~54 KB vs
 * context ~3 KB), deferred + throttled collection, periodic heap-threshold
 * collection, graceful no-op when GC is unavailable, and the global hook the
 * tool gate calls.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('../../logger.js', () => ({
  logger: { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() },
}));

import {
  DEFAULT_SERVE_GC_THRESHOLD_MB,
  HEAVY_RESPONSE_MIN_CHARS,
  isHeavyToolResponse,
  noteServeToolResponse,
  resolveServeGcPolicy,
  responseTextChars,
  SERVE_GC_DISABLE_ENV_VAR,
  SERVE_GC_THRESHOLD_ENV_VAR,
  startServeGcPolicy,
} from '../gc-policy.js';

function textResponse(chars: number): { content: Array<{ type: string; text: string }> } {
  return { content: [{ type: 'text', text: 'x'.repeat(chars) }] };
}

afterEach(() => {
  // Any test that left a global controller active must not affect the next one.
  const controller = startServeGcPolicy({
    policy: { ...resolveServeGcPolicy({}), enabled: false },
  });
  controller.stop();
});

describe('resolveServeGcPolicy', () => {
  it('enables the policy at the default 256 MB threshold', () => {
    const policy = resolveServeGcPolicy({});
    expect(policy.enabled).toBe(true);
    expect(policy.heapThresholdMb).toBe(DEFAULT_SERVE_GC_THRESHOLD_MB);
    expect(policy.heavyResponseMinChars).toBe(HEAVY_RESPONSE_MIN_CHARS);
  });

  it('reads an integer MB override', () => {
    const policy = resolveServeGcPolicy({ [SERVE_GC_THRESHOLD_ENV_VAR]: '512' });
    expect(policy.enabled).toBe(true);
    expect(policy.heapThresholdMb).toBe(512);
  });

  it('disables with TRACE_MCP_SERVE_GC=0', () => {
    expect(resolveServeGcPolicy({ [SERVE_GC_DISABLE_ENV_VAR]: '0' }).enabled).toBe(false);
  });

  it('disables with a zero threshold', () => {
    expect(resolveServeGcPolicy({ [SERVE_GC_THRESHOLD_ENV_VAR]: '0' }).enabled).toBe(false);
  });

  it('falls back to the default for garbage values', () => {
    expect(
      resolveServeGcPolicy({ [SERVE_GC_THRESHOLD_ENV_VAR]: 'not-a-number' }).heapThresholdMb,
    ).toBe(DEFAULT_SERVE_GC_THRESHOLD_MB);
    expect(resolveServeGcPolicy({ [SERVE_GC_THRESHOLD_ENV_VAR]: '-5' }).heapThresholdMb).toBe(
      DEFAULT_SERVE_GC_THRESHOLD_MB,
    );
  });
});

describe('heavy response detection', () => {
  it('sums text blocks and ignores non-text content', () => {
    expect(responseTextChars(textResponse(42))).toBe(42);
    expect(
      responseTextChars({
        content: [
          { type: 'text', text: 'abc' },
          { type: 'image', data: 'ignored' },
          { type: 'text', text: 'de' },
        ],
      }),
    ).toBe(5);
    expect(responseTextChars(null)).toBe(0);
    expect(responseTextChars({ content: 'bad' })).toBe(0);
  });

  it('treats a 54 KB pack as heavy and a 3 KB context response as light', () => {
    expect(isHeavyToolResponse(textResponse(54 * 1024))).toBe(true);
    expect(isHeavyToolResponse(textResponse(3 * 1024))).toBe(false);
    expect(isHeavyToolResponse(textResponse(HEAVY_RESPONSE_MIN_CHARS))).toBe(true);
    expect(isHeavyToolResponse(textResponse(HEAVY_RESPONSE_MIN_CHARS - 1))).toBe(false);
  });
});

describe('startServeGcPolicy', () => {
  it('defers GC after a heavy response and throttles repeated triggers', () => {
    let now = 10_000;
    const queued: Array<() => void> = [];
    const collectGarbage = vi.fn(() => true);
    const controller = startServeGcPolicy({
      collectGarbage,
      readHeapMb: () => 100,
      now: () => now,
      schedule: (fn) => {
        queued.push(fn);
        return () => {};
      },
    });
    try {
      controller.noteToolResponse(textResponse(3 * 1024));
      expect(queued).toHaveLength(0);

      controller.noteToolResponse(textResponse(54 * 1024));
      expect(queued).toHaveLength(1);
      // Deferred: not collected synchronously inside the response path.
      expect(collectGarbage).not.toHaveBeenCalled();
      queued.shift()!();
      expect(collectGarbage).toHaveBeenCalledTimes(1);
      expect(controller.stats().collections).toBe(1);

      // Second heavy response within the throttle window schedules but skips.
      now += 20;
      controller.noteToolResponse(textResponse(54 * 1024));
      queued.shift()!();
      expect(collectGarbage).toHaveBeenCalledTimes(1);

      // Past the window it collects again.
      now += 500;
      controller.noteToolResponse(textResponse(54 * 1024));
      queued.shift()!();
      expect(collectGarbage).toHaveBeenCalledTimes(2);
      expect(controller.stats().collections).toBe(2);
      expect(controller.stats().lastCollectionAt).toBe(now);
    } finally {
      controller.stop();
    }
  });

  it('tick collects only when heapUsed reaches the threshold', () => {
    let heapMb = 200;
    const collectGarbage = vi.fn(() => true);
    const controller = startServeGcPolicy({
      policy: {
        enabled: true,
        heapThresholdMb: 256,
        periodicIntervalMs: 60_000,
        heavyResponseMinChars: HEAVY_RESPONSE_MIN_CHARS,
        minIntervalMs: 100,
      },
      collectGarbage,
      readHeapMb: () => heapMb,
      now: () => 1_000,
      schedule: () => () => {},
    });
    try {
      expect(controller.tick()).toBe(false);
      expect(collectGarbage).not.toHaveBeenCalled();
      heapMb = 256;
      expect(controller.tick()).toBe(true);
      expect(collectGarbage).toHaveBeenCalledTimes(1);
    } finally {
      controller.stop();
    }
  });

  it('does nothing when disabled', () => {
    const collectGarbage = vi.fn(() => true);
    const schedule = vi.fn(() => () => {});
    let heapMb = 10_000;
    const controller = startServeGcPolicy({
      policy: {
        enabled: false,
        heapThresholdMb: 256,
        periodicIntervalMs: 60_000,
        heavyResponseMinChars: HEAVY_RESPONSE_MIN_CHARS,
        minIntervalMs: 100,
      },
      collectGarbage,
      readHeapMb: () => heapMb,
      now: () => 1_000,
      schedule,
    });
    try {
      controller.noteToolResponse(textResponse(54 * 1024));
      expect(schedule).not.toHaveBeenCalled();
      heapMb = 10_000;
      expect(controller.tick()).toBe(false);
      expect(collectGarbage).not.toHaveBeenCalled();
    } finally {
      controller.stop();
    }
  });

  it('degrades to a no-op when GC is unavailable', () => {
    const queued: Array<() => void> = [];
    const controller = startServeGcPolicy({
      policy: {
        enabled: true,
        heapThresholdMb: 1,
        periodicIntervalMs: 60_000,
        heavyResponseMinChars: HEAVY_RESPONSE_MIN_CHARS,
        minIntervalMs: 0,
      },
      collectGarbage: () => false,
      readHeapMb: () => 500,
      now: () => 1_000,
      schedule: (fn) => {
        queued.push(fn);
        return () => {};
      },
    });
    try {
      controller.noteToolResponse(textResponse(54 * 1024));
      expect(() => queued.shift()!()).not.toThrow();
      expect(controller.tick()).toBe(false);
      expect(controller.stats().collections).toBe(0);
    } finally {
      controller.stop();
    }
  });

  it('noteServeToolResponse is a no-op before any policy starts and stops cleanly', () => {
    expect(() => noteServeToolResponse(textResponse(54 * 1024))).not.toThrow();

    const queued: Array<() => void> = [];
    const collectGarbage = vi.fn(() => true);
    const controller = startServeGcPolicy({
      collectGarbage,
      readHeapMb: () => 100,
      now: () => 5_000,
      schedule: (fn) => {
        queued.push(fn);
        return () => {};
      },
    });
    noteServeToolResponse(textResponse(54 * 1024));
    expect(queued).toHaveLength(1);
    queued.shift()!();
    expect(collectGarbage).toHaveBeenCalledTimes(1);

    controller.stop();
    noteServeToolResponse(textResponse(54 * 1024));
    expect(queued).toHaveLength(0);
  });
});
