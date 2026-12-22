import { EventEmitter } from 'node:events';
import { describe, expect, it, vi } from 'vitest';
import {
  SESSION_PARENT_WATCH_INTERVAL_MS,
  installStdioShutdownTriggers,
} from '../session-guards.js';

type TriggerOpts = Parameters<typeof installStdioShutdownTriggers>[0];
type Listenable = NonNullable<TriggerOpts['stdin']>;

function asListenable(emitter: EventEmitter): Listenable {
  return emitter as unknown as Listenable;
}

function setup(opts: { parentWatchIntervalMs?: number } = {}) {
  const stdin = new EventEmitter();
  const stdout = new EventEmitter();
  const proc = new EventEmitter();
  const reasons: string[] = [];
  let watchCallback: ((reason: string) => void) | null = null;
  const stopWatch = vi.fn();
  const startWatch = vi.fn((cb: (reason: string) => void, _options?: { intervalMs?: number }) => {
    watchCallback = cb;
    return stopWatch;
  });
  const dispose = installStdioShutdownTriggers({
    onShutdown: (reason) => reasons.push(reason),
    stdin: asListenable(stdin),
    stdout: asListenable(stdout),
    proc: asListenable(proc),
    startParentWatch: startWatch as unknown as TriggerOpts['startParentWatch'],
    parentWatchIntervalMs: opts.parentWatchIntervalMs,
  });
  return {
    stdin,
    stdout,
    proc,
    reasons,
    startWatch,
    stopWatch,
    dispose,
    fireParentDeath: (reason: string) => {
      watchCallback?.(reason);
    },
  };
}

describe('installStdioShutdownTriggers', () => {
  it('shuts down on stdin end, close and error, at most once', () => {
    for (const event of ['end', 'close', 'error'] as const) {
      const f = setup();
      f.stdin.emit(event, new Error('pipe gone'));
      expect(f.reasons).toEqual([`stdin-${event}`]);
      // Later signals/events do not trigger a second shutdown.
      f.stdin.emit('close');
      f.proc.emit('SIGTERM');
      expect(f.reasons).toHaveLength(1);
      f.dispose();
    }
  });

  it('maps process signals and IPC disconnect to shutdown reasons', () => {
    for (const event of ['SIGINT', 'SIGTERM', 'SIGHUP', 'disconnect'] as const) {
      const f = setup();
      f.proc.emit(event);
      expect(f.reasons).toEqual([event === 'disconnect' ? 'ipc-disconnect' : event]);
      f.dispose();
    }
  });

  it('treats only a broken stdout pipe as fatal', () => {
    const f = setup();
    f.stdout.emit('error', Object.assign(new Error('disk full'), { code: 'ENOSPC' }));
    expect(f.reasons).toEqual([]);

    f.stdout.emit('error', Object.assign(new Error('broken pipe'), { code: 'EPIPE' }));
    expect(f.reasons).toEqual(['stdout-broken-pipe']);
    f.dispose();
  });

  it('arms the parent-death watch at the shorter session cadence and forwards its reason', () => {
    const f = setup();
    expect(f.startWatch).toHaveBeenCalledTimes(1);
    expect(f.startWatch.mock.calls[0]?.[1]).toEqual({
      intervalMs: SESSION_PARENT_WATCH_INTERVAL_MS,
    });
    expect(SESSION_PARENT_WATCH_INTERVAL_MS).toBe(10_000);

    f.fireParentDeath('parent-death (ppid=1)');
    expect(f.reasons).toEqual(['parent-death (ppid=1)']);
    f.dispose();
    expect(f.stopWatch).toHaveBeenCalledTimes(1);
  });

  it('honours an explicit parent-watch interval override', () => {
    const f = setup({ parentWatchIntervalMs: 2_500 });
    expect(f.startWatch.mock.calls[0]?.[1]).toEqual({ intervalMs: 2_500 });
    f.dispose();
  });

  it('dispose removes every listener and stops the watcher, and is idempotent', () => {
    const f = setup();
    f.dispose();
    expect(f.stopWatch).toHaveBeenCalledTimes(1);

    expect(f.stdin.listenerCount('end')).toBe(0);
    expect(f.stdin.listenerCount('close')).toBe(0);
    expect(f.stdin.listenerCount('error')).toBe(0);
    expect(f.stdout.listenerCount('error')).toBe(0);
    expect(f.proc.listenerCount('SIGTERM')).toBe(0);

    f.stdin.emit('end');
    f.stdin.emit('close');
    f.proc.emit('SIGTERM');
    f.fireParentDeath('parent-death (ppid=1)');
    expect(f.reasons).toEqual([]);

    f.dispose();
    expect(f.stopWatch).toHaveBeenCalledTimes(1);
  });
});
