import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { attachDetachedChildCleanup, clearDaemonPidFileIfOwner } from '../lifecycle.js';

type ChildArg = Parameters<typeof attachDetachedChildCleanup>[0];

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
});

function makePidFile(pid: number, token?: string): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-detached-cleanup-'));
  dirs.push(dir);
  const file = path.join(dir, 'daemon.pid');
  fs.writeFileSync(file, token ? `${pid}\n${token}\n` : `${pid}\n`);
  return file;
}

function fakeChild(pid: number): EventEmitter & { pid: number } {
  return Object.assign(new EventEmitter(), { pid });
}

describe('clearDaemonPidFileIfOwner', () => {
  it('removes the file only when it still names the given pid', () => {
    const file = makePidFile(4242, 'linux:99');
    expect(clearDaemonPidFileIfOwner(1111, file)).toBe(false);
    expect(fs.existsSync(file)).toBe(true);
    expect(clearDaemonPidFileIfOwner(4242, file)).toBe(true);
    expect(fs.existsSync(file)).toBe(false);
  });

  it('is a no-op for missing/garbage files and invalid pids', () => {
    const file = makePidFile(1);
    fs.writeFileSync(file, 'not-a-pid\n');
    expect(clearDaemonPidFileIfOwner(1, file)).toBe(false);
    expect(clearDaemonPidFileIfOwner(-1, file)).toBe(false);
    expect(clearDaemonPidFileIfOwner(1, path.join(path.dirname(file), 'missing.pid'))).toBe(false);
  });
});

describe('attachDetachedChildCleanup', () => {
  it('clears a stale pid registration and reports async spawn errors', () => {
    const file = makePidFile(5151);
    const child = fakeChild(5151);
    const onSpawnError = vi.fn();
    attachDetachedChildCleanup(child as unknown as ChildArg, {
      pidFilePath: file,
      onSpawnError,
    });

    child.emit('error', new Error('spawn ENOENT'));
    expect(onSpawnError).toHaveBeenCalledTimes(1);
    expect(fs.existsSync(file)).toBe(false);
  });

  it('clears the registration when the detached child exits early', () => {
    const file = makePidFile(6262);
    const child = fakeChild(6262);
    attachDetachedChildCleanup(child as unknown as ChildArg, { pidFilePath: file });
    child.emit('exit', 2, null);
    expect(fs.existsSync(file)).toBe(false);
  });

  it('never removes a registration that now belongs to a different daemon', () => {
    const file = makePidFile(7777);
    const child = fakeChild(6262);
    attachDetachedChildCleanup(child as unknown as ChildArg, { pidFilePath: file });
    child.emit('exit', 1, null);
    expect(fs.existsSync(file)).toBe(true);
    expect(fs.readFileSync(file, 'utf-8').startsWith('7777\n')).toBe(true);
  });
});
