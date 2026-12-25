// @vitest-environment jsdom
/**
 * Settings → Updates — what each row SHOWS, as opposed to what it computes
 * (TRA-686 design pass).
 *
 * Measured on the rendered rows before this pass: a check in flight was
 * signalled only by the refresh glyph dimming to opacity .4 over
 * --label-secondary — 22% label on --surface, ~1.6:1, invisible in both
 * appearances — while the status line went on saying "Up to date". And an
 * npm failure printed its whole multi-line stderr into an 11px red line.
 */
import { render, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import type { DaemonUpdateCheck, UpdateCheck } from '../../update-check.js';
import { Settings } from '../Settings';

const update = (over: Partial<UpdateCheck> = {}): UpdateCheck => ({
  state: { available: false, current: '3.10.0', lastChecked: Date.now() },
  pendingVersion: null,
  checking: false,
  updating: false,
  progress: null,
  check: () => {},
  apply: () => {},
  restart: () => {},
  ...over,
});

const daemonUpdate = (over: Partial<DaemonUpdateCheck> = {}): DaemonUpdateCheck => ({
  state: { available: false, current: '3.13.0', lastChecked: Date.now() },
  checking: false,
  updating: false,
  check: () => {},
  apply: () => {},
  ...over,
});

vi.mock('../../hooks/useDaemon', () => ({
  useDaemon: () => ({
    settings: {
      path: '/Users/x/.trace-mcp/.config.json',
      daemon: { port: 3741, host: '127.0.0.1', log_path: '/x/daemon.log', uptime: 74, pid: 64806 },
      settings: { logLevel: 'info', projects: {} },
    },
    loading: false,
    connected: true,
    restarting: false,
    restartDaemon: vi.fn(),
    updateSettings: vi.fn(),
  }),
}));

function renderSettings(props: Partial<Parameters<typeof Settings>[0]> = {}) {
  return render(
    <Settings
      appearance="auto"
      onAppearanceChange={() => {}}
      update={update()}
      daemonUpdate={daemonUpdate()}
      {...props}
    />,
  );
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it('says a check is running, per row, instead of only dimming the glyph', () => {
  renderSettings({ update: update({ checking: true }) });
  expect(screen.getAllByText('Checking…')).toHaveLength(1);
});

it('shows the first line of a failure and keeps the rest in the tooltip', () => {
  const error =
    'npm error code EACCES\nnpm error syscall mkdir\nnpm error path /usr/local/lib/node_modules';
  renderSettings({
    daemonUpdate: daemonUpdate({
      state: { available: true, current: '3.10.0', latest: '3.13.0', error },
    }),
  });
  const line = screen.getByText('npm error code EACCES');
  expect(line.textContent).not.toContain('syscall');
  expect(line.getAttribute('title')).toBe(error);
});

/* A download runs for a minute with nothing on the row but a disabled
   button — the percentage the hook already carries says it is moving. */
it('reports download progress on the app row', () => {
  renderSettings({
    update: update({
      state: { available: true, current: '3.10.0', latest: '3.13.0' },
      updating: true,
      progress: 42,
    }),
  });
  expect(screen.getByText('v3.13.0 available · 42%')).toBeTruthy();
});

/* The whole point of the split: one row failing must not take the other's
   state with it. */
it('keeps the daemon row readable when the app check has failed', () => {
  renderSettings({
    update: update({ state: { available: false, current: '3.10.0', error: 'network unreachable' } }),
    daemonUpdate: daemonUpdate({
      state: { available: true, current: '3.10.0', latest: '3.13.0' },
    }),
  });
  expect(screen.getByText('network unreachable')).toBeTruthy();
  expect(screen.getByText('v3.13.0 available')).toBeTruthy();
});

/* Missing app-update.yml: the app row says "Up to date" with a muted note and
   never prints the raw ENOENT; the daemon row is completely unaffected. */
it('shows the channel-not-configured note without an error or affecting the daemon row', () => {
  renderSettings({
    update: update({
      state: {
        available: false,
        current: '4.0.0-rc.10',
        lastChecked: Date.now(),
        updateChannelUnavailable: true,
      },
    }),
    daemonUpdate: daemonUpdate({
      state: { available: false, current: '3.13.0', lastChecked: Date.now() },
    }),
  });
  expect(screen.getAllByText(/Up to date/)).toHaveLength(2);
  expect(screen.getByText('Update channel not configured')).toBeTruthy();
  expect(screen.getByText(/Daemon · v3.13.0/)).toBeTruthy();
  expect(document.body.textContent).not.toContain('ENOENT');
  expect(document.body.textContent).not.toContain('app-update.yml');
});

it('normalizes a raw app-update.yml ENOENT in the app row instead of showing it', () => {
  renderSettings({
    update: update({
      state: {
        available: false,
        current: '4.0.0-rc.10',
        lastChecked: Date.now(),
        error:
          "ENOENT: no such file or directory, open '/Users/nikolai/Applications/trace-mcp.app/Contents/Resources/app-update.yml'",
      },
    }),
  });
  expect(screen.getByText('Update channel not configured')).toBeTruthy();
  expect(document.body.textContent).not.toContain('ENOENT');
});

/* Both rows fall back to the same `npm install -g` when there is no
   electron-updater channel. Main serializes the install itself, but a
   button left clickable would still queue a click silently instead of
   visibly waiting — so an install in flight on either row has to disable
   both (TRA-686 follow-up). */
it('disables the daemon Update button while the app row is installing, and vice versa', () => {
  renderSettings({
    update: update({
      state: { available: true, current: '3.10.0', latest: '3.13.0' },
      updating: true,
    }),
    daemonUpdate: daemonUpdate({
      state: { available: true, current: '3.10.0', latest: '3.13.0' },
    }),
  });
  const updatingButtons = screen.getAllByRole('button', { name: 'Updating…' });
  expect(updatingButtons).toHaveLength(2);
  for (const button of updatingButtons) {
    expect((button as HTMLButtonElement).disabled).toBe(true);
  }
});
