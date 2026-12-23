/**
 * TRA-1127 — /health must stay answerable while the daemon indexes.
 *
 * The field report: the production daemon (21 projects loaded) did not answer
 * `/health` for over 5 s during a reindex burst, at 99% CPU, with 62% of main
 * thread samples inside synchronous `sqlite3_step`. A session that cannot reach
 * /health concludes the daemon is dead and starts its own full local index —
 * so a merely busy daemon manufactures N independent indexers, which makes it
 * busier. The failure amplifies itself.
 *
 * The mechanism is not "SQLite is synchronous" on its own. The indexing paths
 * already yield with `setImmediate` between chunks. But Node drains the whole
 * check-phase queue before returning to poll, so N concurrent indexers that
 * each yield still stack N chunks into a single turn: the window a pending
 * health request waits for is the SUM of every project's chunk, not the
 * largest one. Measured on a bare HTTP server with 50 ms chunks, p50 request
 * latency was 100 ms at N=1 and 2 100 ms at N=21.
 *
 * These two tests guard the two halves of that: the primitive
 * (`runInOwnTurn`) under synthetic load, and real indexing of several projects
 * at once.
 *
 * The primitive test is the sharp one — it fails on any regression in the
 * fairness chain itself. The real-load test is coarser by construction: the
 * pipeline yields at several points, so breaking one of them can be masked by
 * the others on a small corpus. It is here to catch the wiring coming undone
 * wholesale, not to localise which yield was lost.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { monitorEventLoopDelay } from 'node:perf_hooks';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { TraceMcpConfigSchema } from '../../src/config.js';
import { initializeDatabase } from '../../src/db/schema.js';
import { Store } from '../../src/db/store.js';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import { runInOwnTurn } from '../../src/utils/event-loop.js';

/** Burn `ms` of CPU on the main thread — stands in for a persist transaction. */
function spin(ms: number): void {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    /* busy */
  }
}

/** Event-loop stall observed while `run()` is in flight, in ms. This is what a
 *  pending /health request waits for: the handler itself is a constant-time
 *  JSON reply, so its latency IS the loop delay.
 *
 *  Statistics returned because they behave differently on a shared runner:
 *   - `p50` is the per-turn window. Each turn's synchronous unit is a fixed
 *     wall-clock spin, so the median lands on that unit (and on N × unit only
 *     when N callers stack into one turn). A single preemption by another job
 *     or the VM scheduler moves one sample, not the median.
 *   - `count` is how many timer samples the monitor saw. When callers stack in
 *     a turn, one timer tick covers the whole stacked turn, so the count drops
 *     in proportion to the stack depth; a microtask-only drain (never reaching
 *     the timer phase) records zero samples, where percentile() returns 0 and
 *     would slip under any upper-bound comparison.
 *   - `max` is a single sample, so anything that preempts the process once —
 *     another job on the box, a GC pause, the VM's own scheduler — lands in it
 *     whole. With this fix in place, `max` over the 10-project run measured
 *     25 ms locally and 176-181 ms on GitHub's macOS and Windows runners for
 *     the same code, while `p99` stayed inside its band. Comparisons
 *     therefore use `p99` for the real-indexing arms and `p50` + `count` for
 *     the synthetic primitive, where the run is pure spin and a real
 *     regression changes the median and the sample count together. */
async function loopDelayDuring(
  run: () => Promise<unknown>,
): Promise<{ max: number; p50: number; p99: number; count: number }> {
  const h = monitorEventLoopDelay({ resolution: 5 });
  h.enable();
  await run();
  h.disable();
  return {
    max: h.max / 1e6,
    p50: h.percentile(50) / 1e6,
    p99: h.percentile(99) / 1e6,
    count: h.count,
  };
}

describe('runInOwnTurn keeps the stall window flat as concurrency grows', () => {
  const UNIT_MS = 30;
  const UNITS = 12;
  // Median of one 30 ms spin is 30 ms; two callers stacked in a turn would
  // make it 60 ms. 2× leaves room for scheduling jitter while still catching
  // partial stacking, where the old `max < 4×UNIT` bound would not.
  const ONE_TURN_MS = UNIT_MS * 2;

  async function worker(): Promise<void> {
    for (let i = 0; i < UNITS; i++) await runInOwnTurn(() => spin(UNIT_MS));
  }

  it('one indexer: the window is one unit', async () => {
    const { p50, count } = await loopDelayDuring(() => worker());
    expect(count).toBeGreaterThanOrEqual(UNITS / 2);
    expect(p50).toBeLessThan(ONE_TURN_MS);
  }, 30_000);

  it('eight indexers: the window is still one unit, not eight', async () => {
    const { p50, count } = await loopDelayDuring(() =>
      Promise.all(Array.from({ length: 8 }, () => worker())),
    );
    // 8 workers × 12 units = 96 turns, each producing one monitor sample.
    // Stacking k callers per turn divides that count by k (k=8 → ~12 samples,
    // pre-fix; microtask-only yield → 0), so require at least 6/8 of the
    // expected samples. Pre-fix median was ~8 × UNIT_MS (the whole check-phase
    // queue drains before poll); with one turn per unit it sits at UNIT_MS.
    expect(count).toBeGreaterThanOrEqual(UNITS * 6);
    expect(p50).toBeLessThan(ONE_TURN_MS);
  }, 30_000);
});

describe('real indexing load: many projects at once', () => {
  const PROJECTS = 10;
  const FILES = 400;
  let tmpRoot: string;
  const roots: string[] = [];

  beforeAll(() => {
    tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'tra1127-'));
    for (let p = 0; p < PROJECTS; p++) {
      const root = path.join(tmpRoot, `proj${p}`);
      fs.mkdirSync(path.join(root, 'src'), { recursive: true });
      for (let f = 0; f < FILES; f++) {
        const prev = f === 0 ? '' : `import { fn${f - 1} } from './mod${f - 1}.js';\n`;
        fs.writeFileSync(
          path.join(root, 'src', `mod${f}.ts`),
          `${prev}export class Cls${f} { run(): number { return ${f}; } }\n` +
            `export function fn${f}(): number { return new Cls${f}().run(); }\n` +
            `export const CONST${f} = fn${f}();\n`,
        );
      }
      roots.push(root);
    }
  }, 60_000);

  afterAll(async () => {
    if (tmpRoot) {
      // TRA-2427: async rm so Windows NTFS recursive deletion of 4,000 files
      // does not freeze the event loop and has an explicit 60s timeout budget.
      await fs.promises.rm(tmpRoot, {
        recursive: true,
        force: true,
        maxRetries: 5,
        retryDelay: 200,
      });
    }
  }, 60_000);

  /** The DB handle comes back with the pipeline because `dispose()` does not
   *  close it — in the daemon that is the caller's job, and a test that skips
   *  it leaves ten open SQLite files per arm. POSIX unlinks them anyway;
   *  Windows fails the whole suite with `EBUSY ... unlink conc.db`. */
  function makePipeline(
    root: string,
    dbName: string,
  ): { pipeline: IndexingPipeline; close: () => void } {
    const db = initializeDatabase(path.join(root, dbName));
    return {
      pipeline: new IndexingPipeline(
        new Store(db),
        PluginRegistry.createWithDefaults(),
        TraceMcpConfigSchema.parse({ root }),
        root,
      ),
      close: () => db.close(),
    };
  }

  async function delayIndexing(
    dbName: string,
    mode: 'concurrent' | 'sequential',
  ): Promise<{ max: number; p99: number }> {
    const made = roots.map((r) => makePipeline(r, dbName));
    try {
      return await loopDelayDuring(async () => {
        if (mode === 'concurrent') {
          await Promise.all(made.map((m) => m.pipeline.indexAll(false)));
        } else {
          for (const m of made) await m.pipeline.indexAll(false);
        }
      });
    } finally {
      for (const m of made) {
        await m.pipeline.dispose();
        m.close();
      }
    }
  }

  it(`indexing ${PROJECTS} projects at once stalls no longer than indexing one`, async () => {
    // Same corpus, same machine, back-to-back: indexing the projects one after
    // another gives the width of a single project's largest synchronous unit.
    // Doing all of them at once must not make that window wider — pre-fix it
    // grew with the project count, which is how a busy daemon stopped
    // answering /health for seconds at a time with 21 projects loaded.
    const sequential = await delayIndexing('seq.db', 'sequential');
    // TRA-1571: quarantined retry around the CONCURRENT arm only. The 2026-09-16
    // scheduled run failed at 3.7x (concurrent p99 236.6 ms vs sequential 63.7 ms)
    // on a shared runner where even the sequential arm's max hit 345.8 ms — box
    // noise, not the fairness chain: locally the same code sits at or below 1x.
    // Raising the bound is the wrong fix (pre-fix measures 4x, so 5x would pass
    // a real regression); re-measuring is the right one, because noise that
    // inflates one arm rarely inflates three in a row while a regressed chain
    // fails every attempt. Each attempt uses a fresh DB name so the second run
    // does not measure incremental-skipped indexing, which would pass trivially.
    // The sequential baseline is measured once: noise there only LOOSENS the
    // bound, so it cannot cause this failure.
    let concurrent = await delayIndexing('conc.db', 'concurrent');
    console.log(
      `loop delay p99: sequential=${sequential.p99.toFixed(1)}ms concurrent=${concurrent.p99.toFixed(1)}ms ` +
        `(max: ${sequential.max.toFixed(1)}ms / ${concurrent.max.toFixed(1)}ms)`,
    );
    for (let attempt = 1; attempt <= 2 && concurrent.p99 >= sequential.p99 * 3; attempt++) {
      concurrent = await delayIndexing(`conc-retry${attempt}.db`, 'concurrent');
      console.log(
        `loop delay p99 (retry ${attempt}): concurrent=${concurrent.p99.toFixed(1)}ms ` +
          `(max: ${concurrent.max.toFixed(1)}ms) vs sequential=${sequential.p99.toFixed(1)}ms`,
      );
    }
    // 3x, not 2x, and on p99 rather than max. Measured with the fairness chain
    // disabled, concurrent p99 is 4x sequential (107 ms vs 27 ms) and max is
    // 5-7x; with it, concurrent p99 sits at or below sequential (24 ms vs
    // 28 ms). The bound therefore sits in a wide empty gap. It was 2x on max,
    // which put it inside the runner's own jitter: both macOS and Windows CI
    // failed the case at 2.1x on the very commit that introduced it, with
    // sequential itself three times its local value.
    expect(concurrent.p99).toBeLessThan(sequential.p99 * 3);
  }, 300_000);
});
