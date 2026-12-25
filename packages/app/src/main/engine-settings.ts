/**
 * Engine selection for the desktop app's Settings screen.
 *
 * The launcher resolves its engine at process start from (highest first):
 *   TRACE_MCP_NO_RUST=1 → ts; env TRACE_MCP_ENGINE / TRACE_ENGINE;
 *   persisted TRACE_MCP_ENGINE / TRACE_ENGINE in launcher.env; default rust.
 * `auto` remains a compatibility alias for rust. This module reads the same
 * precedence so the UI can report what is effective and where it came from,
 * and writes only the persisted `TRACE_MCP_ENGINE` line for the user's choice.
 *
 * Writing is deliberately additive and surgical: every other line (comments,
 * Node/CLI pointers, Rust keys, launcher metadata, unrelated env keys) is kept
 * byte-for-byte, and the file is replaced atomically. No migration deletes or
 * rewrites user files.
 */
import { randomBytes } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { bundledServerDir } from './daemon-install';
import { getLauncherDir } from './trace-home';
import type {
  EngineChoice,
  EngineEnvOverride,
  EngineSetResult,
  EngineStatus,
  EngineValue,
  RustBinarySource,
} from '../shared/engine-types.js';

const ENGINE_LINE = /^\s*TRACE_MCP_ENGINE\s*=/;
const DEFAULT_ENGINE: 'rust' = 'rust';

export interface EngineSettingsOptions {
  /** State home containing launcher.env; defaults to the app's launcher dir. */
  home?: string;
  /** Environment to evaluate; defaults to process.env. */
  env?: NodeJS.ProcessEnv;
  platform?: NodeJS.Platform;
  arch?: string;
  resourcesPath?: string;
}

interface LauncherEngineKeys {
  engine?: string;
  engineShort?: string;
  rustCli?: string;
  rustCliShort?: string;
}

/** Parse the engine/Rust keys from launcher.env with the shim's rules. */
export function parseLauncherEngineKeys(content: string): LauncherEngineKeys {
  const out: LauncherEngineKeys = {};
  for (const raw of content.split('\n')) {
    const line = raw.endsWith('\r') ? raw.slice(0, -1) : raw;
    const trimmed = line.trimStart();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const eq = trimmed.indexOf('=');
    if (eq <= 0) continue;
    const key = trimmed.slice(0, eq).trim();
    let value = trimmed.slice(eq + 1).trim();
    if (value.startsWith('"') && value.endsWith('"') && value.length >= 2) {
      value = value.slice(1, -1);
    }
    switch (key) {
      case 'TRACE_MCP_ENGINE':
        out.engine = value;
        break;
      case 'TRACE_ENGINE':
        out.engineShort = value;
        break;
      case 'TRACE_MCP_RUST_CLI':
        out.rustCli = value;
        break;
      case 'TRACE_RUST_CLI':
        out.rustCliShort = value;
        break;
      default:
        break;
    }
  }
  return out;
}

function engineValue(raw: string | undefined): EngineValue | null {
  const value = raw?.trim();
  return value === 'rust' || value === 'ts' || value === 'auto' ? value : null;
}

/**
 * Persisted engine key in launcher.env. Distinguishes an absent (or empty)
 * key — which lets the rust default apply — from a present-but-invalid value
 * such as `TS`/`node`, which keeps the documented safe ts fallback.
 */
function persistedEngine(keys: LauncherEngineKeys): {
  present: boolean;
  value: EngineValue | null;
} {
  const raw = keys.engine !== undefined ? keys.engine : keys.engineShort;
  if (raw === undefined) return { present: false, value: null };
  const trimmed = raw.trim();
  if (!trimmed) return { present: false, value: null };
  return { present: true, value: engineValue(trimmed) };
}

function pickRustCli(keys: LauncherEngineKeys): string | undefined {
  if (keys.rustCli !== undefined) return keys.rustCli.trim() || undefined;
  return keys.rustCliShort?.trim() || undefined;
}

function fileStat(target: string): fs.Stats | null {
  try {
    const stat = fs.statSync(target);
    return stat.isFile() ? stat : null;
  } catch {
    return null;
  }
}

function isUsableBinary(target: string, platform: NodeJS.Platform): boolean {
  const stat = fileStat(target);
  if (!stat || stat.size === 0) return false;
  if (platform !== 'win32' && (stat.mode & 0o111) === 0) return false;
  return true;
}

function targetLabels(platform: NodeJS.Platform, arch: string): string[] {
  const normalized = arch === 'arm64' || arch === 'aarch64' ? 'arm64' : arch === 'x64' || arch === 'x86_64' ? 'x64' : null;
  if (!normalized) return [];
  if (platform === 'darwin') return [`darwin-${normalized}`];
  if (platform === 'win32') return [`win32-${normalized}`];
  if (platform === 'linux') {
    return [`linux-${normalized}-gnu`, `linux-${normalized}-musl`, `linux-${normalized}`];
  }
  return [];
}

interface RustBinaryInfo {
  path: string | null;
  exists: boolean;
  usable: boolean;
  source: RustBinarySource | null;
}

function resolveRustBinary(
  opts: EngineSettingsOptions,
  env: NodeJS.ProcessEnv,
  platform: NodeJS.Platform,
  keys: LauncherEngineKeys,
): RustBinaryInfo {
  const override = env.TRACE_MCP_RUST_BIN?.trim();
  if (override) {
    const exists = fileStat(override) !== null;
    return {
      path: override,
      exists,
      usable: isUsableBinary(override, platform),
      source: 'TRACE_MCP_RUST_BIN',
    };
  }
  const persisted = pickRustCli(keys);
  if (persisted) {
    const exists = fileStat(persisted) !== null;
    return {
      path: persisted,
      exists,
      usable: isUsableBinary(persisted, platform),
      source: 'launcher.env',
    };
  }
  const serverDir = bundledServerDir(opts.resourcesPath);
  if (!serverDir) return { path: null, exists: false, usable: false, source: null };
  const binName = platform === 'win32' ? 'trace-mcp.exe' : 'trace-mcp';
  const candidates: Array<{ path: string; source: RustBinarySource }> = [
    { path: path.join(serverDir, 'bin', binName), source: 'payload' },
  ];
  for (const label of targetLabels(platform, opts.arch ?? process.arch)) {
    candidates.push({
      path: path.join(serverDir, 'node_modules', '@trace-mcp', `cli-${label}`, 'bin', binName),
      source: 'optional-package',
    });
    candidates.push({
      path: path.join(serverDir, '..', '@trace-mcp', `cli-${label}`, 'bin', binName),
      source: 'optional-package',
    });
  }
  let firstExisting: { path: string; source: RustBinarySource } | null = null;
  for (const candidate of candidates) {
    const exists = fileStat(candidate.path) !== null;
    if (!exists) continue;
    if (!firstExisting) firstExisting = candidate;
    if (isUsableBinary(candidate.path, platform)) {
      return { path: candidate.path, exists: true, usable: true, source: candidate.source };
    }
  }
  if (firstExisting) {
    return { path: firstExisting.path, exists: true, usable: false, source: firstExisting.source };
  }
  return { path: null, exists: false, usable: false, source: null };
}

function readEnvOverride(env: NodeJS.ProcessEnv): EngineEnvOverride | null {
  if (env.TRACE_MCP_NO_RUST?.trim() === '1') {
    return { variable: 'TRACE_MCP_NO_RUST', value: '1' };
  }
  const mcp = env.TRACE_MCP_ENGINE?.trim();
  if (mcp) return { variable: 'TRACE_MCP_ENGINE', value: mcp };
  const short = env.TRACE_ENGINE?.trim();
  if (short) return { variable: 'TRACE_ENGINE', value: short };
  return null;
}

/** Read the current engine selection and binary usability. Never throws. */
export function readEngineStatus(opts: EngineSettingsOptions = {}): EngineStatus {
  const env = opts.env ?? process.env;
  const platform = opts.platform ?? process.platform;
  const home = opts.home ?? getLauncherDir();
  const launcherEnvPath = path.join(home, 'launcher.env');
  let launcherEnvExists = false;
  let content = '';
  try {
    content = fs.readFileSync(launcherEnvPath, 'utf-8');
    launcherEnvExists = true;
  } catch {
    /* missing/unreadable → defaults */
  }
  const keys = parseLauncherEngineKeys(content);
  const persistedKey = persistedEngine(keys);
  const persisted = persistedKey.value;
  const envOverride = readEnvOverride(env);

  let configured: EngineValue = DEFAULT_ENGINE;
  let source: EngineStatus['source'] = 'default';
  if (envOverride) {
    source = envOverride.variable === 'TRACE_MCP_NO_RUST' ? 'TRACE_MCP_NO_RUST' : 'env';
    if (envOverride.variable === 'TRACE_MCP_NO_RUST') {
      configured = 'ts';
    } else {
      configured = engineValue(envOverride.value) ?? 'ts';
    }
  } else if (persistedKey.present) {
    // Present-but-invalid values are the documented safe ts fallback; only an
    // absent/empty engine key falls through to the rust default.
    configured = persisted ?? 'ts';
    source = 'launcher.env';
  }

  const rustBinary = resolveRustBinary(opts, env, platform, keys);
  const effective: EngineChoice =
    configured === 'ts' ? 'ts' : rustBinary.usable ? 'rust' : 'ts';
  return {
    configured,
    effective,
    source,
    fallback: configured !== 'ts' && effective === 'ts',
    envOverride,
    persisted,
    defaultEngine: DEFAULT_ENGINE,
    rustBinary,
    launcherEnvPath,
    launcherEnvExists,
  };
}

/**
 * Replace the persisted engine line in launcher.env content, preserving every
 * other line (comments, unrelated keys, key order) and emitting the exact
 * postinstall format `TRACE_MCP_ENGINE="<choice>"`. Duplicate canonical engine
 * lines collapse to one; the short `TRACE_ENGINE` alias is left untouched.
 */
export function renderLauncherEnvEngine(content: string, choice: EngineChoice): string {
  const canonical = `TRACE_MCP_ENGINE="${choice}"`;
  const hadTrailingNewline = content.endsWith('\n');
  const body = content === '' ? '' : hadTrailingNewline ? content.slice(0, -1) : content;
  const lines = body === '' ? [] : body.split('\n');
  const out: string[] = [];
  let replaced = false;
  for (const line of lines) {
    if (ENGINE_LINE.test(line)) {
      if (!replaced) {
        out.push(canonical);
        replaced = true;
      }
      continue;
    }
    out.push(line);
  }
  if (!replaced) out.push(canonical);
  return `${out.join('\n')}\n`;
}

function atomicWriteLauncherEnv(filePath: string, content: string): void {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  // Same temp shape the app/CLI's orphan sweeper recognises (TRA-982).
  const tmp = `${filePath}.tmp.${process.pid}.${randomBytes(6).toString('hex')}`;
  fs.writeFileSync(tmp, content, { mode: 0o600 });
  fs.renameSync(tmp, filePath);
  try {
    fs.chmodSync(filePath, 0o600);
  } catch {
    /* best effort on filesystems without POSIX modes */
  }
}

/**
 * Persist `TRACE_MCP_ENGINE="<choice>"` to launcher.env atomically. Returns
 * the refreshed status alongside the changed flag. Does not restart the
 * daemon — the renderer follows a successful write with `restartDaemon()`.
 */
export function setEngineChoice(
  choice: EngineChoice,
  opts: EngineSettingsOptions = {},
): EngineSetResult {
  if (choice !== 'rust' && choice !== 'ts') {
    return { ok: false, error: 'invalid-engine' };
  }
  const home = opts.home ?? getLauncherDir();
  const launcherEnvPath = path.join(home, 'launcher.env');
  let existing = '';
  try {
    existing = fs.readFileSync(launcherEnvPath, 'utf-8');
  } catch (err) {
    const code = (err as NodeJS.ErrnoException).code;
    if (code !== 'ENOENT') {
      return { ok: false, error: 'read-failed' };
    }
  }
  const next = renderLauncherEnvEngine(existing, choice);
  let changed = false;
  if (next !== existing) {
    try {
      atomicWriteLauncherEnv(launcherEnvPath, next);
      changed = true;
    } catch {
      return { ok: false, error: 'write-failed' };
    }
  }
  return {
    ok: true,
    changed,
    status: readEngineStatus({ ...opts, home }),
  };
}
