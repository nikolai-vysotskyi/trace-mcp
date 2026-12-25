import { useCallback, useEffect, useRef, useState } from 'react';

import { BASE, DAEMON_FETCH_TIMEOUT_MS, daemonFetch } from '../daemon-fetch';
import { t } from '../i18n';
import { useDocumentVisible } from './useDocumentVisible';

// ── Types (mirrored from api-client.ts — renderer can't import main process modules) ──

export interface ProjectInfo {
  root: string;
  status: string;
  error?: string;
  /** Non-fatal preflight warning (above advisory default, under hard cap). */
  warning?: string;
}

export interface ProgressSnapshot {
  phase: string;
  current: number;
  total: number;
  percent: number;
}

export interface ProjectState extends ProjectInfo {
  progress?: ProgressSnapshot;
}

/**
 * Raw `project_status.progress` payload from the daemon: one entry per
 * pipeline, not the flat `ProgressSnapshot` the UI renders.
 * Source of truth: `ProgressSnapshot` in `src/progress.ts`.
 */
export interface DaemonProgress {
  indexing?: DaemonPipelineProgress;
  summarization?: DaemonPipelineProgress;
  embedding?: DaemonPipelineProgress;
}

export interface DaemonPipelineProgress {
  phase: string;
  processed: number;
  total: number;
  percentage: number | null;
  elapsedMs: number;
}

const PIPELINES = ['indexing', 'summarization', 'embedding'] as const;

/**
 * Flatten the daemon's per-pipeline progress onto the single bar the UI
 * shows: the first pipeline that is actually running, or `undefined` when
 * none is — an idle project must render no bar and no phase label.
 */
export function toProgressSnapshot(raw: DaemonProgress | undefined): ProgressSnapshot | undefined {
  for (const name of PIPELINES) {
    const p = raw?.[name];
    if (p?.phase !== 'running') continue;
    return {
      phase: name,
      current: p.processed ?? 0,
      total: p.total ?? 0,
      percent: typeof p.percentage === 'number' ? p.percentage : 0,
    };
  }
  return undefined;
}

export interface ClientInfo {
  id: string;
  name?: string;
  transport: string;
  project?: string;
  connectedAt: string;
  lastSeen: string;
}

export interface DaemonInfo {
  port: number;
  host: string;
  log_path: string;
  uptime: number;
  pid: number;
}

export interface SettingsData {
  logLevel: string;
  [key: string]: unknown;
}

export interface SettingsState {
  settings: SettingsData;
  path: string;
  /** Per-project override paths (`settings.projects` keys) whose folder no
   *  longer exists on disk — TRA-1054, same rule as the project registry. */
  staleProjectPaths: string[];
  daemon: DaemonInfo;
}

type SSEEvent =
  | {
      type: 'project_status';
      project: string;
      status: string;
      error?: string;
      /** Nested per-pipeline shape from the daemon — see DaemonProgress. */
      progress?: DaemonProgress;
    }
  | {
      type: 'indexing_progress';
      project: string;
      phase: string;
      current?: number;
      processed?: number;
      total: number;
    }
  | { type: 'indexing_done'; project: string }
  | { type: 'client_connect'; clientId: string; transport: string; project?: string; name?: string }
  | { type: 'client_update'; clientId: string; project?: string; name?: string }
  | { type: 'client_disconnect'; clientId: string; project?: string }
  // R09 v2 — pipeline-lifecycle events. Source of truth: DaemonEvent
  // union in src/cli.ts. Keep these shapes in sync.
  | { type: 'reindex_started'; project: string; pipeline: string; total_files?: number }
  | {
      type: 'reindex_completed';
      project: string;
      pipeline: string;
      duration_ms: number;
      summary?: Record<string, unknown>;
    }
  | { type: 'reindex_errored'; project: string; pipeline: string; message: string }
  | { type: 'embed_started'; project: string; total?: number }
  | { type: 'embed_progress'; project: string; processed: number; total: number }
  | { type: 'embed_completed'; project: string; duration_ms: number; embedded: number }
  | {
      type: 'snapshot_created';
      project: string;
      name: string;
      summary?: Record<string, unknown>;
    };

// ── Constants ──────────────────────────────────────────────────────────

/* Re-exported for the surfaces that already import it from here. The ceiling
   itself, and the reason every daemon read now has one, live in
   ../daemon-fetch (TRA-264, TRA-934). */
export { DAEMON_FETCH_TIMEOUT_MS };

/** How often `/api/projects` is re-polled while the window is visible, on top
 *  of the mount + SSE-reconnect fetches — see the reconciliation effect below
 *  (TRA-1067). */
export const PROJECT_STATUS_POLL_INTERVAL_MS = 15_000;

// ── Hook ───────────────────────────────────────────────────────────────

export function useDaemon() {
  const [projects, setProjects] = useState<ProjectState[]>([]);
  const [clients, setClients] = useState<ClientInfo[]>([]);
  const [settings, setSettings] = useState<SettingsState | null>(null);
  const [loading, setLoading] = useState(true);
  const [connected, setConnected] = useState(false);
  const eventSourceRef = useRef<EventSource | null>(null);

  // Fetch project list
  const fetchProjects = useCallback(async () => {
    try {
      const res = await daemonFetch(`${BASE}/api/projects`); // nosemgrep: typescript.react.security.react-insecure-request.react-insecure-request -- BASE is the app's own local daemon (127.0.0.1), not a remote endpoint.
      if (!res.ok) throw new Error(res.statusText);
      const json = await res.json();
      const data: ProjectInfo[] = json.projects ?? json;
      setProjects(data.map((p) => ({ ...p })));
      setConnected(true);
    } catch {
      setConnected(false);
    } finally {
      setLoading(false);
    }
  }, []);

  // Fetch client list
  const fetchClients = useCallback(async () => {
    try {
      const res = await daemonFetch(`${BASE}/api/clients`); // nosemgrep: typescript.react.security.react-insecure-request.react-insecure-request -- BASE is the app's own local daemon (127.0.0.1), not a remote endpoint.
      if (!res.ok) throw new Error(res.statusText);
      const json = await res.json();
      const data: ClientInfo[] = json.clients ?? json;
      setClients(data);
    } catch {
      // will retry on reconnect
    }
  }, []);

  // Fetch settings + daemon info
  const fetchSettings = useCallback(async () => {
    try {
      const res = await daemonFetch(`${BASE}/api/settings`); // nosemgrep: typescript.react.security.react-insecure-request.react-insecure-request -- BASE is the app's own local daemon (127.0.0.1), not a remote endpoint.
      if (!res.ok) throw new Error(res.statusText);
      const data = await res.json();
      setSettings(data);
    } catch {
      // will retry on reconnect
    }
  }, []);

  // Initial state load — once per window, on screen or not, so a tab that opens
  // behind another one still has its data when it is brought forward.
  useEffect(() => {
    fetchProjects();
    fetchClients();
    fetchSettings();
  }, [fetchProjects, fetchClients, fetchSettings]);

  /* SSE, and only while this window is on screen (TRA-526).
     Every project tab is a separate BrowserWindow, so an unconditional
     subscription here is one permanently-open socket PER TAB. Chromium allows
     six connections per host, and the daemon is one host — so from the sixth
     window on, every request the app makes to it queues behind the streams and
     times out after DAEMON_FETCH_TIMEOUT_MS. Measured before this gate: the
     fifth project tab's Overview never loaded at all, while the same daemon
     answered a non-Chromium client in 1 ms. On macOS only the selected tab of a
     tab group is on screen, so gating on visibility holds the socket count at
     one no matter how many tabs are open, and `onopen` re-fetches whatever the
     window missed while it was away. */
  const visible = useDocumentVisible();
  useEffect(() => {
    if (!visible) return;

    const es = new EventSource(`${BASE}/api/events`);
    eventSourceRef.current = es;

    es.onopen = () => {
      setConnected(true);
      // Re-fetch full state on reconnect — events during the gap are lost
      fetchClients();
      fetchProjects();
    };
    es.onerror = () => setConnected(false);

    es.onmessage = (msg) => {
      let event: SSEEvent;
      try {
        event = JSON.parse(msg.data);
      } catch {
        return;
      }

      if (event.type === 'project_status') {
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project
              ? {
                  ...p,
                  status: event.status,
                  error: event.error,
                  progress: toProgressSnapshot(event.progress),
                }
              : p,
          ),
        );
      } else if (event.type === 'indexing_progress') {
        const total = event.total || 1;
        const current = event.processed ?? event.current ?? 0;
        // The initial indexAll() chain has no dedicated "done" event of its
        // own (unlike reindex_completed/embed_completed) — its last progress
        // tick, `phase: 'completed'` at `current === total`, IS the terminal
        // signal. Unconditionally setting status:'indexing' here meant that
        // tick landed the row in "Indexing · completed 100%" and nothing
        // after it ever moved the status to 'ready' (TRA-1067).
        const done = event.phase === 'completed' || current >= total;
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project
              ? done
                ? { ...p, status: 'ready', progress: undefined }
                : {
                    ...p,
                    status: 'indexing',
                    progress: {
                      phase: event.phase,
                      current,
                      total,
                      percent: Math.round((current / total) * 100),
                    },
                  }
              : p,
          ),
        );
      } else if (event.type === 'indexing_done') {
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project ? { ...p, status: 'ready', progress: undefined } : p,
          ),
        );
      } else if (event.type === 'client_connect') {
        const now = new Date().toISOString();
        setClients((prev) => {
          if (prev.some((c) => c.id === event.clientId)) return prev;
          return [
            ...prev,
            {
              id: event.clientId,
              name: event.name,
              transport: event.transport,
              project: event.project,
              connectedAt: now,
              lastSeen: now,
            },
          ];
        });
      } else if (event.type === 'client_update') {
        setClients((prev) =>
          prev.map((c) =>
            c.id === event.clientId
              ? { ...c, name: event.name ?? c.name, lastSeen: new Date().toISOString() }
              : c,
          ),
        );
      } else if (event.type === 'client_disconnect') {
        setClients((prev) => prev.filter((c) => c.id !== event.clientId));
      } else if (event.type === 'reindex_started') {
        // R09 v2: flip project to "indexing" so the UI shows a live
        // pipeline. Subsequent indexing_progress events fill in the
        // progress bar; reindex_completed/errored finalizes.
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project ? { ...p, status: 'indexing', progress: undefined } : p,
          ),
        );
      } else if (event.type === 'reindex_completed') {
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project ? { ...p, status: 'ready', progress: undefined } : p,
          ),
        );
      } else if (event.type === 'reindex_errored') {
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project
              ? { ...p, status: 'error', error: event.message, progress: undefined }
              : p,
          ),
        );
      } else if (event.type === 'embed_progress') {
        // Surface embed progress as a virtual pipeline so the project
        // list shows live "embedding N / M" instead of a static state.
        const total = event.total || 1;
        const current = event.processed;
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project
              ? {
                  ...p,
                  status: 'embedding',
                  progress: {
                    phase: 'embedding',
                    current,
                    total,
                    percent: Math.round((current / total) * 100),
                  },
                }
              : p,
          ),
        );
      } else if (event.type === 'embed_started') {
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project
              ? {
                  ...p,
                  status: 'embedding',
                  progress: {
                    phase: 'embedding',
                    current: 0,
                    total: event.total ?? 0,
                    percent: 0,
                  },
                }
              : p,
          ),
        );
      } else if (event.type === 'embed_completed') {
        setProjects((prev) =>
          prev.map((p) =>
            p.root === event.project ? { ...p, status: 'ready', progress: undefined } : p,
          ),
        );
      }
      // snapshot_created is a one-shot informational event; Activity tab
      // renders it. No project-state mutation here.
    };

    return () => {
      es.close();
      eventSourceRef.current = null;
    };
  }, [visible, fetchProjects, fetchClients]);

  /* Periodic reconciliation (TRA-1067). Mount + SSE `onopen` alone leave a
     permanent gap: if any terminal event (indexing_progress's completed tick,
     indexing_done, reindex_completed…) is ever dropped, misordered, or racing
     a reconnect, nothing else ever asks the daemon again — `/api/projects` is
     the daemon's own answer and it stays un-consulted until the window
     reloads. This is the safety net under every event-driven status update
     above: whatever an event gets wrong, the next poll corrects within one
     interval. Gated on `visible` for the same reason SSE is (TRA-526). */
  useEffect(() => {
    if (!visible) return;
    const id = setInterval(() => void fetchProjects(), PROJECT_STATUS_POLL_INTERVAL_MS);
    return () => clearInterval(id);
  }, [visible, fetchProjects]);

  // Actions
  const addProject = useCallback(async (root: string) => {
    const res = await daemonFetch(`${BASE}/api/projects`, { // nosemgrep: typescript.react.security.react-insecure-request.react-insecure-request -- BASE is the app's own local daemon (127.0.0.1), not a remote endpoint.
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ root }),
    });
    // The server already validates the path (400 on a directory that does
    // not exist) — TRA-1077 was this response being ignored: the row got
    // added to state and the popover closed regardless of `res.ok`, so a
    // rejected add looked identical to a successful one.
    if (!res.ok) {
      const body = (await res.json().catch(() => ({}))) as { error?: string };
      throw new Error(body.error ?? t('workspace:addProjectFailed', { status: res.status }));
    }
    // Optimistic: add immediately, SSE will update status
    setProjects((prev) => [...prev, { root, status: 'pending' }]);
  }, []);

  const removeProject = useCallback(async (root: string) => {
    let res: Response;
    try {
      res = await daemonFetch(`${BASE}/api/projects?project=${encodeURIComponent(root)}`, {
        method: 'DELETE',
      });
    } catch {
      // SSE will reconcile
      return;
    }
    setProjects((prev) => prev.filter((p) => p.root !== root));
    const body = (await res.json().catch(() => ({}))) as {
      failures?: { tier: string; error: string }[];
    };
    if (body.failures?.length) {
      throw new Error(
        t('workspace:cleanupIncomplete', {
          root,
          tiers: body.failures.map((f) => f.tier).join(', '),
        }),
      );
    }
  }, []);

  const raiseLimitProject = useCallback(async (root: string) => {
    const res = await daemonFetch(`${BASE}/api/projects/raise-limit?project=${encodeURIComponent(root)}`, {
      method: 'POST',
    });
    if (!res.ok) {
      const body = (await res.json().catch(() => ({}))) as { error?: string };
      throw new Error(body.error ?? `Failed to raise limit (${res.status})`);
    }
    setProjects((prev) =>
      prev.map((p) =>
        p.root === root
          ? { ...p, status: 'indexing', error: undefined, warning: undefined, progress: undefined }
          : p,
      ),
    );
  }, []);

  const reindexProject = useCallback(async (root: string) => {
    // Optimistic: set status to indexing immediately
    setProjects((prev) =>
      prev.map((p) => (p.root === root ? { ...p, status: 'indexing', progress: undefined } : p)),
    );
    try {
      await daemonFetch(`${BASE}/api/projects/reindex?project=${encodeURIComponent(root)}`, {
        method: 'POST',
      });
    } catch {
      // Revert on failure
      setProjects((prev) =>
        prev.map((p) =>
          p.root === root && p.status === 'indexing' ? { ...p, status: 'ready' } : p,
        ),
      );
    }
  }, []);

  const [restarting, setRestarting] = useState(false);

  const restartDaemon = useCallback(async () => {
    const api = window.electronAPI;
    if (!api?.restartDaemon) return;

    setRestarting(true);
    try {
      await api.restartDaemon();
      // Poll until daemon is reachable (up to 10 seconds)
      let ready = false;
      for (let i = 0; i < 20; i++) {
        await new Promise((r) => setTimeout(r, 500));
        try {
          const res = await daemonFetch(`${BASE}/health`, { signal: AbortSignal.timeout(500) }); // nosemgrep: typescript.react.security.react-insecure-request.react-insecure-request -- BASE is the app's own local daemon (127.0.0.1), not a remote endpoint.
          if (res.ok) {
            ready = true;
            break;
          }
        } catch {
          /* not ready yet */
        }
      }
      if (ready) {
        await fetchProjects();
        await fetchClients();
        await fetchSettings();
      } else {
        setConnected(false);
      }
    } catch {
      setConnected(false);
    } finally {
      setRestarting(false);
    }
  }, [fetchProjects, fetchClients, fetchSettings]);

  const updateSettings = useCallback(
    async (patch: Record<string, unknown>) => {
      try {
        await daemonFetch(`${BASE}/api/settings`, { // nosemgrep: typescript.react.security.react-insecure-request.react-insecure-request -- BASE is the app's own local daemon (127.0.0.1), not a remote endpoint.
          method: 'PUT',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(patch),
        });
        await fetchSettings();
      } catch {
        // ignore
      }
    },
    [fetchSettings],
  );

  return {
    projects,
    clients,
    settings,
    loading,
    connected,
    restarting,
    addProject,
    removeProject,
    reindexProject,
    raiseLimitProject,
    restartDaemon,
    updateSettings,
    fetchSettings,
    fetchClients,
  };
}
