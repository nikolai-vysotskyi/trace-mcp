/**
 * A fake `ao` CLI for Orchestrator client tests.
 *
 * Implements just enough of `ao connector list|add|remove --json` against a
 * local JSON state file so tests exercise the real subprocess path (binary
 * resolution, argv, exit codes) without ever touching a live Orchestrator
 * daemon or the user's real `~/.ao` data.
 */
import fs from 'node:fs';
import path from 'node:path';

export interface FakeAoConnector {
  key: string;
  name?: string;
  transport?: string;
  command?: string;
  args?: string[];
  enabled?: boolean;
  [key: string]: unknown;
}

export interface FakeAoState {
  connectors: FakeAoConnector[];
  calls: string[][];
}

export interface FakeAoHandle {
  binPath: string;
  statePath: string;
  read(): FakeAoState;
  write(connectors: FakeAoConnector[]): void;
}

function scriptBody(statePath: string): string {
  return `const fs = require('node:fs');
const STATE = ${JSON.stringify(statePath)};
function read() {
  try {
    const parsed = JSON.parse(fs.readFileSync(STATE, 'utf8'));
    return { connectors: parsed.connectors || [], calls: parsed.calls || [] };
  } catch {
    return { connectors: [], calls: [] };
  }
}
function save(state) {
  fs.writeFileSync(STATE, JSON.stringify(state));
}
const args = process.argv.slice(2);
const state = read();
state.calls.push(args);
if (args[0] === 'connector') {
  const sub = args[1];
  if (sub === 'list') {
    save(state);
    process.stdout.write(JSON.stringify({ connectors: state.connectors }));
    process.exit(0);
  }
  if (sub === 'add') {
    const rest = args.slice(2);
    const key = rest[0];
    const sep = rest.indexOf('--');
    if (!key || sep < 0) {
      save(state);
      process.stderr.write('usage error');
      process.exit(2);
    }
    if (state.connectors.some((c) => c.key === key)) {
      save(state);
      process.stderr.write('CONNECTOR_KEY_EXISTS');
      process.exit(1);
    }
    const connector = {
      key,
      transport: 'stdio',
      command: rest[sep + 1],
      args: rest.slice(sep + 2),
      enabled: true,
    };
    state.connectors.push(connector);
    save(state);
    process.stdout.write(JSON.stringify({ connector }));
    process.exit(0);
  }
  if (sub === 'remove') {
    const key = args[2];
    const before = state.connectors.length;
    state.connectors = state.connectors.filter((c) => c.key !== key);
    if (state.connectors.length === before) {
      save(state);
      process.stderr.write('CONNECTOR_NOT_FOUND');
      process.exit(1);
    }
    save(state);
    process.stdout.write(JSON.stringify({ key, removed: true }));
    process.exit(0);
  }
}
save(state);
process.stderr.write('unexpected args: ' + args.join(' '));
process.exit(2);
`;
}

export function installFakeAo(opts: {
  home: string;
  /** Where to place the binary; defaults to <home>/.local/bin (a known install path). */
  binDir?: string;
  connectors?: FakeAoConnector[];
}): FakeAoHandle {
  const binDir = opts.binDir ?? path.join(opts.home, '.local', 'bin');
  fs.mkdirSync(binDir, { recursive: true });
  const statePath = path.join(binDir, 'fake-ao-state.json');
  const initial: FakeAoState = { connectors: opts.connectors ?? [], calls: [] };
  fs.writeFileSync(statePath, JSON.stringify(initial));
  const scriptPath = path.join(binDir, 'fake-ao.cjs');
  fs.writeFileSync(scriptPath, scriptBody(statePath));

  let binPath: string;
  if (process.platform === 'win32') {
    binPath = path.join(binDir, 'ao.cmd');
    fs.writeFileSync(binPath, `@"${process.execPath}" "${scriptPath}" %*\r\n`);
  } else {
    binPath = path.join(binDir, 'ao');
    fs.writeFileSync(
      binPath,
      `#!/bin/sh\nexec '${process.execPath.replace(/'/g, `'\\''`)}' '${scriptPath.replace(/'/g, `'\\''`)}' "$@"\n`,
      { mode: 0o755 },
    );
    fs.chmodSync(binPath, 0o755);
  }

  return {
    binPath,
    statePath,
    read: () => JSON.parse(fs.readFileSync(statePath, 'utf8')) as FakeAoState,
    write: (connectors) => {
      const current = JSON.parse(fs.readFileSync(statePath, 'utf8')) as FakeAoState;
      fs.writeFileSync(statePath, JSON.stringify({ ...current, connectors }));
    },
  };
}
