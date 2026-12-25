import { cmpSemver } from './update-state';
import type { UpdateChannel } from './update-channel';

/**
 * One update-check attempt, as returned to IPC and the renderer.
 *
 * `updateChannelUnavailable` is not an error: it means the packaged
 * electron-updater channel had no usable config, so this answer came from the
 * npm/GitHub fallback. The UI shows a muted note for it, never a red error.
 */
export interface UpdateCheckResult {
  available: boolean;
  current?: string;
  latest?: string;
  /** Optional: the GitHub fallback can report the cached check time, which may be unset. */
  lastChecked?: number;
  error?: string;
  updateChannelUnavailable?: boolean;
}

/** Process-lifetime state for the one-time "channel not configured" log line. */
export interface UpdaterConfigState {
  loggedUnavailable?: boolean;
}

export const UPDATER_CONFIG_UNAVAILABLE_EVENT = 'update-channel:not-configured';

/**
 * Record that the electron-updater config is missing/unusable exactly once.
 * Every poll after the first stays quiet in update.log, while the fallback
 * check keeps running and can still discover updates.
 */
export function markUpdaterConfigUnavailable(
  state: UpdaterConfigState,
  log: (entry: Record<string, unknown>) => void,
  details: { configPath?: string; reason?: string; error?: string } = {},
): boolean {
  if (state.loggedUnavailable) return false;
  state.loggedUnavailable = true;
  log({
    event: UPDATER_CONFIG_UNAVAILABLE_EVENT,
    ...(details.configPath ? { configPath: details.configPath } : {}),
    ...(details.reason ? { reason: details.reason } : {}),
    ...(details.error ? { error: details.error } : {}),
  });
  return true;
}

export interface RunUpdateCheckOptions {
  channel: UpdateChannel;
  current: string;
  now: number;
  updaterConfigPath: string;
  updaterConfigReady: boolean;
  /** Runs electron-updater's check; `latest` is its updateInfo.version. */
  checkElectronUpdater: () => Promise<{ latest?: string }>;
  /** The existing npm-registry-with-GitHub-fallback check. */
  checkFallback: () => Promise<UpdateCheckResult>;
  log: (entry: Record<string, unknown>) => void;
  state: UpdaterConfigState;
  describeError: (err: unknown) => string;
  isTransient: (message: string) => boolean;
  isUpdaterConfigError: (err: unknown) => boolean;
}

/**
 * Run the app update check, choosing electron-updater only when its config is
 * usable. When the config is missing/unusable the check falls through to the
 * npm/GitHub path and tags the result with `updateChannelUnavailable`, so the
 * caller gets a real answer instead of a raw ENOENT.
 */
export async function runUpdateCheck(opts: RunUpdateCheckOptions): Promise<UpdateCheckResult> {
  const fallback = async (): Promise<UpdateCheckResult> => ({
    ...(await opts.checkFallback()),
    updateChannelUnavailable: true,
  });

  if (opts.channel === 'electron-updater') {
    if (!opts.updaterConfigReady) {
      markUpdaterConfigUnavailable(opts.state, opts.log, {
        configPath: opts.updaterConfigPath,
        reason: 'not-configured',
      });
      return fallback();
    }

    try {
      const result = await opts.checkElectronUpdater();
      const latest = result?.latest?.replace(/^v/, '');
      const outcome: UpdateCheckResult = !latest
        ? { available: false, current: opts.current, lastChecked: opts.now }
        : {
            available: cmpSemver(latest, opts.current) > 0,
            current: opts.current,
            latest,
            lastChecked: opts.now,
          };
      opts.log({ event: 'check-for-update:ok', ...outcome });
      return outcome;
    } catch (err) {
      const message = (err as Error)?.message ?? String(err);
      if (opts.isUpdaterConfigError(err)) {
        markUpdaterConfigUnavailable(opts.state, opts.log, {
          configPath: opts.updaterConfigPath,
          reason: 'unusable',
          error: message,
        });
        return fallback();
      }
      opts.log({
        event: 'check-for-update:electron-updater-failed',
        error: message,
        transient: opts.isTransient(message),
      });
      return {
        available: false,
        current: opts.current,
        lastChecked: opts.now,
        error: opts.describeError(err),
      };
    }
  }

  return opts.checkFallback();
}
