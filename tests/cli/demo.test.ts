import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { demoCommand, runDemo, runDemoCommand } from '../../src/cli/demo.js';

const dirs: string[] = [];

function tmpDir(prefix: string): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  dirs.push(dir);
  return dir;
}

class ProcessExitSignal extends Error {
  code?: number;
  constructor(code?: number) {
    super(`process.exit(${code})`);
    this.code = code;
  }
}

function printed(spy: ReturnType<typeof vi.spyOn>): string {
  return spy.mock.calls.map((c) => String(c[0])).join('');
}

afterEach(() => {
  for (const dir of dirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
  vi.restoreAllMocks();
});

describe('offline demo', () => {
  it('rejects the invalid patch, restores the file, then accepts and applies the valid one', async () => {
    const tmpRoot = tmpDir('trace-demo-test-');
    const dataDir = tmpDir('trace-demo-data-');
    vi.stubEnv('TRACE_MCP_DATA_DIR', dataDir);
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(() => {
      throw new Error('demo must not call the network');
    });

    const result = await runDemo({ tmpRoot });

    expect(result.ok).toBe(true);
    expect(result.rejected).toBe(374);
    expect(result.accepted).toBe(375);
    expect(result.rejected).not.toBe(result.accepted);
    expect(result.restored).toBe(true);
    expect(result.final).toBe('VALUE=375\nLIMIT=3\n');
    expect(result.model_calls).toBe(0);
    expect(typeof result.reason).toBe('string');
    expect(result.reason?.length).toBeGreaterThan(0);
    expect(result.error).toBeUndefined();
    expect(fetchSpy).not.toHaveBeenCalled();
    // Only the demo's own temp dir was used; it is gone afterwards and the
    // trace data dir was not touched.
    expect(fs.readdirSync(tmpRoot)).toEqual([]);
    expect(fs.readdirSync(dataDir)).toEqual([]);
    vi.unstubAllEnvs();
  });

  it('leaves no trace-demo temp directory in the default temp root', async () => {
    const before = new Set(fs.readdirSync(os.tmpdir()));
    const result = await runDemo();
    expect(result.ok).toBe(true);
    const leaked = fs
      .readdirSync(os.tmpdir())
      .filter((name) => name.startsWith('trace-demo-') && !before.has(name));
    expect(leaked).toEqual([]);
  });

  it('reports a JSON result with exit 0 for the CLI command', async () => {
    const stdout = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    const stderr = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    const exit = vi.spyOn(process, 'exit').mockImplementation(((code?: number) => {
      throw new ProcessExitSignal(code);
    }) as never);

    await demoCommand.parseAsync(['node', 'trace-mcp-demo']);

    expect(exit).not.toHaveBeenCalled();
    expect(stderr).not.toHaveBeenCalled();
    const json = JSON.parse(printed(stdout).trim());
    expect(json).toMatchObject({
      ok: true,
      rejected: 374,
      restored: true,
      accepted: 375,
      final: 'VALUE=375\nLIMIT=3\n',
      model_calls: 0,
    });
    expect(typeof json.reason).toBe('string');
  });

  it('exits 2 on extra positional arguments or unknown options', async () => {
    const stdout = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    const stderr = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    const exit = vi.spyOn(process, 'exit').mockImplementation(((code?: number) => {
      throw new ProcessExitSignal(code);
    }) as never);

    await expect(demoCommand.parseAsync(['node', 'trace-mcp-demo', 'extra'])).rejects.toMatchObject(
      { code: 2 },
    );
    await expect(
      demoCommand.parseAsync(['node', 'trace-mcp-demo', '--project']),
    ).rejects.toMatchObject({ code: 2 });

    expect(exit).toHaveBeenCalledWith(2);
    expect(stdout).not.toHaveBeenCalled();
    expect(printed(stderr)).toContain('demo takes no arguments');
  });

  it('runs through the real CLI entrypoint without touching telemetry state', () => {
    const repoRoot = path.resolve(import.meta.dirname, '..', '..');
    const dataDir = tmpDir('trace-demo-cli-data-');
    const result = spawnSync(process.execPath, ['--import', 'tsx', 'src/cli.ts', 'demo'], {
      cwd: repoRoot,
      env: {
        ...process.env,
        NODE_OPTIONS: '',
        CI: '',
        TRACE_MCP_TELEMETRY: '',
        TRACE_MCP_DATA_DIR: dataDir,
        TRACE_MCP_GA_MEASUREMENT_ID: 'G-TEST',
        TRACE_MCP_GA_API_SECRET: 'test-secret',
      },
      encoding: 'utf8',
      timeout: 60_000,
    });

    expect(result.status, result.stderr).toBe(0);
    expect(result.stderr).not.toContain('trace-mcp sends one anonymous ping');
    const json = JSON.parse(result.stdout.trim());
    expect(json).toMatchObject({ ok: true, restored: true, model_calls: 0 });
    expect(fs.readdirSync(dataDir)).toEqual([]);
  });

  it('exits 1 with a JSON error when the demo self-check cannot run', async () => {
    const stdout = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    const stderr = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    const exit = vi.spyOn(process, 'exit').mockImplementation(((code?: number) => {
      throw new ProcessExitSignal(code);
    }) as never);
    const notADirectory = path.join(tmpDir('trace-demo-file-'), 'file');
    fs.writeFileSync(notADirectory, 'x');

    await expect(runDemoCommand({ tmpRoot: notADirectory })).rejects.toMatchObject({ code: 1 });

    expect(exit).toHaveBeenCalledWith(1);
    const json = JSON.parse(printed(stdout).trim());
    expect(json).toMatchObject({ ok: false, model_calls: 0 });
    expect(typeof json.error).toBe('string');
    expect(stderr).not.toHaveBeenCalled();
  });
});
