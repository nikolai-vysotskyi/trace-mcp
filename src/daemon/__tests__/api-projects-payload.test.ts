import { describe, expect, it } from 'vitest';
import { buildApiProjectsList } from '../api-projects-payload.js';

// TRA-1996: GET /api/projects reports index-readiness (last-known `ready`
// for idle-unloaded roots, TRA-1052), while GET /health reports residency
// (`unloaded` for the same root). Both surfaces carry `resident` so callers
// correlate via that flag instead of comparing `status`.

describe('buildApiProjectsList', () => {
  it('marks resident projects with their live status', () => {
    const out = buildApiProjectsList([{ root: '/a', status: 'ready' }], [{ root: '/a' }]);
    expect(out).toEqual([{ root: '/a', status: 'ready', error: undefined, resident: true }]);
  });

  it('reports idle-unloaded roots as last-known ready with resident:false', () => {
    const out = buildApiProjectsList([], [{ root: '/evicted' }]);
    expect(out).toEqual([{ root: '/evicted', status: 'ready', resident: false }]);
  });

  it('keeps unregistered-but-resident subprojects visible', () => {
    const out = buildApiProjectsList([{ root: '/ephemeral', status: 'indexing' }], []);
    expect(out).toEqual([
      { root: '/ephemeral', status: 'indexing', error: undefined, resident: true },
    ]);
  });

  it('reports blocked registered roots as error with resident:false', () => {
    const out = buildApiProjectsList(
      [],
      [{ root: '/quarantined' }, { root: '/healthy' }],
      (root) => (root === '/quarantined' ? 'file count exceeds limit' : undefined),
    );
    expect(out).toEqual([
      { root: '/quarantined', status: 'error', error: 'file count exceeds limit', resident: false },
      { root: '/healthy', status: 'ready', resident: false },
    ]);
  });

  it('treats a resident root with a quarantine block reason as non-resident error', () => {
    const out = buildApiProjectsList(
      [
        { root: '/quarantined', status: 'error', error: 'Project quarantined: too many files' },
        { root: '/live', status: 'ready' },
      ],
      [{ root: '/quarantined' }, { root: '/live' }],
      (root) => (root === '/quarantined' ? 'too many files' : undefined),
    );
    expect(out).toEqual([
      {
        root: '/quarantined',
        status: 'error',
        error: 'Project quarantined: too many files',
        resident: false,
      },
      { root: '/live', status: 'ready', error: undefined, resident: true },
    ]);
  });

  it('mixes resident, unloaded, and ephemeral roots', () => {
    const out = buildApiProjectsList(
      [
        { root: '/live', status: 'ready' },
        { root: '/ephemeral', status: 'error', error: 'boom' },
      ],
      [{ root: '/live' }, { root: '/evicted' }],
    );
    expect(out).toEqual([
      { root: '/live', status: 'ready', error: undefined, resident: true },
      { root: '/evicted', status: 'ready', resident: false },
      { root: '/ephemeral', status: 'error', error: 'boom', resident: true },
    ]);
  });
});
