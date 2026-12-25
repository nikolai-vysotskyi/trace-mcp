/**
 * @vitest-environment jsdom
 *
 * TRA-293. These assert the things the rewrite exists to fix, so they fail if
 * the surface drifts back: the primary action is a capsule and not a full-bleed
 * bar, states are designed rather than a grey line, row actions exist without
 * hover, and the timestamp answers "is this stale?".
 */
import { render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ProjectOverview, coverageTone, formatIndexedAt, shortPath } from '../ProjectOverview';
import { setLocale } from '../../i18n';
import { relativeTime } from '../../i18n/format';

const ROOT = '/Users/someone/code/demo-app';

const daemon = {
  projects: [] as { root: string; status: string; progress?: { phase: string; percent: number } }[],
  loading: false,
  connected: true,
  restarting: false,
  restartDaemon: vi.fn(),
  reindexProject: vi.fn(),
  addProject: vi.fn(),
};

vi.mock('../../hooks/useDaemon', () => ({
  useDaemon: () => daemon,
}));

/** Route each overview endpoint to a canned payload; `null` = a failed fetch. */
function mockApi(routes: Record<string, unknown | null>) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      const key = Object.keys(routes).find((k) => String(url).includes(k));
      if (key === undefined || routes[key] === null) {
        return { ok: false, status: 503, json: async () => ({}) } as unknown as Response;
      }
      return { ok: true, status: 200, json: async () => routes[key] } as unknown as Response;
    }),
  );
}

const STATS = { files: 77, symbols: 337, edges: 280, lastIndexed: '2026-08-28T17:01:49.000Z' };
const COVERAGE = {
  coverage: { total_significant: 4, covered: 4, coverage_pct: 100 },
  gaps: [],
  unknown: [],
};
const NO_SMELLS = {
  files_scanned: 77,
  findings: [],
  summary: { todo_comment: 0, empty_function: 0, hardcoded_value: 0, debug_artifact: 0 },
  total: 0,
};
/* TRA-1675. The Workspace Security column is a count; this is the list behind
   it — the same shape GET /api/projects/security answers with. */
const NO_SECURITY = {
  files_scanned: 77,
  findings: [],
  summary: { critical: 0, high: 0, medium: 0, low: 0 },
  suppressed_low_confidence: 0,
};
const SECURITY_WITH_FINDINGS = {
  files_scanned: 77,
  findings: [
    {
      rule_id: 'CWE-89',
      rule_name: 'SQL Injection',
      severity: 'critical',
      file: 'src/search.ts',
      line: 3,
      column: 12,
      snippet: 'db.query(`SELECT * FROM products WHERE name LIKE `%${q}%``)',
      fix: 'Use parameterized queries.',
      confidence: 'high',
    },
    {
      rule_id: 'CWE-79',
      rule_name: 'XSS',
      severity: 'medium',
      file: 'src/view.ts',
      line: 12,
      column: 5,
      snippet: 'el.innerHTML = body',
      fix: 'Escape HTML before inserting.',
      confidence: 'high',
    },
  ],
  summary: { critical: 1, high: 0, medium: 1, low: 0 },
  suppressed_low_confidence: 0,
};

beforeEach(() => {
  /* The pane keeps its last stats in localStorage (TRA-934), and jsdom shares
     one store across every test in this file — so a test that fetches stats
     successfully would otherwise hand its numbers to the next one. */
  localStorage.clear();
  daemon.projects = [{ root: ROOT, status: 'ready' }];
  daemon.loading = false;
  daemon.connected = true;
  daemon.restarting = false;
  daemon.restartDaemon.mockClear();
  daemon.reindexProject.mockClear();
  daemon.addProject.mockClear();
});

afterEach(() => vi.unstubAllGlobals());

describe('formatting helpers', () => {
  it('renders a path relative to the home directory', () => {
    expect(shortPath('/Users/someone/code/demo-app')).toBe('~/code/demo-app');
    expect(shortPath('/opt/src/thing')).toBe('/opt/src/thing');
  });

  /* The surface's own hand-rolled helper is gone; the shared Intl one produces
     the same English and the same singular/plural split, which is what this
     asserted all along. Its only behaviour change is the sub-minute case: Intl
     says "30 seconds ago" where the old helper rounded to "just now". */
  it('describes recency in words, singular and plural', () => {
    const now = Date.UTC(2026, 7, 28, 12, 0, 0);
    expect(relativeTime(now - 30_000, now)).toBe('30 seconds ago');
    expect(relativeTime(now - 60_000, now)).toBe('1 minute ago');
    expect(relativeTime(now - 7_200_000, now)).toBe('2 hours ago');
    expect(relativeTime(now - 172_800_000, now)).toBe('2 days ago');
  });

  it('pairs the relative form with an absolute one', () => {
    const iso = '2026-08-28T10:00:00.000Z';
    const out = formatIndexedAt(iso, new Date(iso).getTime() + 7_200_000);
    expect(out.startsWith('2 hours ago · ')).toBe(true);
    /* The absolute half must not be a bare locale dump like "8/28/2026". */
    expect(out).not.toMatch(/\d+\/\d+\/\d{4}/);
  });

  it('does not crash on an unparseable timestamp', () => {
    expect(formatIndexedAt('not-a-date')).toBe('Unknown');
  });

  it('grades coverage on the same thresholds the meter is painted with', () => {
    expect(coverageTone(100)).toBe('green');
    expect(coverageTone(85)).toBe('orange');
    expect(coverageTone(40)).toBe('red');
  });
});

describe('ProjectOverview surface', () => {
  it('offers reindex as a capsule button, not a full-bleed accent bar', async () => {
    mockApi({ '/stats': STATS, '/coverage': COVERAGE, '/subprojects': {}, '/smells': NO_SMELLS, '/security': NO_SECURITY });
    const { container } = render(<ProjectOverview root={ROOT} />);

    const button = await screen.findByRole('button', { name: 'Reindex' });
    /* The old bar was `w-full` with an 8px radius and a 1640px span. */
    expect(button.className).toContain('lx-btn');
    expect(button.className).toContain('v-prominent');
    expect(button.className).not.toContain('w-full');

    /* And it is the ONLY prominent control on the surface — one per region. */
    expect(container.querySelectorAll('.lx-btn.v-prominent')).toHaveLength(1);
  });

  it('shows the indexing phase as a progress bar with an accessible value', async () => {
    daemon.projects = [{ root: ROOT, status: 'indexing', progress: { phase: 'Resolving edges', percent: 42 } }];
    mockApi({ '/stats': STATS, '/coverage': COVERAGE, '/subprojects': {}, '/smells': NO_SMELLS, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    const bar = await screen.findByRole('progressbar', { name: 'Indexing progress' });
    expect(bar.getAttribute('aria-valuenow')).toBe('42');
    expect(await screen.findByText('Resolving edges')).toBeTruthy();
    /* The button reports the state rather than inviting a second reindex — and
       carries `is-status`, without which :disabled dims the only progress text
       on the toolbar to 2.3:1. */
    const action = screen.getByRole('button', { name: 'Indexing…' });
    expect(action).toHaveProperty('disabled', true);
    expect(action.className).toContain('is-status');
  });

  it('gives the empty services list real anatomy, not one grey line', async () => {
    mockApi({
      '/stats': STATS,
      '/coverage': COVERAGE,
      '/subprojects': { repos: [], services: [] },
      '/smells': NO_SMELLS,
      '/security': NO_SECURITY,
    });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('No services detected')).toBeTruthy();
    expect(
      screen.getByText(/Services are found when the project is indexed/),
    ).toBeTruthy();
    expect(screen.getByRole('button', { name: /Add service/ })).toBeTruthy();
  });

  it('names the finding category in words instead of leaking the API enum', async () => {
    mockApi({
      '/stats': STATS,
      '/coverage': COVERAGE,
      '/subprojects': { repos: [], services: [] },
      '/smells': NO_SMELLS,
      '/security': NO_SECURITY,
    });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('No debug artifacts')).toBeTruthy();
    expect(screen.queryByText(/debug_artifact/)).toBeNull();
  });

  /* TRA-1675. The Workspace Security column is a bare count — this is the
     list behind it: severity badge, rule name and id, file:line and snippet. */
  it('starts the project window with a one-line summary of the index', async () => {
    mockApi({
      '/stats': STATS,
      '/coverage': COVERAGE,
      '/subprojects': {},
      '/smells': NO_SMELLS,
      '/security': SECURITY_WITH_FINDINGS,
    });
    render(<ProjectOverview root={ROOT} />);

    expect(
      await screen.findByText('Ready · Files 77 · Symbols 337 · Findings 2'),
    ).toBeTruthy();
  });

  it('does not tell an indexing project to index itself', async () => {
    daemon.projects = [{ root: ROOT, status: 'indexing' }];
    mockApi({
      '/stats': { files: 0, symbols: 0, edges: 0, lastIndexed: null },
      '/coverage': COVERAGE,
      '/subprojects': {},
      '/smells': NO_SMELLS,
      '/security': NO_SECURITY,
    });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText(/^Indexing · Files 0 · Symbols 0/)).toBeTruthy();
    expect(screen.queryByText(/Not indexed yet — index this project/)).toBeNull();
  });

  it('lists security findings with severity, rule and location', async () => {
    mockApi({
      '/stats': STATS,
      '/coverage': COVERAGE,
      '/subprojects': { repos: [], services: [] },
      '/smells': NO_SMELLS,
      '/security': SECURITY_WITH_FINDINGS,
    });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('Security')).toBeTruthy();
    expect(screen.getByText(/SQL Injection/)).toBeTruthy();
    expect(screen.getByText(/CWE-89/)).toBeTruthy();
    expect(screen.getByText(/src\/search\.ts:3/)).toBeTruthy();
    expect(screen.getByText('2 findings')).toBeTruthy();
  });

  it('filters the security list by severity without re-fetching', async () => {
    const fetchMock = vi.fn(async (url: string) => {
      if (String(url).includes('/security')) {
        return { ok: true, status: 200, json: async () => SECURITY_WITH_FINDINGS } as unknown as Response;
      }
      if (String(url).includes('/stats')) {
        return { ok: true, status: 200, json: async () => STATS } as unknown as Response;
      }
      if (String(url).includes('/coverage')) {
        return { ok: true, status: 200, json: async () => COVERAGE } as unknown as Response;
      }
      if (String(url).includes('/subprojects')) {
        return {
          ok: true,
          status: 200,
          json: async () => ({ repos: [], services: [] }),
        } as unknown as Response;
      }
      return { ok: true, status: 200, json: async () => NO_SMELLS } as unknown as Response;
    });
    vi.stubGlobal('fetch', fetchMock);
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText(/SQL Injection/)).toBeTruthy();
    expect(screen.getByText(/XSS/)).toBeTruthy();
    const securityCalls = () =>
      fetchMock.mock.calls.filter((c) => String(c[0]).includes('/security')).length;

    screen.getByRole('button', { name: 'critical' }).click();
    await waitFor(() => expect(screen.queryByText(/XSS/)).toBeNull());
    expect(screen.getByText(/SQL Injection/)).toBeTruthy();
    /* The picker slices the one daemon answer client-side. */
    expect(securityCalls()).toBe(1);
  });

  it('states an empty security scan as designed, not as a grey line', async () => {
    mockApi({
      '/stats': STATS,
      '/coverage': COVERAGE,
      '/subprojects': { repos: [], services: [] },
      '/smells': NO_SMELLS,
      '/security': NO_SECURITY,
    });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('No security findings')).toBeTruthy();
    expect(screen.getByText(/Nothing flagged across/)).toBeTruthy();
  });

  it('exposes every service action without a hover', async () => {
    mockApi({
      '/stats': STATS,
      '/coverage': COVERAGE,
      '/subprojects': {
        repos: [],
        services: [
          {
            id: 1,
            name: 'demo-api',
            repoRoot: '/Users/someone/code/demo-app',
            serviceType: null,
            projectGroup: null,
            endpointCount: 13,
          },
        ],
      },
      '/smells': NO_SMELLS,
      '/security': NO_SECURITY,
    });
    render(<ProjectOverview root={ROOT} />);

    /* Previously three buttons that only existed at opacity 0 until hover. */
    const actions = await screen.findByRole('button', { name: 'Actions for demo-api' });
    expect(actions.getAttribute('title')).toBe('Actions for demo-api');
    /* A single unnamed group is not a group worth labelling. */
    expect(screen.queryByText('Ungrouped')).toBeNull();
    expect(screen.queryByText('No group')).toBeNull();
  });

  it('does not call an unanswered daemon "not indexed"', async () => {
    /* Reproduces what the running app showed: "Status: Not indexed" and
       "Index project" sitting directly above "Files indexed 78". */
    daemon.projects = [];
    daemon.loading = true;
    mockApi({ '/stats': STATS, '/coverage': COVERAGE, '/subprojects': {}, '/smells': NO_SMELLS, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('Checking…')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Index project' })).toBeNull();
    expect(screen.queryByText('Not indexed')).toBeNull();
  });

  it('opens on the last known numbers while the daemon is unanswered', async () => {
    /* TRA-934. Measured on this machine, every renderer read of the daemon
       blocked for 7.80 s at once while it indexed. Without a snapshot this pane
       spent all of it on five grey bars for counts that were on disk. With one
       it opens on the counts and says they are the last indexed ones. */
    localStorage.setItem(`trace-mcp.overview.stats:${ROOT}`, JSON.stringify(STATS));
    // Every endpoint hangs — the wedge, not a refusal.
    vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})));

    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('337')).toBeTruthy();
    expect(screen.getByText('These are the last indexed numbers.')).toBeTruthy();
  });

  /* TRA-1664: a root with more files than security.max_files used to read as a
     whole index — status ready, counts, no warning — while search silently
     missed everything past the cap. The daemon stamps the walk into stats, and
     the card must read partial. */
  it('warns when the index was cut at security.max_files instead of reading whole', async () => {
    mockApi({
      '/stats': { ...STATS, truncated: { found: 14149, limit: 10000 } },
      '/coverage': COVERAGE,
      '/subprojects': { repos: [], services: [] },
      '/smells': NO_SMELLS,
    });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText(/Partial index/)).toBeTruthy();
    expect(screen.getByText(/14[,. ]?149/)).toBeTruthy();
  });

  it('shows no truncation warning when the walk fit under the cap', async () => {
    mockApi({
      '/stats': STATS,
      '/coverage': COVERAGE,
      '/subprojects': { repos: [], services: [] },
      '/smells': NO_SMELLS,
    });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('337')).toBeTruthy();
    expect(screen.queryByText(/Partial index/)).toBeNull();
  });

  /* The stale line used to borrow the Workspace's `busyStale`, whose lead half
     asserts the daemon is busy — a claim `!statsFresh` does not establish. It
     printed directly above the Status row that names the real condition, so the
     card gave two answers about one daemon: on the running app, "The daemon is
     busy." over "Daemon unreachable", and over "Not tracked" a moment later.
     One condition, one sentence (DESIGN.md §5) — the cause is the Status row's
     to state, and this line's job is to describe the numbers. */
  it('never gives the Index card two verdicts about one daemon', async () => {
    localStorage.setItem(`trace-mcp.overview.stats:${ROOT}`, JSON.stringify(STATS));
    // The daemon answers, and its list has forgotten this project: the Status
    // row reads "Not tracked" while the numbers on screen are the snapshot's.
    daemon.projects = [];
    daemon.loading = false;
    daemon.connected = true;
    vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})));

    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('Not tracked')).toBeTruthy();
    expect(screen.getByText('These are the last indexed numbers.')).toBeTruthy();
    expect(screen.queryByText(/The daemon is busy/)).toBeNull();
  });

  it('does not call a project the daemon forgot "not indexed"', async () => {
    /* Seen on the shipped build: the daemon's registry reset, so the project
       was absent from its list while the on-disk index still reported 2,196
       files. "Status: Not indexed" sat one row above "Files indexed 2,196". */
    daemon.projects = [];
    daemon.loading = false;
    daemon.connected = true;
    mockApi({ '/stats': STATS, '/coverage': COVERAGE, '/subprojects': {}, '/smells': NO_SMELLS, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('Not tracked')).toBeTruthy();
    expect(screen.queryByText('Not indexed')).toBeNull();
    expect(screen.getByRole('button', { name: 'Re-add project' })).toBeTruthy();
  });

  /* TRA-469. Every section here reads the daemon, so a daemon that never
     answered used to fail all five at once: the toolbar chip, Guard's own line
     and four section errors, six statements about one dead process. Four of
     them said "the daemon may still be indexing" — the *wait* state — and
     offered a Retry against a socket that was refusing. One condition gets one
     sentence (DESIGN.md §5), and this one is a button, not a wait. */
  it('says an unreachable daemon once, with the process to start', async () => {
    daemon.projects = [];
    daemon.loading = false;
    daemon.connected = false;
    mockApi({ '/stats': null, '/coverage': null, '/subprojects': null, '/smells': null, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText("The daemon isn't running")).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Start daemon' })).toBeTruthy();

    // Not the five broken cards, and not a second copy of the diagnosis.
    expect(screen.queryByText(/may still be indexing/)).toBeNull();
    expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Daemon unreachable' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Index project' })).toBeNull();
  });

  /* The pane is for a daemon that never answered, NOT for the first moments of
     a mount — `connected` is false there too, and a naive test would flash it
     on every project open. */
  it('does not show the daemon-down pane while the daemon is still answering', async () => {
    daemon.projects = [];
    daemon.loading = true;
    daemon.connected = false;
    mockApi({ '/stats': STATS, '/coverage': COVERAGE, '/subprojects': {}, '/smells': NO_SMELLS, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByRole('button', { name: 'Checking…' })).toBeTruthy();
    expect(screen.queryByText("The daemon isn't running")).toBeNull();
  });

  /* TRA-489. `deriveDaemonState` returns three values and the pane above only
     tested one of them. 'stale' — a feed that dropped after the daemon had
     already named some projects — left all five sections rendering, and with
     nothing behind them all five failed: the six-statement pane, back in full.
     Workspace can afford 'stale' because it has cached KPI numbers to keep on
     screen; this surface caches nothing, so 'stale' here IS down. */
  it('says a stale daemon once too, not five times', async () => {
    daemon.projects = [{ root: ROOT, status: 'ready' }];
    daemon.loading = false;
    daemon.connected = false;
    mockApi({ '/stats': null, '/coverage': null, '/subprojects': null, '/smells': null, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText("The daemon isn't running")).toBeTruthy();
    expect(screen.queryByText(/may still be indexing/)).toBeNull();
    expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull();

    /* And the toolbar dot does not keep the last snapshot's green over a pane
       that says the daemon is gone — measured on the render, where 'stale'
       still had `status: 'ready'` cached and showed one. */
    expect(document.querySelector('.ws-statusdot.t-green')).toBeNull();
    expect(document.querySelector('.ws-statusdot.t-neutral')).toBeTruthy();
  });

  /* The other uncovered branch, and the one that made the bug intermittent:
     `loading` reduces to 'ok', so the sections render — and four local fetches
     against a refused socket lose to no one. They finished failing before the
     daemon conceded, painting the same four errors under a toolbar that said
     "Checking…". Until the daemon has answered there is nothing to fetch. */
  it('does not paint section failures before the daemon has answered', async () => {
    daemon.projects = [];
    daemon.loading = true;
    daemon.connected = false;
    mockApi({ '/stats': null, '/coverage': null, '/subprojects': null, '/smells': null, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByRole('button', { name: 'Checking…' })).toBeTruthy();
    await waitFor(() => expect(screen.queryByText(/may still be indexing/)).toBeNull());
    expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull();
    expect(screen.queryByText("The daemon isn't running")).toBeNull();
  });

  it('keeps the chrome and offers a retry when a section fails', async () => {
    mockApi({ '/stats': null, '/coverage': COVERAGE, '/subprojects': {}, '/smells': NO_SMELLS, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    await waitFor(() => expect(screen.getByText(/Couldn't load the index summary/)).toBeTruthy());
    /* The toolbar does not disappear when one section fails. */
    expect(screen.getByRole('button', { name: 'Reindex' })).toBeTruthy();
    expect(screen.getAllByRole('button', { name: 'Retry' }).length).toBeGreaterThan(0);
    /* And it does not name a cause it cannot know (TRA-662). */
    expect(screen.queryByText(/still be indexing/)).toBeNull();
  });

  /* TRA-662. The daemon is UP here — the pane above never fires — and two
     sections fail anyway. Before this they each stated it separately, which
     put the same sentence on screen twice, over a project last indexed five
     days ago and a daemon with nothing running. */
  it('states a multi-section failure once, with one retry', async () => {
    mockApi({ '/stats': null, '/coverage': COVERAGE, '/subprojects': {}, '/smells': null, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    await waitFor(() =>
      expect(
        screen.getByText("Couldn't load the index summary and the quality scan."),
      ).toBeTruthy(),
    );
    expect(screen.getAllByRole('button', { name: 'Retry' })).toHaveLength(1);
    /* The collapsed sections leave no empty heading behind — a title over a
       card that only repeats the banner is not information. */
    expect(screen.queryByText('Index')).toBeNull();
    expect(screen.queryByText('Quality')).toBeNull();
    /* The sections that answered are untouched. */
    expect(screen.getByText('Coverage')).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Reindex' })).toBeTruthy();
  });

  /* TRA-1643. The daemon answers 404 `not_registered` for a root it never saw
     — a deterministic answer, not a transient failure. The surface shows the
     not-registered empty state with the button that fixes it, not the
     "Couldn't load" banner whose Retry re-asks the same question. Coverage
     and Services answer locally without registration, so without the takeover
     the page renders half-alive under the banner. */
  it('shows the not-registered empty state instead of a load error for an unknown project', async () => {
    daemon.projects = [];
    daemon.loading = false;
    daemon.connected = true;
    const notRegistered = {
      ok: false,
      status: 404,
      json: async () => ({
        error: '"demo-app" isn\'t registered with this daemon. Add it from the app\'s project list.',
        reason: 'not_registered',
      }),
    } as unknown as Response;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string) => {
        if (String(url).includes('/coverage')) {
          return { ok: true, status: 200, json: async () => COVERAGE } as unknown as Response;
        }
        if (String(url).includes('/subprojects')) {
          return {
            ok: true,
            status: 200,
            json: async () => ({ repos: [], services: [] }),
          } as unknown as Response;
        }
        return notRegistered;
      }),
    );
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByText('Not registered with this daemon')).toBeTruthy();
    expect(
      screen.getByText(/isn't in this daemon's project list yet/),
    ).toBeTruthy();
    /* No load-failure banner, no Retry that could never succeed — the fix is
       the Add button (one in the toolbar, one in the empty state). */
    expect(screen.queryByText(/Couldn't load/)).toBeNull();
    expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull();
    expect(screen.getAllByRole('button', { name: 'Index project' })).toHaveLength(2);
    /* And the locally-answered sections stay hidden rather than rendering
       half-alive under the banner. */
    expect(screen.queryByText('Coverage')).toBeNull();
    expect(screen.queryByText('No services detected')).toBeNull();
  });

  it('keeps the transient banner for failures that are not "not registered"', async () => {
    daemon.projects = [{ root: ROOT, status: 'ready' }];
    daemon.loading = false;
    daemon.connected = true;
    vi.stubGlobal(
      'fetch',
      vi.fn(async (url: string) => {
        if (String(url).includes('/stats')) {
          return {
            ok: false,
            status: 500,
            json: async () => ({ error: 'boom' }),
          } as unknown as Response;
        }
        if (String(url).includes('/coverage')) {
          return { ok: true, status: 200, json: async () => COVERAGE } as unknown as Response;
        }
        if (String(url).includes('/subprojects')) {
          return {
            ok: true,
            status: 200,
            json: async () => ({ repos: [], services: [] }),
          } as unknown as Response;
        }
        return { ok: true, status: 200, json: async () => NO_SMELLS } as unknown as Response;
      }),
    );
    render(<ProjectOverview root={ROOT} />);

    await waitFor(() => expect(screen.getByText(/Couldn't load the index summary/)).toBeTruthy());
    expect(screen.queryByText('Not registered with this daemon')).toBeNull();
  });
});

/* TRA-384. A key that is in the catalogue but not wired into the component
   still renders — it renders the key. Nothing above catches that, because the
   English catalogue and the English literal it replaced read identically. This
   is the check that does: one surface, rendered in the other language.
   (The Russian here is the shipped translation being asserted, not authored
   content — see catalog/ru/overview.ts.) */
describe('the surface reads from the catalogue, not from literals', () => {
  afterEach(() => setLocale('en'));

  it('renders in Russian when Russian is the active language', async () => {
    setLocale('ru');
    mockApi({ '/stats': STATS, '/coverage': COVERAGE, '/subprojects': {}, '/smells': NO_SMELLS, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    expect(await screen.findByRole('button', { name: 'Переиндексировать' })).toBeTruthy();
    expect(screen.getByText('Индекс')).toBeTruthy();
    expect(screen.getByText('Файлов проиндексировано')).toBeTruthy();
    expect(screen.queryByText('Reindex')).toBeNull();
  });

  /* A list of nouns dropped into a sentence written for one noun is not a
     sentence. `Intl.ListFormat` joins the nouns and cannot touch the verb
     around them: Spanish needs `pudieron`, not `pudo`. German's old wording
     `{{what}} konnte nicht geladen werden` could not be pluralised into a
     correct sentence at all — the interpolation was sentence-initial, so it
     also opened every German error with a lowercase article — and now reads
     off a colon, where number and case stop mattering. */
  it.each([
    ['de', 'Fehler beim Laden: die Index-Übersicht und der Qualitätsscan.'],
    ['es', 'No se pudieron cargar el resumen del índice y el escaneo de calidad.'],
  ])('agrees with a plural subject in %s', async (locale, sentence) => {
    setLocale(locale);
    mockApi({ '/stats': null, '/coverage': COVERAGE, '/subprojects': {}, '/smells': null, '/security': NO_SECURITY });
    render(<ProjectOverview root={ROOT} />);

    await waitFor(() => expect(screen.getByText(sentence)).toBeTruthy());
  });
});
