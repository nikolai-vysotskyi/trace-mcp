import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { buildCheckEnv, compactFailure, runCheck } from '../../src/tools/verification/checks.js';
import { packFilePath, verifyLogPath, writePack } from '../../src/tools/verification/pack-store.js';
import { verifyPatch } from '../../src/tools/verification/verify-patch.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

const dirs: string[] = [];
const packIds: string[] = [];
const SAVED_ENV = new Map<string, string | undefined>();
const EDIT_PATCH = {
  edits: [{ file: 'app.js', old: 'const answer = 1;', new: 'const answer = 2;' }],
};

function tmp(): string {
  const dir = createTmpDir('trace-verify-secrets-');
  dirs.push(dir);
  return dir;
}

function setEnv(name: string, value: string): void {
  if (!SAVED_ENV.has(name)) SAVED_ENV.set(name, process.env[name]);
  process.env[name] = value;
}

function writeFile(root: string, rel: string, content: string): void {
  const abs = path.join(root, rel);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, content, 'utf8');
}

function writePackFor(root: string, command: string | string[], id: string): string {
  packIds.push(id);
  writePack(id, {
    packId: id,
    task: 'test task',
    mode: 'edit',
    root,
    base: null,
    files: [{ path: 'app.js', status: 'existing', content: 'const answer = 1;\n' }],
    checks: [{ name: 'probe', command, timeoutMs: 30000 }],
    maxAttempts: 3,
    attempts: 0,
    failedAttempts: 0,
  });
  return id;
}

afterEach(() => {
  for (const [name, value] of SAVED_ENV) {
    if (value === undefined) delete process.env[name];
    else process.env[name] = value;
  }
  SAVED_ENV.clear();
  for (const id of packIds.splice(0)) {
    fs.rmSync(packFilePath(id), { force: true });
    fs.rmSync(path.dirname(verifyLogPath(id, 1)), { recursive: true, force: true });
  }
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

describe('check environment hygiene', () => {
  it('drops secret-looking env names and keeps platform/locale variables', () => {
    const env = buildCheckEnv(
      { OPENAI_API_KEY: 'explicit-extra', EXTRA_FLAG: '1' },
      {
        PATH: '/usr/bin',
        HOME: '/home/tester',
        LANG: 'en_US.UTF-8',
        OPENAI_API_KEY: 'from-parent',
        GITHUB_TOKEN: 'from-parent',
        DB_PASSWORD: 'from-parent',
        GOOGLE_CREDENTIALS: 'from-parent',
        SAFE_VALUE: 'kept',
      },
    );
    expect(env).toEqual({
      PATH: '/usr/bin',
      HOME: '/home/tester',
      LANG: 'en_US.UTF-8',
      SAFE_VALUE: 'kept',
      OPENAI_API_KEY: 'explicit-extra',
      EXTRA_FLAG: '1',
    });
  });

  it('runCheck withholds parent secrets but honours explicit check env', async () => {
    setEnv('TRACE_SAFE_TEST_VAR', 'safe-value');
    setEnv('TRACE_TEST_API_KEY', 'parent-api-secret');
    setEnv('TRACE_TEST_PASSWORD', 'parent-password-secret');
    const dir = tmp();
    const inspect = [
      process.execPath,
      '-e',
      "process.stdout.write(String(process.env.TRACE_SAFE_TEST_VAR) + '|' + String(process.env.TRACE_TEST_API_KEY) + '|' + String(process.env.TRACE_TEST_PASSWORD))",
    ];
    const hidden = await runCheck({ name: 'hidden', command: inspect, timeoutMs: 30000 }, dir);
    expect(hidden.ok).toBe(true);
    expect(hidden.stdout).toBe('safe-value|undefined|undefined');
    expect(hidden.stdout).not.toContain('parent-api-secret');
    expect(hidden.stdout).not.toContain('parent-password-secret');

    const explicit = await runCheck(
      {
        name: 'explicit',
        command: inspect,
        timeoutMs: 30000,
        env: { TRACE_TEST_API_KEY: 'explicit-allowed' },
      },
      dir,
    );
    expect(explicit.ok).toBe(true);
    expect(explicit.stdout).toBe('safe-value|explicit-allowed|undefined');
  });
});

describe('verification output redaction', () => {
  const SECRET_KEY = 'sk-ant-1234567890abcdefghijkl';

  it('compactFailure masks secret-like matches', () => {
    const failure = compactFailure({
      timedOut: false,
      timeoutMs: 1000,
      stdout: '',
      stderr: `Error: request failed with key ${SECRET_KEY}\n`,
    });
    expect(failure).toContain('<redacted:anthropic-key>');
    expect(failure).not.toContain(SECRET_KEY);
  });

  it('verify_patch masks secrets in result failures and persisted logs', async () => {
    const root = tmp();
    writeFile(root, 'app.js', 'const answer = 1;\n');
    const packId = writePackFor(
      root,
      [process.execPath, '-e', `console.error('Error: key ${SECRET_KEY}'); process.exit(1)`],
      'secret-log-test',
    );

    const result = await verifyPatch(
      { packId, patch: EDIT_PATCH, applyOnPass: false },
      { projectRoot: root, config: { verify: {} } },
    );
    expect(result.ok).toBe(false);
    expect(result.checks?.[0]?.failure).toContain('<redacted:anthropic-key>');
    expect(JSON.stringify(result)).not.toContain(SECRET_KEY);

    const log = fs.readFileSync(verifyLogPath(packId, 1), 'utf8');
    expect(log).toContain('<redacted:anthropic-key>');
    expect(log).not.toContain(SECRET_KEY);
  });

  it('verify_patch checks do not see parent secret env values', async () => {
    setEnv('TRACE_TEST_API_KEY', 'env-secret-sentinel');
    const root = tmp();
    writeFile(root, 'app.js', 'const answer = 1;\n');
    const packId = writePackFor(
      root,
      [
        process.execPath,
        '-e',
        'process.stdout.write(String(process.env.TRACE_TEST_API_KEY)); process.exit(1)',
      ],
      'secret-env-test',
    );

    const result = await verifyPatch(
      { packId, patch: EDIT_PATCH, applyOnPass: false },
      { projectRoot: root, config: { verify: {} } },
    );
    expect(result.ok).toBe(false);
    expect(JSON.stringify(result)).not.toContain('env-secret-sentinel');
    const log = fs.readFileSync(verifyLogPath(packId, 1), 'utf8');
    expect(log).not.toContain('env-secret-sentinel');
  });
});
