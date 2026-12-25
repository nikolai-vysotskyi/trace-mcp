import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  DAEMON_TOKEN_FILENAME,
  daemonAuthHeaders,
  readDaemonToken,
  resolveTraceStateHome,
} from '../../scripts/daemon-token.mjs';

const dirs: string[] = [];

afterEach(() => {
  while (dirs.length > 0) fs.rmSync(dirs.pop()!, { recursive: true, force: true });
});

describe('scripts/daemon-token', () => {
  it('resolves state home with the same precedence as src/global.ts', () => {
    expect(
      resolveTraceStateHome(
        { TRACE_MCP_DATA_DIR: '/data', TRACE_MCP_HOME: '/home', TRACE_HOME: '/trace' },
        '/user',
      ),
    ).toBe('/data');
    expect(resolveTraceStateHome({ TRACE_MCP_HOME: '/home', TRACE_HOME: '/trace' }, '/user')).toBe(
      '/home',
    );
    // path.join follows the host separator the same way src/global.ts does.
    expect(resolveTraceStateHome({ TRACE_HOME: '~/trace' }, '/user')).toBe(
      path.join('/user', 'trace'),
    );
    expect(resolveTraceStateHome({}, '/user')).toBe(path.join('/user', '.trace'));
  });

  it('reads the token and emits the header only when it is usable', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-script-token-'));
    dirs.push(dir);
    expect(readDaemonToken(dir)).toBeNull();
    expect(daemonAuthHeaders(dir)).toEqual({});

    const token = 'script-token-0123456789abcdefghijklmnopqrstuv';
    fs.writeFileSync(path.join(dir, DAEMON_TOKEN_FILENAME), `${token}\n`);
    expect(readDaemonToken(dir)).toBe(token);
    expect(daemonAuthHeaders(dir)).toEqual({ 'X-Trace-Token': token });

    fs.writeFileSync(path.join(dir, DAEMON_TOKEN_FILENAME), 'short\n');
    expect(readDaemonToken(dir)).toBeNull();
    expect(daemonAuthHeaders(dir)).toEqual({});
  });
});
