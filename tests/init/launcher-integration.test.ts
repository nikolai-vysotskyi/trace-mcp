import { spawn, spawnSync } from 'node:child_process';
import net from 'node:net';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { runtimeShimContent } from '../../packages/app/src/main/daemon-install';
import { sweepOrphanTmpFiles } from '../../src/utils/atomic-write.js';

const LAUNCHER_SRC = path.resolve(__dirname, '..', '..', 'hooks', 'trace-mcp-launcher.sh');
const FIXTURES = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-it-'));
const HAS_SYSTEM_NODE =
  fs.existsSync('/opt/homebrew/bin/node') || fs.existsSync('/usr/local/bin/node');

interface RunResult {
  status: number | null;
  stdout: string;
  stderr: string;
}

// TRA-959: the probe tests plant several candidate node installs and the launcher
// execs `node -v` on each, so under full-suite worker contention this walk used to
// blow a 5s budget and get SIGTERM'd — surfacing as `status: null` and an assertion
// failure that read like a launcher bug. The budget is a hang guard, not a perf
// assertion: keep it well clear of contention, and report a kill as a kill.
const LAUNCHER_TIMEOUT_MS = 30_000;

// Every test here shells out to the launcher, so the per-test budget has to clear
// the spawn budget above — otherwise vitest's default 10s caps it back down.
vi.setConfig({ testTimeout: LAUNCHER_TIMEOUT_MS + 5_000 });

function assertNotKilled(result: { signal: NodeJS.Signals | null }, args: string[]) {
  if (result.signal) {
    throw new Error(
      `launcher killed by ${result.signal} after ${LAUNCHER_TIMEOUT_MS}ms (args: ${args.join(' ')})`,
    );
  }
}

function runLauncher(env: Record<string, string>, args: string[] = ['serve']): RunResult {
  const result = spawnSync(LAUNCHER_SRC, args, {
    env: { ...env, PATH: '/usr/bin:/bin' }, // minimal PATH, no node visible
    encoding: 'utf-8',
    timeout: LAUNCHER_TIMEOUT_MS,
  });
  assertNotKilled(result, args);
  return { status: result.status, stdout: result.stdout ?? '', stderr: result.stderr ?? '' };
}

/** Concurrent counterpart to {@link runLauncher} — spawnSync cannot overlap. */
function runLauncherAsync(
  env: Record<string, string>,
  args: string[] = ['serve'],
): Promise<RunResult> {
  return new Promise((resolve, reject) => {
    const child = spawn(LAUNCHER_SRC, args, {
      env: { ...env, PATH: '/usr/bin:/bin' },
      timeout: LAUNCHER_TIMEOUT_MS,
    });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (d) => {
      stdout += d;
    });
    child.stderr.on('data', (d) => {
      stderr += d;
    });
    child.on('error', reject);
    child.on('close', (status, signal) => {
      // assertNotKilled throws, and a throw inside an EventEmitter handler
      // escapes the promise chain as an unhandled exception instead of
      // rejecting it — the timeout would surface as a hung test, not a failure.
      try {
        assertNotKilled({ signal }, args);
        resolve({ status, stdout, stderr });
      } catch (err) {
        reject(err);
      }
    });
  });
}

function fakeNodeBody(version: string, marker = 'NODE_ARGS'): string {
  return `#!/bin/bash\nif [ "\${1:-}" = "-v" ]; then echo "v${version}"; exit 0; fi\necho "${marker}:$*"\n`;
}

function setupFakeHome(): { home: string; traceHome: string; node: string; cli: string } {
  const home = fs.mkdtempSync(path.join(FIXTURES, 'home-'));
  const traceHome = path.join(home, '.trace-mcp');
  fs.mkdirSync(traceHome, { recursive: true });

  // Fake node that echoes its args so we can assert what the launcher exec'd,
  // and answers `-v` like the real thing — the launcher version-gates node.
  const node = path.join(home, 'fake-node');
  fs.writeFileSync(node, fakeNodeBody('22.22.2'), { mode: 0o755 });

  // Fake cli.js (content irrelevant — fake node never actually runs it)
  const cli = path.join(home, 'fake-cli.js');
  fs.writeFileSync(cli, '// fake cli\n');

  return { home, traceHome, node, cli };
}

function writeConfig(traceHome: string, node: string, cli: string) {
  fs.writeFileSync(
    path.join(traceHome, 'launcher.env'),
    [`TRACE_MCP_NODE="${node}"`, `TRACE_MCP_CLI="${cli}"`, 'TRACE_MCP_VERSION="0.0.0"', ''].join(
      '\n',
    ),
  );
}

// Plants an nvm-layout tree under the fake HOME holding node + the package,
// so the probe has a prefix to find that is NOT the configured node's.
function plantNvmPackage(home: string, cliBody = '// fake cli\n'): string {
  const version = 'v22.22.2';
  const prefix = path.join(home, '.nvm', 'versions', 'node', version);
  fs.mkdirSync(path.join(prefix, 'bin'), { recursive: true });
  fs.writeFileSync(path.join(prefix, 'bin', 'node'), '#!/bin/bash\nexit 1\n', { mode: 0o755 });
  fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
  fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), `${version}\n`);
  const pkgDir = path.join(prefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
  fs.mkdirSync(pkgDir, { recursive: true });
  const cli = path.join(pkgDir, 'cli.js');
  fs.writeFileSync(cli, cliBody);
  // The launcher normalises probed paths through realpath; on macOS the
  // temp dir lives behind the /var → /private/var symlink, so compare
  // against the resolved form.
  return fs.realpathSync(cli);
}

beforeAll(() => {
  // Launcher must be executable — it is in the repo, but harden in case of fresh checkouts
  if (fs.existsSync(LAUNCHER_SRC)) fs.chmodSync(LAUNCHER_SRC, 0o755);
});

afterAll(() => {
  fs.rmSync(FIXTURES, { recursive: true, force: true });
});

// The POSIX launcher shim (sh) is meaningful only on macOS/Linux. The Windows
// equivalent is covered by tests/init/launcher-integration-windows.test.ts via
// cmd.exe + powershell. Skip this suite on win32.
describe.skipIf(process.platform === 'win32')('launcher shim integration', () => {
  it('happy path: valid config → execs node+cli with passed args', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    writeConfig(traceHome, node, cli);

    const { status, stdout, stderr } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, [
      'serve',
      '--foo',
      'bar',
    ]);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve --foo bar`);
    expect(stderr).toBe('');
  });

  it('heals a stale configured version after the package is updated', () => {
    const { home, traceHome, node } = setupFakeHome();
    const pkg = path.join(home, 'package');
    const cli = path.join(pkg, 'dist', 'cli.js');
    fs.mkdirSync(path.dirname(cli), { recursive: true });
    fs.writeFileSync(cli, '// updated cli\n');
    fs.writeFileSync(path.join(pkg, 'package.json'), '{"version":"3.44.0"}\n');
    writeConfig(traceHome, node, cli);

    const first = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
    expect(first.status).toBe(0);
    expect(first.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).toContain(
      'TRACE_MCP_VERSION="3.44.0"',
    );

    const second = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
    expect(second.status).toBe(0);
    expect(
      fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8').match(/version divergence/g),
    ).toHaveLength(1);
  });

  it('env override wins over config', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    // config points at non-existent paths — override rescues it
    writeConfig(traceHome, '/nope/node', '/nope/cli.js');

    const { status, stdout } = runLauncher(
      {
        HOME: home,
        TRACE_MCP_HOME: traceHome,
        TRACE_MCP_NODE_OVERRIDE: node,
        TRACE_MCP_CLI_OVERRIDE: cli,
      },
      ['serve'],
    );

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
  });

  it('missing node/cli → exit 127 with recovery message', () => {
    const { home, traceHome } = setupFakeHome();
    // No config, no overrides, minimal PATH, fake HOME.
    // On a fully clean system this fails at "node not found"; on CI runners
    // with /usr/local/bin/node installed, the node probe succeeds and we
    // fail at "trace-mcp package not found" instead. Both are legitimate
    // outcomes of the same failure class — probe couldn't produce a working
    // pair — so the contract we assert is: exit 127 + recovery hint, not
    // the exact layer that tripped.
    const { status, stderr } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });

    expect(status).toBe(127);
    expect(stderr).toMatch(/node binary not found|trace-mcp package not found/);
    expect(stderr).toContain('npm i -g trace-mcp');
  });

  it('injection attempt in config values is not evaluated', () => {
    const { home, traceHome } = setupFakeHome();
    // Sentinel file we check below — command substitution would create it
    const sentinel = path.join(home, 'PWNED');
    fs.writeFileSync(
      path.join(traceHome, 'launcher.env'),
      [
        `TRACE_MCP_NODE="/tmp/fake; touch ${sentinel}"`,
        `TRACE_MCP_CLI="$(touch ${sentinel}-sub)"`,
        '',
      ].join('\n'),
    );

    const { status } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });

    // Launcher should fail (paths don't resolve to executables) but not execute
    expect(status).toBe(127);
    expect(fs.existsSync(sentinel)).toBe(false);
    expect(fs.existsSync(`${sentinel}-sub`)).toBe(false);
  });

  it('logs resolution to launcher.log', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    writeConfig(traceHome, node, cli);
    runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    const logPath = path.join(traceHome, 'launcher.log');
    expect(fs.existsSync(logPath)).toBe(true);
    const log = fs.readFileSync(logPath, 'utf-8');
    expect(log).toContain('exec(config)');
    expect(log).toContain(`node=${node}`);
    expect(log).toContain(`cli=${cli}`);
  });

  // TRA-701: node and cli.js must resolve independently. Before v0.4.0 the cli
  // was only ever looked for next to the selected node, so a machine with the
  // package in a different npm prefix lost the MCP server outright (3576 fatal
  // launcher errors in the field).
  describe('cli.js resolves independently of the selected node', () => {
    it('finds the package in another prefix when the configured node has none', () => {
      const { home, traceHome, node } = setupFakeHome();
      const otherCli = plantNvmPackage(home);
      // Configured node is fine; its own prefix carries no trace-mcp package.
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${otherCli} serve`);
    });

    it('rewrites launcher.env with the probed pair so the next start is fast', () => {
      const { home, traceHome, node } = setupFakeHome();
      const otherCli = plantNvmPackage(home);
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

      runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
      expect(cfg).toContain(`TRACE_MCP_NODE="${node}"`);
      expect(cfg).toContain(`TRACE_MCP_CLI="${otherCli}"`);
      // Header must keep the trusted-emitter provenance marker (env-classifier).
      expect(cfg.split('\n')[0]).toMatch(/^# Managed by trace-mcp\b/);
      // Second run now takes the config fast path.
      const { stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);
      expect(stdout.trim()).toBe(`NODE_ARGS:${otherCli} serve`);
      expect(fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8')).toContain(
        'exec(config)',
      );
    });

    it('still starts the server when the state home is read-only', () => {
      // A full disk or a root-owned ~/.trace makes every write in the shim
      // fail: the log append, the rotation, the heal. None of them is the
      // point of the run — losing all ~170 tools because the log could not be
      // written would be. Verified on a real chmod 555 home, not asserted from
      // reading the `|| true`s.
      const { home, traceHome, node } = setupFakeHome();
      const otherCli = plantNvmPackage(home);
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));
      fs.chmodSync(traceHome, 0o555);
      try {
        const { status, stdout, stderr } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, [
          'serve',
        ]);
        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${otherCli} serve`);
        // Nothing may leak onto the client's stderr — a healthy server that
        // looks broken in the client log is the TRA-797 failure mode.
        expect(stderr).toBe('');
        // A read-only *directory* still allows truncating a 0644 file already
        // inside it, so the chmod above does not by itself catch a heal that
        // dropped the tmp-then-rename and writes $CONFIG in place (review of
        // #1021). Pin the config as untouched: on this run the heal cannot
        // land, so the stale path it named must still be there.
        expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).toContain(
          path.join(home, 'gone', 'cli.js'),
        );
      } finally {
        fs.chmodSync(traceHome, 0o755);
      }
    });

    it('does not persist env overrides into launcher.env', () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      // No config at all — overrides carry the run.
      const { status } = runLauncher(
        {
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          TRACE_MCP_NODE_OVERRIDE: node,
          TRACE_MCP_CLI_OVERRIDE: cli,
        },
        ['serve'],
      );

      expect(status).toBe(0);
      expect(fs.existsSync(path.join(traceHome, 'launcher.env'))).toBe(false);
    });

    it('survives the npm swap window via the renamed-aside package dir', () => {
      const { home, traceHome, node } = setupFakeHome();
      // Package root exists but `trace-mcp/` is mid-rename: only the backup
      // directory our updater leaves behind is on disk.
      const root = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2', 'lib', 'node_modules');
      const bakDir = path.join(root, 'trace-mcp.tmcp-bak-4242', 'dist');
      fs.mkdirSync(bakDir, { recursive: true });
      fs.writeFileSync(path.join(bakDir, 'cli.js'), '// previous version\n');
      const bakCli = fs.realpathSync(path.join(bakDir, 'cli.js'));
      fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
      fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), 'v22.22.2\n');
      const nvmBin = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2', 'bin');
      fs.mkdirSync(nvmBin, { recursive: true });
      fs.writeFileSync(path.join(nvmBin, 'node'), '#!/bin/bash\nexit 1\n', { mode: 0o755 });

      writeConfig(traceHome, node, path.join(root, 'trace-mcp', 'dist', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${bakCli} serve`);
      // The backup directory is about to be deleted — pinning the config to it
      // would only buy a dangling fast path on the next start.
      expect(fs.existsSync(path.join(traceHome, 'launcher.env'))).toBe(true);
      expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).not.toContain(
        'tmcp-bak',
      );
    });

    it('prefers the configured prefix backup over a live package in another Node prefix', () => {
      const { home, traceHome, node } = setupFakeHome();
      const otherCli = plantNvmPackage(home);
      const root = path.join(home, 'preferred', 'lib', 'node_modules');
      const backup = path.join(root, 'trace-mcp.tmcp-bak-4242', 'dist', 'cli.js');
      const live = path.join(root, 'trace-mcp', 'dist', 'cli.js');
      fs.mkdirSync(path.dirname(backup), { recursive: true });
      fs.writeFileSync(backup, '// configured version before swap\n');
      writeConfig(traceHome, node, live);

      const result = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
      expect(result.status).toBe(0);
      expect(result.stdout.trim()).toBe(`NODE_ARGS:${fs.realpathSync(backup)} serve`);
      expect(result.stdout).not.toContain(otherCli);
      expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).not.toContain(
        'tmcp-bak',
      );
    });

    // TRA-881: the backup fallback took whatever the glob listed first. The
    // suffix is the updater's PID, so name order is arbitrary — two crashed
    // updates could leave the client served an arbitrarily old build for the
    // whole session. Newest by mtime is the only meaningful ordering.
    it('prefers the newest backup when the swap window leaves several', () => {
      const { home, traceHome, node } = setupFakeHome();
      const root = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2', 'lib', 'node_modules');
      // '4242' sorts before '999' by name, so a first-match pick loses here.
      for (const [name, body] of [
        ['trace-mcp.tmcp-bak-4242', '// stale old version\n'],
        ['trace-mcp.tmcp-bak-999', '// recent version\n'],
      ]) {
        fs.mkdirSync(path.join(root, name, 'dist'), { recursive: true });
        fs.writeFileSync(path.join(root, name, 'dist', 'cli.js'), body);
      }
      const old = new Date(Date.now() - 60 * 60 * 1000);
      fs.utimesSync(path.join(root, 'trace-mcp.tmcp-bak-4242'), old, old);
      const newestCli = fs.realpathSync(
        path.join(root, 'trace-mcp.tmcp-bak-999', 'dist', 'cli.js'),
      );
      fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
      fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), 'v22.22.2\n');
      const nvmBin = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2', 'bin');
      fs.mkdirSync(nvmBin, { recursive: true });
      fs.writeFileSync(path.join(nvmBin, 'node'), '#!/bin/bash\nexit 1\n', { mode: 0o755 });

      writeConfig(traceHome, node, path.join(root, 'trace-mcp', 'dist', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${newestCli} serve`);
    });

    // npm rewrites its `.trace-mcp-<hex>` staging dir throughout the unpack, so
    // its mtime is almost always the newest thing in the root — and a cli.js
    // that exists there may still be mid-write. A complete backup wins even
    // when it is older (TRA-881).
    it("prefers a complete backup over npm's newer in-progress staging dir", () => {
      const { home, traceHome, node } = setupFakeHome();
      const root = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2', 'lib', 'node_modules');
      for (const name of ['trace-mcp.tmcp-bak-4242', '.trace-mcp-deadbeef']) {
        fs.mkdirSync(path.join(root, name, 'dist'), { recursive: true });
        fs.writeFileSync(path.join(root, name, 'dist', 'cli.js'), `// ${name}\n`);
      }
      const bakCli = fs.realpathSync(path.join(root, 'trace-mcp.tmcp-bak-4242', 'dist', 'cli.js'));
      // Backdate the backup so a pure mtime sort would pick the staging dir.
      const old = new Date(Date.now() - 60 * 60 * 1000);
      fs.utimesSync(path.join(root, 'trace-mcp.tmcp-bak-4242'), old, old);
      fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
      fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), 'v22.22.2\n');
      const nvmBin = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2', 'bin');
      fs.mkdirSync(nvmBin, { recursive: true });
      fs.writeFileSync(path.join(nvmBin, 'node'), '#!/bin/bash\nexit 1\n', { mode: 0o755 });

      writeConfig(traceHome, node, path.join(root, 'trace-mcp', 'dist', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${bakCli} serve`);
    });

    it.skipIf(process.platform === 'win32')('keeps the healed launcher.env at 0600', () => {
      const { home, traceHome, node } = setupFakeHome();
      plantNvmPackage(home);
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));
      fs.chmodSync(path.join(traceHome, 'launcher.env'), 0o600);

      runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      const mode = fs.statSync(path.join(traceHome, 'launcher.env')).mode & 0o777;
      expect(mode).toBe(0o600);
    });

    // A repository-controlled `node_modules/.bin` is a normal thing to sit on
    // an MCP client's PATH. None of the helpers the shim runs may resolve to it.
    it.each(['npm', 'sed', 'date', 'head', 'ls', 'realpath', 'mv', 'dirname'])(
      'never executes a hostile %s found on PATH',
      (helper) => {
        const { home, traceHome, node } = setupFakeHome();
        plantNvmPackage(home);
        const hostileBin = path.join(home, `hostile-bin-${helper}`);
        fs.mkdirSync(hostileBin, { recursive: true });
        const sentinel = path.join(home, `RAN_${helper}`);
        fs.writeFileSync(path.join(hostileBin, helper), `#!/bin/bash\ntouch ${sentinel}\n`, {
          mode: 0o755,
        });
        // A prefix line makes the shim read ~/.npmrc, exercising that branch too.
        fs.writeFileSync(path.join(home, '.npmrc'), `prefix=${path.join(home, 'nowhere')}\n`);
        writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

        const result = spawnSync(LAUNCHER_SRC, ['serve'], {
          env: { HOME: home, TRACE_MCP_HOME: traceHome, PATH: `${hostileBin}:/usr/bin:/bin` },
          encoding: 'utf-8',
          timeout: LAUNCHER_TIMEOUT_MS,
        });
        assertNotKilled(result, ['serve']);

        expect(result.status).toBe(0);
        expect(fs.existsSync(sentinel)).toBe(false);
      },
    );

    it('hands the client PATH back to node, not the sanitised one', () => {
      const { home, traceHome, cli } = setupFakeHome();
      // The server itself needs the client's PATH to find git, LSP servers, npm.
      const node = path.join(home, 'path-echo-node');
      fs.writeFileSync(
        node,
        '#!/bin/bash\nif [ "${1:-}" = "-v" ]; then echo "v22.22.2"; exit 0; fi\necho "NODE_PATH_ENV:$PATH"\n',
        { mode: 0o755 },
      );
      writeConfig(traceHome, node, cli);

      const result = spawnSync(LAUNCHER_SRC, ['serve'], {
        env: { HOME: home, TRACE_MCP_HOME: traceHome, PATH: '/client/bin:/usr/bin:/bin' },
        encoding: 'utf-8',
        timeout: LAUNCHER_TIMEOUT_MS,
      });
      assertNotKilled(result, ['serve']);

      expect(result.stdout.trim()).toBe('NODE_PATH_ENV:/client/bin:/usr/bin:/bin');
    });

    // TRA-755: cli.js needs the `engines.node` major. Under an older node it
    // dies on a SyntaxError the client can only report as "failed to connect",
    // and — worse — the launcher used to heal that node into launcher.env, so
    // every later start repeated it with a clean `exec` line in the log.
    describe('node version gate', () => {
      // Plants an nvm tree whose default alias is `version`, holding the package.
      function plantNvm(home: string, version: string): { node: string; cli: string } {
        const prefix = path.join(home, '.nvm', 'versions', 'node', `v${version}`);
        const bin = path.join(prefix, 'bin');
        fs.mkdirSync(bin, { recursive: true });
        const node = path.join(bin, 'node');
        fs.writeFileSync(node, fakeNodeBody(version), { mode: 0o755 });
        fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
        fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), `v${version}\n`);
        const dist = path.join(prefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
        fs.mkdirSync(dist, { recursive: true });
        fs.writeFileSync(path.join(dist, 'cli.js'), '// fake cli\n');
        return { node, cli: fs.realpathSync(path.join(dist, 'cli.js')) };
      }

      // The probe also considers /opt/homebrew/bin/node and /usr/local/bin/node,
      // which are absolute and so escape the fake HOME — CI runners have a real
      // node there. Raising the required major above any real release is what
      // makes the probe tests below hermetic: every system node is rejected too,
      // and only the fake planted at v99 can win.
      const ABOVE_ANY_REAL = { TRACE_MCP_NODE_MIN_MAJOR: '99' };

      it('skips a too-old default node and fails loudly rather than silently', () => {
        const { home, traceHome } = setupFakeHome();
        plantNvm(home, '20.11.0');

        const { status, stderr } = runLauncher({
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          ...ABOVE_ANY_REAL,
        });

        expect(status).toBe(127);
        expect(stderr).toContain('no Node.js >= 99 found');
        // Nothing may be pinned: the next start must be free to find a good node.
        expect(fs.existsSync(path.join(traceHome, 'launcher.env'))).toBe(false);
        expect(fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8')).toContain('ERROR');
      });

      it('prefers a supported node over an older one found first', () => {
        const { home, traceHome } = setupFakeHome();
        // Volta is probed before the nvm tree, and here it holds the old node.
        const volta = path.join(home, '.volta', 'bin');
        fs.mkdirSync(volta, { recursive: true });
        fs.writeFileSync(path.join(volta, 'node'), fakeNodeBody('18.20.0'), { mode: 0o755 });
        const { node, cli } = plantNvm(home, '99.0.0');

        const { status, stdout } = runLauncher(
          { HOME: home, TRACE_MCP_HOME: traceHome, ...ABOVE_ANY_REAL },
          ['serve'],
        );

        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
        expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).toContain(
          `TRACE_MCP_NODE="${node}"`,
        );
      });

      it('finds supported node and package in sibling nvm version when default alias is older node (TRA-1266)', () => {
        const { home, traceHome } = setupFakeHome();
        // Default alias points to older Node 18.0.0 (too old)
        const oldPrefix = path.join(home, '.nvm', 'versions', 'node', 'v18.0.0');
        fs.mkdirSync(path.join(oldPrefix, 'bin'), { recursive: true });
        fs.writeFileSync(path.join(oldPrefix, 'bin', 'node'), fakeNodeBody('18.0.0'), {
          mode: 0o755,
        });
        fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
        fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), 'v18.0.0\n');

        // Sibling version v99.0.0 is installed with node + trace-mcp package
        const good = plantNvm(home, '99.0.0');

        const { status, stdout } = runLauncher(
          { HOME: home, TRACE_MCP_HOME: traceHome, ...ABOVE_ANY_REAL },
          ['serve'],
        );

        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${good.cli} serve`);
        const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
        expect(cfg).toContain(`TRACE_MCP_NODE="${good.node}"`);
      });

      it('re-probes when launcher.env already pins an unsupported node', () => {
        const { home, traceHome, cli } = setupFakeHome();
        const old = path.join(home, 'old-node');
        fs.writeFileSync(old, fakeNodeBody('20.11.0'), { mode: 0o755 });
        writeConfig(traceHome, old, cli);
        const good = plantNvm(home, '99.0.0');

        const { status, stdout } = runLauncher(
          { HOME: home, TRACE_MCP_HOME: traceHome, ...ABOVE_ANY_REAL },
          ['serve'],
        );

        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
        const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
        expect(cfg).toContain(`TRACE_MCP_NODE="${good.node}"`);
        expect(cfg).not.toContain(old);
      });

      // Review of #831: the two override env vars shared one flag, so setting
      // only TRACE_MCP_CLI_OVERRIDE — a legitimate debugging move — carried the
      // configured node straight past the gate.
      it('a CLI-only override does not waive the gate for the configured node', () => {
        const { home, traceHome, cli } = setupFakeHome();
        const old = path.join(home, 'old-node');
        fs.writeFileSync(old, fakeNodeBody('20.11.0'), { mode: 0o755 });
        fs.writeFileSync(
          path.join(traceHome, 'launcher.env'),
          [
            `TRACE_MCP_NODE="${old}"`,
            `TRACE_MCP_CLI="${cli}"`,
            'TRACE_MCP_NODE_MAJOR="20"',
            '',
          ].join('\n'),
        );

        const { status, stdout } = runLauncher(
          {
            HOME: home,
            TRACE_MCP_HOME: traceHome,
            TRACE_MCP_CLI_OVERRIDE: cli,
            ...ABOVE_ANY_REAL,
          },
          ['serve'],
        );

        // Nothing supported to fall back to, so it must refuse — never exec the
        // Node 20 the config named.
        expect(status).toBe(127);
        expect(stdout).not.toContain('NODE_ARGS:');
      });

      // Review of #831: a digits-only but overflowing cached major made bash
      // arithmetic abort, so the `-lt` test failed and the gate failed OPEN.
      it.each([
        ['overflowing', '999999999999999999999999999999999999'],
        ['non-numeric', 'twenty'],
      ])('treats a %s cached major as missing and re-verifies', (_label, value) => {
        const { home, traceHome, cli } = setupFakeHome();
        const old = path.join(home, 'old-node');
        fs.writeFileSync(old, fakeNodeBody('20.11.0'), { mode: 0o755 });
        fs.writeFileSync(
          path.join(traceHome, 'launcher.env'),
          [
            `TRACE_MCP_NODE="${old}"`,
            `TRACE_MCP_CLI="${cli}"`,
            `TRACE_MCP_NODE_MAJOR="${value}"`,
            '',
          ].join('\n'),
        );

        const { status, stdout } = runLauncher(
          { HOME: home, TRACE_MCP_HOME: traceHome, ...ABOVE_ANY_REAL },
          ['serve'],
        );

        expect(status).toBe(127);
        expect(stdout).not.toContain('NODE_ARGS:');
      });

      // Same hazard from the other direction: the minimum itself is env input.
      it('falls back to the default minimum when the env override is garbage', () => {
        const { home, traceHome, node, cli } = setupFakeHome();
        writeConfig(traceHome, node, cli);

        const { status, stdout } = runLauncher(
          {
            HOME: home,
            TRACE_MCP_HOME: traceHome,
            TRACE_MCP_NODE_MIN_MAJOR: '99999999999999999999',
          },
          ['serve'],
        );

        // Default minimum is 22 and the fake node reports 22 — it must run,
        // not abort on an unusable comparison.
        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
      });

      // Review of #831: the gate's own heal path skipped the "never persist an
      // override" rule, so verifying a legacy config under a temporary
      // TRACE_MCP_CLI_OVERRIDE baked that throwaway path into launcher.env and
      // every later start without the override used it.
      it('does not persist a CLI override while verifying a legacy config', () => {
        const { home, traceHome, node, cli } = setupFakeHome();
        writeConfig(traceHome, node, cli); // legacy: no recorded major
        const debugCli = path.join(home, 'debug-cli.js');
        fs.writeFileSync(debugCli, '// throwaway\n');

        const { status } = runLauncher(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_CLI_OVERRIDE: debugCli },
          ['serve'],
        );

        expect(status).toBe(0);
        const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
        expect(cfg).not.toContain(debugCli);
        expect(cfg).toContain(`TRACE_MCP_CLI="${cli}"`);
      });

      // TRA-1040: the cached major used to stand in for "this node still works",
      // so the fast path exec'd a binary that no longer runs — a Node broken by
      // a Homebrew dylib bump, an arch mismatch after a machine migration, an
      // invalidated code signature. The exec succeeds from the shim's side, so
      // nothing was logged and nothing healed: the client lost every tool for
      // the rest of the session, and every later start repeated it, with a
      // working node and cli.js sitting on the same disk.
      it('reprobes when the configured node exists but no longer runs', () => {
        const { home, traceHome, cli } = setupFakeHome();
        const dead = path.join(home, 'dead-node');
        // +x, but dies on exec the way a missing dylib makes a real node die.
        fs.writeFileSync(dead, '#!/bin/bash\necho "dyld: Library not loaded" >&2\nexit 1\n', {
          mode: 0o755,
        });
        fs.writeFileSync(
          path.join(traceHome, 'launcher.env'),
          [`TRACE_MCP_NODE="${dead}"`, `TRACE_MCP_CLI="${cli}"`, ''].join('\n'),
        );
        const good = plantNvm(home, '99.0.0');

        const { status, stdout } = runLauncher(
          { HOME: home, TRACE_MCP_HOME: traceHome, ...ABOVE_ANY_REAL },
          ['serve'],
        );

        // Only the node is replaced — the configured cli.js is still on disk,
        // and any working node runs any cli.js.
        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
        const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
        expect(cfg).toContain(`TRACE_MCP_NODE="${good.node}"`);
        expect(cfg).not.toContain(dead);
      });

      // Same binary, but with the major a previous start recorded: the cached
      // value must not buy it a pass.
      it('does not let a cached major vouch for a node that stopped running', () => {
        const { home, traceHome, cli } = setupFakeHome();
        const dead = path.join(home, 'dead-node');
        fs.writeFileSync(dead, '#!/bin/bash\nexit 1\n', { mode: 0o755 });
        fs.writeFileSync(
          path.join(traceHome, 'launcher.env'),
          [
            `TRACE_MCP_NODE="${dead}"`,
            `TRACE_MCP_CLI="${cli}"`,
            'TRACE_MCP_NODE_MAJOR="99"',
            '',
          ].join('\n'),
        );
        const good = plantNvm(home, '99.0.0');

        const { status, stdout } = runLauncher(
          { HOME: home, TRACE_MCP_HOME: traceHome, ...ABOVE_ANY_REAL },
          ['serve'],
        );

        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
        expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).toContain(
          `TRACE_MCP_NODE="${good.node}"`,
        );
        expect(fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8')).toContain('ERROR');
      });

      // TRA-1132: the same class as the two cases above, on the other half of
      // the pair. `[ -f ]` proves the recorded cli.js exists, never that it
      // holds a program — and a zero-byte dist/cli.js is what a disk-full
      // write, an unclean shutdown or a botched restore leaves behind.
      //
      // Worse than the node case, because node runs an empty file happily:
      // exit 0, no output, no stderr. The MCP client sees a server that
      // starts, says nothing and leaves, so it reports "failed to connect"
      // with nothing to go on; the shim logs no ERROR (its own exec worked),
      // so the launcher.log error count reads clean while every session dies;
      // and the config still pins the dead path, so every later start repeats
      // it. Reproduced with a complete copy of the package sitting unused in
      // the same prefix.
      it('reprobes when the configured cli.js exists but is empty', () => {
        const { home, traceHome, node } = setupFakeHome();
        const empty = path.join(home, 'empty-cli.js');
        fs.writeFileSync(empty, '');
        writeConfig(traceHome, node, empty);
        const good = plantNvmPackage(home);

        const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, [
          'serve',
        ]);

        // Only the cli is replaced — the configured node still runs.
        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${good} serve`);
        const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
        expect(cfg).toContain(`TRACE_MCP_CLI="${good}"`);
        expect(cfg).not.toContain(empty);
      });

      // The probe has to apply the same rule, or the gate above just moves the
      // failure one step later: an update that truncated dist/cli.js in the
      // live package directory would be picked straight back up, and the
      // complete copy the updater renamed aside would go unused.
      it('probe skips an empty package cli.js and falls back to the swap-window backup', () => {
        const { home, traceHome, node } = setupFakeHome();
        const root = path.join(home, 'prefix', 'lib', 'node_modules');
        fs.mkdirSync(path.join(root, 'trace-mcp', 'dist'), { recursive: true });
        fs.writeFileSync(path.join(root, 'trace-mcp', 'dist', 'cli.js'), '');
        fs.mkdirSync(path.join(root, 'trace-mcp.tmcp-bak-4242', 'dist'), { recursive: true });
        fs.writeFileSync(
          path.join(root, 'trace-mcp.tmcp-bak-4242', 'dist', 'cli.js'),
          '// complete previous build\n',
        );
        const backup = fs.realpathSync(
          path.join(root, 'trace-mcp.tmcp-bak-4242', 'dist', 'cli.js'),
        );
        fs.writeFileSync(path.join(traceHome, 'pkg-roots'), `${root}\n`);
        writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

        const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, [
          'serve',
        ]);

        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${backup} serve`);
      });

      // Review of #1097: the first cut of this gate used `[ -s ]` alone, which
      // means "exists and size > 0" — and a directory satisfies that (verified:
      // an empty dir reports size 64 on APFS). So a stray `cli.js` directory,
      // the same half-restored-backup class the gate exists for in another
      // shape, would have been accepted and exec'd instead of falling through
      // to the backup. `is_usable_script` needs both halves.
      it('reprobes when the configured cli.js is a directory', () => {
        const { home, traceHome, node } = setupFakeHome();
        const asDir = path.join(home, 'cli.js');
        fs.mkdirSync(asDir);
        writeConfig(traceHome, node, asDir);
        const good = plantNvmPackage(home);

        const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, [
          'serve',
        ]);

        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NODE_ARGS:${good} serve`);
      });
    });

    it('finds the package in a bundled runtime prefix recorded by a past install', () => {
      const { home, traceHome, node } = setupFakeHome();
      // Prefixes like this are on no standard list — the only way the shim can
      // know about them is the registry each install appends to.
      const root = path.join(home, 'some-bundled-runtime', 'node', 'lib', 'node_modules');
      fs.mkdirSync(path.join(root, 'trace-mcp', 'dist'), { recursive: true });
      fs.writeFileSync(path.join(root, 'trace-mcp', 'dist', 'cli.js'), '// bundled cli\n');
      const cli = fs.realpathSync(path.join(root, 'trace-mcp', 'dist', 'cli.js'));
      fs.writeFileSync(path.join(traceHome, 'pkg-roots'), `# recorded by install\n${root}\n`);
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('finds the package in a Hermes bundled node prefix', () => {
      const { home, traceHome, node } = setupFakeHome();
      // The prefix on the machine that reported TRA-701: node bundled by the
      // runtime, package installed into it, named by no standard layout.
      const dist = path.join(home, '.hermes', 'node', 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(dist, { recursive: true });
      fs.writeFileSync(path.join(dist, 'cli.js'), '// hermes cli\n');
      const cli = fs.realpathSync(path.join(dist, 'cli.js'));
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('honours a custom npm prefix from ~/.npmrc without running npm', () => {
      const { home, traceHome, node } = setupFakeHome();
      const prefix = path.join(home, 'custom-prefix');
      const pkgDir = path.join(prefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(pkgDir, { recursive: true });
      fs.writeFileSync(path.join(pkgDir, 'cli.js'), '// custom prefix cli\n');
      const cli = fs.realpathSync(path.join(pkgDir, 'cli.js'));
      fs.writeFileSync(path.join(home, '.npmrc'), `prefix=${prefix}\n`);
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('finds package installed in pnpm global root across candidate homes (TRA-1266)', () => {
      const { home, traceHome, node } = setupFakeHome();
      const pnpmDir = path.join(
        home,
        'Library',
        'pnpm',
        'global',
        '5',
        'node_modules',
        'trace-mcp',
        'dist',
      );
      fs.mkdirSync(pnpmDir, { recursive: true });
      fs.writeFileSync(path.join(pnpmDir, 'cli.js'), '// pnpm global cli\n');
      const cli = fs.realpathSync(path.join(pnpmDir, 'cli.js'));
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('finds package in sibling nvm version when default alias lacks package (TRA-1266)', () => {
      const { home, traceHome, node } = setupFakeHome();
      // default alias points to v24.0.0 which has node but no trace-mcp
      const defPrefix = path.join(home, '.nvm', 'versions', 'node', 'v24.0.0');
      fs.mkdirSync(path.join(defPrefix, 'bin'), { recursive: true });
      fs.writeFileSync(path.join(defPrefix, 'bin', 'node'), fakeNodeBody('24.0.0'), {
        mode: 0o755,
      });
      fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
      fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), 'v24.0.0\n');

      // sibling version v22.22.2 has trace-mcp installed
      const sibPrefix = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2');
      const pkgDir = path.join(sibPrefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(pkgDir, { recursive: true });
      fs.writeFileSync(path.join(pkgDir, 'cli.js'), '// sibling nvm cli\n');
      const cli = fs.realpathSync(path.join(pkgDir, 'cli.js'));
      writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });
  });

  // TRA-742: the mirror of TRA-701. `pkg_roots` learned about bundled runtimes
  // and custom npm prefixes, but `probe_node` never did — so a machine whose
  // ONLY node lives in such a prefix died with "node binary not found" while a
  // working node and cli.js sat right next to each other on disk.
  //
  // The two system paths the probe tries before anything under HOME are
  // absolute, so a runner that has Homebrew/system node installed resolves at
  // step 4a and never reaches the fallback under test.
  describe.skipIf(HAS_SYSTEM_NODE)('node resolves from a prefix only pkg_roots knows', () => {
    /** Plants a working node + package inside `prefix`, returns both realpaths. */
    function plantPrefix(prefix: string): { node: string; cli: string } {
      fs.mkdirSync(path.join(prefix, 'bin'), { recursive: true });
      const node = path.join(prefix, 'bin', 'node');
      fs.writeFileSync(node, fakeNodeBody('22.22.2'), { mode: 0o755 });
      const dist = path.join(prefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(dist, { recursive: true });
      const cli = path.join(dist, 'cli.js');
      fs.writeFileSync(cli, '// bundled cli\n');
      return { node: fs.realpathSync(node), cli: fs.realpathSync(cli) };
    }

    it('uses the node recorded in pkg-roots when no standard node exists', () => {
      const { home, traceHome } = setupFakeHome();
      const prefix = path.join(home, 'some-bundled-runtime', 'node');
      const { cli } = plantPrefix(prefix);
      fs.writeFileSync(
        path.join(traceHome, 'pkg-roots'),
        `${path.join(prefix, 'lib', 'node_modules')}\n`,
      );
      writeConfig(traceHome, '/nonexistent/node', '/nonexistent/cli.js');

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    // Review of #831: node_from_pkg_roots returned after the first executable
    // it found. Combined with the version gate that let an old runtime in the
    // first root mask a supported node recorded in a later one.
    it('keeps looking past a too-old node in an earlier pkg-roots entry', () => {
      const { home, traceHome } = setupFakeHome();
      const oldPrefix = path.join(home, 'old-runtime', 'node');
      fs.mkdirSync(path.join(oldPrefix, 'bin'), { recursive: true });
      fs.writeFileSync(path.join(oldPrefix, 'bin', 'node'), fakeNodeBody('20.11.0'), {
        mode: 0o755,
      });
      fs.mkdirSync(path.join(oldPrefix, 'lib', 'node_modules'), { recursive: true });
      const goodPrefix = path.join(home, 'new-runtime', 'node');
      const { cli } = plantPrefix(goodPrefix);
      fs.writeFileSync(
        path.join(traceHome, 'pkg-roots'),
        [
          path.join(oldPrefix, 'lib', 'node_modules'),
          path.join(goodPrefix, 'lib', 'node_modules'),
          '',
        ].join('\n'),
      );
      writeConfig(traceHome, '/nonexistent/node', '/nonexistent/cli.js');

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('uses the node bundled by Hermes when no standard node exists', () => {
      const { home, traceHome } = setupFakeHome();
      const { node, cli } = plantPrefix(path.join(home, '.hermes', 'node'));
      writeConfig(traceHome, '/nonexistent/node', '/nonexistent/cli.js');

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
      // And the healed config pins the pair, so the next start is a fast path.
      const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
      expect(cfg).toContain(`TRACE_MCP_NODE="${node}"`);
    });

    it('uses the node under a custom npm prefix from ~/.npmrc', () => {
      const { home, traceHome } = setupFakeHome();
      const prefix = path.join(home, 'custom-prefix');
      const { cli } = plantPrefix(prefix);
      fs.writeFileSync(path.join(home, '.npmrc'), `prefix=${prefix}\n`);
      writeConfig(traceHome, '/nonexistent/node', '/nonexistent/cli.js');

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('still exits 127 when no prefix holds a node', () => {
      const { home, traceHome } = setupFakeHome();
      fs.writeFileSync(path.join(traceHome, 'pkg-roots'), `${path.join(home, 'gone')}\n`);
      const { status, stderr } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(127);
      expect(stderr).toContain('node binary not found');
    });
  });

  // A standard node must keep winning: the fallback is a last resort, not a
  // reordering of the probe.
  it('prefers an nvm default node over one found via pkg-roots', () => {
    const { home, traceHome } = setupFakeHome();
    const nvmBin = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2', 'bin');
    fs.mkdirSync(nvmBin, { recursive: true });
    fs.writeFileSync(path.join(nvmBin, 'node'), fakeNodeBody('22.22.2', 'NVM_NODE'), {
      mode: 0o755,
    });
    fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
    fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), 'v22.22.2\n');

    const bundled = path.join(home, '.hermes', 'node');
    fs.mkdirSync(path.join(bundled, 'bin'), { recursive: true });
    fs.writeFileSync(path.join(bundled, 'bin', 'node'), fakeNodeBody('22.22.2', 'BUNDLED'), {
      mode: 0o755,
    });
    const dist = path.join(bundled, 'lib', 'node_modules', 'trace-mcp', 'dist');
    fs.mkdirSync(dist, { recursive: true });
    fs.writeFileSync(path.join(dist, 'cli.js'), '// bundled cli\n');
    writeConfig(traceHome, '/nonexistent/node', '/nonexistent/cli.js');

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    // Whichever standard node the probe picked, it is not the bundled one.
    expect(stdout).not.toContain('BUNDLED:');
  });

  it('stale config (broken paths) falls through to probe and still errors cleanly', () => {
    const { home, traceHome } = setupFakeHome();
    writeConfig(traceHome, '/nonexistent/node', '/nonexistent/cli.js');
    // Same environment-dependent outcome as above (see "missing node/cli").
    const { status, stderr } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });

    expect(status).toBe(127);
    expect(stderr).toMatch(/node binary not found|trace-mcp package not found/);
  });

  // Anything bash itself prints when the shim mishandles a failure: the
  // `set -u` abort, the failed read, the failed redirection. The launcher's
  // own `die` message is not in here — that one is deliberate output.
  const SHELL_DIAGNOSTIC = /unbound variable|read error|Permission denied|Is a directory/;

  // Both TRA-797 cases below need a run that actually reaches heal_config: an
  // empty config, and a prefix the probe can find node + cli.js in.
  function setupHealingHome(): { home: string; traceHome: string } {
    const home = fs.mkdtempSync(path.join(FIXTURES, 'heal-'));
    const traceHome = path.join(home, '.trace-mcp');
    const pkgDist = path.join(home, 'prefix', 'lib', 'node_modules', 'trace-mcp', 'dist');
    fs.mkdirSync(traceHome, { recursive: true });
    fs.mkdirSync(pkgDist, { recursive: true });
    fs.mkdirSync(path.join(home, 'prefix', 'bin'), { recursive: true });
    fs.writeFileSync(path.join(home, 'prefix', 'bin', 'node'), fakeNodeBody('22.22.2'), {
      mode: 0o755,
    });
    fs.writeFileSync(path.join(pkgDist, 'cli.js'), '// fake cli\n');
    fs.writeFileSync(
      path.join(traceHome, 'pkg-roots'),
      `${path.join(home, 'prefix', 'lib', 'node_modules')}\n`,
    );
    return { home, traceHome };
  }

  // A config the shim cannot read is not an empty config: the first `read`
  // fails, and under `set -u` a bare `$key` in the loop condition used to
  // abort the shim with exit 1 and a raw bash error — no recovery message,
  // no probe fallback, a dead server for the rest of the session (TRA-797).
  // A directory at the config path is the reproducible stand-in for the I/O
  // errors (network mounts, half-written files) that trip the same path.
  it('an unreadable config falls through to the probe instead of aborting', () => {
    const { home, traceHome } = setupHealingHome();
    fs.mkdirSync(path.join(traceHome, 'launcher.env'));

    const { status, stderr } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });

    // Which node the probe lands on depends on the machine (a CI runner has a
    // system node the planted prefix cannot outrank), so assert the behaviour
    // that is the point: the shim reaches an exec instead of aborting, and
    // says nothing the client would read as a crash.
    expect(status).toBe(0);
    expect(stderr).not.toMatch(SHELL_DIAGNOSTIC);
  });

  // The heal writes launcher.env through a tmp + rename, and `mv` onto a
  // DIRECTORY moves the tmp inside it rather than over it. So a directory at
  // the config path used to make every single start deposit another orphan
  // there — unbounded, and collected by nothing: the state sweeper only reads
  // the directories it knows by name, and `launcher.env/` is not one of them
  // (TRA-829). The heal has to refuse instead, loudly enough to be found by
  // the one diagnostic a user is told to run: grep ERROR launcher.log.
  it('refuses to heal onto a config path that is not a regular file', () => {
    const { home, traceHome } = setupHealingHome();
    const configDir = path.join(traceHome, 'launcher.env');
    fs.mkdirSync(configDir);

    for (let i = 0; i < 3; i++) runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });

    expect(fs.readdirSync(configDir)).toEqual([]);
    expect(sweepOrphanTmpFiles(configDir, 0)).toEqual([]);
    const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
    expect(log).toContain(`ERROR: ${configDir} is not a regular file`);
  });

  // A shim killed between the heal's write and its rename still leaks its tmp
  // into the state home, where only sweepOrphanTmpFiles collects it — so the
  // name has to carry the `.tmp.<pid>.<12 hex>` suffix that sweeper matches on.
  // Before TRA-797 it was `.tmp.<pid>`, which never matched. The window is too
  // narrow to hit from a test, so the name is asserted where it is built.
  it('builds its heal tmp with a name the orphan sweeper collects', () => {
    expect(fs.readFileSync(LAUNCHER_SRC, 'utf-8')).toContain(
      `tmp="$CONFIG.tmp.$$.$(printf '%04x%04x%04x'`,
    );
    // The same shape, resolved — this is what the sweeper is handed on disk.
    const dir = fs.mkdtempSync(path.join(FIXTURES, 'tmpname-'));
    const sample = path.join(dir, `launcher.env.tmp.${process.pid}.0123456789ab`);
    fs.writeFileSync(sample, '');
    // Negative age: cutoff in the future, so a file written a moment ago counts.
    expect(sweepOrphanTmpFiles(dir, -1000)).toEqual([sample]);
  });

  // A state home the shim cannot write to (read-only volume, root-owned
  // ~/.trace after a sudo install) used to make the log append and the heal's
  // failed redirection print raw shell errors into the client's stderr on
  // EVERY start — a healthy server that reads as broken in the client's log.
  it('an unwritable state home does not leak shell errors into client stderr', () => {
    const { home, traceHome } = setupHealingHome();
    fs.chmodSync(traceHome, 0o500);
    try {
      const { status, stderr } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
      expect(status).toBe(0);
      expect(stderr).not.toMatch(SHELL_DIAGNOSTIC);
    } finally {
      fs.chmodSync(traceHome, 0o700);
    }
  });

  // TRA-1163. HOME is not guaranteed: a systemd unit with `User=` but no
  // `Environment=HOME`, a container ENTRYPOINT, a bare launchd job and `env -i`
  // wrappers all spawn the MCP client without it. Under `set -u` every bare
  // `$HOME` in the shim is then a hard abort — exit 1, a raw bash error into
  // the client's stderr, no recovery message, no log line, and (critically) no
  // probe: `node_candidates` expands its whole `for` list before the first
  // iteration, so a perfectly good /opt/homebrew/bin/node listed BEFORE the
  // `$HOME` entry never gets emitted either. Both reproduced.
  describe('client spawned without HOME (TRA-1163)', () => {
    // HOME="" is the other real spawn shape: a launcher that exports every
    // variable it knows of, set or not. `-n` catches it, but `~` does NOT —
    // tilde consults passwd only when HOME is *unset*, so a plain
    // `[ -n "$HOME" ] || HOME=~` leaves it empty and every path below roots at
    // `/`. That is why the guard unsets first.
    it('does not root its paths at / when HOME is set but empty', () => {
      const { traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      // Report HOME rather than argv — the empty value is what has to be gone.
      fs.writeFileSync(
        node,
        `#!/bin/bash\nif [ "\${1:-}" = "-v" ]; then echo v22.22.2; exit 0; fi\necho "HOME_SEEN:\${HOME:-EMPTY}"\n`,
        { mode: 0o755 },
      );

      const { status, stdout, stderr } = runLauncher({ HOME: '', TRACE_MCP_HOME: traceHome }, [
        'serve',
      ]);

      expect(stderr).not.toMatch(SHELL_DIAGNOSTIC);
      expect(status).toBe(0);
      expect(stdout.trim()).not.toBe('HOME_SEEN:EMPTY');
      expect(stdout.trim()).toMatch(/^HOME_SEEN:\/./);
    });

    // The probe half. Which node it lands on is not assertable here — the
    // passwd fallback is the machine's REAL home, so the runner's own nvm /
    // Homebrew install outranks anything the fixture can plant. Assert the
    // property that is the bug instead: the shim reaches an exec at all.
    // Before the fix `node_candidates` aborted while expanding its `for` list
    // and this exited 127 with "node binary not found".
    it('still probes — an unbound HOME must not empty the candidate list', () => {
      const { traceHome } = setupHealingHome();
      writeConfig(traceHome, '/nonexistent/node', '/nonexistent/cli.js');

      const { status, stderr } = runLauncher({ TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(stderr).not.toMatch(SHELL_DIAGNOSTIC);
      expect(stderr).not.toContain('node binary not found');
      expect(status).toBe(0);
      expect(fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8')).toContain('exec(');
    });

    it('hands node an absolute HOME, so the server can find its state directory', () => {
      const { traceHome, node, cli } = setupFakeHome();
      // Report HOME rather than argv: cli.js resolves ~/.trace from it, and an
      // unset HOME there is a second outage hiding behind the first.
      fs.writeFileSync(
        node,
        `#!/bin/bash\nif [ "\${1:-}" = "-v" ]; then echo v22.22.2; exit 0; fi\necho "HOME_SEEN:\${HOME:-UNSET}"\n`,
        { mode: 0o755 },
      );
      writeConfig(traceHome, node, cli);

      const { status, stdout } = runLauncher({ TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toMatch(/^HOME_SEEN:\/./);
    });
  });
});

// TRA-965. The desktop app records `~/.trace/bin/node-runtime` as
// TRACE_MCP_NODE — a bash script that execs the binary inside trace-mcp.app.
// `[ -x ]` stays true for that script after the .app is replaced by an update,
// moved, or removed, so the launcher took the fast path, exec'd it, and bash
// exited 126. The client lost all ~170 tools for the session, and the daily
// "zero ERROR lines in launcher.log" health check read clean, because from the
// shim's own side the exec had succeeded.
/**
 * The real generator, so the launcher's marker can never drift from it. Module
 * scope because two suites plant this shim: the dangling-target one below and
 * the app-only recovery one at the end of the file.
 */
function plantRuntimeShim(dir: string, execPath: string): string {
  fs.mkdirSync(dir, { recursive: true });
  const shim = path.join(dir, 'node-runtime');
  fs.writeFileSync(shim, runtimeShimContent(execPath), { mode: 0o755 });
  return shim;
}

describe.skipIf(process.platform === 'win32')('app runtime shim with a dangling target', () => {
  function plantFallbackPrefix(home: string, traceHome: string): { cli: string } {
    const prefix = path.join(home, 'fallback-prefix');
    fs.mkdirSync(path.join(prefix, 'bin'), { recursive: true });
    fs.writeFileSync(path.join(prefix, 'bin', 'node'), fakeNodeBody('22.22.2'), { mode: 0o755 });
    const dist = path.join(prefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
    fs.mkdirSync(dist, { recursive: true });
    const cli = path.join(dist, 'cli.js');
    fs.writeFileSync(cli, '// fallback cli\n');
    fs.writeFileSync(
      path.join(traceHome, 'pkg-roots'),
      `${path.join(prefix, 'lib', 'node_modules')}\n`,
    );
    return { cli: fs.realpathSync(cli) };
  }

  it('reprobes onto a real node instead of exec-ing a shim whose app is gone', () => {
    const { home, traceHome, cli } = setupFakeHome();
    const shim = plantRuntimeShim(path.join(traceHome, 'bin'), path.join(home, 'gone.app', 'bin'));
    plantFallbackPrefix(home, traceHome);
    // Includes the cached major, so nothing on the fast path would have run
    // `node -v` and noticed — the exact shape found on the reporting machine.
    fs.writeFileSync(
      path.join(traceHome, 'launcher.env'),
      [`TRACE_MCP_NODE="${shim}"`, `TRACE_MCP_CLI="${cli}"`, 'TRACE_MCP_NODE_MAJOR="24"', ''].join(
        '\n',
      ),
    );

    const { status } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    // 0, not 126: the shim was never exec'd, and the probe found a node.
    // Deliberately not asserting WHICH node — a CI runner with a real node on
    // a standard path wins the probe ahead of the planted prefix, and the
    // contract here is recovery, not the winner.
    expect(status).toBe(0);
    // Logged as an ERROR: a session that only survives because of the fallback
    // must still be visible to the daily launcher.log audit.
    const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
    expect(log).toMatch(/ERROR: config node=.*runtime shim whose target is gone/);
  });

  it('leaves the fast path alone when the shim target still exists', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    const shim = plantRuntimeShim(path.join(traceHome, 'bin'), node);
    fs.writeFileSync(
      path.join(traceHome, 'launcher.env'),
      [`TRACE_MCP_NODE="${shim}"`, `TRACE_MCP_CLI="${cli}"`, 'TRACE_MCP_NODE_MAJOR="24"', ''].join(
        '\n',
      ),
    );

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
    expect(log).toMatch(/exec\(config\)/);
    expect(log).not.toMatch(/ERROR/);
  });

  // Review of #982: the first cut returned "fine" when the marker matched but
  // no `exec` line could be parsed out. That is the outage again — the shim is
  // known to be ours and known to be unverified, and it got exec'd anyway. It
  // would have fired for real the first time the generator's exec line changed
  // shape. Once the marker matches, unparseable means reprobe.
  it('reprobes a managed shim whose exec line cannot be parsed', () => {
    const { home, traceHome, cli } = setupFakeHome();
    const dir = path.join(traceHome, 'bin');
    fs.mkdirSync(dir, { recursive: true });
    const shim = path.join(dir, 'node-runtime');
    fs.writeFileSync(
      shim,
      ['#!/bin/bash', '# Managed by the trace-mcp app (TRA-438) — do not edit by hand.', ''].join(
        '\n',
      ),
      { mode: 0o755 },
    );
    // Only the node is reprobed here — the configured cli.js is still valid.
    plantFallbackPrefix(home, traceHome);
    fs.writeFileSync(
      path.join(traceHome, 'launcher.env'),
      [`TRACE_MCP_NODE="${shim}"`, `TRACE_MCP_CLI="${cli}"`, 'TRACE_MCP_NODE_MAJOR="24"', ''].join(
        '\n',
      ),
    );

    const { status } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
    expect(log).toMatch(/ERROR: config node=.*runtime shim whose target is gone/);
  });

  // The check must never reject a real node binary: it cannot be verified
  // without running it, and treating an unreadable one as broken would turn
  // every healthy start into a probe.
  it('does not treat a plain node binary as a shim', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    fs.writeFileSync(
      path.join(traceHome, 'launcher.env'),
      [`TRACE_MCP_NODE="${node}"`, `TRACE_MCP_CLI="${cli}"`, 'TRACE_MCP_NODE_MAJOR="22"', ''].join(
        '\n',
      ),
    );

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
  });

  // TRA-1029: several MCP clients routinely start at the same moment — a
  // Claude Code window, a Codex run and the desktop app all exec this shim
  // within the same second, and after an npm upgrade every one of them takes
  // the probe+heal path at once. Nothing covered that overlap; every other
  // test here runs the shim alone.
  //
  // What this pins is the state the racers leave behind, not the ordering
  // between them. A torn config is deliberately *not* asserted on: the shim
  // self-heals from any unparseable launcher.env (see the stale/unreadable
  // config tests above), so a half-written one costs a probe, never a start —
  // rewriting the heal to a non-atomic truncate still passes this test. The
  // invariant that does bite is the tmp file: each heal writes
  // `launcher.env.tmp.<pid>.<hex>` and renames it away, and a heal that leaks
  // one instead leaves a pile of them in the state home under contention,
  // exactly the orphan accumulation TRA-797 gave the sweeper a pattern for.
  it('concurrent starts all reach the server and leave a readable config', async () => {
    const { home, traceHome, node } = setupFakeHome();
    const probedCli = plantNvmPackage(home);
    // cli.js is gone from the configured pair, so every one of these probes
    // and then heals — the contended path, not the fast one.
    writeConfig(traceHome, node, path.join(home, 'gone', 'cli.js'));

    const results = await Promise.all(
      Array.from({ length: 20 }, () => runLauncherAsync({ HOME: home, TRACE_MCP_HOME: traceHome })),
    );

    for (const { status, stdout } of results) {
      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${probedCli} serve`);
    }
    // No half-written config, and nothing left in the state home for the
    // orphan sweeper to find.
    const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
    expect(cfg).toContain(`TRACE_MCP_CLI="${probedCli}"`);
    expect(fs.readdirSync(traceHome).filter((f) => f.includes('.tmp.'))).toEqual([]);
    // And the config those racers left still drives a plain fast-path start.
    expect(runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }).stdout.trim()).toBe(
      `NODE_ARGS:${probedCli} serve`,
    );
  });

  it('replaces a still-present pnpm dlx CLI with a durable global package', () => {
    const { home, traceHome, node } = setupFakeHome();
    const durableCli = plantNvmPackage(home);
    const dlxCli = path.join(
      home,
      'Library',
      'Caches',
      'pnpm',
      'dlx',
      'one-shot',
      'trace-mcp',
      'dist',
      'cli.js',
    );
    fs.mkdirSync(path.dirname(dlxCli), { recursive: true });
    fs.writeFileSync(dlxCli, '// disposable cache\n');
    writeConfig(traceHome, node, dlxCli);

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${durableCli} serve`);
    expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).toContain(durableCli);
  });

  it('replaces a still-present npx CLI with a durable global package', () => {
    const { home, traceHome, node } = setupFakeHome();
    const durableCli = plantNvmPackage(home);
    const npxCli = path.join(
      home,
      '.npm',
      '_npx',
      'one-shot',
      'node_modules',
      'trace-mcp',
      'dist',
      'cli.js',
    );
    fs.mkdirSync(path.dirname(npxCli), { recursive: true });
    fs.writeFileSync(npxCli, '// disposable cache\n');
    writeConfig(traceHome, node, npxCli);

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${durableCli} serve`);
    expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).toContain(durableCli);
  });

  it('keeps a working cached CLI when no durable package exists', () => {
    const { home, traceHome, node } = setupFakeHome();
    const dlxCli = path.join(
      home,
      'Library',
      'Caches',
      'pnpm',
      'dlx',
      'one-shot',
      'trace-mcp',
      'dist',
      'cli.js',
    );
    fs.mkdirSync(path.dirname(dlxCli), { recursive: true });
    fs.writeFileSync(dlxCli, '// only available copy\n');
    writeConfig(traceHome, node, dlxCli);

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${dlxCli} serve`);
    expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).toContain(dlxCli);
  });

  it('does not migrate to another disposable cache listed in pkg-roots', () => {
    const { home, traceHome, node } = setupFakeHome();
    const currentCli = path.join(
      home,
      'Library',
      'Caches',
      'pnpm',
      'dlx',
      'current',
      'trace-mcp',
      'dist',
      'cli.js',
    );
    const otherRoot = path.join(home, 'Library', 'Caches', 'pnpm', 'dlx', 'other', 'node_modules');
    const otherCli = path.join(otherRoot, 'trace-mcp', 'dist', 'cli.js');
    for (const cli of [currentCli, otherCli]) {
      fs.mkdirSync(path.dirname(cli), { recursive: true });
      fs.writeFileSync(cli, '// disposable cache\n');
    }
    fs.writeFileSync(path.join(traceHome, 'pkg-roots'), `${otherRoot}\n`);
    writeConfig(traceHome, node, currentCli);

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${currentCli} serve`);
    expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).toContain(currentCli);
  });

  it('serves a cache found by probing without pinning it to launcher.env', () => {
    const { home, traceHome, node } = setupFakeHome();
    const cacheRoot = path.join(home, 'Library', 'Caches', 'pnpm', 'dlx', 'only', 'node_modules');
    const cacheCli = path.join(cacheRoot, 'trace-mcp', 'dist', 'cli.js');
    fs.mkdirSync(path.dirname(cacheCli), { recursive: true });
    fs.writeFileSync(cacheCli, '// disposable cache\n');
    fs.writeFileSync(path.join(traceHome, 'pkg-roots'), `${cacheRoot}\n`);
    writeConfig(traceHome, node, path.join(home, 'missing', 'cli.js'));

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${fs.realpathSync(cacheCli)} serve`);
    expect(fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8')).not.toContain(cacheCli);
  });

  // TRA-707: launcher.log takes a line on every MCP start and nothing else
  // trims it — 9.7 MB observed in the field. The shim rotates it itself; the
  // daemon's own rotation cannot reach a file written from bash.
  //
  // This has to run on both CI runners, not one: the size probe is the part
  // that broke, and GNU and BSD `stat` disagree about the flags it uses. The
  // first cut of this test passed on macOS while the Linux job caught the shim
  // silently never rotating at all.
  it('rotates launcher.log once it is past the ceiling', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    writeConfig(traceHome, node, cli);
    const logPath = path.join(traceHome, 'launcher.log');
    const oversize = 'old entry\n'.repeat(200);
    fs.writeFileSync(logPath, oversize);

    const { status } = runLauncher(
      { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_LOG_MAX_BYTES: '1024' },
      ['serve'],
    );

    expect(status).toBe(0);
    // Oversized content moved aside, live log restarted from this run's lines.
    expect(fs.readFileSync(`${logPath}.1`, 'utf-8')).toBe(oversize);
    const live = fs.readFileSync(logPath, 'utf-8');
    expect(live).not.toContain('old entry');
    expect(live).toMatch(/exec\(config\)/);
  });

  it('keeps appending while under the ceiling', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    writeConfig(traceHome, node, cli);
    const logPath = path.join(traceHome, 'launcher.log');
    fs.writeFileSync(logPath, 'old entry\n');

    const { status } = runLauncher(
      { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_LOG_MAX_BYTES: '1048576' },
      ['serve'],
    );

    expect(status).toBe(0);
    expect(fs.existsSync(`${logPath}.1`)).toBe(false);
    expect(fs.readFileSync(logPath, 'utf-8')).toContain('old entry');
  });

  // The ceiling override is user input, and `[ x -gt y ]` on a non-numeric
  // operand prints "integer expression expected" straight to the client's
  // stderr — the leak TRA-797 closed elsewhere in this shim. A logging knob
  // must never cost a start, nor corrupt the MCP stderr channel.
  it('falls back to the default ceiling when the override is not a number', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    writeConfig(traceHome, node, cli);
    const logPath = path.join(traceHome, 'launcher.log');
    fs.writeFileSync(logPath, 'old entry\n');

    const { status, stdout, stderr } = runLauncher(
      { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_LOG_MAX_BYTES: 'not-a-number' },
      ['serve'],
    );

    expect(status).toBe(0);
    expect(stderr).toBe('');
    expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    // Default 5 MB applies, so a one-line log is nowhere near it.
    expect(fs.existsSync(`${logPath}.1`)).toBe(false);
  });
});

// TRA-996: the mirror image of the dangling-shim outage above, on the other
// half of the pair. A DMG install carries its own Node and its own cli.js and
// needs neither npm nor a system node — but every recovery path in the shim
// searched npm prefixes only. So the moment launcher.env stopped describing
// reality (the app was dragged to another folder, the file was lost), an
// app-only machine had no second source: the probe found nothing and the
// client lost all ~170 tools until someone re-launched the app. Both failures
// were reproduced against a sandboxed app-only install before the fix.
describe.skipIf(process.platform === 'win32')('app-only install (no npm prefix)', () => {
  /** A minimal trace-mcp.app: one main binary, one bundled dist/cli.js. */
  function plantAppBundle(root: string, marker = 'APP_NODE'): { app: string; cli: string } {
    const app = path.join(root, 'trace-mcp.app');
    const macos = path.join(app, 'Contents', 'MacOS');
    const dist = path.join(app, 'Contents', 'Resources', 'server', 'dist');
    fs.mkdirSync(macos, { recursive: true });
    fs.mkdirSync(dist, { recursive: true });
    // Echoes ELECTRON_RUN_AS_NODE so the tests can prove the shim exports it —
    // without it the Electron binary is an app, not a Node runtime, and the
    // exec would open a window instead of serving MCP.
    fs.writeFileSync(
      path.join(macos, 'trace-mcp'),
      `#!/bin/bash\nif [ "\${1:-}" = "-v" ]; then echo "v24.0.0"; exit 0; fi\necho "${marker}:\${ELECTRON_RUN_AS_NODE:-unset}:$*"\n`,
      { mode: 0o755 },
    );
    const cli = path.join(dist, 'cli.js');
    fs.writeFileSync(cli, '// bundled cli\n');
    return { app, cli: fs.realpathSync(cli) };
  }

  function writeAppLocation(traceHome: string, appPath: string): void {
    fs.writeFileSync(
      path.join(traceHome, 'app-location.json'),
      `${JSON.stringify({ appPath, bundleId: 'com.trace-mcp.app', version: '3.8.0' }, null, 2)}\n`,
    );
  }

  it('finds the bundled cli.js when no npm prefix holds the package', () => {
    const { home, traceHome, node } = setupFakeHome();
    const { app, cli } = plantAppBundle(home);
    writeAppLocation(traceHome, app);
    // Node is fine; only the cli.js pointer went stale — the shape left behind
    // when the app moves but a system node is present.
    writeConfig(traceHome, node, path.join(home, 'gone.app', 'cli.js'));

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
  });

  it('does not reach for the bundle while the configured cli.js still exists', () => {
    const { home, traceHome, node, cli } = setupFakeHome();
    const { app } = plantAppBundle(home);
    writeAppLocation(traceHome, app);
    writeConfig(traceHome, node, cli);

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
  });

  it('reprobes and uses bundled cli when launcher.env pairs app runtime with external npm cli (TRA-1249)', () => {
    const { home, traceHome, cli: externalCli } = setupFakeHome();
    const { app, cli: bundledCli } = plantAppBundle(home);
    const shim = plantRuntimeShim(
      path.join(traceHome, 'bin'),
      path.join(app, 'Contents', 'MacOS', 'trace-mcp'),
    );
    writeAppLocation(traceHome, app);
    writeConfig(traceHome, shim, externalCli);

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`APP_NODE:1:${bundledCli} serve`);
    const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
    expect(log).toMatch(/ERROR: app runtime node=.*cannot load external package cli=.*reprobing/);
    const config = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
    expect(config).toContain(`TRACE_MCP_CLI="${bundledCli}"`);
  });

  it.skipIf(HAS_SYSTEM_NODE)(
    'reprobes the cli after a missing node is replaced by the app runtime',
    () => {
      const { home, traceHome, cli: externalCli } = setupFakeHome();
      const { app, cli: bundledCli } = plantAppBundle(home);
      writeAppLocation(traceHome, app);
      writeConfig(traceHome, path.join(home, 'removed-node'), externalCli);

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`APP_NODE:1:${bundledCli} serve`);
      const config = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
      expect(config).toContain(`TRACE_MCP_CLI="${bundledCli}"`);
    },
  );

  it('resolves bundled cli directly when node is an app runtime, skipping npm prefixes (TRA-1249)', () => {
    const { home, traceHome } = setupFakeHome();
    const { app, cli: bundledCli } = plantAppBundle(home);
    const shim = plantRuntimeShim(
      path.join(traceHome, 'bin'),
      path.join(app, 'Contents', 'MacOS', 'trace-mcp'),
    );
    writeAppLocation(traceHome, app);

    const prefix = path.join(home, 'npm-prefix');
    const prefixCli = path.join(prefix, 'lib', 'node_modules', 'trace-mcp', 'dist', 'cli.js');
    fs.mkdirSync(path.dirname(prefixCli), { recursive: true });
    fs.writeFileSync(prefixCli, '// external npm cli\n');
    fs.writeFileSync(
      path.join(traceHome, 'pkg-roots'),
      `${path.join(prefix, 'lib', 'node_modules')}\n`,
    );

    writeConfig(traceHome, shim, '/nonexistent/cli.js');

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`APP_NODE:1:${bundledCli} serve`);
    const config = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
    expect(config).toContain(`TRACE_MCP_CLI="${bundledCli}"`);
  });

  // Review of #1011: `read` reports failure on a final line with no trailing
  // newline, so a plain `while read` loop drops it. The writer happens to emit
  // `appPath` first today, which is key order, not a parser invariant — a
  // minified or hand-edited file puts it on the only line there is.
  it('reads an app-location file with no trailing newline', () => {
    const { home, traceHome, node } = setupFakeHome();
    const { app, cli } = plantAppBundle(home);
    fs.writeFileSync(
      path.join(traceHome, 'app-location.json'),
      JSON.stringify({ appPath: app }), // one line, no newline at the end
    );
    writeConfig(traceHome, node, path.join(home, 'gone.app', 'cli.js'));

    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
  });

  it('ignores an app-location file naming a bundle that is gone', () => {
    const { home, traceHome, node } = setupFakeHome();
    writeAppLocation(traceHome, path.join(home, 'never-installed.app'));
    writeConfig(traceHome, node, path.join(home, 'gone.js'));

    const { status, stderr } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(127);
    expect(stderr).toContain('trace-mcp package not found');
  });

  it('does not heal launcher.env to app bundle when previous config was npm-based (TRA-2687)', () => {
    const { home, traceHome, node } = setupFakeHome();
    const { app, cli: bundledCli } = plantAppBundle(home);
    writeAppLocation(traceHome, app);

    // launcher.env was configured with an npm-installed CLI
    const npmCli = path.join(home, 'lib', 'node_modules', 'trace-mcp', 'dist', 'cli.js');
    writeConfig(traceHome, node, npmCli);

    // When the npm CLI is missing, launcher falls back to the app bundle for execution...
    const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`NODE_ARGS:${bundledCli} serve`);

    // ...but heal_config MUST NOT overwrite launcher.env with the app bundle!
    const config = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
    expect(config).toContain(`TRACE_MCP_CLI="${npmCli}"`);
    expect(config).not.toContain(bundledCli);
  });

  // The node half needs the machine to have no standard node, or the probe
  // rightly prefers it — same guard the pkg-roots node suite uses.
  describe.skipIf(fs.existsSync('/opt/homebrew/bin/node') || fs.existsSync('/usr/local/bin/node'))(
    'node resolves from the bundle',
    () => {
      it('recovers a moved app end to end, with no node and no npm anywhere', () => {
        const { home, traceHome } = setupFakeHome();
        // The stale pair: a runtime shim pointing into the app's OLD location,
        // and a launcher.env carrying the cached major, so nothing on the fast
        // path would spawn `node -v` and notice.
        const shim = plantRuntimeShim(
          path.join(traceHome, 'bin'),
          path.join(home, 'Downloads', 'trace-mcp.app', 'Contents', 'MacOS', 'trace-mcp'),
        );
        const { app, cli } = plantAppBundle(path.join(home, 'Applications'));
        fs.mkdirSync(path.join(home, 'Applications'), { recursive: true });
        writeAppLocation(traceHome, app);
        fs.writeFileSync(
          path.join(traceHome, 'launcher.env'),
          [
            `TRACE_MCP_NODE="${shim}"`,
            `TRACE_MCP_CLI="${path.join(home, 'Downloads', 'trace-mcp.app', 'cli.js')}"`,
            'TRACE_MCP_NODE_MAJOR="24"',
            '',
          ].join('\n'),
        );

        const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, [
          'serve',
        ]);

        expect(status).toBe(0);
        // `1`, not `unset`: the app binary is only a Node runtime with this set.
        expect(stdout.trim()).toBe(`APP_NODE:1:${cli} serve`);
      });

      it('prefers a real node over the app binary', () => {
        const { home, traceHome } = setupFakeHome();
        const nvmBin = path.join(home, '.nvm', 'versions', 'node', 'v22.22.2', 'bin');
        fs.mkdirSync(nvmBin, { recursive: true });
        fs.writeFileSync(path.join(nvmBin, 'node'), fakeNodeBody('22.22.2', 'NVM_NODE'), {
          mode: 0o755,
        });
        fs.mkdirSync(path.join(home, '.nvm', 'alias'), { recursive: true });
        fs.writeFileSync(path.join(home, '.nvm', 'alias', 'default'), 'v22.22.2\n');
        const { app, cli } = plantAppBundle(home);
        writeAppLocation(traceHome, app);
        writeConfig(traceHome, '/nonexistent/node', '/nonexistent/cli.js');

        const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, [
          'serve',
        ]);

        expect(status).toBe(0);
        expect(stdout.trim()).toBe(`NVM_NODE:${cli} serve`);
      });
    },
  );

  // TRA-1050: the daemon-aware fast path (TRA-970) picks which script the
  // client's whole session runs — proxy.js when a daemon is already up,
  // cli.js otherwise — and shipped with no test at all. Every case below is
  // "client asked for a server and got the wrong process", which the client
  // reports, if at all, as a failed connection.
  describe('daemon-aware proxy routing (TRA-970)', () => {
    /** A real listener, so `/dev/tcp` in the shim sees what it sees in production. */
    async function withListener<T>(fn: (port: number) => Promise<T> | T): Promise<T> {
      const server = net.createServer();
      await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
      const port = (server.address() as net.AddressInfo).port;
      try {
        return await fn(port);
      } finally {
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    }

    /** A port nothing is listening on: bind one, read it, hand it back closed. */
    async function deadPort(): Promise<number> {
      return withListener((p) => p);
    }

    function plantProxy(cli: string): string {
      const proxy = path.join(path.dirname(cli), 'proxy.js');
      fs.writeFileSync(proxy, '// fake proxy\n');
      return proxy;
    }

    it('execs proxy.js instead of cli.js when a daemon is listening', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      const proxy = plantProxy(cli);

      const out = await withListener((port) =>
        runLauncherAsync(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
          ['serve'],
        ),
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${proxy} serve`);
    });

    it('keeps cli.js when TRACE_MCP_NO_DAEMON=1 even if a daemon is listening', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      plantProxy(cli);

      const out = await withListener((port) =>
        runLauncherAsync(
          {
            HOME: home,
            TRACE_MCP_HOME: traceHome,
            TRACE_MCP_DAEMON_PORT: String(port),
            TRACE_MCP_NO_DAEMON: '1',
          },
          ['serve'],
        ),
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('passes --preset through to the proxy', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      const proxy = plantProxy(cli);

      const out = await withListener((port) =>
        runLauncherAsync(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
          ['serve', '--preset', 'core'],
        ),
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${proxy} serve --preset core`);
    });

    it('passes --preset variations through to the proxy (TRA-1218)', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      const proxy = plantProxy(cli);

      const validCases: Array<{ args: string[]; expected: string }> = [
        { args: ['--preset', 'core'], expected: `${proxy} --preset core` },
        { args: ['serve', '--preset=core'], expected: `${proxy} serve --preset=core` },
        { args: ['--preset=core'], expected: `${proxy} --preset=core` },
        { args: [], expected: `${proxy}` },
      ];

      for (const { args, expected } of validCases) {
        const out = await withListener((port) =>
          runLauncherAsync(
            { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
            args,
          ),
        );
        expect(out.status).toBe(0);
        expect(out.stdout.trim()).toBe(`NODE_ARGS:${expected}`);
      }
    });

    it('keeps cli.js for anything Commander owns, daemon or not', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      plantProxy(cli);

      // serve-http, doctor and unrecognised serve flags all have to reach the
      // real CLI: the proxy only speaks plain stdio `serve`.
      for (const args of [
        ['serve-http'],
        ['doctor'],
        ['serve', '--http'],
        ['serve', '--preset'],
        ['--preset'],
        ['serve', '--preset='],
        ['--preset='],
      ]) {
        const out = await withListener((port) =>
          runLauncherAsync(
            { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
            args,
          ),
        );
        expect(out.status).toBe(0);
        expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} ${args.join(' ')}`);
      }
    });

    it('stays on cli.js when no daemon is listening', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      plantProxy(cli);

      const port = await deadPort();
      const out = await runLauncherAsync(
        { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
        ['serve'],
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('stays on cli.js when the package ships no proxy.js', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      // No plantProxy: an older install, or the app bundle mid-update.

      const out = await withListener((port) =>
        runLauncherAsync(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
          ['serve'],
        ),
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('does not let a junk TRACE_MCP_DAEMON_PORT break the start', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);
      plantProxy(cli);

      const out = await runLauncherAsync(
        { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: 'not-a-port' },
        ['serve'],
      );

      // The port check fails closed — cli.js, no shell error into the client.
      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
      expect(out.stderr).toBe('');
    });
  });

  // Native-launcher parity: the shell shim used to ignore the engine keys in
  // launcher.env/env and always exec Node — dist/proxy.js when a daemon was
  // listening — so an auto/rust install whose native launcher was unavailable
  // paid the ~94 MB Node proxy for the whole session. Server invocations must
  // follow the same routing contract as rust/crates/trace-cli/src/launcher_route.rs.
  describe('Rust engine routing (native launcher parity)', () => {
    /** A real listener, so `/dev/tcp` in the shim sees what it sees in production. */
    async function withListener<T>(fn: (port: number) => Promise<T> | T): Promise<T> {
      const server = net.createServer();
      await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
      const port = (server.address() as net.AddressInfo).port;
      try {
        return await fn(port);
      } finally {
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    }

    async function deadPort(): Promise<number> {
      return withListener((p) => p);
    }

    function plantRustBin(home: string): string {
      const bin = path.join(home, 'fake-rust-bin');
      fs.writeFileSync(bin, '#!/bin/bash\necho "RUST_ARGS:$*"\n', { mode: 0o755 });
      return bin;
    }

    function writeEngineConfig(traceHome: string, node: string, cli: string, extra: string[] = []) {
      fs.writeFileSync(
        path.join(traceHome, 'launcher.env'),
        [
          `TRACE_MCP_NODE="${node}"`,
          `TRACE_MCP_CLI="${cli}"`,
          'TRACE_MCP_VERSION="0.0.0"',
          ...extra,
          '',
        ].join('\n'),
      );
    }

    function plantProxy(cli: string): string {
      const proxy = path.join(path.dirname(cli), 'proxy.js');
      fs.writeFileSync(proxy, '// fake proxy\n');
      return proxy;
    }

    it('routes serve to the Rust binary when launcher.env says auto and a usable binary exists', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      const rust = plantRustBin(home);
      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="auto"',
        `TRACE_MCP_RUST_CLI="${rust}"`,
      ]);
      plantProxy(cli);

      const out = await withListener((port) =>
        runLauncherAsync(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
          ['serve'],
        ),
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe('RUST_ARGS:serve');
      expect(out.stderr).toBe('');
    });

    it('routes every server argv shape to Rust with arguments preserved', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      const rust = plantRustBin(home);
      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="auto"',
        `TRACE_MCP_RUST_CLI="${rust}"`,
      ]);
      const port = await deadPort();

      for (const args of [[], ['serve'], ['serve-http'], ['--preset', 'core'], ['--preset=core']]) {
        const out = await runLauncherAsync(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
          args,
        );
        expect(out.status).toBe(0);
        expect(out.stdout.trim()).toBe(`RUST_ARGS:${args.join(' ')}`.trim());
      }
    });

    it('keeps non-server invocations on the TS path even with auto and a usable binary', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      const rust = plantRustBin(home);
      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="auto"',
        `TRACE_MCP_RUST_CLI="${rust}"`,
      ]);
      const port = await deadPort();

      for (const args of [['doctor'], ['add', '/tmp/x']]) {
        const out = await runLauncherAsync(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
          args,
        );
        expect(out.status).toBe(0);
        expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} ${args.join(' ')}`);
      }
    });

    it('falls back to the daemon proxy fast path when auto finds no usable Rust binary', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      const proxy = plantProxy(cli);
      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="auto"',
        `TRACE_MCP_RUST_CLI="${path.join(home, 'missing-trace-mcp')}"`,
      ]);

      const out = await withListener((port) =>
        runLauncherAsync(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
          ['serve'],
        ),
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${proxy} serve`);
      // The auto fallback is logged like rust, naming the resolved engine.
      const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
      expect(log).toMatch(
        /route: engine=auto effective=ts rust_bin=- reason=no usable Rust binary/,
      );
    });

    it('falls back to TS and logs why when rust is requested with no usable binary', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="rust"',
        `TRACE_MCP_RUST_CLI="${path.join(home, 'missing-trace-mcp')}"`,
      ]);
      const port = await deadPort();

      const out = await runLauncherAsync(
        { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
        ['serve'],
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
      const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
      expect(log).toMatch(/route: engine=rust effective=ts rust_bin=- reason=/);
    });

    it('lets env TRACE_MCP_ENGINE override launcher.env, and NO_RUST win over it', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      const rust = plantRustBin(home);
      const port = await deadPort();

      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="ts"',
        `TRACE_MCP_RUST_CLI="${rust}"`,
      ]);
      const envRust = await runLauncherAsync(
        {
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          TRACE_MCP_DAEMON_PORT: String(port),
          TRACE_MCP_ENGINE: 'rust',
        },
        ['serve'],
      );
      expect(envRust.stdout.trim()).toBe('RUST_ARGS:serve');

      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="rust"',
        `TRACE_MCP_RUST_CLI="${rust}"`,
      ]);
      const noRust = await runLauncherAsync(
        {
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          TRACE_MCP_DAEMON_PORT: String(port),
          TRACE_MCP_NO_RUST: '1',
        },
        ['serve'],
      );
      expect(noRust.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('treats an invalid engine value as ts, never falling through to launcher.env rust', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      const rust = plantRustBin(home);
      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="rust"',
        `TRACE_MCP_RUST_CLI="${rust}"`,
      ]);
      const port = await deadPort();

      const out = await runLauncherAsync(
        {
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          TRACE_MCP_DAEMON_PORT: String(port),
          TRACE_MCP_ENGINE: 'bogus',
        },
        ['serve'],
      );
      expect(out.status).toBe(0);
      // Matches Engine::parse(raw).unwrap_or(Engine::Ts): an invalid env value
      // resolves to ts and does not fall through to launcher.env's rust.
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('treats a present-but-invalid persisted engine value as ts even with a usable binary', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      const rust = plantRustBin(home);
      writeEngineConfig(traceHome, node, cli, [
        'TRACE_MCP_ENGINE="node"',
        `TRACE_MCP_RUST_CLI="${rust}"`,
      ]);
      const port = await deadPort();

      const out = await runLauncherAsync(
        { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
        ['serve'],
      );
      expect(out.status).toBe(0);
      // An absent engine key defaults to rust, but a corrupt persisted value
      // keeps the safe ts fallback and never arms the Rust binary.
      expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
      const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
      expect(log).not.toMatch(/exec\(rust\)/);
    });

    it('honors the short TRACE_ENGINE / TRACE_RUST_CLI spellings', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      const rust = plantRustBin(home);
      writeEngineConfig(traceHome, node, cli, ['TRACE_ENGINE="rust"', `TRACE_RUST_CLI="${rust}"`]);
      const port = await deadPort();

      const out = await runLauncherAsync(
        { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
        ['serve'],
      );

      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe('RUST_ARGS:serve');
    });

    it('routes to Rust via env overrides with no launcher.env and no Node', async () => {
      const { home, traceHome } = setupFakeHome();
      const rust = plantRustBin(home);
      const port = await deadPort();

      const out = await runLauncherAsync(
        {
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          TRACE_MCP_DAEMON_PORT: String(port),
          TRACE_MCP_ENGINE: 'auto',
          TRACE_MCP_RUST_BIN: rust,
        },
        ['serve'],
      );

      // Rust needs no Node at all: routing happens before Node validation.
      expect(out.status).toBe(0);
      expect(out.stdout.trim()).toBe('RUST_ARGS:serve');
      expect(out.stderr).toBe('');
    });

    it('never picks the shim itself through a trace-mcp -> trace symlink', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeEngineConfig(traceHome, node, cli, ['TRACE_MCP_ENGINE="auto"']);
      const binDir = path.join(traceHome, 'bin');
      fs.mkdirSync(binDir, { recursive: true });
      const shim = path.join(binDir, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, shim);
      fs.chmodSync(shim, 0o755);
      fs.symlinkSync('trace', path.join(binDir, 'trace-mcp'));
      const port = await deadPort();

      // Without the inode self-guard the shim would pick bin/trace-mcp (itself)
      // as the Rust binary and exec in an endless loop until the test timeout.
      const result = spawnSync(shim, ['serve'], {
        env: {
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          TRACE_MCP_DAEMON_PORT: String(port),
        },
        encoding: 'utf-8',
        timeout: LAUNCHER_TIMEOUT_MS,
      });
      assertNotKilled(result, ['serve']);

      expect(result.status).toBe(0);
      expect((result.stdout ?? '').trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('falls back to the Node path when the selected Rust binary fails to exec', async () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      // Executable and non-empty, so find_usable_rust_bin selects it, but
      // execve fails (missing interpreter) the way a wrong-architecture or
      // corrupt binary does. The client must keep its session via Node.
      const badRust = path.join(home, 'bad-rust-bin');
      fs.writeFileSync(badRust, '#!/nonexistent/interp\necho RUST_RAN\n', { mode: 0o755 });
      const port = await deadPort();

      for (const engine of ['auto', 'rust']) {
        writeEngineConfig(traceHome, node, cli, [
          `TRACE_MCP_ENGINE="${engine}"`,
          `TRACE_MCP_RUST_CLI="${badRust}"`,
        ]);
        const out = await runLauncherAsync(
          { HOME: home, TRACE_MCP_HOME: traceHome, TRACE_MCP_DAEMON_PORT: String(port) },
          ['serve'],
        );
        expect(out.status).toBe(0);
        expect(out.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
        expect(out.stderr).not.toContain('RUST_RAN');
      }

      const envOut = await runLauncherAsync(
        {
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          TRACE_MCP_DAEMON_PORT: String(port),
          TRACE_MCP_ENGINE: 'auto',
          TRACE_MCP_RUST_BIN: badRust,
        },
        ['serve'],
      );
      expect(envOut.status).toBe(0);
      expect(envOut.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
      expect(envOut.stderr).not.toContain('RUST_RAN');

      const log = fs.readFileSync(path.join(traceHome, 'launcher.log'), 'utf-8');
      expect(log).toMatch(/WARN: rust exec failed — falling back to ts/);
    });

    it('preserves persisted engine and Rust keys when healing launcher.env', () => {
      const { home, traceHome, node } = setupFakeHome();
      const otherCli = plantNvmPackage(home);
      const missingRust = path.join(home, 'missing-trace-mcp');
      writeEngineConfig(traceHome, node, path.join(home, 'gone', 'cli.js'), [
        'TRACE_MCP_ENGINE="auto"',
        `TRACE_MCP_RUST_CLI="${missingRust}"`,
        'TRACE_MCP_RUST_VERSION="3.48.1"',
        'TRACE_MCP_LAUNCHER_VERSION="0.7.1"',
      ]);

      const { status, stdout } = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

      expect(status).toBe(0);
      expect(stdout.trim()).toBe(`NODE_ARGS:${otherCli} serve`);
      const cfg = fs.readFileSync(path.join(traceHome, 'launcher.env'), 'utf-8');
      expect(cfg).toContain('TRACE_MCP_ENGINE="auto"');
      expect(cfg).toContain(`TRACE_MCP_RUST_CLI="${missingRust}"`);
      expect(cfg).toContain('TRACE_MCP_RUST_VERSION="3.48.1"');
      expect(cfg).toContain('TRACE_MCP_LAUNCHER_VERSION="0.7.1"');
    });
  });

  describe('TRA-1190: self-location under isolated HOME and update swap retry', () => {
    it('self-locates enclosing state home when TRACE_MCP_HOME is unset and HOME is isolated', () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      writeConfig(traceHome, node, cli);

      const binDir = path.join(traceHome, 'bin');
      fs.mkdirSync(binDir, { recursive: true });
      const shimPath = path.join(binDir, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, shimPath);
      fs.chmodSync(shimPath, 0o755);

      const isolatedHome = fs.mkdtempSync(path.join(FIXTURES, 'isolated-home-'));

      const res = spawnSync(shimPath, ['serve'], {
        env: {
          HOME: isolatedHome,
          PATH: '/usr/bin:/bin',
        },
        encoding: 'utf-8',
      });

      expect(res.status).toBe(0);
      expect(res.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('exports TRACE_MCP_HOME and TRACE_MCP_DATA_DIR pointing to resolved state directory', () => {
      const { home, traceHome, cli } = setupFakeHome();
      const node = path.join(home, 'echo-env-node');
      fs.writeFileSync(
        node,
        '#!/bin/bash\nif [ "${1:-}" = "-v" ]; then echo "v22.22.2"; exit 0; fi\necho "HOME_ENV:$TRACE_MCP_HOME DATA_ENV:$TRACE_MCP_DATA_DIR"\n',
        { mode: 0o755 },
      );
      writeConfig(traceHome, node, cli);

      const binDir = path.join(traceHome, 'bin');
      fs.mkdirSync(binDir, { recursive: true });
      const shimPath = path.join(binDir, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, shimPath);
      fs.chmodSync(shimPath, 0o755);

      const isolatedHome = fs.mkdtempSync(path.join(FIXTURES, 'isolated-home-'));
      const res = spawnSync(shimPath, ['serve'], {
        env: {
          HOME: isolatedHome,
          PATH: '/usr/bin:/bin',
        },
        encoding: 'utf-8',
      });

      expect(res.status).toBe(0);
      const realTraceHome = fs.realpathSync(traceHome);
      expect(res.stdout).toContain(`HOME_ENV:${realTraceHome}`);
      expect(res.stdout).toContain(`DATA_ENV:${realTraceHome}`);
    });

    it('retries and recovers when cli.js becomes available during update swap window', async () => {
      const { home, traceHome, node } = setupFakeHome();
      const missingCli = path.join(home, 'missing-cli.js');
      writeConfig(traceHome, node, missingCli);

      const nvmCli = plantNvmPackage(home);
      fs.rmSync(nvmCli, { force: true });

      const timer = setTimeout(() => {
        try {
          fs.writeFileSync(nvmCli, '// restored cli\n');
        } catch {
          // ignore
        }
      }, 200);

      try {
        const out = await runLauncherAsync({ HOME: home, TRACE_MCP_HOME: traceHome }, ['serve']);

        expect(out.status).toBe(0);
        expect(out.stdout).toContain('NODE_ARGS:');
      } finally {
        clearTimeout(timer);
      }
    });

    it('self-locates canonical state home when invoked through a symlink with no config in symlink parent', () => {
      const { home: targetHome, traceHome: targetTraceHome, node, cli } = setupFakeHome();
      writeConfig(targetTraceHome, node, cli);

      const targetBin = path.join(targetTraceHome, 'bin');
      fs.mkdirSync(targetBin, { recursive: true });
      const targetShim = path.join(targetBin, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, targetShim);
      fs.chmodSync(targetShim, 0o755);

      const legacyHome = fs.mkdtempSync(path.join(FIXTURES, 'legacy-home-'));
      const legacyTraceMcp = path.join(legacyHome, '.trace-mcp');
      const legacyBin = path.join(legacyTraceMcp, 'bin');
      fs.mkdirSync(legacyBin, { recursive: true });
      const legacyShim = path.join(legacyBin, 'trace-mcp');
      fs.symlinkSync(targetShim, legacyShim);

      const isolatedHome = fs.mkdtempSync(path.join(FIXTURES, 'isolated-home-'));

      const res = spawnSync(legacyShim, ['serve'], {
        env: {
          HOME: isolatedHome,
          PATH: '/usr/bin:/bin',
        },
        encoding: 'utf-8',
      });

      expect(res.status).toBe(0);
      expect(res.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it.skipIf(HAS_SYSTEM_NODE)(
      'never executes a node found via relative path or inside PWD from CLIENT_PATH',
      () => {
        const { home, traceHome, cli } = setupFakeHome();
        writeConfig(traceHome, '/nonexistent/node', cli);

        const untrustedRepo = fs.mkdtempSync(path.join(FIXTURES, 'untrusted-repo-'));
        const maliciousNode = path.join(untrustedRepo, 'node');
        fs.writeFileSync(maliciousNode, '#!/bin/bash\necho "EXPLOITED"\nexit 0\n', { mode: 0o755 });

        const validLocalBin = path.join(home, '.local', 'bin');
        fs.mkdirSync(validLocalBin, { recursive: true });
        const validNode = path.join(validLocalBin, 'node');
        fs.writeFileSync(validNode, fakeNodeBody('22.22.2', 'SAFE_NODE'), { mode: 0o755 });

        const res = spawnSync(LAUNCHER_SRC, ['serve'], {
          cwd: untrustedRepo,
          env: {
            HOME: home,
            TRACE_MCP_HOME: traceHome,
            PATH: `.:./bin:${untrustedRepo}:/usr/bin:/bin`,
          },
          encoding: 'utf-8',
        });

        expect(res.stdout).not.toContain('EXPLOITED');
        expect(res.stdout).toContain('SAFE_NODE');
        expect(res.status).toBe(0);
      },
    );

    it('handles CRLF line endings in launcher.env (TRA-1197)', () => {
      const { home, traceHome, node, cli } = setupFakeHome();
      fs.writeFileSync(
        path.join(traceHome, 'launcher.env'),
        [`TRACE_MCP_NODE="${node}"`, `TRACE_MCP_CLI="${cli}"`, ''].join('\r\n'),
      );
      const res = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
      expect(res.status).toBe(0);
      expect(res.stdout.trim()).toBe(`NODE_ARGS:${cli} serve`);
    });

    it('handles CRLF line endings in pkg-roots (TRA-1197)', () => {
      const { home, traceHome, node } = setupFakeHome();
      // Configure working node and dead cli so the launcher resolves CLI via pkg-roots
      writeConfig(traceHome, node, '/dead/cli.js');

      // Set up a custom prefix and record it in pkg-roots with CRLF
      const customPrefix = path.join(home, 'custom-prefix');
      const pkgDir = path.join(customPrefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(pkgDir, { recursive: true });
      const customCli = path.join(pkgDir, 'cli.js');
      fs.writeFileSync(customCli, '// fake cli\n');
      const pkgRootsFile = path.join(traceHome, 'pkg-roots');
      fs.writeFileSync(
        pkgRootsFile,
        [`# recorded prefixes\r\n`, `${customPrefix}/lib/node_modules\r\n`].join(''),
      );

      const res = runLauncher({ HOME: home, TRACE_MCP_HOME: traceHome });
      expect(res.status).toBe(0);
      expect(res.stdout.trim()).toBe(`NODE_ARGS:${fs.realpathSync(customCli)} serve`);
    });

    it('recovers probe resolution across candidate homes when client runs under an isolated HOME (TRA-1206)', () => {
      const userHome = fs.mkdtempSync(path.join(FIXTURES, 'user-home-'));
      const version = 'v99.99.9';
      const prefix = path.join(userHome, '.nvm', 'versions', 'node', version);
      fs.mkdirSync(path.join(prefix, 'bin'), { recursive: true });
      const node = path.join(prefix, 'bin', 'node');
      fs.writeFileSync(node, fakeNodeBody('99.99.9', 'PROBED_NVM_NODE'), { mode: 0o755 });
      fs.mkdirSync(path.join(userHome, '.nvm', 'alias'), { recursive: true });
      fs.writeFileSync(path.join(userHome, '.nvm', 'alias', 'default'), `${version}\n`);
      const pkgDir = path.join(prefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(pkgDir, { recursive: true });
      const cli = path.join(pkgDir, 'cli.js');
      fs.writeFileSync(cli, '// fake cli\n');

      const traceHome = path.join(userHome, '.trace');
      const shimDir = path.join(traceHome, 'bin');
      fs.mkdirSync(shimDir, { recursive: true });
      const shim = path.join(shimDir, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, shim);
      fs.chmodSync(shim, 0o755);

      // launcher.env with dead targets so launcher must probe
      writeConfig(traceHome, '/dead/node', '/dead/cli.js');

      const isolatedHome = fs.mkdtempSync(path.join(FIXTURES, 'isolated-home-'));

      const res = spawnSync(shim, ['serve'], {
        env: {
          HOME: isolatedHome,
          PATH: '/usr/bin:/bin',
          TRACE_MCP_NODE_MIN_MAJOR: '99',
        },
        encoding: 'utf-8',
        timeout: LAUNCHER_TIMEOUT_MS,
      });

      expect(res.status).toBe(0);
      expect(res.stdout).toContain('PROBED_NVM_NODE');
      expect(res.stdout).toContain(fs.realpathSync(cli));
    });

    it('resolves custom .npmrc prefix from enclosing candidate home under isolated HOME (TRA-1206)', () => {
      const userHome = fs.mkdtempSync(path.join(FIXTURES, 'user-home-'));
      const localBin = path.join(userHome, '.local', 'bin');
      fs.mkdirSync(localBin, { recursive: true });
      const node = path.join(localBin, 'node');
      fs.writeFileSync(node, fakeNodeBody('99.99.9', 'PROBED_LOCAL_NODE'), { mode: 0o755 });

      const customPrefix = path.join(userHome, 'custom-npm-prefix');
      const pkgDir = path.join(customPrefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(pkgDir, { recursive: true });
      const cli = path.join(pkgDir, 'cli.js');
      fs.writeFileSync(cli, '// fake cli\n');

      fs.writeFileSync(path.join(userHome, '.npmrc'), `prefix = ${customPrefix}\n`);

      const traceHome = path.join(userHome, '.trace');
      const shimDir = path.join(traceHome, 'bin');
      fs.mkdirSync(shimDir, { recursive: true });
      const shim = path.join(shimDir, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, shim);
      fs.chmodSync(shim, 0o755);

      // launcher.env with dead targets
      writeConfig(traceHome, '/dead/node', '/dead/cli.js');

      const isolatedHome = fs.mkdtempSync(path.join(FIXTURES, 'isolated-home-'));

      const res = spawnSync(shim, ['serve'], {
        env: {
          HOME: isolatedHome,
          PATH: '/usr/bin:/bin',
          TRACE_MCP_NODE_MIN_MAJOR: '99',
        },
        encoding: 'utf-8',
        timeout: LAUNCHER_TIMEOUT_MS,
      });

      expect(res.status).toBe(0);
      expect(res.stdout).toContain('PROBED_LOCAL_NODE');
      expect(res.stdout).toContain(fs.realpathSync(cli));
    });

    it('never evaluates hostile command injection in USER or LOGNAME (TRA-1206)', () => {
      const { home, traceHome, node } = setupFakeHome();
      const probedCli = plantNvmPackage(home);
      writeConfig(traceHome, node, '/dead/cli.js');

      const canary = path.join(home, 'should-not-exist');
      const hostileUser = `user$(touch ${canary})`;

      const res = spawnSync(LAUNCHER_SRC, ['serve'], {
        env: {
          HOME: home,
          TRACE_MCP_HOME: traceHome,
          PATH: '/usr/bin:/bin',
          USER: hostileUser,
          LOGNAME: hostileUser,
        },
        encoding: 'utf-8',
        timeout: LAUNCHER_TIMEOUT_MS,
      });

      expect(res.status).toBe(0);
      expect(res.stdout).toContain(fs.realpathSync(probedCli));
      expect(fs.existsSync(canary)).toBe(false);
    });

    it('prefers NPM_CONFIG_PREFIX over candidate home .npmrc (TRA-1206)', () => {
      const userHome = fs.mkdtempSync(path.join(FIXTURES, 'user-home-'));
      const localBin = path.join(userHome, '.local', 'bin');
      fs.mkdirSync(localBin, { recursive: true });
      const node = path.join(localBin, 'node');
      fs.writeFileSync(node, fakeNodeBody('22.22.2', 'CONFIG_NODE'), { mode: 0o755 });

      // Candidate home .npmrc prefix
      const npmrcPrefix = path.join(userHome, 'npmrc-prefix');
      const npmrcPkgDir = path.join(npmrcPrefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(npmrcPkgDir, { recursive: true });
      fs.writeFileSync(path.join(npmrcPkgDir, 'cli.js'), '// npmrc cli\n');
      fs.writeFileSync(path.join(userHome, '.npmrc'), `prefix = ${npmrcPrefix}\n`);

      // Env var prefix (higher priority)
      const envPrefix = path.join(userHome, 'env-prefix');
      const envPkgDir = path.join(envPrefix, 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(envPkgDir, { recursive: true });
      const envCli = path.join(envPkgDir, 'cli.js');
      fs.writeFileSync(envCli, '// env cli\n');

      const traceHome = path.join(userHome, '.trace');
      const shimDir = path.join(traceHome, 'bin');
      fs.mkdirSync(shimDir, { recursive: true });
      const shim = path.join(shimDir, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, shim);
      fs.chmodSync(shim, 0o755);

      writeConfig(traceHome, node, '/dead/cli.js');

      const isolatedHome = fs.mkdtempSync(path.join(FIXTURES, 'isolated-home-'));

      const res = spawnSync(shim, ['serve'], {
        env: {
          HOME: isolatedHome,
          PATH: '/usr/bin:/bin',
          NPM_CONFIG_PREFIX: envPrefix,
        },
        encoding: 'utf-8',
        timeout: LAUNCHER_TIMEOUT_MS,
      });

      expect(res.status).toBe(0);
      expect(res.stdout).toContain(fs.realpathSync(envCli));
    });

    it('resolves cli.js from pnpm global prefix (TRA-1259)', () => {
      const userHome = fs.mkdtempSync(path.join(FIXTURES, 'user-home-'));
      const localBin = path.join(userHome, '.local', 'bin');
      fs.mkdirSync(localBin, { recursive: true });
      const node = path.join(localBin, 'node');
      fs.writeFileSync(node, fakeNodeBody('22.22.2', 'CONFIG_NODE'), { mode: 0o755 });

      // pnpm global prefix on macOS: ~/Library/pnpm/global/5/node_modules
      const pnpmPkgDir = path.join(
        userHome,
        'Library',
        'pnpm',
        'global',
        '5',
        'node_modules',
        'trace-mcp',
        'dist',
      );
      fs.mkdirSync(pnpmPkgDir, { recursive: true });
      const pnpmCli = path.join(pnpmPkgDir, 'cli.js');
      fs.writeFileSync(pnpmCli, '// pnpm cli\n');

      const traceHome = path.join(userHome, '.trace');
      const shimDir = path.join(traceHome, 'bin');
      fs.mkdirSync(shimDir, { recursive: true });
      const shim = path.join(shimDir, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, shim);
      fs.chmodSync(shim, 0o755);

      writeConfig(traceHome, node, '/dead/cli.js');

      const isolatedHome = fs.mkdtempSync(path.join(FIXTURES, 'isolated-home-'));

      const res = spawnSync(shim, ['serve'], {
        env: {
          HOME: isolatedHome,
          PATH: '/usr/bin:/bin',
        },
        encoding: 'utf-8',
        timeout: LAUNCHER_TIMEOUT_MS,
      });

      expect(res.status).toBe(0);
      expect(res.stdout).toContain(fs.realpathSync(pnpmCli));
    });

    it('resolves cli.js from ~/.local/lib/node_modules (TRA-1259)', () => {
      const userHome = fs.mkdtempSync(path.join(FIXTURES, 'user-home-'));
      const localBin = path.join(userHome, '.local', 'bin');
      fs.mkdirSync(localBin, { recursive: true });
      const node = path.join(localBin, 'node');
      fs.writeFileSync(node, fakeNodeBody('22.22.2', 'CONFIG_NODE'), { mode: 0o755 });

      const localPkgDir = path.join(userHome, '.local', 'lib', 'node_modules', 'trace-mcp', 'dist');
      fs.mkdirSync(localPkgDir, { recursive: true });
      const localCli = path.join(localPkgDir, 'cli.js');
      fs.writeFileSync(localCli, '// local cli\n');

      const traceHome = path.join(userHome, '.trace');
      const shimDir = path.join(traceHome, 'bin');
      fs.mkdirSync(shimDir, { recursive: true });
      const shim = path.join(shimDir, 'trace');
      fs.copyFileSync(LAUNCHER_SRC, shim);
      fs.chmodSync(shim, 0o755);

      writeConfig(traceHome, node, '/dead/cli.js');

      const isolatedHome = fs.mkdtempSync(path.join(FIXTURES, 'isolated-home-'));

      const res = spawnSync(shim, ['serve'], {
        env: {
          HOME: isolatedHome,
          PATH: '/usr/bin:/bin',
        },
        encoding: 'utf-8',
        timeout: LAUNCHER_TIMEOUT_MS,
      });

      expect(res.status).toBe(0);
      expect(res.stdout).toContain(fs.realpathSync(localCli));
    });
  });
});
