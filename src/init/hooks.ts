/**
 * Guard hook installation and management.
 * Extracted from the setup-hooks CLI command for reuse by init/upgrade.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { atomicWriteJson } from '../utils/atomic-write.js';
import { buildToolPrefixMigrationStep } from '../utils/path-migration.js';
import { readIfExists } from '../utils/safe-fs.js';
import { withPs1Bom } from './ps1-bom.js';
import type { InitStepResult } from './types.js';
import {
  GUARD_HOOK_VERSION,
  MIRROR_HOOK_VERSION,
  PACK_LATCH_HOOK_VERSION,
  PRECOMPACT_HOOK_VERSION,
  REINDEX_HOOK_VERSION,
  SESSION_END_HOOK_VERSION,
  SESSION_START_HOOK_VERSION,
  STOP_HOOK_VERSION,
  USER_PROMPT_SUBMIT_HOOK_VERSION,
  WORKTREE_HOOK_VERSION,
} from './types.js';
import { getHomeDir } from './home.js';

const IS_WINDOWS = process.platform === 'win32';
const HOOK_EXT = IS_WINDOWS ? '.cmd' : '.sh';

/**
 * Windows-only PowerShell shim that runs a .cmd hook inside a hidden console.
 * Installed alongside every Windows hook (see WINDOWS_HIDDEN_AUX). See the
 * script header and issue #230 for why plain `cmd /c` is not used on Windows.
 */
const HIDDEN_RUN_PS1 = 'trace-mcp-hidden-run.ps1';

/**
 * Aux-file descriptor injected into every hook on Windows so the hidden-run
 * shim is always present next to the .cmd it launches.
 */
const WINDOWS_HIDDEN_AUX: { file: string; platforms?: NodeJS.Platform[] } = {
  file: HIDDEN_RUN_PS1,
  platforms: ['win32'],
};

/**
 * Build the hook command string — platform-aware.
 *
 * On non-Windows the hook path is executed directly.
 *
 * On Windows the hook is a .cmd, but registering it as `cmd /c "...cmd"` makes
 * a visible console window flash on every invocation (issue #230). Instead we
 * launch a hidden PowerShell shim that runs the .cmd inside a hidden console:
 *
 *   powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass
 *     -WindowStyle Hidden -File "<dir>\trace-mcp-hidden-run.ps1" "<dir>\<hook>.cmd"
 *
 * The shim forwards stdin (the hook JSON payload), relays stdout/stderr, and
 * propagates the exit code, so hook behavior is identical — just windowless.
 *
 * Claude Code does not substitute {{tool_name}} in hook commands; tool info
 * is delivered to the hook via stdin JSON. Hooks read `tool_name` from stdin,
 * so no env var prefix is needed.
 */
function hookCommand(hookPath: string): string {
  if (!IS_WINDOWS) return hookPath;
  const shim = path.join(path.dirname(hookPath), HIDDEN_RUN_PS1);
  return `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File "${shim}" "${hookPath}"`;
}

function plainHookCommand(hookPath: string): string {
  return hookCommand(hookPath);
}

// --- Client directories (Claude + Claw) ---

interface ClientDir {
  configDir: string; // e.g. '.claude'
  hooksSubdir: string; // e.g. '.claude/hooks'
}

const CLIENTS: ClientDir[] = [
  { configDir: '.claude', hooksSubdir: path.join('.claude', 'hooks') },
  { configDir: '.claw', hooksSubdir: path.join('.claw', 'hooks') },
];

// --- Hook descriptors ---

interface HookDescriptor {
  scriptName: string; // e.g. 'trace-mcp-guard'
  settingsKey: string; // e.g. 'PreToolUse' or 'PostToolUse' or 'PreCompact'
  matcher?: string; // e.g. 'Read|Grep|Glob|Bash|Agent' (optional — PreCompact has none)
  version: string;
  dryRunLabel: string;
  /** If true, use plain command (no CLAUDE_TOOL_NAME env var) */
  plainCommand?: boolean;
  /**
   * Host `permissions.deny` rules merged into the client settings alongside
   * the hook (Claude Code rule syntax, e.g. `Bash(cat:*)` or a Read glob).
   * Removed again on uninstall.
   */
  permissionsDeny?: readonly string[];
  /**
   * Aux file basenames to copy alongside the main script into the same hooks dir.
   * Used for platform-specific helpers like Windows .ps1 companions.
   * Per entry: { file: 'trace-mcp-guard-read.ps1', platforms: ['win32'] }
   * platforms=undefined means all platforms.
   */
  auxFiles?: Array<{ file: string; platforms?: NodeJS.Platform[] }>;
}

/**
 * Code extensions the Claude Code `permissions.deny` backstop blocks for Read.
 * Mirrors the OpenCode backstop list (integrations/opencode/plugin/lib/config.ts)
 * so both clients protect the same source surface. Non-code files (`.md`,
 * `.json`, `.yaml`, `.toml`, `.txt`, lockfiles — anything not listed) stay
 * readable.
 */
export const CLAUDE_CODE_EXTENSIONS: readonly string[] = [
  'ts',
  'tsx',
  'js',
  'jsx',
  'mjs',
  'cjs',
  'py',
  'pyi',
  'go',
  'rs',
  'java',
  'kt',
  'kts',
  'rb',
  'php',
  'cs',
  'cpp',
  'c',
  'h',
  'hpp',
  'swift',
  'scala',
  'vue',
  'svelte',
  'astro',
];

/**
 * Source directories whose contents the Read deny covers even when the file has
 * no code extension (framework routes/templates/migrations, test fixtures...).
 * Deliberately excludes `docs` and `config` so documentation and configuration
 * reads stay allowed.
 */
export const CLAUDE_SOURCE_DIRS: readonly string[] = [
  'src',
  'lib',
  'packages',
  'apps',
  'app',
  'server',
  'client',
  'pkg',
  'internal',
  'modules',
  'services',
  'pipelines',
  'cmd',
  'tests',
  'test',
  'specs',
  'spec',
  'features',
  'feature',
  'routes',
  'database',
  'templates',
  'migrations',
  'bootstrap',
  'public',
  'traits',
  'entities',
  'domain',
  'infra',
];

/**
 * The static host-layer backstop for Claude Code (verified in 2.1.358). It is
 * **opt-in strict only** (`installGuardHook({ enforce: 'strict' })`, i.e.
 * `setup-hooks --strict`): host denies ignore GUARD_MODE/TraceMCP_ENFORCE, so
 * a default install must not hard-block users who choose coach/off/advisory.
 *
 *   - Read glob rules for code extensions and source trees — code files and
 *     source trees can only be read through trace-mcp; docs/config stay
 *     readable;
 *   - Edit/Write glob rules for the .trace-mcp state dir — the guard state
 *     (`guard-mode`) is not agent-writable.
 *
 * No static `Bash(cat|grep|rg|find:*)` denies: they are path-unaware and
 * would block documented non-code reads (`cat package.json`,
 * `grep docs/`, `find . -name "*.md"`). The Bash layer stays the guard hook,
 * which classifies the command and honours the mode.
 *
 * Rule syntax is the verified `Tool(specifier)` form; the `Read(file_path=...)`
 * key=value form is inert in 2.1.358. A Read deny short-circuits the
 * PreToolUse hook for that Read (the model sees the bare permission message).
 */
export function buildClaudeGuardDenyRules(): string[] {
  const rules: string[] = [];
  for (const ext of CLAUDE_CODE_EXTENSIONS) rules.push(`Read(**/*.${ext})`);
  for (const dir of CLAUDE_SOURCE_DIRS) rules.push(`Read(**/${dir}/**)`);
  rules.push('Edit(**/.trace-mcp/**)', 'Write(**/.trace-mcp/**)');
  return rules;
}

/**
 * Merge `permissions.deny` rules into a settings object, keeping every
 * existing permission (allow/ask/defaultMode/other deny rules) intact.
 * Returns the rules that were actually added (empty → nothing changed).
 */
export function mergeClaudePermissionDeny(
  settings: Record<string, unknown>,
  rules: readonly string[],
): string[] {
  const current = settings.permissions;
  const perms: Record<string, unknown> =
    current && typeof current === 'object' && !Array.isArray(current)
      ? { ...(current as Record<string, unknown>) }
      : {};
  const existingRaw = Array.isArray(perms.deny) ? perms.deny : [];
  const existing = existingRaw.filter((r): r is string => typeof r === 'string');
  const have = new Set(existing);
  const added = rules.filter((r) => !have.has(r));
  if (added.length === 0 && existing.length === existingRaw.length) return [];
  perms.deny = [...existing, ...added];
  settings.permissions = perms;
  return added;
}

/**
 * Remove specific `permissions.deny` rules (the ones this tool recorded as
 * added) from a settings object, preserving unrelated rules and other
 * permission keys. Returns the rules that were actually removed.
 */
export function removeClaudePermissionDeny(
  settings: Record<string, unknown>,
  rules: readonly string[],
): string[] {
  const current = settings.permissions;
  if (!current || typeof current !== 'object' || Array.isArray(current)) return [];
  const perms: Record<string, unknown> = { ...(current as Record<string, unknown>) };
  if (!Array.isArray(perms.deny)) return [];
  const ours = new Set(rules);
  const removed: string[] = [];
  const next = perms.deny.filter((r: unknown) => {
    if (typeof r === 'string' && ours.has(r)) {
      removed.push(r);
      return false;
    }
    return true;
  });
  if (removed.length === 0) return [];
  if (next.length === 0) delete perms.deny;
  else perms.deny = next;
  if (Object.keys(perms).length === 0) delete settings.permissions;
  else settings.permissions = perms;
  return removed;
}

/**
 * Ownership record for deny rules WE added, keyed by absolute settings path.
 * Without it uninstall could not tell a pre-existing user rule (e.g. a Read
 * deny for the src tree) apart from one trace-mcp added, and would delete the
 * user's own rule. Lives next to the installed hook script.
 */
type PermissionOwnership = Record<string, string[]>;

function permissionRecordFile(client: ClientDir): string {
  return path.join(getHomeDir(), client.hooksSubdir, 'trace-mcp-guard.permissions.json');
}

function readPermissionRecord(client: ClientDir): PermissionOwnership {
  try {
    const raw = readIfExists(permissionRecordFile(client));
    if (raw === null) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const out: PermissionOwnership = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (Array.isArray(value)) {
        out[key] = value.filter((x): x is string => typeof x === 'string');
      }
    }
    return out;
  } catch {
    return {};
  }
}

function writePermissionRecord(client: ClientDir, record: PermissionOwnership): void {
  const file = permissionRecordFile(client);
  if (Object.keys(record).length === 0) {
    if (fs.existsSync(file)) fs.unlinkSync(file);
    return;
  }
  ensureDir(path.dirname(file));
  atomicWriteJson(file, record);
}

const GUARD_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-guard',
  settingsKey: 'PreToolUse',
  // 2.1.358 exposes no Grep/Glob tools (kept for older builds); Write/Edit and
  // the trace MCP tools are matched too so the guard can protect .trace-mcp/
  // state, rewrite pack budgets and stop after a deliver/apply latch.
  matcher:
    'Read|Grep|Glob|Bash|Agent|Task|Write|Edit|MultiEdit|NotebookEdit|WebFetch|WebSearch|mcp__trace__.*|mcp__trace-mcp__.*|mcp__plugin_trace-mcp_trace__.*',
  version: GUARD_HOOK_VERSION,
  dryRunLabel: 'Would install guard hook',
  permissionsDeny: buildClaudeGuardDenyRules(),
  auxFiles: [
    // Windows-only PowerShell helper for the Read-handler repeat-read dedup.
    { file: 'trace-mcp-guard-read.ps1', platforms: ['win32'] },
    // Windows-only PowerShell helper for the .md doc-tour detection (v0.9).
    { file: 'trace-mcp-guard-md-tour.ps1', platforms: ['win32'] },
  ],
};

const REINDEX_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-reindex',
  settingsKey: 'PostToolUse',
  matcher: 'Edit|Write|MultiEdit',
  version: REINDEX_HOOK_VERSION,
  dryRunLabel: 'Would install reindex hook',
};

/**
 * One-shot pack latch (PostToolUse on trace MCP tools). Written by init /
 * setup-hooks next to the guard: the guard's post-pack / post-verify blocks
 * rely on this hook recording .pack-done and .verify-applied. Matches the same
 * trace tool names as the plugin's hooks.json.
 */
const PACK_LATCH_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-pack-latch',
  settingsKey: 'PostToolUse',
  matcher: 'mcp__plugin_trace-mcp_trace__.*|mcp__trace__.*|mcp__trace-mcp__.*',
  version: PACK_LATCH_HOOK_VERSION,
  dryRunLabel: 'Would install pack-latch hook',
  plainCommand: true,
};

/**
 * Read/Bash output mirror (TRA-750). Unlike every other hook here it rewrites
 * what the model sees, so it is opt-in: `trace-mcp init --mirror` installs it,
 * a plain init never does.
 */
const MIRROR_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-mirror',
  settingsKey: 'PostToolUse',
  matcher: 'Read|Bash',
  version: MIRROR_HOOK_VERSION,
  dryRunLabel: 'Would install Read/Bash mirror hook',
  plainCommand: true,
};

const PRECOMPACT_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-precompact',
  settingsKey: 'PreCompact',
  version: PRECOMPACT_HOOK_VERSION,
  dryRunLabel: 'Would install precompact hook',
  plainCommand: true,
};

const WORKTREE_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-worktree',
  settingsKey: 'WorktreeCreate',
  version: WORKTREE_HOOK_VERSION,
  dryRunLabel: 'Would install worktree hook',
  plainCommand: true,
};

// WorktreeRemove uses the same script but different settings key
const WORKTREE_REMOVE_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-worktree',
  settingsKey: 'WorktreeRemove',
  version: WORKTREE_HOOK_VERSION,
  dryRunLabel: 'Would install worktree remove hook',
  plainCommand: true,
};

// --- Lifecycle hooks ("memoir-style" active context injection) ---------
// These four hooks turn the project's decision memory into something Claude
// Code injects automatically across the session lifecycle. Without them the
// agent has to call get_wake_up / query_decisions / mine_sessions explicitly,
// which it rarely does. Modeled on the same install machinery as the guard +
// precompact hooks so they share install/uninstall/aux-file plumbing.

const SESSION_START_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-session-start',
  settingsKey: 'SessionStart',
  version: SESSION_START_HOOK_VERSION,
  dryRunLabel: 'Would install session-start hook',
  plainCommand: true,
};

const USER_PROMPT_SUBMIT_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-user-prompt-submit',
  settingsKey: 'UserPromptSubmit',
  version: USER_PROMPT_SUBMIT_HOOK_VERSION,
  dryRunLabel: 'Would install user-prompt-submit hook',
  plainCommand: true,
};

const PACK_RESET_HOOK: HookDescriptor = {
  ...USER_PROMPT_SUBMIT_HOOK,
  scriptName: 'trace-mcp-pack-reset',
};

const STOP_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-stop',
  settingsKey: 'Stop',
  version: STOP_HOOK_VERSION,
  dryRunLabel: 'Would install stop hook',
  plainCommand: true,
};

const SESSION_END_HOOK: HookDescriptor = {
  scriptName: 'trace-mcp-session-end',
  settingsKey: 'SessionEnd',
  version: SESSION_END_HOOK_VERSION,
  dryRunLabel: 'Would install session-end hook',
  plainCommand: true,
};

/**
 * All four lifecycle hooks. Exposed as a tuple for callers that want to
 * iterate (executeSteps, the upgrade path, the legacy cleanup tests) without
 * having to remember the individual exports.
 */
const LIFECYCLE_HOOKS: readonly HookDescriptor[] = [
  SESSION_START_HOOK,
  USER_PROMPT_SUBMIT_HOOK,
  STOP_HOOK,
  SESSION_END_HOOK,
] as const;

// --- Helpers ---

function hookDest(client: ClientDir, desc: HookDescriptor): string {
  return path.join(getHomeDir(), client.hooksSubdir, `${desc.scriptName}${HOOK_EXT}`);
}

function settingsPath(client: ClientDir, global: boolean): string {
  return global
    ? path.join(getHomeDir(), client.configDir, 'settings.json')
    : path.resolve(process.cwd(), client.configDir, 'settings.local.json');
}

function clientExists(client: ClientDir): boolean {
  return fs.existsSync(path.join(getHomeDir(), client.configDir));
}

/**
 * Reject a candidate path that does not start with `installRoot` *and* does
 * not consist solely of a basename inside an allowlisted hooks/ directory.
 * Prevents `scriptName` containing `..` from escaping the hooks tree, and
 * prevents `process.cwd()`-relative fallbacks from picking up a malicious
 * script when trace-mcp init is run from a hostile working directory.
 */
export function isWithin(parent: string, child: string): boolean {
  const rel = path.relative(parent, child);
  if (rel === '') return true;
  if (rel.startsWith('..') || path.isAbsolute(rel)) return false;
  return true;
}

export function isSafeFilename(basename: string): boolean {
  // Reject path separators, parent-dir tokens, and absolute paths.
  if (basename.length === 0 || basename.length > 200) return false;
  if (basename.includes('/') || basename.includes('\\')) return false;
  if (basename === '.' || basename === '..') return false;
  if (path.isAbsolute(basename)) return false;
  return true;
}

export function findHookSource(scriptName: string): string {
  if (!isSafeFilename(scriptName)) {
    throw new Error(
      `Refusing to install hook with unsafe script name: ${JSON.stringify(scriptName)}`,
    );
  }
  const filename = `${scriptName}${HOOK_EXT}`;
  const base = import.meta.dirname ?? '.';
  // Only accept candidates that resolve inside the trace-mcp install tree.
  // The previous implementation also fell back to `process.cwd()/hooks/`,
  // which let a hostile working directory replace the script during init.
  const installRoots = [
    path.resolve(base, '..', '..'), // dev: src/init/ → repo root
    path.resolve(base, '..'), // bundled: dist/ → install root
  ];
  for (const root of installRoots) {
    const candidate = path.resolve(root, 'hooks', filename);
    if (!isWithin(root, candidate)) continue;
    if (fs.existsSync(candidate)) return candidate;
  }
  throw new Error(`Could not find hooks/${filename} — trace-mcp installation may be corrupted.`);
}

/** Locate an aux hook file by basename (same search path as findHookSource). */
function findAuxFile(basename: string): string | null {
  if (!isSafeFilename(basename)) return null;
  const base = import.meta.dirname ?? '.';
  const installRoots = [path.resolve(base, '..', '..'), path.resolve(base, '..')];
  for (const root of installRoots) {
    const candidate = path.resolve(root, 'hooks', basename);
    if (!isWithin(root, candidate)) continue;
    if (fs.existsSync(candidate)) return candidate;
  }
  return null;
}

function ensureDir(dir: string): void {
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });
}

function readSettings(filePath: string): Record<string, unknown> {
  const raw = readIfExists(filePath);
  if (raw === null) return {};
  return JSON.parse(raw);
}

function writeSettings(filePath: string, settings: Record<string, unknown>): void {
  ensureDir(path.dirname(filePath));
  atomicWriteJson(filePath, settings);
}

function writeSettingsWithoutOwnedPermissions(
  client: ClientDir,
  filePath: string,
  settings: Record<string, unknown>,
): void {
  const record = readPermissionRecord(client);
  const owned = record[filePath] ?? [];
  removeClaudePermissionDeny(settings, owned);
  // A failed settings write must leave ownership intact for a retry.
  writeSettings(filePath, settings);
  if (owned.length > 0) {
    delete record[filePath];
    writePermissionRecord(client, record);
  }
}

function addHookEntry(
  settings: Record<string, unknown>,
  desc: HookDescriptor,
  dest: string,
  hookEnv?: Record<string, string>,
  preserveExistingEnv = false,
): void {
  const hooks = (settings.hooks as Record<string, unknown[]> | undefined) ?? {};
  settings.hooks = hooks;
  if (!hooks[desc.settingsKey]) hooks[desc.settingsKey] = [];
  const entries = hooks[desc.settingsKey] as {
    matcher?: string;
    hooks?: { type?: string; command?: string; env?: Record<string, string> }[];
  }[];

  const expectedCmd = desc.plainCommand ? plainHookCommand(dest) : hookCommand(dest);

  // Build inner hook object — include env block only when non-empty.
  const innerHook: { type: string; command: string; env?: Record<string, string> } = {
    type: 'command',
    command: expectedCmd,
  };
  if (hookEnv && Object.keys(hookEnv).length > 0) {
    innerHook.env = { ...hookEnv };
  }

  const existing = entries.find((entry) =>
    entry.hooks?.some((handler) => handler.command?.includes(desc.scriptName)),
  );
  const handlers = existing?.hooks;
  const index = handlers?.findIndex((handler) => handler.command?.includes(desc.scriptName)) ?? -1;
  if (existing && handlers && index >= 0) {
    if (preserveExistingEnv) {
      const prevEnv = handlers[index]?.env;
      if (prevEnv && Object.keys(prevEnv).length > 0) {
        innerHook.env = { ...prevEnv };
      }
    }
    if (handlers.length === 1 || existing.matcher === desc.matcher) {
      handlers[index] = innerHook;
      existing.matcher = desc.matcher;
      return;
    }
    // Keep other handlers under their original matcher when our matcher changes.
    handlers.splice(index, 1);
  }

  const entry: Record<string, unknown> = {
    hooks: [innerHook],
  };
  if (desc.matcher) entry.matcher = desc.matcher;
  entries.push(entry as unknown as { hooks?: { command?: string }[] });
}

function removeHookEntry(settings: Record<string, unknown>, desc: HookDescriptor): void {
  const hooks = settings.hooks as Record<string, unknown[]> | undefined;
  if (!hooks) return;
  const entries = hooks[desc.settingsKey];
  if (!Array.isArray(entries)) return;

  hooks[desc.settingsKey] = entries.filter((h) => {
    const entry = h as { hooks?: { command?: string }[] };
    if (!entry.hooks?.some((handler) => handler.command?.includes(desc.scriptName))) return true;
    entry.hooks = entry.hooks.filter((handler) => !handler.command?.includes(desc.scriptName));
    return entry.hooks.length > 0;
  });
  if ((hooks[desc.settingsKey] as unknown[]).length === 0) delete hooks[desc.settingsKey];
  if (Object.keys(hooks).length === 0) settings.hooks = undefined;
}

function hasHookEntry(settings: Record<string, unknown>, desc: HookDescriptor): boolean {
  const events = settings.hooks as Record<string, unknown> | undefined;
  const entries = events?.[desc.settingsKey];
  return (
    Array.isArray(entries) &&
    entries.some(
      (entry) =>
        Array.isArray(entry?.hooks) &&
        entry.hooks.some((handler: { command?: string }) =>
          handler?.command?.includes(desc.scriptName),
        ),
    )
  );
}

// --- Generic install/uninstall ---

function copyHook(client: ClientDir, desc: HookDescriptor, source: string): string {
  const dest = hookDest(client, desc);
  ensureDir(path.dirname(dest));
  fs.copyFileSync(source, dest);
  if (!IS_WINDOWS) fs.chmodSync(dest, 0o755);

  // Windows launches each hook through the shared hidden-run shim.
  const auxFiles = [...(desc.auxFiles ?? [])];
  if (IS_WINDOWS && !auxFiles.some((a) => a.file === HIDDEN_RUN_PS1)) {
    auxFiles.push(WINDOWS_HIDDEN_AUX);
  }
  for (const aux of auxFiles) {
    if (aux.platforms && !aux.platforms.includes(process.platform)) continue;
    const auxSrc = findAuxFile(aux.file);
    if (!auxSrc) continue;
    const auxDest = path.join(path.dirname(dest), aux.file);
    // The BOM makes Windows PowerShell 5.1 decode .ps1 helpers as UTF-8.
    fs.writeFileSync(auxDest, withPs1Bom(auxDest, fs.readFileSync(auxSrc)));
    if (!IS_WINDOWS) fs.chmodSync(auxDest, 0o644);
  }
  return dest;
}

function installHook(
  desc: HookDescriptor,
  opts: {
    global?: boolean;
    dryRun?: boolean;
    hookEnv?: Record<string, string>;
    /** Keep the existing hook entry's env block (automatic refresh, no tier). */
    preserveHookEnv?: boolean;
    /**
     * Host permissions backstop action:
     *   true  — explicit strict install/upgrade: merge owned rules;
     *   false — explicit non-strict tier: withdraw rules we previously added;
     *   undefined — automatic refresh (init/update/updater): preserve both the
     *   ownership record and the installed rules.
     */
    installPermissions?: boolean;
  },
): InitStepResult {
  const primaryDest = hookDest(CLIENTS[0], desc);

  if (opts.dryRun) {
    return { target: primaryDest, action: 'skipped', detail: desc.dryRunLabel };
  }

  const hookSrc = findHookSource(desc.scriptName);
  const promptSrc =
    desc === PACK_LATCH_HOOK ? findHookSource(USER_PROMPT_SUBMIT_HOOK.scriptName) : undefined;
  const isUpdate = fs.existsSync(primaryDest);

  for (const client of CLIENTS) {
    // Skip non-primary clients if their config dir doesn't exist
    if (client !== CLIENTS[0] && !clientExists(client)) continue;

    const sPath = settingsPath(client, !!opts.global);
    const dest = copyHook(client, desc, hookSrc);
    const settings = readSettings(sPath);
    if (promptSrc) {
      const promptHook = hasHookEntry(settings, USER_PROMPT_SUBMIT_HOOK)
        ? USER_PROMPT_SUBMIT_HOOK
        : PACK_RESET_HOOK;
      const promptDest = copyHook(client, promptHook, promptSrc);
      addHookEntry(settings, promptHook, promptDest, undefined, true);
      if (promptHook === USER_PROMPT_SUBMIT_HOOK) removeHookEntry(settings, PACK_RESET_HOOK);
    }
    if (desc === USER_PROMPT_SUBMIT_HOOK) removeHookEntry(settings, PACK_RESET_HOOK);
    addHookEntry(settings, desc, dest, opts.hookEnv, opts.preserveHookEnv);
    if (desc.permissionsDeny && opts.installPermissions === false) {
      writeSettingsWithoutOwnedPermissions(client, sPath, settings);
      continue;
    }
    if (desc.permissionsDeny && opts.installPermissions === true) {
      const record = readPermissionRecord(client);
      const ownedForPath = record[sPath] ?? [];
      const added = mergeClaudePermissionDeny(settings, desc.permissionsDeny);
      if (added.length > 0) {
        record[sPath] = [...new Set([...ownedForPath, ...added])];
        writePermissionRecord(client, record);
      }
    }
    writeSettings(sPath, settings);
  }

  return {
    target: primaryDest,
    action: isUpdate ? 'updated' : 'created',
    detail: `v${desc.version} → ${settingsPath(CLIENTS[0], !!opts.global)}`,
  };
}

function uninstallHook(desc: HookDescriptor, opts: { global?: boolean }): InitStepResult {
  const isLifecyclePrompt = desc === USER_PROMPT_SUBMIT_HOOK;
  for (const client of CLIENTS) {
    const sPath = settingsPath(client, !!opts.global);
    if (fs.existsSync(sPath)) {
      const settings = readSettings(sPath);
      if (isLifecyclePrompt && hasHookEntry(settings, PACK_LATCH_HOOK)) {
        const promptSrc = findHookSource(USER_PROMPT_SUBMIT_HOOK.scriptName);
        const resetDest = copyHook(client, PACK_RESET_HOOK, promptSrc);
        addHookEntry(settings, PACK_RESET_HOOK, resetDest);
      }
      if (desc === PACK_LATCH_HOOK) {
        removeHookEntry(settings, PACK_RESET_HOOK);
      }
      removeHookEntry(settings, desc);
      // Only remove deny rules this tool recorded as added for THIS settings
      // file. No record (hook never installed, or pre-existing user rules) →
      // leave permissions untouched.
      if (desc.permissionsDeny) {
        writeSettingsWithoutOwnedPermissions(client, sPath, settings);
      } else {
        writeSettings(sPath, settings);
      }
    }
    const dest = hookDest(client, desc);
    // Other projects can still reference the shared prompt reset script.
    if (!isLifecyclePrompt && fs.existsSync(dest)) fs.unlinkSync(dest);

    // Remove aux files shipped alongside the main script.
    if (desc.auxFiles) {
      for (const aux of desc.auxFiles) {
        if (aux.platforms && !aux.platforms.includes(process.platform)) continue;
        const auxDest = path.join(path.dirname(dest), aux.file);
        if (fs.existsSync(auxDest)) fs.unlinkSync(auxDest);
      }
    }
  }

  return { target: hookDest(CLIENTS[0], desc), action: 'updated', detail: 'Removed' };
}

// --- Public API ---

/**
 * Enforcement tier for the guard hook (TRACE_MCP_ENFORCE env var).
 *
 *   advisory (default) — warn on each violation, allow the tool call.
 *   strict             — hard-deny tool calls trace-mcp can already serve.
 *   off                — silent, always allow (useful for CI).
 *
 * Unknown/typo values fall back to advisory inside the hook script itself,
 * so the API only accepts valid values.
 */
export type GuardEnforceTier = 'advisory' | 'strict' | 'off';

export function installGuardHook(opts: {
  global?: boolean;
  dryRun?: boolean;
  /** Enforcement tier written into the hook's env block. Default: 'advisory'. */
  enforce?: GuardEnforceTier;
}): InitStepResult {
  const explicitTier = opts.enforce !== undefined;
  const tier = opts.enforce ?? 'advisory';
  const hookEnv: Record<string, string> | undefined = explicitTier
    ? tier === 'advisory'
      ? {} // advisory is the default — no env needed (omitting keeps settings.json clean)
      : { TRACE_MCP_ENFORCE: tier }
    : undefined;
  // The host permissions backstop AND the hook env are changed only by an
  // explicit tier. Automatic refresh paths (init/update/updater pass no
  // enforce) preserve both the installed TRACE_MCP_ENFORCE env and the owned
  // permissions.deny rules; otherwise an --off install would silently fall
  // back to GUARD_MODE=strict on the next refresh, and --strict would drop to
  // advisory while its host denies stayed active.
  return installHook(GUARD_HOOK, {
    ...opts,
    hookEnv,
    preserveHookEnv: !explicitTier,
    installPermissions: explicitTier ? tier === 'strict' : undefined,
  });
}

export function uninstallGuardHook(opts: { global?: boolean }): InitStepResult {
  return uninstallHook(GUARD_HOOK, opts);
}

/** Install the latch and its per-prompt reset in the same settings file. */
export function installPackLatchHook(opts: { global?: boolean; dryRun?: boolean }): InitStepResult {
  return installHook(PACK_LATCH_HOOK, opts);
}

export function uninstallPackLatchHook(opts: { global?: boolean }): InitStepResult {
  return uninstallHook(PACK_LATCH_HOOK, opts);
}

/**
 * Is the guard hook currently wired into a Claude-family client's global
 * settings? Base installs CLAUDE.md only; Standard and Max also install hooks —
 * so this is what lets `clients status` report the enforcement level a config
 * is already on instead of asking the user to pick it again.
 *
 * @param configDir '.claude' (Claude Code / Desktop) or '.claw' (Claw Code).
 */
export function isGuardHookInstalled(configDir: string): boolean {
  const client = CLIENTS.find((c) => c.configDir === configDir);
  if (!client) return false;
  let settings: Record<string, unknown>;
  try {
    settings = readSettings(settingsPath(client, true));
  } catch {
    return false; // malformed settings.json — treat as "no hook"
  }
  const hooks = settings.hooks as Record<string, unknown[]> | undefined;
  const entries = hooks?.[GUARD_HOOK.settingsKey];
  if (!Array.isArray(entries)) return false;
  return entries.some((h) =>
    (h as { hooks?: { command?: string }[] }).hooks?.some((hh) =>
      hh.command?.includes(GUARD_HOOK.scriptName),
    ),
  );
}

/**
 * Check if the installed hook is outdated compared to shipped version.
 */
export function isHookOutdated(installedVersion: string | null): boolean {
  if (!installedVersion) return true;
  return installedVersion !== GUARD_HOOK_VERSION;
}

export function installReindexHook(opts: { global?: boolean; dryRun?: boolean }): InitStepResult {
  return installHook(REINDEX_HOOK, opts);
}

/**
 * The mirror ships as a bash + jq pipeline only; there is no .cmd port yet, so
 * on Windows we say that instead of failing init with "installation may be
 * corrupted" from findHookSource.
 */
export function installMirrorHook(opts: { global?: boolean; dryRun?: boolean }): InitStepResult {
  if (IS_WINDOWS) {
    return {
      target: hookDest(CLIENTS[0], MIRROR_HOOK),
      action: 'skipped',
      detail: 'Read/Bash mirror hook is not available on Windows yet',
    };
  }
  return installHook(MIRROR_HOOK, opts);
}

export function uninstallMirrorHook(opts: { global?: boolean }): InitStepResult {
  return uninstallHook(MIRROR_HOOK, opts);
}

/**
 * Is the mirror hook already wired into a Claude-family client's global
 * settings?
 *
 * `--mirror` is the only thing that CREATES an install. This is what lets a
 * routine `init` or a post-update migration REFRESH one the user already opted
 * into: without it, a copied hook script stays at whatever version it was
 * installed at forever, and a later correctness fix to the script never reaches
 * the machines actually running it.
 */
export function isMirrorHookInstalled(): boolean {
  return CLIENTS.some((client) => {
    let settings: Record<string, unknown>;
    try {
      settings = readSettings(settingsPath(client, true));
    } catch {
      return false; // malformed settings.json — treat as "no hook"
    }
    const hooks = settings.hooks as Record<string, unknown[]> | undefined;
    const entries = hooks?.[MIRROR_HOOK.settingsKey];
    if (!Array.isArray(entries)) return false;
    return entries.some((h) =>
      (h as { hooks?: { command?: string }[] }).hooks?.some((hh) =>
        hh.command?.includes(MIRROR_HOOK.scriptName),
      ),
    );
  });
}

export function installPrecompactHook(opts: {
  global?: boolean;
  dryRun?: boolean;
}): InitStepResult {
  return installHook(PRECOMPACT_HOOK, opts);
}

function _uninstallPrecompactHook(opts: { global?: boolean }): InitStepResult {
  return uninstallHook(PRECOMPACT_HOOK, opts);
}

export function installWorktreeHook(opts: {
  global?: boolean;
  dryRun?: boolean;
}): InitStepResult[] {
  // Only WorktreeRemove is registered. A WorktreeCreate hook *replaces* Claude
  // Code's built-in `git worktree add` and must print the new worktree path, so
  // a notification-only script makes every worktree creation fail (GH #1930).
  // Drop any WorktreeCreate entry earlier versions left behind.
  if (!opts.dryRun) removeWorktreeCreateEntries(opts);
  return [installHook(WORKTREE_REMOVE_HOOK, opts)];
}

function removeWorktreeCreateEntries(opts: { global?: boolean }): void {
  for (const client of CLIENTS) {
    const sPath = settingsPath(client, !!opts.global);
    if (!fs.existsSync(sPath)) continue;
    const settings = readSettings(sPath);
    const before = JSON.stringify(settings.hooks ?? null);
    removeHookEntry(settings, WORKTREE_HOOK);
    if (JSON.stringify(settings.hooks ?? null) !== before) writeSettings(sPath, settings);
  }
}

function _uninstallWorktreeHook(opts: { global?: boolean }): InitStepResult[] {
  return [uninstallHook(WORKTREE_HOOK, opts), uninstallHook(WORKTREE_REMOVE_HOOK, opts)];
}

// --- Lifecycle hook public API -----------------------------------------

export function installSessionStartHook(opts: {
  global?: boolean;
  dryRun?: boolean;
}): InitStepResult {
  return installHook(SESSION_START_HOOK, opts);
}

export function installUserPromptSubmitHook(opts: {
  global?: boolean;
  dryRun?: boolean;
}): InitStepResult {
  return installHook(USER_PROMPT_SUBMIT_HOOK, opts);
}

export function installStopHook(opts: { global?: boolean; dryRun?: boolean }): InitStepResult {
  return installHook(STOP_HOOK, opts);
}

export function installSessionEndHook(opts: {
  global?: boolean;
  dryRun?: boolean;
}): InitStepResult {
  return installHook(SESSION_END_HOOK, opts);
}

/**
 * Install all four lifecycle hooks in one call. Used by `trace-mcp init` at
 * Standard / Max tier alongside the existing guard + reindex + precompact +
 * worktree hooks.
 */
export function installLifecycleHooks(opts: {
  global?: boolean;
  dryRun?: boolean;
}): InitStepResult[] {
  return LIFECYCLE_HOOKS.map((desc) => installHook(desc, opts));
}

export function uninstallLifecycleHooks(opts: { global?: boolean }): InitStepResult[] {
  return LIFECYCLE_HOOKS.map((desc) => uninstallHook(desc, opts));
}

/**
 * Legacy hook script names that past trace-mcp versions installed but the
 * current version no longer ships. init must clean these up so settings.json
 * doesn't accumulate orphaned entries pointing at unmanaged scripts (which
 * in turn means the {{tool_name}} template fix never reaches them).
 */
const LEGACY_HOOK_SCRIPTS = ['trace-mcp-precommit', 'trace-mcp-edit-guard'] as const;

const LEGACY_HOOK_EVENTS = [
  'PreToolUse',
  'PostToolUse',
  'PreCompact',
  'WorktreeCreate',
  'WorktreeRemove',
  'Stop',
  'Notification',
] as const;

export function cleanupLegacyHooks(opts: { global?: boolean; dryRun?: boolean }): InitStepResult[] {
  const results: InitStepResult[] = [];

  for (const client of CLIENTS) {
    if (!clientExists(client)) continue;
    const sPath = settingsPath(client, !!opts.global);
    if (!fs.existsSync(sPath)) continue;

    const settings = readSettings(sPath);
    const hooks = settings.hooks as Record<string, unknown[]> | undefined;

    let changed = false;
    const removedNames = new Set<string>();

    if (hooks) {
      for (const event of LEGACY_HOOK_EVENTS) {
        const entries = hooks[event];
        if (!Array.isArray(entries)) continue;
        const filtered = entries.filter((h) => {
          const entry = h as { hooks?: { command?: string }[] };
          const matches = entry.hooks?.some((hh) =>
            LEGACY_HOOK_SCRIPTS.some((name) => hh.command?.includes(name)),
          );
          if (matches) {
            for (const name of LEGACY_HOOK_SCRIPTS) {
              if (entry.hooks?.some((hh) => hh.command?.includes(name))) removedNames.add(name);
            }
          }
          return !matches;
        });
        if (filtered.length !== entries.length) {
          changed = true;
          if (filtered.length === 0) delete hooks[event];
          else hooks[event] = filtered;
        }
      }
      if (hooks && Object.keys(hooks).length === 0) settings.hooks = undefined;
    }

    if (changed && !opts.dryRun) writeSettings(sPath, settings);

    // Also delete the orphaned script files
    const hooksDir = path.join(getHomeDir(), client.hooksSubdir);
    for (const name of LEGACY_HOOK_SCRIPTS) {
      for (const ext of ['.sh', '.cmd', '.ps1']) {
        const scriptPath = path.join(hooksDir, `${name}${ext}`);
        if (fs.existsSync(scriptPath)) {
          if (!opts.dryRun) fs.unlinkSync(scriptPath);
          removedNames.add(name);
          changed = true;
        }
      }
    }

    if (changed) {
      results.push({
        target: sPath,
        action: 'updated',
        detail: `Removed legacy hooks: ${[...removedNames].join(', ')}`,
      });
    }
  }

  return results;
}

// --- Legacy tool-name prefix migration (TRA-650) -------------------------

/**
 * Rewrite the legacy `mcp__trace-mcp__` MCP tool-name prefix to `mcp__trace__`
 * wherever a Claude-family settings file has it — permission allowlist
 * entries (`permissions.allow` / `permissions.deny`) and hook `matcher`
 * strings a user wrote themselves, naming one of our tools in full.
 *
 * `configureMcpClients` (TRA-611) only migrates the `mcpServers` entry; it
 * never touches settings.json — a different file entirely for Claude Code,
 * whose permission/hook config lives separately from its MCP server list.
 * Without this, every allowlisted trace tool re-prompts for approval after
 * the rename, and any hook matcher keyed on our old tool names silently
 * stops firing.
 *
 * Scans the same two files per client that `installHook` already writes to
 * — the global `settings.json` and the project-scoped `settings.local.json`
 * — so coverage here can never drift from what trace-mcp itself already
 * manages in those files. Deliberately does NOT gate on `clientExists()`
 * (unlike `cleanupLegacyHooks`/`installHook`): that only checks the GLOBAL
 * config dir, so gating both scopes on it wrongly skipped an existing
 * project-scoped `settings.local.json` on a machine with no `~/.claude` at
 * all (TRA-650 review). `buildToolPrefixMigrationStep` already treats a
 * missing file as a no-op, so scanning unconditionally is both correct and
 * cheap. Surgical string rewrite only (see `migrateToolNamePrefixInFile`):
 * everything else in the file, including content trace-mcp does not own,
 * comes back byte-for-byte unchanged.
 */
export function migrateLegacyToolPrefix(opts: { dryRun?: boolean } = {}): InitStepResult[] {
  const results: InitStepResult[] = [];

  for (const client of CLIENTS) {
    for (const global of [true, false]) {
      const sPath = settingsPath(client, global);
      const step = buildToolPrefixMigrationStep(sPath, { dryRun: opts.dryRun });
      if (step) results.push(step);
    }
  }

  return results;
}
