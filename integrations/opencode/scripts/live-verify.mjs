#!/usr/bin/env node
/**
 * Live verification for the trace-mcp OpenCode integration.
 *
 * Runs an isolated `opencode serve` (temp HOME, private port, own XDG dirs) —
 * the user's real OpenCode config and background service are never touched —
 * installs the integration into that temp HOME, and checks:
 *
 *   - opencode --version (v2 expected; v1-only CLIs report the gap and exit 2)
 *   - the server log shows our plugin loaded and `mcp connected server=trace tools=N`
 *   - /api/config lists the trace MCP server
 *   - /api/skill does NOT list the skill in v2 by design (catalog skipped); the
 *     skill asset still exists under the installed tree
 *   - /api/command discovers trace-context and trace-impact
 *   - /api/mcp/resource exposes trace-mcp resources
 *
 * Usage:
 *   node scripts/live-verify.mjs [--opencode <path>] [--bin <trace-mcp>]
 *                                [--timeout <ms>] [--keep] [--json]
 *
 * Exit codes: 0 = all checks passed, 1 = a check failed, 2 = skipped
 * (no opencode binary or unsupported version).
 */

import fs from 'node:fs';
import os from 'node:os';
import net from 'node:net';
import path from 'node:path';
import { spawn, spawnSync } from 'node:child_process';
import { install } from './install.mjs';

const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g;

function parseArgs(argv) {
  const opts = {
    opencode: process.env.OPENCODE_BIN || findOnPath('opencode'),
    bin: process.env.TRACE_MCP_BIN || findOnPath('trace-mcp') || 'trace-mcp',
    timeout: 60_000,
    keep: false,
    json: false,
    help: false,
  };
  const args = [...argv];
  while (args.length > 0) {
    const a = args.shift();
    switch (a) {
      case '--opencode':
        opts.opencode = args.shift();
        break;
      case '--bin':
        opts.bin = args.shift();
        break;
      case '--timeout':
        opts.timeout = Number(args.shift());
        break;
      case '--keep':
        opts.keep = true;
        break;
      case '--json':
        opts.json = true;
        break;
      case '--help':
      case '-h':
        opts.help = true;
        break;
      default:
        throw new Error(`Unknown argument: ${a}`);
    }
  }
  return opts;
}

const HELP = `trace-mcp OpenCode integration — live verification

  node scripts/live-verify.mjs [options]

Options:
  --opencode <path>   opencode executable (default: OPENCODE_BIN or PATH)
  --bin <path>        trace-mcp executable (default: TRACE_MCP_BIN or PATH)
  --timeout <ms>      max wait for MCP connect (default: 60000)
  --keep              keep the temp HOME/project and the server log
  --json              machine-readable result
  --help, -h          show this help

Never touches the user's OpenCode config or background service: it runs a
private server with an isolated HOME and a random port.`;

function findOnPath(name) {
  try {
    const res = spawnSync(process.platform === 'win32' ? 'where' : 'which', [name], {
      encoding: 'utf-8',
    });
    if (res.status !== 0 || !res.stdout) return undefined;
    return res.stdout.trim().split('\n')[0].trim();
  } catch {
    return undefined;
  }
}

function freePort() {
  return new Promise((resolve, reject) => {
    const srv = net.createServer();
    srv.once('error', reject);
    srv.listen(0, '127.0.0.1', () => {
      const { port } = srv.address();
      srv.close(() => resolve(port));
    });
  });
}

function cleanEnv(home, opencode) {
  const env = { ...process.env };
  for (const key of [
    'OPENCODE',
    'OPENCODE_CONFIG',
    'OPENCODE_CONFIG_CONTENT',
    'OPENCODE_SESSION_ID',
    'OPENCODE_TERMINAL',
    'OPENCODE_DB',
    'OPENCODE_CLIENT',
  ]) {
    delete env[key];
  }
  env.HOME = home;
  env.XDG_CONFIG_HOME = path.join(home, '.config');
  env.XDG_DATA_HOME = path.join(home, '.local', 'share');
  env.XDG_CACHE_HOME = path.join(home, '.cache');
  env.XDG_STATE_HOME = path.join(home, '.local', 'state');
  env.TMPDIR = path.join(home, 'tmp');
  for (const dir of [
    env.XDG_CONFIG_HOME,
    env.XDG_DATA_HOME,
    env.XDG_CACHE_HOME,
    env.XDG_STATE_HOME,
    env.TMPDIR,
  ]) {
    fs.mkdirSync(dir, { recursive: true });
  }
  const binDir = opencode ? path.dirname(opencode) : '';
  if (binDir && !(env.PATH || '').split(path.delimiter).includes(binDir)) {
    env.PATH = `${binDir}${path.delimiter}${env.PATH || ''}`;
  }
  return env;
}

async function getJson(url, password, timeoutMs = 10_000) {
  const auth = Buffer.from(`opencode:${password}`, 'utf-8').toString('base64');
  const res = await fetch(url, {
    headers: { Authorization: `Basic ${auth}` },
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!res.ok) throw new Error(`GET ${url} → HTTP ${res.status}`);
  return res.json();
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (opts.help) {
    console.log(HELP);
    return;
  }
  if (!opts.opencode) {
    console.error('skip: opencode not found (pass --opencode <path>)');
    process.exit(2);
  }

  const checks = [];
  const add = (name, ok, detail) => checks.push({ name, ok: !!ok, detail });

  const version = spawnSync(opts.opencode, ['--version'], {
    encoding: 'utf-8',
    timeout: 15_000,
  });
  const versionText = `${version.stdout || ''}`.trim();
  add('opencode.version', version.status === 0, versionText || `exit ${version.status}`);
  const major = Number((/(\d+)\.\d+/.exec(versionText) || [])[1] || 0);
  if (major < 2) {
    console.error(
      `skip: isolated server checks need OpenCode >= 2 (found ${versionText || 'unknown'})`,
    );
    process.exit(2);
  }

  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-opencode-live-'));
  const home = path.join(root, 'home');
  const project = path.join(root, 'project');
  fs.mkdirSync(path.join(project, 'src'), { recursive: true });
  fs.writeFileSync(path.join(project, 'src', 'a.ts'), 'export const a = 1;\n');
  fs.writeFileSync(path.join(project, '.env'), 'SECRET=demo\n');

  let child;
  try {
    const installReport = install({
      command: 'install',
      project: undefined,
      projectFlag: false,
      home,
      configDir: undefined,
      format: 'auto',
      preset: 'minimal',
      bin: opts.bin,
      serverName: 'trace',
      dryRun: false,
      json: false,
      live: false,
      backup: false,
    });
    add(
      'install',
      installReport.ok && installReport.format === 'v2',
      `${installReport.scope}, ${installReport.format}, changed: ${installReport.changed.join(', ')}`,
    );

    const port = await freePort();
    const logPath = path.join(root, 'serve.log');
    const logFd = fs.openSync(logPath, 'w');
    const env = cleanEnv(home, opts.opencode);
    child = spawn(
      opts.opencode,
      ['--print-logs', 'serve', '--hostname', '127.0.0.1', '--port', String(port)],
      { cwd: project, env, stdio: ['ignore', logFd, logFd] },
    );
    fs.closeSync(logFd);

    const readLog = () => {
      try {
        return fs.readFileSync(logPath, 'utf-8').replace(ANSI, '');
      } catch {
        return '';
      }
    };

    const deadline = Date.now() + opts.timeout;
    let log = '';
    let connected = false;
    let password;
    while (Date.now() < deadline) {
      if (child.exitCode !== null) break;
      log = readLog();
      password = password || /server password (\S+)/.exec(log)?.[1];
      // OpenCode loads plugins and connects MCP lazily on the first location
      // request; poke the API so the isolated server actually boots.
      if (password) {
        try {
          await getJson(`http://127.0.0.1:${port}/api/config`, password, 5_000);
        } catch {
          /* server may still be starting */
        }
      }
      log = readLog();
      if (/mcp connected[^\n]*server=trace/.test(log)) {
        connected = true;
        break;
      }
      await new Promise((r) => setTimeout(r, 400));
    }
    log = readLog();
    add(
      'live.plugin.loaded',
      /loading plugin[^\n]*trace-mcp\/plugin\/trace-mcp\.ts/.test(log),
      /loading plugin[^\n]*trace-mcp\/plugin\/trace-mcp\.ts/.exec(log)?.[0] ??
        'plugin load log line not found',
    );
    const mcpLine = /mcp connected[^\n]*server=trace[^\n]*/.exec(log)?.[0] ?? '';
    const toolMatch = /tools=(\d+)/.exec(mcpLine);
    add(
      'live.mcp.connected',
      connected && !!toolMatch && Number(toolMatch[1]) > 0,
      connected ? mcpLine : `MCP did not connect within ${opts.timeout}ms (exit=${child.exitCode})`,
    );

    if (connected) {
      password = password || /server password (\S+)/.exec(log)?.[1];
      add(
        'live.server.password',
        !!password,
        password ? 'Basic auth password parsed' : 'password not found in log',
      );
      if (password) {
        const base = `http://127.0.0.1:${port}`;
        try {
          const config = await getJson(`${base}/api/config`, password);
          const text = JSON.stringify(config);
          add(
            'api.config',
            /"mcp":\{"servers":\{"trace"/.test(text) || /"trace":\{"type":"local"/.test(text),
            'config document includes mcp.servers.trace',
          );
        } catch (err) {
          add('api.config', false, err.message);
        }
        try {
          const skills = await getJson(`${base}/api/skill`, password);
          const list = skills?.data ?? [];
          const ours = list.find(
            (s) =>
              s.id === 'trace-mcp' || (typeof s.path === 'string' && s.path.includes('trace-mcp')),
          );
          // The v2 installer skips the skills catalog to keep prompts lean, so
          // the expected state is "not listed" (the skill asset is still copied).
          const skillAsset = path.join(
            home,
            '.config',
            'opencode',
            'trace-mcp',
            'skills',
            'trace-mcp',
            'SKILL.md',
          );
          add(
            'api.skill',
            !ours && fs.existsSync(skillAsset),
            ours
              ? `unexpectedly listed: ${ours.id} :: ${ours.path}`
              : fs.existsSync(skillAsset)
                ? 'not listed in v2 by design; skill asset present'
                : `skill asset missing: ${skillAsset}`,
          );
        } catch (err) {
          add('api.skill', false, err.message);
        }
        try {
          const commands = await getJson(`${base}/api/command`, password);
          const names = (commands?.data ?? []).map((c) => c.name);
          const found = ['trace-context', 'trace-impact'].filter((n) => names.includes(n));
          add(
            'api.command',
            found.length === 2,
            found.length ? `found: ${found.join(', ')}` : 'trace commands not listed',
          );
        } catch (err) {
          add('api.command', false, err.message);
        }
        try {
          const resources = await getJson(`${base}/api/mcp/resource`, password);
          const list = resources?.data?.resources ?? [];
          const ours = list.filter((r) => r.server === 'trace');
          add('api.mcp.resources', ours.length > 0, `${ours.length} trace-mcp resource(s)`);
        } catch (err) {
          add('api.mcp.resources', false, err.message);
        }
      }
    }

    const ok = checks.every((c) => c.ok);
    if (opts.json) {
      console.log(JSON.stringify({ ok, checks, root }, null, 2));
    } else {
      for (const c of checks) {
        console.log(`${c.ok ? '✓' : '✗'} ${c.name}${c.detail ? ` — ${c.detail}` : ''}`);
      }
      console.log(ok ? '\nLive verification passed.' : '\nLive verification failed.');
    }
    process.exitCode = ok ? 0 : 1;
  } finally {
    if (child && child.exitCode === null) {
      child.kill('SIGTERM');
      await new Promise((r) => setTimeout(r, 500));
      if (child.exitCode === null) child.kill('SIGKILL');
    }
    if (opts.keep) {
      console.error(`kept: ${root}`);
    } else {
      try {
        fs.rmSync(root, { recursive: true, force: true });
      } catch {
        /* best effort */
      }
    }
  }
}

main().catch((err) => {
  console.error(`live-verify error: ${err?.stack || err}`);
  process.exit(1);
});
