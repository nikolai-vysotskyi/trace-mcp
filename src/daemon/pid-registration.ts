import { createRequire } from 'node:module';
import { Worker } from 'node:worker_threads';

// Project loading must not run this SQLite write on the daemon's event loop.
// An auto-checkpoint may happen inside sqlite3_step, well beyond busy_timeout.
const workerSource = `
  // eval workers run as CommonJS even though the parent module is ESM.
  const load = require;
  const { parentPort, workerData } = load('node:worker_threads');
  const Database = load(workerData.sqliteModule);
  let db;
  try {
    db = new Database(workerData.dbPath);
    db.pragma('busy_timeout = 5000');
    db.prepare("INSERT OR REPLACE INTO server_state (key, value) VALUES ('pid', ?)")
      .run(String(workerData.pid));
    db.prepare("INSERT OR REPLACE INTO server_state (key, value) VALUES ('started_at', ?)")
      .run(workerData.startedAt);
    parentPort.postMessage(null);
  } catch (error) {
    parentPort.postMessage(String(error));
  } finally {
    db?.close();
  }
`;

/**
 * Hard ceiling for a PID registration worker. Past this the worker is
 * terminated so a wedged SQLite handle cannot park a worker thread (and an
 * open DB handle) for the daemon's lifetime.
 */
export const PID_REGISTRATION_TIMEOUT_MS = 15_000;

export function writeServerPidOffThread(
  dbPath: string,
  timeoutMs: number = PID_REGISTRATION_TIMEOUT_MS,
): Promise<void> {
  const sqliteModule = createRequire(import.meta.url).resolve('better-sqlite3');
  return new Promise((resolve, reject) => {
    const worker = new Worker(workerSource, {
      eval: true,
      workerData: { sqliteModule, dbPath, pid: process.pid, startedAt: new Date().toISOString() },
    });
    let settled = false;
    let timedOut = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const settle = (error?: Error): void => {
      if (settled) return;
      settled = true;
      if (timer !== undefined) clearTimeout(timer);
      timer = undefined;
      if (error) reject(error);
      else resolve();
    };

    timer = setTimeout(() => {
      if (settled) return;
      timedOut = true;
      // Reject only after termination completes: callers (and Windows test
      // cleanup) otherwise race a worker that still holds the SQLite handle.
      void worker.terminate().finally(() => {
        settle(new Error(`PID registration worker timed out after ${timeoutMs}ms`));
      });
    }, timeoutMs);

    worker.once('message', (error: string | null) => {
      settle(error ? new Error(error) : undefined);
    });
    worker.once('error', (error) => {
      settle(error instanceof Error ? error : new Error(String(error)));
      void worker.terminate().catch(() => {});
    });
    worker.once('exit', (code) => {
      if (settled) return;
      settle(
        new Error(
          timedOut
            ? `PID registration worker timed out after ${timeoutMs}ms`
            : `PID registration worker exited with code ${code}`,
        ),
      );
    });
  });
}
