/**
 * Which self-update mechanism this platform is allowed to use.
 *
 *   - `electron-updater` (macOS and Windows): the packaged target plus its
 *     channel file (`latest-mac.yml` / `latest.yml`) published on the GitHub
 *     release. The updater downloads in the background and installs on quit or
 *     on an explicit restart.
 *   - `none` (Linux and anything else): no packaged target exists today.
 *
 * macOS used to run a second mechanism — an npm postinstall that downloaded the
 * release zip and swapped the `.app` bundle itself — because Squirrel.Mac
 * validates the replacement bundle's code signature and our builds were ad-hoc
 * signed. Builds are Developer ID signed and notarized since TRA-436, so the
 * real updater works and the bundle-swapping path is gone (TRA-437).
 *
 * See docs/development.md § "Desktop app update channels".
 */
import fs from 'node:fs';
import path from 'node:path';
import { isUpdaterConfigErrorMessage } from '../shared/updater-config-error';

export type UpdateChannel = 'electron-updater' | 'none';

export function updateChannelFor(platform: NodeJS.Platform): UpdateChannel {
  if (platform === 'darwin' || platform === 'win32') return 'electron-updater';
  return 'none';
}

/**
 * Where electron-updater looks for its config, mirroring ElectronAppAdapter:
 * `Contents/Resources/app-update.yml` in a packaged app, and
 * `dev-app-update.yml` when running from source (`electron .`).
 */
export function electronUpdaterConfigPath(opts: {
  isPackaged: boolean;
  resourcesPath: string;
  appPath: string;
}): string {
  return opts.isPackaged
    ? path.join(opts.resourcesPath, 'app-update.yml')
    : path.join(opts.appPath, 'dev-app-update.yml');
}

export type UpdaterConfigStatus = 'ready' | 'missing' | 'unusable';

/**
 * Check the updater config before handing a check to electron-updater.
 *
 * A packed/prerelease bundle can ship without `app-update.yml` (electron-builder
 * only writes it for publishable dmg/zip builds); calling checkForUpdates() in
 * that state rejects with a raw ENOENT that used to reach the UI. An empty or
 * unreadable file is no more useful than a missing one, so it is reported as
 * `unusable` and gets the same fallback treatment.
 */
export function probeUpdaterConfig(
  configPath: string,
  readFile: (file: string) => string = (file) => fs.readFileSync(file, 'utf8'),
): UpdaterConfigStatus {
  let text: string;
  try {
    text = readFile(configPath);
  } catch (err) {
    return (err as NodeJS.ErrnoException)?.code === 'ENOENT' ? 'missing' : 'unusable';
  }
  const trimmed = text.trim();
  if (!trimmed) return 'unusable';
  // electron-builder always writes the provider (and a url for generic feeds).
  // A file naming neither cannot configure any updater feed.
  if (!/\b(provider|url)\s*:/i.test(trimmed)) return 'unusable';
  return 'ready';
}

/**
 * Whether an error thrown by electron-updater means its own config file is
 * missing/unusable, rather than a real check/download failure. The latter
 * still surfaces as an update error; this one switches the channel off and
 * falls back to the npm/GitHub check.
 */
export function isUpdaterConfigError(err: unknown): boolean {
  const e = err as { code?: string; name?: string; message?: string } | null;
  const message = e?.message ?? String(err);
  // electron-updater parses the *remote* channel file (latest-mac.yml /
  // latest.yml) with the same js-yaml, so a malformed or HTML feed can throw a
  // YAML parse error too. That is a feed failure, not a local config problem:
  // keep it on the normal electron-updater failure path so the user is not
  // told to reinstall over a transient/corrupted feed.
  if (
    e?.code === 'ERR_UPDATER_INVALID_UPDATE_INFO' ||
    /^Cannot parse update info from\b/i.test(message)
  ) {
    return false;
  }
  if (e?.code === 'ENOENT' && /(?:dev-)?app-update\.yml/i.test(message)) return true;
  return isUpdaterConfigErrorMessage(message);
}
