/**
 * Isolated fixture arms for the token-economy benchmark.
 *
 * Every measurement works on a throwaway copy of the committed fixture and a
 * throwaway HOME / TRACE_MCP_DATA_DIR, so a run never reads the developer's
 * index, decisions, savings log, or daemon. The TS server is also launched
 * with `scripts/bench-local-only.mjs` so an already-running daemon on the
 * machine cannot answer the session at its own preset (TRA-951).
 *
 * The fixture copy is canonicalized with `realpathSync`: on macOS os.tmpdir()
 * yields `/var/folders/...` while the server resolves `/private/var/...`; the
 * index hash is path-derived, so mixing the two creates a second empty index.
 */
import { spawnSync } from 'node:child_process';
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import os from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Engine } from './types.js';

export const REPO_ROOT = fileURLToPath(new URL('../../..', import.meta.url));
export const FIXTURE_DIR = join(REPO_ROOT, 'benchmarks/token-economy/fixtures/sample-repo');
export const RUST_BINARY = join(REPO_ROOT, 'rust/target/debug/trace');
export const TS_CLI = join(REPO_ROOT, 'dist/cli.js');
export const LOCAL_ONLY_BLOCKER = join(REPO_ROOT, 'scripts/bench-local-only.mjs');

export interface Arm {
  engine: Engine;
  armDir: string;
  root: string;
  home: string;
  dataDir: string;
  env: NodeJS.ProcessEnv;
  rustDb?: string;
  cleanup(): void;
}

export interface ArmOptions {
  engine: Engine;
  /** Merged into the isolated global config (`$TRACE_MCP_DATA_DIR/.config.json`). */
  config?: Record<string, unknown>;
  /** Extra environment variables for the server process. */
  env?: Record<string, string>;
}

/** Count the fixture's files (excluding the copied temp arm). */
export function countFixtureFiles(): number {
  let count = 0;
  const walk = (dir: string): void => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.isDirectory()) walk(join(dir, entry.name));
      else count += 1;
    }
  };
  walk(FIXTURE_DIR);
  return count;
}

function daemonPort(): string {
  const configured = process.env.TRACE_MCP_DAEMON_PORT;
  return configured && /^\d+$/.test(configured) ? configured : '3741';
}

/**
 * Environment for an isolated server arm. Starts from a clean slate: every
 * inherited `TRACE_MCP_*` knob (a developer's response budget, preset, client
 * profile, DB path) is removed before the benchmark's own values are set.
 */
export function buildArmEnv(home: string, extra: Record<string, string> = {}): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [key, value] of Object.entries(process.env)) {
    if (key.startsWith('TRACE_MCP_') || key === 'TRACE_HOME' || key === 'TRACE_PROJECT_ROOT')
      continue;
    env[key] = value;
  }
  const port = daemonPort();
  const dataDir = join(home, '.trace');
  env.HOME = home;
  env.TRACE_HOME = dataDir;
  env.TRACE_MCP_DATA_DIR = dataDir;
  env.TRACE_MCP_NO_DAEMON = '1';
  env.TRACE_MCP_DAEMON_PORT = port;
  env.TRACE_MCP_BENCH_BLOCK_PORT = port;
  env.TRACE_MCP_LOG_LEVEL = env.TRACE_MCP_LOG_LEVEL ?? 'silent';
  for (const [key, value] of Object.entries(extra)) env[key] = value;
  return env;
}

function writeGlobalConfig(home: string, config: Record<string, unknown> | undefined): void {
  if (!config) return;
  const dataDir = join(home, '.trace');
  mkdirSync(dataDir, { recursive: true });
  writeFileSync(join(dataDir, '.config.json'), `${JSON.stringify(config, null, 2)}\n`);
}

function buildRustIndex(root: string, dbPath: string, env: NodeJS.ProcessEnv): void {
  if (!existsSync(RUST_BINARY)) {
    throw new Error(
      `Rust binary missing at ${RUST_BINARY}. Build it with: cd rust && cargo build -p trace-cli`,
    );
  }
  const result = spawnSync(RUST_BINARY, ['index', root, '--db', dbPath], {
    cwd: root,
    env,
    encoding: 'utf8',
    timeout: 120_000,
  });
  if (result.status !== 0) {
    throw new Error(
      `Failed to index fixture for Rust (exit ${result.status}): ${(result.stderr || result.stdout || '').slice(-500)}`,
    );
  }
}

export function createArm(options: ArmOptions): Arm {
  if (!existsSync(FIXTURE_DIR)) {
    throw new Error(`Fixture directory missing: ${FIXTURE_DIR}`);
  }
  const armDir = realpathSync(mkdtempSync(join(os.tmpdir(), 'trace-token-economy-')));
  const root = join(armDir, 'repo');
  const home = join(armDir, 'home');
  cpSync(FIXTURE_DIR, root, { recursive: true });
  writeGlobalConfig(home, options.config);
  const env = buildArmEnv(home, options.env);
  let rustDb: string | undefined;
  if (options.engine === 'rust') {
    rustDb = join(armDir, 'index.db');
    buildRustIndex(root, rustDb, env);
  }
  return {
    engine: options.engine,
    armDir,
    root,
    home,
    dataDir: join(home, '.trace'),
    env,
    rustDb,
    cleanup: () => {
      try {
        rmSync(armDir, { recursive: true, force: true, maxRetries: 3 });
      } catch {
        // A leftover temp dir is not worth failing a completed measurement.
      }
    },
  };
}
