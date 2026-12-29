// One runner per --out directory. The lock records pid, host and start time.
// A live lock is refused; a lock left by a dead process on this host (or an unreadable one) is cleared.
// A lock from another host cannot be checked here, so it is refused until removed by hand.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export const RUNNER_LOCK = 'runner.lock';

function readLock(file) {
  try {
    const value = JSON.parse(fs.readFileSync(file, 'utf8'));
    return value && typeof value === 'object' ? value : null;
  } catch {
    return null;
  }
}

/** Whether the lock belongs to a runner that may still be alive. */
export function lockIsLive(lock, host = os.hostname()) {
  if (!lock || !Number.isInteger(lock.pid) || typeof lock.host !== 'string') return false;
  if (lock.host !== host) return true;
  try {
    process.kill(lock.pid, 0);
    return true;
  } catch (e) {
    return e.code === 'EPERM';
  }
}

/**
 * Takes `runner.lock` in `dir` or throws an error with `code: 'ELOCKED'` naming the live runner.
 * Stale locks (same host, dead pid, or unreadable content) are removed before retrying once.
 */
export function acquireRunnerLock(
  dir,
  { pid = process.pid, host = os.hostname(), started_at = new Date().toISOString() } = {},
) {
  const file = path.join(dir, RUNNER_LOCK);
  const payload = { pid, host, started_at };
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      fs.writeFileSync(file, `${JSON.stringify(payload, null, 1)}\n`, { flag: 'wx' });
      return { file, ...payload };
    } catch (e) {
      if (e.code !== 'EEXIST') throw e;
    }
    const other = readLock(file);
    if (lockIsLive(other, host)) {
      const err = new Error(
        `${path.dirname(file)} already has a live runner (pid ${other.pid} on ${other.host}, started ${other.started_at})`,
      );
      err.code = 'ELOCKED';
      err.lock = other;
      err.file = file;
      throw err;
    }
    fs.rmSync(file, { force: true });
  }
  const err = new Error(`could not take the runner lock at ${file}`);
  err.code = 'ELOCKED';
  err.file = file;
  throw err;
}

/** Removes the lock only when it is still the one this runner wrote. */
export function releaseRunnerLock(lock) {
  if (!lock?.file) return;
  const current = readLock(lock.file);
  if (current && current.pid === lock.pid && current.host === lock.host)
    fs.rmSync(lock.file, { force: true });
}
