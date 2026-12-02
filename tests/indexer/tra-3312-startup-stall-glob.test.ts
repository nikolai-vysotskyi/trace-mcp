/**
 * TRA-3312: regression test for the daemon's seven startup-watchdog SIGKILLs
 * on 2026-12-02 — collectFiles' primary glob walk buffered the whole tree
 * before resolving, so a large root (observed in the field: a ~15k-file
 * container overlapping several registered subprojects, force-reindexed
 * after a version bump) could run thousands of fast-glob continuations
 * without a single macrotask turn, starving StallWatchdog's beat past its
 * 180s fatalAfterMs. Pins the fix: the primary walk now streams and yields
 * every 256 entries, the same cadence already used by the deep-glob
 * fallback below it.
 */
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TraceMcpConfigSchema } from '../../src/config.js';
import { collectFiles } from '../../src/indexer/file-collector.js';
import * as eventLoop from '../../src/utils/event-loop.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

describe('TRA-3312: collectFiles primary glob walk yields to the event loop', () => {
  let tmpDir: string;

  beforeEach(() => {
    tmpDir = createTmpDir('tra-3312-');
  });

  afterEach(() => {
    removeTmpDir(tmpDir);
    vi.restoreAllMocks();
  });

  it('yields every 256 entries on a large tree instead of resolving in one block', async () => {
    const src = path.join(tmpDir, 'src');
    fs.mkdirSync(src, { recursive: true });
    const FILE_COUNT = 700;
    for (let i = 0; i < FILE_COUNT; i++) {
      fs.writeFileSync(path.join(src, `file_${i}.ts`), `export const v${i} = ${i};\n`);
    }

    const yieldSpy = vi.spyOn(eventLoop, 'yieldToEventLoopFair');
    const config = TraceMcpConfigSchema.parse({ include: ['**/*.ts'], exclude: [] });

    const result = await collectFiles({
      config,
      rootPath: tmpDir,
      workspaces: [],
      traceignore: undefined,
      maxFiles: 10_000,
    });

    expect(result.truncated).toBe(false);
    expect(result.files).toHaveLength(FILE_COUNT);
    // 700 entries with a yield every 256 (at 256, 512) -> at least 2 yields
    // from the primary walk alone. Before the fix, this walk never yielded
    // regardless of tree size.
    expect(yieldSpy.mock.calls.length).toBeGreaterThanOrEqual(2);
  });
});
