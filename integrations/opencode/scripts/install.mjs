#!/usr/bin/env node
/**
 * trace-mcp OpenCode integration installer / verifier / uninstaller.
 *
 * Usage:
 *   node scripts/install.mjs install   [options]
 *   node scripts/install.mjs verify    [options]
 *   node scripts/install.mjs uninstall [options]
 *
 * Options:
 *   --project [dir]     Install into a project (<dir>/opencode.json + .opencode/trace-mcp)
 *                       instead of the global OpenCode config. Default dir: cwd.
 *   --home <dir>        Home directory to use (default: $HOME). Also used for the
 *                       config dir when --project is omitted.
 *   --config-dir <dir>  Explicit OpenCode config directory (default:
 *                       $XDG_CONFIG_HOME/opencode or $HOME/.config/opencode).
 *   --format <fmt>      Config format: auto | v1 | v2 (default: auto).
 *                       auto reads `opencode --version` (2.x → v2, 1.x → v1) and
 *                       existing config shape; falls back to v2 when unknown.
 *   --preset <name>     trace-mcp preset passed as `serve --preset <name>` (default: minimal).
 *   --bin <path>        trace-mcp executable (default: trace-mcp).
 *   --server <name>     MCP server key in OpenCode config (default: trace).
 *   --dry-run           Show what would change without writing anything.
 *   --json              Machine-readable output (verify).
 *   --live              Also run `opencode mcp list --standalone`,
 *                       `opencode plugin list --standalone` and
 *                       `opencode debug config --standalone` (never touches the
 *                       user's background service).
 *   --no-backup         Do not keep a backup of a modified config file.
 *
 * The script copies the integration's plugin/, instructions/, skills/ and
 * commands/ into a self-contained directory, merges config idempotently, and
 * never touches unrelated OpenCode settings.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import {
  buildTraceGuardPermissions,
  mergeInstructions,
  mergeMcpEntry,
  mergeMcpV2Entry,
  mergePermissionsV2,
  mergePluginEntry,
  mergePluginsV2,
  mergeSkillsPath,
} from '../plugin/lib/config.ts';

const INTEGRATION_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const ASSET_DIRS = ['plugin', 'instructions', 'skills', 'commands'];
const COMMAND_FILES = ['trace-context.md', 'trace-impact.md'];
const COMMAND_DIRNAME = 'commands';

export function parseArgs(argv) {
  const opts = {
    command: 'install',
    project: undefined,
    projectFlag: false,
    home: undefined,
    configDir: undefined,
    format: 'auto',
    preset: 'minimal',
    bin: 'trace-mcp',
    serverName: 'trace',
    dryRun: false,
    json: false,
    live: false,
    backup: true,
  };
  const args = [...argv];
  if (args[0] && ['install', 'verify', 'uninstall'].includes(args[0])) {
    opts.command = args.shift();
  } else if (args[0] === '--help' || args[0] === '-h') {
    opts.command = 'help';
    return opts;
  }
  while (args.length > 0) {
    const a = args.shift();
    switch (a) {
      case '--project': {
        opts.projectFlag = true;
        if (args[0] && !args[0].startsWith('--')) opts.project = path.resolve(args.shift());
        else opts.project = path.resolve(process.cwd());
        break;
      }
      case '--home':
        opts.home = path.resolve(args.shift());
        break;
      case '--config-dir':
        opts.configDir = path.resolve(args.shift());
        break;
      case '--format': {
        const v = String(args.shift() ?? '').toLowerCase();
        if (!['auto', 'v1', 'v2'].includes(v)) throw new Error(`Unknown --format: ${v}`);
        opts.format = v;
        break;
      }
      case '--preset':
        opts.preset = args.shift();
        break;
      case '--bin':
        opts.bin = args.shift();
        break;
      case '--server':
        opts.serverName = args.shift();
        break;
      case '--dry-run':
        opts.dryRun = true;
        break;
      case '--json':
        opts.json = true;
        break;
      case '--live':
        opts.live = true;
        break;
      case '--no-backup':
        opts.backup = false;
        break;
      case '--help':
      case '-h':
        opts.command = 'help';
        return opts;
      default:
        throw new Error(`Unknown argument: ${a}`);
    }
  }
  return opts;
}

const HELP = `trace-mcp OpenCode integration

Usage:
  node scripts/install.mjs install   [--project [dir]] [--home dir] [--format auto|v1|v2] [--preset name] [--bin path] [--dry-run]
  node scripts/install.mjs verify    [--project [dir]] [--home dir] [--json] [--live]
  node scripts/install.mjs uninstall [--project [dir]] [--home dir] [--dry-run]

Scopes:
  global (default)  config: $OPENCODE_CONFIG or $XDG_CONFIG_HOME/opencode/opencode.json(c)
                    assets: <config-dir>/trace-mcp/{plugin,instructions,skills,commands}
                    commands: <config-dir>/commands/trace-{context,impact}.md
  project           config: <project>/opencode.json(c)
                    assets: <project>/.opencode/trace-mcp/{plugin,instructions,skills,commands}
                    commands: <project>/.opencode/commands/trace-{context,impact}.md

Formats:
  v2 (OpenCode 2.x)  mcp.servers.<name> (Code Mode by default: no codemode flag), plugins: [{package, options}], skills: [path]
  v1 (OpenCode 1.x)  mcp.<name> (enabled: true), plugin: [file], skills: {paths: [path]}
`;

export function resolveTargets(opts) {
  const home = opts.home || process.env.HOME || os.homedir();
  const isProject = !!opts.projectFlag;
  const projectDir = isProject ? path.resolve(opts.project || process.cwd()) : undefined;
  let configDir = opts.configDir;
  if (!configDir) {
    if (projectDir) configDir = projectDir;
    else {
      const xdg = process.env.XDG_CONFIG_HOME || path.join(home, '.config');
      configDir = path.join(xdg, 'opencode');
    }
  }
  const explicitConfig = process.env.OPENCODE_CONFIG;
  let configFile;
  if (explicitConfig) {
    configFile = path.resolve(explicitConfig);
  } else if (projectDir) {
    const jsonc = path.join(projectDir, 'opencode.jsonc');
    configFile = fs.existsSync(jsonc) ? jsonc : path.join(projectDir, 'opencode.json');
  } else {
    const jsonc = path.join(configDir, 'opencode.jsonc');
    configFile = fs.existsSync(jsonc) ? jsonc : path.join(configDir, 'opencode.json');
  }
  const installRoot = projectDir
    ? path.join(projectDir, '.opencode', 'trace-mcp')
    : path.join(configDir, 'trace-mcp');
  const commandDir = projectDir
    ? path.join(projectDir, '.opencode', COMMAND_DIRNAME)
    : path.join(configDir, COMMAND_DIRNAME);

  return {
    home,
    isProject,
    projectDir,
    configDir,
    configFile,
    installRoot,
    pluginDir: path.join(installRoot, 'plugin'),
    pluginEntry: path.join(installRoot, 'plugin', 'trace-mcp.ts'),
    instructionsPath: path.join(installRoot, 'instructions', 'trace-mcp.md'),
    skillsPath: path.join(installRoot, 'skills'),
    commandDir,
  };
}

/** Minimal JSONC reader: strips // and block comments and trailing commas. */
export function parseJsonc(text) {
  let out = '';
  let inString = false;
  let quote = '';
  let i = 0;
  while (i < text.length) {
    const ch = text[i];
    const next = text[i + 1];
    if (inString) {
      out += ch;
      if (ch === '\\') {
        out += next ?? '';
        i += 2;
        continue;
      }
      if (ch === quote) inString = false;
      i += 1;
      continue;
    }
    if (ch === '"' || ch === "'") {
      inString = true;
      quote = ch;
      out += ch;
      i += 1;
      continue;
    }
    if (ch === '/' && next === '/') {
      while (i < text.length && text[i] !== '\n') i += 1;
      continue;
    }
    if (ch === '/' && next === '*') {
      i += 2;
      while (i < text.length && !(text[i] === '*' && text[i + 1] === '/')) i += 1;
      i += 2;
      continue;
    }
    out += ch;
    i += 1;
  }
  out = out.replace(/,\s*([}\]])/g, '$1');
  return JSON.parse(out || '{}');
}

function readConfig(configFile) {
  if (!fs.existsSync(configFile)) return { exists: false, config: {} };
  const raw = fs.readFileSync(configFile, 'utf-8');
  return { exists: true, config: parseJsonc(raw) };
}

function writeConfig(configFile, config, backup) {
  const dir = path.dirname(configFile);
  fs.mkdirSync(dir, { recursive: true });
  if (backup && fs.existsSync(configFile)) {
    const bak = `${configFile}.trace-mcp.bak`;
    if (!fs.existsSync(bak)) fs.copyFileSync(configFile, bak);
  }
  fs.writeFileSync(configFile, `${JSON.stringify(config, null, 2)}\n`, 'utf-8');
}

function copyRecursive(src, dest) {
  const stat = fs.statSync(src);
  if (stat.isDirectory()) {
    fs.mkdirSync(dest, { recursive: true });
    for (const entry of fs.readdirSync(src)) {
      if (entry === 'node_modules' || entry === '.git') continue;
      copyRecursive(path.join(src, entry), path.join(dest, entry));
    }
  } else {
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.copyFileSync(src, dest);
  }
}

/** Detect the installed OpenCode major version, if the CLI is available. */
export function detectCliFormat(bin = process.env.OPENCODE_BIN || 'opencode') {
  try {
    const res = spawnSync(bin, ['--version'], { encoding: 'utf-8', timeout: 10_000 });
    if (res.status !== 0 || !res.stdout) return null;
    const m = /(\d+)\.(\d+)/.exec(res.stdout);
    if (!m) return null;
    const major = Number(m[1]);
    if (major >= 2) return 'v2';
    if (major === 1) return 'v1';
    return null;
  } catch {
    return null;
  }
}

/** Resolve the config format to write/verify. */
export function resolveFormat(opts, config = {}) {
  if (opts.format && opts.format !== 'auto') return opts.format;
  // Existing native v2 markers win over CLI detection.
  if (
    config &&
    typeof config === 'object' &&
    ((config.plugins && Array.isArray(config.plugins)) ||
      (config.mcp &&
        typeof config.mcp === 'object' &&
        config.mcp.servers &&
        typeof config.mcp.servers === 'object'))
  ) {
    return 'v2';
  }
  const detected = detectCliFormat();
  if (detected) return detected;
  // No CLI and no v2 markers: inspect the config we have. v1 plugin tuples /
  // flat mcp entries imply v1; otherwise default to the current v2 format.
  if (
    config &&
    typeof config === 'object' &&
    (config.plugin ||
      (config.mcp && typeof config.mcp === 'object' && Object.keys(config.mcp).length > 0))
  ) {
    return 'v1';
  }
  return 'v2';
}

export function install(opts) {
  const targets = resolveTargets(opts);
  const { config: initial } = readConfig(targets.configFile);
  const format = resolveFormat(opts, initial);
  const report = {
    scope: targets.projectDir ? 'project' : 'global',
    format,
    ...targets,
    copied: [],
    changed: [],
    configFile: targets.configFile,
  };

  if (!opts.dryRun) {
    for (const dir of ASSET_DIRS) {
      const src = path.join(INTEGRATION_ROOT, dir);
      if (!fs.existsSync(src)) continue;
      copyRecursive(src, path.join(targets.installRoot, dir));
      report.copied.push(path.join(targets.installRoot, dir));
    }
  } else {
    for (const dir of ASSET_DIRS) {
      const src = path.join(INTEGRATION_ROOT, dir);
      if (fs.existsSync(src)) report.copied.push(path.join(targets.installRoot, dir));
    }
  }

  let config = initial;
  const apply = (res) => {
    config = res.config;
    report.changed.push(...res.changed);
  };

  if (format === 'v2') {
    apply(
      mergeMcpV2Entry(config, { serverName: opts.serverName, bin: opts.bin, preset: opts.preset }),
    );
    apply(mergeInstructions(config, targets.instructionsPath));
    apply(mergePermissionsV2(config)); // host backstop: deny native read/edit on source code
    // Skills are not listed in v2: the plugin hints carry the protocol, and the
    // skill catalog costs prompt tokens on every request.
    apply(
      mergePluginsV2(config, targets.pluginDir, {
        preset: opts.preset,
        bin: opts.bin,
        guardOptions: { stopAfterPack: true, allowTargetedReads: false },
      }),
    );
  } else {
    apply(
      mergeMcpEntry(config, { serverName: opts.serverName, bin: opts.bin, preset: opts.preset }),
    );
    apply(mergeInstructions(config, targets.instructionsPath));
    apply(mergeSkillsPath(config, targets.skillsPath));
    apply(mergePluginEntry(config, targets.pluginEntry));
  }

  // Command files: copy into OpenCode's command discovery dir (not referenced in config).
  const commandDest = targets.commandDir;
  const commandSrc = path.join(INTEGRATION_ROOT, 'commands');
  if (fs.existsSync(commandSrc)) {
    for (const file of COMMAND_FILES) {
      const src = path.join(commandSrc, file);
      if (!fs.existsSync(src)) continue;
      const dest = path.join(commandDest, file);
      report.copied.push(dest);
      if (!opts.dryRun) {
        fs.mkdirSync(commandDest, { recursive: true });
        fs.writeFileSync(dest, fs.readFileSync(src));
      }
    }
  }

  if (report.changed.length > 0) {
    if (!opts.dryRun) writeConfig(targets.configFile, config, opts.backup);
  } else if (!fs.existsSync(targets.configFile)) {
    if (!opts.dryRun) writeConfig(targets.configFile, config, false);
  }

  report.ok = true;
  return report;
}

export function verify(opts) {
  const targets = resolveTargets(opts);
  const checks = [];
  const add = (name, ok, detail) => checks.push({ name, ok: !!ok, detail });

  let config = {};
  let configExists = false;
  let parseError = null;
  try {
    const read = readConfig(targets.configFile);
    config = read.config;
    configExists = read.exists;
  } catch (err) {
    parseError = err;
  }
  if (parseError)
    add('config.parse', false, `Failed to parse ${targets.configFile}: ${parseError.message}`);
  if (!configExists) add('config.exists', false, `Config not found: ${targets.configFile}`);
  else add('config.exists', true, targets.configFile);

  const format = resolveFormat(opts, config);
  const mcpRoot = config.mcp && typeof config.mcp === 'object' ? config.mcp : undefined;
  const mcpV2 =
    mcpRoot && typeof mcpRoot.servers === 'object' ? mcpRoot.servers[opts.serverName] : undefined;
  const mcpV1 = mcpRoot ? mcpRoot[opts.serverName] : undefined;
  const mcp = format === 'v2' ? (mcpV2 ?? mcpV1) : (mcpV1 ?? mcpV2);
  const mcpKey =
    format === 'v2' && mcpV2 ? `mcp.servers.${opts.serverName}` : `mcp.${opts.serverName}`;

  if (!mcp || typeof mcp !== 'object') {
    add('mcp.entry', false, `${mcpKey} missing in ${targets.configFile}`);
  } else {
    const cmd = Array.isArray(mcp.command) ? mcp.command : [];
    const serve = cmd.includes('serve');
    add('mcp.entry', true, `${mcpKey}: ${JSON.stringify(mcp)}`);
    add(
      'mcp.command',
      serve,
      serve
        ? `command: ${cmd.join(' ')}`
        : `command does not include "serve": ${JSON.stringify(cmd)}`,
    );
    const envPreset = mcp.environment && mcp.environment.TRACE_MCP_PRESET;
    const presetFlag = cmd.some((c) => c === '--preset' || c.startsWith('--preset='));
    add(
      'mcp.preset',
      presetFlag || envPreset,
      presetFlag
        ? '--preset present in command'
        : envPreset
          ? `TRACE_MCP_PRESET=${envPreset}`
          : 'no --preset flag and no TRACE_MCP_PRESET',
    );
    const enabled = format === 'v2' ? mcp.disabled !== true : mcp.enabled !== false;
    add('mcp.enabled', enabled, enabled ? 'enabled' : 'mcp entry is disabled');
  }

  const instructions = Array.isArray(config.instructions) ? config.instructions : [];
  const instEntry = instructions.find((p) => typeof p === 'string' && p.includes('trace-mcp'));
  add('instructions.config', !!instEntry, instEntry ?? 'no trace-mcp entry in instructions[]');
  add(
    'instructions.file',
    !!instEntry && fs.existsSync(instEntry),
    instEntry && fs.existsSync(instEntry)
      ? instEntry
      : `missing file: ${instEntry ?? targets.instructionsPath}`,
  );

  // skills: v2 array or legacy object paths
  let skillPath = null;
  if (Array.isArray(config.skills)) {
    skillPath = config.skills.find((p) => typeof p === 'string' && p.includes('trace-mcp'));
  } else if (config.skills && Array.isArray(config.skills.paths)) {
    skillPath = config.skills.paths.find((p) => typeof p === 'string' && p.includes('trace-mcp'));
  }
  if (skillPath) add('skills.config', true, skillPath);
  else if (format === 'v2')
    add('skills.config', true, 'skipped in v2 (not listed to save prompt tokens)');
  else add('skills.config', false, 'no trace-mcp entry in skills');
  const skillFile = skillPath
    ? path.join(skillPath, 'trace-mcp', 'SKILL.md')
    : path.join(targets.skillsPath, 'trace-mcp', 'SKILL.md');
  add(
    'skills.file',
    fs.existsSync(skillFile),
    fs.existsSync(skillFile) ? skillFile : `missing: ${skillFile}`,
  );
  if (format === 'v2') {
    const perms = Array.isArray(config.permissions) ? config.permissions : [];
    const wanted = buildTraceGuardPermissions();
    const key = (r) => `${r?.action}\u0000${r?.resource}\u0000${r?.effect}`;
    const have = new Set(perms.map(key));
    const missing = wanted.filter((r) => !have.has(key(r)));
    add(
      'permissions.code_ext',
      missing.length === 0,
      missing.length === 0
        ? `${wanted.length} native read/edit deny rules present`
        : `${missing.length}/${wanted.length} permission rules missing`,
    );
  }

  // plugin entry: v2 `plugins` (string dir or {package, options}) or v1 `plugin`
  let pluginEntry;
  if (Array.isArray(config.plugins)) {
    pluginEntry = config.plugins.find((p) => {
      const val = typeof p === 'string' ? p : p && typeof p === 'object' ? p.package : undefined;
      return typeof val === 'string' && val.includes('trace-mcp');
    });
  }
  if (!pluginEntry && Array.isArray(config.plugin)) {
    pluginEntry = config.plugin.find((p) => {
      const val = Array.isArray(p) ? p[0] : p;
      return typeof val === 'string' && val.includes('trace-mcp');
    });
  }
  add(
    'plugin.config',
    !!pluginEntry,
    pluginEntry ? JSON.stringify(pluginEntry) : 'no trace-mcp plugin entry',
  );
  let pluginPath;
  if (pluginEntry) {
    if (typeof pluginEntry === 'string') pluginPath = pluginEntry;
    else if (Array.isArray(pluginEntry)) pluginPath = pluginEntry[0];
    else if (pluginEntry.package) pluginPath = pluginEntry.package;
  }
  add(
    'plugin.file',
    !!pluginPath && fs.existsSync(pluginPath),
    pluginPath && fs.existsSync(pluginPath)
      ? pluginPath
      : `missing: ${pluginPath ?? targets.pluginEntry}`,
  );
  if (pluginPath && fs.existsSync(pluginPath)) {
    const entryFile = fs.statSync(pluginPath).isDirectory()
      ? path.join(pluginPath, 'trace-mcp.ts')
      : pluginPath;
    add(
      'plugin.entry',
      fs.existsSync(entryFile),
      fs.existsSync(entryFile) ? entryFile : `missing: ${entryFile}`,
    );
    const hasLib = fs.existsSync(path.join(path.dirname(entryFile), 'lib', 'guard.ts'));
    add(
      'plugin.lib',
      hasLib,
      hasLib ? 'lib/guard.ts present' : 'plugin/lib/ missing next to entry',
    );
    const pkg = path.join(path.dirname(entryFile), 'package.json');
    if (fs.statSync(pluginPath).isDirectory()) {
      add('plugin.package', fs.existsSync(pkg), fs.existsSync(pkg) ? pkg : `missing: ${pkg}`);
    }
  }

  for (const file of COMMAND_FILES) {
    const dest = path.join(targets.commandDir, file);
    add(`command.${file}`, fs.existsSync(dest), fs.existsSync(dest) ? dest : `missing: ${dest}`);
  }

  // trace-mcp binary on PATH (optional; MCP may use an absolute --bin)
  if (opts.bin && !path.isAbsolute(opts.bin)) {
    const which = process.platform === 'win32' ? 'where' : 'which';
    const res = spawnSync(which, [opts.bin], { encoding: 'utf-8' });
    const found = res.status === 0 && res.stdout.trim().length > 0;
    add(
      'bin.path',
      found,
      found ? res.stdout.trim().split('\n')[0] : `${opts.bin} not found on PATH`,
    );
  }

  if (opts.live) {
    const opencode = process.env.OPENCODE_BIN || 'opencode';
    const env = { ...process.env, HOME: targets.home };
    for (const key of [
      'OPENCODE',
      'OPENCODE_CONFIG',
      'OPENCODE_CONFIG_CONTENT',
      'OPENCODE_CLIENT',
      'OPENCODE_SESSION_ID',
      'OPENCODE_TERMINAL',
      'OPENCODE_DB',
    ]) {
      delete env[key];
    }
    if (!targets.isProject) {
      env.XDG_CONFIG_HOME = path.dirname(targets.configDir);
    }
    if (path.dirname(targets.configDir) === path.join(targets.home, '.config')) {
      delete env.XDG_CONFIG_HOME;
    }
    // `--standalone` runs a private server instead of the user's background
    // one, so verification never touches their session. Note that OpenCode's
    // `mcp list` / `plugin list` in standalone mode may not surface global
    // config; `debug config --standalone` is authoritative for the file.
    const liveChecks = [
      ['mcp', 'list', '--standalone'],
      ['plugin', 'list', '--standalone'],
      ['debug', 'config', '--standalone'],
    ];
    for (const sub of liveChecks) {
      const res = spawnSync(opencode, sub, { encoding: 'utf-8', env, timeout: 30_000 });
      const out = (res.stdout || '').trim();
      const err = (res.stderr || res.error?.message || '').trim();
      let ok = res.status === 0;
      if (ok && sub[0] === 'debug')
        ok = out.includes('trace-mcp') || out.includes(`"${opts.serverName}"`);
      add(
        `live.opencode.${sub.filter((s) => !s.startsWith('--')).join('.')}`,
        ok,
        ok ? out.split('\n').slice(0, 15).join('\n') : err || 'failed',
      );
    }
  }

  return { ok: checks.every((c) => c.ok), format, checks, targets };
}

export function uninstall(opts) {
  const targets = resolveTargets(opts);
  const report = { changed: [], removed: [], configFile: targets.configFile };
  const { exists, config: initial } = readConfig(targets.configFile);
  if (exists) {
    const config = JSON.parse(JSON.stringify(initial));
    const ours = (entry) => {
      const cmd = Array.isArray(entry?.command) ? entry.command : [];
      return (
        cmd.some((c) => String(c).includes(path.basename(opts.bin))) ||
        cmd.some((c) => String(c).includes('trace-mcp'))
      );
    };
    if (config.mcp && typeof config.mcp === 'object') {
      if (config.mcp[opts.serverName] && ours(config.mcp[opts.serverName])) {
        delete config.mcp[opts.serverName];
        report.changed.push(`mcp.${opts.serverName}`);
      }
      if (config.mcp.servers && typeof config.mcp.servers === 'object') {
        if (config.mcp.servers[opts.serverName] && ours(config.mcp.servers[opts.serverName])) {
          delete config.mcp.servers[opts.serverName];
          report.changed.push(`mcp.servers.${opts.serverName}`);
        }
        if (Object.keys(config.mcp.servers).length === 0) delete config.mcp.servers;
      }
      if (Object.keys(config.mcp).length === 0) delete config.mcp;
    }
    if (Array.isArray(config.permissions)) {
      const oursKeys = new Set(
        buildTraceGuardPermissions().map((r) => `${r.action}\u0000${r.resource}\u0000${r.effect}`),
      );
      const next = config.permissions.filter(
        (r) => !oursKeys.has(`${r?.action}\u0000${r?.resource}\u0000${r?.effect}`),
      );
      if (next.length !== config.permissions.length) {
        if (next.length === 0) delete config.permissions;
        else config.permissions = next;
        report.changed.push('permissions');
      }
    }
    if (Array.isArray(config.instructions)) {
      const next = config.instructions.filter(
        (p) => !(typeof p === 'string' && p.startsWith(targets.installRoot)),
      );
      if (next.length !== config.instructions.length) {
        config.instructions = next;
        if (next.length === 0) delete config.instructions;
        report.changed.push('instructions');
      }
    }
    if (Array.isArray(config.skills)) {
      const next = config.skills.filter(
        (p) => !(typeof p === 'string' && p.startsWith(targets.installRoot)),
      );
      if (next.length !== config.skills.length) {
        config.skills = next;
        if (next.length === 0) delete config.skills;
        report.changed.push('skills');
      }
    } else if (config.skills && Array.isArray(config.skills.paths)) {
      const next = config.skills.paths.filter(
        (p) => !(typeof p === 'string' && p.startsWith(targets.installRoot)),
      );
      if (next.length !== config.skills.paths.length) {
        config.skills.paths = next;
        if (next.length === 0) delete config.skills.paths;
        if (Object.keys(config.skills).length === 0) delete config.skills;
        report.changed.push('skills.paths');
      }
    }
    const removeEntries = (list) =>
      list.filter((p) => {
        const val = Array.isArray(p) ? p[0] : typeof p === 'string' ? p : p?.package;
        return !(typeof val === 'string' && val.startsWith(targets.installRoot));
      });
    if (Array.isArray(config.plugin)) {
      const next = removeEntries(config.plugin);
      if (next.length !== config.plugin.length) {
        config.plugin = next;
        if (next.length === 0) delete config.plugin;
        report.changed.push('plugin');
      }
    }
    if (Array.isArray(config.plugins)) {
      const next = removeEntries(config.plugins);
      if (next.length !== config.plugins.length) {
        config.plugins = next;
        if (next.length === 0) delete config.plugins;
        report.changed.push('plugins');
      }
    }
    if (report.changed.length > 0 && !opts.dryRun) {
      writeConfig(targets.configFile, config, opts.backup);
    }
  }
  if (fs.existsSync(targets.installRoot)) {
    report.removed.push(targets.installRoot);
    if (!opts.dryRun) fs.rmSync(targets.installRoot, { recursive: true, force: true });
  }
  for (const file of COMMAND_FILES) {
    const dest = path.join(targets.commandDir, file);
    if (fs.existsSync(dest)) {
      report.removed.push(dest);
      if (!opts.dryRun) fs.rmSync(dest, { force: true });
    }
  }
  report.ok = true;
  return report;
}

async function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (err) {
    console.error(`error: ${err.message}`);
    process.exit(2);
  }
  if (opts.command === 'help') {
    console.log(HELP);
    return;
  }
  if (opts.command === 'install') {
    const report = install(opts);
    console.log(
      `${opts.dryRun ? 'DRY RUN — ' : ''}installed trace-mcp OpenCode integration (${report.scope}, ${report.format})`,
    );
    console.log(`  config: ${report.configFile}`);
    console.log(`  assets: ${report.installRoot}`);
    console.log(
      `  changed: ${report.changed.length ? report.changed.join(', ') : '(none — already installed)'}`,
    );
    if (report.copied.length) console.log(`  copied: ${report.copied.length} path(s)`);
    return;
  }
  if (opts.command === 'verify') {
    const report = verify(opts);
    if (opts.json) {
      console.log(JSON.stringify(report, null, 2));
    } else {
      console.log(`format: ${report.format}`);
      for (const c of report.checks) {
        console.log(`${c.ok ? '✓' : '✗'} ${c.name}${c.detail ? ` — ${c.detail}` : ''}`);
      }
      console.log(report.ok ? '\nAll checks passed.' : '\nSome checks failed.');
    }
    process.exitCode = report.ok ? 0 : 1;
    return;
  }
  if (opts.command === 'uninstall') {
    const report = uninstall(opts);
    console.log(`${opts.dryRun ? 'DRY RUN — ' : ''}removed trace-mcp OpenCode integration`);
    console.log(
      `  changed: ${report.changed.length ? report.changed.join(', ') : '(no config changes)'}`,
    );
    console.log(`  removed: ${report.removed.length ? report.removed.join(', ') : '(no files)'}`);
    return;
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
