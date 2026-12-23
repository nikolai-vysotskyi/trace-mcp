/**
 * Native `trace-mcp-launcher` installation through `trace-mcp init` /
 * `setupLauncher()`: binary copy + ownership sidecar, clean upgrade from the
 * v0.6.16 shell shim, foreign-file refusal, shim fallback when the payload
 * has no native binary, and engine-key preservation in launcher.env.
 */

import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  checkLauncherFile,
  findNativeLauncherSource,
  getLauncherPath,
  getLauncherSidecarPath,
  installLauncher,
  isOwnedShim,
  readInstalledLauncherVersion,
  readLauncherConfig,
  readLauncherOwnership,
  setupLauncher,
  writeLauncherConfig,
} from '../../src/init/launcher.js';
import { LAUNCHER_VERSION, NATIVE_LAUNCHER_VERSION } from '../../src/init/types.js';

const IS_WIN = process.platform === 'win32';
const BINARY_NAME = IS_WIN ? 'trace-mcp-launcher.exe' : 'trace-mcp-launcher';
const FAKE_BINARY = Buffer.from('\x7fELF fake native trace-mcp-launcher payload\n');

function sha256(bytes: Buffer): string {
  return createHash('sha256').update(bytes).digest('hex');
}

function optionalPackageLabel(): string | null {
  const arch = process.arch === 'arm64' ? 'arm64' : process.arch === 'x64' ? 'x64' : null;
  if (!arch) return null;
  if (process.platform === 'darwin') return `darwin-${arch}`;
  if (process.platform === 'win32') return arch === 'x64' ? 'win32-x64' : null;
  if (process.platform !== 'linux') return null;
  return `linux-${arch}-gnu`;
}

describe('native trace-mcp-launcher install', () => {
  let tmp: string;
  let home: string;
  let source: string;
  const prevHome = process.env.TRACE_MCP_HOME;
  const prevLauncher = process.env.TRACE_MCP_LAUNCHER_BIN;

  beforeEach(() => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-native-launcher-'));
    home = path.join(tmp, 'home');
    fs.mkdirSync(home, { recursive: true });
    fs.mkdirSync(path.join(tmp, 'pkg', 'bin'), { recursive: true });
    source = path.join(tmp, 'pkg', 'bin', BINARY_NAME);
    fs.writeFileSync(source, FAKE_BINARY);
    if (!IS_WIN) fs.chmodSync(source, 0o755);
    process.env.TRACE_MCP_HOME = home;
    delete process.env.TRACE_MCP_LAUNCHER_BIN;
  });

  afterEach(() => {
    if (prevHome === undefined) delete process.env.TRACE_MCP_HOME;
    else process.env.TRACE_MCP_HOME = prevHome;
    if (prevLauncher === undefined) delete process.env.TRACE_MCP_LAUNCHER_BIN;
    else process.env.TRACE_MCP_LAUNCHER_BIN = prevLauncher;
    fs.rmSync(tmp, { recursive: true, force: true });
  });

  it('installs the native binary, records the ownership sidecar, and reports native health', () => {
    process.env.TRACE_MCP_LAUNCHER_BIN = source;
    const step = installLauncher({});
    expect(step.action).toBe('created');
    expect(step.detail).toBe(`Installed native launcher v${NATIVE_LAUNCHER_VERSION}`);

    const dest = getLauncherPath();
    if (!IS_WIN) {
      expect(fs.readFileSync(dest)).toEqual(FAKE_BINARY);
      expect(fs.statSync(dest).mode & 0o777).toBe(0o755);
    } else {
      expect(fs.readFileSync(path.join(home, 'bin', 'trace-mcp-launcher.exe'))).toEqual(
        FAKE_BINARY,
      );
      expect(fs.readFileSync(dest, 'utf-8')).toContain(
        `trace-mcp-launcher v${NATIVE_LAUNCHER_VERSION}`,
      );
    }

    const sidecar = readLauncherOwnership();
    expect(sidecar).not.toBeNull();
    expect(sidecar).toMatchObject({
      schema: 1,
      kind: 'trace-mcp-launcher',
      version: NATIVE_LAUNCHER_VERSION,
      sha256: sha256(FAKE_BINARY),
    });
    expect(sidecar!.target).toMatch(/^(darwin|linux|win32)-/);
    expect(sidecar!.installedAt).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z$/);
    if (!IS_WIN) {
      expect(fs.statSync(getLauncherSidecarPath()).mode & 0o777).toBe(0o600);
    }

    expect(readInstalledLauncherVersion()).toBe(NATIVE_LAUNCHER_VERSION);
    expect(isOwnedShim(dest)).toBe(true);
    expect(checkLauncherFile(dest).status).toBe('ok');
    expect(installLauncher({}).action).toBe('already_configured');
  });

  it.skipIf(IS_WIN)('upgrades over the v0.6.16 shell shim without a foreign-file refusal', () => {
    const shimStep = installLauncher({});
    expect(shimStep.action).toBe('created');
    expect(readInstalledLauncherVersion()).toBe(LAUNCHER_VERSION);
    const dest = getLauncherPath();
    expect(fs.readFileSync(dest, 'utf-8')).toContain(`trace-mcp-launcher v${LAUNCHER_VERSION}`);

    process.env.TRACE_MCP_LAUNCHER_BIN = source;
    const upgraded = installLauncher({});
    expect(upgraded.action).toBe('updated');
    expect(upgraded.detail).toBe(
      `Upgraded launcher v${LAUNCHER_VERSION} → v${NATIVE_LAUNCHER_VERSION} (native)`,
    );
    expect(fs.readFileSync(dest)).toEqual(FAKE_BINARY);
    expect(readInstalledLauncherVersion()).toBe(NATIVE_LAUNCHER_VERSION);
    expect(readLauncherOwnership()?.version).toBe(NATIVE_LAUNCHER_VERSION);
  });

  it.runIf(IS_WIN)(
    'does not let foreign files borrow the canonical exe sidecar hash, and accepts the canonical delegator',
    () => {
      const dest = getLauncherPath();
      const binDir = path.dirname(dest);
      fs.mkdirSync(binDir, { recursive: true });
      const exe = path.join(binDir, 'trace-mcp-launcher.exe');
      fs.writeFileSync(exe, FAKE_BINARY);
      fs.writeFileSync(
        getLauncherSidecarPath(),
        JSON.stringify({
          schema: 1,
          kind: 'trace-mcp-launcher',
          version: NATIVE_LAUNCHER_VERSION,
          target: 'win32-x64',
          sha256: sha256(FAKE_BINARY),
          installedAt: '2026-12-23T00:00:00Z',
        }),
      );

      const foreignBody = '@echo off\r\necho user wrapper\r\n';
      fs.writeFileSync(dest, foreignBody);
      expect(isOwnedShim(dest)).toBe(false);
      expect(checkLauncherFile(dest).status).toBe('foreign');
      process.env.TRACE_MCP_LAUNCHER_BIN = source;
      const refused = installLauncher({});
      expect(refused.action).toBe('skipped');
      expect(fs.readFileSync(dest, 'utf-8')).toBe(foreignBody);

      // A foreign file elsewhere in the same directory is not native-owned.
      const foreignOther = path.join(binDir, 'user-wrapper.cmd');
      fs.writeFileSync(foreignOther, foreignBody);
      expect(isOwnedShim(foreignOther)).toBe(false);
      expect(checkLauncherFile(foreignOther).status).toBe('foreign');

      // Our canonical delegating `trace.cmd` beside the matching exe is.
      fs.writeFileSync(
        dest,
        `@echo off\r\nREM trace-mcp-launcher v${NATIVE_LAUNCHER_VERSION} compatibility shim\r\n"${exe}" %*\r\n`,
      );
      expect(isOwnedShim(dest)).toBe(true);
    },
  );

  it.skipIf(IS_WIN)('refuses to replace a foreign file at the canonical path', () => {
    const dest = getLauncherPath();
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    const wrapper = '#!/bin/sh\necho my wrapper "$@"\n';
    fs.writeFileSync(dest, wrapper, { mode: 0o755 });

    process.env.TRACE_MCP_LAUNCHER_BIN = source;
    const step = installLauncher({});
    expect(step.action).toBe('skipped');
    expect(step.detail).toContain('Refusing to replace unowned launcher');
    expect(fs.readFileSync(dest, 'utf-8')).toBe(wrapper);
    expect(readLauncherOwnership()).toBeNull();
  });

  it('dry-run reports the native install and writes nothing', () => {
    process.env.TRACE_MCP_LAUNCHER_BIN = source;
    const step = installLauncher({ dryRun: true });
    expect(step.action).toBe('created');
    expect(step.detail).toBe(`Would install native launcher v${NATIVE_LAUNCHER_VERSION}`);
    expect(fs.existsSync(getLauncherPath())).toBe(false);
    expect(fs.existsSync(getLauncherSidecarPath())).toBe(false);
  });

  it('falls back to the shell shim when no native binary ships', () => {
    const step = installLauncher({});
    expect(step.action).toBe('created');
    expect(step.detail).toBe(`Installed launcher v${LAUNCHER_VERSION}`);
    expect(readInstalledLauncherVersion()).toBe(LAUNCHER_VERSION);
    expect(readLauncherOwnership()).toBeNull();
    if (!IS_WIN) {
      expect(fs.readFileSync(getLauncherPath(), 'utf-8')).toContain(
        `trace-mcp-launcher v${LAUNCHER_VERSION}`,
      );
    }
  });

  it('discovers the native binary in the bundled payload layout', () => {
    const payload = path.join(tmp, 'payload');
    const payloadBin = path.join(payload, 'bin');
    fs.mkdirSync(payloadBin, { recursive: true });
    fs.mkdirSync(path.join(payload, 'dist'), { recursive: true });
    fs.writeFileSync(path.join(payload, 'dist', 'cli.js'), '// fake\n');
    fs.writeFileSync(path.join(payloadBin, BINARY_NAME), FAKE_BINARY);
    if (!IS_WIN) fs.chmodSync(path.join(payloadBin, BINARY_NAME), 0o755);
    writeLauncherConfig({
      node: '/usr/bin/node',
      cli: path.join(payload, 'dist', 'cli.js'),
      version: '3.48.1',
    });

    expect(findNativeLauncherSource()).toBe(path.join(payloadBin, BINARY_NAME));
  });

  it.skipIf(!optionalPackageLabel())(
    'discovers the native binary in the sibling optional package',
    () => {
      const label = optionalPackageLabel()!;
      const nm = path.join(tmp, 'node_modules');
      const core = path.join(nm, 'trace-mcp');
      const optional = path.join(nm, '@trace-mcp', `cli-${label}`, 'bin');
      fs.mkdirSync(path.join(core, 'dist'), { recursive: true });
      fs.mkdirSync(optional, { recursive: true });
      fs.writeFileSync(path.join(core, 'dist', 'cli.js'), '// fake\n');
      fs.writeFileSync(path.join(optional, BINARY_NAME), FAKE_BINARY);
      if (!IS_WIN) fs.chmodSync(path.join(optional, BINARY_NAME), 0o755);
      writeLauncherConfig({
        node: '/usr/bin/node',
        cli: path.join(core, 'dist', 'cli.js'),
        version: '3.48.1',
      });

      expect(findNativeLauncherSource()).toBe(path.join(optional, BINARY_NAME));
    },
  );

  it.skipIf(IS_WIN)(
    'setupLauncher installs native and preserves engine/rust keys and records the launcher version',
    () => {
      writeLauncherConfig({
        node: '/usr/bin/node',
        cli: '/opt/trace-mcp/dist/cli.js',
        version: '3.48.1',
        engine: 'auto',
        rustCli: '/opt/rust/trace-mcp',
        rustVersion: '3.48.1',
      });
      process.env.TRACE_MCP_LAUNCHER_BIN = source;
      const steps = setupLauncher({ pkgVersion: '3.49.0' });
      expect(steps[0].action).toBe('created');
      expect(steps[0].detail).toBe(`Installed native launcher v${NATIVE_LAUNCHER_VERSION}`);
      const cfg = readLauncherConfig();
      expect(cfg.version).toBe('3.49.0');
      expect(cfg.engine).toBe('auto');
      expect(cfg.rustCli).toBe('/opt/rust/trace-mcp');
      expect(cfg.rustVersion).toBe('3.48.1');
      expect(cfg.launcherVersion).toBe(NATIVE_LAUNCHER_VERSION);
      // Second run is idempotent: native already current, config unchanged.
      const again = setupLauncher({ pkgVersion: '3.49.0' });
      expect(again[0].action).toBe('already_configured');
      expect(again[1].action).toBe('already_configured');
    },
  );

  it('reads both TRACE_MCP_* and short TRACE_* engine keys, preferring TRACE_MCP_*', () => {
    const cfgPath = path.join(home, 'launcher.env');
    fs.mkdirSync(home, { recursive: true });
    fs.writeFileSync(
      cfgPath,
      [
        'TRACE_NODE="/short/node"',
        'TRACE_MCP_NODE="/canonical/node"',
        'TRACE_CLI="/c/dist/cli.js"',
        'TRACE_VERSION="3.0.0"',
        'TRACE_ENGINE="ts"',
        'TRACE_MCP_ENGINE="auto"',
        'TRACE_RUST_CLI="/short/rust"',
        'TRACE_MCP_RUST_CLI="/canonical/rust"',
        '',
      ].join('\n'),
    );
    expect(readLauncherConfig()).toEqual({
      node: '/canonical/node',
      cli: '/c/dist/cli.js',
      version: '3.0.0',
      engine: 'auto',
      rustCli: '/canonical/rust',
    });
  });
});
