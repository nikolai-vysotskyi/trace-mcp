import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

describe('findProjectRoot with registered projects', () => {
  let tmp: string;
  let findProjectRoot: typeof import('../project-root.js').findProjectRoot;
  let registerProject: typeof import('../registry.js').registerProject;

  beforeEach(async () => {
    tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-root-')));
    vi.stubEnv('TRACE_MCP_DATA_DIR', path.join(tmp, 'data'));
    vi.stubEnv('TRACE_MCP_REPO_ROOT', '');
    vi.resetModules();
    ({ findProjectRoot } = await import('../project-root.js'));
    ({ registerProject } = await import('../registry.js'));
  });

  afterEach(() => {
    vi.unstubAllEnvs();
    vi.resetModules();
    fs.rmSync(tmp, { recursive: true, force: true });
  });

  it('uses a registered markerless root before an unrelated ancestor marker', () => {
    fs.writeFileSync(path.join(tmp, 'package.json'), '{}');
    const root = path.join(tmp, 'container');
    const child = path.join(root, 'src');
    fs.mkdirSync(child, { recursive: true });
    registerProject(root);

    expect(findProjectRoot(root)).toBe(root);
    expect(findProjectRoot(child)).toBe(root);
  });

  it('keeps a closer child repository marker ahead of a registered parent', () => {
    const root = path.join(tmp, 'container');
    const child = path.join(root, 'repo');
    fs.mkdirSync(child, { recursive: true });
    fs.writeFileSync(path.join(child, 'package.json'), '{}');
    registerProject(root);

    expect(findProjectRoot(child)).toBe(child);
  });

  it('continues to resolve unregistered projects from markers', () => {
    const root = path.join(tmp, 'unregistered');
    const child = path.join(root, 'src');
    fs.mkdirSync(child, { recursive: true });
    fs.writeFileSync(path.join(root, 'package.json'), '{}');

    expect(findProjectRoot(child)).toBe(root);
  });

  it('status reads the registered container index from a subdirectory', async () => {
    fs.writeFileSync(path.join(tmp, 'package.json'), '{}');
    const root = path.join(tmp, 'container');
    const child = path.join(root, 'src');
    fs.mkdirSync(child, { recursive: true });
    const entry = registerProject(root);
    const { initializeDatabase } = await import('../db/schema.js');
    const db = initializeDatabase(entry.dbPath);
    db.close();

    const cwd = vi.spyOn(process, 'cwd').mockReturnValue(child);
    const log = vi.spyOn(console, 'log').mockImplementation(() => {});
    try {
      const { statusCommand } = await import('../cli/status.js');
      await statusCommand.parseAsync(['node', 'status', '--json']);
      const result = JSON.parse(String(log.mock.calls[0]?.[0]));
      expect(result.projectRoot).toBe(root);
      expect(result.stats.files).toBe(0);
    } finally {
      cwd.mockRestore();
      log.mockRestore();
    }
  });

  it('check uses the registered container database', async () => {
    fs.writeFileSync(path.join(tmp, 'package.json'), '{}');
    const root = path.join(tmp, 'container');
    const child = path.join(root, 'src');
    fs.mkdirSync(child, { recursive: true });
    const entry = registerProject(root);
    const { initializeDatabase } = await import('../db/schema.js');
    initializeDatabase(entry.dbPath).close();
    const { getDbPath } = await import('../global.js');
    const wrongDbPath = getDbPath(tmp);
    const configPath = path.join(tmp, 'gates.json');
    fs.writeFileSync(
      configPath,
      JSON.stringify({
        enabled: true,
        fail_on: 'error',
        rules: { max_cyclomatic_complexity: { threshold: 30, severity: 'warning' } },
      }),
    );

    const cwd = vi.spyOn(process, 'cwd').mockReturnValue(child);
    const write = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    try {
      const { checkCommand } = await import('../cli/check.js');
      await checkCommand.parseAsync(['node', 'check', '--config', configPath, '--format', 'json']);
      expect(fs.existsSync(wrongDbPath)).toBe(false);
      const report = JSON.parse(String(write.mock.calls[0]?.[0]));
      expect(report.summary.result).toBe('PASS');
    } finally {
      cwd.mockRestore();
      write.mockRestore();
    }
  });
});
