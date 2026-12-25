import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { unmountedVolumeFixture } from '../helpers/unmounted-volume.js';
import { assessMissingRoot, resolvePruneMissingProjects } from '../../src/missing-root.js';
import { validateConfigUpdate } from '../../src/config.js';

describe('missing-root pruning policy', () => {
  const unsets: string[] = [];

  afterEach(() => {
    for (const root of unsets.splice(0)) {
      fs.rmSync(root, { recursive: true, force: true });
    }
    delete process.env.TRACE_MCP_PRUNE_MISSING_PROJECTS;
  });

  it('leaves an existing root alone', () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-missing-root-live-'));
    unsets.push(dir);
    expect(assessMissingRoot(dir)).toEqual({
      missing: false,
      protectedByUnmountedVolume: false,
      prunable: false,
    });
  });

  it('prunes a missing ordinary directory, including a multi-level missing path', () => {
    const base = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-missing-root-gone-'));
    unsets.push(base);
    const gone = path.join(base, 'container', 'nested', 'project');
    expect(assessMissingRoot(gone)).toMatchObject({
      missing: true,
      protectedByUnmountedVolume: false,
      prunable: true,
    });
  });

  it('preserves a missing root under an unmounted volume', () => {
    const fixture = unmountedVolumeFixture('policy');
    if (!fixture) return; // all candidate drives are mounted on this machine
    const { volumeRoot, projectRoot } = fixture;
    if (fs.existsSync(volumeRoot)) return; // a real volume by that name — skip
    expect(fs.existsSync(projectRoot)).toBe(false);
    expect(assessMissingRoot(projectRoot)).toEqual({
      missing: true,
      protectedByUnmountedVolume: true,
      prunable: false,
    });
  });

  it('honors the enabled switch', () => {
    const base = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-missing-root-off-'));
    unsets.push(base);
    const gone = path.join(base, 'gone');
    expect(assessMissingRoot(gone, false).prunable).toBe(false);
  });

  it('resolves prune_missing_projects from env with a default of true', () => {
    delete process.env.TRACE_MCP_PRUNE_MISSING_PROJECTS;
    expect(resolvePruneMissingProjects()).toBe(true);
    process.env.TRACE_MCP_PRUNE_MISSING_PROJECTS = '0';
    expect(resolvePruneMissingProjects()).toBe(false);
    process.env.TRACE_MCP_PRUNE_MISSING_PROJECTS = 'true';
    expect(resolvePruneMissingProjects()).toBe(true);
  });

  it('validates the config key as a boolean', () => {
    expect(validateConfigUpdate({ prune_missing_projects: true })).toEqual([]);
    expect(validateConfigUpdate({ prune_missing_projects: false })).toEqual([]);
    expect(validateConfigUpdate({ prune_missing_projects: 'yes' }).length).toBeGreaterThan(0);
  });
});
