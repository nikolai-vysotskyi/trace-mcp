/**
 * stdio-session shutdown triggers (pipe death / parent death / signals).
 *
 * `runStdioSession` previously handled SIGINT/SIGTERM, stdin end/close and a
 * 30 s ppid poll. Three gaps remained before daemon/Rust rollout:
 *
 *   1. A `process.stdin` 'error' (ECONNRESET / EPIPE on a dead pipe) had no
 *      listener — the process-safety-net swallowed it as an uncaught exception
 *      and kept the session (watchers, idle timers, local backend) alive with
 *      no client. Same for a broken stdout pipe when the safety-net was not
 *      the first listener.
 *   2. `process.on('disconnect')` (IPC-parent death) and SIGHUP were unhandled.
 *   3. The ppid poll ran every 30 s; 10 s reaps an orphan faster.
 *
 * `installStdioShutdownTriggers` wires all of them and reports the first
 * trigger exactly once. It is daemon/stdio-session owned and dependency-
 * injectable so tests can drive fake stdin/stdout/process emitters.
 */

import { startParentDeathWatch } from '../server/parent-death-watch.js';
import { isBrokenPipe } from '../server/process-safety-net.js';

/** Orphan detection cadence for stdio sessions (was 30 s in parent-death-watch). */
export const SESSION_PARENT_WATCH_INTERVAL_MS = 10_000;

type Listenable = Pick<NodeJS.EventEmitter, 'on' | 'removeListener'>;

export interface StdioShutdownTriggerOptions {
  /** Called at most once, synchronously, with the shutdown reason. */
  onShutdown: (reason: string) => void;
  /** Defaults to `process.stdin`. */
  stdin?: Listenable;
  /** Defaults to `process.stdout`. */
  stdout?: Listenable;
  /** Defaults to `process` (must provide `.on`/`.removeListener`). */
  proc?: Listenable;
  /** Injectable for tests; defaults to `startParentDeathWatch`. */
  startParentWatch?: typeof startParentDeathWatch;
  /** Parent-death poll cadence; defaults to {@link SESSION_PARENT_WATCH_INTERVAL_MS}. */
  parentWatchIntervalMs?: number;
}

/**
 * Install pipe/signal/parent-death shutdown triggers. Returns a disposer that
 * removes every listener and stops the parent watcher; after disposal no
 * trigger fires. Safe to call the disposer multiple times.
 */
export function installStdioShutdownTriggers(opts: StdioShutdownTriggerOptions): () => void {
  const stdin = opts.stdin ?? process.stdin;
  const stdout = opts.stdout ?? process.stdout;
  const proc = opts.proc ?? process;
  const startWatch = opts.startParentWatch ?? startParentDeathWatch;

  let fired = false;
  let disposed = false;
  const bindings: Array<{
    target: Listenable;
    event: string;
    handler: (...args: unknown[]) => void;
  }> = [];

  const fire = (reason: string): void => {
    if (fired || disposed) return;
    fired = true;
    opts.onShutdown(reason);
  };

  const listen = (
    target: Listenable,
    event: string,
    handler: (...args: unknown[]) => void,
  ): void => {
    target.on(event, handler);
    bindings.push({ target, event, handler });
  };

  // Client closed its end of stdin (normal MCP host exit).
  listen(stdin, 'end', () => fire('stdin-end'));
  listen(stdin, 'close', () => fire('stdin-close'));
  // A pipe error means the reader is gone even if 'end'/'close' never fire.
  listen(stdin, 'error', () => fire('stdin-error'));
  // Only a broken stdout pipe means the client is gone; other stream errors
  // (ENOSPC, EACCES) must not take a healthy session down.
  listen(stdout, 'error', (...args: unknown[]) => {
    if (isBrokenPipe(args[0])) fire('stdout-broken-pipe');
  });

  listen(proc, 'SIGINT', () => fire('SIGINT'));
  listen(proc, 'SIGTERM', () => fire('SIGTERM'));
  listen(proc, 'SIGHUP', () => fire('SIGHUP'));
  // Emitted only for processes spawned with an IPC channel whose parent exits.
  listen(proc, 'disconnect', () => fire('ipc-disconnect'));

  // Primary belt: a session reparented to init (ppid 1) after starting with a
  // real parent shuts itself down even when stdin stayed open via an inherited
  // pipe (the TRA-921 runaway-CPU shape). The helper itself skips ppid-1-at-
  // startup so supervised/containerised processes are not misclassified.
  const stopWatch = startWatch((reason) => fire(reason), {
    intervalMs: opts.parentWatchIntervalMs ?? SESSION_PARENT_WATCH_INTERVAL_MS,
  });

  return () => {
    if (disposed) return;
    disposed = true;
    for (const binding of bindings) {
      try {
        binding.target.removeListener(binding.event, binding.handler);
      } catch {
        /* best-effort teardown */
      }
    }
    bindings.length = 0;
    try {
      stopWatch();
    } catch {
      /* best-effort teardown */
    }
  };
}
