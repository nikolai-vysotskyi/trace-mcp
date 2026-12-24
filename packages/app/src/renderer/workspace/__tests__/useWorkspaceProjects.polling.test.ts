/**
 * @vitest-environment jsdom
 *
 * TRA-1053 — the daemon fills the expensive metrics in a background pass and
 * says `computing: true` until it is done (~18 s across 38 projects). The
 * renderer has to keep asking for the whole of that window.
 *
 * The first attempt gated the re-poll on the `computing` boolean alone. React
 * bails out of a `setState` that does not change a primitive, so the effect
 * re-armed exactly once and the screen then sat on counts-only numbers until
 * the five-minute fallback — the opposite defect from the tight loop we were
 * watching for.
 */
import { act, renderHook } from '@testing-library/react';
import { createElement, type ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TabActiveContext } from '../../hooks/useDocumentVisible';
import {
  AUTO_REFRESH_INTERVAL_MS,
  COMPUTING_POLL_INTERVAL_MS,
  useWorkspaceProjects,
} from '../useWorkspaceProjects';

let fetchMock: ReturnType<typeof vi.fn>;

beforeEach(() => {
  vi.useFakeTimers();
  // The hook also opens an SSE feed via useDaemon; a stub that never emits is
  // enough — this test is only about the metrics poll.
  vi.stubGlobal(
    'EventSource',
    class {
      close(): void {}
      addEventListener(): void {}
      removeEventListener(): void {}
    },
  );
  fetchMock = vi.fn(async (url: string) => ({
    ok: true,
    json: async () =>
      String(url).includes('/api/dashboard/projects')
        ? { projects: [], computing: true }
        : { projects: [] },
  }));
  vi.stubGlobal('fetch', fetchMock);
  localStorage.clear();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function dashboardCalls(): number {
  return fetchMock.mock.calls.filter(([u]) => String(u).includes('/api/dashboard/projects'))
    .length;
}

describe('metrics polling while the daemon reports computing', () => {
  it('keeps re-asking every interval, not just once', async () => {
    renderHook(() => useWorkspaceProjects());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    const initial = dashboardCalls();
    expect(initial).toBeGreaterThan(0);

    for (let round = 1; round <= 3; round++) {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(COMPUTING_POLL_INTERVAL_MS + 1);
      });
      // One more call per interval. Before the fix this stuck at initial + 1.
      expect(dashboardCalls()).toBe(initial + round);
    }
  });

  it('stops the fast poll once the daemon reports it has finished', async () => {
    renderHook(() => useWorkspaceProjects());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });

    fetchMock.mockImplementation(async () => ({
      ok: true,
      json: async () => ({ projects: [], computing: false }),
    }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(COMPUTING_POLL_INTERVAL_MS + 1);
    });
    const settled = dashboardCalls();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(COMPUTING_POLL_INTERVAL_MS * 5);
    });
    expect(dashboardCalls()).toBe(settled);
  });
});

describe('metrics age', () => {
  it('carries computedAt out of the response so the screen can date the numbers', async () => {
    const { fetchMetricsOnce } = await import('../useWorkspaceProjects');
    const setComputedAt = vi.fn();
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({
        ok: true,
        json: async () => ({ projects: [], computing: false, computedAt: 1234 }),
      }),
    );
    await fetchMetricsOnce({ setMetrics: vi.fn(), setErrorKind: vi.fn(), setComputedAt });
    expect(setComputedAt).toHaveBeenCalledWith(1234);
  });

  it('falls back to 0 when an older daemon omits computedAt', async () => {
    const { fetchMetricsOnce } = await import('../useWorkspaceProjects');
    const setComputedAt = vi.fn();
    vi.stubGlobal(
      'fetch',
      vi.fn().mockResolvedValue({ ok: true, json: async () => ({ projects: [] }) }),
    );
    await fetchMetricsOnce({ setMetrics: vi.fn(), setErrorKind: vi.fn(), setComputedAt });
    expect(setComputedAt).toHaveBeenCalledWith(0);
  });
});

describe('metrics age when returning to a hidden Workspace tab', () => {
  it('fetches immediately on the false-to-true transition', async () => {
    // Settled daemon (not computing) so only the visibility behaviour moves.
    fetchMock.mockImplementation(async () => ({
      ok: true,
      json: async () => ({ projects: [], computing: false }),
    }));
    let active = true;
    const wrapper = ({ children }: { children: ReactNode }) =>
      createElement(TabActiveContext.Provider, { value: active }, children);
    const { rerender } = renderHook(() => useWorkspaceProjects(), { wrapper });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    const initial = dashboardCalls();
    expect(initial).toBeGreaterThan(0);

    active = false;
    rerender();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(AUTO_REFRESH_INTERVAL_MS * 2);
    });
    // Hidden: no 5-minute polls while the tab is off screen.
    expect(dashboardCalls()).toBe(initial);

    active = true;
    rerender();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    // Returning refreshes straight away instead of showing pre-hide metrics
    // until the next five-minute tick.
    expect(dashboardCalls()).toBe(initial + 1);
  });
});
