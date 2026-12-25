// @vitest-environment jsdom
/**
 * Settings — the design invariants the TRA-295 rebuild has to keep, plus the
 * two data bugs the rebuild exposed.
 *
 * What was wrong on the running app: seven unlabelled groups, `Edit JSON` as
 * the single most prominent control, a 7px blue dot as the only "differs from
 * defaults" signal, Title Case section names, `PID 64806 · Port 3741 · 22s` as
 * the daemon card's headline, and an `lsp` section that existed in the schema
 * but rendered nowhere because it belonged to no group.
 */
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { t } from '../../i18n';
import type { DaemonUpdateCheck, UpdateCheck } from '../../update-check.js';
import { CONFIG_SCHEMA, countModifiedFields, type SectionDef } from '../configSchema';
import { Settings } from '../Settings';

/* This file's assertions are about the config/daemon screen, not update
   state — the fixtures below just satisfy the props App.tsx's single poller
   normally supplies. */
const update: UpdateCheck = {
  state: { available: false },
  pendingVersion: null,
  checking: false,
  updating: false,
  progress: null,
  check: () => {},
  apply: () => {},
  restart: () => {},
};
const daemonUpdate: DaemonUpdateCheck = {
  state: { available: false },
  checking: false,
  updating: false,
  check: () => {},
  apply: () => {},
};
function renderSettings() {
  return render(
    <Settings
      appearance="auto"
      onAppearanceChange={() => {}}
      update={update}
      daemonUpdate={daemonUpdate}
    />,
  );
}

const SETTINGS = {
  path: '/Users/x/.trace-mcp/.config.json',
  daemon: { port: 3741, host: '127.0.0.1', log_path: '/x/daemon.log', uptime: 74, pid: 64806 },
  settings: {
    logLevel: 'info',
    ai: { enabled: true, provider: 'ollama' },
    projects: {},
  },
};

vi.mock('../../hooks/useDaemon', () => ({
  useDaemon: () => ({
    settings: SETTINGS,
    loading: false,
    connected: true,
    restarting: false,
    restartDaemon: vi.fn(),
    updateSettings: vi.fn(),
  }),
}));

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it('gives every group a title', () => {
  renderSettings();
  for (const title of [
    'General',
    'Intelligence',
    'Quality and security',
    'Infrastructure',
    'Development',
    'Monitoring',
    'Advanced',
  ]) {
    expect(screen.getAllByText(title).length).toBeGreaterThan(0);
  }
});

/* `lsp` was in the schema and in no group, and groups are what the list
   renders — so a whole settings section was unreachable. */
it('renders every schema section, including LSP enrichment', () => {
  renderSettings();
  for (const section of CONFIG_SCHEMA) {
    // The schema carries catalogue keys since TRA-383; the rendered row is
    // still the English label, which is what this asserts.
    const literal = t(section.label).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    expect(screen.getByRole('button', { name: new RegExp(`^${literal}`) })).toBeTruthy();
  }
  expect(screen.getByRole('button', { name: /^LSP enrichment/ })).toBeTruthy();
});

/* An accent-filled button for a raw-config escape hatch was the loudest thing
   on the screen. It is a menu item now, and the list has no prominent control
   at all. */
it('keeps the raw-config escape hatch out of the toolbar', async () => {
  const { container } = renderSettings();
  expect(screen.queryByRole('button', { name: 'Edit JSON' })).toBeNull();
  expect(container.querySelectorAll('.v-prominent').length).toBe(0);

  fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
  const menu = await screen.findByRole('menu');
  expect(within(menu).getByRole('menuitem', { name: 'Edit config file…' })).toBeTruthy();
});

/* The dot had no legend anywhere in the app, so its colour was the whole
   message. The word is the message now. */
it('names the modified state instead of signalling it with colour alone', () => {
  const { container } = renderSettings();
  expect(screen.getAllByText('Modified').length).toBeGreaterThan(0);
  // No bare accent-filled dot spans left in the rows.
  const dots = [...container.querySelectorAll('span')].filter(
    (s) => (s.getAttribute('style') ?? '').includes('var(--accent)') && !s.textContent,
  );
  expect(dots).toHaveLength(0);
});

/* PID is diagnostic detail, not a headline. */
it('leads the daemon card with its state and hides the PID behind a copy action', async () => {
  renderSettings();
  expect(screen.getByText(/Running · port/)).toBeTruthy();
  expect(screen.queryByText(/PID/)).toBeNull();

  fireEvent.click(screen.getByRole('button', { name: 'More actions' }));
  const menu = await screen.findByRole('menu');
  expect(within(menu).getByRole('menuitem', { name: 'Copy daemon details' })).toBeTruthy();
});

it('titles the screen and its sections in sentence case', () => {
  renderSettings();
  expect(screen.getByRole('heading', { name: 'Settings', level: 2 })).toBeTruthy();
  for (const wrong of [
    'Quality Gates',
    'Ignore Rules',
    'Tool Exposure',
    'Per-project Overrides',
    'Cross-repo Topology',
    'AI / Embeddings',
  ]) {
    expect(screen.queryByText(wrong)).toBeNull();
  }
});

it('searches from the toolbar with the SearchField primitive', async () => {
  const { container } = renderSettings();
  const search = screen.getByRole('textbox', { name: 'Search settings' });
  expect(search.closest('.lx-search')).not.toBeNull();

  fireEvent.change(search, { target: { value: 'ollama' } });
  await waitFor(() =>
    expect(container.querySelectorAll('[class*="text-[13px]"]').length).toBeGreaterThan(0),
  );
  expect(screen.queryByRole('button', { name: /^File watcher/ })).toBeNull();
});

it('navigates into a section and back from the toolbar', async () => {
  renderSettings();
  fireEvent.click(screen.getByRole('button', { name: /^AI and embeddings/ }));
  expect(screen.getByRole('heading', { name: 'AI and embeddings', level: 2 })).toBeTruthy();

  fireEvent.click(screen.getByRole('button', { name: 'Back' }));
  expect(screen.getByRole('heading', { name: 'Settings', level: 2 })).toBeTruthy();
});

/* TRA-333: the model-list fetch outlived the component. Its `finally` ran
   `setLoading(false)` after the test's jsdom was torn down, React reached for
   `window`, and vitest failed the whole run on the unhandled error even though
   every test passed. */
it('aborts the in-flight model fetch when the settings tab unmounts', async () => {
  let signal: AbortSignal | undefined;
  const fetchMock = vi.fn((_url: unknown, init?: { signal?: AbortSignal }) => {
    signal = init?.signal;
    return new Promise<never>(() => {}); // never settles on its own
  });
  vi.stubGlobal('fetch', fetchMock);

  const { unmount } = renderSettings();
  fireEvent.click(screen.getByRole('button', { name: /^AI and embeddings/ }));
  await waitFor(() => expect(fetchMock).toHaveBeenCalled());

  unmount();
  expect(signal?.aborted).toBe(true);
});

/* GET /api/settings masks a stored ai.api_key with a placeholder. Sending that
   placeholder to a provider's /models endpoint always fails with 401, so the
   model picker must wait for a newly entered key instead of discovering with
   the redacted value. */
it('does not call provider discovery with the redacted placeholder key', async () => {
  const ai = SETTINGS.settings.ai as Record<string, unknown>;
  const previousProvider = ai.provider;
  ai.provider = 'openai';
  ai.api_key = '__TRACE_API_KEY_REDACTED__'; // nosemgrep: ajinabraham.njsscan.generic.hardcoded_secrets.node_api_key -- fixed redaction marker, not a credential.
  const fetchMock = vi.fn(() => Promise.resolve(new Response('{}')));
  vi.stubGlobal('fetch', fetchMock);
  try {
    renderSettings();
    fireEvent.click(screen.getByRole('button', { name: /^AI and embeddings/ }));
    expect(await screen.findByRole('heading', { name: 'AI and embeddings', level: 2 })).toBeTruthy();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(fetchMock).not.toHaveBeenCalled();
  } finally {
    ai.provider = previousProvider;
    delete ai.api_key;
  }
});

/* An absent key IS the default — the daemon applies the default when the key
   is missing. Counting it as "modified" marked almost every section, which was
   survivable while the signal was an unexplained dot and is not once the row
   says the word. */
it('does not count a never-set field as modified', () => {
  const section: SectionDef = {
    key: 'demo',
    label: 'Demo',
    fields: [
      { key: 'a', label: 'A', type: 'boolean', defaultValue: true },
      { key: 'b', label: 'B', type: 'number', defaultValue: 10 },
    ],
  };
  expect(countModifiedFields(section, {})).toBe(0);
  expect(countModifiedFields(section, { a: true, b: 10 })).toBe(0);
  expect(countModifiedFields(section, { b: 42 })).toBe(1);
});

/* Emoji are banned as UI icons, and this field was never read by anything. */
it('carries no emoji icon on any schema section', () => {
  for (const section of CONFIG_SCHEMA) {
    expect('icon' in section).toBe(false);
  }
});

/* Discoverability: a section row says what is inside it before it is opened,
   instead of leaving the reader to guess from a one-word label. */
it('shows a one-line explanation under each settings section row', () => {
  renderSettings();
  expect(screen.getAllByText('Auto-update and top-level settings').length).toBeGreaterThan(0);
  expect(screen.getAllByText('Local latency logging and the anonymous usage ping').length).toBeGreaterThan(0);
});

/* Telemetry was in the daemon's config schema but had no settings section at
   all, so the privacy switches could only be changed by editing JSON. */
it('opens an explanation of the backend-supported telemetry settings', async () => {
  renderSettings();
  fireEvent.click(screen.getByRole('button', { name: /^Telemetry and privacy/ }));
  expect(screen.getByRole('heading', { name: 'Telemetry and privacy', level: 2 })).toBeTruthy();
  expect(screen.getByText('Local latency logging')).toBeTruthy();
  expect(screen.getByText('Anonymous usage ping')).toBeTruthy();
  expect(screen.getByText('Latency rows to keep')).toBeTruthy();
  expect(
    screen.getByText('Save tool-call latency to a local SQLite file for analyze_perf. Off by default.'),
  ).toBeTruthy();
});

it('opens with a plain-language intro and names the local ONNX download', () => {
  renderSettings();
  expect(
    screen.getByText(/These settings control the local trace-mcp daemon/),
  ).toBeTruthy();
  fireEvent.click(screen.getByRole('button', { name: /^AI and embeddings/ }));
  expect(screen.getByText(/downloads a ~23 MB model on first use/)).toBeTruthy();
});

it('explains tool exposure fields that previously had only a label', async () => {
  renderSettings();
  fireEvent.click(screen.getByRole('button', { name: /^Tool exposure/ }));
  expect(screen.getByText('Client profile')).toBeTruthy();
  expect(screen.getByText('Agent behavior rules')).toBeTruthy();
  expect(screen.getByText('Default response format')).toBeTruthy();
  expect(screen.getByText('Default detail level')).toBeTruthy();
  expect(
    screen.getByText('json is standard; compact packs rows; auto uses compact when it saves at least 15%.'),
  ).toBeTruthy();
});

/* The landing list is a set of destinations, not a dense data table: readable
   15px titles, 13px wrapping descriptions, a roomier row, a status capsule
   aligned with the chevron, and clear separation between groups. */
it('gives the landing list roomy rows, readable text and aligned status', () => {
  renderSettings();
  const row = screen.getByRole('button', { name: /^AI and embeddings/ });
  expect(row.style.minHeight).toBe('60px');
  const title = within(row).getByText('AI and embeddings');
  expect(title.className).toContain('text-[15px]');
  const description = within(row).getByText(
    'AI provider for semantic search, summaries, and intent classification',
  );
  expect(description.className).toContain('text-[13px]');
  expect(description.className).not.toContain('truncate');
  expect(within(row).getByText('Modified')).toBeTruthy();

  const groupHeading = screen.getByRole('heading', { name: 'Intelligence', level: 3 });
  expect(groupHeading.className).toContain('text-[12px]');
  expect(groupHeading.parentElement?.className).toContain('gap-2');
  expect(groupHeading.parentElement?.parentElement?.className).toContain('gap-8');
});

/* An unset key is at its default. Showing "off" for a default-true flag (or
   "Not set" for a default preset) made untouched sections look disabled. */
it('shows the effective daemon default on untouched toggles and selects', async () => {
  renderSettings();
  fireEvent.click(screen.getByRole('button', { name: /^Tool exposure/ }));
  expect(screen.getByRole('switch', { name: 'Meta fields' }).getAttribute('aria-checked')).toBe('true');
  const preset = screen.getByRole('button', { name: 'Preset: minimal' });
  expect(preset.textContent).toContain('Default: minimal');

  fireEvent.click(screen.getByRole('button', { name: 'Back' }));
  fireEvent.click(screen.getByRole('button', { name: /^Patch verification/ }));
  expect(screen.getByRole('switch', { name: 'Enabled' }).getAttribute('aria-checked')).toBe('true');
  expect(screen.getByRole('spinbutton', { name: 'Max attempts' })).toBeTruthy();
});
