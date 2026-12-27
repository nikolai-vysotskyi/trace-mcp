import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { describe, expect, it } from 'vitest';
import YAML from 'yaml';

const root = join(import.meta.dirname, '../..');
const config = JSON.parse(readFileSync(join(root, 'release-please-config.json'), 'utf8'));
const workflow = YAML.parse(readFileSync(join(root, '.github/workflows/release.yml'), 'utf8'));

describe('release visibility gate', () => {
  it('creates a draft and a real tag before starting artifact builds', () => {
    expect(config.draft).toBe(true);
    expect(config['force-tag-creation']).toBe(true);
    expect(workflow.jobs['build-app-mac'].needs).toBe('release-please');
    expect(workflow.jobs['build-app-win'].needs).toBe('release-please');
  });

  it('publishes only after both app builds and asset verification', () => {
    const gate = workflow.jobs['verify-release-assets'];
    expect(gate.needs).toEqual(['release-please', 'build-app-mac', 'build-app-win']);
    const steps = gate.steps as Array<{ name?: string; run?: string }>;
    const verify = steps.findIndex(
      (step) => step.name === 'Assert every updater artifact is on the release',
    );
    const publish = steps.findIndex(
      (step) => step.name === 'Publish the verified release as stable',
    );
    expect(verify).toBeGreaterThan(-1);
    expect(publish).toBeGreaterThan(verify);
    expect(steps[publish].run).toContain('draft=false');
    expect(steps[publish].run).toContain('prerelease=false');
    expect(workflow.jobs.publish.needs).toContain('verify-release-assets');
  });

  // The step runs on ubuntu; a stub `gh` records its calls.
  it.skipIf(process.platform === 'win32').each([
    { tag: 'v4.0.0', latest: 'v3.48.1', promoted: true },
    { tag: 'v4.0.0', latest: 'v4.0.0', promoted: true },
    { tag: 'v3.10.0', latest: 'v3.9.0', promoted: true },
    { tag: 'v3.48.1', latest: 'v4.0.0', promoted: false },
  ])('publishing $tag while $latest is latest: promoted=$promoted', ({ tag, latest, promoted }) => {
    const steps = workflow.jobs['verify-release-assets'].steps as Array<{
      name?: string;
      run?: string;
    }>;
    const { run } = steps.find((s) => s.name === 'Publish the verified release as stable')!;
    const dir = mkdtempSync(join(tmpdir(), 'release-gate-'));
    try {
      const log = join(dir, 'calls.log');
      writeFileSync(
        join(dir, 'gh'),
        `#!/bin/sh
echo "$*" >> "$GH_LOG"
case "$*" in
  "release view"*) echo 42 ;;
  *releases/latest*) echo "$GH_LATEST" ;;
esac
`,
        { mode: 0o755 },
      );
      const result = spawnSync('bash', ['-e', '-c', run!], {
        encoding: 'utf8',
        env: {
          ...process.env,
          PATH: `${dir}${delimiter}${process.env.PATH}`,
          GH_LOG: log,
          GH_LATEST: latest,
          REPO: 'o/r',
          TAG: tag,
        },
      });
      expect(result.status, result.stderr).toBe(0);
      const calls = readFileSync(log, 'utf8');
      expect(calls).toContain('repos/o/r/releases/42 -F draft=false -F prerelease=false');
      expect(calls.includes(`release edit ${tag} --repo o/r --latest`)).toBe(promoted);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it('runs downstream publish jobs after a dispatch skips app builds', () => {
    for (const jobName of ['publish', 'verify-win-update']) {
      const job = workflow.jobs[jobName];
      expect(job.needs).toContain('verify-release-assets');
      expect(job.if).toContain('!cancelled()');
      expect(job.if).toContain("needs.verify-release-assets.result == 'success'");
      expect(job.if).toContain("github.event.inputs.publish_tag != ''");
    }
  });
});
