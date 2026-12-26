/**
 * OpenCode config helpers for the trace-mcp plugin and install script.
 *
 * The shapes mirror the classic OpenCode config schema (also the schema the
 * Rust/TS client writers in this repo use):
 *
 *   {
 *     "mcp": {
 *       "trace": { "type": "local", "command": ["trace-mcp", "serve", "--preset", "minimal"], "enabled": true }
 *     },
 *     "plugin": ["./path/to/trace-mcp.ts"],
 *     "instructions": ["/abs/path/to/trace-mcp.md"],
 *     "skills": { "paths": ["/abs/path/to/skills"] }
 *   }
 */

export interface OpenCodeMcpEntry {
  type: 'local';
  command: string[];
  enabled: boolean;
  environment?: Record<string, string>;
  cwd?: string;
}

/** Native OpenCode v2 MCP entry (`mcp.servers.<name>`). */
export interface OpenCodeMcpEntryV2 {
  type: 'local';
  command: string[];
  /** v2 uses `disabled` (false = enabled). */
  disabled: boolean;
  /**
   * Omit for Code Mode (OpenCode's default: one `execute` tool exposing MCP
   * tools as `tools["<server>"].<tool>`); `false` exposes flat native tools.
   */
  codemode?: boolean;
  environment?: Record<string, string>;
  cwd?: string;
}

export interface TraceMcpPluginOptions {
  /** OpenCode MCP server key (tool prefix becomes `<server>_<tool>`). */
  serverName?: string;
  /** Executable used to start the MCP server. */
  bin?: string;
  /** Tool preset passed as `serve --preset <preset>`. */
  preset?: string;
  /** Extra env for the MCP server process. */
  environment?: Record<string, string>;
  /** Register the MCP server in OpenCode config from the plugin's config hook. */
  registerMcp?: boolean;
  /** Absolute path to the routing instructions file to add to `instructions`. */
  instructionsPath?: string;
  /** Absolute path to a skills directory to add to `skills.paths`. */
  skillsPath?: string;
  /** Absolute path to the plugin entry to add to `plugin[]` (install script). */
  pluginEntry?: string;
  /** Guard mode override (`strict` | `advisory` | `off`). */
  guard?: 'strict' | 'advisory' | 'off';
  guardOptions?: {
    navigationMin?: number;
    navigationWindowMs?: number;
    autoDegradeDenies?: number;
    autoDegradeWindowMs?: number;
    autoDegradeDurationMs?: number;
    repeatReadLimit?: number;
    stateHintTurns?: number;
    stopAfterPack?: boolean;
    allowTargetedReads?: boolean;
    packBudgetLarge?: number;
    packBudgetSmall?: number;
  };
  /** Inject the compact routing hint via system prompt transform. */
  injectRoutingHint?: boolean;
  /** Inject the first-prompt hint via chat.message. */
  injectFirstPromptHint?: boolean;
  /** Append snapshot + guidance during session compaction. */
  compactionGuidance?: boolean;
  /** Disable the whole plugin (hooks become no-ops). */
  enabled?: boolean;
}

export const DEFAULT_PLUGIN_OPTIONS: Required<
  Pick<
    TraceMcpPluginOptions,
    | 'serverName'
    | 'bin'
    | 'preset'
    | 'registerMcp'
    | 'guard'
    | 'injectRoutingHint'
    | 'injectFirstPromptHint'
    | 'compactionGuidance'
    | 'enabled'
  >
> = {
  serverName: 'trace',
  bin: 'trace-mcp',
  preset: 'minimal',
  registerMcp: true,
  guard: 'strict',
  injectRoutingHint: true,
  injectFirstPromptHint: true,
  compactionGuidance: true,
  enabled: true,
};

/** Build the `mcp.<serverName>` entry with the lean preset. */
export function buildTraceMcpEntry(
  opts: Pick<TraceMcpPluginOptions, 'bin' | 'preset' | 'environment'> = {},
): OpenCodeMcpEntry {
  const bin = opts.bin || DEFAULT_PLUGIN_OPTIONS.bin;
  const preset = opts.preset || DEFAULT_PLUGIN_OPTIONS.preset;
  const command = [bin, 'serve'];
  if (preset && !command.includes('--preset')) command.push('--preset', preset);
  const entry: OpenCodeMcpEntry = { type: 'local', command, enabled: true };
  if (opts.environment && Object.keys(opts.environment).length > 0) {
    entry.environment = { ...opts.environment };
  }
  return entry;
}

export interface MergeResult<T> {
  config: T;
  changed: string[];
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return !!v && typeof v === 'object' && !Array.isArray(v);
}

/**
 * Merge the trace-mcp MCP entry into an OpenCode config object.
 *
 * Rules:
 *  - missing entry → add `{type:"local", command:[bin,"serve","--preset",preset], enabled:true}`
 *  - existing entry with no `--preset` flag and no `TRACE_MCP_PRESET` env →
 *    append `--preset <preset>` (keeps the lean default without overriding an
 *    explicit user preset)
 *  - everything else untouched; idempotent
 */
export function mergeMcpEntry(
  config: Record<string, unknown>,
  opts: Pick<TraceMcpPluginOptions, 'serverName' | 'bin' | 'preset' | 'environment'> = {},
): MergeResult<Record<string, unknown>> {
  const serverName = opts.serverName || DEFAULT_PLUGIN_OPTIONS.serverName;
  const preset = opts.preset || DEFAULT_PLUGIN_OPTIONS.preset;
  const out: Record<string, unknown> = { ...config };
  const changed: string[] = [];
  const mcp = isRecord(out.mcp) ? { ...(out.mcp as Record<string, unknown>) } : {};

  const existing = mcp[serverName];
  if (!isRecord(existing)) {
    mcp[serverName] = buildTraceMcpEntry(opts);
    changed.push(`mcp.${serverName}`);
  } else {
    const entry = { ...existing };
    const cmd = Array.isArray(entry.command) ? [...(entry.command as unknown[])] : undefined;
    if (cmd && cmd.every((c) => typeof c === 'string')) {
      const strings = cmd as string[];
      const hasPreset =
        strings.includes('--preset') || strings.some((c) => c.startsWith('--preset='));
      const env = isRecord(entry.environment) ? (entry.environment as Record<string, unknown>) : {};
      const hasEnvPreset =
        typeof env.TRACE_MCP_PRESET === 'string' && env.TRACE_MCP_PRESET.length > 0;
      if (!hasPreset && !hasEnvPreset) {
        const serveIdx = strings.indexOf('serve');
        if (serveIdx !== -1) {
          strings.push('--preset', preset);
        } else if (
          strings.length === 1 &&
          strings[0] === (opts.bin || DEFAULT_PLUGIN_OPTIONS.bin)
        ) {
          strings.push('serve', '--preset', preset);
        } else {
          // Not our shape — leave the user's command alone.
          mcp[serverName] = entry;
          out.mcp = mcp;
          return { config: out, changed };
        }
        entry.command = strings;
        mcp[serverName] = entry;
        changed.push(`mcp.${serverName}.command`);
      }
    } else {
      mcp[serverName] = entry;
    }
  }

  if (changed.length > 0) out.mcp = mcp;
  return { config: out, changed };
}

/**
 * Build the native v2 `mcp.servers.<name>` entry with the lean preset.
 * No `codemode` field: OpenCode 2.x defaults to Code Mode (a single `execute`
 * tool instead of injecting every MCP tool schema into the prompt).
 */
export function buildTraceMcpEntryV2(
  opts: Pick<TraceMcpPluginOptions, 'bin' | 'preset' | 'environment'> = {},
): OpenCodeMcpEntryV2 {
  const bin = opts.bin || DEFAULT_PLUGIN_OPTIONS.bin;
  const preset = opts.preset || DEFAULT_PLUGIN_OPTIONS.preset;
  const command = [bin, 'serve'];
  if (preset && !command.includes('--preset')) command.push('--preset', preset);
  const entry: OpenCodeMcpEntryV2 = {
    type: 'local',
    command,
    disabled: false,
  };
  if (opts.environment && Object.keys(opts.environment).length > 0) {
    entry.environment = { ...opts.environment };
  }
  return entry;
}

/**
 * Merge the trace-mcp MCP entry into an OpenCode v2 config (native
 * `mcp.servers.<name>` shape). Falls back to appending the preset to a legacy
 * flat `mcp.<name>` entry when that is what the user already has.
 */
export function mergeMcpV2Entry(
  config: Record<string, unknown>,
  opts: Pick<TraceMcpPluginOptions, 'serverName' | 'bin' | 'preset' | 'environment'> = {},
): MergeResult<Record<string, unknown>> {
  const serverName = opts.serverName || DEFAULT_PLUGIN_OPTIONS.serverName;
  const preset = opts.preset || DEFAULT_PLUGIN_OPTIONS.preset;
  const out: Record<string, unknown> = { ...config };
  const changed: string[] = [];
  const mcp = isRecord(out.mcp) ? { ...(out.mcp as Record<string, unknown>) } : {};
  const servers = isRecord(mcp.servers) ? { ...(mcp.servers as Record<string, unknown>) } : {};

  const existingV2 = servers[serverName];
  const existingLegacy = mcp[serverName];

  if (isRecord(existingV2)) {
    const entry = { ...existingV2 };
    let touched = false;
    const cmd = Array.isArray(entry.command) ? [...(entry.command as unknown[])] : undefined;
    if (cmd && cmd.every((c) => typeof c === 'string')) {
      const strings = cmd as string[];
      const env = isRecord(entry.environment) ? (entry.environment as Record<string, unknown>) : {};
      const hasPreset =
        strings.includes('--preset') ||
        strings.some((c) => c.startsWith('--preset=')) ||
        (typeof env.TRACE_MCP_PRESET === 'string' && env.TRACE_MCP_PRESET.length > 0);
      if (!hasPreset && strings.includes('serve')) {
        strings.push('--preset', preset);
        entry.command = strings;
        touched = true;
        changed.push(`mcp.servers.${serverName}.command`);
      }
    }
    // Upgrade configs written by older installers that forced flat tools.
    if (entry.codemode === false) {
      delete entry.codemode;
      touched = true;
      changed.push(`mcp.servers.${serverName}.codemode`);
    }
    if (touched) {
      servers[serverName] = entry;
      mcp.servers = servers;
      out.mcp = mcp;
    }
    return { config: out, changed };
  }

  if (isRecord(existingLegacy)) {
    // User has a v1-compatible entry in a v2 config; keep the shape and only
    // ensure the preset is present.
    const res = mergeMcpEntry(config, opts);
    return res;
  }

  servers[serverName] = buildTraceMcpEntryV2(opts);
  mcp.servers = servers;
  out.mcp = mcp;
  changed.push(`mcp.servers.${serverName}`);
  return { config: out, changed };
}

/** Merge a local plugin directory entry into the native v2 `plugins` array. */
export function mergePluginsV2(
  config: Record<string, unknown>,
  pluginDir: string | undefined,
  pluginOptions?: Record<string, unknown>,
): MergeResult<Record<string, unknown>> {
  const out: Record<string, unknown> = { ...config };
  const changed: string[] = [];
  if (!pluginDir) return { config: out, changed };
  const list = Array.isArray(out.plugins) ? [...(out.plugins as unknown[])] : [];
  const index = list.findIndex((item) => {
    if (typeof item === 'string') return item === pluginDir;
    if (isRecord(item)) return item.package === pluginDir;
    return false;
  });
  const wantsOptions = !!pluginOptions && Object.keys(pluginOptions).length > 0;
  if (index === -1) {
    const entry = wantsOptions ? { package: pluginDir, options: pluginOptions } : pluginDir;
    list.push(entry);
    out.plugins = list;
    changed.push('plugins');
    return { config: out, changed };
  }
  if (!wantsOptions) return { config: out, changed };
  const item = list[index];
  if (typeof item === 'string') {
    list[index] = { package: item, options: { ...pluginOptions } };
    out.plugins = list;
    changed.push('plugins.options');
    return { config: out, changed };
  }
  if (isRecord(item)) {
    const existingOptions = isRecord(item.options)
      ? { ...(item.options as Record<string, unknown>) }
      : {};
    const mergedOptions = { ...existingOptions };
    let optionsChanged = false;
    for (const [key, value] of Object.entries(pluginOptions ?? {})) {
      if (value === undefined) continue;
      if (key === 'guardOptions' && isRecord(value)) {
        const currentGuard = isRecord(existingOptions.guardOptions)
          ? (existingOptions.guardOptions as Record<string, unknown>)
          : {};
        const nextGuard = { ...currentGuard, ...(value as Record<string, unknown>) };
        if (JSON.stringify(nextGuard) !== JSON.stringify(currentGuard)) {
          mergedOptions.guardOptions = nextGuard;
          optionsChanged = true;
        }
      } else if (!(key in existingOptions)) {
        mergedOptions[key] = value;
        optionsChanged = true;
      }
      // Existing scalar options (an explicit preset/bin, for example) are
      // preserved rather than overwritten on upgrade.
    }
    if (optionsChanged) {
      list[index] = { ...item, options: mergedOptions };
      out.plugins = list;
      changed.push('plugins.options');
    }
  }
  return { config: out, changed };
}

/** Merge a skills directory into either the v2 array or legacy `skills.paths`. */
export function mergeSkillsV2(
  config: Record<string, unknown>,
  skillsPath: string | undefined,
): MergeResult<Record<string, unknown>> {
  const out: Record<string, unknown> = { ...config };
  const changed: string[] = [];
  if (!skillsPath) return { config: out, changed };
  if (Array.isArray(out.skills)) {
    const list = [...(out.skills as unknown[])];
    if (!list.includes(skillsPath)) {
      list.push(skillsPath);
      out.skills = list;
      changed.push('skills');
    }
    return { config: out, changed };
  }
  if (isRecord(out.skills)) {
    return mergeSkillsPath(out, skillsPath);
  }
  out.skills = [skillsPath];
  changed.push('skills');
  return { config: out, changed };
}

/** Add an instructions file path to `instructions[]` once. */
export function mergeInstructions(
  config: Record<string, unknown>,
  instructionsPath: string | undefined,
): MergeResult<Record<string, unknown>> {
  const out: Record<string, unknown> = { ...config };
  const changed: string[] = [];
  if (!instructionsPath) return { config: out, changed };
  const list = Array.isArray(out.instructions) ? [...(out.instructions as unknown[])] : [];
  if (!list.includes(instructionsPath)) {
    list.push(instructionsPath);
    out.instructions = list;
    changed.push('instructions');
  }
  return { config: out, changed };
}

/** Add a skills directory to `skills.paths[]` once. */
export function mergeSkillsPath(
  config: Record<string, unknown>,
  skillsPath: string | undefined,
): MergeResult<Record<string, unknown>> {
  const out: Record<string, unknown> = { ...config };
  const changed: string[] = [];
  if (!skillsPath) return { config: out, changed };
  const skills = isRecord(out.skills) ? { ...(out.skills as Record<string, unknown>) } : {};
  const paths = Array.isArray(skills.paths) ? [...(skills.paths as unknown[])] : [];
  if (!paths.includes(skillsPath)) {
    paths.push(skillsPath);
    skills.paths = paths;
    out.skills = skills;
    changed.push('skills.paths');
  }
  return { config: out, changed };
}

/** Add a local plugin file path to `plugin[]` once. */
export function mergePluginEntry(
  config: Record<string, unknown>,
  pluginPath: string | undefined,
): MergeResult<Record<string, unknown>> {
  const out: Record<string, unknown> = { ...config };
  const changed: string[] = [];
  if (!pluginPath) return { config: out, changed };
  const list = Array.isArray(out.plugin) ? [...(out.plugin as unknown[])] : [];
  const present = list.some((item) =>
    Array.isArray(item) ? item[0] === pluginPath : item === pluginPath,
  );
  if (!present) {
    list.push(pluginPath);
    out.plugin = list;
    changed.push('plugin');
  }
  return { config: out, changed };
}

/** Resolve plugin options with defaults and env overrides. */
export function resolvePluginOptions(
  raw: TraceMcpPluginOptions = {},
  env: NodeJS.ProcessEnv = process.env,
): TraceMcpPluginOptions & typeof DEFAULT_PLUGIN_OPTIONS {
  const envPreset = env.TRACE_MCP_PRESET?.trim();
  const envServer = env.TRACE_MCP_SERVER_NAME?.trim();
  const envBin = env.TRACE_MCP_BIN?.trim();
  const envGuard = env.TRACE_MCP_OPENCODE_GUARD?.trim();
  const guard =
    raw.guard ??
    (envGuard === 'off' || envGuard === 'advisory' || envGuard === 'strict' || envGuard === 'coach'
      ? envGuard === 'coach'
        ? 'advisory'
        : envGuard
      : DEFAULT_PLUGIN_OPTIONS.guard);

  return {
    ...DEFAULT_PLUGIN_OPTIONS,
    ...raw,
    serverName: raw.serverName || envServer || DEFAULT_PLUGIN_OPTIONS.serverName,
    bin: raw.bin || envBin || DEFAULT_PLUGIN_OPTIONS.bin,
    preset: raw.preset || envPreset || DEFAULT_PLUGIN_OPTIONS.preset,
    guard,
  };
}

/** Code extensions the host `permissions` backstop must deny for read/edit. */
export const CODE_EXTENSIONS = [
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

export interface PermissionRule {
  action: string;
  resource: string;
  effect: 'allow' | 'deny' | 'ask';
}

/**
 * Host-level permission backstop: deny native read/edit on source files while
 * leaving non-code files, the shell escape hatch and every trace_* tool alone.
 * Rules are shaped for OpenCode v2's `permissions` array; a later rule wins.
 */
export function buildTraceGuardPermissions(exts: string[] = CODE_EXTENSIONS): PermissionRule[] {
  const rules: PermissionRule[] = [];
  for (const action of ['read', 'edit']) {
    for (const e of exts) rules.push({ action, resource: `*.${e}`, effect: 'deny' });
  }
  rules.push(
    { action: 'read', resource: '*.env', effect: 'deny' },
    { action: 'read', resource: '*.env.*', effect: 'deny' },
    { action: 'read', resource: '*.env.example', effect: 'allow' },
  );
  return rules;
}

/** Append the guard permission rules once, at the END (last match wins). */
export function mergePermissionsV2(
  config: Record<string, unknown>,
  rules: PermissionRule[] = buildTraceGuardPermissions(),
): MergeResult<Record<string, unknown>> {
  const out: Record<string, unknown> = { ...config };
  const existing = Array.isArray(out.permissions) ? [...(out.permissions as unknown[])] : [];
  const key = (r: any) => `${r?.action}\u0000${r?.resource}\u0000${r?.effect}`;
  const have = new Set(existing.map(key));
  const added = rules.filter((r) => !have.has(key(r)));
  if (added.length > 0) {
    out.permissions = [...existing, ...added];
    return { config: out, changed: ['permissions'] };
  }
  return { config: out, changed: [] };
}
