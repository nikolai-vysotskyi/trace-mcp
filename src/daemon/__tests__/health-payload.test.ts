import { describe, expect, it } from 'vitest';
import { buildHealthPayload, withMissingRoots } from '../health-payload.js';

// Issue #237: the daemon binds /health BEFORE startup indexing, so it answers
// from the first millisecond — but while the initial reindex runs it must
// report status "starting" (not "ok") so clients treat it as alive-and-warming
// instead of dead-and-respawn. After startup completes it reports "ok".

describe('buildHealthPayload', () => {
  const base = {
    version: '1.2.3',
    dataDir: '/home/user/.trace',
    uptimeSeconds: 42,
    pid: 5555,
    projects: [
      { root: '/a', status: 'ready' },
      { root: '/b', status: 'indexing' },
      { root: '/c', status: 'ready' },
    ],
  };

  it('reports "starting" with startup_index phase while startup is incomplete', () => {
    const payload = buildHealthPayload({ ...base, startupComplete: false });
    expect(payload.status).toBe('starting');
    expect(payload.phase).toBe('startup_index');
    expect(payload.transport).toBe('http');
    expect(payload.pid).toBe(5555);
    expect(payload.version).toBe('1.2.3');
    expect(payload.dataDir).toBe('/home/user/.trace');
  });

  it('surfaces cheap per-project progress while starting', () => {
    const payload = buildHealthPayload({ ...base, startupComplete: false });
    expect(payload.progress).toEqual({ projectsReady: 2, projectsTotal: 3 });
  });

  it('reports "ok" with no phase/progress once startup completes', () => {
    const payload = buildHealthPayload({ ...base, startupComplete: true });
    expect(payload.status).toBe('ok');
    expect(payload.phase).toBeUndefined();
    expect(payload.progress).toBeUndefined();
  });

  it('carries the project list through in both states', () => {
    const starting = buildHealthPayload({ ...base, startupComplete: false });
    const ready = buildHealthPayload({ ...base, startupComplete: true });
    expect(starting.projects).toHaveLength(3);
    expect(ready.projects).toHaveLength(3);
  });
});

describe('withMissingRoots (TRA-1715)', () => {
  const projects = [
    { root: '/live', status: 'ready' },
    { root: '/gone', status: 'ready' },
    { root: '/also-gone', status: 'indexing' },
  ];

  it('marks vanished roots missing without touching live ones', () => {
    const out = withMissingRoots(projects, (root) => root === '/live');
    expect(out).toEqual([
      { root: '/live', status: 'ready' },
      { root: '/gone', status: 'missing' },
      { root: '/also-gone', status: 'missing' },
    ]);
  });

  it('leaves every status intact when all roots exist', () => {
    expect(withMissingRoots(projects, () => true)).toEqual(projects);
  });

  it('does not mutate the input list', () => {
    const input = [{ root: '/gone', status: 'ready' }];
    withMissingRoots(input, () => false);
    expect(input).toEqual([{ root: '/gone', status: 'ready' }]);
  });

  it('preserves the resident flag through the missing overlay (TRA-1996)', () => {
    const out = withMissingRoots(
      [
        { root: '/live', status: 'ready', resident: true },
        { root: '/evicted', status: 'unloaded', resident: false },
      ],
      () => true,
    );
    expect(out).toEqual([
      { root: '/live', status: 'ready', resident: true },
      { root: '/evicted', status: 'unloaded', resident: false },
    ]);
  });

  it('carries quarantine error detail through the missing overlay', () => {
    const out = withMissingRoots(
      [{ root: '/blocked', status: 'error', resident: false, error: 'too many files' }],
      () => true,
    );
    expect(out).toEqual([
      { root: '/blocked', status: 'error', resident: false, error: 'too many files' },
    ]);
  });
});
