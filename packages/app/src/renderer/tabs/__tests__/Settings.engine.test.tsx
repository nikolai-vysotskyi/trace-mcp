// @vitest-environment jsdom
/**
 * Settings → Engine: the desktop control for the Rust/Node engine choice.
 * Status, source and binary usability come from the main process; choosing a
 * different engine writes launcher.env and then restarts the daemon through
 * the existing restartDaemon IPC.
 */
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { EngineSetResult, EngineStatus } from '../../../shared/engine-types.js';
import type { DaemonUpdateCheck, UpdateCheck } from '../../update-check.js';
import { setLocale } from '../../i18n';
import { Settings } from '../Settings';

vi.mock('../../hooks/useDaemon', () => ({
  useDaemon: () => ({
    settings: {
      path: '/Users/x/.trace/.config.json',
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

const update: UpdateCheck = {
  state: { available: false, current: '3.10.0', lastChecked: Date.now() },
  pendingVersion: null,
  checking: false,
  updating: false,
  progress: null,
  check: () => {},
  apply: () => {},
  restart: () => {},
};

const daemonUpdate: DaemonUpdateCheck = {
  state: { available: false, current: '3.13.0', lastChecked: Date.now() },
  checking: false,
  updating: false,
  check: () => {},
  apply: () => {},
};

function status(over: Partial<EngineStatus> = {}): EngineStatus {
  return {
    configured: 'rust',
    effective: 'rust',
    source: 'launcher.env',
    fallback: false,
    envOverride: null,
    persisted: 'rust',
    defaultEngine: 'rust',
    rustBinary: { path: '/app/Resources/server/bin/trace-mcp', exists: true, usable: true, source: 'payload' },
    launcherEnvPath: '/Users/x/.trace/launcher.env',
    launcherEnvExists: true,
    ...over,
  };
}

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

function installApi(engine: {
  getEngineStatus: ReturnType<typeof vi.fn>;
  setEngine?: ReturnType<typeof vi.fn>;
  restartDaemon?: ReturnType<typeof vi.fn>;
}) {
  (window as unknown as { electronAPI: unknown }).electronAPI = {
    getEngineStatus: engine.getEngineStatus,
    setEngine: engine.setEngine ?? vi.fn(async () => ({ ok: true })),
    restartDaemon: engine.restartDaemon ?? vi.fn(async () => ({ ok: true })),
  };
  return (window as unknown as { electronAPI: { setEngine: ReturnType<typeof vi.fn>; restartDaemon: ReturnType<typeof vi.fn> } })
    .electronAPI;
}

beforeEach(() => {
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.reject(new Error('daemon down'))),
  );
  vi.stubGlobal(
    'EventSource',
    class {
      close() {}
    },
  );
});

afterEach(() => {
  setLocale('en');
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  delete (window as unknown as { electronAPI?: unknown }).electronAPI;
});

describe('Settings — Engine section', () => {
  it('shows effective engine, selection source, and Rust binary usability', async () => {
    const api = installApi({ getEngineStatus: vi.fn(async () => status()) });
    renderSettings();

    expect(await screen.findByText('Available')).toBeTruthy();
    expect(screen.getByRole('group', { name: 'Engine' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Rust' }).getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByRole('button', { name: 'Node.js' }).getAttribute('aria-pressed')).toBe('false');
    expect(screen.getByText('launcher.env')).toBeTruthy();
    expect(screen.getAllByText('Rust').length).toBeGreaterThanOrEqual(2);
    expect(api.getEngineStatus).toHaveBeenCalledTimes(1);
  });

  it('writes the chosen engine, restarts the daemon, and notes the next-start effect', async () => {
    const setEngine = vi.fn(
      async (): Promise<EngineSetResult> => ({
        ok: true,
        changed: true,
        status: status({
          configured: 'ts',
          effective: 'ts',
          persisted: 'ts',
        }),
      }),
    );
    const restartDaemon = vi.fn(async () => ({ ok: true }));
    installApi({
      getEngineStatus: vi.fn(async () => status()),
      setEngine,
      restartDaemon,
    });
    renderSettings();

    await screen.findByText('Available');
    fireEvent.click(screen.getByRole('button', { name: 'Node.js' }));

    await waitFor(() => expect(setEngine).toHaveBeenCalledWith('ts'));
    await waitFor(() => expect(restartDaemon).toHaveBeenCalledTimes(1));
    expect(await screen.findByText('Switched to Node.js.')).toBeTruthy();
    expect(
      screen.getByText('Connected MCP sessions pick up the change on their next start.'),
    ).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Node.js' }).getAttribute('aria-pressed')).toBe('true');
  });

  it('shows an env override and disables the control', async () => {
    const setEngine = vi.fn(async () => ({ ok: true }));
    installApi({
      getEngineStatus: vi.fn(async () =>
        status({
          configured: 'ts',
          effective: 'ts',
          source: 'env',
          envOverride: { variable: 'TRACE_MCP_ENGINE', value: 'ts' },
          persisted: 'rust',
        }),
      ),
      setEngine,
    });
    renderSettings();

    expect(
      await screen.findByText(/TRACE_MCP_ENGINE is set and overrides this control/),
    ).toBeTruthy();
    const rust = screen.getByRole('button', { name: 'Rust' }) as HTMLButtonElement;
    const node = screen.getByRole('button', { name: 'Node.js' }) as HTMLButtonElement;
    expect(rust.disabled).toBe(true);
    expect(node.disabled).toBe(true);
    expect(node.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(rust);
    expect(setEngine).not.toHaveBeenCalled();
  });

  it('reports a missing Rust binary and the ts fallback', async () => {
    installApi({
      getEngineStatus: vi.fn(async () =>
        status({
          effective: 'ts',
          fallback: true,
          rustBinary: { path: null, exists: false, usable: false, source: null },
        }),
      ),
    });
    renderSettings();

    expect(await screen.findByText('Not found')).toBeTruthy();
    expect(screen.getByText('No usable Rust binary — falling back to Node.js.')).toBeTruthy();
    expect(screen.getByText('Node.js (legacy)')).toBeTruthy();
  });
});
