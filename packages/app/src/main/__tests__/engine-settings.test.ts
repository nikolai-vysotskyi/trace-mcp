import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  parseLauncherEngineKeys,
  readEngineStatus,
  renderLauncherEnvEngine,
  setEngineChoice,
} from '../engine-settings';

const PLATFORM = process.platform;
const ARCH = process.arch;
const homes: string[] = [];

function tmpHome(): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-engine-settings-'));
  homes.push(dir);
  return dir;
}

function payload(options: { binary?: 'exec' | 'noexec' | 'missing' } = {}): {
  root: string;
  bin: string | null;
} {
  const root = tmpHome();
  const server = path.join(root, 'server');
  fs.mkdirSync(path.join(server, 'dist'), { recursive: true });
  fs.writeFileSync(path.join(server, 'dist', 'cli.js'), '// cli\n');
  if (options.binary === 'missing') return { root, bin: null };
  const name = PLATFORM === 'win32' ? 'trace-mcp.exe' : 'trace-mcp';
  const bin = path.join(server, 'bin', name);
  fs.mkdirSync(path.dirname(bin), { recursive: true });
  fs.writeFileSync(bin, 'rust-binary');
  if (options.binary !== 'noexec' && process.platform !== 'win32') {
    fs.chmodSync(bin, 0o755);
  }
  return { root, bin };
}

afterEach(() => {
  while (homes.length) fs.rmSync(homes.pop() as string, { recursive: true, force: true });
});

describe('readEngineStatus', () => {
  it('defaults to rust and reports ts fallback when no Rust binary is usable', () => {
    const home = tmpHome();
    const status = readEngineStatus({
      home,
      env: {},
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: '',
    });
    expect(status).toMatchObject({
      configured: 'rust',
      effective: 'ts',
      source: 'default',
      fallback: true,
      envOverride: null,
      persisted: null,
      defaultEngine: 'rust',
      launcherEnvExists: false,
      launcherEnvPath: path.join(home, 'launcher.env'),
      rustBinary: { path: null, exists: false, usable: false, source: null },
    });
  });

  it('reports persisted rust + usable payload binary as effective rust', () => {
    const home = tmpHome();
    const { root, bin } = payload({ binary: 'exec' });
    fs.writeFileSync(
      path.join(home, 'launcher.env'),
      '# comment\nTRACE_MCP_ENGINE="rust"\nTRACE_MCP_NODE="/bin/node"\n',
    );
    const status = readEngineStatus({
      home,
      env: {},
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: root,
    });
    expect(status.configured).toBe('rust');
    expect(status.effective).toBe('rust');
    expect(status.source).toBe('launcher.env');
    expect(status.persisted).toBe('rust');
    expect(status.fallback).toBe(false);
    expect(status.launcherEnvExists).toBe(true);
    expect(status.rustBinary).toEqual({
      path: bin,
      exists: true,
      usable: true,
      source: 'payload',
    });
  });

  it('treats a non-executable binary as unusable on POSIX', () => {
    if (process.platform === 'win32') return;
    const home = tmpHome();
    const { root } = payload({ binary: 'noexec' });
    const status = readEngineStatus({
      home,
      env: {},
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: root,
    });
    expect(status.rustBinary.exists).toBe(true);
    expect(status.rustBinary.usable).toBe(false);
    expect(status.effective).toBe('ts');
    expect(status.fallback).toBe(true);
  });

  it('shows environment overrides ahead of the persisted choice', () => {
    const home = tmpHome();
    const { root } = payload({ binary: 'exec' });
    fs.writeFileSync(path.join(home, 'launcher.env'), 'TRACE_MCP_ENGINE="ts"\n');

    const envRust = readEngineStatus({
      home,
      env: { TRACE_MCP_ENGINE: 'rust' },
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: root,
    });
    expect(envRust.configured).toBe('rust');
    expect(envRust.source).toBe('env');
    expect(envRust.envOverride).toEqual({ variable: 'TRACE_MCP_ENGINE', value: 'rust' });
    expect(envRust.persisted).toBe('ts');
    expect(envRust.effective).toBe('rust');

    // NO_RUST=1 wins over an env rust.
    const noRust = readEngineStatus({
      home,
      env: { TRACE_MCP_ENGINE: 'rust', TRACE_MCP_NO_RUST: '1' },
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: root,
    });
    expect(noRust.configured).toBe('ts');
    expect(noRust.source).toBe('TRACE_MCP_NO_RUST');
    expect(noRust.envOverride).toEqual({ variable: 'TRACE_MCP_NO_RUST', value: '1' });
    expect(noRust.effective).toBe('ts');

    // Short TRACE_ENGINE is an env override too; auto resolves like rust.
    const short = readEngineStatus({
      home,
      env: { TRACE_ENGINE: 'auto' },
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: root,
    });
    expect(short.configured).toBe('auto');
    expect(short.source).toBe('env');
    expect(short.envOverride).toEqual({ variable: 'TRACE_ENGINE', value: 'auto' });
    expect(short.effective).toBe('rust');

    // An invalid env value is treated as ts, matching the launcher.
    const invalid = readEngineStatus({
      home,
      env: { TRACE_MCP_ENGINE: 'bogus' },
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: root,
    });
    expect(invalid.configured).toBe('ts');
    expect(invalid.source).toBe('env');
    expect(invalid.effective).toBe('ts');
  });

  it('treats a present-but-invalid persisted engine value as ts, not the rust default', () => {
    const home = tmpHome();
    const usable = payload({ binary: 'exec' });
    for (const bad of ['node', 'TS']) {
      fs.writeFileSync(path.join(home, 'launcher.env'), `TRACE_MCP_ENGINE="${bad}"\n`);
      const status = readEngineStatus({
        home,
        env: {},
        platform: PLATFORM,
        arch: ARCH,
        resourcesPath: usable.root,
      });
      expect(status.source).toBe('launcher.env');
      expect(status.configured).toBe('ts');
      expect(status.effective).toBe('ts');
      expect(status.fallback).toBe(false);
      expect(status.persisted).toBeNull();
    }
    // An absent engine key still takes the rust default.
    fs.writeFileSync(path.join(home, 'launcher.env'), 'TRACE_MCP_NODE="/bin/node"\n');
    const absent = readEngineStatus({
      home,
      env: {},
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: usable.root,
    });
    expect(absent.source).toBe('default');
    expect(absent.configured).toBe('rust');
    expect(absent.effective).toBe('rust');
  });

  it('accepts persisted auto as a rust alias and falls back when the binary is missing', () => {
    const home = tmpHome();
    fs.writeFileSync(path.join(home, 'launcher.env'), 'TRACE_MCP_ENGINE="auto"\n');
    const usable = payload({ binary: 'exec' });
    const ok = readEngineStatus({
      home,
      env: {},
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: usable.root,
    });
    expect(ok.configured).toBe('auto');
    expect(ok.persisted).toBe('auto');
    expect(ok.effective).toBe('rust');

    const missing = readEngineStatus({
      home,
      env: {},
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: '',
    });
    expect(missing.configured).toBe('auto');
    expect(missing.effective).toBe('ts');
    expect(missing.fallback).toBe(true);
  });

  it('parses both key spellings, preferring TRACE_MCP_*', () => {
    const keys = parseLauncherEngineKeys(
      '# c\nTRACE_ENGINE="ts"\nTRACE_MCP_ENGINE="rust"\nTRACE_RUST_CLI="/a"\nTRACE_MCP_RUST_CLI="/b"\n',
    );
    expect(keys.engine).toBe('rust');
    expect(keys.rustCli).toBe('/b');
  });
});

describe('renderLauncherEnvEngine', () => {
  it('replaces the existing engine line in place and preserves every other line', () => {
    const input =
      '# Managed by trace-mcp postinstall — do not edit by hand.\n' +
      'TRACE_MCP_NODE="/bin/node"\n' +
      'TRACE_MCP_ENGINE="auto"\n' +
      'TRACE_ENGINE="rust"\n' +
      'CUSTOM_KEY="keep me"\n';
    expect(renderLauncherEnvEngine(input, 'ts')).toBe(
      '# Managed by trace-mcp postinstall — do not edit by hand.\n' +
        'TRACE_MCP_NODE="/bin/node"\n' +
        'TRACE_MCP_ENGINE="ts"\n' +
        'TRACE_ENGINE="rust"\n' +
        'CUSTOM_KEY="keep me"\n',
    );
  });

  it('appends the canonical line when absent and ignores comments', () => {
    const input = '# TRACE_MCP_ENGINE="ts"\nTRACE_MCP_NODE="/bin/node"\n';
    expect(renderLauncherEnvEngine(input, 'rust')).toBe(
      '# TRACE_MCP_ENGINE="ts"\nTRACE_MCP_NODE="/bin/node"\nTRACE_MCP_ENGINE="rust"\n',
    );
  });

  it('collapses duplicate canonical lines to one', () => {
    const input = 'TRACE_MCP_ENGINE="rust"\nX="1"\nTRACE_MCP_ENGINE="ts"\n';
    expect(renderLauncherEnvEngine(input, 'ts')).toBe('TRACE_MCP_ENGINE="ts"\nX="1"\n');
  });
});

describe('setEngineChoice', () => {
  it('writes TRACE_MCP_ENGINE atomically, preserving other keys and comments', () => {
    const home = tmpHome();
    const envPath = path.join(home, 'launcher.env');
    const original =
      '# Managed by trace-mcp postinstall — do not edit by hand.\n' +
      'TRACE_MCP_NODE="/bin/node"\n' +
      'TRACE_MCP_CLI="/pkg/dist/cli.js"\n' +
      'TRACE_MCP_VERSION="3.48.1"\n' +
      'TRACE_MCP_RUST_CLI="/opt/rust/trace-mcp"\n' +
      'TRACE_MCP_RUST_VERSION="3.48.1"\n' +
      'CUSTOM_KEY="keep me"\n';
    fs.writeFileSync(envPath, original, { mode: 0o644 });

    const first = setEngineChoice('rust', {
      home,
      env: {},
      platform: PLATFORM,
      arch: ARCH,
      resourcesPath: '',
    });
    expect(first.ok).toBe(true);
    expect(first.changed).toBe(true);
    expect(first.status?.configured).toBe('rust');
    expect(first.status?.source).toBe('launcher.env');
    expect(first.status?.persisted).toBe('rust');
    expect(fs.readFileSync(envPath, 'utf-8')).toBe(`${original}TRACE_MCP_ENGINE="rust"\n`);
    if (process.platform !== 'win32') {
      expect(fs.statSync(envPath).mode & 0o777).toBe(0o600);
    }
    // Atomic temp+rename leaves no temp files behind.
    expect(fs.readdirSync(home).filter((name) => name.includes('.tmp.'))).toEqual([]);

    const second = setEngineChoice('rust', { home, env: {}, platform: PLATFORM });
    expect(second.ok).toBe(true);
    expect(second.changed).toBe(false);
    expect(fs.readFileSync(envPath, 'utf-8')).toBe(`${original}TRACE_MCP_ENGINE="rust"\n`);

    const switched = setEngineChoice('ts', { home, env: {}, platform: PLATFORM });
    expect(switched.ok).toBe(true);
    expect(switched.changed).toBe(true);
    expect(switched.status?.configured).toBe('ts');
    expect(fs.readFileSync(envPath, 'utf-8')).toBe(`${original}TRACE_MCP_ENGINE="ts"\n`);
  });

  it('replaces an existing persisted engine value without reordering keys', () => {
    const home = tmpHome();
    const envPath = path.join(home, 'launcher.env');
    const original =
      '# comment\nTRACE_MCP_ENGINE="auto"\nTRACE_MCP_NODE="/bin/node"\nTRACE_ENGINE="rust"\n';
    fs.writeFileSync(envPath, original);
    const result = setEngineChoice('ts', { home, env: {}, platform: PLATFORM });
    expect(result.ok).toBe(true);
    expect(fs.readFileSync(envPath, 'utf-8')).toBe(
      '# comment\nTRACE_MCP_ENGINE="ts"\nTRACE_MCP_NODE="/bin/node"\nTRACE_ENGINE="rust"\n',
    );
  });

  it('creates launcher.env when missing and rejects invalid choices', () => {
    const home = tmpHome();
    const result = setEngineChoice('rust', { home, env: {}, platform: PLATFORM });
    expect(result.ok).toBe(true);
    expect(result.changed).toBe(true);
    expect(fs.readFileSync(path.join(home, 'launcher.env'), 'utf-8')).toBe(
      'TRACE_MCP_ENGINE="rust"\n',
    );

    const invalid = setEngineChoice('bogus' as 'rust', { home, env: {}, platform: PLATFORM });
    expect(invalid.ok).toBe(false);
    expect(invalid.error).toBe('invalid-engine');
    expect(fs.readFileSync(path.join(home, 'launcher.env'), 'utf-8')).toBe(
      'TRACE_MCP_ENGINE="rust"\n',
    );
  });

  it('leaves an unreadable launcher.env untouched and reports the failure', () => {
    // A directory where the file should be cannot be read as a file; the
    // handler must not delete or rewrite it.
    const home = tmpHome();
    const target = path.join(home, 'launcher.env');
    fs.mkdirSync(target);
    fs.writeFileSync(path.join(target, 'keep.txt'), 'keep');
    const result = setEngineChoice('ts', { home, env: {}, platform: PLATFORM });
    expect(result.ok).toBe(false);
    expect(result.error).toBe('read-failed');
    expect(fs.statSync(target).isDirectory()).toBe(true);
    expect(fs.readFileSync(path.join(target, 'keep.txt'), 'utf-8')).toBe('keep');
  });
});
