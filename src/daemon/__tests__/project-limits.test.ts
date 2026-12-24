/**
 * Bounded preflight walk: mirrors the Rust daemon's `trace-index` limits so
 * oversized roots are quarantined deterministically instead of half-indexed.
 */
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { TraceMcpConfig } from '../../config.js';
import { removeTmpDir, tmpRootOutsideTaskDir } from '../../../tests/test-utils.js';
import {
  DEFAULT_IGNORED_DIRS,
  DEFAULT_MAX_FILES,
  DEFAULT_MAX_TOTAL_BYTES,
  checkRepoLimits,
  projectLimitConfig,
} from '../project-limits.js';

const dirs: string[] = [];
function tmpDir(prefix: string): string {
  const dir = tmpRootOutsideTaskDir(prefix);
  dirs.push(dir);
  return dir;
}
function write(root: string, rel: string, content: string): void {
  const abs = path.join(root, rel);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, content);
}

afterEach(() => {
  while (dirs.length > 0) {
    const dir = dirs.pop();
    if (dir) removeTmpDir(dir);
  }
});

describe('checkRepoLimits', () => {
  it('counts visible regular files, skips hidden/ignored/symlinks, and sums included bytes', async () => {
    const root = tmpDir('limits-count-');
    write(root, 'a.ts', '1234');
    write(root, 'src/b.ts', '123456');
    write(root, '.hidden.ts', 'ignored');
    write(root, 'node_modules/dep.ts', 'ignored');
    write(root, 'custom-skip/skip.ts', 'ignored');
    fs.symlinkSync(path.join(root, 'a.ts'), path.join(root, 'link.ts'));

    const result = await checkRepoLimits(root, {
      ...projectLimitConfig(null),
      // Include custom ignore plus the default dependency skip.
      ignoredDirs: [...DEFAULT_IGNORED_DIRS, 'custom-skip'],
    });
    expect(result.complete).toBe(true);
    expect(result.breach).toBeNull();
    expect(result.files).toBe(2);
    expect(result.totalBytes).toBe(10);
    expect(result.oversizedFiles).toBe(0);
  });

  it('counts oversized files toward max_files but not toward total bytes', async () => {
    const root = tmpDir('limits-oversized-');
    write(root, 'big.ts', '1234567890');
    write(root, 'small.ts', 'abc');

    const result = await checkRepoLimits(root, {
      ignoredDirs: [],
      maxFileBytes: 5,
      limits: { maxFiles: 10, maxTotalBytes: 1_000 },
    });
    expect(result.files).toBe(2);
    expect(result.oversizedFiles).toBe(1);
    expect(result.totalBytes).toBe(3);
    expect(result.breach).toBeNull();
  });

  it('stops deterministically at the first max_files breach', async () => {
    const root = tmpDir('limits-files-');
    for (let i = 0; i < 5; i++) write(root, `f${i}.ts`, 'x');

    const result = await checkRepoLimits(root, {
      ...projectLimitConfig(null),
      limits: { maxFiles: 2, maxTotalBytes: 0 },
    });
    expect(result.breach).toMatchObject({ kind: 'files', found: 3, limit: 2 });
    expect(result.breach?.message).toContain('security.max_files');
    expect(result.files).toBe(3);
  });

  it('stops at the total-bytes cap', async () => {
    const root = tmpDir('limits-bytes-');
    write(root, 'a.ts', '1234');
    write(root, 'b.ts', '123456');

    const result = await checkRepoLimits(root, {
      ...projectLimitConfig(null),
      limits: { maxFiles: 0, maxTotalBytes: 5 },
    });
    expect(result.breach).toMatchObject({ kind: 'total_bytes', found: 10, limit: 5 });
    expect(result.breach?.message).toContain('total-bytes cap');
  });

  it('throws for a missing or non-directory root', async () => {
    const root = tmpDir('limits-missing-');
    await expect(
      checkRepoLimits(path.join(root, 'nope'), projectLimitConfig(null)),
    ).rejects.toThrow(/does not exist/);
    const file = path.join(root, 'file.ts');
    fs.writeFileSync(file, 'x');
    await expect(checkRepoLimits(file, projectLimitConfig(null))).rejects.toThrow(
      /not a directory/,
    );
  });
});

describe('projectLimitConfig', () => {
  it('falls back to the built-in limits and directory skip list', () => {
    const cfg = projectLimitConfig(null);
    expect(cfg.ignoredDirs).toEqual([...DEFAULT_IGNORED_DIRS]);
    expect(cfg.limits).toEqual({
      maxFiles: DEFAULT_MAX_FILES,
      maxTotalBytes: DEFAULT_MAX_TOTAL_BYTES,
    });
  });

  it('merges config ignore.directories and **/<dir>/** excludes with the built-ins', () => {
    const config = {
      ignore: { directories: ['custom-cache'] },
      exclude: ['**/dist/**', '**/generated/**', '**/*.map'],
      security: { max_files: 42, max_total_bytes: 2_147_483_648, max_file_size_bytes: 77 },
    } as unknown as TraceMcpConfig;
    const cfg = projectLimitConfig(config);
    expect(cfg.ignoredDirs).toContain('custom-cache');
    expect(cfg.ignoredDirs).toContain('generated');
    expect(cfg.ignoredDirs).toContain('node_modules');
    expect(cfg.limits.maxFiles).toBe(42);
    expect(cfg.limits.maxTotalBytes).toBe(2_147_483_648);
    expect(cfg.maxFileBytes).toBe(77);
  });

  it('keeps the 1 GiB default when max_total_bytes is unset', () => {
    const cfg = projectLimitConfig({ security: { max_files: 5 } } as unknown as TraceMcpConfig);
    expect(cfg.limits.maxTotalBytes).toBe(DEFAULT_MAX_TOTAL_BYTES);
    expect(cfg.limits.maxTotalBytes).toBe(1024 * 1024 * 1024);
  });
});
