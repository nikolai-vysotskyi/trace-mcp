import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { t } from '../i18n';
import { daemonFetch } from '../daemon-fetch';
import { Icon } from '../lattice/icons';
import { Badge, Button, Card, StatusDot } from '../lattice/ui';
import {
  type DetectedMcpClient,
  MCP_CLIENT_DISPLAY_NAMES,
} from '../../shared/mcp-detector-types';
import { addRecentProject } from '../recent-projects';
import type { McpClientPickup } from '../../shared/mcp-detector-registry';

export type WizardStep = 'daemon' | 'clients' | 'project' | 'complete';

export interface SetupWizardProps {
  onClose: () => void;
  initialStep?: WizardStep;
}

export const ONBOARDING_KEY = 'trace-mcp.onboarded.v1';

export function isOnboardingDone(): boolean {
  try {
    return localStorage.getItem(ONBOARDING_KEY) === '1';
  } catch {
    return false;
  }
}

interface ClientRowState {
  client: DetectedMcpClient;
  selected: boolean;
  connected: boolean;
  /** Why the last Connect attempt failed for this client, if it did. */
  error?: string;
  pickup?: McpClientPickup;
}

const pickupKeys = {
  'reload-window': 'pickupReloadWindow',
  'restart-session': 'pickupRestartSession',
  'restart-app': 'pickupRestartApp',
} as const;

/** The app's own local daemon, same address every other screen uses. */
const BASE = 'http://127.0.0.1:3741';

export function SetupWizard({ onClose, initialStep }: SetupWizardProps) {
  useTranslation('guard');
  /* TRA-1698 redirect strings live in the clients catalogue — the wizard
     borrows them instead of duplicating the copy in guard. */
  const { t: tClients } = useTranslation('clients');
  const [step, setStep] = useState<WizardStep>(initialStep ?? 'daemon');
  const [daemonState, setDaemonState] = useState<{
    phase: 'idle' | 'installing' | 'ready' | 'failed';
    message?: string;
  }>({ phase: 'idle' });

  const [clients, setClients] = useState<ClientRowState[]>([]);
  const [clientsLoading, setClientsLoading] = useState(false);
  const [clientsConnecting, setClientsConnecting] = useState(false);
  const pickupHint = (row: ClientRowState) =>
    row.pickup && row.pickup !== 'hot-reload'
      ? tClients(pickupKeys[row.pickup], { client: MCP_CLIENT_DISPLAY_NAMES[row.client.name] })
      : null;
  /**
   * TRA-1698: the wizard used to finish with every row "Connected" while the
   * value loop stayed open (no redirect hook — installable only by terminal).
   * `missing` offers the same one-click fix as the Clients screen;
   * `unknown` (older daemon, no Claude-family client) shows nothing rather
   * than a claim we never checked.
   */
  const [redirectState, setRedirectState] = useState<'unknown' | 'active' | 'missing'>('unknown');
  const [redirectBusy, setRedirectBusy] = useState(false);
  const [redirectError, setRedirectError] = useState<string | null>(null);

  const [guessedProject, setGuessedProject] = useState<{ path: string; name: string } | null>(null);
  const [selectedProject, setSelectedProject] = useState<string | null>(null);
  const [indexing, setIndexing] = useState(false);
  const [projectError, setProjectError] = useState<string | null>(null);

  const titleId = useId();
  const bodyId = useId();
  const panelRef = useRef<HTMLDivElement>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const dismissAndPersist = useCallback(() => {
    try {
      localStorage.setItem(ONBOARDING_KEY, '1');
    } catch {
      /* ignore */
    }
    onCloseRef.current();
  }, []);

  // ── Step 1: Daemon setup check ──────────────────────────────────────────
  useEffect(() => {
    if (initialStep) return;
    let cancelled = false;

    const checkDaemon = async () => {
      if (window.electronAPI?.daemonSetupState) {
        const state = await window.electronAPI.daemonSetupState();
        if (cancelled) return;
        // A busy daemon is an installed daemon — the wizard's question is
        // whether one exists, not whether it is idle right now (TRA-939).
        if (state?.phase === 'ready' || state?.phase === 'unresponsive') {
          setDaemonState({ phase: 'ready' });
          setStep('clients');
          return;
        }
        if (state?.phase === 'installing') {
          setDaemonState({ phase: 'installing' });
          return;
        }
        if (state?.phase === 'failed') {
          setDaemonState({ phase: 'failed', message: state.message });
          return;
        }
      }

      // Check OS daemon process alive as fallback
      const alive = await window.electronAPI?.daemonProcessAlive?.();
      if (cancelled) return;
      if (alive) {
        setDaemonState({ phase: 'ready' });
        setStep('clients');
      } else {
        setDaemonState({ phase: 'ready' });
        setStep('clients');
      }
    };

    checkDaemon();

    // Listen for live daemon setup state updates
    const unsubscribe = window.electronAPI?.onDaemonSetupState?.((state) => {
      if (cancelled) return;
      if (state.phase === 'ready' || state.phase === 'unresponsive') {
        setDaemonState({ phase: 'ready' });
        setStep('clients');
      } else if (state.phase === 'installing') {
        setDaemonState({ phase: 'installing' });
      } else if (state.phase === 'failed') {
        setDaemonState({ phase: 'failed', message: state.message });
      }
    });

    return () => {
      cancelled = true;
      unsubscribe?.();
    };
  }, [initialStep]);

  // ── Step 2: Detect MCP Clients ──────────────────────────────────────────
  useEffect(() => {
    if (step !== 'clients') return;
    let cancelled = false;

    const loadClients = async () => {
      setClientsLoading(true);
      try {
        const detected = (await window.electronAPI?.detectMcpClients()) ?? [];
        if (cancelled) return;
        // Group by unique name
        const unique = new Map<string, DetectedMcpClient>();
        for (const c of detected) {
          if (!unique.has(c.name)) {
            unique.set(c.name, c as DetectedMcpClient);
          }
        }

        const rows: ClientRowState[] = Array.from(unique.values()).map((c) => ({
          client: c,
          // Pre-checked by default for any detected client
          selected: true,
          connected: c.hasTraceMcp,
        }));
        setClients(rows);
        // TRA-1698: read the redirect state alongside the entries, so the
        // wizard never reports "Connected" while the loop is open.
        try {
          const rich = await window.electronAPI?.getMcpClientStatuses?.('global');
          if (!cancelled && rich?.ok && rich.statuses) {
            const hooks = rich.statuses.map((s) => s.hook);
            if (hooks.includes('missing')) setRedirectState('missing');
            else if (hooks.includes('active')) setRedirectState('active');
            else setRedirectState('unknown');
          }
        } catch {
          if (!cancelled) setRedirectState('unknown');
        }
      } catch {
        if (!cancelled) setClients([]);
      } finally {
        if (!cancelled) setClientsLoading(false);
      }
    };

    loadClients();
    return () => {
      cancelled = true;
    };
  }, [step]);

  // ── Step 3: Guess First Project ────────────────────────────────────────
  useEffect(() => {
    if (step !== 'project') return;
    let cancelled = false;

    const guess = async () => {
      try {
        const result = await window.electronAPI?.guessFirstProject();
        if (cancelled) return;
        if (result) {
          setGuessedProject(result);
          setSelectedProject(result.path);
        }
      } catch {
        /* ignore */
      }
    };

    guess();
    return () => {
      cancelled = true;
    };
  }, [step]);

  // ── Focus Restoration ───────────────────────────────────────────────────
  // The wizard traps focus while it is open, so on dismissal it has to hand
  // focus back to whatever opened it — the "Run setup wizard" button in
  // Settings — instead of dropping it on document.body. Captured during the
  // first render, since by the time effects run the sheet's own autoFocus has
  // already taken focus away from the opener.
  const openerRef = useRef<HTMLElement | null>(null);
  if (openerRef.current === null) {
    openerRef.current = document.activeElement as HTMLElement | null;
  }
  useEffect(
    () => () => {
      const opener = openerRef.current;
      if (opener?.isConnected) opener.focus?.();
    },
    [],
  );

  // ── Keyboard Trapping & Escape Dismissal ────────────────────────────────
  const dismissable = !clientsConnecting && !indexing;

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        if (!dismissable) return;
        e.preventDefault();
        dismissAndPersist();
        return;
      }
      if (e.key !== 'Tab') return;
      const panel = panelRef.current;
      if (!panel) return;
      const focusables = [
        ...panel.querySelectorAll<HTMLElement>(
          'button:not(:disabled), [href], input:not(:disabled), select, textarea, [tabindex]:not([tabindex="-1"])',
        ),
      ];
      if (focusables.length === 0) return;
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      const active = document.activeElement as HTMLElement | null;
      if (!active || !panel.contains(active)) {
        e.preventDefault();
        first.focus();
        return;
      }
      if (e.shiftKey && active === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && active === last) {
        e.preventDefault();
        first.focus();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [dismissable, dismissAndPersist]);

  // ── Actions ─────────────────────────────────────────────────────────────
  const toggleClient = (name: string) => {
    setClients((prev) =>
      prev.map((r) => (r.client.name === name ? { ...r, selected: !r.selected } : r)),
    );
  };

  const handleConnectClients = async () => {
    const selectedClients = clients.filter((r) => r.selected);
    if (selectedClients.length === 0) {
      setStep('project');
      return;
    }

    setClientsConnecting(true);
    // Per-client outcome. A client the CLI could not configure has to say so
    // and keep the user on this step — reporting a write that never happened
    // as "Connected" is the one thing this screen must never do.
    const outcome = new Map<string, { error?: string; pickup?: McpClientPickup }>();
    try {
      for (const row of selectedClients) {
        // Skip manual-only clients (warp, jetbrains-ai) from auto-write
        if (row.client.name === 'warp' || row.client.name === 'jetbrains-ai') continue;
        const level = row.client.name.startsWith('claude') ? 'max' : 'base';
        try {
          const result = await window.electronAPI?.configureMcpClient(row.client.name, level);
          outcome.set(row.client.name, result?.ok
            ? { pickup: result.pickup }
            : { error: result?.error ?? t('guard:unknownError') });
        } catch (err) {
          outcome.set(row.client.name, { error: String(err) });
        }
      }
    } finally {
      setClients((prev) =>
        prev.map((r) => {
          const result = outcome.get(r.client.name);
          if (!result) return r;
          return { ...r, connected: !result.error, error: result.error, pickup: result.pickup ?? r.pickup };
        }),
      );
      setClientsConnecting(false);
      if (![...outcome.values()].some((result) => result.error)) setStep('project');
    }
  };

  /* TRA-1698: the same one-click redirect fix as the Clients screen — the
     wizard must not finish on "Connected" with the loop open. After the
     install the state is re-derived from the probe, never assumed: an
     unverified install that can't be re-read lands on `unknown` (shows
     nothing) rather than a confirmation we never checked. */
  const handleEnableRedirect = async () => {
    const install = window.electronAPI?.installRedirectHook;
    if (!install) {
      setRedirectError(tClients('redirectFailed'));
      return;
    }
    setRedirectBusy(true);
    setRedirectError(null);
    try {
      const result = await install();
      if (!result?.ok) {
        setRedirectError(result?.error ?? tClients('redirectFailed'));
        return;
      }
      try {
        const rich = await window.electronAPI?.getMcpClientStatuses?.('global');
        if (rich?.ok && rich.statuses) {
          const hooks = rich.statuses.map((s) => s.hook);
          if (hooks.includes('missing')) setRedirectState('missing');
          else if (hooks.includes('active')) setRedirectState('active');
          else setRedirectState('unknown');
        } else {
          setRedirectState('unknown');
        }
      } catch {
        setRedirectState('unknown');
      }
    } catch (err) {
      setRedirectError(err instanceof Error ? err.message : tClients('redirectFailed'));
    } finally {
      setRedirectBusy(false);
    }
  };

  const handleSelectFolder = async () => {
    const folder = await window.electronAPI?.selectFolder();
    if (folder) {
      const parts = folder.split(/[/\\]/);
      const name = parts[parts.length - 1] || folder;
      setGuessedProject({ path: folder, name });
      setSelectedProject(folder);
    }
  };

  const handleIndexProject = async () => {
    if (!selectedProject) {
      setStep('complete');
      return;
    }
    setIndexing(true);
    setProjectError(null);
    try {
      // Registering with the daemon is what actually indexes the directory.
      // Opening a tab only renders a view of a project the daemon may never
      // have heard of, which is how the wizard used to finish on a clean DMG
      // install with nothing indexed.
      const res = await daemonFetch(`${BASE}/api/projects`, { // nosemgrep: typescript.react.security.react-insecure-request.react-insecure-request -- BASE is the app's own local daemon (127.0.0.1), not a remote endpoint.
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ root: selectedProject }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      addRecentProject(selectedProject);
      await window.electronAPI?.openProjectTab(selectedProject);
    } catch (err) {
      setProjectError(String(err));
      setIndexing(false);
      return;
    }
    setIndexing(false);
    dismissAndPersist();
  };

  const handleRetryDaemon = async () => {
    setDaemonState({ phase: 'installing' });
    try {
      const result = await window.electronAPI?.retryDaemonSetup?.();
      if (result?.phase === 'ready' || result?.phase === 'unresponsive') {
        setDaemonState({ phase: 'ready' });
        setStep('clients');
      } else if (result?.phase === 'failed') {
        setDaemonState({ phase: 'failed', message: result.message });
      }
    } catch (err) {
      setDaemonState({ phase: 'failed', message: String(err) });
    }
  };

  // ── Render Content per Step ─────────────────────────────────────────────
  let title = t('guard:wizard.welcomeTitle');
  let body: React.ReactNode = null;

  if (step === 'daemon') {
    title = t('guard:wizard.daemon.title');
    body = (
      <div className="flex flex-col gap-4">
        {daemonState.phase === 'installing' && (
          <div className="flex flex-col gap-3 py-2">
            <div className="flex items-center gap-2.5">
              <StatusDot tone="blue" pulse />
              <span className="text-[13px] leading-4" style={{ color: 'var(--label)' }}>
                {t('guard:wizard.daemon.installing')}
              </span>
            </div>
            <div
              className="w-full h-1.5 rounded-full overflow-hidden"
              style={{ background: 'var(--surface-sunken)' }}
              role="progressbar"
              aria-label={t('guard:wizard.daemon.installing')}
            >
              <div
                className="h-full rounded-full animate-pulse"
                style={{ width: '70%', background: 'var(--accent-fill)' }}
              />
            </div>
          </div>
        )}

        {daemonState.phase === 'failed' && (
          <div className="flex flex-col gap-3 py-2">
            <div className="flex items-center gap-2" style={{ color: 'var(--status-red)' }}>
              <Icon name="warning" size={16} />
              <span className="text-[13px] leading-4 font-medium">
                {t('guard:wizard.daemon.failed')}
              </span>
            </div>
            {daemonState.message && (
              <p className="text-[12px] leading-4" style={{ color: 'var(--label-secondary)', margin: 0 }}>
                {daemonState.message}
              </p>
            )}
            <div className="lx-sheet-actions mt-2">
              <Button size="large" onClick={dismissAndPersist}>
                {t('guard:wizard.skip')}
              </Button>
              <Button autoFocus size="large" variant="prominent" onClick={handleRetryDaemon}>
                {t('guard:wizard.daemon.retry')}
              </Button>
            </div>
          </div>
        )}

        {daemonState.phase === 'ready' && (
          <div className="flex flex-col gap-4 py-2">
            <div className="flex items-center gap-2.5">
              <StatusDot tone="green" />
              <span className="text-[13px] leading-4" style={{ color: 'var(--label)' }}>
                {t('guard:wizard.daemon.ready')}
              </span>
            </div>
            <div className="lx-sheet-actions">
              <Button autoFocus size="large" variant="prominent" onClick={() => setStep('clients')}>
                {t('guard:wizard.continue')}
              </Button>
            </div>
          </div>
        )}
      </div>
    );
  } else if (step === 'clients') {
    title = t('guard:wizard.clients.title');
    body = (
      /* The list is the one thing here without a ceiling — fifteen detected
         clients is 600px of rows — so it is the one that scrolls, and the
         subtitle and the two buttons stay where they are (TRA-794). `min-h-0`
         on every link of the chain, or a flex item refuses to shrink below its
         content and the sheet grows past the window again. */
      <div className="flex flex-col gap-4 flex-1 min-h-0">
        <p className="lx-sheet-text" style={{ margin: 0 }}>
          {t('guard:wizard.clients.subtitle')}
        </p>

        {clientsLoading ? (
          <div className="py-6 flex items-center justify-center gap-2">
            <StatusDot tone="blue" pulse />
            <span className="text-[13px] leading-4" style={{ color: 'var(--label-secondary)' }}>
              {t('guard:wizard.clients.connecting')}
            </span>
          </div>
        ) : clients.length === 0 ? (
          <p className="text-[13px] leading-5 py-3" style={{ color: 'var(--label-secondary)', margin: 0 }}>
            {t('guard:wizard.clients.none')}
          </p>
        ) : (
          <Card className="flex flex-col min-h-0">
            <div className="flex flex-col divide-y divide-[var(--separator)] min-h-0 overflow-y-auto">
              {clients.map((row) => {
                const displayName = MCP_CLIENT_DISPLAY_NAMES[row.client.name] ?? row.client.name;
                const isManual = row.client.name === 'warp' || row.client.name === 'jetbrains-ai';

                return (
                  <label
                    key={row.client.name}
                    className="flex items-start gap-3 p-3 cursor-pointer select-none hover:bg-[var(--surface-sunken)] transition-colors"
                  >
                    <input
                      type="checkbox"
                      checked={row.selected}
                      onChange={() => toggleClient(row.client.name)}
                      className="mt-0.5 rounded cursor-pointer accent-[var(--accent-fill)]"
                      style={{ width: 16, height: 16 }}
                      aria-label={displayName}
                    />
                    <div className="flex-1 min-w-0 flex flex-col gap-0.5">
                      <div className="flex items-center gap-2">
                        <span className="text-[13px] leading-4 font-medium" style={{ color: 'var(--label)' }}>
                          {displayName}
                        </span>
                        {row.connected && (
                          <Badge tone="green">{t('guard:wizard.clients.connected')}</Badge>
                        )}
                        {isManual && (
                          <Badge tone="orange">{t('guard:wizard.clients.manualNote')}</Badge>
                        )}
                      </div>
                      <div className="text-[11px] leading-[14px] font-mono truncate" style={{ color: 'var(--label-secondary)' }}>
                        {row.client.configPath}
                      </div>
                      {row.error && (
                        <div
                          className="text-[11px] leading-[14px]"
                          style={{ color: 'var(--status-red)' }}
                          role="alert"
                        >
                          {row.error}
                        </div>
                      )}
                      {row.pickup && (
                        <span className="text-[11px] leading-[14px]" style={{ color: 'var(--label-secondary)' }}>
                          {pickupHint(row)}
                        </span>
                      )}
                    </div>
                  </label>
                );
              })}
            </div>
          </Card>
        )}

        {clients.some((r) => r.error) && (
          <p className="text-[12px] leading-4" style={{ color: 'var(--status-red)', margin: 0 }}>
            {t('guard:wizard.clients.failed')}
          </p>
        )}

        {/* TRA-1698: without the redirect, "Connected" above means the entry
            is there while agents keep reading files directly. */}
        {(redirectState === 'missing' || redirectError) && (
          <Card>
            <div className="flex items-center gap-2.5 p-3">
              <StatusDot tone={redirectError ? 'red' : 'orange'} />
              <div className="flex-1 min-w-0 flex flex-col gap-0.5">
                <span className="text-[13px] leading-4" style={{ color: 'var(--label)' }}>
                  {tClients('hookMissing')}
                </span>
                <span
                  className="text-[11px] leading-[14px]"
                  style={{ color: redirectError ? 'var(--status-red)' : 'var(--label-secondary)' }}
                >
                  {redirectError ?? tClients('hookMissingHint')}
                </span>
              </div>
              {redirectState === 'missing' && (
                <Button size="small" disabled={redirectBusy} onClick={handleEnableRedirect}>
                  {redirectBusy ? tClients('enablingRedirect') : tClients('enableRedirect')}
                </Button>
              )}
            </div>
          </Card>
        )}
        {redirectState === 'active' && (
          <div className="flex items-center gap-1.5 px-1">
            <StatusDot tone="green" />
            <span className="text-[12px] leading-4" style={{ color: 'var(--label-secondary)' }}>
              {tClients('hookActive')}
            </span>
          </div>
        )}

        <div className="lx-sheet-actions">
          <Button size="large" onClick={dismissAndPersist}>
            {t('guard:wizard.skip')}
          </Button>
          <Button
            autoFocus
            size="large"
            variant="prominent"
            disabled={clientsConnecting}
            onClick={handleConnectClients}
          >
            {clientsConnecting ? t('guard:wizard.clients.connecting') : t('guard:wizard.clients.connect')}
          </Button>
        </div>
      </div>
    );
  } else if (step === 'project') {
    title = t('guard:wizard.project.title');
    body = (
      <div className="flex flex-col gap-4">
        <p className="lx-sheet-text" style={{ margin: 0 }}>
          {t('guard:wizard.project.subtitle')}
        </p>
        {clients.map((row) => {
          const hint = pickupHint(row);
          return hint ? <p key={row.client.name} className="lx-sheet-text" style={{ margin: 0 }}>{hint}</p> : null;
        })}

        {guessedProject ? (
          <Card>
            <div className="flex items-center justify-between gap-3 p-3.5">
              <div className="flex items-center gap-3 min-w-0 flex-1">
                <Icon name="folder" size={24} className="text-[var(--accent-fill)] shrink-0" />
                <div className="flex flex-col min-w-0 flex-1">
                  <div className="text-[13px] leading-4 font-medium truncate" style={{ color: 'var(--label)' }}>
                    {guessedProject.name}
                  </div>
                  <div className="text-[11px] leading-[14px] font-mono truncate" style={{ color: 'var(--label-secondary)' }}>
                    {guessedProject.path}
                  </div>
                </div>
              </div>
              <Button size="small" onClick={handleSelectFolder}>
                {t('guard:wizard.project.changeFolder')}
              </Button>
            </div>
          </Card>
        ) : (
          <Card>
            <div className="flex flex-col items-center justify-center gap-3 p-6 text-center">
              <Icon name="folder_open" size={32} className="text-[var(--label-secondary)]" />
              <p className="text-[13px] leading-4" style={{ color: 'var(--label-secondary)', margin: 0 }}>
                {t('guard:wizard.project.noFolder')}
              </p>
              <Button onClick={handleSelectFolder}>
                {t('guard:wizard.project.chooseFolder')}
              </Button>
            </div>
          </Card>
        )}

        {projectError && (
          <p className="text-[12px] leading-4" style={{ color: 'var(--status-red)', margin: 0 }} role="alert">
            {t('guard:wizard.project.failed')} {projectError}
          </p>
        )}

        <div className="lx-sheet-actions">
          <Button size="large" onClick={dismissAndPersist}>
            {t('guard:wizard.skip')}
          </Button>
          <Button
            autoFocus
            size="large"
            variant="prominent"
            disabled={indexing || !selectedProject}
            onClick={handleIndexProject}
          >
            {indexing ? t('guard:wizard.project.indexing') : t('guard:wizard.project.index')}
          </Button>
        </div>
      </div>
    );
  } else if (step === 'complete') {
    title = t('guard:wizard.complete.title');
    const connectedCount = clients.filter((c) => c.connected || c.selected).length;

    body = (
      <div className="flex flex-col gap-4">
        <p className="lx-sheet-text" style={{ margin: 0 }}>
          {t('guard:wizard.complete.subtitle')}
        </p>

        <Card>
          <div className="flex flex-col divide-y divide-[var(--separator)]">
            <div className="flex items-center justify-between p-3">
              <span className="text-[13px] leading-4" style={{ color: 'var(--label)' }}>
                {t('guard:wizard.complete.daemon')}
              </span>
              <div className="flex items-center gap-1.5">
                <StatusDot tone="green" />
                <span className="text-[12px] leading-4" style={{ color: 'var(--label-secondary)' }}>
                  {t('guard:health.ok')}
                </span>
              </div>
            </div>
            <div className="flex items-center justify-between p-3">
              <span className="text-[13px] leading-4" style={{ color: 'var(--label)' }}>
                {t('guard:wizard.complete.clients')}
              </span>
              <Badge tone="blue">{connectedCount}</Badge>
            </div>
            {selectedProject && (
              <div className="flex items-center justify-between p-3">
                <span className="text-[13px] leading-4" style={{ color: 'var(--label)' }}>
                  {t('guard:wizard.complete.project')}
                </span>
                <span className="text-[12px] leading-4 font-mono truncate max-w-[200px]" style={{ color: 'var(--label-secondary)' }}>
                  {guessedProject?.name ?? selectedProject}
                </span>
              </div>
            )}
          </div>
        </Card>

        <div className="lx-sheet-actions">
          <Button autoFocus size="large" variant="prominent" onClick={dismissAndPersist}>
            {t('guard:wizard.finish')}
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="lx-sheet-scrim" onClick={dismissable ? dismissAndPersist : undefined}>
      <div
        ref={panelRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={bodyId}
        className="lx-sheet"
        onClick={(e) => e.stopPropagation()}
      >
        <h2 id={titleId} className="lx-sheet-title">
          {title}
        </h2>
        <div id={bodyId} className="lx-sheet-body">
          {body}
        </div>
      </div>
    </div>
  );
}
