import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { loadConfig, TraceMcpConfigSchema, validateConfigUpdate } from '../../src/config.js';
import { GLOBAL_CONFIG_PATH } from '../../src/global.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

describe('verify config section', () => {
  const dirs: string[] = [];
  let savedGlobalConfig: string | null | undefined;

  afterEach(() => {
    for (const d of dirs.splice(0)) removeTmpDir(d);
    if (savedGlobalConfig !== undefined) {
      if (savedGlobalConfig === null) {
        fs.rmSync(GLOBAL_CONFIG_PATH, { force: true });
      } else {
        fs.mkdirSync(path.dirname(GLOBAL_CONFIG_PATH), { recursive: true });
        fs.writeFileSync(GLOBAL_CONFIG_PATH, savedGlobalConfig, 'utf8');
      }
      savedGlobalConfig = undefined;
    }
  });

  it('applies defaults when verify is omitted', () => {
    const parsed = TraceMcpConfigSchema.parse({});
    expect(parsed.verify).toEqual({
      enabled: true,
      max_attempts: 3,
      run_detected: true,
      timeout_ms: 60_000,
      checks: [],
      protected_paths: [],
    });
  });

  it('accepts verify.protected_paths globs and rejects empty entries', () => {
    const parsed = TraceMcpConfigSchema.parse({
      verify: { protected_paths: ['tools/', '**/*.fixture.ts'] },
    });
    expect(parsed.verify?.protected_paths).toEqual(['tools/', '**/*.fixture.ts']);
    expect(TraceMcpConfigSchema.safeParse({ verify: { protected_paths: [''] } }).success).toBe(
      false,
    );
  });

  it('accepts boundary values and checks entries', () => {
    const parsed = TraceMcpConfigSchema.parse({
      verify: {
        max_attempts: 10,
        timeout_ms: 600_000,
        checks: [{ name: 'tests', command: 'npm test', timeout_ms: 120_000 }],
      },
    });
    expect(parsed.verify?.max_attempts).toBe(10);
    expect(parsed.verify?.timeout_ms).toBe(600_000);
    expect(parsed.verify?.checks[0]).toEqual({
      name: 'tests',
      command: 'npm test',
      timeout_ms: 120_000,
    });

    const minimums = TraceMcpConfigSchema.parse({
      verify: { max_attempts: 1, timeout_ms: 1000 },
    });
    expect(minimums.verify?.max_attempts).toBe(1);
    expect(minimums.verify?.timeout_ms).toBe(1000);
  });

  it('rejects out-of-range attempts/timeouts and empty check fields', () => {
    const cases: unknown[] = [
      { verify: { max_attempts: 0 } },
      { verify: { max_attempts: 11 } },
      { verify: { max_attempts: 2.5 } },
      { verify: { timeout_ms: 999 } },
      { verify: { timeout_ms: 600_001 } },
      { verify: { checks: [{ name: '', command: 'echo hi' }] } },
      { verify: { checks: [{ name: 'x', command: '' }] } },
      { verify: { checks: [{ name: 'x', command: 'echo hi', timeout_ms: 10 }] } },
      { verify: { checks: [{ name: 'x' }] } },
      { verify: { enabled: 'yes' } },
    ];
    for (const c of cases) {
      expect(TraceMcpConfigSchema.safeParse(c).success, JSON.stringify(c)).toBe(false);
    }
  });

  it('validateConfigUpdate accepts valid verify and reports invalid fields', () => {
    expect(
      validateConfigUpdate({
        verify: {
          enabled: true,
          max_attempts: 3,
          run_detected: true,
          timeout_ms: 60_000,
          checks: [{ name: 'tests', command: 'npm test' }],
        },
      }),
    ).toEqual([]);
    const errors = validateConfigUpdate({ verify: { max_attempts: 0 } });
    expect(errors.length).toBeGreaterThan(0);
    expect(errors.join(' ')).toContain('max_attempts');
  });

  it('supports per-project overrides via global projects[<root>] and local .trace-mcp.json', async () => {
    const dir = createTmpDir('trace-verify-config-');
    dirs.push(dir);
    savedGlobalConfig = fs.existsSync(GLOBAL_CONFIG_PATH)
      ? fs.readFileSync(GLOBAL_CONFIG_PATH, 'utf8')
      : null;
    fs.mkdirSync(path.dirname(GLOBAL_CONFIG_PATH), { recursive: true });
    fs.writeFileSync(
      GLOBAL_CONFIG_PATH,
      JSON.stringify({
        verify: { max_attempts: 5, timeout_ms: 30_000 },
        projects: {
          [dir]: { verify: { max_attempts: 2, run_detected: false } },
        },
      }),
      'utf8',
    );

    const merged = (await loadConfig(dir))._unsafeUnwrap();
    expect(merged.verify?.max_attempts).toBe(2);
    expect(merged.verify?.run_detected).toBe(false);
    // Schema defaults fill the rest of the section even on a partial override.
    expect(merged.verify?.enabled).toBe(true);
    expect(merged.verify?.timeout_ms).toBe(60_000);

    // Local project config (cosmiconfig) overrides global for the section.
    fs.writeFileSync(
      path.join(dir, '.trace-mcp.json'),
      JSON.stringify({
        verify: {
          timeout_ms: 5000,
          checks: [{ name: 'tests', command: 'npm test', timeout_ms: 9000 }],
        },
      }),
      'utf8',
    );
    const local = (await loadConfig(dir))._unsafeUnwrap();
    expect(local.verify?.timeout_ms).toBe(5000);
    expect(local.verify?.checks).toEqual([
      { name: 'tests', command: 'npm test', timeout_ms: 9000 },
    ]);
    expect(local.verify?.max_attempts).toBe(3);
  });
});
