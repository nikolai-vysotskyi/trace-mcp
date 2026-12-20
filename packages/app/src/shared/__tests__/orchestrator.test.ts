import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import {
  defaultOrchestratorCliPath,
  parseOrchestratorConnectorList,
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
