/**
 * @vitest-environment jsdom
 *
 * `useDocumentVisible` is what stops a hidden tab's streams and timers. Tabs
 * are renderer state in one BrowserWindow (TRA-699), so a tab that is merely
 * not selected still sees `document.visibilityState === 'visible'` — the
 * tab-active context is what tells it otherwise.
 *
 * `useSharedTick` replaces the per-row intervals in the activity feed: one
 * timer for all subscribers, and none while their surface is off screen.
 */
import { act, cleanup, render, renderHook } from '@testing-library/react';
import { type ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TabActiveContext, useDocumentVisible } from '../useDocumentVisible';
import { useSharedTick } from '../useSharedTick';

let visibility: DocumentVisibilityState = 'visible';

beforeEach(() => {
  visibility = 'visible';
  Object.defineProperty(document, 'visibilityState', {
    configurable: true,
    get: () => visibility,
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function setVisibility(next: DocumentVisibilityState) {
  visibility = next;
  act(() => {
    document.dispatchEvent(new Event('visibilitychange'));
  });
}

function wrapperFor(active: boolean) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <TabActiveContext.Provider value={active}>{children}</TabActiveContext.Provider>;
  };
}

describe('useDocumentVisible', () => {
  it('is true when the document is visible and the tab is selected', () => {
    const { result } = renderHook(() => useDocumentVisible(), {
      wrapper: wrapperFor(true),
    });
    expect(result.current).toBe(true);
  });

  it('is false for a tab that is mounted but not selected', () => {
    const { result } = renderHook(() => useDocumentVisible(), {
      wrapper: wrapperFor(false),
    });
    expect(result.current).toBe(false);
  });

  it('reacts to the window going hidden and coming back', () => {
    const { result } = renderHook(() => useDocumentVisible(), {
      wrapper: wrapperFor(true),
    });
    expect(result.current).toBe(true);
    setVisibility('hidden');
    expect(result.current).toBe(false);
    setVisibility('visible');
    expect(result.current).toBe(true);
  });

  it('stays false while the window is hidden even after the tab is selected', () => {
    setVisibility('hidden');
    const { result } = renderHook(() => useDocumentVisible(), {
      wrapper: wrapperFor(true),
    });
    expect(result.current).toBe(false);
  });
});

describe('useSharedTick', () => {
  it('runs one interval for many subscribers and re-renders each of them', () => {
    vi.useFakeTimers();
    const setIntervalSpy = vi.spyOn(globalThis, 'setInterval');
    let renders = 0;
    function Row() {
      useSharedTick(10_000, true);
      renders++;
      return null;
    }
    render(
      <>
        <Row />
        <Row />
        <Row />
      </>,
    );
    expect(renders).toBe(3);
    const timers = setIntervalSpy.mock.calls.filter(([, ms]) => ms === 10_000);
    expect(timers).toHaveLength(1);

    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    expect(renders).toBe(6);
  });

  it('arms no timer while disabled', () => {
    vi.useFakeTimers();
    const setIntervalSpy = vi.spyOn(globalThis, 'setInterval');
    let renders = 0;
    function Row() {
      useSharedTick(10_000, false);
      renders++;
      return null;
    }
    render(<Row />);
    expect(renders).toBe(1);
    expect(setIntervalSpy.mock.calls.filter(([, ms]) => ms === 10_000)).toHaveLength(0);
    act(() => {
      vi.advanceTimersByTime(30_000);
    });
    expect(renders).toBe(1);
  });

  it('stops the interval once the last subscriber unmounts', () => {
    vi.useFakeTimers();
    const clearSpy = vi.spyOn(globalThis, 'clearInterval');
    let renders = 0;
    function Row() {
      useSharedTick(10_000, true);
      renders++;
      return null;
    }
    const { unmount } = render(<Row />);
    expect(renders).toBe(1);
    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    expect(renders).toBe(2);
    unmount();
    expect(clearSpy).toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(30_000);
    });
    expect(renders).toBe(2);
  });
});
