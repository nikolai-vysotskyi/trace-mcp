import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { isEphemeralInstallPath } from '../../src/global.js';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(__dirname, '..', '..');
const SCRIPT_PATH = path.join(REPO_ROOT, 'scripts', 'postinstall-control-plane.mjs');
const ATTRIBUTION_PATH = path.join(REPO_ROOT, 'scripts', 'daemon-attribution.mjs');

const STRIP_INHERITED = [
  'TRACE_MCP_NO_POSTINSTALL',
  'TRACE_MCP_NO_AUTO_UPDATE',
  'TRACE_MCP_NO_PREFLIGHT',
  'TRACE_MCP_MANAGED_BY',
  'TRACE_MCP_NO_RUST',
  'TRACE_MCP_ENGINE',
  'TRACE_ENGINE',
] as const;

function buildEnv(env: Record<string, string | undefined>): NodeJS.ProcessEnv {
  const merged: NodeJS.ProcessEnv = { ...process.env };
  for (const key of STRIP_INHERITED) delete merged[key];
  for (const [key, value] of Object.entries(env)) {
    if (value === undefined) delete merged[key];
    else merged[key] = value;
  }
  return merged;
}

function mkStableTmp(prefix: string): string {
  const base = os.tmpdir();
  const stepped = /[/\\]multica-task-\d+[/\\]?$/i.test(base) ? path.dirname(base) : base;
  for (const dir of [stepped, os.homedir()]) {
    try {
      const staged = fs.mkdtempSync(path.join(dir, prefix));
      if (!isEphemeralInstallPath(staged)) return staged;
      fs.rmSync(staged, { recursive: true, force: true });
    } catch {
      /* try the next candidate */
    }
  }
  throw new Error('mkStableTmp: no non-ephemeral staging dir found');
}

function targetLabel(): string | null {
  const arch = process.arch === 'arm64' ? 'arm64' : process.arch === 'x64' ? 'x64' : null;
  if (!arch) return null;
  if (process.platform === 'darwin') return `darwin-${arch}`;
  if (process.platform === 'win32') return arch === 'x64' ? 'win32-x64' : null;
  if (process.platform !== 'linux') return null;
  const report =
    typeof process.report?.getReport === 'function' ? process.report.getReport() : null;
  const libc =
    report?.header?.glibcVersionRuntime || !fs.existsSync('/etc/alpine-release') ? 'gnu' : 'musl';
  return `linux-${arch}-${libc}`;
}

const LABEL = targetLabel();

describe.skipIf(!LABEL)('postinstall Rust engine selection', () => {
  let root: string;
  let home: string;
  let fakePkg: string;
  let optionalDir: string;

  beforeEach(() => {
    root = mkStableTmp('trace-mcp-rust-engine-');
    home = path.join(root, 'home');
    // npm layout: <node_modules>/trace-mcp + sibling <node_modules>/@trace-mcp/cli-<label>.
    fakePkg = path.join(root, 'node_modules', 'trace-mcp');
    optionalDir = path.join(root, 'node_modules', '@trace-mcp', `cli-${LABEL}`);
    fs.mkdirSync(path.join(fakePkg, 'scripts'), { recursive: true });
    fs.mkdirSync(path.join(fakePkg, 'hooks'), { recursive: true });
    fs.mkdirSync(path.join(fakePkg, 'dist'), { recursive: true });
    fs.mkdirSync(home, { recursive: true });
    fs.copyFileSync(SCRIPT_PATH, path.join(fakePkg, 'scripts', 'postinstall-control-plane.mjs'));
    fs.copyFileSync(ATTRIBUTION_PATH, path.join(fakePkg, 'scripts', 'daemon-attribution.mjs'));
    for (const name of [
      'trace-mcp-launcher.sh',
      'trace-mcp-launcher.cmd',
      'trace-mcp-launcher.ps1',
    ]) {
      const src = path.join(REPO_ROOT, 'hooks', name);
      if (fs.existsSync(src)) fs.copyFileSync(src, path.join(fakePkg, 'hooks', name));
    }
    fs.writeFileSync(path.join(fakePkg, 'dist', 'cli.js'), '// fake\n');
    fs.writeFileSync(
      path.join(fakePkg, 'package.json'),
      JSON.stringify({ name: 'trace-mcp', version: '9.9.9-test' }),
    );
  });

  afterEach(() => {
    fs.rmSync(root, { recursive: true, force: true });
  });

  function installRustBinary(dir: string, mode = 0o755): string {
    const binDir = path.join(dir, 'bin');
    fs.mkdirSync(binDir, { recursive: true });
    const binName = process.platform === 'win32' ? 'trace-mcp.exe' : 'trace-mcp';
    const binPath = path.join(binDir, binName);
    fs.writeFileSync(binPath, 'rust-binary');
    if (process.platform !== 'win32') fs.chmodSync(binPath, mode);
    fs.writeFileSync(
      path.join(dir, 'package.json'),
      JSON.stringify({ name: `@trace-mcp/cli-${LABEL}`, version: '9.9.9-test' }),
    );
    return binPath;
  }

  function run(
    pkg: string = fakePkg,
    env: Record<string, string | undefined> = {},
  ): { envPath: string; raw: string; log: string } {
    execFileSync(process.execPath, [path.join(pkg, 'scripts', 'postinstall-control-plane.mjs')], {
      env: buildEnv({
        HOME: home,
        USERPROFILE: home,
        TRACE_MCP_DATA_DIR: home,
        CI: 'true',
        ...env,
      }),
      stdio: ['ignore', 'pipe', 'pipe'],
      encoding: 'utf-8',
    });
    const envPath = path.join(home, 'launcher.env');
    return {
      envPath,
      raw: fs.existsSync(envPath) ? fs.readFileSync(envPath, 'utf-8') : '',
      log: fs.existsSync(path.join(home, 'postinstall.log'))
        ? fs.readFileSync(path.join(home, 'postinstall.log'), 'utf-8')
        : '',
    };
  }

  it('defaults to auto and selects a usable optional Rust binary', () => {
    const binPath = installRustBinary(optionalDir);
    const { raw, log } = run();
    expect(raw).toMatch(/^TRACE_MCP_ENGINE="auto"$/m);
    expect(raw).toContain(`TRACE_MCP_RUST_CLI="${fs.realpathSync(binPath).replaceAll('\\', '/')}"`);
    expect(raw).toMatch(/^TRACE_MCP_RUST_VERSION="9\.9\.9-test"$/m);
    expect(log).toMatch(/engine: auto selected/);
  });

  it('falls back to the legacy TS shape when the Rust binary is missing', () => {
    const { raw, log } = run();
    expect(raw).toMatch(/^TRACE_MCP_NODE="/m);
    expect(raw).toMatch(/^TRACE_MCP_CLI=".*\/dist\/cli\.js"$/m);
    expect(raw).not.toContain('TRACE_MCP_ENGINE');
    expect(raw).not.toContain('TRACE_MCP_RUST_CLI');
    expect(log).toMatch(/no usable Rust binary — falling back to ts/);
  });

  it.skipIf(process.platform === 'win32')(
    'does not auto-select a non-executable optional binary',
    () => {
      installRustBinary(optionalDir, 0o644);
      const { raw } = run();
      expect(raw).not.toContain('TRACE_MCP_ENGINE');
      expect(raw).not.toContain('TRACE_MCP_RUST_CLI');
    },
  );

  it.skipIf(process.platform === 'win32')(
    'requires the executable bit when auto is persisted across reinstalls',
    () => {
      installRustBinary(optionalDir, 0o644);
      fs.writeFileSync(path.join(home, 'launcher.env'), 'TRACE_MCP_ENGINE="auto"\n');
      const { raw, log } = run();
      expect(raw).not.toContain('TRACE_MCP_ENGINE');
      expect(raw).not.toContain('TRACE_MCP_RUST_CLI');
      expect(log).toMatch(/no usable Rust binary — falling back to ts/);
    },
  );

  it.skipIf(process.platform === 'win32')(
    'preserves persisted ts and restores the shell shim over a native launcher',
    () => {
      installRustBinary(optionalDir);
      const binDir = path.join(home, 'bin');
      fs.mkdirSync(binDir, { recursive: true });
      const nativeBytes = Buffer.from('native-launcher-payload');
      const shimPath = path.join(binDir, 'trace');
      fs.writeFileSync(shimPath, nativeBytes);
      fs.writeFileSync(
        path.join(binDir, '.trace-mcp-launcher.json'),
        JSON.stringify({
          schema: 1,
          kind: 'trace-mcp-launcher',
          version: '0.7.0',
          target: LABEL,
          sha256: createHash('sha256').update(nativeBytes).digest('hex'),
          installedAt: '2026-12-22T00:00:00Z',
        }),
      );
      fs.writeFileSync(path.join(home, 'launcher.env'), 'TRACE_MCP_ENGINE="ts"\n');
      const { raw } = run();
      expect(raw).toMatch(/^TRACE_MCP_ENGINE="ts"$/m);
      expect(fs.readFileSync(shimPath, 'utf-8')).toContain('trace-mcp-launcher v');
    },
  );

  it('locates a Rust binary staged inside the package payload layout', () => {
    const payloadPkg = path.join(root, 'payload');
    fs.mkdirSync(path.join(payloadPkg, 'scripts'), { recursive: true });
    fs.mkdirSync(path.join(payloadPkg, 'hooks'), { recursive: true });
    fs.mkdirSync(path.join(payloadPkg, 'dist'), { recursive: true });
    fs.copyFileSync(SCRIPT_PATH, path.join(payloadPkg, 'scripts', 'postinstall-control-plane.mjs'));
    fs.copyFileSync(ATTRIBUTION_PATH, path.join(payloadPkg, 'scripts', 'daemon-attribution.mjs'));
    for (const name of [
      'trace-mcp-launcher.sh',
      'trace-mcp-launcher.cmd',
      'trace-mcp-launcher.ps1',
    ]) {
      const src = path.join(REPO_ROOT, 'hooks', name);
      if (fs.existsSync(src)) fs.copyFileSync(src, path.join(payloadPkg, 'hooks', name));
    }
    fs.writeFileSync(path.join(payloadPkg, 'dist', 'cli.js'), '// fake\n');
    fs.writeFileSync(
      path.join(payloadPkg, 'package.json'),
      JSON.stringify({ name: 'trace-mcp', version: '9.9.9-test' }),
    );
    const nested = path.join(payloadPkg, 'node_modules', '@trace-mcp', `cli-${LABEL}`);
    const binPath = installRustBinary(nested);

    const { raw } = run(payloadPkg);
    expect(raw).toMatch(/^TRACE_MCP_ENGINE="auto"$/m);
    expect(raw).toContain(`TRACE_MCP_RUST_CLI="${fs.realpathSync(binPath).replaceAll('\\', '/')}"`);
  });

  it.skipIf(process.platform === 'win32')(
    'follows a symlinked package-layout binary in a deduped payload',
    () => {
      const realDir = path.join(fakePkg, 'bin');
      fs.mkdirSync(realDir, { recursive: true });
      const realBin = path.join(realDir, 'trace-mcp');
      fs.writeFileSync(realBin, 'rust-binary');
      fs.chmodSync(realBin, 0o755);
      const binDir = path.join(optionalDir, 'bin');
      fs.mkdirSync(binDir, { recursive: true });
      fs.symlinkSync(path.relative(binDir, realBin), path.join(binDir, 'trace-mcp'), 'file');
      fs.writeFileSync(
        path.join(optionalDir, 'package.json'),
        JSON.stringify({ name: `@trace-mcp/cli-${LABEL}`, version: '9.9.9-test' }),
      );
      const { raw } = run();
      expect(raw).toMatch(/^TRACE_MCP_ENGINE="auto"$/m);
      const expected = path
        .join(fs.realpathSync(optionalDir), 'bin', 'trace-mcp')
        .replaceAll('\\', '/');
      expect(raw).toContain(`TRACE_MCP_RUST_CLI="${expected}"`);
    },
  );

  it('falls back to ts when explicit rust/auto has no binary', () => {
    for (const engine of ['rust', 'auto']) {
      const { raw } = run(fakePkg, { TRACE_MCP_ENGINE: engine });
      expect(raw).not.toContain('TRACE_MCP_ENGINE');
      expect(raw).not.toContain('TRACE_MCP_RUST_CLI');
    }
  });

  it('honors TRACE_MCP_NO_RUST=1 over the auto default', () => {
    installRustBinary(optionalDir);
    const { raw } = run(fakePkg, { TRACE_MCP_NO_RUST: '1' });
    expect(raw).not.toContain('TRACE_MCP_ENGINE');
    expect(raw).not.toContain('TRACE_MCP_RUST_CLI');
  });

  it('clears stale engine keys when rolling back to ts', () => {
    installRustBinary(optionalDir);
    fs.writeFileSync(
      path.join(home, 'launcher.env'),
      `TRACE_MCP_ENGINE="auto"\nTRACE_MCP_RUST_CLI="/old/rust"\nTRACE_MCP_RUST_VERSION="1.0.0"\n`,
    );
    const { raw } = run(fakePkg, { TRACE_MCP_ENGINE: 'ts' });
    expect(raw).toMatch(/^TRACE_MCP_NODE="/m);
    expect(raw).not.toContain('TRACE_MCP_ENGINE');
    expect(raw).not.toContain('TRACE_MCP_RUST_CLI');
  });
});
