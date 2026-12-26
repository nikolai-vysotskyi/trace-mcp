import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  CODE_EXTENSIONS,
  DEFAULT_PLUGIN_OPTIONS,
  buildTraceGuardPermissions,
  buildTraceMcpEntry,
  buildTraceMcpEntryV2,
  mergeInstructions,
  mergeMcpEntry,
  mergeMcpV2Entry,
  mergePermissionsV2,
  mergePluginEntry,
  mergePluginsV2,
  mergeSkillsPath,
  mergeSkillsV2,
  resolvePluginOptions,
} from '../plugin/lib/config.ts';

describe('buildTraceMcpEntry', () => {
  it('builds a local stdio entry with the lean preset', () => {
    const entry = buildTraceMcpEntry();
    assert.deepEqual(entry, {
      type: 'local',
      command: ['trace-mcp', 'serve', '--preset', 'minimal'],
      enabled: true,
    });
  });

  it('honors custom bin, preset and environment', () => {
    const entry = buildTraceMcpEntry({
      bin: '/opt/trace/trace-mcp',
      preset: 'router',
      environment: { TRACE_MCP_DATA_DIR: '/tmp/trace' },
    });
    assert.deepEqual(entry.command, ['/opt/trace/trace-mcp', 'serve', '--preset', 'router']);
    assert.deepEqual(entry.environment, { TRACE_MCP_DATA_DIR: '/tmp/trace' });
  });
});

describe('mergeMcpEntry', () => {
  it('creates the mcp section and entry without touching other config', () => {
    const { config, changed } = mergeMcpEntry({ theme: 'dark', model: 'x/y' });
    assert.deepEqual(changed, ['mcp.trace']);
    assert.equal(config.theme, 'dark');
    assert.equal(config.model, 'x/y');
    assert.deepEqual((config.mcp as Record<string, unknown>).trace, {
      type: 'local',
      command: ['trace-mcp', 'serve', '--preset', 'minimal'],
      enabled: true,
    });
  });

  it('is idempotent on a second run', () => {
    const first = mergeMcpEntry({});
    const second = mergeMcpEntry(first.config);
    assert.deepEqual(second.changed, []);
    assert.deepEqual(second.config, first.config);
  });

  it('appends the preset to an existing default trace entry without one', () => {
    const existing = {
      mcp: { trace: { type: 'local', command: ['trace-mcp', 'serve'], enabled: true } },
    };
    const { config, changed } = mergeMcpEntry(existing);
    assert.deepEqual(changed, ['mcp.trace.command']);
    assert.deepEqual((config.mcp as any).trace.command, [
      'trace-mcp',
      'serve',
      '--preset',
      'minimal',
    ]);
  });

  it('preserves an explicit user preset or env preset', () => {
    const explicit = {
      mcp: { trace: { type: 'local', command: ['trace-mcp', 'serve', '--preset', 'router'] } },
    };
    assert.deepEqual(mergeMcpEntry(explicit).changed, []);

    const withEnv = {
      mcp: {
        trace: {
          type: 'local',
          command: ['trace-mcp', 'serve'],
          environment: { TRACE_MCP_PRESET: 'standard' },
        },
      },
    };
    assert.deepEqual(mergeMcpEntry(withEnv).changed, []);

    const equalsForm = {
      mcp: { trace: { type: 'local', command: ['trace-mcp', 'serve', '--preset=dev'] } },
    };
    assert.deepEqual(mergeMcpEntry(equalsForm).changed, []);
  });

  it('leaves an unrecognised custom entry untouched', () => {
    const custom = {
      mcp: { trace: { type: 'local', command: ['custom-wrapper.sh'] } },
    };
    const { config, changed } = mergeMcpEntry(custom);
    assert.deepEqual(changed, []);
    assert.deepEqual((config.mcp as any).trace.command, ['custom-wrapper.sh']);
  });

  it('supports a custom server name', () => {
    const { config, changed } = mergeMcpEntry({}, { serverName: 'code' });
    assert.deepEqual(changed, ['mcp.code']);
    const entry = (config.mcp as any).code;
    assert.deepEqual(entry.command, ['trace-mcp', 'serve', '--preset', 'minimal']);
  });
});

describe('mergeInstructions / mergeSkillsPath / mergePluginEntry', () => {
  it('adds instructions once', () => {
    const a = mergeInstructions({}, '/repo/integrations/opencode/instructions/trace-mcp.md');
    assert.deepEqual(a.changed, ['instructions']);
    assert.deepEqual(a.config.instructions, [
      '/repo/integrations/opencode/instructions/trace-mcp.md',
    ]);
    const b = mergeInstructions(a.config, '/repo/integrations/opencode/instructions/trace-mcp.md');
    assert.deepEqual(b.changed, []);
  });

  it('adds skills.paths once and keeps existing skill config', () => {
    const a = mergeSkillsPath({ skills: { urls: ['https://x'] } }, '/repo/skills');
    assert.deepEqual(a.changed, ['skills.paths']);
    assert.deepEqual(a.config.skills, { urls: ['https://x'], paths: ['/repo/skills'] });
    assert.deepEqual(mergeSkillsPath(a.config, '/repo/skills').changed, []);
  });

  it('adds local and tuple plugin entries once', () => {
    const a = mergePluginEntry({}, '/repo/plugin/trace-mcp.ts');
    assert.deepEqual(a.changed, ['plugin']);
    assert.deepEqual(a.config.plugin, ['/repo/plugin/trace-mcp.ts']);
    const b = mergePluginEntry(
      { plugin: [['/repo/plugin/trace-mcp.ts', { preset: 'minimal' }]] },
      '/repo/plugin/trace-mcp.ts',
    );
    assert.deepEqual(b.changed, []);
    const c = mergePluginEntry({ plugin: ['other-plugin'] }, '/repo/plugin/trace-mcp.ts');
    assert.deepEqual(c.config.plugin, ['other-plugin', '/repo/plugin/trace-mcp.ts']);
  });
});

describe('OpenCode v2 native config helpers', () => {
  it('builds a v2 local MCP entry for Code Mode (no codemode flag) with the lean preset', () => {
    const entry = buildTraceMcpEntryV2();
    assert.deepEqual(entry, {
      type: 'local',
      command: ['trace-mcp', 'serve', '--preset', 'minimal'],
      disabled: false,
    });
    assert.equal('codemode' in entry, false);
  });

  it('merges mcp.servers.<name> idempotently and handles existing entries', () => {
    const a = mergeMcpV2Entry({ theme: 'x' });
    assert.deepEqual(a.changed, ['mcp.servers.trace']);
    assert.equal(a.config.theme, 'x');
    assert.deepEqual((a.config.mcp as any).servers.trace, {
      type: 'local',
      command: ['trace-mcp', 'serve', '--preset', 'minimal'],
      disabled: false,
    });
    const b = mergeMcpV2Entry(a.config);
    assert.deepEqual(b.changed, []);
    assert.deepEqual(b.config, a.config);

    const explicit = {
      mcp: {
        servers: {
          trace: { type: 'local', command: ['trace-mcp', 'serve', '--preset', 'router'] },
        },
      },
    };
    assert.deepEqual(mergeMcpV2Entry(explicit).changed, []);

    const noPreset = {
      mcp: { servers: { trace: { type: 'local', command: ['trace-mcp', 'serve'] } } },
    };
    const fixed = mergeMcpV2Entry(noPreset);
    assert.deepEqual(fixed.changed, ['mcp.servers.trace.command']);
    assert.deepEqual((fixed.config.mcp as any).servers.trace.command, [
      'trace-mcp',
      'serve',
      '--preset',
      'minimal',
    ]);

    const legacy = {
      mcp: { trace: { type: 'local', command: ['trace-mcp', 'serve'], enabled: true } },
    };
    const migrated = mergeMcpV2Entry(legacy);
    assert.deepEqual(migrated.changed, ['mcp.trace.command']);
    assert.deepEqual((migrated.config.mcp as any).trace.command, [
      'trace-mcp',
      'serve',
      '--preset',
      'minimal',
    ]);
  });

  it('migrates an old codemode: false entry back to Code Mode without touching a true flag', () => {
    const flat = {
      mcp: {
        servers: {
          trace: {
            type: 'local',
            command: ['trace-mcp', 'serve', '--preset', 'minimal'],
            disabled: false,
            codemode: false,
          },
        },
      },
    };
    const fixed = mergeMcpV2Entry(flat);
    assert.deepEqual(fixed.changed, ['mcp.servers.trace.codemode']);
    const entry = (fixed.config.mcp as any).servers.trace;
    assert.equal('codemode' in entry, false);
    assert.equal(entry.disabled, false);
    assert.deepEqual(mergeMcpV2Entry(fixed.config).changed, []);

    const explicitTrue = {
      mcp: {
        servers: {
          trace: {
            type: 'local',
            command: ['trace-mcp', 'serve', '--preset', 'minimal'],
            disabled: false,
            codemode: true,
          },
        },
      },
    };
    const kept = mergeMcpV2Entry(explicitTrue);
    assert.deepEqual(kept.changed, []);
    assert.equal((kept.config.mcp as any).servers.trace.codemode, true);
  });

  it('merges plugins as directory entries with options once', () => {
    const a = mergePluginsV2({}, '/opt/trace/plugin', { preset: 'minimal', bin: 'trace-mcp' });
    assert.deepEqual(a.changed, ['plugins']);
    assert.deepEqual(a.config.plugins, [
      { package: '/opt/trace/plugin', options: { preset: 'minimal', bin: 'trace-mcp' } },
    ]);
    const b = mergePluginsV2(a.config, '/opt/trace/plugin', { preset: 'minimal' });
    assert.deepEqual(b.changed, []);
    const c = mergePluginsV2({ plugins: ['/opt/trace/plugin'] }, '/opt/trace/plugin');
    assert.deepEqual(c.changed, []);
    const d = mergePluginsV2({ plugins: ['other'] }, '/opt/trace/plugin');
    assert.deepEqual(d.config.plugins, ['other', '/opt/trace/plugin']);
  });

  it('merges new guardOptions into an existing v2 plugin entry on upgrade', () => {
    const oldConfig = {
      plugins: [{ package: '/opt/trace/plugin', options: { preset: 'minimal', bin: 'trace-mcp' } }],
    };
    const guardOptions = { stopAfterPack: true, allowTargetedReads: false };
    const upgraded = mergePluginsV2(oldConfig, '/opt/trace/plugin', {
      preset: 'minimal',
      bin: 'trace-mcp',
      guardOptions,
    });
    assert.deepEqual(upgraded.changed, ['plugins.options']);
    assert.deepEqual(upgraded.config.plugins, [
      {
        package: '/opt/trace/plugin',
        options: { preset: 'minimal', bin: 'trace-mcp', guardOptions },
      },
    ]);
    const again = mergePluginsV2(upgraded.config, '/opt/trace/plugin', {
      preset: 'minimal',
      bin: 'trace-mcp',
      guardOptions,
    });
    assert.deepEqual(again.changed, []);

    // User guardOptions keys are kept; explicit scalar options are not overwritten.
    const custom = {
      plugins: [
        {
          package: '/opt/trace/plugin',
          options: { preset: 'router', guardOptions: { navigationMin: 3 } },
        },
      ],
    };
    const merged = mergePluginsV2(custom, '/opt/trace/plugin', {
      preset: 'minimal',
      bin: 'trace-mcp',
      guardOptions,
    });
    assert.deepEqual(merged.changed, ['plugins.options']);
    const entry = (merged.config.plugins as any)[0];
    assert.equal(entry.options.preset, 'router');
    assert.equal(entry.options.bin, 'trace-mcp');
    assert.deepEqual(entry.options.guardOptions, { navigationMin: 3, ...guardOptions });

    // A string plugin entry is upgraded to a package/options object when
    // installer options are supplied.
    const fromString = mergePluginsV2({ plugins: ['/opt/trace/plugin'] }, '/opt/trace/plugin', {
      preset: 'minimal',
      bin: 'trace-mcp',
      guardOptions,
    });
    assert.deepEqual(fromString.changed, ['plugins.options']);
    assert.deepEqual(fromString.config.plugins, [
      {
        package: '/opt/trace/plugin',
        options: { preset: 'minimal', bin: 'trace-mcp', guardOptions },
      },
    ]);
  });

  it('merges skills into a native array, legacy object or fresh config', () => {
    assert.deepEqual(mergeSkillsV2({}, '/s').config.skills, ['/s']);
    assert.deepEqual(mergeSkillsV2({ skills: ['/a'] }, '/s').config.skills, ['/a', '/s']);
    assert.deepEqual(mergeSkillsV2({ skills: ['/s'] }, '/s').changed, []);
    assert.deepEqual(mergeSkillsV2({ skills: { paths: ['/a'], urls: [] } }, '/s').config.skills, {
      paths: ['/a', '/s'],
      urls: [],
    });
  });

  it('builds the 53-rule host permission backstop (read/edit deny on code, .env deny)', () => {
    const rules = buildTraceGuardPermissions();
    assert.equal(CODE_EXTENSIONS.length, 25);
    assert.equal(rules.length, 53);
    assert.equal(rules.filter((r) => r.action === 'edit' && r.effect === 'deny').length, 25);
    assert.equal(rules.filter((r) => r.action === 'read' && r.effect === 'deny').length, 27);
    assert.deepEqual(rules.slice(-3), [
      { action: 'read', resource: '*.env', effect: 'deny' },
      { action: 'read', resource: '*.env.*', effect: 'deny' },
      { action: 'read', resource: '*.env.example', effect: 'allow' },
    ]);
    assert.ok(
      rules.some((r) => r.action === 'read' && r.resource === '*.php' && r.effect === 'deny'),
    );
    assert.ok(
      rules.some((r) => r.action === 'edit' && r.resource === '*.astro' && r.effect === 'deny'),
    );
  });

  it('appends permission rules once at the end and keeps user rules', () => {
    const userRule = { action: 'bash', resource: '*', effect: 'allow' as const };
    const preexisting = { action: 'read', resource: '*.php', effect: 'deny' as const };
    const a = mergePermissionsV2({ theme: 'x', permissions: [userRule, preexisting] });
    assert.deepEqual(a.changed, ['permissions']);
    const perms = a.config.permissions as Array<Record<string, string>>;
    assert.equal(perms[0], userRule);
    assert.equal(perms.length, 54); // user rule + the 53 guard rules (php deny already present)
    const key = (r: any) => `${r.action}\u0000${r.resource}\u0000${r.effect}`;
    assert.equal(new Set(perms.map(key)).size, perms.length);
    const b = mergePermissionsV2(a.config);
    assert.deepEqual(b.changed, []);
    assert.deepEqual(b.config.permissions, a.config.permissions);
  });
});

describe('resolvePluginOptions', () => {
  it('uses defaults with no options or env', () => {
    const opts = resolvePluginOptions({}, {});
    assert.equal(opts.serverName, DEFAULT_PLUGIN_OPTIONS.serverName);
    assert.equal(opts.bin, 'trace-mcp');
    assert.equal(opts.preset, 'minimal');
    assert.equal(opts.guard, 'strict');
    assert.equal(opts.registerMcp, true);
  });

  it('lets env override defaults and explicit options win over env', () => {
    const env = {
      TRACE_MCP_PRESET: 'router',
      TRACE_MCP_SERVER_NAME: 'code',
      TRACE_MCP_BIN: '/bin/trace-mcp',
      TRACE_MCP_OPENCODE_GUARD: 'coach',
    };
    const fromEnv = resolvePluginOptions({}, env);
    assert.equal(fromEnv.preset, 'router');
    assert.equal(fromEnv.serverName, 'code');
    assert.equal(fromEnv.bin, '/bin/trace-mcp');
    assert.equal(fromEnv.guard, 'advisory');

    const explicit = resolvePluginOptions({ preset: 'standard', guard: 'off' }, env);
    assert.equal(explicit.preset, 'standard');
    assert.equal(explicit.guard, 'off');
  });

  it('ignores unknown guard strings and falls back to default', () => {
    assert.equal(resolvePluginOptions({}, { TRACE_MCP_OPENCODE_GUARD: 'bogus' }).guard, 'strict');
  });
});
