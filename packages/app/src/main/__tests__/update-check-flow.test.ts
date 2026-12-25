import { describe, expect, it, vi } from 'vitest';
import {
  UPDATER_CONFIG_UNAVAILABLE_EVENT,
  markUpdaterConfigUnavailable,
  runUpdateCheck,
  type RunUpdateCheckOptions,
  type UpdaterConfigState,
  type UpdateCheckResult,
} from '../update-check-flow';
import { isTransientUpdateError } from '../update-check-policy';
import { isUpdaterConfigError } from '../update-channel';

const NOW = 1_700_000_000_000;
const CURRENT = '4.0.0-rc.10';
const CONFIG_PATH = '/Users/x/Applications/trace-mcp.app/Contents/Resources/app-update.yml';

function baseOptions(over: Partial<RunUpdateCheckOptions> = {}): RunUpdateCheckOptions {
  return {
    channel: 'electron-updater',
    current: CURRENT,
    now: NOW,
    updaterConfigPath: CONFIG_PATH,
    updaterConfigReady: true,
    checkElectronUpdater: vi.fn(async () => ({ latest: '4.0.0-rc.11' })),
    checkFallback: vi.fn(
      async (): Promise<UpdateCheckResult> => ({
        available: true,
        current: CURRENT,
        latest: '4.0.0-rc.11',
        lastChecked: NOW,
      }),
    ),
    log: vi.fn(),
    state: {},
    describeError: (err) => (err as Error)?.message ?? String(err),
    isTransient: isTransientUpdateError,
    isUpdaterConfigError,
    ...over,
  };
}

describe('runUpdateCheck — missing app-update.yml', () => {
  it('falls back to npm/GitHub and returns no ENOENT error', async () => {
    const checkElectronUpdater = vi.fn();
    const checkFallback = vi.fn(
      async (): Promise<UpdateCheckResult> => ({
        available: false,
        current: CURRENT,
        latest: CURRENT,
        lastChecked: NOW,
      }),
    );
    const result = await runUpdateCheck(
      baseOptions({
        updaterConfigReady: false,
        checkElectronUpdater,
        checkFallback,
      }),
    );

    expect(checkElectronUpdater).not.toHaveBeenCalled();
    expect(checkFallback).toHaveBeenCalledTimes(1);
    expect(result).toEqual({
      available: false,
      current: CURRENT,
      latest: CURRENT,
      lastChecked: NOW,
      updateChannelUnavailable: true,
    });
    expect(result.error).toBeUndefined();
  });

  it('discovers an update through the fallback instead of failing', async () => {
    const result = await runUpdateCheck(
      baseOptions({ updaterConfigReady: false, state: {} }),
    );

    expect(result.available).toBe(true);
    expect(result.latest).toBe('4.0.0-rc.11');
    expect(result.error).toBeUndefined();
    expect(result.updateChannelUnavailable).toBe(true);
  });

  it('still falls back when electron-updater throws the config ENOENT at runtime', async () => {
    const checkFallback = vi.fn(
      async (): Promise<UpdateCheckResult> => ({
        available: true,
        current: CURRENT,
        latest: '4.0.0-rc.11',
        lastChecked: NOW,
      }),
    );
    const log = vi.fn();
    const result = await runUpdateCheck(
      baseOptions({
        updaterConfigReady: true,
        log,
        checkElectronUpdater: async () => {
          throw Object.assign(
            new Error(`ENOENT: no such file or directory, open '${CONFIG_PATH}'`),
            { code: 'ENOENT' },
          );
        },
        checkFallback,
      }),
    );

    expect(result.available).toBe(true);
    expect(result.error).toBeUndefined();
    expect(result.updateChannelUnavailable).toBe(true);
    expect(log).toHaveBeenCalledWith(
      expect.objectContaining({
        event: UPDATER_CONFIG_UNAVAILABLE_EVENT,
        configPath: CONFIG_PATH,
        error: expect.stringContaining('ENOENT'),
      }),
    );
  });
});

describe('update log — one-time diagnostic event', () => {
  it('writes the channel-not-configured event once across repeated polls', async () => {
    const log = vi.fn();
    const state: UpdaterConfigState = {};
    const opts = baseOptions({ updaterConfigReady: false, log, state });

    await runUpdateCheck(opts);
    await runUpdateCheck(opts);
    await runUpdateCheck(opts);

    const events = log.mock.calls.map(([entry]) => entry.event);
    expect(events.filter((e) => e === UPDATER_CONFIG_UNAVAILABLE_EVENT)).toHaveLength(1);
    expect(log).toHaveBeenCalledWith(
      expect.objectContaining({
        event: UPDATER_CONFIG_UNAVAILABLE_EVENT,
        configPath: CONFIG_PATH,
        reason: 'not-configured',
      }),
    );
  });

  it('markUpdaterConfigUnavailable returns true only the first time', () => {
    const log = vi.fn();
    const state: UpdaterConfigState = {};
    expect(markUpdaterConfigUnavailable(state, log, { configPath: CONFIG_PATH })).toBe(true);
    expect(markUpdaterConfigUnavailable(state, log, { configPath: CONFIG_PATH })).toBe(false);
    expect(log).toHaveBeenCalledTimes(1);
  });
});

describe('runUpdateCheck — electron-updater present path', () => {
  it('uses electron-updater unchanged when its config is usable', async () => {
    const checkFallback = vi.fn();
    const log = vi.fn();
    const result = await runUpdateCheck(
      baseOptions({
        updaterConfigReady: true,
        checkElectronUpdater: vi.fn(async () => ({ latest: 'v4.0.0-rc.11' })),
        checkFallback,
        log,
      }),
    );

    expect(checkFallback).not.toHaveBeenCalled();
    expect(result).toEqual({
      available: true,
      current: CURRENT,
      latest: '4.0.0-rc.11',
      lastChecked: NOW,
    });
    expect(result.updateChannelUnavailable).toBeUndefined();
    expect(log).toHaveBeenCalledWith(
      expect.objectContaining({
        event: 'check-for-update:ok',
        available: true,
        latest: '4.0.0-rc.11',
      }),
    );
  });

  it('keeps non-config updater failures on the normal error path', async () => {
    const checkFallback = vi.fn();
    const log = vi.fn();
    const message =
      'HttpError: 404 Http method GET failed on https://example.test/latest-mac.yml';
    const result = await runUpdateCheck(
      baseOptions({
        updaterConfigReady: true,
        checkFallback,
        log,
        checkElectronUpdater: async () => {
          throw new Error(message);
        },
      }),
    );

    expect(checkFallback).not.toHaveBeenCalled();
    expect(result.available).toBe(false);
    expect(result.error).toBe(message);
    expect(result.updateChannelUnavailable).toBeUndefined();
    expect(log).toHaveBeenCalledWith(
      expect.objectContaining({
        event: 'check-for-update:electron-updater-failed',
        error: message,
        transient: true,
      }),
    );
  });

  it('keeps a malformed remote latest-mac.yml feed on the normal failure path', async () => {
    const checkFallback = vi.fn();
    const log = vi.fn();
    const message =
      "Cannot parse update info from latest-mac.yml in the latest release artifacts (https://github.com/x/y/releases/download/v4.0.0/latest-mac.yml): YAMLException: bad indentation, rawData: <html>";
    const result = await runUpdateCheck(
      baseOptions({
        updaterConfigReady: true,
        checkFallback,
        log,
        checkElectronUpdater: async () => {
          throw Object.assign(new Error(message), { code: 'ERR_UPDATER_INVALID_UPDATE_INFO' });
        },
      }),
    );

    expect(checkFallback).not.toHaveBeenCalled();
    expect(result.available).toBe(false);
    expect(result.error).toBe(message);
    expect(result.updateChannelUnavailable).toBeUndefined();
    expect(log).toHaveBeenCalledWith(
      expect.objectContaining({
        event: 'check-for-update:electron-updater-failed',
        error: message,
      }),
    );
    expect(log).not.toHaveBeenCalledWith(
      expect.objectContaining({ event: UPDATER_CONFIG_UNAVAILABLE_EVENT }),
    );
  });
});
