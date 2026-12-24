import { useEffect, useState } from 'react';

/**
 * One shared interval for every subscriber.
 *
 * A feed list can mount a thousand rows; giving each its own `setInterval` to
 * refresh a relative timestamp armed a thousand timers that all woke within
 * milliseconds of each other. This keeps a single timer alive while at least
 * one subscriber is enabled, and fires every subscriber in the same task so
 * React batches their state updates into one render pass.
 *
 * `enabled` lets callers stop the timer while their surface is off screen
 * (`useDocumentVisible`), so a hidden tab schedules nothing.
 */
const subscribers = new Set<() => void>();
let timer: ReturnType<typeof setInterval> | null = null;
let currentIntervalMs = 0;

function stopTimer(): void {
  if (timer != null) {
    clearInterval(timer);
    timer = null;
    currentIntervalMs = 0;
  }
}

function startTimer(intervalMs: number): void {
  if (timer != null && currentIntervalMs === intervalMs) return;
  stopTimer();
  currentIntervalMs = intervalMs;
  timer = setInterval(() => {
    for (const cb of subscribers) cb();
  }, intervalMs);
}

/** Re-render the calling component on a shared tick every `intervalMs`. */
export function useSharedTick(intervalMs: number, enabled = true): void {
  const [, setTick] = useState(0);
  useEffect(() => {
    if (!enabled) return;
    const cb = () => setTick((n) => n + 1);
    subscribers.add(cb);
    startTimer(intervalMs);
    return () => {
      subscribers.delete(cb);
      if (subscribers.size === 0) stopTimer();
    };
  }, [intervalMs, enabled]);
}
