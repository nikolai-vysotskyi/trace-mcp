import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { getGuardMode, initializeGuard } from '../guard-control';

describe('desktop guard initialization', () => {
  let root: string;

  beforeEach(() => {
    root = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-desktop-guard-'));
  });

  afterEach(() => {
    fs.rmSync(root, { recursive: true, force: true });
  });

  it('pins a fresh project to strict without writing an install-date', () => {
    const result = initializeGuard(root);
    expect(result).toEqual({ initialized: true, mode: 'strict' });
    expect(getGuardMode(root)).toBe('strict');
    expect(
      fs.readFileSync(path.join(root, '.trace-mcp', 'guard-mode'), 'utf8').trim(),
    ).toBe('strict');
    // No 7-day coach grace window written.
    expect(fs.existsSync(path.join(root, '.trace-mcp', 'install-date'))).toBe(false);
  });

  it('is idempotent and preserves an explicit coach choice', () => {
    const dir = path.join(root, '.trace-mcp');
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, 'guard-mode'), 'coach\n');

    const result = initializeGuard(root);
    expect(result).toEqual({ initialized: false, mode: 'coach' });
    expect(getGuardMode(root)).toBe('coach');
    expect(fs.existsSync(path.join(dir, 'install-date'))).toBe(false);
  });
});
