import { app, BrowserWindow, ipcMain, dialog, shell, nativeImage } from 'electron';
import { execFile, spawn } from 'child_process';
import os from 'os';
import path from 'path';
import fs from 'fs';
import { resolveAutoUpdaterExport } from './autoupdater-interop';
import { t } from './i18n';
import { currentHelpUrl, registerAppMenu } from './menu';
import { ensureDaemonToken, getLauncherDir, getLauncherShimPath } from './trace-home';
import { registerAppScheme, serveAppProtocol } from './app-protocol';
import { appendUpdateLog, updateLogPath } from './update-log';
import {
  BACKGROUND_UPDATE_CHECK_TICK_MS,
  isTransientUpdateError,
  shouldBackgroundRecheck,
} from './update-check-policy';
import { ACCESSORY_APP, createTray, restoreAppearance, showMenuWindow } from './tray';
import {
  electronUpdaterConfigPath,
  isUpdaterConfigError,
  probeUpdaterConfig,
  updateChannelFor,
} from './update-channel';
import {
  markUpdaterConfigUnavailable,
  runUpdateCheck,
  type UpdaterConfigState,
} from './update-check-flow';
import { detectMcpClients } from '../shared/mcp-detector';
import { guessFirstProject } from '../shared/project-guess';
import { getMulticaAgentWirings } from './multica-agents';

// One update mechanism, or none — see update-channel.ts. Every update code path
// below branches on this constant and nothing else.
const UPDATE_CHANNEL = updateChannelFor(process.platform);

// SharedArrayBuffer needed for cosmos.gl workers. GPU compositing + Skia
// renderer are kept ON — disabling them forces a per-frame CPU readback of
// the WebGL canvas (proportional to CSS pixels), which tanked graph FPS
// from 60 to ~20 on full-window views. Re-enable the defensive flags only
// if GPU process crashes resurface.
app.commandLine.appendSwitch('enable-features', 'SharedArrayBuffer');

// A development or capture run must not become the active application: launching
// a regular app activates it, and macOS follows that to the app's Space, pulling
// whoever is at the keyboard out of what they were in. Accessory policy keeps the
// process out of the Dock and out of ⌘-Tab — and it is set here, before `ready`,
// because by the time the first window exists the activation has already
// happened (TRA-403). A shipped build is never accessory; see window-mode.ts.
// Guarded on darwin because `setActivationPolicy` is a macOS-only method — it
// does not exist on the Windows/Linux `app` object, and since TRA-407 made
// ACCESSORY_APP true for *every* unpackaged build, an unguarded call would
// throw on the first line of every `electron .` run off macOS.
if (ACCESSORY_APP && process.platform === 'darwin') app.setActivationPolicy('accessory');

// Prevent multiple instances. If a second launch happens, bring the existing
// window forward instead of letting the new process die silently.
const gotLock = app.requestSingleInstanceLock();
if (!gotLock) {
  app.quit();
} else {
  app.on('second-instance', () => {
    showMenuWindow();
  });
}

app.name = 'trace-mcp';

const dockIconPath = path.join(__dirname, '..', '..', 'build', 'icon.png');

// IPC: folder picker
ipcMain.handle('select-folder', async () => {
  const result = await dialog.showOpenDialog({
    properties: ['openDirectory', 'createDirectory'],
    title: t('menu:selectProjectRoot'),
  });
  if (result.canceled || result.filePaths.length === 0) return null;
  return result.filePaths[0];
});

// IPC: open file in default editor
ipcMain.handle('open-in-editor', async (_event, filePath: string) => {
  await shell.openPath(filePath);
});

// IPC: open URL in the user's default external browser. Using shell.openExternal
// (instead of window.open in the renderer) keeps users out of an Electron-spawned
// in-app window where they aren't logged into GitHub and would otherwise be
// asked to authenticate again.
ipcMain.handle('open-external', async (_event, url: string) => {
  if (typeof url !== 'string') return { ok: false, error: 'invalid url' };
  if (!/^https?:\/\//i.test(url)) return { ok: false, error: 'only http(s) urls allowed' };
  await shell.openExternal(url);
  return { ok: true };
});

// IPC: the "Get help" destination, with this copy's version, platform and
// update channel already in the issue body (TRA-1155). Built here because the
// renderer knows none of those.
ipcMain.handle('help-url', () => currentHelpUrl());

// IPC: reveal a path in Finder/Explorer. Reveals, never opens: the duplicate
// install the app menu points at is an `.app`, and `shell.openPath` on one would
// launch the very copy the user came here to delete (TRA-692).
ipcMain.handle('show-in-folder', async (_event, target: string) => {
  if (typeof target !== 'string' || !path.isAbsolute(target)) {
    return { ok: false, error: 'invalid path' };
  }
  shell.showItemInFolder(target);
  return { ok: true };
});

// IPC: detect installed IDEs (macOS-first; Windows/Linux return []).
// Scans /Applications and ~/Applications for well-known IDE .app bundles.
ipcMain.handle('detect-ide-apps', async () => {
  if (process.platform !== 'darwin') return [];
  const candidates: { id: string; name: string; bundles: string[] }[] = [
    { id: 'cursor', name: 'Cursor', bundles: ['Cursor.app'] },
    {
      id: 'vscode',
      name: 'VS Code',
      bundles: ['Visual Studio Code.app', 'Visual Studio Code - Insiders.app'],
    },
    { id: 'zed', name: 'Zed', bundles: ['Zed.app'] },
    { id: 'phpstorm', name: 'PhpStorm', bundles: ['PhpStorm.app'] },
    { id: 'webstorm', name: 'WebStorm', bundles: ['WebStorm.app'] },
    {
      id: 'pycharm',
      name: 'PyCharm',
      bundles: [
        'PyCharm.app',
        'PyCharm Professional Edition.app',
        'PyCharm CE.app',
        'PyCharm Community Edition.app',
      ],
    },
    {
      id: 'intellij',
      name: 'IntelliJ IDEA',
      bundles: [
        'IntelliJ IDEA.app',
        'IntelliJ IDEA Ultimate.app',
        'IntelliJ IDEA CE.app',
        'IntelliJ IDEA Community Edition.app',
      ],
    },
    { id: 'goland', name: 'GoLand', bundles: ['GoLand.app'] },
    { id: 'rubymine', name: 'RubyMine', bundles: ['RubyMine.app'] },
    { id: 'rider', name: 'Rider', bundles: ['Rider.app'] },
    { id: 'clion', name: 'CLion', bundles: ['CLion.app'] },
    { id: 'fleet', name: 'Fleet', bundles: ['Fleet.app'] },
  ];
  const roots = [
    '/Applications',
    path.join(os.homedir(), 'Applications'),
    path.join(os.homedir(), 'Applications', 'JetBrains Toolbox'),
  ];
  const installed: { id: string; name: string; bundlePath: string }[] = [];
  for (const c of candidates) {
    for (const b of c.bundles) {
      let found: string | null = null;
      for (const r of roots) {
        const p = path.join(r, b);
        if (fs.existsSync(p)) {
          found = p;
          break;
        }
      }
      if (found) {
        installed.push({ id: c.id, name: c.name, bundlePath: found });
        break;
      }
    }
  }
  return installed;
});

// IPC: open a specific file in a chosen IDE via `open -a <bundle> <file>`.
ipcMain.handle('open-in-ide', async (_event, bundlePath: string, filePath: string) => {
  if (process.platform !== 'darwin') {
    return { ok: false, error: 'open-in-ide currently supported on macOS only' };
  }
  return await new Promise<{ ok: boolean; error?: string }>((resolve) => {
    const child = spawn('open', ['-a', bundlePath, filePath], { detached: true, stdio: 'ignore' });
    let settled = false;
    child.on('error', (err) => {
      if (!settled) {
        settled = true;
        resolve({ ok: false, error: err.message });
      }
    });
    child.on('exit', (code) => {
      if (!settled) {
        settled = true;
        resolve(code === 0 ? { ok: true } : { ok: false, error: `open exited with code ${code}` });
      }
    });
    child.unref();
  });
});

import { DaemonClient } from './api-client';
import { type DaemonSetupState, ensureDaemonInstalled, execCli } from './daemon-install';
import { readEngineStatus, setEngineChoice } from './engine-settings';
import {
  type DaemonCommandResult,
  isDaemonProcessAlive,
  restartDaemon,
} from './daemon-lifecycle';
import {
  deleteModel as ollamaDelete,
  listInstalled as ollamaListInstalled,
  listRunning as ollamaListRunning,
  startDaemon as ollamaStart,
  getStatus as ollamaStatus,
  stopDaemon as ollamaStop,
  unloadModel as ollamaUnload,
} from './ollama-control';
import {
  type AppBundle,
  APP_BUNDLE_NAME,
  cliPathOwnedByRoot,
  cmpSemver,
  daemonUpdateDegradeToCommand,
  dedupeInFlight,
  evaluateDaemonUpdate,
  findStaleRoots,
  type GlobalInstall,
  readAppLocationMarker,
  readLauncherCliPath,
  runningAppBundle,
  scanAppBundles,
  scanGlobalInstalls,
  staleRootInUse,
} from './update-state';

// Separate from tray.ts's own instance: that one drives the health-poll /
// restart-on-mismatch loop, this one only ever answers "what version is
// running" for the Settings/menu update surface (TRA-686).
const daemonApiClient = new DaemonClient();

/*
 * Localization boundary for daemon-install/daemon-lifecycle results. Those
 * modules deliberately do not import `./i18n` (the root contract test imports
 * daemon-lifecycle in a typecheck/test run without the app's node_modules):
 * they return English `message`/`error` plus a structured kind+params, and
 * the strings the renderer actually shows are localized here, in a module
 * that already imports i18n. The English text remains the log/test text.
 */
function localizeDaemonSetupState(state: DaemonSetupState): DaemonSetupState {
  if (state.phase === 'idle' || state.phase === 'installing' || state.phase === 'ready' || !state.kind)
    return state;
  const p = state.params ?? {};
  switch (state.kind) {
    case 'installFailed':
      return {
        phase: 'failed',
        message: t('workspace:daemonSetupInstallFailed', { error: String(p.error ?? '') }),
      };
    case 'launchAgentFailed':
      return {
        phase: 'failed',
        message: t('workspace:daemonSetupLaunchAgentFailed', {
          path: String(p.path ?? ''),
          error: String(p.error ?? ''),
        }),
      };
    case 'unresponsive':
      return {
        phase: 'unresponsive',
        message: t('workspace:daemonSetupUnresponsive', {
          port: p.port,
          seconds: p.seconds,
          logPath: p.logPath,
        }),
      };
    case 'notListening':
      return {
        phase: 'failed',
        message: t('workspace:daemonSetupNotListening', { port: p.port, logPath: p.logPath }),
      };
    default:
      return state;
  }
}

function localizeDaemonCommandError(result: DaemonCommandResult): string | undefined {
  const p = result.errorParams ?? {};
  const command = t(
    `workspace:daemonCommand${p.command === 'start' ? 'Start' : p.command === 'stop' ? 'Stop' : 'Restart'}`,
  );
  switch (result.errorKind) {
    case 'timeout':
      return t('workspace:daemonCommandTimeout', { command, ms: p.ms });
    case 'failed':
      return t('workspace:daemonCommandFailed', {
        command,
        exit: typeof p.status === 'number' ? t('workspace:daemonExitCode', { code: p.status }) : '',
        detail: String(p.detail ?? ''),
      });
    case 'traceBinInvalid':
      return t('workspace:daemonTraceBinInvalid', { path: String(p.path ?? '') });
    case 'shimNotFound':
      return t('workspace:daemonShimNotFound', { path: String(p.path ?? '') });
    default:
      return result.error;
  }
}

// IPC: restart daemon (kill old, create plist if needed, start new via launchd)
ipcMain.handle('restart-daemon', async () => {
  const result = await restartDaemon();
  if (result.ok) return result;
  return { ok: false, error: localizeDaemonCommandError(result) };
});

// IPC: Settings → Engine. Reads the same precedence the launcher uses
// (NO_RUST → env → launcher.env → default rust) and writes only the persisted
// TRACE_MCP_ENGINE line. The renderer calls restart-daemon after a write so
// the running daemon picks up the new engine.
ipcMain.handle('engine:status', () => readEngineStatus());
ipcMain.handle('engine:set', (_event, engine: unknown) =>
  setEngineChoice(engine as 'rust' | 'ts'),
);

// Daemon setup (TRA-438). The app installs its own daemon on first launch and
// repairs it after a version change, so the DMG needs no npm and no Node. The
// renderer reads this to say "Setting up…" rather than "The daemon isn't
// running" — the second is true but useless when nothing has been installed yet.
let daemonSetupState: DaemonSetupState = { phase: 'idle' };

function setDaemonSetupState(next: DaemonSetupState): void {
  daemonSetupState = next;
  for (const w of BrowserWindow.getAllWindows()) {
    if (!w.isDestroyed()) w.webContents.send('daemon:setup-state', next);
  }
}

ipcMain.handle('daemon:setup-state', () => daemonSetupState);
ipcMain.handle('daemon:setup-retry', async () => {
  await runDaemonSetup();
  return daemonSetupState;
});

/** Install or repair the bundled daemon. Idempotent; safe on every launch. */
async function runDaemonSetup(): Promise<void> {
  setDaemonSetupState({ phase: 'installing' });
  try {
    const result = await ensureDaemonInstalled({ appVersion: app.getVersion() });
    setDaemonSetupState(localizeDaemonSetupState(result.state));
  } catch (err) {
    setDaemonSetupState({ phase: 'failed', message: (err as Error).message });
  }
}

// IPC: is the daemon's OS process provably alive, independent of /health?
// TRA-525: the renderer only has HTTP, so a starved daemon (event loop blocked
// by indexing) is indistinguishable from a dead one from there — which is how
// "The daemon isn't running" ended up on screen above a daemon that was running.
// Cheap: one small file read plus a signal-0 probe.
ipcMain.handle('daemon:process-alive', () => isDaemonProcessAlive());

// IPC: trace-mcp guard control (status read + per-project mode toggle + bypass).
// Status JSON is written by the trace-mcp server (src/server/heartbeat.ts).
// Mode is persisted in <projectRoot>/.trace-mcp/guard-mode and read by the hook.
ipcMain.handle('guard:status', async (_e, projectRoot: string) => {
  const { getGuardStatus } = await import('./guard-control.js');
  return getGuardStatus(projectRoot);
});
ipcMain.handle('guard:set-mode', async (_e, projectRoot: string, mode: string) => {
  const { setGuardMode } = await import('./guard-control.js');
  if (mode !== 'strict' && mode !== 'coach' && mode !== 'off') {
    return { ok: false, error: t('guard:errorInvalidMode', { mode }) };
  }
  try {
    setGuardMode(projectRoot, mode);
    return { ok: true };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
});
ipcMain.handle('guard:install-status', async () => {
  const { checkInstallStatus } = await import('./guard-control.js');
  return checkInstallStatus();
});
ipcMain.handle('guard:install', async () => {
  const { installHook, resolveHookSourceScript } = await import('./guard-control.js');
  const sourceScript = resolveHookSourceScript();
  if (!sourceScript) {
    return {
      ok: false,
      error: t('guard:errorHookScriptNotFound'),
    };
  }
  return installHook({ sourceScript });
});
ipcMain.handle('guard:uninstall', async () => {
  const { uninstallHook } = await import('./guard-control.js');
  return uninstallHook();
});
ipcMain.handle('guard:check-cli-version', async () => {
  const { checkCliVersion } = await import('./guard-control.js');
  return checkCliVersion();
});
ipcMain.handle('guard:initialize', async (_e, projectRoot: string) => {
  const { initializeGuard } = await import('./guard-control.js');
  try {
    return initializeGuard(projectRoot);
  } catch (e) {
    return { initialized: false, error: e instanceof Error ? e.message : String(e) };
  }
});
ipcMain.handle('guard:set-bypass', async (_e, projectRoot: string, minutes: number) => {
  const { setBypass } = await import('./guard-control.js');
  try {
    setBypass(projectRoot, minutes);
    return { ok: true };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
});

// IPC: Ollama control surface — HTTP status + model listing + daemon lifecycle.
// baseUrl is always passed from the renderer because users can repoint Ollama
// to a remote host in settings; we don't assume localhost here.
ipcMain.handle('ollama:status', async (_e, baseUrl?: string) => ollamaStatus(baseUrl));
ipcMain.handle('ollama:list-installed', async (_e, baseUrl?: string) =>
  ollamaListInstalled(baseUrl),
);
ipcMain.handle('ollama:list-running', async (_e, baseUrl?: string) => ollamaListRunning(baseUrl));
ipcMain.handle('ollama:unload', async (_e, name: string, baseUrl?: string) =>
  ollamaUnload(name, baseUrl),
);
ipcMain.handle('ollama:delete', async (_e, name: string, baseUrl?: string) =>
  ollamaDelete(name, baseUrl),
);
ipcMain.handle('ollama:start', async (_e, baseUrl?: string) => ollamaStart(baseUrl));
ipcMain.handle('ollama:stop', async (_e, baseUrl?: string) => ollamaStop(baseUrl));

// IPC: detect which MCP clients are installed and configured
// TRA-1109: the manual-setup rows name the same absolute launcher shim the
// automatic writes use — a bare `trace-mcp` resolves from PATH and can be a
// different (stale npm) binary. The renderer cannot compute the path itself
// (it has no fs/homedir), so the main process answers it here.
ipcMain.handle('get-launcher-shim-path', async () => {
  return getLauncherShimPath();
});

ipcMain.handle('detect-mcp-clients', async () => {
  return detectMcpClients();
});

// IPC: guess a sensible first project to index for the setup wizard
ipcMain.handle('guess-first-project', async () => {
  return guessFirstProject();
});

// IPC: report the per-client config status (missing | up_to_date | stale |
// legacy | ...) produced by the CLI's `clients status --json` command. The
// renderer uses this to swap "Install" → "Update" when a managed field on disk
// drifts from what init would write today (e.g. an old entry is missing the
// `alwaysLoad` flag we now write for Claude Code), and → "Migrate" when the
// entry is still filed under the pre-TRA-610 `trace-mcp` server key.
//
// `legacy` is passed straight through from the CLI and never inferred here.
// The app cannot tell a not-yet-migrated entry from a correct one without
// knowing which key init writes in the version installed on this machine, and
// a Migrate button whose click cannot clear the badge is worse than no badge.
//
// TRA-1933: `projectRoot` names the project the user is looking at. The CLI
// used to derive it from its own cwd — inside the packaged bundle that is
// never the project — so the renderer passes it explicitly and the CLI's
// `--project` wins over the cwd auto-detect.
ipcMain.handle(
  'get-mcp-client-statuses',
  async (_event, scope: string = 'global', projectRoot?: string) => {
  return new Promise<{
    ok: boolean;
    error?: string;
    statuses?: Array<{
      client: string;
      configPath: string | null;
      status: 'missing' | 'up_to_date' | 'stale' | 'legacy' | 'unmanageable' | 'unknown';
      staleReason?: string;
      level?: 'base' | 'standard' | 'max' | null;
      /** TRA-1698 PreToolUse redirect state; absent on older CLIs. */
      hook?: 'active' | 'missing' | 'na' | null;
      /** TRA-1647 pickup code from `clients status --json`; absent on older CLIs. */
      pickup?: 'hot-reload' | 'reload-window' | 'restart-session' | 'restart-app' | null;
    }>;
  }>((resolve) => {
    const args = [
      'clients',
      'status',
      '--json',
      '--scope',
      scope === 'project' ? 'project' : 'global',
    ];
    // Older CLIs predate `--project` (TRA-1933): passing it there would fail
    // the probe, so it only goes out when the renderer named a root.
    if (projectRoot) args.push('--project', projectRoot);
    execCli(
      args,
      { timeout: 15_000, maxBuffer: 1024 * 1024 },
      (error, stdout) => {
        if (error) {
          resolve({ ok: false, error: error.message });
          return;
        }
        try {
          const parsed = JSON.parse(stdout);
          resolve({ ok: true, statuses: parsed.statuses ?? [] });
        } catch (e) {
          resolve({ ok: false, error: `Failed to parse CLI output: ${(e as Error).message}` });
        }
      },
    );
  });
});

// IPC: configure trace-mcp for a specific MCP client
// level: 'base' (CLAUDE.md only), 'standard' (+ hooks), 'max' (+ hooks + tweakcc)
ipcMain.handle(
  'configure-mcp-client',
  async (_event, clientName: string, level: string = 'base') => {
    // JetBrains AI uses IDE-internal XML config — cannot be configured from CLI
    if (clientName === 'jetbrains-ai') {
      return { ok: false, error: 'JetBrains AI Assistant must be configured manually in the IDE.' };
    }

    // Compose CLI flags based on enforcement level.
    // `--mcp-client` and its value are two argv entries: execFile passes the
    // array straight to the process without a shell, so a single
    // `--mcp-client cursor` string is one unknown option and commander exits 1
    // before doing anything. That shipped with this screen (2026-04) and left
    // every Connect and Update button on it silently inert (TRA-497).
    const flags = ['--mcp-client', clientName, '--yes'];

    // 'standard' and 'max' both install hooks (no --skip-hooks)
    // 'max' also installs tweakcc, but that's handled automatically by init
    // when no --skip-hooks is passed and tweakcc prompts are available.
    // Non-Claude clients don't use hooks/tweakcc, so they always skip.
    const claudeClients = new Set(['claude-code', 'claw-code', 'claude-desktop']);
    if (level === 'base' || !claudeClients.has(clientName)) {
      flags.push('--skip-hooks');
    }

    return new Promise<{ ok: boolean; error?: string }>((resolve) => {
      // Use execFile to avoid shell interpretation: flags like project paths
      // could contain whitespace or special chars and must not be evaluated.
      execCli(
        ['init', ...flags],
        {
          timeout: 30_000,
        },
        (error, stdout, stderr) => {
          if (error) {
            resolve({ ok: false, error: error.message });
            return;
          }
          // `init` exits 0 with a refused client write filed as a "Needs
          // attention" warning by design — but this call configures ONE
          // client, so a refusal is the whole result, not a footnote. Without
          // this the Connect button for a running Claude.app spins and stays
          // Connect with nothing said anywhere (TRA-1645). The same applies
          // to any other refused client write (e.g. Orchestrator's missing
          // `ao` CLI), which carries the same `Error:` marker.
          const refusal = `${stdout ?? ''}\n${stderr ?? ''}`.match(/Error:[^\r\n]*/);
          if (refusal) {
            resolve({ ok: false, error: refusal[0].trim() });
            return;
          }
          resolve({ ok: true });
        },
      );
    });
  },
);

// IPC: repair the trace-mcp entry in one or more client configs.
//
// Not `init`: what drifts after an upgrade is the MCP entry, and reconciling it
// is not setup. `init` asks — or, with --yes, decides — which enforcement level
// to run at, so routing Update through it would answer a question the user has
// already answered, in whichever direction the flags happened to fall
// (`--skip-hooks` writes agent_behavior "off"; omitting it installs hooks and
// tweakcc). `clients update` writes the entry and nothing else, which is what
// the button says it does.
// TRA-1933: per-file Update/Disconnect from the Clients screen name the scope
// and project root explicitly. Both default to the pre-TRA-1933 behaviour
// (global, cwd-derived root), so older renderers keep working unchanged.
function scopedClientArgs(
  verb: 'update' | 'disconnect',
  clientNames: string[],
  scope: string = 'global',
  projectRoot?: string,
): string[] {
  const args = ['clients', verb, ...clientNames, '--json', '--scope', scope === 'project' ? 'project' : 'global'];
  if (projectRoot) args.push('--project', projectRoot);
  return args;
}

ipcMain.handle(
  'update-mcp-clients',
  async (_event, clientNames: string[], scope: string = 'global', projectRoot?: string) => {
    return new Promise<{ ok: boolean; error?: string }>((resolve) => {
      execCli(
        scopedClientArgs('update', clientNames, scope, projectRoot),
        { timeout: 60_000, maxBuffer: 1024 * 1024 },
        (error, stdout, stderr) => {
          if (error) {
            resolve({ ok: false, error: describeCliFailure(error.message, stdout, stderr) });
            return;
          }
          resolve({ ok: true });
        },
      );
    });
  },
);

// IPC: remove the trace-mcp entry from one or more client configs (TRA-1932).
//
// Boundary: per-client disconnect removes ONLY the MCP entry. Hooks, tweakcc
// and CLAUDE.md are shared across the Claude family — disconnecting Cursor
// must not rip the redirect out from under Claude Code — so `clients
// disconnect` never touches them, and neither does this handler.
ipcMain.handle(
  'disconnect-mcp-clients',
  async (_event, clientNames: string[], scope: string = 'global', projectRoot?: string) => {
    return new Promise<{ ok: boolean; error?: string }>((resolve) => {
      execCli(
        scopedClientArgs('disconnect', clientNames, scope, projectRoot),
        { timeout: 60_000, maxBuffer: 1024 * 1024 },
        (error, stdout, stderr) => {
          if (error) {
            resolve({ ok: false, error: describeCliFailure(error.message, stdout, stderr) });
            return;
          }
          resolve({ ok: true });
        },
      );
    });
  },
);

// IPC: project-level prompt/hook state for the Clients screen (TRA-1933
// Phase B). Read-only: `clients prompts` never writes — the renderer shows
// the CLAUDE.md block, the project settings.local.json hook and tweakcc next
// to the per-file rows, and every fix routes through the existing actions.
ipcMain.handle('get-project-prompts', async (_event, projectRoot: string) => {
  return new Promise<{
    ok: boolean;
    error?: string;
    prompts?: {
      projectRoot: string;
      claudeMdExists: boolean;
      claudeMdHasTraceBlock: boolean;
      agentsMdExists: boolean;
      agentsMdHasTraceBlock: boolean;
      projectHook: 'active' | 'missing';
      projectHookPath: string | null;
      tweakccPrompts: boolean;
    };
  }>((resolve) => {
    execCli(
      ['clients', 'prompts', '--json', '--project', projectRoot],
      { timeout: 15_000, maxBuffer: 1024 * 1024 },
      (error, stdout) => {
        if (error) {
          resolve({ ok: false, error: error.message });
          return;
        }
        try {
          resolve({ ok: true, prompts: JSON.parse(stdout) });
        } catch (e) {
          resolve({ ok: false, error: `Failed to parse CLI output: ${(e as Error).message}` });
        }
      },
    );
  });
});

// IPC: Multica workspace agents and their trace-mcp wiring (TRA-1933 Phase C,
// read-only first increment). Only the local `multica` CLI — no hosted
// backend by architecture. Management (writing mcp_config from the app) is a
// follow-up, not this handler.
ipcMain.handle('get-multica-agents', async () => {
  return getMulticaAgentWirings();
});

// IPC: install the PreToolUse redirect (guard hook) in one click (TRA-1698).
//
// The Clients screen could only write MCP entries; the hook that closes the
// value loop (redirect Read/Grep/Glob/Bash → trace-mcp tools) required a
// terminal (`setup-hooks` / `init`). This routes the same `setup-hooks`
// command the CLI documents through the app, then verifies the hook is wired
// (the trial check the issue asks for) before reporting success.
ipcMain.handle('install-redirect-hook', async () => {
  return new Promise<{ ok: boolean; error?: string; verified?: boolean }>((resolve) => {
    execCli(
      ['setup-hooks', '--global'],
      { timeout: 30_000 },
      (error, stdout, stderr) => {
        if (error) {
          resolve({ ok: false, error: describeCliFailure(error.message, stdout, stderr) });
          return;
        }
        // Verify: re-run the probe through `clients status` so success means
        // the hook is actually active, not just that the command exited 0.
        // TRA-1698 review note: an inconclusive re-probe (error/unparseable)
        // must not claim verification — it reports `verified: false` and the
        // renderer shows no "redirect is on" confirmation for it.
        execCli(
          ['clients', 'status', '--json', '--scope', 'global'],
          { timeout: 15_000, maxBuffer: 1024 * 1024 },
          (statusError, statusStdout) => {
            if (statusError) {
              resolve({ ok: true, verified: false });
              return;
            }
            try {
              const parsed = JSON.parse(statusStdout) as {
                statuses?: Array<{ hook?: string }>;
              };
              const hooks = (parsed.statuses ?? []).map((s) => s.hook);
              const relevant = hooks.filter((h) => h === 'active' || h === 'missing');
              if (relevant.length > 0 && !relevant.includes('active')) {
                resolve({ ok: false, error: 'Hook installed but not detected — check ~/.claude/settings.json' });
                return;
              }
              resolve({ ok: true, verified: true });
            } catch {
              resolve({ ok: true, verified: false });
            }
          },
        );
      },
    );
  });
});

/**
 * The one write that failed, rather than the exit code that followed it.
 *
 * The app can self-update ahead of the CLI it shells out to (TRA-180), so
 * "this CLI predates the command" is a state a user can reach, and
 * `unknown command 'update'` is not a sentence to show them.
 *
 * Deliberately not in the catalogue: it lands in the row's caption slot beside
 * the CLI's own error text, which is English wherever it comes from. Half a
 * translated sentence next to an untranslated one reads worse than neither.
 */
function describeCliFailure(message: string, stdout: string, stderr: string): string {
  if (/unknown command|unknown option/.test(stderr + message)) {
    return 'The installed trace-mcp CLI is older than this app. Run `npm i -g trace-mcp` to update it.';
  }
  try {
    const steps: { action: string; detail?: string }[] = JSON.parse(stdout).steps ?? [];
    const failed = steps.find((s) => s.detail?.startsWith('Error:'));
    if (failed?.detail) return failed.detail;
  } catch {
    /* not JSON — fall through to the raw message */
  }
  return message;
}

// IPC: check for app update.
// Primary source is the npm registry (no auth, no practical rate limit — the package
// is published via release-please at the same time as the GitHub release). GitHub
// Releases API is used as a fallback only (60 req/hr unauthenticated, per IP).
const updateCache: {
  etag?: string;
  lastBody?: string;
  lastChecked?: number;
  rateLimitedUntil?: number;
} = {};

function fetchLatestFromNpm(): Promise<{ status: number; version?: string }> {
  return new Promise((resolve, reject) => {
    const https = require('node:https') as typeof import('node:https');
    const req = https.get(
      'https://registry.npmjs.org/trace-mcp/latest',
      { timeout: 10000, headers: { 'User-Agent': 'trace-mcp', Accept: 'application/json' } },
      (res) => {
        let data = '';
        res.on('data', (chunk: string) => {
          data += chunk;
        });
        res.on('end', () => {
          if (res.statusCode !== 200 || !data) {
            resolve({ status: res.statusCode ?? 0 });
            return;
          }
          try {
            const version = String(JSON.parse(data).version || '').replace(/^v/, '');
            resolve({ status: 200, version: version || undefined });
          } catch {
            resolve({ status: res.statusCode ?? 0 });
          }
        });
      },
    );
    req.on('error', reject);
    req.on('timeout', () => {
      req.destroy();
      reject(new Error('timeout'));
    });
  });
}

const OFFLINE_ERROR_CODES = new Set([
  'ENOTFOUND',
  'EAI_AGAIN',
  'ETIMEDOUT',
  'ECONNREFUSED',
  'ECONNRESET',
  'ENETUNREACH',
  'EHOSTUNREACH',
]);

function toUpdateErrorMessage(err: unknown): string {
  const code = (err as { code?: string } | null)?.code;
  if (code && OFFLINE_ERROR_CODES.has(code)) return t('update:errorOffline');
  if ((err as Error)?.message === 'timeout') return t('update:errorOffline');
  return (err as Error)?.message || t('update:errorUnknown');
}

function fetchLatestRelease(): Promise<{
  status: number;
  body?: string;
  etag?: string;
  resetAt?: number;
}> {
  return new Promise((resolve, reject) => {
    const https = require('node:https');
    const headers: Record<string, string> = {
      'User-Agent': 'trace-mcp',
      Accept: 'application/vnd.github.v3+json',
    };
    if (updateCache.etag) headers['If-None-Match'] = updateCache.etag;

    const req = https.get(
      'https://api.github.com/repos/nikolai-vysotskyi/trace-mcp/releases/latest',
      { timeout: 10000, headers },
      (res: import('node:http').IncomingMessage) => {
        if ((res.statusCode === 301 || res.statusCode === 302) && res.headers.location) {
          // Follow once.
          https
            .get(
              res.headers.location,
              { timeout: 10000, headers },
              (res2: import('node:http').IncomingMessage) => {
                let d = '';
                res2.on('data', (c: string) => {
                  d += c;
                });
                res2.on('end', () =>
                  resolve({ status: res2.statusCode ?? 0, body: d, etag: res2.headers.etag as string | undefined }),
                );
              },
            )
            .on('error', reject);
          return;
        }
        const remaining = Number(res.headers['x-ratelimit-remaining']);
        const resetAt = Number(res.headers['x-ratelimit-reset']) * 1000 || undefined;
        if (res.statusCode === 304) {
          resolve({ status: 304, etag: res.headers.etag, resetAt });
          return;
        }
        if (res.statusCode === 403 && remaining === 0) {
          resolve({ status: 403, resetAt });
          return;
        }
        let data = '';
        res.on('data', (chunk: string) => {
          data += chunk;
        });
        res.on('end', () =>
          resolve({
            status: res.statusCode ?? 0,
            body: data,
            etag: res.headers.etag as string | undefined,
            resetAt,
          }),
        );
      },
    );
    req.on('error', reject);
    req.on('timeout', () => {
      req.destroy();
      reject(new Error('timeout'));
    });
  });
}

// --- electron-updater (macOS + Windows) -------------------------------------
//
// macOS: the signed+notarized `-mac.zip` described by `latest-mac.yml`, applied
// by Squirrel.Mac. Windows: NSIS + `latest.yml`. Loaded lazily so a platform
// with no update channel never pulls the module in at all.
//
// A downloaded update is the app's only pending state now. It lives in this
// process, not on disk: nothing survives a quit except what electron-updater
// itself cached, so there is no marker file that can outlive the truth
// (TRA-437).
let updateDownloaded = false;
let downloadedVersion: string | undefined;

/** Latest `download-progress`, mirrored to the renderer so "Updating…" moves. */
let downloadPercent: number | undefined;

async function getAutoUpdater() {
  if (UPDATE_CHANNEL !== 'electron-updater') {
    throw new Error(`electron-updater is not the update channel on ${process.platform}`);
  }
  const mod = await import('electron-updater');
  const autoUpdater = resolveAutoUpdaterExport(mod);
  // Download only when the user asks: the renderer's Update button drives the
  // whole flow, so a silent background download would fight the UI's state.
  autoUpdater.autoDownload = false;
  // A downloaded update still installs if the user quits instead of pressing
  // Restart, so closing the app is never a way to lose the download.
  autoUpdater.autoInstallOnAppQuit = true;
  // `once`, not `on`: getAutoUpdater() is called per IPC invocation and the
  // module instance is a singleton, so `on` would stack a listener per check
  // and eventually trip the MaxListenersExceededWarning.
  if (autoUpdater.listenerCount('download-progress') === 0) {
    autoUpdater.on('download-progress', (p) => {
      downloadPercent = p.percent;
      for (const w of BrowserWindow.getAllWindows()) {
        w.webContents.send('update-progress', {
          percent: p.percent,
          bytesPerSecond: p.bytesPerSecond,
          transferred: p.transferred,
          total: p.total,
        });
      }
    });
  }
  return autoUpdater;
}

ipcMain.handle('check-for-update', async () => {
  const result = await checkForUpdate();
  // Divergence between global roots exists independently of whether an update
  // is available, so it rides along with every check rather than only after an
  // install. Empty on the normal single-root machine. `npm root -g` is folded
  // in because the user's own npm may own a root the static scan never guesses.
  const { configRoot, binRoot } = await resolveNpmRoots();
  const staleRoots = staleRootClientsUse(configRoot, binRoot);
  // Same rationale for a second installed .app bundle: the update applies to the
  // copy that is running and says nothing about the copy launched tomorrow.
  const duplicateApps = duplicateAppInstalls();
  return {
    ...result,
    ...(staleRoots.length > 0 ? { staleRoots } : {}),
    ...(duplicateApps.length > 0 ? { duplicateApps } : {}),
  };
});

// Last wall-clock check from any path (renderer IPC or the background net).
// Lets the net distinguish "checked recently" from "silent for hours".
let lastUpdateCheckAt: number | undefined;

// TRA-2104: safety net for a tray with no open window. Renderer polling only
// runs while a window is mounted, so a closed-window tray performed zero
// checks (37h of silence in update.log) and never retried a transient 404.
// While a window is open the renderer's 10-minute poll keeps this idle; it
// only fires when nothing has checked for a while, tray-only or otherwise.
let backgroundUpdateCheckRunning = false;
function startBackgroundUpdateChecks(): void {
  setInterval(() => {
    if (backgroundUpdateCheckRunning) return;
    if (!shouldBackgroundRecheck(lastUpdateCheckAt)) return;
    backgroundUpdateCheckRunning = true;
    // Outcome logging lives inside checkForUpdate; nothing to do with the
    // result here except release the guard.
    void checkForUpdate().finally(() => {
      backgroundUpdateCheckRunning = false;
    });
  }, BACKGROUND_UPDATE_CHECK_TICK_MS);
}

// One diagnostic line per process for a missing/unusable updater config, not
// one per 10-minute renderer poll (or background net tick).
const updateChannelState: UpdaterConfigState = {};

function currentUpdaterConfig() {
  const configPath = electronUpdaterConfigPath({
    isPackaged: app.isPackaged,
    resourcesPath: process.resourcesPath,
    appPath: app.getAppPath(),
  });
  return { configPath, status: probeUpdaterConfig(configPath) };
}

// The non-electron-updater check: npm registry first, GitHub Releases fallback.
async function checkForUpdateViaRegistry(current: string, now: number) {
  // Try npm registry first — unauthenticated, no practical rate limit.
  try {
    const npm = await fetchLatestFromNpm();
    if (npm.status === 200 && npm.version) {
      updateCache.lastChecked = now;
      return { available: cmpSemver(npm.version, current) > 0, current, latest: npm.version, lastChecked: now };
    }
  } catch {
    // Fall through to GitHub fallback below.
  }

  // Honour rate-limit reset time before hitting GitHub again.
  if (updateCache.rateLimitedUntil && now < updateCache.rateLimitedUntil) {
    const waitS = Math.ceil((updateCache.rateLimitedUntil - now) / 1000);
    return {
      available: false,
      current,
      lastChecked: updateCache.lastChecked,
      error: t('update:errorRateLimited', { seconds: waitS }),
    };
  }

  try {
    const res = await fetchLatestRelease();

    if (res.status === 304 && updateCache.lastBody) {
      updateCache.lastChecked = now;
      const release = JSON.parse(updateCache.lastBody);
      const latest = String(release.tag_name || '').replace(/^v/, '');
      return {
        available: Boolean(latest) && cmpSemver(latest, current) > 0,
        current,
        latest,
        lastChecked: now,
      };
    }

    if (res.status === 403) {
      updateCache.rateLimitedUntil = res.resetAt || now + 60_000;
      return {
        available: false,
        current,
        lastChecked: updateCache.lastChecked,
        error: t('update:errorGitHubRateLimit'),
      };
    }

    if (res.status !== 200 || !res.body) {
      return {
        available: false,
        current,
        lastChecked: updateCache.lastChecked,
        error: t('update:errorHttp', { status: res.status }),
      };
    }

    if (res.etag) updateCache.etag = res.etag;
    updateCache.lastBody = res.body;
    updateCache.lastChecked = now;

    const release = JSON.parse(res.body);
    if (!release.tag_name)
      return {
        available: false,
        current,
        lastChecked: now,
        error: t('update:errorNoReleaseTag'),
      };

    const latest = String(release.tag_name).replace(/^v/, '');
    return { available: cmpSemver(latest, current) > 0, current, latest, lastChecked: now };
  } catch (err) {
    return {
      available: false,
      current,
      lastChecked: updateCache.lastChecked,
      error: toUpdateErrorMessage(err),
    };
  }
}

async function checkForUpdate() {
  const now = Date.now();
  // Every path through here counts — renderer IPC and the background net
  // below — so the net can tell "checked recently" from "silent for hours".
  lastUpdateCheckAt = now;
  const current = app.getVersion().replace(/^v/, '');
  const { configPath, status } = currentUpdaterConfig();

  return runUpdateCheck({
    channel: UPDATE_CHANNEL,
    current,
    now,
    updaterConfigPath: configPath,
    updaterConfigReady: status === 'ready',
    checkElectronUpdater: async () => {
      const updater = await getAutoUpdater();
      const result = await updater.checkForUpdates();
      return { latest: result?.updateInfo?.version };
    },
    checkFallback: () => checkForUpdateViaRegistry(current, now),
    log: appendUpdateLog,
    state: updateChannelState,
    describeError: toUpdateErrorMessage,
    isTransient: isTransientUpdateError,
    isUpdaterConfigError,
  });
}

// IPC: check for a daemon update — independent of the app-bundle check above.
// The daemon runs the globally-installed `trace-mcp` package and can drift
// from the app's own version in either direction (TRA-686), so this reads the
// daemon's OWN version over /health rather than assuming it matches
// `app.getVersion()`.
ipcMain.handle('check-for-daemon-update', async () => checkForDaemonUpdate());

async function checkForDaemonUpdate() {
  const now = Date.now();
  let current: string | undefined;
  try {
    const health = await daemonApiClient.health();
    current = health.version?.replace(/^v/, '');
  } catch (err) {
    return { available: false, lastChecked: now, error: toUpdateErrorMessage(err) };
  }

  try {
    const npm = await fetchLatestFromNpm();
    if (npm.status === 200 && npm.version) {
      return evaluateDaemonUpdate(current, npm.version, now);
    }
    return {
      available: false,
      current,
      lastChecked: now,
      error: t('update:errorHttp', { status: npm.status }),
    };
  } catch (err) {
    return { available: false, current, lastChecked: now, error: toUpdateErrorMessage(err) };
  }
}

// IPC: apply update (runs npm update -g trace-mcp, which triggers postinstall → app update)

// Resolve npm binary path. GUI-launched Electron inherits a minimal env
// from launchd / Finder — process.env.PATH does not include nvm/Herd
// versions of npm. We scan the filesystem for known Node managers and
// system layouts; this covers the vast majority of macOS/Linux setups
// without invoking a subshell (which would otherwise be needed to source
// .zshrc / .bashrc).
let cachedNpmBin: string | null | undefined;
// Whether the npm-root disagreement has been logged this process. Both inputs
// are cached (`cachedNpmBin` / `cachedNpmRoot`), so it is a fixed property of
// the resolved npm — not something a 10-minute poll can change.
let loggedNpmRootMismatch = false;
function npmBinCandidates(): string[] {
  const home = os.homedir();
  const guesses: string[] = [
    // Homebrew (Apple Silicon and Intel)
    '/opt/homebrew/bin/npm',
    '/usr/local/bin/npm',
    // Linux system
    '/usr/bin/npm',
    // nvm convenience symlink
    path.join(home, '.nvm/current/bin/npm'),
    // Volta
    path.join(home, '.volta/bin/npm'),
    // pnpm-managed Node
    path.join(home, '.local/share/pnpm/npm'),
  ];
  // Scan latest version directories of common Node managers.
  const versionedBases = [
    // nvm
    path.join(home, '.nvm/versions/node'),
    // Herd
    path.join(home, 'Library/Application Support/Herd/config/nvm/versions/node'),
    // fnm
    path.join(home, 'Library/Application Support/fnm/node-versions'),
    path.join(home, '.local/share/fnm/node-versions'),
    // asdf
    path.join(home, '.asdf/installs/nodejs'),
  ];
  for (const base of versionedBases) {
    try {
      const versions = fs.readdirSync(base).sort().reverse();
      for (const v of versions) {
        guesses.push(path.join(base, v, 'bin', 'npm'));
        // asdf layout: <base>/<version>/.npm/bin/npm doesn't exist; skip.
      }
    } catch {
      /* dir absent — skip */
    }
  }
  return guesses;
}

/**
 * `<prefix>/lib/node_modules` for every global npm root we know how to find —
 * not just the one the resolved npm binary owns.
 *
 * Most come from `npmBinCandidates()`, but a runtime can ship a global root
 * whose npm binary we never look for (nothing resolves `npm` to it, so it was
 * never a candidate) and still be the root some client's PATH lands on. Those
 * are listed separately below.
 */
function globalRootCandidates(): string[] {
  const home = os.homedir();
  return [
    ...npmBinCandidates().map((npm) =>
      path.resolve(path.dirname(npm), '..', 'lib', 'node_modules'),
    ),
    // Bundled Node runtimes and prefix-style installs whose bin dir we do not
    // scan for npm, but which still hold their own global node_modules.
    path.join(home, '.hermes/node/lib/node_modules'),
    path.join(home, '.local/lib/node_modules'),
    '/usr/lib/node_modules',
  ];
}

/**
 * Global roots stuck on an older trace-mcp than the newest one on this machine.
 * `extraRoots` lets callers fold in a root we learned about at runtime (e.g.
 * `npm root -g`) that the static candidate scan would miss.
 */
function staleGlobalRoots(...extraRoots: (string | null | undefined)[]): GlobalInstall[] {
  return findStaleRoots(
    scanGlobalInstalls([...globalRootCandidates(), ...extraRoots]),
    cmpSemver,
  );
}

/**
 * The stale root MCP clients actually run out of, or null. A stale root nothing
 * resolves to changes nothing for the user, so it is not reported (TRA-377).
 */
function staleRootClientsUse(...extraRoots: (string | null | undefined)[]): GlobalInstall[] {
  const inUse = staleRootInUse(staleGlobalRoots(...extraRoots), readLauncherCliPath());
  return inUse ? [inUse] : [];
}

/**
 * Installed `.app` bundles when there is more than one, empty otherwise.
 *
 * The two conventional install directories plus whatever the location marker
 * records — the same set every other resolver of "where is the app" considers,
 * minus Spotlight, which needs a subprocess and adds nothing on the machines
 * this happens on. Empty on the normal single-install machine (TRA-692).
 */
function duplicateAppInstalls(): AppBundle[] {
  if (process.platform !== 'darwin') return [];
  const bundles = scanAppBundles(
    [
      path.join('/Applications', APP_BUNDLE_NAME),
      path.join(os.homedir(), 'Applications', APP_BUNDLE_NAME),
      readAppLocationMarker(),
    ],
    runningAppBundle(process.execPath),
  );
  return bundles.length > 1 ? bundles : [];
}

async function resolveNpmBin(): Promise<string | null> {
  if (cachedNpmBin !== undefined) return cachedNpmBin;
  const guesses = npmBinCandidates();
  // Prefer a node version that already has `trace-mcp` installed: when nvm
  // hosts multiple versions (e.g. v22 and v24) and only v22 has the global
  // package, picking the latest version's npm would install into a sibling
  // tree the user's PATH never resolves to — making the "successful" update
  // invisible. Sort npm candidates so any whose sibling `lib/node_modules/
  // trace-mcp` exists comes first.
  const hasTraceMcp = (npm: string): boolean => {
    try {
      // bin/npm → ../lib/node_modules/trace-mcp
      const root = path.resolve(path.dirname(npm), '..', 'lib', 'node_modules', 'trace-mcp');
      return fs.existsSync(root);
    } catch {
      return false;
    }
  };
  guesses.sort((a, b) => Number(hasTraceMcp(b)) - Number(hasTraceMcp(a)));
  for (const g of guesses) {
    if (fs.existsSync(g)) {
      cachedNpmBin = g;
      appendUpdateLog({ event: 'resolve-npm:scan-found', npmBin: g, hasTraceMcp: hasTraceMcp(g) });
      return g;
    }
  }
  appendUpdateLog({ event: 'resolve-npm:not-found', scanned: guesses });
  cachedNpmBin = null;
  return null;
}

// PATH that lets `env node` (used by npm postinstall shebangs) succeed: the
// dir containing the resolved npm binary always also contains `node`, so we
// prepend it. Without this, GUI-launched Electron's PATH is essentially just
// `/usr/bin:/bin` and shebanged scripts fail with `env: node: No such file
// or directory` even when npm itself runs.
function buildSpawnEnv(npmBin: string): NodeJS.ProcessEnv {
  const binDir = path.dirname(npmBin);
  const existingPath = process.env.PATH ?? '';
  return {
    ...process.env,
    PATH: existingPath ? `${binDir}${path.delimiter}${existingPath}` : binDir,
  };
}

/**
 * Global roots, in the order we trust them.
 *
 * `npm root -g` answers from npm's *config* (`prefix`, `.npmrc`, `NPM_CONFIG_*`),
 * which on a machine with several Node managers can point at a tree the binary
 * we invoke never writes to — one user had three different global roots, and
 * `readInstalledVersion` was reading a version from a root the install never
 * touched (TRA-357). So we also derive the root structurally from the invoked
 * binary (`bin/npm` → `../lib/node_modules`) and log any disagreement.
 */
async function resolveNpmRoots(): Promise<{ configRoot: string | null; binRoot: string | null }> {
  const npmBin = await resolveNpmBin();
  const configRoot = await resolveNpmRoot();
  const binRoot = npmBin
    ? path.resolve(path.dirname(npmBin), '..', 'lib', 'node_modules')
    : null;
  if (configRoot && binRoot && path.resolve(configRoot) !== binRoot) {
    // TRA-2104: this fired on every 10-minute poll (thousands of lines) while
    // describing a fixed property — both roots are cached. Once per process.
    if (!loggedNpmRootMismatch) {
      loggedNpmRootMismatch = true;
      appendUpdateLog({ event: 'npm-root:mismatch', npmBin, configRoot, binRoot });
    }
  }
  return { configRoot, binRoot };
}

// `npm root -g` is a subprocess, and the 10-minute update poll now asks for it
// too. It is a fixed property of the resolved npm binary, so resolve it once.
let cachedNpmRoot: string | null | undefined;
async function resolveNpmRoot(): Promise<string | null> {
  if (cachedNpmRoot !== undefined) return cachedNpmRoot;
  const npmBin = await resolveNpmBin();
  if (!npmBin) {
    cachedNpmRoot = null;
    return null;
  }
  cachedNpmRoot = await new Promise<string | null>((resolve) => {
    // execFile bypasses shell parsing — npmBin is a filesystem path that
    // could in theory contain a space or quote.
    execFile(
      npmBin,
      ['root', '-g'],
      { encoding: 'utf-8', timeout: 30_000, env: buildSpawnEnv(npmBin) },
      (err, stdout) => {
        if (err) {
          resolve(null);
          return;
        }
        const line = (stdout ?? '').trim().split('\n').pop()?.trim() ?? '';
        resolve(line || null);
      },
    );
  });
  return cachedNpmRoot;
}

function forceRemove(p: string): boolean {
  try {
    fs.rmSync(p, { recursive: true, force: true });
    return true;
  } catch (err) {
    console.error(`[trace-mcp] failed to remove ${p}:`, err);
    return false;
  }
}

// Remove any `.trace-mcp-<rand>` scratch directories npm left behind from a
// prior interrupted install — they cause ENOTEMPTY on the next rename-swap.
function cleanStaleScratchDirs(npmRoot: string): void {
  let entries: string[];
  try {
    entries = fs.readdirSync(npmRoot);
  } catch (err) {
    console.error(`[trace-mcp] cleanStaleScratchDirs: readdir ${npmRoot} failed:`, err);
    return;
  }
  for (const entry of entries) {
    if (entry.startsWith('.trace-mcp-')) forceRemove(path.join(npmRoot, entry));
  }
}

// Extract the rename source/dest from npm's failure output. Works for both
// `npm error` (v10+) and the legacy `npm ERR!` prefix.
function parseNpmRenamePaths(stderr: string): { src?: string; dest?: string } {
  const src = stderr.match(/^npm (?:error|ERR!) path (.+)$/m)?.[1]?.trim();
  const dest = stderr.match(/^npm (?:error|ERR!) dest (.+)$/m)?.[1]?.trim();
  return { src, dest };
}

function readVersionFromRoot(npmRoot: string | null): string | undefined {
  if (!npmRoot) return undefined;
  try {
    const pkg = JSON.parse(
      fs.readFileSync(path.join(npmRoot, 'trace-mcp', 'package.json'), 'utf-8'),
    );
    const v = String(pkg.version || '').replace(/^v/, '');
    return v || undefined;
  } catch {
    return undefined;
  }
}

/**
 * The version that actually landed on disk. Reads the config-reported root
 * first (that is where `npm install -g` writes), falling back to the root
 * derived from the invoked binary; disagreements are logged rather than
 * silently picked, because they mean the user's PATH may resolve to a
 * different trace-mcp than the one we just installed.
 */
function readInstalledVersion(roots: {
  configRoot: string | null;
  binRoot: string | null;
}): string | undefined {
  const fromConfig = readVersionFromRoot(roots.configRoot);
  const fromBin = readVersionFromRoot(roots.binRoot);
  if (fromConfig && fromBin && fromConfig !== fromBin) {
    appendUpdateLog({
      event: 'npm-root:version-mismatch',
      configRoot: roots.configRoot,
      configVersion: fromConfig,
      binRoot: roots.binRoot,
      binVersion: fromBin,
    });
  }
  return fromConfig ?? fromBin;
}

/**
 * Runs `npm install -g trace-mcp@latest --force` against a resolved npm
 * binary, with the ENOTEMPTY recovery retry and full audit logging.
 *
 * Shared by the app's own npm-fallback update path (Linux, which has no
 * packaged-app updater to hand off to) and the daemon update action — one
 * install mechanism, not two (TRA-686). Callers are responsible for
 * resolving `npmBin` first: what they do when it cannot be resolved differs
 * (the app path surfaces a plain error; the daemon path degrades to a
 * copyable command), so that decision stays with them.
 */
async function performNpmGlobalUpdate(npmBin: string): Promise<
  | { ok: true; installedVersion?: string; npmRoots: { configRoot: string | null; binRoot: string | null } }
  | { ok: false; error: string }
> {
  // `install --force` is the robust swap: it replaces the package directory
  // wholesale rather than relying on `update`'s rename dance, which breaks when
  // the prior install left trace-mcp in a partially-extracted state.
  // Execute the resolved npm binary directly with execFile (no shell) so we
  // don't depend on PATH and avoid command-line injection if npmBin contains
  // unusual characters.
  const npmArgs = ['install', '-g', 'trace-mcp@latest', '--force'];

  const npmRoots = await resolveNpmRoots();
  const npmRoot = npmRoots.configRoot;
  if (npmRoot) cleanStaleScratchDirs(npmRoot);

  // We are the running app, and we are the process spawning this install — so
  // the postinstall does not have to guess with pgrep whether a live bundle is
  // in its way. It guessed wrong once and replaced one (TRA-431).
  const spawnEnv = { ...buildSpawnEnv(npmBin), TRACE_MCP_APP_RUNNING: '1' };
  const runOnce = () =>
    new Promise<{ err?: Error; stderr: string; stdout: string; code?: number; signal?: string }>(
      (resolve) => {
        const child = execFile(
          npmBin,
          npmArgs,
          { encoding: 'utf-8', timeout: 600_000, maxBuffer: 16 * 1024 * 1024, env: spawnEnv },
          (err, stdout, stderr) => {
            resolve({
              err: err ?? undefined,
              stderr: stderr ?? '',
              stdout: stdout ?? '',
              code: child.exitCode ?? undefined,
              signal: child.signalCode ?? undefined,
            });
          },
        );
      },
    );

  appendUpdateLog({
    event: 'apply-update:start',
    cmd: `${npmBin} ${npmArgs.join(' ')}`,
    npmBin,
    npmRoot,
    shell: process.env.SHELL ?? null,
  });
  let result = await runOnce();
  appendUpdateLog({
    event: 'apply-update:attempt-1',
    code: result.code,
    signal: result.signal,
    errMessage: result.err?.message ?? null,
    stderr: result.stderr,
    stdout: result.stdout,
  });

  // ENOTEMPTY means the main `trace-mcp` dir or its scratch twin is in a
  // corrupt half-extracted state from a prior interrupted install. Parse the
  // rename paths directly from npm's error and nuke them before retrying —
  // this path works even when resolveNpmRoot() came back null (e.g. a
  // GUI-launched Electron whose login shell didn't put npm on PATH).
  const haystack = `${result.err?.message ?? ''}\n${result.stderr}`;
  if (result.err && /ENOTEMPTY/.test(haystack)) {
    const { src, dest } = parseNpmRenamePaths(haystack);
    const recoveredRoot = npmRoot ?? (src ? path.dirname(src) : dest ? path.dirname(dest) : null);
    appendUpdateLog({
      event: 'apply-update:enotempty-recovery',
      npmRoot,
      src,
      dest,
      recoveredRoot,
    });
    if (recoveredRoot) cleanStaleScratchDirs(recoveredRoot);
    if (src) forceRemove(src);
    if (dest) forceRemove(dest);
    if (recoveredRoot) forceRemove(path.join(recoveredRoot, 'trace-mcp'));
    result = await runOnce();
    appendUpdateLog({
      event: 'apply-update:attempt-2',
      code: result.code,
      signal: result.signal,
      errMessage: result.err?.message ?? null,
      stderr: result.stderr,
      stdout: result.stdout,
    });
  }

  if (result.err) {
    // Surface the most useful line from npm: prefer `npm error code`/
    // `npm error path` lines, fall back to the last few stderr lines. Always
    // tell the user where the full log lives.
    const stderrLines = result.stderr.trim().split('\n');
    const npmErrorLine = stderrLines.find((l) => /^npm (error|ERR!)/.test(l));
    const tail = stderrLines.slice(-5).join(' ').slice(-360);
    const summary = npmErrorLine || tail || result.err.message;
    appendUpdateLog({ event: 'apply-update:fail', summary });
    return {
      ok: false,
      error: `${summary}\n\n${t('update:errorFullLog', { path: updateLogPath() })}`,
    };
  }

  const installedVersion = readInstalledVersion(npmRoots);
  appendUpdateLog({
    event: 'apply-update:ok',
    installedVersion: installedVersion ?? null,
    npmRoot,
  });
  return { ok: true, installedVersion, npmRoots };
}

// The App and Daemon Update buttons both fall back to this same npm install
// when there is no electron-updater channel — sharing the in-flight run
// keeps a double-click (or one row's click racing the other's) from
// starting two `npm install -g` processes against the same global root.
const inFlightNpmUpdate: { current: ReturnType<typeof performNpmGlobalUpdate> | null } = {
  current: null,
};

ipcMain.handle('apply-update', async () => {
  if (UPDATE_CHANNEL === 'electron-updater') {
    const { configPath, status } = currentUpdaterConfig();
    if (status !== 'ready') {
      // Same one-time diagnostic the check path writes: a missing app-update.yml
      // is a configuration state, not a stack for the user to read.
      markUpdaterConfigUnavailable(updateChannelState, appendUpdateLog, {
        configPath,
        reason: status === 'missing' ? 'missing' : 'unusable',
      });
      return { ok: false, error: t('update:errorChannelNotConfigured') };
    }
    // No npm involvement: electron-updater downloads the artifact described by
    // the channel file (latest-mac.yml / latest.yml) and installs it on
    // quit/restart. Progress reaches the renderer over `update-progress`.
    try {
      const updater = await getAutoUpdater();
      // downloadUpdate() requires a check in this same process first.
      const check = await updater.checkForUpdates();
      const version = check?.updateInfo?.version?.replace(/^v/, '');
      downloadPercent = 0;
      await updater.downloadUpdate();
      updateDownloaded = true;
      downloadedVersion = version;
      appendUpdateLog({ event: 'apply-update:downloaded', version });
      return { ok: true, pending: true, version };
    } catch (err) {
      const summary = (err as Error)?.message ?? String(err);
      // A failed download leaves nothing behind: the next check starts clean
      // rather than parking the user in a state they cannot leave (TRA-431).
      downloadPercent = undefined;
      if (isUpdaterConfigError(err)) {
        markUpdaterConfigUnavailable(updateChannelState, appendUpdateLog, {
          configPath,
          reason: 'unusable',
          error: summary,
        });
        return { ok: false, error: t('update:errorChannelNotConfigured') };
      }
      appendUpdateLog({ event: 'apply-update:failed', summary });
      return { ok: false, error: `${summary}\n\n${t('update:errorFullLog', { path: updateLogPath() })}` };
    }
  }

  const npmBin = await resolveNpmBin();
  if (!npmBin) {
    const msg = t('update:errorNoNpmLooked');
    appendUpdateLog({ event: 'apply-update:no-npm' });
    return { ok: false, error: `${msg}\n\n${t('update:errorFullLog', { path: updateLogPath() })}` };
  }

  const result = await dedupeInFlight(inFlightNpmUpdate, () => performNpmGlobalUpdate(npmBin));
  if (!result.ok) return result;

  // `npm install -g` writes into exactly one global root. On a machine with
  // several (nvm + Herd + a bundled runtime), the rest keep whatever version
  // they last received — and nothing else here would ever say so. The log keeps
  // every stale root (they are all useful when diagnosing an update); only the
  // one MCP clients actually run is worth surfacing in the UI (TRA-377).
  const allStaleRoots = staleGlobalRoots(result.npmRoots.configRoot, result.npmRoots.binRoot);
  const staleRoots = staleRootInUse(allStaleRoots, readLauncherCliPath());

  // `pending: false` on purpose: this channel has no packaged app to restart
  // into, so `npm install -g` moved the CLI and nothing else.
  return {
    ok: true,
    pending: false,
    ...(staleRoots ? { staleRoots: [staleRoots] } : {}),
  };
});

// IPC: update the daemon specifically — same npm install as the app's own
// fallback path above, always available regardless of UPDATE_CHANNEL (the
// daemon is never installed via electron-updater), followed by a daemon
// restart through the existing lifecycle path so the new code takes over
// immediately rather than waiting for the next version-mismatch poll.
ipcMain.handle('apply-daemon-update', async () => {
  const npmBin = await resolveNpmBin();
  if (!npmBin) {
    appendUpdateLog({ event: 'apply-daemon-update:no-npm' });
    return daemonUpdateDegradeToCommand(t('update:errorNoNpm'));
  }

  // A resolvable npm on the machine is not evidence that npm owns what's
  // actually running — the daemon's control plane may be the app's own
  // bundled runtime instead (TRA-438: a DMG-only install adopts no npm and
  // points `launcher.env` at its own staged server). Only the launcher CLI
  // path says which install is real, so it — not "did resolveNpmBin() find
  // something" — is the gate: install only through a root that provably owns
  // it, or this silently creates/repoints a global npm install nobody asked
  // for.
  const npmRoots = await resolveNpmRoots();
  const cliPath = readLauncherCliPath();
  const npmOwnsRunningCli =
    cliPathOwnedByRoot(cliPath, npmRoots.configRoot) ||
    cliPathOwnedByRoot(cliPath, npmRoots.binRoot);
  if (!npmOwnsRunningCli) {
    appendUpdateLog({ event: 'apply-daemon-update:not-npm-owned', cliPath, npmRoots });
    return daemonUpdateDegradeToCommand(t('update:errorDaemonNotNpm'));
  }

  const result = await dedupeInFlight(inFlightNpmUpdate, () => performNpmGlobalUpdate(npmBin));
  if (!result.ok) return daemonUpdateDegradeToCommand(result.error);

  const restart = await restartDaemon();
  if (!restart.ok) {
    appendUpdateLog({ event: 'apply-daemon-update:restart-failed', error: restart.error });
    return {
      ok: false,
      error: t('update:errorInstalledRestartFailed', {
        version: result.installedVersion ?? t('update:versionLatest'),
        error: localizeDaemonCommandError(restart) ?? t('update:errorUnknown'),
      }),
    };
  }

  return { ok: true, version: result.installedVersion };
});

/**
 * What the renderer needs to know between "the download finished" and "the user
 * restarted": whether one is waiting, which version it is, and how far along a
 * download in flight is.
 *
 * All three live in this process. The staged-zip updater kept the same answer
 * in three files next to the `.app` (`.trace-mcp-pending.zip`, `-version`,
 * `.sha256`) plus a state file in `~/.trace-mcp`, and every one of them could
 * outlive the thing it described — a marker for a version already installed
 * produced a "Restart to install" banner that a restart could not clear
 * (TRA-431). Process state cannot go stale: a quit ends it, and
 * `autoInstallOnAppQuit` means the download the user paid for is applied by
 * that same quit.
 */
ipcMain.handle('check-pending-update', () => {
  if (UPDATE_CHANNEL !== 'electron-updater') return { pending: false };
  return {
    pending: updateDownloaded,
    version: downloadedVersion,
    ...(downloadPercent !== undefined && !updateDownloaded ? { percent: downloadPercent } : {}),
  };
});

// IPC: restart the app — into the downloaded update when there is one.
ipcMain.handle('restart-app', async () => {
  if (UPDATE_CHANNEL === 'electron-updater' && updateDownloaded) {
    const updater = await getAutoUpdater();
    // Installs the downloaded artifact and relaunches the new build itself.
    updater.quitAndInstall();
    return;
  }
  app.relaunch();
  app.exit(0);
});

// This is a tray app that keeps running when its window is closed, so the only
// ways users actually exit are the tray's "Quit" item and Cmd+Q — neither goes
// through the restart-app IPC above. `autoUpdater.autoInstallOnAppQuit` is what
// covers them: a download the user already paid for is applied by whichever
// exit happens first, with no before-quit hook of ours in the way.

// Register the renderer scheme before `ready` so first load is already
// privileged; serve it once the app is ready.
registerAppScheme();
ipcMain.handle('daemon:token', () => ensureDaemonToken());

app.whenReady().then(() => {
  serveAppProtocol(path.join(__dirname, '..', 'renderer'));
  // TRA-2104: without lifecycle markers a silent update.log is ambiguous
  // between "tray was closed" and "bundle died". This pairs with `tray:stop`
  // on before-quit below.
  appendUpdateLog({
    event: 'tray:start',
    version: app.getVersion(),
    platform: process.platform,
    channel: UPDATE_CHANNEL,
  });
  // macOS: set custom dock icon so it's ready when the window shows.
  if (process.platform === 'darwin' && fs.existsSync(dockIconPath)) {
    app.dock?.setIcon(nativeImage.createFromPath(dockIconPath));
  }
  // The application menu carries every accelerator the app answers to —
  // install it before the first window so ⌘, / ⌘R / ⌘1 work on first paint.
  registerAppMenu();
  // Before the first window: its NSVisualEffectView and its backgroundColor are
  // both read from nativeTheme at construction, so the app's Appearance choice
  // has to reach the native layer first or the window opens in the wrong one.
  restoreAppearance();
  // Install/repair the daemon before the tray's watchdog starts poking at it:
  // on a DMG-only machine there is nothing to poke yet, and the watchdog's
  // "restart" would have nothing to restart (TRA-438). Not awaited — the
  // window opens while setup runs, and the renderer follows `daemon:setup-state`.
  void runDaemonSetup();
  createTray();
  // TRA-2104: the renderer's 10-minute poll only runs while a window is
  // mounted — this is what keeps checking (and retrying transient 404s) for
  // a tray with no open window.
  startBackgroundUpdateChecks();
  // Open the main window straight away — the tray remains for background control.
  // Users who close the window still have the tray; users who quit via ⌘Q shut down.
  showMenuWindow();
});

// macOS: when the user clicks the dock icon after closing all windows, re-open.
app.on('activate', () => {
  showMenuWindow();
});

// TRA-2104: pairs with `tray:start` above — "closed by the user" vs "died
// silently" is otherwise unreadable in update.log. Sync append, safe here.
app.on('before-quit', () => {
  appendUpdateLog({ event: 'tray:stop', version: app.getVersion() });
});

// GPU process crash recovery — log and continue (Chromium auto-restarts GPU process)
app.on('child-process-gone', (_event, details) => {
  console.error(
    `[trace-mcp] child process gone: type=${details.type} reason=${details.reason} exitCode=${details.exitCode}`,
  );
  // GPU process crashes are recoverable — Chromium restarts it automatically.
  // Only quit if it's a repeated crash (reason=crashed means it was killed, not clean exit).
  // For utility/network service crashes, Chromium also handles restart internally.
});

app.on('render-process-gone', (_event, _webContents, details) => {
  console.error(`[trace-mcp] renderer gone: reason=${details.reason} exitCode=${details.exitCode}`);
  // Don't quit — windows handle their own recovery via webContents.reload()
});

app.on('window-all-closed', () => {
  // Keep running in tray even if all windows are closed
});
