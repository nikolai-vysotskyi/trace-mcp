import { execSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';

const HOOK_SCRIPT = path.resolve('hooks/trace-mcp-precompact.sh');
// Same precedence as the hook and src/global.ts:
// TRACE_MCP_DATA_DIR → TRACE_MCP_HOME → TRACE_HOME → ~/.trace.
const TRACE_MCP_HOME =
  process.env.TRACE_MCP_DATA_DIR ||
  process.env.TRACE_MCP_HOME ||
  process.env.TRACE_HOME ||
  path.join(os.homedir(), '.trace');

// trace-mcp-precompact.sh is the POSIX implementation. On Windows the equivalent
// runs via the .cmd variant; this bash test under Git Bash exposes shell-specific
// quirks unrelated to production behavior.
describe.skipIf(process.platform === 'win32')(
  'trace-mcp-precompact.sh',
  { timeout: 45_000 },
  () => {
    // Use realpath to match what pwd -L returns from within execSync
    const testProjectDir = path.join(
      fs.realpathSync(os.tmpdir()),
      `trace-mcp-hook-test-${Date.now()}`,
    );
    let projectHash: string;
    let snapshotPath: string;

    function getProjectHash(dir: string): string {
      return crypto.createHash('sha256').update(dir).digest('hex').slice(0, 12);
    }

    afterEach(() => {
      // Clean up snapshot file
      if (snapshotPath && fs.existsSync(snapshotPath)) {
        fs.unlinkSync(snapshotPath);
      }
      if (fs.existsSync(testProjectDir)) {
        fs.rmSync(testProjectDir, { recursive: true });
      }
    });

    it('exits silently when no snapshot file exists', () => {
      fs.mkdirSync(testProjectDir, { recursive: true });
      const result = execSync(`bash ${HOOK_SCRIPT}`, {
        cwd: testProjectDir,
        encoding: 'utf-8',
        timeout: 30_000,
      });
      // Should produce no output
      expect(result.trim()).toBe('');
    });

    it('outputs systemMessage when snapshot file exists', () => {
      fs.mkdirSync(testProjectDir, { recursive: true });
      projectHash = getProjectHash(testProjectDir);
      const sessionsDir = path.join(TRACE_MCP_HOME, 'sessions');
      fs.mkdirSync(sessionsDir, { recursive: true });
      snapshotPath = path.join(sessionsDir, `${projectHash}-snapshot.json`);

      const snapshotData = {
        timestamp: Date.now(),
        markdown:
          '## Session Snapshot (trace-mcp)\n**Duration:** 5m | **Files explored:** 10 | **Tool calls:** 25',
        structured: { total_calls: 25, files_explored: 10 },
        estimated_tokens: 50,
      };
      fs.writeFileSync(snapshotPath, JSON.stringify(snapshotData));

      const result = execSync(`bash ${HOOK_SCRIPT}`, {
        cwd: testProjectDir,
        encoding: 'utf-8',
        timeout: 30_000,
      });

      const output = JSON.parse(result.trim());
      expect(output.systemMessage).toContain('Session Snapshot (trace-mcp)');
      expect(output.systemMessage).toContain('Files explored:** 10');
    });

    it('GCs guard-hook state dirs older than 24h and leaves fresh ones', () => {
      fs.mkdirSync(testProjectDir, { recursive: true });

      // Create two stale dirs (older than 24h) and two fresh dirs.
      const tmpBase = fs.realpathSync(os.tmpdir());
      const stale1 = path.join(tmpBase, `trace-mcp-reads-stale-${Date.now()}-a`);
      const stale2 = path.join(tmpBase, `trace-mcp-guard-stale-${Date.now()}-b`);
      const fresh1 = path.join(tmpBase, `trace-mcp-reads-fresh-${Date.now()}-c`);
      const fresh2 = path.join(tmpBase, `trace-mcp-guard-fresh-${Date.now()}-d`);
      for (const d of [stale1, stale2, fresh1, fresh2]) fs.mkdirSync(d, { recursive: true });

      // Backdate stale dirs to 48h ago.
      const oldTime = new Date(Date.now() - 48 * 3600 * 1000);
      fs.utimesSync(stale1, oldTime, oldTime);
      fs.utimesSync(stale2, oldTime, oldTime);

      try {
        execSync(`bash ${HOOK_SCRIPT}`, {
          cwd: testProjectDir,
          encoding: 'utf-8',
          timeout: 30_000,
        });

        expect(fs.existsSync(stale1)).toBe(false);
        expect(fs.existsSync(stale2)).toBe(false);
        expect(fs.existsSync(fresh1)).toBe(true);
        expect(fs.existsSync(fresh2)).toBe(true);
      } finally {
        for (const d of [stale1, stale2, fresh1, fresh2]) {
          if (fs.existsSync(d)) fs.rmSync(d, { recursive: true, force: true });
        }
      }
    });

    it('skips stale snapshot files (older than 10 minutes)', () => {
      fs.mkdirSync(testProjectDir, { recursive: true });
      projectHash = getProjectHash(testProjectDir);
      const sessionsDir = path.join(TRACE_MCP_HOME, 'sessions');
      fs.mkdirSync(sessionsDir, { recursive: true });
      snapshotPath = path.join(sessionsDir, `${projectHash}-snapshot.json`);

      const snapshotData = {
        timestamp: Date.now() - 700_000, // 11+ minutes ago
        markdown: '## Old snapshot',
        structured: {},
        estimated_tokens: 10,
      };
      fs.writeFileSync(snapshotPath, JSON.stringify(snapshotData));

      // Touch the file to make it old (set mtime to 11 minutes ago)
      const oldTime = new Date(Date.now() - 700_000);
      fs.utimesSync(snapshotPath, oldTime, oldTime);

      const result = execSync(`bash ${HOOK_SCRIPT}`, {
        cwd: testProjectDir,
        encoding: 'utf-8',
        timeout: 30_000,
      });

      // Should produce no output (stale file)
      expect(result.trim()).toBe('');
    });

    it('caps an oversized snapshot at the PreCompact context budget', () => {
      fs.mkdirSync(testProjectDir, { recursive: true });
      projectHash = getProjectHash(testProjectDir);
      const sessionsDir = path.join(TRACE_MCP_HOME, 'sessions');
      fs.mkdirSync(sessionsDir, { recursive: true });
      snapshotPath = path.join(sessionsDir, `${projectHash}-snapshot.json`);

      fs.writeFileSync(
        snapshotPath,
        JSON.stringify({ markdown: `## Snapshot\n${'x'.repeat(20_000)}` }),
      );

      const result = execSync(`bash ${HOOK_SCRIPT}`, {
        cwd: testProjectDir,
        encoding: 'utf-8',
        timeout: 30_000,
      });

      const output = JSON.parse(result.trim());
      expect(output.systemMessage.length).toBeLessThanOrEqual(9000);
      expect(output.systemMessage.endsWith('...')).toBe(true);
    });

    it('honours TRACE_MCP_HOME when TRACE_MCP_DATA_DIR is unset (state-home precedence)', () => {
      fs.mkdirSync(testProjectDir, { recursive: true });
      const overrideHome = path.join(
        fs.realpathSync(os.tmpdir()),
        `trace-mcp-home-override-${Date.now()}`,
      );
      const sessionsDir = path.join(overrideHome, 'sessions');
      fs.mkdirSync(sessionsDir, { recursive: true });
      projectHash = getProjectHash(testProjectDir);
      snapshotPath = path.join(sessionsDir, `${projectHash}-snapshot.json`);
      fs.writeFileSync(snapshotPath, JSON.stringify({ markdown: '## Override snapshot' }));

      try {
        const result = execSync(`bash ${HOOK_SCRIPT}`, {
          cwd: testProjectDir,
          env: {
            ...process.env,
            TRACE_MCP_DATA_DIR: '',
            TRACE_MCP_HOME: overrideHome,
            TRACE_HOME: '',
          },
          encoding: 'utf-8',
          timeout: 30_000,
        });
        expect(JSON.parse(result.trim()).systemMessage).toBe('## Override snapshot');
      } finally {
        fs.rmSync(overrideHome, { recursive: true, force: true });
      }
    });
  },
);
