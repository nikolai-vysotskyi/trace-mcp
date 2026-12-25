/**
 * Shared helpers for the Orchestrator (AO) integration scripts and tests.
 *
 * Dependency-free Node ESM so the scripts can run straight from a checkout or
 * an installed package without a build step. Mirrors the detection semantics in
 * packages/app/src/shared/orchestrator.ts and the engine selection documented in
 * docs/rust-wp-k-clients-launcher.md.
 */

import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export const INTEGRATION_DIR = path.dirname(fileURLToPath(import.meta.url));
export const REPO_ROOT = path.resolve(INTEGRATION_DIR, '..', '..');
export const MANIFEST = JSON.parse(
  fs.readFileSync(path.join(INTEGRATION_DIR, 'manifest.json'), 'utf8'),
);

export const CONNECTOR_KEY = MANIFEST.connector.key;
export const LEGACY_KEYS = MANIFEST.connector.legacyKeys;
export const CONNECTOR_ARGS = MANIFEST.connector.args;
export const SKILL_NAME = MANIFEST.skill.name;
export const SKILL_SOURCE_DIR = path.join(INTEGRATION_DIR, 'skills', SKILL_NAME);
export const INSTRUCTIONS_TEMPLATE = path.join(INTEGRATION_DIR, MANIFEST.instructions.template);
export const VALID_PRESETS = new Set(MANIFEST.presets.all);
export const VALID_ENGINES = new Set(MANIFEST.engines.supported);
export const SKILL_MARKER_FILE = '.trace-mcp-managed';

export function isFile(candidate) {
  try {
    return fs.statSync(candidate).isFile();
  } catch {
    return false;
  }
}

export function isExecutable(candidate) {
  if (!isFile(candidate)) return false;
  if (process.platform === 'win32') return true;
  try {
    return (fs.statSync(candidate).mode & 0o111) !== 0;
  } catch {
    return false;
  }
}

export function isDirectory(candidate) {
  try {
    return fs.statSync(candidate).isDirectory();
  } catch {
    return false;
  }
}

export function resolveHome(env = process.env, platform = process.platform) {
  return (
    env.HOME?.trim() ||
    env.USERPROFILE?.trim() ||
    (platform === 'win32' ? env.APPDATA?.trim() : '') ||
    os.homedir()
  );
}

function aoBinaryNames(platform) {
  // Orchestrator ships a real `ao.exe` on Windows. Deliberately no `.cmd`
  // candidate: Node's execFileSync/spawn without a shell cannot launch batch
  // files, and resolving one would guarantee every connector call fails.
  return platform === 'win32' ? ['ao.exe'] : ['ao'];
}

export function defaultAoCliPath(home, env = process.env, platform = process.platform) {
  const installDir = env.AO_INSTALL_BIN_DIR?.trim();
  const binDir = installDir || path.join(home, '.local', 'bin');
  return path.join(binDir, platform === 'win32' ? 'ao.exe' : 'ao');
}

/**
 * Locate the `ao` binary, in the same order as resolveOrchestratorCli() in the
 * desktop app: explicit override, AO_INSTALL_BIN_DIR, known Orchestrator install
 * locations under HOME, then PATH. HOME-relative candidates come before PATH so
 * a test home never picks up a real install from the host.
 */
export function resolveAoCli({ home, env = process.env, platform = process.platform } = {}) {
  const resolvedHome = home || resolveHome(env, platform);
  const names = aoBinaryNames(platform);
  const override = env.TRACE_MCP_AO_BIN?.trim() || env.TRACE_MCP_AO_CLI?.trim();
  if (override && isFile(override)) return override;

  const candidates = [];
  const installDir = env.AO_INSTALL_BIN_DIR?.trim();
  if (installDir) {
    for (const name of names) candidates.push(path.join(installDir, name));
  }
  for (const name of names) {
    candidates.push(path.join(resolvedHome, '.local', 'bin', name));
    candidates.push(path.join(resolvedHome, '.ao', 'host'));
    candidates.push(path.join(resolvedHome, '.ao', 'host', name));
    candidates.push(path.join(resolvedHome, '.ao', 'host', 'bin', name));
    candidates.push(path.join(resolvedHome, '.ao', 'host', 'current', 'resources', 'daemon', name));
    candidates.push(path.join(resolvedHome, '.ao', 'host', 'current', name));
    candidates.push(path.join(resolvedHome, '.ao', 'bin', name));
  }
  for (const candidate of candidates) {
    if (isFile(candidate)) return candidate;
  }

  const pathVar = env.PATH ?? env.Path ?? '';
  for (const dir of pathVar.split(path.delimiter)) {
    if (!dir) continue;
    for (const name of names) {
      const candidate = path.join(dir, name);
      if (isFile(candidate)) return candidate;
    }
  }
  return null;
}

/** Run a process and return its outcome instead of throwing. */
export function runProcess(command, args, options = {}) {
  const { env = process.env, cwd = process.cwd(), timeoutMs = 15_000, input } = options;
  const needsShell = process.platform === 'win32' && /\.(cmd|bat)$/i.test(command);
  const result = spawnSync(command, args, {
    cwd,
    env,
    input,
    encoding: 'utf8',
    timeout: timeoutMs,
    windowsHide: true,
    shell: needsShell,
    maxBuffer: 8 * 1024 * 1024,
  });
  const stdout = typeof result.stdout === 'string' ? result.stdout : '';
  const stderr = typeof result.stderr === 'string' ? result.stderr : '';
  const error = result.error
    ? result.error.message
    : result.status === null
      ? `process did not exit (signal ${result.signal ?? 'unknown'})`
      : '';
  return {
    ok: !error && result.status === 0,
    status: result.status,
    signal: result.signal ?? null,
    stdout,
    stderr,
    error,
  };
}

export function runAo(aoCli, args, options = {}) {
  const result = runProcess(aoCli, args, options);
  if (!result.ok) {
    return {
      ...result,
      error: result.stderr.trim() || result.error || 'Orchestrator CLI failed',
    };
  }
  return result;
}

/** Parse `ao connector list --json` output into a connector array. */
export function parseConnectorList(stdout) {
  try {
    const parsed = JSON.parse(stdout);
    const raw = Array.isArray(parsed) ? parsed : (parsed?.connectors ?? []);
    if (!Array.isArray(raw)) {
      return { ok: false, connectors: [], error: 'Unexpected connector list shape' };
    }
    const connectors = raw.filter(
      (entry) => Boolean(entry) && typeof entry === 'object' && typeof entry.key === 'string',
    );
    return { ok: true, connectors };
  } catch (err) {
    return {
      ok: false,
      connectors: [],
      error: `Could not parse Orchestrator connector list: ${err.message}`,
    };
  }
}

export function listConnectors(aoCli, options = {}) {
  const result = runAo(aoCli, ['connector', 'list', '--json'], {
    timeoutMs: 10_000,
    ...options,
  });
  if (!result.ok) {
    return { ok: false, connectors: [], error: result.error };
  }
  return parseConnectorList(result.stdout);
}

export function findConnector(connectors, key = CONNECTOR_KEY) {
  return connectors.find((connector) => connector.key === key);
}

export function findLegacyConnectors(connectors) {
  return LEGACY_KEYS.map((key) => findConnector(connectors, key)).filter(Boolean);
}

export function orchestratorConnectorEnabled(connector) {
  // Omitted `enabled` means enabled (older/partial list payloads); only an
  // explicit false disables a connector for new sessions.
  return connector?.enabled !== false;
}

/** Whether a connector matches the trace-mcp stdio entry, ignoring the key. */
export function connectorMatches(connector, launcherPath, args = CONNECTOR_ARGS) {
  if (!connector) return false;
  if (!orchestratorConnectorEnabled(connector)) return false;
  if (connector.transport != null && connector.transport !== 'stdio') return false;
  if (connector.command !== launcherPath) return false;
  const currentArgs = Array.isArray(connector.args) ? connector.args : [];
  return JSON.stringify(currentArgs) === JSON.stringify(args);
}

/** Pinpoint the drifted field for diagnostics. Returns null when matching. */
export function pinpointConnectorDrift(connector, launcherPath, args = CONNECTOR_ARGS) {
  if (!connector) return 'entry-missing';
  if (!orchestratorConnectorEnabled(connector)) return 'enabled';
  if (connector.transport != null && connector.transport !== 'stdio') return 'fields';
  if (connector.command !== launcherPath) return 'command';
  const currentArgs = Array.isArray(connector.args) ? connector.args : [];
  if (JSON.stringify(currentArgs) !== JSON.stringify(args)) return 'args';
  return null;
}

/** Path of launcher.env for the current trace-mcp home. */
export function launcherConfigPath(home, env = process.env) {
  const dir = env.TRACE_MCP_HOME?.trim() || path.join(home, '.trace');
  return path.join(dir, 'launcher.env');
}

function stripQuoteLayer(value) {
  if (value.length >= 2 && value.startsWith('"') && value.endsWith('"')) {
    return value.slice(1, -1);
  }
  return value;
}

/** Read launcher.env with the shim's whitelist rules (comments, quotes). */
export function readLauncherEnv(home, env = process.env) {
  const file = launcherConfigPath(home, env);
  const parsed = {};
  let raw = '';
  try {
    raw = fs.readFileSync(file, 'utf8');
  } catch {
    return { path: file, exists: false, parsed, raw };
  }
  for (const line of raw.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const eq = trimmed.indexOf('=');
    if (eq <= 0) continue;
    const key = trimmed.slice(0, eq).trim();
    const value = stripQuoteLayer(trimmed.slice(eq + 1).trim());
    parsed[key] = value;
  }
  return { path: file, exists: true, parsed, raw };
}

function stableLauncherCandidates(home, env, platform) {
  const configuredDir = env.TRACE_MCP_HOME?.trim();
  const dir = configuredDir || path.join(home, '.trace');
  const primaryName = platform === 'win32' ? 'trace.cmd' : 'trace';
  const legacyName = platform === 'win32' ? 'trace-mcp.cmd' : 'trace-mcp';
  const localName = platform === 'win32' ? 'trace-mcp.exe' : 'trace-mcp';
  const candidates = [
    {
      path: path.join(dir, 'bin', primaryName),
      source: configuredDir ? 'TRACE_MCP_HOME' : 'stable-launcher',
    },
    { path: path.join(home, '.trace', 'bin', primaryName), source: 'stable-launcher' },
    { path: path.join(home, '.trace-mcp', 'bin', legacyName), source: 'legacy-launcher' },
    { path: path.join(home, '.local', 'bin', localName), source: 'local-bin' },
  ];
  if (!env.TRACE_MCP_HOME?.trim()) {
    // Keep the env-dir candidate available but dedupe later if TRACE_MCP_HOME
    // pointed somewhere custom.
  }
  const seen = new Set();
  return candidates.filter((candidate) => {
    const resolved = path.resolve(candidate.path);
    if (seen.has(resolved)) return false;
    seen.add(resolved);
    return true;
  });
}

/**
 * Locate a stable trace-mcp launcher command. Prefers the version-independent
 * shim (`$TRACE_MCP_HOME/bin/trace`, default `~/.trace/bin/trace`) so connector
 * registrations survive node/CLI upgrades. Never resolves a bare `trace` from
 * PATH: on macOS `/usr/bin/trace` is Apple's system tracing tool.
 */
export function resolveTraceCommand({
  home,
  env = process.env,
  platform = process.platform,
  includePath = true,
} = {}) {
  const resolvedHome = home || resolveHome(env, platform);
  const candidates = stableLauncherCandidates(resolvedHome, env, platform);
  for (const candidate of candidates) {
    if (isFile(candidate.path)) {
      return {
        command: candidate.path,
        source: candidate.source,
        executable: isExecutable(candidate.path),
        candidates,
      };
    }
  }
  if (includePath) {
    const pathVar = env.PATH ?? env.Path ?? '';
    const names = platform === 'win32' ? ['trace-mcp.exe'] : ['trace-mcp'];
    for (const dir of pathVar.split(path.delimiter)) {
      if (!dir) continue;
      for (const name of names) {
        const candidate = path.join(dir, name);
        if (isFile(candidate)) {
          return {
            command: candidate,
            source: 'PATH',
            executable: isExecutable(candidate),
            candidates,
          };
        }
      }
    }
  }
  return { command: null, source: null, executable: false, candidates };
}

function detectRustTargetLabel(platform = process.platform, arch = process.arch) {
  const addr = arch === 'arm64' ? 'arm64' : arch === 'x64' ? 'x64' : null;
  if (!addr) return null;
  if (platform === 'darwin') return `darwin-${addr}`;
  if (platform === 'win32') return addr === 'x64' ? 'win32-x64' : null;
  if (platform !== 'linux') return null;
  let libc = 'gnu';
  try {
    const report =
      typeof process.report?.getReport === 'function' ? process.report.getReport() : null;
    if (report?.header?.glibcVersionRuntime) {
      libc = 'gnu';
    } else if (fs.existsSync('/etc/alpine-release')) {
      libc = 'musl';
    } else if (
      fs.existsSync('/lib') &&
      fs.readdirSync('/lib').some((name) => String(name).startsWith('ld-musl'))
    ) {
      libc = 'musl';
    }
  } catch {
    libc = 'gnu';
  }
  return `linux-${addr}-${libc}`;
}

/**
 * Locate the optional Rust engine binary. `TRACE_MCP_RUST_BIN` is a diagnostic
 * override that always wins (even when missing, so callers can report it);
 * otherwise launcher.env's TRACE_MCP_RUST_CLI / TRACE_RUST_CLI, then the
 * optional `@trace-mcp/cli-<target>` package or bundled `bin/trace-mcp`.
 */
export function resolveRustBinary({
  home,
  env = process.env,
  platform = process.platform,
  arch = process.arch,
} = {}) {
  const resolvedHome = home || resolveHome(env, platform);
  const override = env.TRACE_MCP_RUST_BIN?.trim();
  if (override) {
    return { path: override, exists: isFile(override), source: 'TRACE_MCP_RUST_BIN' };
  }
  const launcher = readLauncherEnv(resolvedHome, env);
  const persisted =
    launcher.parsed.TRACE_MCP_RUST_CLI?.trim() || launcher.parsed.TRACE_RUST_CLI?.trim();
  if (persisted) {
    return { path: persisted, exists: isFile(persisted), source: 'launcher.env' };
  }
  const label = detectRustTargetLabel(platform, arch);
  if (!label) return { path: null, exists: false, source: null };
  const binName = platform === 'win32' ? 'trace-mcp.exe' : 'trace-mcp';
  const pkgRel = path.join('@trace-mcp', `cli-${label}`, 'bin', binName);
  const execDir = path.dirname(process.execPath);
  const candidates = [
    path.join(REPO_ROOT, 'node_modules', pkgRel),
    path.join(process.cwd(), 'node_modules', pkgRel),
    path.join(execDir, 'bin', binName),
    path.join(execDir, 'node_modules', pkgRel),
    path.join(execDir, '..', 'lib', 'node_modules', pkgRel),
  ];
  for (const candidate of candidates) {
    if (isFile(candidate)) {
      return { path: candidate, exists: true, source: 'optional-package' };
    }
  }
  return { path: null, exists: false, source: null };
}

/**
 * Resolve the launcher engine using the documented precedence:
 * TRACE_MCP_NO_RUST=1 → ts; TRACE_MCP_ENGINE/TRACE_ENGINE (ts|rust|auto,
 * invalid → ts); launcher.env engine (absent/empty → rust default, invalid →
 * ts); default rust (`auto` is a compatibility alias for rust; a missing Rust
 * binary falls back to ts).
 */
export function resolveEngine({ home, env = process.env, platform = process.platform } = {}) {
  const resolvedHome = home || resolveHome(env, platform);
  const launcher = readLauncherEnv(resolvedHome, env);
  let configured = 'rust';
  let source = 'default';
  let note = null;

  if (env.TRACE_MCP_NO_RUST?.trim() === '1') {
    configured = 'ts';
    source = 'TRACE_MCP_NO_RUST';
  } else {
    const envValue = (env.TRACE_MCP_ENGINE || env.TRACE_ENGINE || '').trim();
    if (envValue) {
      source = env.TRACE_MCP_ENGINE?.trim() ? 'TRACE_MCP_ENGINE' : 'TRACE_ENGINE';
      if (VALID_ENGINES.has(envValue)) {
        configured = envValue;
      } else {
        configured = 'ts';
        note = `invalid engine value "${envValue}" treated as ts`;
      }
    } else {
      const persisted = (
        launcher.parsed.TRACE_MCP_ENGINE ||
        launcher.parsed.TRACE_ENGINE ||
        ''
      ).trim();
      if (persisted && VALID_ENGINES.has(persisted)) {
        configured = persisted;
        source = 'launcher.env';
      } else if (persisted) {
        // Present-but-invalid persisted value keeps the safe ts fallback; only
        // an absent/empty engine key falls through to the rust default.
        configured = 'ts';
        source = 'launcher.env';
        note = `invalid persisted engine value "${persisted}" treated as ts`;
      }
    }
  }

  const rustBin = resolveRustBinary({ home: resolvedHome, env, platform });
  let effective = 'ts';
  let fallback = false;
  if (configured === 'ts') {
    effective = 'ts';
  } else if (rustBin.exists) {
    effective = 'rust';
  } else {
    effective = 'ts';
    fallback = configured !== 'ts';
    note =
      note || `${configured} requested but no usable Rust binary was found — falling back to ts`;
  }

  return {
    configured,
    effective,
    source,
    fallback,
    rustBin,
    launcherEnv: launcher.path,
    launcherEnvExists: launcher.exists,
    note,
  };
}

export function runConnectorTest(aoCli, key = CONNECTOR_KEY, options = {}) {
  const result = runAo(aoCli, ['connector', 'test', key, '--json'], {
    timeoutMs: 120_000,
    ...options,
  });
  let connector = null;
  let payloadError = null;
  try {
    const parsed = JSON.parse(result.stdout);
    connector = parsed?.connector ?? parsed;
  } catch (err) {
    payloadError = `Could not parse connector test output: ${err.message}`;
  }
  const stderrError = result.stderr.trim();
  let hint = '';
  if (stderrError) {
    try {
      const parsed = JSON.parse(stderrError);
      hint = parsed?.error?.message || parsed?.error?.hint || '';
    } catch {
      hint = stderrError;
    }
  }
  const ok =
    result.ok &&
    Boolean(connector) &&
    connector.status === 'connected' &&
    Array.isArray(connector.tools) &&
    connector.tools.length > 0;
  return {
    ok,
    connector,
    tools: connector?.tools ?? [],
    error: ok ? null : hint || payloadError || result.error || 'connector test failed',
    raw: result,
  };
}

function parseGetPresetInfo(result) {
  if (!result || result.error) return null;
  const text = result.content?.[0]?.text;
  if (typeof text === 'string') {
    try {
      return JSON.parse(text);
    } catch {
      return null;
    }
  }
  if (result.structuredContent && typeof result.structuredContent === 'object') {
    return result.structuredContent;
  }
  return null;
}

/**
 * Run an MCP stdio handshake against a command: initialize, initialized,
 * tools/list, and get_preset_info. Newline-delimited JSON-RPC 2.0, matching
 * trace-mcp's stdio server and scripts/count-advertised-tools.mjs.
 */
export function runMcpHandshake({
  command,
  args = CONNECTOR_ARGS,
  env = process.env,
  cwd = process.cwd(),
  timeoutMs = 45_000,
  preset,
} = {}) {
  return new Promise((resolve) => {
    if (!command) {
      resolve({ ok: false, error: 'no MCP command to run' });
      return;
    }
    const childEnv = { ...env };
    if (preset) childEnv.TRACE_MCP_PRESET = preset;
    // Keep the verification session local and avoid competing with a daemon.
    if (childEnv.TRACE_MCP_NO_DAEMON == null) childEnv.TRACE_MCP_NO_DAEMON = '1';

    let child;
    try {
      child = spawn(command, args, {
        cwd,
        env: childEnv,
        stdio: ['pipe', 'pipe', 'pipe'],
        windowsHide: true,
        shell: process.platform === 'win32' && /\.(cmd|bat)$/i.test(command),
      });
    } catch (err) {
      resolve({ ok: false, error: `could not start ${command}: ${err.message}` });
      return;
    }

    let finished = false;
    let buffer = '';
    let stderr = '';
    const pending = new Map();
    let nextId = 0;

    const finish = (value) => {
      if (finished) return;
      finished = true;
      clearTimeout(timer);
      try {
        child.kill();
      } catch {
        /* already gone */
      }
      resolve(value);
    };

    const timer = setTimeout(() => {
      finish({
        ok: false,
        error: `timed out after ${timeoutMs}ms waiting for MCP handshake`,
        stderr: stderr.trim(),
      });
    }, timeoutMs);

    child.on('error', (err) => {
      finish({ ok: false, error: `MCP process error: ${err.message}`, stderr: stderr.trim() });
    });
    child.on('exit', (code, signal) => {
      if (!finished) {
        finish({
          ok: false,
          error: `MCP server exited before handshake completed (code=${code}, signal=${signal})`,
          stderr: stderr.trim(),
        });
      }
    });
    child.stderr.on('data', (chunk) => {
      stderr += chunk.toString();
      if (stderr.length > 32_000) stderr = stderr.slice(-32_000);
    });
    child.stdout.on('data', (chunk) => {
      buffer += chunk.toString();
      let nl;
      while ((nl = buffer.indexOf('\n')) >= 0) {
        const line = buffer.slice(0, nl).trim();
        buffer = buffer.slice(nl + 1);
        if (!line) continue;
        let msg;
        try {
          msg = JSON.parse(line);
        } catch {
          continue; // server log lines may interleave on stdout
        }
        if (msg && msg.id != null && pending.has(msg.id)) {
          const { resolve: resolveReq, reject: rejectReq } = pending.get(msg.id);
          pending.delete(msg.id);
          if (msg.error) rejectReq(new Error(JSON.stringify(msg.error)));
          else resolveReq(msg.result);
        }
      }
    });

    const sendRequest = (method, params = {}) =>
      new Promise((resolveReq, rejectReq) => {
        const id = ++nextId;
        pending.set(id, { resolve: resolveReq, reject: rejectReq });
        try {
          const payload = JSON.stringify({ jsonrpc: '2.0', id, method, params });
          if (child.stdin.writable) child.stdin.write(`${payload}\n`);
        } catch (err) {
          pending.delete(id);
          rejectReq(err);
        }
      });

    const sendNotification = (method, params = {}) => {
      try {
        if (child.stdin.writable) {
          child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method, params })}\n`);
        }
      } catch {
        /* stream closed */
      }
    };

    (async () => {
      try {
        const init = await sendRequest('initialize', {
          protocolVersion: '2024-11-05',
          capabilities: {},
          clientInfo: { name: 'trace-mcp-orchestrator-verify', version: '1.0.0' },
        });
        sendNotification('notifications/initialized');
        const list = await sendRequest('tools/list', {});
        const tools = (list?.tools ?? []).map((tool) => tool.name).filter(Boolean);
        let presetInfo = null;
        if (tools.includes('get_preset_info')) {
          try {
            const result = await sendRequest('tools/call', {
              name: 'get_preset_info',
              arguments: {},
            });
            presetInfo = parseGetPresetInfo(result);
          } catch {
            presetInfo = null;
          }
        }
        finish({
          ok: true,
          serverInfo: init?.serverInfo ?? null,
          protocolVersion: init?.protocolVersion ?? null,
          tools,
          presetInfo,
        });
      } catch (err) {
        finish({ ok: false, error: err.message, stderr: stderr.trim() });
      }
    })();
  });
}

export function readInstructionsTemplate() {
  return fs.readFileSync(INSTRUCTIONS_TEMPLATE, 'utf8');
}

export function skillMarkerPath(targetDir) {
  return path.join(targetDir, SKILL_MARKER_FILE);
}

function copySkillTree(sourceDir, targetDir) {
  fs.mkdirSync(targetDir, { recursive: true });
  for (const entry of fs.readdirSync(sourceDir, { withFileTypes: true })) {
    const src = path.join(sourceDir, entry.name);
    const dst = path.join(targetDir, entry.name);
    if (entry.isDirectory()) {
      copySkillTree(src, dst);
    } else if (entry.isFile()) {
      fs.copyFileSync(src, dst);
    }
  }
}

function filesEqual(sourceDir, targetDir) {
  try {
    const list = (dir, base = dir) =>
      fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
        const full = path.join(dir, entry.name);
        const rel = path.relative(base, full);
        if (entry.name === SKILL_MARKER_FILE) return [];
        return entry.isDirectory() ? list(full, base) : [rel];
      });
    const srcFiles = list(sourceDir).sort();
    const dstFiles = list(targetDir).sort();
    if (JSON.stringify(srcFiles) !== JSON.stringify(dstFiles)) return false;
    for (const rel of srcFiles) {
      const a = fs.readFileSync(path.join(sourceDir, rel));
      const b = fs.readFileSync(path.join(targetDir, rel));
      if (!a.equals(b)) return false;
    }
    return true;
  } catch {
    return false;
  }
}

/**
 * Resolve the skill target directories for user or project scope. Mirrors
 * `ao skills install`: ~/.agents/skills always, ~/.claude/skills when the
 * harness directory exists; `dir` installs into one explicit skills folder.
 */
export function resolveSkillTargets({
  scope = 'user',
  projectDir,
  dir,
  home,
  env = process.env,
  platform = process.platform,
} = {}) {
  const resolvedHome = home || resolveHome(env, platform);
  if (dir) {
    return [path.join(path.resolve(dir), SKILL_NAME)];
  }
  if (scope === 'project') {
    const root = path.resolve(projectDir || process.cwd());
    const targets = [path.join(root, '.agents', 'skills', SKILL_NAME)];
    if (isDirectory(path.join(root, '.claude'))) {
      targets.push(path.join(root, '.claude', 'skills', SKILL_NAME));
    }
    return targets;
  }
  const targets = [path.join(resolvedHome, '.agents', 'skills', SKILL_NAME)];
  if (isDirectory(path.join(resolvedHome, '.claude'))) {
    targets.push(path.join(resolvedHome, '.claude', 'skills', SKILL_NAME));
  }
  return targets;
}

export function installSkillTarget(targetDir, { force = false } = {}) {
  const exists = isDirectory(targetDir);
  if (exists) {
    const owned = isFile(skillMarkerPath(targetDir));
    if (!owned) {
      if (filesEqual(SKILL_SOURCE_DIR, targetDir)) {
        return { target: targetDir, action: 'already_installed', owned: false };
      }
      if (!force) {
        return {
          target: targetDir,
          action: 'skipped-foreign',
          owned: false,
          reason:
            'target exists and is not managed by this integration; pass --force to replace it',
        };
      }
    } else if (!force && filesEqual(SKILL_SOURCE_DIR, targetDir)) {
      return { target: targetDir, action: 'already_installed', owned: true };
    }
    // Replace, don't merge: stale files from a previous/foreign folder would
    // otherwise survive and keep skillTargetStatus reporting "outdated".
    fs.rmSync(targetDir, { recursive: true, force: true });
  }
  copySkillTree(SKILL_SOURCE_DIR, targetDir);
  fs.writeFileSync(
    skillMarkerPath(targetDir),
    'managed-by=trace-mcp integrations/orchestrator\n',
    'utf8',
  );
  return {
    target: targetDir,
    action: exists ? 'updated' : 'created',
    owned: true,
  };
}

export function uninstallSkillTarget(targetDir) {
  if (!isDirectory(targetDir)) {
    return { target: targetDir, action: 'already_absent' };
  }
  if (!isFile(skillMarkerPath(targetDir))) {
    return {
      target: targetDir,
      action: 'skipped-foreign',
      reason: 'target is not managed by this integration; left untouched',
    };
  }
  fs.rmSync(targetDir, { recursive: true, force: true });
  return { target: targetDir, action: 'removed' };
}

export function skillTargetStatus(targetDir) {
  if (!isDirectory(targetDir)) {
    return { target: targetDir, status: 'missing' };
  }
  if (!isFile(skillMarkerPath(targetDir))) {
    return { target: targetDir, status: 'foreign' };
  }
  return {
    target: targetDir,
    status: filesEqual(SKILL_SOURCE_DIR, targetDir) ? 'installed' : 'outdated',
  };
}

export function summarizeSkillTargets(statuses) {
  const values = statuses.map((entry) => entry.status);
  return {
    allInstalled: values.length > 0 && values.every((status) => status === 'installed'),
    allMissing: values.length > 0 && values.every((status) => status === 'missing'),
    anyForeign: values.includes('foreign'),
    detail: statuses.map((entry) => `${entry.target}: ${entry.status}`).join('; '),
  };
}
