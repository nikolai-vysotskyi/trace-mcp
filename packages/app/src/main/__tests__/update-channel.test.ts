import { describe, expect, it } from 'vitest';
import {
  electronUpdaterConfigPath,
  isUpdaterConfigError,
  probeUpdaterConfig,
  updateChannelFor,
} from '../update-channel';

describe('updateChannelFor', () => {
  it('gives both packaged platforms electron-updater', () => {
    expect(updateChannelFor('darwin')).toBe('electron-updater');
    expect(updateChannelFor('win32')).toBe('electron-updater');
  });

  it('leaves every other platform without an update mechanism', () => {
    for (const p of ['linux', 'freebsd', 'aix'] as NodeJS.Platform[]) {
      expect(updateChannelFor(p)).toBe('none');
    }
  });

  /* TRA-437 deleted the second mechanism. The type is the guard now: a channel
     that could stage a bundle swap no longer exists, so a platform cannot be
     given one by accident. Asserted as a value check because the type is
     erased at runtime and this file is what a future edit would have to break. */
  it('has no bundle-swapping channel left to return', () => {
    const platforms: NodeJS.Platform[] = ['darwin', 'win32', 'linux', 'freebsd', 'openbsd'];
    for (const p of platforms) {
      expect(['electron-updater', 'none']).toContain(updateChannelFor(p));
    }
  });
});

describe('electronUpdaterConfigPath', () => {
  it('mirrors electron-updater packaged and dev config locations', () => {
    expect(
      electronUpdaterConfigPath({
        isPackaged: true,
        resourcesPath: '/Applications/trace-mcp.app/Contents/Resources',
        appPath: '/Applications/trace-mcp.app/Contents/Resources/app.asar',
      }),
    ).toBe('/Applications/trace-mcp.app/Contents/Resources/app-update.yml');
    expect(
      electronUpdaterConfigPath({
        isPackaged: false,
        resourcesPath: '/Electron.app/Contents/Resources',
        appPath: '/repo/packages/app',
      }),
    ).toBe('/repo/packages/app/dev-app-update.yml');
  });
});

describe('probeUpdaterConfig', () => {
  it('reports a missing file as missing', () => {
    expect(
      probeUpdaterConfig('/x/app-update.yml', () => {
        throw Object.assign(new Error('ENOENT'), { code: 'ENOENT' });
      }),
    ).toBe('missing');
  });

  it('reports an empty or non-config file as unusable', () => {
    expect(probeUpdaterConfig('/x/app-update.yml', () => '   \n')).toBe('unusable');
    expect(probeUpdaterConfig('/x/app-update.yml', () => 'something else')).toBe('unusable');
  });

  it('accepts a real electron-builder config', () => {
    expect(
      probeUpdaterConfig(
        '/x/app-update.yml',
        () => 'provider: github\nowner: nikolai-vysotskyi\nrepo: trace-mcp\n',
      ),
    ).toBe('ready');
  });
});

describe('isUpdaterConfigError', () => {
  it('recognises missing/unusable config errors', () => {
    expect(
      isUpdaterConfigError(
        Object.assign(
          new Error(
            "ENOENT: no such file or directory, open '/Users/x/Applications/trace-mcp.app/Contents/Resources/app-update.yml'",
          ),
          { code: 'ENOENT' },
        ),
      ),
    ).toBe(true);
    expect(
      isUpdaterConfigError(
        new Error("ENOENT: no such file or directory, open '/repo/dev-app-update.yml'"),
      ),
    ).toBe(true);
  });

  it('does not swallow ordinary network/feed failures', () => {
    expect(
      isUpdaterConfigError(
        new Error('HttpError: 404 GET https://github.com/x/y/releases/latest-mac.yml'),
      ),
    ).toBe(false);
    expect(isUpdaterConfigError(new Error('net::ERR_HTTP2_SERVER_REFUSED_STREAM'))).toBe(false);
  });

  /* electron-updater parses the remote channel file with the same js-yaml as
     app-update.yml, so a malformed/HTML latest-mac.yml also throws a YAML
     parse error. It must stay a feed failure, not mark the local channel
     unavailable and tell the user to reinstall. */
  it('keeps remote feed YAML parse errors out of the local-config branch', () => {
    const wrapped = Object.assign(
      new Error(
        "Cannot parse update info from latest-mac.yml in the latest release artifacts (https://github.com/x/y/releases/download/v4.0.0/latest-mac.yml): YAMLException: bad indentation, rawData: <html>",
      ),
      { code: 'ERR_UPDATER_INVALID_UPDATE_INFO' },
    );
    const raw = Object.assign(new Error('bad indentation of a mapping entry'), {
      name: 'YAMLException',
    });
    expect(isUpdaterConfigError(wrapped)).toBe(false);
    expect(isUpdaterConfigError(raw)).toBe(false);
  });
});
