import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import YAML from 'yaml';

// Release PR #2027 bumped the Node/desktop/npm version to 4.0.0 while Rust
// stayed at 3.48.1, so shipped binaries reported the old version. These guards
// keep every current-version Rust surface tied to package.json and assert the
// release-please extra-files entries that make future release PRs update them.
const root = join(import.meta.dirname, '../..');
const read = (rel: string) => readFileSync(join(root, rel), 'utf8');
const pkg = JSON.parse(read('package.json')) as { version: string };
const config = JSON.parse(read('release-please-config.json')) as {
  packages: Record<
    string,
    { 'extra-files': Array<string | { type?: string; path?: string; jsonpath?: string }> }
  >;
};

function workspaceVersion(cargoToml: string): string {
  const section = cargoToml.match(/\[workspace\.package\]\n([\s\S]*?)(?:\n\[|$)/)?.[1] ?? '';
  const version = section.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
  expect(version, 'rust/Cargo.toml [workspace.package].version').toBeTruthy();
  return version as string;
}

function lockWorkspacePackages(cargoLock: string): Array<{ name: string; version: string }> {
  const packages: Array<{ name: string; version: string }> = [];
  for (const block of cargoLock.split(/^\[\[package\]\]\s*$/m).slice(1)) {
    if (/^source\s*=/m.test(block)) continue;
    const name = block.match(/^name\s*=\s*"([^"]+)"/m)?.[1];
    const version = block.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
    expect(name, 'workspace [[package]] name').toBeTruthy();
    expect(version, `workspace [[package]] ${name} version`).toBeTruthy();
    packages.push({ name: name as string, version: version as string });
  }
  return packages;
}

function hasExtraFile(type: string, path: string, jsonpath: string): boolean {
  return config.packages['.']['extra-files'].some(
    (entry) =>
      typeof entry === 'object' &&
      entry.type === type &&
      entry.path === path &&
      entry.jsonpath === jsonpath,
  );
}

describe('Rust workspace release version', () => {
  const cargoVersion = workspaceVersion(read('rust/Cargo.toml'));
  const lockPackages = lockWorkspacePackages(read('rust/Cargo.lock'));
  const initialize = JSON.parse(read('rust/fixtures/contracts/initialize.json')) as {
    serverInfo: { version: string };
  };
  const replayBaseline = JSON.parse(
    read('rust/fixtures/contracts/conformance_replay_baseline.json'),
  ) as { rust_version: string };
  const differentialBaseline = JSON.parse(
    read('rust/fixtures/contracts/conformance_differential_baseline.json'),
  ) as { rust_version: string };

  it('release-please updates Cargo.toml, Cargo.lock workspace entries and rust_version fixtures', () => {
    expect(hasExtraFile('toml', 'rust/Cargo.toml', '$.workspace.package.version')).toBe(true);
    expect(
      hasExtraFile('toml', 'rust/Cargo.lock', '$.package[?(!@.source)].version'),
      'source-less [[package]] entries are exactly the workspace members',
    ).toBe(true);
    expect(
      hasExtraFile('json', 'rust/fixtures/contracts/initialize.json', '$.serverInfo.version'),
    ).toBe(true);
    expect(
      hasExtraFile(
        'json',
        'rust/fixtures/contracts/conformance_replay_baseline.json',
        '$.rust_version',
      ),
    ).toBe(true);
    expect(
      hasExtraFile(
        'json',
        'rust/fixtures/contracts/conformance_differential_baseline.json',
        '$.rust_version',
      ),
    ).toBe(true);
  });

  it('Cargo.lock workspace members match the workspace version', () => {
    expect(lockPackages.length).toBeGreaterThanOrEqual(12);
    for (const pkgEntry of lockPackages) {
      expect(pkgEntry.version, `rust/Cargo.lock ${pkgEntry.name}`).toBe(cargoVersion);
    }
  });

  it('current-version Rust files track package.json', () => {
    expect(cargoVersion, 'rust/Cargo.toml vs package.json').toBe(pkg.version);
    expect(initialize.serverInfo.version, 'initialize.json serverInfo.version').toBe(pkg.version);
    expect(replayBaseline.rust_version, 'replay baseline rust_version').toBe(pkg.version);
    expect(differentialBaseline.rust_version, 'differential baseline rust_version').toBe(
      pkg.version,
    );
  });

  it('release app builds sync Cargo.lock workspace versions before cargo --locked', () => {
    const workflow = YAML.parse(read('.github/workflows/release.yml')) as {
      jobs: Record<string, { steps: Array<{ name?: string; run?: string }> }>;
    };
    for (const jobName of ['build-app-mac', 'build-app-win']) {
      const steps = workflow.jobs[jobName]?.steps ?? [];
      const sync = steps.findIndex(
        (step) => step.name === 'Sync Cargo.lock workspace versions from Cargo.toml',
      );
      const build = steps.findIndex((step) =>
        step.run?.includes('cargo build --manifest-path rust/Cargo.toml'),
      );
      expect(sync, `${jobName} sync step`).toBeGreaterThan(-1);
      expect(build, `${jobName} cargo build step`).toBeGreaterThan(sync);
      expect(steps[sync].run).toContain('node scripts/sync-rust-workspace-version.mjs');
      expect(steps[build].run).toContain('--locked');
    }
  });
});
