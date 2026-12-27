import { configDefaults, defineConfig } from 'vitest/config';
import BalancedShardSequencer from './tests/balanced-shard-sequencer.js';

export default defineConfig({
  test: {
    globals: true,
    testTimeout: 10000,
    // Balanced sharding: --shard deals neighbouring (same-directory) files
    // across shards instead of contiguous slices of a hash-sorted list, so one
    // slow directory cannot pin the slowest CI shard (see the sequencer file).
    // TRA-2427: cap worker concurrency on Windows in CI to 2.
    // On 4-vCPU Windows Server 2025 runners with 7 GB RAM, unconstrained Vitest
    // forks (4 workers) concurrently spawning subprocesses (cmd.exe, powershell,
    // git) and running extract worker pools caused severe CPU scheduling latency
    // and disk I/O thrashing on NTFS. Capping workers to 2 bounds peak process
    // creation contention and prevents timeouts.
    maxWorkers: process.env.CI && process.platform === 'win32' ? 2 : undefined,
    // The desktop app and integrations have their own test dependencies and
    // Vitest configs. The core runner must not collect their tests.
    // The Rust workspace and its fixture repositories are tested by cargo,
    // not Vitest; fixture files named *.test.ts under rust/ are not TS tests.
    // The token-economy benchmark fixture is measured by its own harness; its
    // auth.test.ts is test-to-source mapping input, not a Vitest test.
    exclude: [
      ...configDefaults.exclude,
      'packages/app/**',
      'integrations/**',
      'rust/**',
      'benchmarks/token-economy/fixtures/**',
    ],
    // Redirect the trace-mcp global home (~/.trace-mcp) to a per-worker temp dir
    // BEFORE any project module resolves it at import time, so the suite never
    // reads or writes the developer's real topology.db / decisions.db / registry.
    setupFiles: ['./tests/setup/isolate-home.ts'],
    // verify_patch opens new pages in an installed browser; only the layout
    // check's own tests should start one.
    env: { CHROME_BIN: '/nonexistent/browser' },
    sequence: { sequencer: BalancedShardSequencer },
    reporters: ['default', './tests/force-exit-reporter.ts'],
  },
});
