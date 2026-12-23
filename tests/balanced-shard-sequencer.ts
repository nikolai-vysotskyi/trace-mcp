import { relative, sep } from 'node:path';
import { BaseSequencer, type TestSpecification } from 'vitest/node';

/**
 * Deterministic shard sequencer that spreads neighbouring test files across shards.
 *
 * Vitest's default sequencer assigns contiguous slices of the sha1(path)-sorted
 * file list. That keeps shard membership stable, but on this suite it clusters
 * slow directories into one shard: replaying the measured 1251-file Windows
 * timings through it put 357s of test work in one of three shards and 211s in
 * another. CI shards are independent runners, so the slowest shard sets the wall
 * clock.
 *
 * Instead, sort files by their repository-relative path (deterministic across
 * platforms, independent of the checkout root) and deal them round-robin in
 * alternating directions ("snake"). Each shard still gets an equal file count,
 * every file is assigned to exactly one shard, and files from the same
 * directory land in different shards. Replaying the same Windows timings gives
 * 275s / 282s / 304s instead of 211s / 293s / 357s.
 */
export default class BalancedShardSequencer extends BaseSequencer {
  async shard(files: TestSpecification[]): Promise<TestSpecification[]> {
    const { config } = this.ctx;
    const shard = config.shard;
    if (!shard) return files;

    const relativePath = (spec: TestSpecification): string =>
      relative(config.root, spec.moduleId).split(sep).join('/');

    // Sort descending by relative path, then snake-deal into shard.count buckets.
    const sorted = [...files].sort((a, b) => {
      const aPath = relativePath(a);
      const bPath = relativePath(b);
      if (aPath === bPath) return 0;
      return aPath < bPath ? 1 : -1;
    });

    return sorted.filter((_, index) => {
      const round = Math.floor(index / shard.count);
      const offset = index % shard.count;
      const bucket = round % 2 === 0 ? offset : shard.count - 1 - offset;
      return bucket === shard.index - 1;
    });
  }
}
