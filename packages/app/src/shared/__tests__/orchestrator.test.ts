import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  defaultOrchestratorCliPath,
  orchestratorConnectorEnabled,
  orchestratorConnectorMatches,
  parseOrchestratorConnectorList,
  pinpointOrchestratorConnectorDrift,
  resolveOrchestratorCli,
} from '../orchestrator';

let home: string;

beforeEach(() => {
  home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-orchestrator-'));
});

afterEach(() => {
  fs.rmSync(home, { recursive: true, force: true });
});

describe('resolveOrchestratorCli', () => {
  it('resolves ao.exe on Windows from a known location or PATH', () => {
    const binDir = path.join(home, '.local', 'bin');
    fs.mkdirSync(binDir, { recursive: true });
    const exe = path.join(binDir, 'ao.exe');
    fs.writeFileSync(exe, 'MZ');
    expect(resolveOrchestratorCli(home, { PATH: '' }, 'win32')).toBe(exe);
  });

  it('never resolves a .cmd shim on Windows (execFileSync cannot launch batch files)', () => {
    const binDir = path.join(home, 'bin');
    fs.mkdirSync(binDir, { recursive: true });
    fs.writeFileSync(path.join(binDir, 'ao.cmd'), '@echo off\r\n');
    expect(resolveOrchestratorCli(home, { PATH: binDir }, 'win32')).toBeNull();
    expect(defaultOrchestratorCliPath(home, {}, 'win32')).toMatch(/ao\.exe$/);
  });

  it('checks known POSIX locations before PATH and honors AO_INSTALL_BIN_DIR', () => {
    const known = path.join(home, '.local', 'bin');
    const custom = path.join(home, 'custom-bin');
    const pathBin = path.join(home, 'path-bin');
    for (const dir of [known, custom, pathBin]) {
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(path.join(dir, 'ao'), '#!/bin/sh\n', { mode: 0o755 });
    }
    expect(resolveOrchestratorCli(home, { PATH: pathBin }, 'linux')).toBe(path.join(known, 'ao'));
    expect(
      resolveOrchestratorCli(
        home,
        { PATH: pathBin, AO_INSTALL_BIN_DIR: custom },
        'linux',
      ),
    ).toBe(path.join(custom, 'ao'));
  });
});

describe('parseOrchestratorConnectorList', () => {
  it('accepts both the connector envelope and a bare array', () => {
    expect(
      parseOrchestratorConnectorList(
        JSON.stringify({ connectors: [{ key: 'trace', command: '/x', args: ['serve'] }] }),
      ),
    ).toEqual({ ok: true, connectors: [{ key: 'trace', command: '/x', args: ['serve'] }] });
    expect(
      parseOrchestratorConnectorList(JSON.stringify([{ key: 'trace' }])),
    ).toEqual({ ok: true, connectors: [{ key: 'trace' }] });
  });

  it('reports malformed output as a failure instead of throwing', () => {
    expect(parseOrchestratorConnectorList('not json').ok).toBe(false);
  });
});

describe('orchestratorConnectorMatches', () => {
  const launcher = '/home/user/.trace/bin/trace';
  const args = ['serve'];
  const base = {
    key: 'trace',
    transport: 'stdio',
    command: launcher,
    args,
  };

  it('matches the canonical enabled connector and tolerates an omitted enabled flag', () => {
    expect(orchestratorConnectorMatches(base, launcher, args)).toBe(true);
    expect(orchestratorConnectorMatches({ ...base, enabled: true }, launcher, args)).toBe(true);
  });

  it('treats an explicitly disabled connector as not matching', () => {
    expect(orchestratorConnectorMatches({ ...base, enabled: false }, launcher, args)).toBe(false);
    expect(orchestratorConnectorEnabled({ ...base, enabled: false })).toBe(false);
    expect(orchestratorConnectorEnabled({ ...base })).toBe(true);
    expect(orchestratorConnectorEnabled(null)).toBe(true);
    expect(pinpointOrchestratorConnectorDrift({ ...base, enabled: false }, launcher, args)).toBe(
      'enabled',
    );
  });

  it('pinpoints command, args and transport drift on enabled connectors', () => {
    expect(orchestratorConnectorMatches({ ...base, command: '/drifted' }, launcher, args)).toBe(
      false,
    );
    expect(pinpointOrchestratorConnectorDrift({ ...base, command: '/drifted' }, launcher, args)).toBe(
      'command',
    );
    expect(orchestratorConnectorMatches({ ...base, args: ['serve', '--json'] }, launcher, args)).toBe(
      false,
    );
    expect(
      pinpointOrchestratorConnectorDrift({ ...base, args: ['serve', '--json'] }, launcher, args),
    ).toBe('args');
    expect(orchestratorConnectorMatches({ ...base, transport: 'http' }, launcher, args)).toBe(false);
    expect(pinpointOrchestratorConnectorDrift({ ...base, transport: 'http' }, launcher, args)).toBe(
      'fields',
    );
  });
});
