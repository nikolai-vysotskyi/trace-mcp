/**
 * TRA-1957 — the same-thread lag monitor cannot fire while the event loop is
 * parked inside one synchronous span, so hard-stall detection lives on a
 * worker thread. These tests drive StallWatchdog with millisecond thresholds
 * against a real Worker and assert on the alert file it appends.
 */
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { dirname } from 'node:path';
import { spawn } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { StallWatchdog } from '../stall-watchdog.js';
import type { StallWatchdogOptions } from '../stall-watchdog.js';

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

function readLines(alertFile: string): Array<Record<string, unknown>> {
  let text = '';
  try {
    text = readFileSync(alertFile, 'utf8');
  } catch {
    return [];
  }
  const lines: Array<Record<string, unknown>> = [];
  for (const line of text.split('\n')) {
    if (line.trim().length === 0) continue;
    try {
      lines.push(JSON.parse(line) as Record<string, unknown>);
    } catch {
      // The worker appends while polling reads; a line caught mid-write is
      // retried on the next poll rather than throwing out of the test.
    }
  }
  return lines;
}

function kindsOf(alertFile: string): string[] {
  return readLines(alertFile).map((l) => l.kind as string);
}

/**
 * Poll until `predicate` holds. Fixed sleeps assume the worker thread gets
 * scheduled within a fixed slice of a shared CI runner — it does not on a
 * loaded macOS/Windows box, which is how the stalled/fatal/recovered and
 * clock-jump tests flaked. Waiting on the observable state (an appended line
 * or a clock read the worker already replied to) keeps the test's timing
 * budget independent of runner load: it passes as soon as the condition is
 * true and only fails if the condition never becomes true.
 */
async function waitFor(
  predicate: () => boolean,
  what: string,
  timeoutMs = 8_000,
  intervalMs = 10,
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    if (predicate()) return;
    if (Date.now() >= deadline) {
      throw new Error(`timed out after ${timeoutMs} ms waiting for ${what}`);
    }
    await sleep(intervalMs);
  }
}

describe('StallWatchdog (TRA-1957)', () => {
  let dir: string;
  let watchdogs: StallWatchdog[] = [];

  afterEach(async () => {
    for (const w of watchdogs) await w.stop();
    watchdogs = [];
    if (dir) rmSync(dir, { recursive: true, force: true });
  });

  function start(opts?: Partial<StallWatchdogOptions>): {
    watchdog: StallWatchdog;
    alertFile: string;
  } {
    dir = mkdtempSync(join(tmpdir(), 'stall-watchdog-'));
    const alertFile = join(dir, 'stall-alerts.jsonl');
    const watchdog = new StallWatchdog({
      alertFile,
      checkIntervalMs: 20,
      alertAfterMs: 80,
      fatalAfterMs: 200,
      fatalExit: false,
      ...opts,
    });
    watchdogs.push(watchdog);
    watchdog.start();
    return { watchdog, alertFile };
  }

  it('writes stalled then fatal then recovered as beats stop and resume', async () => {
    const { watchdog, alertFile } = start();
    expect(watchdog.running).toBe(true);

    // No beats after start's initial one — the worker must notice. Wait for
    // both lines instead of sleeping a fixed 350 ms: under runner load the
    // worker's 20 ms check tick can be delayed past the point where beats
    // resume, and a resumed beat resets lastBeat before `fatal` is written.
    await waitFor(() => {
      const kinds = kindsOf(alertFile);
      return kinds.includes('stalled') && kinds.includes('fatal');
    }, 'watchdog to record stalled and fatal');

    // Resume beating and keep it up — the worker must close the episode
    // and stay quiet afterwards. Poll (while beating) until `recovered`.
    await waitFor(() => {
      watchdog.beat();
      return kindsOf(alertFile).includes('recovered');
    }, 'watchdog to record recovered after beats resume');

    // Keep beating while reading so the episode cannot reopen mid-assertion.
    for (let i = 0; i < 3; i++) {
      watchdog.beat();
      await sleep(15);
    }

    const kinds = kindsOf(alertFile);
    expect(kinds).toContain('stalled');
    expect(kinds).toContain('fatal');
    expect(kinds[kinds.length - 1]).toBe('recovered');
    expect(kinds.indexOf('stalled')).toBeLessThan(kinds.indexOf('fatal'));
    expect(kinds.indexOf('fatal')).toBeLessThan(kinds.indexOf('recovered'));

    await watchdog.stop();
    expect(watchdog.running).toBe(false);
  }, 15_000);

  it('stays quiet while beats keep flowing', async () => {
    // TRA-2028: generous thresholds on purpose. The default 80 ms alert line
    // tripped once on a loaded Windows runner (1/12252, stallMs 85 vs 80)
    // when one sleep(10) beat gap stretched to 85 ms under full-suite load.
    // A 2 s line keeps the test's meaning (beats flowing => silence) while
    // tolerating even a long GC/scheduler pause on a shared runner; duration
    // is unchanged (fixed 300 ms window, beats every 5 ms).
    const { alertFile } = start({ alertAfterMs: 2000, fatalAfterMs: 10_000 });
    // Beat faster than the alert threshold for the whole window.
    const end = Date.now() + 300;
    while (Date.now() < end) {
      for (const w of watchdogs) w.beat();
      await sleep(5);
    }
    await sleep(60);
    expect(readLines(alertFile)).toEqual([]);
  }, 15_000);

  it('fires while the main thread is blocked synchronously', async () => {
    // The incident in miniature: a wedged sqlite3_step parks the event loop
    // inside one synchronous span, so no same-thread timer can fire — but
    // the worker thread keeps checking and must still report the stall.
    const { alertFile } = start({ fatalAfterMs: 10_000 });
    const end = Date.now() + 250;
    while (Date.now() < end) {
      // busy-wait: the point is that the main thread cannot beat or log here
    }
    // Poll: on a shared runner the worker thread may not have been scheduled
    // during the 250 ms busy-wait and can report on its next tick after it.
    await waitFor(() => kindsOf(alertFile).includes('stalled'), 'stalled alert');
  }, 15_000);

  it('stop() before any stall leaves no trace and is idempotent', async () => {
    const { watchdog, alertFile } = start();
    await watchdog.stop();
    await watchdog.stop();
    expect(watchdog.running).toBe(false);
    await sleep(150);
    expect(readLines(alertFile)).toEqual([]);
  }, 15_000);

  it('fatal path (prod default) SIGKILLs a wedged child and leaves a fatal line', async () => {
    // The prod default (fatalExit: true) never runs in-process here — a real
    // fatal would kill the test runner. Spawn the fixture child instead: it
    // runs the real StallWatchdog, wedges its own main thread, and must die
    // by signal with a `fatal` breadcrumb in the alert file.
    const childDir = mkdtempSync(join(tmpdir(), 'stall-fatal-'));
    try {
      const alertFile = join(childDir, 'stall-alerts.jsonl');
      const fixture = join(
        dirname(fileURLToPath(import.meta.url)),
        'fixtures',
        'stall-fatal-child.ts',
      );
      // Run through the tsx CLI entry (same loader the repo's own scripts
      // use) with the current node — no .bin/shell shims in between, so the
      // death below is observed first-hand. (Spawning node_modules/.bin/tsx
      // reaps through a wrapper that masks the signal as exit 137.)
      const tsxCli = join(process.cwd(), 'node_modules', 'tsx', 'dist', 'cli.mjs');
      const child = spawn(process.execPath, [tsxCli, fixture, alertFile, '80', '250'], {
        cwd: process.cwd(),
        stdio: 'ignore',
      });
      const result = await new Promise<{ code: number | null; signal: string | null }>(
        (resolve, reject) => {
          const timeout = setTimeout(() => {
            child.kill('SIGKILL');
            reject(new Error('fatal-path child survived 20 s — watchdog did not kill it'));
          }, 20_000);
          child.on('error', (err) => {
            clearTimeout(timeout);
            reject(err);
          });
          child.on('exit', (code, signal) => {
            clearTimeout(timeout);
            resolve({ code, signal });
          });
        },
      );
      // Survival would exit 42; a kill never reaches the exitCode line.
      // (With the old process.exit()-in-worker bug the child survives to 42
      // with no fatal line — that is exactly what this guards.)
      expect(result.code).not.toBe(42);
      // The kill surfaces as a signal when observed directly, or as 137
      // (128+SIGKILL) when a supervisor/shim reaps it first; Windows has no
      // signals and surfaces TerminateProcess as a nonzero code.
      const killed =
        result.signal === 'SIGKILL' ||
        result.code === 137 ||
        (process.platform === 'win32' && result.code !== 0 && result.code !== null);
      expect(killed).toBe(true);
      const kinds = readLines(alertFile).map((l) => l.kind);
      expect(kinds).toContain('stalled');
      expect(kinds).toContain('fatal');
    } finally {
      rmSync(childDir, { recursive: true, force: true });
    }
  }, 30_000);

  it('does not kill an isolated child after multiple system-recorded sleep cycles', async () => {
    const childDir = mkdtempSync(join(tmpdir(), 'stall-sleep-'));
    try {
      const alertFile = join(childDir, 'stall-alerts.jsonl');
      const logFile = join(childDir, 'pmset.log');
      const fixture = join(
        dirname(fileURLToPath(import.meta.url)),
        'fixtures',
        'stall-sleep-child.ts',
      );
      const tsxCli = join(process.cwd(), 'node_modules', 'tsx', 'dist', 'cli.mjs');
      const child = spawn(process.execPath, [tsxCli, fixture, alertFile, logFile], {
        cwd: process.cwd(),
        stdio: 'ignore',
      });
      const result = await new Promise<{ code: number | null; signal: string | null }>(
        (resolve, reject) => {
          const timeout = setTimeout(() => {
            child.kill('SIGKILL');
            reject(new Error('sleep test child survived 20 s'));
          }, 20_000);
          child.on('error', (err) => {
            clearTimeout(timeout);
            reject(err);
          });
          child.on('exit', (code, signal) => {
            clearTimeout(timeout);
            resolve({ code, signal });
          });
        },
      );
      expect(result).toEqual({ code: 0, signal: null });
      expect(readLines(alertFile).map((line) => line.kind)).not.toContain('fatal');
    } finally {
      rmSync(childDir, { recursive: true, force: true });
    }
  }, 30_000);

  it('retains a pre-sleep stall and kills after the wake grace if beats never resume', async () => {
    const clock = new SharedArrayBuffer(8);
    const view = new BigInt64Array(clock);
    const at = (time: string) => Date.parse(`2026-10-22 ${time} +0400`);
    Atomics.store(view, 0, BigInt(at('22:34:00')));
    const logDir = mkdtempSync(join(tmpdir(), 'stall-sleep-log-'));
    try {
      const logFile = join(logDir, 'pmset.log');
      writeFileSync(
        logFile,
        [
          '2026-10-22 22:34:27 +0400 Sleep               \tEntering Sleep state',
          '2026-10-22 22:53:56 +0400 Wake                \tWake from Deep Idle',
        ].join('\n'),
      );
      const { alertFile } = start({
        testClock: clock,
        testSleepLogFile: logFile,
        alertAfterMs: 10_000,
        fatalAfterMs: 20_000,
      });
      // Wake at 22:53:56: the 27 s not explained by the Sleep record is the
      // pre-sleep stall, so `stalled` must be retained in the alert file.
      Atomics.store(view, 0, BigInt(at('22:53:56')));
      await waitFor(
        () => kindsOf(alertFile).includes('stalled'),
        'pre-sleep stall retained at wake (clock 22:53:56)',
      );
      // Still inside the 5 s wake grace (testClock): fatal must be withheld.
      expect(kindsOf(alertFile)).not.toContain('fatal');
      Atomics.store(view, 0, BigInt(at('22:54:02')));
      await waitFor(
        () => kindsOf(alertFile).includes('fatal'),
        'fatal after the wake grace expired (clock 22:54:02)',
      );
    } finally {
      rmSync(logDir, { recursive: true, force: true });
    }
  }, 15_000);

  it('waits for a delayed Wake record before deciding whether to kill', async () => {
    const clock = new SharedArrayBuffer(8);
    const view = new BigInt64Array(clock);
    const at = (time: string) => Date.parse(`2026-10-22 ${time} +0400`);
    Atomics.store(view, 0, BigInt(at('22:34:20')));
    const logDir = mkdtempSync(join(tmpdir(), 'stall-delayed-wake-'));
    try {
      const logFile = join(logDir, 'pmset.log');
      writeFileSync(
        logFile,
        '2026-10-22 22:34:27 +0400 Sleep               \tEntering Sleep state\n',
      );
      const { alertFile } = start({
        testClock: clock,
        testSleepLogFile: logFile,
        alertAfterMs: 30_000,
        fatalAfterMs: 60_000,
      });
      // Clock jump while the Sleep record has no Wake yet: worker sees the
      // pending sleep (stalled is fine) but must withhold `fatal` until the
      // log either resolves it or the pending grace expires. Poll for the
      // observable part instead of assuming a fixed number of 20 ms ticks.
      Atomics.store(view, 0, BigInt(at('22:53:56')));
      await waitFor(
        () => kindsOf(alertFile).includes('stalled'),
        'stalled on clock jump with pending Sleep record',
      );
      expect(kindsOf(alertFile)).not.toContain('fatal');

      // The Wake record lands late. At 22:53:58 the sleep-adjusted stall is
      // 9 s (< 30 s alert line), so the worker must close the episode
      // (`recovered`) — proof it read the appended Wake before we move on.
      writeFileSync(
        logFile,
        '2026-10-22 22:34:27 +0400 Sleep               \tEntering Sleep state\n' +
          '2026-10-22 22:53:56 +0400 Wake                \tWake from Deep Idle\n',
      );
      Atomics.store(view, 0, BigInt(at('22:53:58')));
      await waitFor(
        () => kindsOf(alertFile).includes('recovered'),
        'recovered once the Wake record resolves the pending sleep',
      );

      // Advance past the grace window: sleep-adjusted stall is 36 s (>= 30 s
      // alert, < 60 s fatal), so a second `stalled` proves the worker ticked
      // in the post-wake state, and `fatal` must still be absent.
      Atomics.store(view, 0, BigInt(at('22:54:25')));
      await waitFor(
        () => kindsOf(alertFile).filter((kind) => kind === 'stalled').length >= 2,
        'second stalled after grace expired (clock 22:54:25)',
      );
      expect(kindsOf(alertFile)).not.toContain('fatal');
    } finally {
      rmSync(logDir, { recursive: true, force: true });
    }
  }, 15_000);
});
