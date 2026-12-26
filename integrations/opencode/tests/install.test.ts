import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import {
  detectCliFormat,
  install,
  parseArgs,
  parseJsonc,
  resolveFormat,
  resolveTargets,
  uninstall,
  verify,
} from '../scripts/install.mjs';

function tempHome() {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-install-home-'));
  return home;
}

function opts(home: string, extra: Record<string, unknown> = {}) {
  return {
    command: 'install',
    home,
    format: 'v1',
    preset: 'minimal',
    bin: '/opt/trace-mcp',
    serverName: 'trace',
    dryRun: false,
    json: false,
    live: false,
    backup: true,
    project: undefined,
    projectFlag: false,
    configDir: undefined,
    ...extra,
  };
}

describe('parseJsonc / parseArgs', () => {
  it('parses comments and trailing commas', () => {
    const parsed = parseJsonc(`{
      // a comment
      "$schema": "https://opencode.ai/config.json",
      /* block */
      "mcp": { "trace": { "command": ["trace-mcp", "serve"], }, },
    }`);
    assert.equal(parsed.$schema, 'https://opencode.ai/config.json');
    assert.deepEqual(parsed.mcp.trace.command, ['trace-mcp', 'serve']);
  });

  it('parses flags and commands', () => {
    const p = parseArgs(['install', '--project', '/tmp/p', '--preset', 'router', '--dry-run']);
    assert.equal(p.command, 'install');
    assert.equal(p.projectFlag, true);
    assert.equal(p.project, path.resolve('/tmp/p'));
    assert.equal(p.preset, 'router');
    assert.equal(p.dryRun, true);
    assert.equal(p.format, 'auto');
    const v = parseArgs(['verify', '--home', '/tmp/h', '--json', '--format', 'v2']);
    assert.equal(v.command, 'verify');
    assert.equal(v.json, true);
    assert.equal(v.format, 'v2');
    assert.equal(v.home, path.resolve('/tmp/h'));
    assert.throws(() => parseArgs(['install', '--format', 'v3']), /Unknown --format/);
  });

  it('resolveFormat honors explicit format, config markers, and CLI fallback', () => {
    assert.equal(resolveFormat({ format: 'v1' }, {}), 'v1');
    assert.equal(resolveFormat({ format: 'v2' }, {}), 'v2');
    assert.equal(resolveFormat({ format: 'auto' }, { plugins: ['/x'] }), 'v2');
    assert.equal(resolveFormat({ format: 'auto' }, { mcp: { servers: {} } }), 'v2');
    // The hidden CI/non-CLI environments fall back to v2 when nothing indicates v1.
    assert.ok(['v1', 'v2'].includes(detectCliFormat() ?? 'v2'));
  });
});

describe('global install / verify / uninstall', () => {
  it('installs config and self-contained assets, verifies, and is idempotent', () => {
    const home = tempHome();
    const o = opts(home);
    const first = install(o);
    const configFile = path.join(home, '.config', 'opencode', 'opencode.json');
    assert.equal(first.configFile, configFile);
    assert.ok(first.changed.includes('mcp.trace'));
    assert.ok(fs.existsSync(configFile));

    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.deepEqual(config.mcp.trace, {
      type: 'local',
      command: ['/opt/trace-mcp', 'serve', '--preset', 'minimal'],
      enabled: true,
    });
    const instRoot = path.join(home, '.config', 'opencode', 'trace-mcp');
    assert.deepEqual(config.instructions, [path.join(instRoot, 'instructions', 'trace-mcp.md')]);
    assert.deepEqual(config.skills, { paths: [path.join(instRoot, 'skills')] });
    assert.deepEqual(config.plugin, [path.join(instRoot, 'plugin', 'trace-mcp.ts')]);
    assert.ok(fs.existsSync(path.join(instRoot, 'plugin', 'lib', 'guard.ts')));
    assert.ok(fs.existsSync(path.join(instRoot, 'instructions', 'trace-mcp.md')));
    assert.ok(fs.existsSync(path.join(instRoot, 'skills', 'trace-mcp', 'SKILL.md')));
    assert.ok(
      fs.existsSync(path.join(home, '.config', 'opencode', 'commands', 'trace-context.md')),
    );

    const before = fs.readFileSync(configFile, 'utf-8');
    const second = install(o);
    assert.deepEqual(second.changed, []);
    assert.equal(fs.readFileSync(configFile, 'utf-8'), before);

    const report = verify(opts(home, { command: 'verify' }));
    assert.equal(report.ok, true, JSON.stringify(report.checks.filter((c: any) => !c.ok)));
    for (const c of report.checks) assert.equal(c.ok, true, `${c.name}: ${c.detail}`);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('preserves existing settings and explicit presets, backs up the original', () => {
    const home = tempHome();
    const dir = path.join(home, '.config', 'opencode');
    fs.mkdirSync(dir, { recursive: true });
    const configFile = path.join(dir, 'opencode.json');
    fs.writeFileSync(
      configFile,
      `{
  // keep me
  "theme": "tokyo",
  "mcp": {
    "trace": { "type": "local", "command": ["trace-mcp", "serve", "--preset", "router"], "enabled": true },
    "other": { "type": "local", "command": ["other-mcp"] }
  },
  "instructions": ["MY.md"]
}
`,
    );
    const report = install(opts(home, { bin: 'trace-mcp' }));
    // explicit preset preserved; instructions appended; other entries kept
    assert.ok(!report.changed.some((c: string) => c.startsWith('mcp.trace')));
    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.equal(config.theme, 'tokyo');
    assert.deepEqual(config.mcp.other, { type: 'local', command: ['other-mcp'] });
    assert.deepEqual(config.mcp.trace.command, ['trace-mcp', 'serve', '--preset', 'router']);
    assert.equal(config.instructions[0], 'MY.md');
    assert.ok(
      config.instructions.includes(path.join(dir, 'trace-mcp', 'instructions', 'trace-mcp.md')),
    );
    assert.ok(fs.existsSync(`${configFile}.trace-mcp.bak`));
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('uses opencode.jsonc when present', () => {
    const home = tempHome();
    const dir = path.join(home, '.config', 'opencode');
    fs.mkdirSync(dir, { recursive: true });
    const jsonc = path.join(dir, 'opencode.jsonc');
    fs.writeFileSync(jsonc, '{\n  // comment\n  "theme": "x",\n}\n');
    const o = opts(home);
    assert.equal(resolveTargets(o).configFile, jsonc);
    install(o);
    const parsed = JSON.parse(fs.readFileSync(jsonc, 'utf-8'));
    assert.equal(parsed.theme, 'x');
    assert.ok(parsed.mcp.trace);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('dry-run writes nothing', () => {
    const home = tempHome();
    install(opts(home, { dryRun: true }));
    assert.equal(fs.existsSync(path.join(home, '.config', 'opencode', 'opencode.json')), false);
    assert.equal(fs.existsSync(path.join(home, '.config', 'opencode', 'trace-mcp')), false);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('verify reports failures when nothing is installed', () => {
    const home = tempHome();
    const report = verify(opts(home, { command: 'verify', bin: '/opt/trace-mcp' }));
    assert.equal(report.ok, false);
    assert.ok(report.checks.some((c: any) => !c.ok));
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('uninstall removes only trace-mcp entries and assets', () => {
    const home = tempHome();
    const dir = path.join(home, '.config', 'opencode');
    fs.mkdirSync(dir, { recursive: true });
    const configFile = path.join(dir, 'opencode.json');
    fs.writeFileSync(
      configFile,
      JSON.stringify({ theme: 'keep', mcp: { other: { type: 'local', command: ['other'] } } }),
    );
    install(opts(home));
    const report = uninstall(opts(home, { command: 'uninstall' }));
    assert.ok(report.changed.includes('mcp.trace'));
    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.equal(config.theme, 'keep');
    assert.deepEqual(config.mcp, { other: { type: 'local', command: ['other'] } });
    assert.equal(config.instructions, undefined);
    assert.equal(config.skills, undefined);
    assert.equal(config.plugin, undefined);
    assert.equal(fs.existsSync(path.join(dir, 'trace-mcp')), false);
    assert.equal(fs.existsSync(path.join(dir, 'commands', 'trace-context.md')), false);
    fs.rmSync(home, { recursive: true, force: true });
  });
});

describe('v2 native install / verify / uninstall', () => {
  it('writes native v2 config (mcp.servers + plugins dir + permissions, skills skipped)', () => {
    const home = tempHome();
    const o = opts(home, { format: 'v2' });
    const report = install(o);
    assert.equal(report.format, 'v2');
    assert.ok(report.changed.includes('mcp.servers.trace'));
    assert.ok(report.changed.includes('permissions'));
    const configFile = path.join(home, '.config', 'opencode', 'opencode.json');
    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    const instRoot = path.join(home, '.config', 'opencode', 'trace-mcp');
    assert.deepEqual(config.mcp.servers.trace, {
      type: 'local',
      command: ['/opt/trace-mcp', 'serve', '--preset', 'minimal'],
      disabled: false,
    });
    assert.equal('codemode' in config.mcp.servers.trace, false);
    assert.deepEqual(config.plugins, [
      {
        package: path.join(instRoot, 'plugin'),
        options: {
          preset: 'minimal',
          bin: '/opt/trace-mcp',
          guardOptions: { stopAfterPack: true, allowTargetedReads: false },
        },
      },
    ]);
    // The skills catalog is not listed in v2 (prompt cost); permissions backstop is merged.
    assert.equal(config.skills, undefined);
    assert.deepEqual(config.instructions, [path.join(instRoot, 'instructions', 'trace-mcp.md')]);
    assert.equal(config.permissions.length, 53);
    assert.ok(
      config.permissions.some(
        (r: any) => r.action === 'read' && r.resource === '*.php' && r.effect === 'deny',
      ),
    );
    assert.ok(
      config.permissions.some(
        (r: any) => r.action === 'edit' && r.resource === '*.ts' && r.effect === 'deny',
      ),
    );
    assert.ok(fs.existsSync(path.join(instRoot, 'plugin', 'package.json')));
    assert.ok(fs.existsSync(path.join(instRoot, 'plugin', 'trace-mcp.ts')));
    assert.ok(
      fs.existsSync(path.join(home, '.config', 'opencode', 'commands', 'trace-context.md')),
    );

    const before = fs.readFileSync(configFile, 'utf-8');
    const second = install(o);
    assert.deepEqual(second.changed, []);
    assert.equal(fs.readFileSync(configFile, 'utf-8'), before);

    const verified = verify(opts(home, { command: 'verify', format: 'v2' }));
    assert.equal(verified.ok, true, JSON.stringify(verified.checks.filter((c: any) => !c.ok)));
    assert.equal(verified.format, 'v2');
    assert.equal(verified.checks.find((c: any) => c.name === 'permissions.code_ext')?.ok, true);

    const un = uninstall(opts(home, { command: 'uninstall', format: 'v2' }));
    assert.ok(un.changed.includes('mcp.servers.trace'));
    assert.ok(un.changed.includes('plugins'));
    assert.ok(un.changed.includes('permissions'));
    const after = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.equal(after.mcp, undefined);
    assert.equal(after.plugins, undefined);
    assert.equal(after.skills, undefined);
    assert.equal(after.instructions, undefined);
    assert.equal(after.permissions, undefined);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('merges guard permissions on install and removes only trace-mcp rules on uninstall', () => {
    const home = tempHome();
    const dir = path.join(home, '.config', 'opencode');
    fs.mkdirSync(dir, { recursive: true });
    const configFile = path.join(dir, 'opencode.json');
    const custom = { action: 'bash', resource: 'git *', effect: 'allow' };
    fs.writeFileSync(configFile, JSON.stringify({ theme: 'keep', permissions: [custom] }));
    const o = opts(home, { format: 'v2' });
    const report = install(o);
    assert.ok(report.changed.includes('permissions'));
    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.equal(config.theme, 'keep');
    assert.equal(config.permissions.length, 54);
    assert.deepEqual(config.permissions[0], custom);
    assert.ok(
      config.permissions.some(
        (r: any) => r.action === 'read' && r.resource === '*.php' && r.effect === 'deny',
      ),
    );
    const verified = verify(opts(home, { command: 'verify', format: 'v2' }));
    const permCheck = verified.checks.find((c: any) => c.name === 'permissions.code_ext');
    assert.equal(permCheck?.ok, true, permCheck?.detail);

    const un = uninstall(opts(home, { command: 'uninstall', format: 'v2' }));
    assert.ok(un.changed.includes('permissions'));
    const after = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.deepEqual(after.permissions, [custom]);
    assert.equal(after.theme, 'keep');
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('upgrades an installed codemode: false entry to Code Mode idempotently', () => {
    const home = tempHome();
    const dir = path.join(home, '.config', 'opencode');
    fs.mkdirSync(dir, { recursive: true });
    const configFile = path.join(dir, 'opencode.json');
    fs.writeFileSync(
      configFile,
      JSON.stringify({
        mcp: {
          servers: {
            trace: {
              type: 'local',
              command: ['/opt/trace-mcp', 'serve', '--preset', 'minimal'],
              disabled: false,
              codemode: false,
            },
          },
        },
      }),
    );
    const report = install(opts(home, { format: 'v2' }));
    assert.ok(report.changed.includes('mcp.servers.trace.codemode'));
    assert.ok(!report.changed.includes('mcp.servers.trace.command'));
    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.equal('codemode' in config.mcp.servers.trace, false);
    assert.deepEqual(install(opts(home, { format: 'v2' })).changed, []);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('upgrades an existing v2 plugin entry with the new guardOptions', () => {
    const home = tempHome();
    const dir = path.join(home, '.config', 'opencode');
    fs.mkdirSync(dir, { recursive: true });
    const configFile = path.join(dir, 'opencode.json');
    const instRoot = path.join(dir, 'trace-mcp');
    const pluginDir = path.join(instRoot, 'plugin');
    fs.writeFileSync(
      configFile,
      JSON.stringify({
        plugins: [{ package: pluginDir, options: { preset: 'minimal', bin: '/opt/trace-mcp' } }],
      }),
    );
    const report = install(opts(home, { format: 'v2' }));
    assert.ok(report.changed.includes('plugins.options'));
    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.deepEqual(config.plugins, [
      {
        package: pluginDir,
        options: {
          preset: 'minimal',
          bin: '/opt/trace-mcp',
          guardOptions: { stopAfterPack: true, allowTargetedReads: false },
        },
      },
    ]);
    assert.equal(config.permissions.length, 53);
    assert.deepEqual(install(opts(home, { format: 'v2' })).changed, []);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('auto-detects v2 from existing native config markers', () => {
    const home = tempHome();
    const dir = path.join(home, '.config', 'opencode');
    fs.mkdirSync(dir, { recursive: true });
    const configFile = path.join(dir, 'opencode.json');
    fs.writeFileSync(configFile, JSON.stringify({ plugins: [], theme: 'keep' }));
    const report = install(opts(home, { format: 'auto' }));
    assert.equal(report.format, 'v2');
    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    assert.equal(config.theme, 'keep');
    assert.ok(config.mcp.servers.trace);
    fs.rmSync(home, { recursive: true, force: true });
  });

  it('installs v2 into a project with plugins dir entry', () => {
    const home = tempHome();
    const project = path.join(home, 'project');
    fs.mkdirSync(project, { recursive: true });
    const o = opts(home, {
      format: 'v2',
      projectFlag: true,
      project,
    });
    install(o);
    const config = JSON.parse(fs.readFileSync(path.join(project, 'opencode.json'), 'utf-8'));
    const instRoot = path.join(project, '.opencode', 'trace-mcp');
    assert.deepEqual(config.plugins, [
      {
        package: path.join(instRoot, 'plugin'),
        options: {
          preset: 'minimal',
          bin: '/opt/trace-mcp',
          guardOptions: { stopAfterPack: true, allowTargetedReads: false },
        },
      },
    ]);
    assert.ok(config.mcp.servers.trace);
    assert.equal(config.permissions.length, 53);
    const verified = verify(
      opts(home, { command: 'verify', format: 'v2', projectFlag: true, project }),
    );
    assert.equal(verified.ok, true, JSON.stringify(verified.checks.filter((c: any) => !c.ok)));
    fs.rmSync(home, { recursive: true, force: true });
  });
});

describe('project-scope install', () => {
  it('installs into <project>/opencode.json and .opencode/trace-mcp', () => {
    const home = tempHome();
    const project = path.join(home, 'project');
    fs.mkdirSync(project, { recursive: true });
    const o = opts(home, { projectFlag: true, project });
    const report = install(o);
    assert.equal(report.scope, 'project');
    const configFile = path.join(project, 'opencode.json');
    assert.ok(fs.existsSync(configFile));
    const config = JSON.parse(fs.readFileSync(configFile, 'utf-8'));
    const instRoot = path.join(project, '.opencode', 'trace-mcp');
    assert.deepEqual(config.plugin, [path.join(instRoot, 'plugin', 'trace-mcp.ts')]);
    assert.ok(fs.existsSync(path.join(instRoot, 'plugin', 'lib', 'guard.ts')));
    assert.ok(fs.existsSync(path.join(project, '.opencode', 'commands', 'trace-impact.md')));
    const verified = verify(opts(home, { command: 'verify', projectFlag: true, project }));
    assert.equal(verified.ok, true, JSON.stringify(verified.checks.filter((c: any) => !c.ok)));
    fs.rmSync(home, { recursive: true, force: true });
  });
});
