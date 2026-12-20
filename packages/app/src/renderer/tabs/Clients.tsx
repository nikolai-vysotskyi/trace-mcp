/**
 * Clients — the menu window's "MCP clients" surface (TRA-295).
 *
 * Layout:
 *   Toolbar  — 52px glass row: the screen title on the left, one icon button
 *              (Refresh) on the right. The screen used to have neither a title
 *              nor a toolbar, and each section carried its own unlabelled 18px
 *              refresh glyph in its top-right corner.
 *   Content  — two inset grouped lists capped at a readable measure:
 *              Supported clients · Active sessions.
 *
 * What this replaces, measured on the running app before the rewrite:
 *   - Ten accent-filled `Connect` buttons stacked vertically — a wall of blue
 *     far past the ~5% accent budget. Every row action is a bordered button
 *     now, and NOTHING on this screen is prominent.
 *   - Rows floating on the bare frame: a leading grey dot, a 12px name, ~1000px
 *     of dead width, then the button. They are 44px rows of one grouped list.
 *   - A leading dot that was grey for every supported client and therefore
 *     unreadable. Connection state is now a dot PLUS the word "Connected", and
 *     a client with nothing to report carries no dot at all.
 *   - `Manual` as a right-aligned grey word for JetBrains AI Assistant and
 *     Warp — an undocumented convention. It is a "Set up manually…" button that
 *     discloses the actual steps.
 *   - `401b97c5 http` as a session's primary label: a raw id where the name
 *     goes. The project leads, the id is a monospace caption.
 *
 * TRA-497 then found what the rewrite had not: the row actions did not work.
 * Every Connect and Update button spawned `trace-mcp init` with
 * `--mcp-client cursor` as ONE argv entry, which commander rejects as an
 * unknown option, and the renderer discarded the failed result — so the button
 * that had shipped with this screen in April had never configured anything, and
 * looked no different from one that had. Three rules came out of it and are
 * enforced below: a write reports its failure on the row; Update repairs the
 * entry (`clients update`) rather than re-running setup, so it never re-asks
 * the enforcement level; and the drifted rows, which after any upgrade are
 * every configured client at once, get one action for the bucket the list
 * already sorts them into.
 *
 * TRA-1645 then found what the row caption could not say: a write Claude.app
 * refuses (it rewrites claude_desktop_config.json while running) surfaced only
 * as a truncated 11px red line, with nothing saying the fix is to quit the app
 * and retry. That refusal opens a sheet with the steps instead.
 */
import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { relativeTime } from '../i18n/format';
import { DaemonDownPane } from '../components/DaemonDownPane';
import { Icon } from '../lattice/icons';
import {
  Button,
  ConfirmPopover,
  EmptyState,
  Menu,
  MenuItem,
  MenuSection,
  PopUpButton,
  SearchField,
  StatusDot,
  Toolbar,
  useMenuAnchor,
  type Tone,
} from '../lattice/ui';
import { Skeleton } from '../workspace/components/Skeleton';
import { type ClientInfo, useDaemon } from '../hooks/useDaemon';
import { useUsefulPaint } from '../perf';
import {
  buildManualCopyText,
  buildManualHint,
  type ManualClientName,
} from './manualHints';

// ── All supported MCP clients (same order as CLI init) ────────────
type ClientName =
  | 'claude-code'
  | 'claw-code'
  | 'claude-desktop'
  | 'cursor'
  | 'windsurf'
  | 'continue'
  | 'junie'
  | 'jetbrains-ai'
  | 'codex'
  | 'hermes'
  | 'amp'
  | 'warp'
  | 'factory-droid'
  | 'cline'
  | 'kilocode'
  | 'antigravity'
  | 'minimax-code'
  | 'zed'
  | 'kimi'
  | 'opencode'
  | 'orchestrator';

/* Product names: the same in every locale, so they stay inline. */
const ALL_CLIENTS: { name: ClientName; label: string }[] = [
  { name: 'claude-code', label: 'Claude Code' }, // i18n-exempt
  { name: 'claw-code', label: 'Claw Code' }, // i18n-exempt
  { name: 'claude-desktop', label: 'Claude Desktop' }, // i18n-exempt
  { name: 'cursor', label: 'Cursor' }, // i18n-exempt
  { name: 'windsurf', label: 'Windsurf' }, // i18n-exempt
  { name: 'continue', label: 'Continue' }, // i18n-exempt
  { name: 'junie', label: 'Junie' }, // i18n-exempt
  { name: 'jetbrains-ai', label: 'JetBrains AI Assistant' }, // i18n-exempt
  { name: 'codex', label: 'Codex' }, // i18n-exempt
  { name: 'hermes', label: 'Hermes Agent' }, // i18n-exempt
  { name: 'amp', label: 'AMP' }, // i18n-exempt
  { name: 'warp', label: 'Warp' }, // i18n-exempt
  { name: 'factory-droid', label: 'Factory Droid' }, // i18n-exempt
  { name: 'cline', label: 'Cline' }, // i18n-exempt
  { name: 'kilocode', label: 'KiloCode' }, // i18n-exempt
  { name: 'antigravity', label: 'Antigravity' }, // i18n-exempt
  { name: 'minimax-code', label: 'MiniMax Code' }, // i18n-exempt
  { name: 'zed', label: 'Zed' }, // i18n-exempt
  { name: 'kimi', label: 'Kimi Code CLI' }, // i18n-exempt
  { name: 'opencode', label: 'OpenCode' }, // i18n-exempt
  { name: 'orchestrator', label: 'Orchestrator' }, // i18n-exempt
];

// Clients that support enforcement levels (hooks & tweakcc are CC-specific)
const CLAUDE_CLIENTS = new Set<ClientName>(['claude-code', 'claw-code', 'claude-desktop']);

// Clients that require manual configuration (no programmatic write path)
const MANUAL_CLIENTS = new Set<ClientName>(['jetbrains-ai', 'warp']);

/* Not translated, on purpose: this is the literal path a user clicks inside
   somebody else's app, and those menus ship in English. A translated path sends
   them looking for a menu that is not there. The hint bodies themselves live in
   ./manualHints, built around the absolute launcher shim path (TRA-1109) rather
   than a bare binary name resolved from PATH. */
const MANUAL_CLIENT_NAMES: ManualClientName[] = ['jetbrains-ai', 'warp'];

function isManualHintName(name: ClientName): name is ManualClientName {
  return (MANUAL_CLIENT_NAMES as ClientName[]).includes(name);
}

interface DetectedClient {
  name: string;
  configPath: string;
  hasTraceMcp: boolean;
}

/**
 * `legacy` (TRA-614): the entry on disk is registered under the old
 * `trace-mcp` server key while the CLI now writes `trace`. The client still
 * works — the old key resolves to the same binary — so this is not drift and
 * not a failure. It is one rename away from current, which is why it reads as
 * information rather than a warning, and why the row's action is the same
 * `clients update` that repairs a drifted entry.
 */
type ClientConfigStatus =
  | 'missing'
  | 'up_to_date'
  | 'stale'
  | 'legacy'
  | 'unmanageable'
  | 'unknown';

interface RichClientStatus {
  client: string;
  configPath: string | null;
  status: ClientConfigStatus;
  staleReason?: string;
  /**
   * TRA-1698 pickup code from `clients status --json`: what the user must do
   * after a write before this client picks it up. Absent on a daemon older
   * than the field, which reads as "we don't know" and shows no hint.
   */
  pickup?: 'hot-reload' | 'reload-window' | 'restart-session' | 'restart-app' | null;
  /**
   * TRA-1698 PreToolUse redirect (guard hook) state. `active` — file reads go
   * through trace-mcp; `missing` — the entry is there but agents still read
   * files directly; `na` — the client doesn't run hooks. Absent on a daemon
   * older than the field, which reads as "we don't know" and shows no badge.
   */
  hook?: 'active' | 'missing' | 'na' | null;
  /**
   * Enforcement level the config on disk is already on. `null` — or absent, on
   * a daemon older than the field — means "we don't know", which is the cue to
   * ask the user rather than reuse a level.
   */
  level?: EnforcementLevel | null;
  /**
   * Whether the client's config file exists (TRA-479). Splits the one thing a
   * `missing` row could not say: a config sitting there without a trace-mcp
   * entry is one click from working, an absent one usually means the client
   * isn't installed here. Absent on a daemon older than the field, which reads
   * as "we don't know" and shows neither caption.
   */
  configExists?: boolean;
}

/**
 * TRA-1933 Phase A: one file entry inside an expanded row. The main row stays
 * the global file (unchanged); the disclosure below it carries the project
 * file with its own status and actions — never a second full row, which would
 * double the list.
 */
interface ProjectFileEntry {
  status: ClientConfigStatus;
  configPath: string | null;
  configExists?: boolean;
  staleReason?: string;
  pickup?: ClientPickup | null;
}

/** TRA-1933 Phase B: `clients prompts --json` for the selected project. */
interface ProjectPrompts {
  projectRoot: string;
  claudeMdExists: boolean;
  claudeMdHasTraceBlock: boolean;
  agentsMdExists: boolean;
  agentsMdHasTraceBlock: boolean;
  projectHook: 'active' | 'missing';
  projectHookPath: string | null;
  tweakccPrompts: boolean;
}

/** TRA-1933 Phase C: one Multica agent's trace wiring (read-only). */
interface MulticaAgent {
  id: string;
  name: string;
  /* The agent's running/idle state is intentionally not carried: nothing on
     this screen uses it (TRA-1974), and dead fields rot. */
  traceAssigned: boolean | null;
  traceEnabled: boolean | null;
  customConfig: 'none' | 'hidden' | 'present';
  preset: string | null;
}

// ── Enforcement levels ────────────────────────────────────────────
type EnforcementLevel = 'base' | 'standard' | 'max';

/** TRA-1933: per-file actions address a scope, not just a client. */
type FileScope = 'global' | 'project';

const LEVELS: { value: EnforcementLevel; labelKey: string; hintKey: string }[] = [
  { value: 'base', labelKey: 'levelBase', hintKey: 'levelBaseHint' },
  { value: 'standard', labelKey: 'levelStandard', hintKey: 'levelStandardHint' },
  { value: 'max', labelKey: 'levelMax', hintKey: 'levelMaxHint' },
];

// ── Helpers ───────────────────────────────────────────────────────
function clientStatus(client: ClientInfo): Tone {
  const elapsed = Date.now() - new Date(client.lastSeen).getTime();
  if (elapsed < 30_000) return 'green';
  if (elapsed < 120_000) return 'orange';
  return 'neutral';
}

const CLIENT_LABELS: Record<string, string> = Object.fromEntries(
  ALL_CLIENTS.map((c) => [c.name, c.label]),
);

/**
 * TRA-1647: the pickup code → catalogue key. `hot-reload` needs nothing, so
 * it has no sentence; `null`/absent (manual clients, older daemons) neither.
 * The code crosses IPC; the wording lives here (DESIGN.md §5).
 */
const PICKUP_KEYS = {
  'restart-app': 'pickupRestartApp',
  'restart-session': 'pickupRestartSession',
  'reload-window': 'pickupReloadWindow',
} as const;

type ClientPickup = keyof typeof PICKUP_KEYS | 'hot-reload';

function pickupSentence(
  t: (key: string, opts?: Record<string, string>) => string,
  pickup: ClientPickup | null | undefined,
  clientLabel: string,
): string | null {
  if (!pickup || pickup === 'hot-reload') return null;
  return t(PICKUP_KEYS[pickup], { client: clientLabel });
}

/**
 * TRA-1932 removal-side twin of pickupSentence: the entry is gone but the
 * running server lingers until restart, so the caption after a Disconnect
 * names the unload step. Separate catalogue keys (not a verb parameter) so
 * translators can phrase "unload the server" naturally.
 */
const DISCONNECT_PICKUP_KEYS = {
  'restart-app': 'disconnectPickupRestartApp',
  'restart-session': 'disconnectPickupRestartSession',
  'reload-window': 'disconnectPickupReloadWindow',
} as const;

function disconnectPickupSentence(
  t: (key: string, opts?: Record<string, string>) => string,
  pickup: ClientPickup | null | undefined,
  clientLabel: string,
): string | null {
  if (!pickup || pickup === 'hot-reload') return null;
  return t(DISCONNECT_PICKUP_KEYS[pickup], { client: clientLabel });
}

/** The row's primary label: the project being worked on, then the client that
    is working on it. The session id is neither, so it is never the headline. */
function sessionTitle(client: ClientInfo, fallback: string): string {
  if (client.project) return client.project.split(/[/\\]/).filter(Boolean).pop() ?? client.project;
  if (client.name) return CLIENT_LABELS[client.name] ?? client.name;
  return fallback;
}

function shortPath(p: string): string {
  return p.replace(/^\/Users\/[^/]+/, '~').replace(/^\/home\/[^/]+/, '~');
}

/**
 * TRA-1974 fix 1: picker labels must survive duplicate basenames (3×
 * `trace-mcp` on a real machine). Bare basename when unique, `base · parent`
 * on first collision, full path when even that collides. `PopUpButton` is a
 * native select with no secondary text, so the label carries it all.
 */
function projectPickerLabel(root: string, roots: string[]): string {
  const parts = (r: string) => r.split(/[/\\]/).filter(Boolean);
  const base = (r: string) => parts(r).pop() ?? r;
  const mine = base(root);
  const clashes = roots.filter((r) => r !== root && base(r) === mine);
  if (clashes.length === 0) return mine;
  const parent = parts(root).slice(-2, -1)[0] ?? '';
  const extended = parent ? `${mine} · ${parent}` : mine;
  const stillClashes = clashes.some((r) => {
    const rp = parts(r);
    const rparent = rp.slice(-2, -1)[0] ?? '';
    return (rparent ? `${base(r)} · ${rparent}` : base(r)) === extended;
  });
  return stillClashes ? root : extended;
}

// ── Section scaffolding (same idiom as Project Overview) ──────────

/** A titled group. Grouping is whitespace and a caption, never a rule.
 *
 *  The header carries the list's own action, if it has one. An action that
 *  operates on every row of ONE list belongs to that list, not to the surface:
 *  the toolbar speaks for the screen, and this screen holds two lists. */
function Section({
  title,
  count,
  action,
  children,
}: {
  title: string;
  count?: number;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="flex flex-col gap-2">
      {/* The caption keeps the 4px inset a group caption has; the action takes
          the rows' 12px, because the edge the eye compares it to is the column
          of row buttons underneath, not the caption beside it. */}
      <div className="flex items-center gap-1.5 pl-1 pr-3 min-h-6">
        <h3
          className="flex items-baseline gap-1.5 flex-1 min-w-0 text-[11px] leading-[13px] font-semibold"
          style={{ color: 'var(--label-secondary)' }}
        >
          {title}
          {count !== undefined && count > 0 && <span className="tabular-nums">{count}</span>}
        </h3>
        {action}
      </div>
      {children}
    </section>
  );
}

/** Inset grouped-list container. Content, so: opaque, hairline, no shadow. */
function Card({ children }: { children: React.ReactNode }) {
  return (
    <div
      className="overflow-hidden"
      style={{
        background: 'var(--surface)',
        borderRadius: 12,
        border: '0.5px solid var(--separator)',
      }}
    >
      {children}
    </div>
  );
}

/** Rows at the real 44px geometry so nothing moves when the data lands. */
function SkeletonRows({ rows, label }: { rows: number; label: string }) {
  return (
    <div role="status" aria-label={label}>
      {Array.from({ length: rows }, (_, i) => (
        <div
          key={i}
          className="flex items-center justify-between px-3"
          style={{
            height: 44,
            borderBottom: i === rows - 1 ? 'none' : '0.5px solid var(--separator)',
          }}
        >
          <Skeleton width={96 + ((i * 31) % 56)} height={11} />
          <Skeleton width={64} height={11} />
        </div>
      ))}
    </div>
  );
}

// ── Row for a connected session ───────────────────────────────────
function ConnectedClientRow({ client, last }: { client: ClientInfo; last: boolean }) {
  const { t } = useTranslation('clients');
  const tone = clientStatus(client);
  const state =
    tone === 'green'
      ? t('sessionActive')
      : tone === 'orange'
        ? t('sessionIdle')
        : t('sessionStale');

  return (
    <div
      className="flex items-center gap-2.5 px-3"
      style={{ height: 44, borderBottom: last ? 'none' : '0.5px solid var(--separator)' }}
    >
      <StatusDot tone={tone} pulse={tone === 'green'} title={state} />
      <div className="flex-1 min-w-0">
        <div
          className="text-[13px] leading-4 truncate"
          style={{ color: 'var(--label)' }}
          title={client.project ?? undefined}
        >
          {sessionTitle(client, t('unnamedSession'))}
        </div>
        <div
          className="text-[11px] leading-[13px] truncate"
          style={{ color: 'var(--label-secondary)', fontFamily: 'var(--font-mono)' }}
        >
          {client.id.slice(0, 8)} · {client.transport}
        </div>
      </div>
      {/* The dot's colour is never the only carrier of the state — the word is
          right next to it, and the timestamp is tabular so the column lines up. */}
      <span
        className="text-[11px] leading-[13px] shrink-0"
        style={{ color: 'var(--label-secondary)' }}
      >
        {state} ·{' '}
        <span className="tabular-nums">
          {relativeTime(new Date(client.lastSeen).getTime(), Date.now(), 'short')}
        </span>
      </span>
    </div>
  );
}

// ── Row for a supported client (configured or not) ────────────────
function SupportedClientRow({
  name,
  label,
  status,
  configPath,
  configExists,
  staleReason,
  pickup,
  hook,
  justWritten,
  error,
  configuring,
  redirectBusy,
  last,
  projectFile,
  onConnect,
  onConnectWithLevel,
  onUpdate,
  onDisconnect,
  onEnableRedirect,
  shimPath,
}: {
  name: ClientName;
  label: string;
  /**
   * Drives the right-hand control, and the control is the only thing that names
   * the state (TRA-479). A row used to carry an "Update available" badge next to
   * an "Update" button, six times in a column, under a header already counting
   * them — one condition said three ways, which DESIGN.md §5 forbids. The verb
   * says it once:
   *   missing       → "Connect" (level menu for the Claude family)
   *   up_to_date    → a green dot + the word "Connected"
   *   stale         → "Update", with the drifted field on its tooltip
   *   legacy        → "Migrate", with the rename on its tooltip
   *   Every configured row (up_to_date, stale, legacy, unknown) also carries
   *   a small "Disconnect" that confirms first and removes only the MCP
   *   entry — hooks and shared settings stay (TRA-1932).
   *   unmanageable  → "Set up manually…", which discloses the steps
   *   unknown       → a neutral dot + "Configured" — the entry is there and the
   *                   format (Codex TOML) cannot be compared, which is not the
   *                   same claim as "Connected" and no longer looks like it
   */
  status: ClientConfigStatus;
  configPath?: string | null;
  configExists?: boolean;
  staleReason?: string;
  /** TRA-1109 absolute launcher shim path for the manual-setup hints. */
  shimPath?: string | null;
  /** TRA-1647 pickup code for this client (absent on older daemons). */
  pickup?: ClientPickup | null;
  /** TRA-1698 redirect state (absent on older daemons — shows no badge). */
  hook?: 'active' | 'missing' | 'na' | null;
  /**
   * Whether this row's entry was just written by Connect/Update in this
   * session — or just removed by Disconnect. A write that landed but isn't
   * picked up until restart reads as "Update did nothing" — while this is
   * set, the caption names the next step instead of the path. Same for a
   * removal: the running server lingers until restart, so the caption names
   * the unload step instead of flipping to a bare "Connect" row.
   */
  justWritten?: 'write' | 'disconnect' | null;
  /** What the last write for this row said when it failed. */
  error?: string;
  configuring: boolean;
  /** The one-click redirect install is running (banner button spins, rows wait). */
  redirectBusy: boolean;
  last: boolean;
  /**
   * TRA-1933 Phase A: the project file entry for the selected project, or
   * null when no project is selected. The main row stays the global file;
   * the disclosure below it carries this entry with its own status and
   * actions at file level (not client level).
   */
  projectFile?: {
    entry: ProjectFileEntry;
    error?: string;
    justWritten?: 'write' | 'disconnect' | null;
    configuring: boolean;
  } | null;
  onConnect: (scope: FileScope) => void;
  onConnectWithLevel: (level: EnforcementLevel, scope: FileScope) => void;
  onUpdate: (scope: FileScope) => void;
  /** TRA-1932: remove the trace-mcp entry (hooks and shared settings stay). */
  onDisconnect: (scope: FileScope) => void;
  /** TRA-1698: install the PreToolUse redirect without a terminal. */
  onEnableRedirect: () => void;
}) {
  const { t } = useTranslation('clients');
  const isManual = MANUAL_CLIENTS.has(name) || status === 'unmanageable';
  const hasLevels = CLAUDE_CLIENTS.has(name);
  const levelMenu = useMenuAnchor();
  const [showSteps, setShowSteps] = useState(false);
  /* TRA-1933: the project file disclosure. Closed by default — the global
     row is the common case and the list must not double in height. */
  const [filesOpen, setFilesOpen] = useState(false);
  /* TRA-1932: where the disconnect confirm popover anchors. Set from the
     Disconnect button's click point; cleared on either choice. The scope
     travels with it so a project-file Disconnect confirms the right file. */
  const [confirmDisconnectAt, setConfirmDisconnectAt] = useState<{
    x: number;
    y: number;
    scope: FileScope;
  } | null>(null);
  const askDisconnect = (scope: FileScope) => (e: React.MouseEvent) => {
    setConfirmDisconnectAt({ x: e.clientX, y: e.clientY, scope });
  };

  const connected = status === 'up_to_date';
  /* TRA-1974 fix 2: no disclosure when both scopes are empty. It would open
     onto the global-only note, which is wrong there (no config anywhere, not
     "global only") — and at 14+ empty chevrons the list is all noise.
     "Globally configured, project missing" keeps its chevron: the project
     Connect there is the valuable action. */
  const EMPTY_SCOPE: ReadonlySet<ClientConfigStatus> = new Set(['missing', 'unmanageable']);
  const showDisclosure =
    projectFile != null && !(EMPTY_SCOPE.has(status) && EMPTY_SCOPE.has(projectFile.entry.status));
  /* Presence-only detection (Codex TOML): the entry is there, drift cannot be
     compared. It gets its own word, not "Connected" borrowed from a row we
     actually verified. */
  const presenceOnly = status === 'unknown';
  /* Connect asks; Update does not. Setting trace-mcp up for the first time is
     the moment the enforcement level is chosen — repairing a config that
     drifted on the next upgrade is not, and re-asking could only overwrite the
     answer already in the file with a fresh guess. */
  const handleConnect = () => {
    if (hasLevels) levelMenu.open();
    else onConnect('global');
  };

  /* One caption slot, and only when there is something to say. A failed write
     outranks the path: the path is where the entry lives, which the row also
     implies, and the error is the only thing here the user can act on.

     TRA-1647: a write that just landed outranks the path for the same reason.
     The client hasn't picked the entry up yet (restart/reload), and a row
     that flips to "Connected" with nothing else to say reads as a write that
     changed nothing. The hint clears on manual refresh; the tooltip below
     keeps it afterwards.

     An unconfigured row used to be the one row on this screen with nothing in
     this slot — a bare "Windsurf · Connect" that could not tell an installed
     client one click from working apart from one that is not on the machine at
     all (TRA-479). It now says which: the file Connect will write into, or that
     there is no such file. */
  const restartHint = justWritten
    ? justWritten === 'disconnect'
      ? disconnectPickupSentence(t, pickup, label)
      : pickupSentence(t, pickup, label)
    : null;
  /* TRA-1698: a configured entry without the redirect is the misleading
     "Connected" the issue is about — the row's second line (below) names it
     and offers the one-click fix, so the caption keeps the path. */
  const showEnableRedirect = connected && hook === 'missing';
  const showHookActive = connected && hook === 'active';
  /* TRA-1109: the manual hint names the same absolute launcher shim the
     automatic writes use — never a bare binary name from PATH, which on a
     machine with a stale npm install beside the desktop app resolves to a
     different program at a different version. */
  const manualHint = isManual && isManualHintName(name) ? buildManualHint(name, shimPath) : null;
  const manualCopy = isManual && isManualHintName(name) ? buildManualCopyText(name, shimPath) : null;
  const copyLabel = name === 'warp' ? t('copyWarpSnippet') : t('copyShimPath');
  const caption = error
    ? error
    : restartHint
      ? restartHint
      : isManual && showSteps
        ? manualHint
        : status === 'missing'
        ? configExists === true && configPath
          ? shortPath(configPath)
          : configExists === false
            ? t('noConfigFile')
            : null
        : (connected || presenceOnly || status === 'stale' || status === 'legacy') && configPath
          ? shortPath(configPath)
          : null;

  return (
    <div
      style={{
        borderBottom: last && !filesOpen ? 'none' : '0.5px solid var(--separator)',
      }}
    >
    <div
      className="flex items-center gap-2.5 px-3"
      style={{
        /* 44 bare, 48 with a caption, 56 with a redirect action — all on the
           4pt grid. Padding used to set this height and landed the row on 46,
           which is off the scale and now sets the rhythm for the whole list:
           after TRA-479 almost every row carries a caption. TRA-1698: a hook
           second line counts as a caption for the same reason. */
        minHeight: showEnableRedirect ? 56 : caption || showHookActive ? 48 : 44,
      }}
    >
      {/* TRA-1933: per-file disclosure. Absent entirely when no project is
          selected, so the global-only view keeps today's exact layout. */}
      {showDisclosure && (
        <Button
          variant="icon"
          icon="chevron_right"
          iconSize={14}
          aria-label={filesOpen ? t('filesToggleHide') : t('filesToggleShow')}
          title={filesOpen ? t('filesToggleHide') : t('filesToggleShow')}
          aria-expanded={filesOpen}
          style={filesOpen ? { transform: 'rotate(90deg)' } : undefined}
          onClick={() => setFilesOpen((v) => !v)}
        />
      )}
      <div className="flex-1 min-w-0">
        <div className="text-[13px] leading-4 truncate" style={{ color: 'var(--label)' }}>
          {label}
        </div>
        {caption && (
          /* Never colour alone: the failure carries a glyph and reads as a
             sentence, so Increase Contrast and a colour-blind reader both get
             the same information as everyone else. */
          <div
            className="flex items-center gap-1 text-[11px] leading-[13px] min-w-0"
            style={{ color: error ? 'var(--status-red)' : 'var(--label-secondary)' }}
            title={caption}
          >
            {error && <Icon name="warning" size={12} className="shrink-0" />}
            <span className="truncate">{caption}</span>
          </div>
        )}
      </div>

      {connected || presenceOnly ? (
        /* Colour alone never carries the state: the dot is paired with the word.
           Neutral for presence-only — a grey dot next to "Configured" claims
           exactly what we checked, where a green one next to "Connected" would
           claim a comparison we never ran. TRA-1647: a verified row also names
           its pickup on hover, so the next step survives after the caption
           hint clears. Presence-only keeps its own hint — the unchecked
           format is the more important persistent fact there.
           TRA-1698: a second line names the redirect state, so "Connected"
           can no longer mean "entry present while agents read files directly".
           A missing hook gets the one-click fix right here; an active one gets
           a quiet confirmation and nothing else. */
        <span className="flex flex-col items-end gap-1 shrink-0">
          <span className="flex items-center gap-3">
            <span
              className="flex items-center gap-1.5 whitespace-nowrap text-[13px] leading-4"
              style={{ color: 'var(--label-secondary)' }}
              title={
                presenceOnly
                  ? t('configuredHint')
                  : (pickupSentence(t, pickup, label) ??
                    (hook === 'missing'
                      ? t('hookMissingHint')
                      : hook === 'active'
                        ? t('hookActiveHint')
                        : undefined))
              }
            >
              <StatusDot tone={presenceOnly ? 'neutral' : 'green'} />
              {presenceOnly ? t('configured') : t('connected')}
            </span>
            {/* TRA-1932: the reverse path Connect never had. Small and bordered
                like every row action here — Disconnect is available, never
                prominent. The confirm popover below guards it. */}
            <Button
              size="small"
              disabled={configuring}
              onClick={askDisconnect('global')}
              title={t('disconnectBody')}
            >
              {configuring ? t('disconnecting') : t('disconnect')}
            </Button>
          </span>
          {showHookActive && (
            <span
              className="text-[11px] leading-[13px]"
              style={{ color: 'var(--label-secondary)' }}
              title={t('hookActiveHint')}
            >
              {t('hookActive')}
            </span>
          )}
          {showEnableRedirect && (
            <Button
              size="small"
              disabled={redirectBusy || configuring}
              onClick={onEnableRedirect}
              title={t('hookMissingHint')}
            >
              {redirectBusy ? t('enablingRedirect') : t('enableRedirect')}
            </Button>
          )}
        </span>
      ) : status === 'legacy' ? (
        /* Nothing is broken or drifted here — the entry names the server
           `trace-mcp` where init now writes `trace`, and both reach the same
           binary. The verb says it, and the tooltip says why; the row used to
           say it a second time in a blue badge beside the same button. */
        <span className="flex items-center gap-1.5 shrink-0">
          <Button disabled={configuring} onClick={() => onUpdate('global')} title={t('legacyHint')}>
            {configuring ? t('migrating') : t('migrate')}
          </Button>
          <Button size="small" disabled={configuring} onClick={askDisconnect('global')}>
            {t('disconnect')}
          </Button>
        </span>
      ) : status === 'stale' ? (
        <span className="flex items-center gap-1.5 shrink-0">
          <Button
            disabled={configuring}
            onClick={() => onUpdate('global')}
            title={staleReason ? t('driftedField', { field: staleReason }) : undefined}
          >
            {configuring ? t('updating') : t('update')}
          </Button>
          <Button size="small" disabled={configuring} onClick={askDisconnect('global')}>
            {t('disconnect')}
          </Button>
        </span>
      ) : isManual ? (
        /* TRA-1109: the shim path is long and typed by hand (JetBrains) or the
           snippet is pasted (Warp), so the expanded row offers it on the
           clipboard next to the toggle. */
        <span className="flex items-center gap-1.5 shrink-0">
          {showSteps && manualCopy && (
            <Button
              variant="icon"
              icon="content_copy"
              onClick={() => void navigator.clipboard?.writeText(manualCopy)}
              aria-label={copyLabel}
              title={copyLabel}
            />
          )}
          <Button
            active={showSteps}
            aria-expanded={showSteps}
            onClick={() => setShowSteps((v) => !v)}
          >
            {showSteps ? t('hideSteps') : t('setUpManually')}
          </Button>
        </span>
      ) : (
        <Button
          ref={levelMenu.ref}
          disabled={configuring}
          aria-haspopup={hasLevels ? 'menu' : undefined}
          aria-expanded={hasLevels ? levelMenu.at !== null : undefined}
          onClick={handleConnect}
        >
          {configuring ? t('connecting') : t('connect')}
        </Button>
      )}

      {levelMenu.at && (
        <Menu x={levelMenu.at.x} y={levelMenu.at.y} align="end" onClose={levelMenu.close}>
          <MenuSection>{t('enforcementLevel')}</MenuSection>
          {LEVELS.map((l) => (
            <MenuItem
              key={l.value}
              title={t(l.hintKey)}
              onClick={() => {
                levelMenu.close();
                onConnectWithLevel(l.value, 'global');
              }}
            >
              {t(l.labelKey)}
            </MenuItem>
          ))}
        </Menu>
      )}

      {/* TRA-1932: Disconnect removes the entry, so it confirms first — the
          same ConfirmPopover idiom as removing a service in ProjectOverview.
          Rendered at row level so the popover anchors to the button clicked. */}
      {confirmDisconnectAt && (
        <ConfirmPopover
          x={confirmDisconnectAt.x}
          y={confirmDisconnectAt.y}
          align="end"
          danger
          title={t('disconnectTitle', { client: label })}
          body={t('disconnectBody')}
          confirmLabel={t('disconnectConfirm')}
          onConfirm={() => {
            const scope = confirmDisconnectAt.scope;
            setConfirmDisconnectAt(null);
            onDisconnect(scope);
          }}
          onCancel={() => setConfirmDisconnectAt(null)}
        />
      )}
    </div>
    {/* TRA-1933: the project file entry. Global actions live on the row
        above; this disclosure carries the project file with its own status
        and file-level actions — or the global-only note when the client has
        no project layer (same config path in both scopes). */}
    {showDisclosure && filesOpen && (
      <ProjectFileSubRow
        entry={projectFile.entry}
        sameAsGlobal={projectFile.entry.configPath === configPath}
        error={projectFile.error}
        justWritten={projectFile.justWritten ?? null}
        configuring={projectFile.configuring}
        clientLabel={label}
        onConnect={() => onConnect('project')}
        onUpdate={() => onUpdate('project')}
        onDisconnect={askDisconnect('project')}
      />
    )}
    </div>
  );
}

/**
 * TRA-1933 Phase A: one project file inside an expanded client row.
 *
 * A compact second line under the global row — scope word, path, the file's
 * own status and its own file-level actions. It mirrors the main row's verbs
 * (Connect / Update / Migrate / Disconnect) but never the level menu: a
 * project entry is created through `clients update`, which does not ask for
 * an enforcement level, so there is nothing to choose here.
 */
function ProjectFileSubRow({
  entry,
  sameAsGlobal,
  error,
  justWritten,
  configuring,
  clientLabel,
  onConnect,
  onUpdate,
  onDisconnect,
}: {
  entry: ProjectFileEntry;
  /** Same path in both scopes — the client has no project layer. */
  sameAsGlobal: boolean;
  error?: string;
  justWritten?: 'write' | 'disconnect' | null;
  configuring: boolean;
  clientLabel: string;
  onConnect: () => void;
  onUpdate: () => void;
  onDisconnect: (e: React.MouseEvent) => void;
}) {
  const { t } = useTranslation('clients');
  const restartHint = justWritten
    ? justWritten === 'disconnect'
      ? disconnectPickupSentence(t, entry.pickup, clientLabel)
      : pickupSentence(t, entry.pickup, clientLabel)
    : null;
  const caption = error ?? restartHint ?? (entry.configPath ? shortPath(entry.configPath) : null);

  return (
    <div
      className="flex items-center gap-2.5 px-3"
      style={{ minHeight: 44, paddingLeft: 38 }}
    >
      <div className="flex-1 min-w-0">
        <div
          className="text-[12px] leading-4 truncate"
          style={{ color: 'var(--label-secondary)' }}
        >
          {t('scopeProject')}
          {sameAsGlobal ? ` · ${t('globalOnlyNote')}` : caption ? ` · ${caption}` : ''}
        </div>
        {error && (
          <div
            className="flex items-center gap-1 text-[11px] leading-[13px] min-w-0"
            style={{ color: 'var(--status-red)' }}
          >
            <Icon name="warning" size={12} className="shrink-0" />
            <span className="truncate">{error}</span>
          </div>
        )}
      </div>

      {!sameAsGlobal &&
        (entry.status === 'up_to_date' ? (
          <span className="flex items-center gap-1.5 shrink-0">
            <span
              className="flex items-center gap-1.5 text-[13px] leading-4"
              style={{ color: 'var(--label-secondary)' }}
            >
              <StatusDot tone="green" />
              {t('connected')}
            </span>
            <Button size="small" disabled={configuring} onClick={onDisconnect}>
              {configuring ? t('disconnecting') : t('disconnect')}
            </Button>
          </span>
        ) : entry.status === 'unknown' ? (
          <span className="flex items-center gap-1.5 shrink-0">
            <span
              className="flex items-center gap-1.5 text-[13px] leading-4"
              style={{ color: 'var(--label-secondary)' }}
            >
              <StatusDot tone="neutral" />
              {t('configured')}
            </span>
            <Button size="small" disabled={configuring} onClick={onDisconnect}>
              {configuring ? t('disconnecting') : t('disconnect')}
            </Button>
          </span>
        ) : entry.status === 'stale' ? (
          <span className="flex items-center gap-1.5 shrink-0">
            <Button
              size="small"
              disabled={configuring}
              onClick={onUpdate}
              title={entry.staleReason ? t('driftedField', { field: entry.staleReason }) : undefined}
            >
              {configuring ? t('updating') : t('update')}
            </Button>
            <Button size="small" disabled={configuring} onClick={onDisconnect}>
              {t('disconnect')}
            </Button>
          </span>
        ) : entry.status === 'legacy' ? (
          <span className="flex items-center gap-1.5 shrink-0">
            <Button size="small" disabled={configuring} onClick={onUpdate} title={t('legacyHint')}>
              {configuring ? t('migrating') : t('migrate')}
            </Button>
            <Button size="small" disabled={configuring} onClick={onDisconnect}>
              {t('disconnect')}
            </Button>
          </span>
        ) : entry.status === 'missing' ? (
          <Button size="small" disabled={configuring} onClick={onConnect}>
            {configuring ? t('connecting') : t('connect')}
          </Button>
        ) : null)}
    </div>
  );
}

// ── TRA-1933 Phase B/C rows ───────────────────────────────────────────

/** One read-only fact row (project prompts card, multica fallbacks). */
function PromptRow({
  label,
  value,
  detail,
  last,
}: {
  label: string;
  value: string;
  detail?: string | null;
  last: boolean;
}) {
  return (
    <div
      className="flex items-center gap-2.5 px-3"
      style={{
        minHeight: 40,
        borderBottom: last ? 'none' : '0.5px solid var(--separator)',
      }}
    >
      <div
        className="flex-1 min-w-0 text-[13px] leading-4 truncate"
        style={{ color: 'var(--label)' }}
      >
        {label}
      </div>
      <span
        className="text-[12px] leading-4 truncate shrink-0"
        style={{ color: 'var(--label-secondary)' }}
        title={detail ?? value}
      >
        {value}
        {detail ? ` · ${detail}` : null}
      </span>
    </div>
  );
}

/**
 * TRA-1933 Phase C: one Multica agent's trace wiring. The wiring word is
 * reported as-is — unknown is never guessed — and the note names the preset
 * only when the raw config was actually readable (owner reads); a redacted
 * custom config says exactly that instead of pretending.
 */
function MulticaAgentRow({ agent, last }: { agent: MulticaAgent; last: boolean }) {
  const { t } = useTranslation('clients');
  const wiring =
    agent.traceEnabled === true
      ? { tone: 'green' as const, word: t('multicaTraceEnabled') }
      : agent.traceAssigned === false
        ? { tone: 'neutral' as const, word: t('multicaTraceAbsent') }
        : agent.traceEnabled === false
          ? { tone: 'orange' as const, word: t('multicaTraceDisabled') }
          : { tone: 'neutral' as const, word: t('multicaTraceUnknown') };
  const note = agent.preset
    ? t('multicaPreset', { preset: agent.preset })
    : agent.customConfig === 'hidden'
      ? t('multicaCustomHidden')
      : agent.customConfig === 'none'
        ? t('multicaInherited')
        : null;

  return (
    <div
      className="flex items-center gap-2.5 px-3"
      style={{
        minHeight: note ? 48 : 44,
        borderBottom: last ? 'none' : '0.5px solid var(--separator)',
      }}
    >
      <div className="flex-1 min-w-0">
        <div className="text-[13px] leading-4 truncate" style={{ color: 'var(--label)' }}>
          {agent.name}
        </div>
        {note && (
          <div
            className="text-[11px] leading-[13px] truncate"
            style={{ color: 'var(--label-secondary)' }}
            title={note}
          >
            {note}
          </div>
        )}
      </div>
      <span
        className="flex items-center gap-1.5 text-[13px] leading-4 shrink-0"
        style={{ color: 'var(--label-secondary)' }}
        title={note ?? wiring.word}
      >
        <StatusDot tone={wiring.tone} />
        {wiring.word}
      </span>
    </div>
  );
}

// ── Sheet for a write Claude.app refused ──────────────────────────────

/**
 * The refusal the CLI answers when a write targets Claude Desktop while
 * Claude.app is running. Both wordings live in `src/init/mcp-client.ts`
 * (`configureMcpClients` refusing upfront, and the post-write verify): matching
 * them here is what turns a truncated red caption into the sheet below, which
 * is the only place that says what to actually do (TRA-1645).
 */
function isClaudeRunningError(error?: string): boolean {
  return /Claude\.app is running|overwritten by Claude/i.test(error ?? '');
}

function ClaudeBlockedSheet({
  clientLabel,
  mode,
  retrying,
  onRetry,
  onClose,
}: {
  clientLabel: string;
  /** TRA-1932: a Disconnect refused the same way retries through disconnect,
      never through update — which would re-add the entry just removed. */
  mode: 'update' | 'disconnect';
  retrying: boolean;
  onRetry: () => void;
  onClose: () => void;
}) {
  const { t } = useTranslation('clients');
  const titleId = useId();
  const bodyId = useId();
  /* Same dismiss idiom as ConfirmPopover: Escape always cancels, and the ref
     keeps the handler stable so the effect subscribes once. */
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      onCloseRef.current();
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  }, []);

  return (
    <div className="lx-sheet-scrim" onClick={onClose}>
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={bodyId}
        className="lx-sheet"
        onClick={(e) => e.stopPropagation()}
      >
        <h2 id={titleId} className="lx-sheet-title">
          {t('blockedTitle')}
        </h2>
        <div id={bodyId} className="lx-sheet-body">
          <p className="lx-sheet-text">
            {mode === 'disconnect'
              ? t('blockedWhyDisconnect', { client: clientLabel })
              : t('blockedWhy', { client: clientLabel })}
          </p>
          <p className="lx-sheet-text">{t('blockedStep1')}</p>
          <p className="lx-sheet-text">
            {mode === 'disconnect' ? t('blockedStep2Disconnect') : t('blockedStep2')}
          </p>
          <p className="lx-sheet-text">{t('blockedStep3')}</p>
        </div>
        <div className="lx-sheet-actions">
          <Button onClick={onClose}>{t('blockedDismiss')}</Button>
          <Button variant="prominent" autoFocus disabled={retrying} onClick={onRetry}>
            {retrying
              ? mode === 'disconnect'
                ? t('disconnecting')
                : t('updating')
              : mode === 'disconnect'
                ? t('blockedRetryDisconnect')
                : t('blockedRetry')}
          </Button>
        </div>
      </div>
    </div>
  );
}

// ── Surface ───────────────────────────────────────────────────────
export function Clients() {
  const { t } = useTranslation('clients');
  const { clients, loading, connected, restarting, restartDaemon, fetchClients, projects } =
    useDaemon();
  const [detected, setDetected] = useState<DetectedClient[]>([]);
  const [statuses, setStatuses] = useState<RichClientStatus[]>([]);
  const [detecting, setDetecting] = useState(true);
  /** Client search: matches the row label or its config path, case-insensitively. */
  const [clientQuery, setClientQuery] = useState('');
  /**
   * TRA-1933 Phase A: the project whose files the rows disclose. '' is
   * today's view (global only). Roots come from the daemon's registered
   * projects — the same list the Workspace owns — because the CLI can no
   * longer be trusted to guess the project from its bundled cwd.
   */
  const [selectedProject, setSelectedProject] = useState('');
  const projectRoots = (projects ?? []).map((p) => p.root).filter(Boolean);
  const [projectStatuses, setProjectStatuses] = useState<RichClientStatus[]>([]);
  /** TRA-1933 Phase B: read-only prompt probe for the selected project. */
  const [prompts, setPrompts] = useState<ProjectPrompts | null>(null);
  const [promptsLoading, setPromptsLoading] = useState(false);
  const [promptsError, setPromptsError] = useState<string | null>(null);
  /** TRA-1933 Phase C: Multica agents (workspace-wide, not per project). */
  const [multicaAgents, setMulticaAgents] = useState<MulticaAgent[] | null>(null);
  const [multicaAvailable, setMulticaAvailable] = useState(true);
  const [multicaLoading, setMulticaLoading] = useState(true);
  const [configuringClient, setConfiguringClient] = useState<string | null>(null);
  /** Client name → what its last write said when it failed. */
  const [errors, setErrors] = useState<Record<string, string>>({});
  /**
   * Clients whose entry Connect/Update wrote — or Disconnect removed — in
   * this session (TRA-1647). Their rows name the pickup step in the caption
   * until a manual refresh — the auto re-detect after a write must not clear
   * it, or the hint would never survive to be read.
   */
  const [justWritten, setJustWritten] = useState<Record<string, 'write' | 'disconnect'>>({});
  const markWritten = useCallback((names: string[], kind: 'write' | 'disconnect' = 'write') => {
    if (names.length === 0) return;
    setJustWritten((prev) => {
      const next = { ...prev };
      for (const n of names) next[n] = kind;
      return next;
    });
  }, []);
  /**
   * The client whose last write Claude.app refused, and which operation to
   * retry. The row keeps its red caption, but the caption truncates to one
   * 11px line and never says the fix is to quit Claude.app and retry — the
   * sheet above is what says it.
   */
  const [blockedClient, setBlockedClient] = useState<{
    name: string;
    scope: FileScope;
    retry: 'update' | 'disconnect';
  } | null>(null);
  const closeBlocked = useCallback(() => setBlockedClient(null), []);
  const [bulk, setBulk] = useState<{ done: number; total: number } | null>(null);
  const [scrolled, setScrolled] = useState(false);
  /**
   * TRA-1698 one-click redirect. The hook is global (one install covers every
   * Claude-family client), so this lives on the surface, not the row — the row
   * button below just calls the same handler. `redirectDone` shows the
   * confirmation until the next manual refresh; the rows' own "Hook active"
   * badges are the persistent proof (re-detected after the install).
   */
  const [redirectBusy, setRedirectBusy] = useState(false);
  const [redirectError, setRedirectError] = useState<string | null>(null);
  const [redirectDone, setRedirectDone] = useState(false);
  /**
   * TRA-1109: the absolute launcher shim path the manual-setup rows name. The
   * renderer has no fs/homedir, so the main process answers it over IPC; null
   * until it lands (or when IPC is absent, e.g. a plain browser) reads as
   * "not known yet" and the hints fall back to the bare binary name.
   */
  const [shimPath, setShimPath] = useState<string | null>(null);

  useEffect(() => {
    void window.electronAPI?.getLauncherShimPath?.()?.then(setShimPath, () => {});
  }, []);

  /* Useful once the client list has anything to show — detection resolved,
     or a partial list already on screen. */
  useUsefulPaint('clients', !detecting || detected.length > 0 || statuses.length > 0);

  const detectClients = useCallback(async () => {
    setDetecting(true);
    try {
      // Prefer the rich CLI-backed status report when available — it knows
      // whether an existing entry is up_to_date or stale (e.g. missing
      // alwaysLoad). Fall back to detect-mcp-clients on older daemons that
      // don't ship `clients status` yet.
      const richResult = await window.electronAPI?.getMcpClientStatuses?.('global');
      if (richResult?.ok && richResult.statuses) {
        setStatuses(richResult.statuses);
        // Synthesize the legacy "detected" shape so we don't have to
        // refactor every consumer in this file at once.
        const synth: DetectedClient[] = richResult.statuses
          .filter(
            (s) =>
              s.status === 'up_to_date' ||
              s.status === 'stale' ||
              s.status === 'legacy' ||
              s.status === 'unknown',
          )
          .map((s) => ({
            name: s.client,
            configPath: s.configPath ?? '',
            hasTraceMcp: true,
          }));
        setDetected(synth);
      } else {
        const fallback = await window.electronAPI?.detectMcpClients();
        setDetected(fallback ?? []);
        setStatuses([]);
      }
    } catch {
      setDetected([]);
      setStatuses([]);
    } finally {
      setDetecting(false);
    }

    /* TRA-1933 Phase A/B: the project layer. The root travels explicitly
       (see the --project note in main/index.ts) — when nothing is selected
       there is no project layer at all, not a guessed one. */
    if (selectedProject) {
      setPromptsLoading(true);
      setPromptsError(null);
      try {
        const proj = await window.electronAPI?.getMcpClientStatuses?.('project', selectedProject);
        setProjectStatuses(proj?.ok && proj.statuses ? proj.statuses : []);
      } catch {
        setProjectStatuses([]);
      }
      try {
        const pr = await window.electronAPI?.getProjectPrompts?.(selectedProject);
        if (pr?.ok && pr.prompts) setPrompts(pr.prompts);
        else {
          setPrompts(null);
          setPromptsError(pr?.error ?? null);
        }
      } catch {
        setPrompts(null);
      } finally {
        setPromptsLoading(false);
      }
    } else {
      setProjectStatuses([]);
      setPrompts(null);
      setPromptsError(null);
      setPromptsLoading(false);
    }
  }, [selectedProject]);

  useEffect(() => {
    detectClients();
  }, [detectClients]);

  /* TRA-1933 Phase C: workspace agents are project-independent — one fetch
     per mount/refresh, never per project selection. */
  const fetchMulticaAgents = useCallback(async () => {
    setMulticaLoading(true);
    try {
      const res = await window.electronAPI?.getMulticaAgents?.();
      if (!res) {
        setMulticaAgents(null);
        setMulticaAvailable(false);
      } else if (res.ok && res.agents) {
        setMulticaAgents(res.agents);
        setMulticaAvailable(true);
      } else {
        setMulticaAgents(null);
        setMulticaAvailable(res.available);
      }
    } catch {
      setMulticaAgents(null);
      setMulticaAvailable(false);
    } finally {
      setMulticaLoading(false);
    }
  }, []);

  useEffect(() => {
    fetchMulticaAgents();
  }, [fetchMulticaAgents]);

  /* A write that failed says so on its row until the next attempt clears it.
     Swallowing the result is how a Connect button that could not run for four
     months looked exactly like one that had nothing to do (TRA-497). */
  const recordResult = (
    clientName: string,
    result?: { ok: boolean; error?: string },
    fallback?: string,
  ) => {
    setErrors((prev) => {
      const next = { ...prev };
      if (result?.ok) delete next[clientName];
      else next[clientName] = result?.error ?? fallback ?? t('writeFailed');
      return next;
    });
    return result?.ok === true;
  };

  /* TRA-1933: per-file actions address a scope, not just a client. State maps
     (errors, justWritten, configuring) key on `name` for global and
     `name:project` for the project file, so the two entries report
     independently. */
  const fileKey = (clientName: string, scope: FileScope) =>
    scope === 'global' ? clientName : `${clientName}:project`;

  const handleConnect = async (
    clientName: string,
    scope: FileScope = 'global',
    level: EnforcementLevel = 'max',
  ) => {
    const key = fileKey(clientName, scope);
    setConfiguringClient(key);
    try {
      /* Project-scope Connect never re-runs setup: `init` has no scope, and
         the level was already chosen for the global entry. `clients update`
         with an explicit name creates the missing project entry through the
         same writer — one code path for both scopes. */
      const result =
        scope === 'project'
          ? await window.electronAPI?.updateMcpClients?.([clientName], 'project', selectedProject)
          : await window.electronAPI?.configureMcpClient(clientName, level);
      const ok = recordResult(key, result);
      if (!ok && isClaudeRunningError(result?.error))
        setBlockedClient({ name: clientName, scope, retry: 'update' });
      if (ok) {
        markWritten([key]);
        await detectClients();
      }
    } finally {
      setConfiguringClient(null);
    }
  };

  const handleUpdate = async (clientName: string, scope: FileScope = 'global') => {
    const key = fileKey(clientName, scope);
    setConfiguringClient(key);
    try {
      const result =
        scope === 'project'
          ? await window.electronAPI?.updateMcpClients?.([clientName], 'project', selectedProject)
          : await window.electronAPI?.updateMcpClients?.([clientName]);
      const ok = recordResult(key, result);
      if (!ok && isClaudeRunningError(result?.error))
        setBlockedClient({ name: clientName, scope, retry: 'update' });
      if (ok) {
        markWritten([key]);
        await detectClients();
      }
    } finally {
      setConfiguringClient(null);
    }
  };

  /* TRA-1932: remove the entry, not the integration around it. Failure reports
     on the row (TRA-497); a Claude.app refusal opens the blocked sheet with
     a disconnect retry; success names the unload step in the caption until a
     manual refresh clears it. */
  const handleDisconnect = async (clientName: string, scope: FileScope = 'global') => {
    const key = fileKey(clientName, scope);
    setConfiguringClient(key);
    try {
      const result =
        scope === 'project'
          ? await window.electronAPI?.disconnectMcpClients?.(
              [clientName],
              'project',
              selectedProject,
            )
          : await window.electronAPI?.disconnectMcpClients?.([clientName]);
      const ok = recordResult(key, result, t('disconnectFailed'));
      if (!ok && isClaudeRunningError(result?.error))
        setBlockedClient({ name: clientName, scope, retry: 'disconnect' });
      if (ok) {
        markWritten([key], 'disconnect');
        await detectClients();
      }
    } finally {
      setConfiguringClient(null);
    }
  };

  /* One config at a time, so a row that cannot be written names itself instead
     of failing the whole batch anonymously — and so the count moves while the
     work happens. */
  const handleUpdateAll = async (names: string[]) => {
    setBulk({ done: 0, total: names.length });
    try {
      const written: string[] = [];
      for (const [i, name] of names.entries()) {
        setBulk({ done: i, total: names.length });
        const result = await window.electronAPI?.updateMcpClients?.([name]);
        if (recordResult(name, result)) written.push(name);
        if (isClaudeRunningError(result?.error))
          setBlockedClient({ name, scope: 'global', retry: 'update' });
      }
      markWritten(written);
    } finally {
      setBulk(null);
      await detectClients();
    }
  };

  /* Retry from the blocked sheet: the entry exists and only needs repairing,
     so this goes through `clients update` even when the block interrupted a
     Connect — never back through setup, which would re-ask the level (TRA-497).
     A blocked Disconnect retries through `clients disconnect` for the mirror
     reason: update would re-add the entry just removed. */
  const retryBlocked = () => {
    const blocked = blockedClient;
    setBlockedClient(null);
    if (!blocked) return;
    if (blocked.retry === 'disconnect') void handleDisconnect(blocked.name, blocked.scope);
    else void handleUpdate(blocked.name, blocked.scope);
  };

  /* TRA-1698: install the PreToolUse redirect without a terminal, then
     re-detect — success means the hook is actually active (the main process
     verified it), not just that the command exited 0. The "redirect is on"
     confirmation shows only when verification confirmed it; an unverified
     install just re-detects and lets the rows tell the truth. */
  const handleEnableRedirect = async () => {
    const install = window.electronAPI?.installRedirectHook;
    if (!install) {
      setRedirectError(t('redirectFailed'));
      return;
    }
    setRedirectBusy(true);
    setRedirectError(null);
    try {
      const result = await install();
      if (result?.ok) {
        if (result.verified !== false) setRedirectDone(true);
        await detectClients();
      } else {
        setRedirectError(result?.error ?? t('redirectFailed'));
      }
    } catch (err) {
      setRedirectError(err instanceof Error ? err.message : t('redirectFailed'));
    } finally {
      setRedirectBusy(false);
    }
  };

  const refreshAll = () => {
    setJustWritten({});
    setRedirectDone(false);
    setRedirectError(null);
    detectClients();
    fetchClients();
    fetchMulticaAgents();
  };

  /* The toolbar owns the pane and always renders — a surface that swaps its
     whole chrome for an error panel reads as a different screen. */
  const daemonDown = !connected && !loading;

  // Build configured set (client name → best config entry)
  const configuredMap = new Map<string, DetectedClient>();
  for (const d of detected) {
    if (d.hasTraceMcp && !configuredMap.has(d.name)) {
      configuredMap.set(d.name, d);
    }
  }
  const statusMap = new Map<string, RichClientStatus>();
  for (const s of statuses) {
    statusMap.set(s.client, s);
  }
  /* TRA-1933 Phase A: the project layer, keyed the same way. Empty when no
     project is selected — never a guess from the daemon's cwd. */
  const projectStatusMap = new Map<string, RichClientStatus>();
  for (const s of projectStatuses) {
    projectStatusMap.set(s.client, s);
  }

  /**
   * Resolve the per-row status. When the rich CLI-backed map is present
   * we trust it; otherwise synthesize from the legacy `detected` set so
   * the UI stays functional on older trace-mcp daemons.
   */
  const resolveStatus = (clientName: ClientName): RichClientStatus => {
    const rich = statusMap.get(clientName);
    if (rich) return rich;
    if (MANUAL_CLIENTS.has(clientName)) {
      return { client: clientName, configPath: null, status: 'unmanageable' };
    }
    const legacy = configuredMap.get(clientName);
    return {
      client: clientName,
      configPath: legacy?.configPath ?? null,
      status: legacy ? 'up_to_date' : 'missing',
    };
  };

  // Sort: actionable rows first (stale → update available, legacy → migrate),
  // then configured, then missing/manual. Inside each bucket preserve
  // declaration order.
  const sortRank = (s: ClientConfigStatus): number => {
    switch (s) {
      case 'stale':
        return 0;
      case 'legacy':
        return 1;
      case 'up_to_date':
      case 'unknown':
        return 2;
      case 'missing':
        return 3;
      case 'unmanageable':
        return 4;
    }
  };
  const sortedClients = [...ALL_CLIENTS].sort(
    (a, b) => sortRank(resolveStatus(a.name).status) - sortRank(resolveStatus(b.name).status),
  );

  /* The supported list is 20+ rows; search narrows it by label or config path.
     The bucket actions below still operate on the full sorted list so hiding
     rows never changes what Update all/Migrate all means. */
  const normalizedClientQuery = clientQuery.trim().toLowerCase();
  const visibleClients = normalizedClientQuery
    ? sortedClients.filter((c) => {
        const status = resolveStatus(c.name);
        return (
          c.label.toLowerCase().includes(normalizedClientQuery) ||
          (status.configPath ?? '').toLowerCase().includes(normalizedClientQuery)
        );
      })
    : sortedClients;

  /* The list already knows the drifted rows are one bucket — it sorts them to
     the top. After an upgrade they are every configured client at once, because
     what drifted is the entry trace-mcp writes, so the common path through this
     screen is N identical clicks. */
  const stale = sortedClients
    .filter((c) => resolveStatus(c.name).status === 'stale')
    .map((c) => c.name);

  /* The rename to `trace` (TRA-610) puts every configured client into the same
     bucket at once, for the same reason an upgrade does — what changed is the
     entry trace-mcp writes. So it gets the same one-click-for-the-bucket
     treatment, under the verb the rows themselves use. `clients update`
     rewrites the entry either way, so both buckets share one code path and
     differ only in what the button is called. */
  const legacy = sortedClients
    .filter((c) => resolveStatus(c.name).status === 'legacy')
    .map((c) => c.name);
  const bucket = stale.length ? stale : legacy;
  const bucketLabel = stale.length ? t('updateAll') : t('migrateAll');
  const bucketProgressKey = stale.length ? 'updatingProgress' : 'migratingProgress';

  /* TRA-1698: the redirect banner. Unknown (older daemon, `hook` absent) shows
     nothing — claiming anything about a probe we never ran is what made
     "Connected" misleading in the first place. */
  const hookMissingAny = !detecting && statuses.some((s) => s.hook === 'missing');
  const showRedirectDone = !detecting && redirectDone && !hookMissingAny && !redirectError;

  const sessions = [...clients].sort(
    (a, b) => new Date(b.connectedAt).getTime() - new Date(a.connectedAt).getTime(),
  );

  return (
    <div className="flex flex-col h-full min-h-0">
      {/* ── Toolbar ──────────────────────────────────────────────────── */}
      <Toolbar scrolled={scrolled} className="gap-3">
        <h2
          className="flex-1 min-w-0 text-[15px] leading-5 font-semibold truncate"
          style={{ color: 'var(--label)', letterSpacing: '-0.01em' }}
        >
          {t('title')}
        </h2>
        <Button
          variant="icon"
          icon="refresh"
          onClick={refreshAll}
          aria-label={t('refresh')}
          title={t('refresh')}
        />
      </Toolbar>

      {/* ── Content ──────────────────────────────────────────────────── */}
      <div
        className="flex-1 overflow-auto"
        onScroll={(e) => setScrolled((e.target as HTMLElement).scrollTop > 0)}
      >
        {daemonDown ? (
          /* Three surfaces now depend on the daemon, and one condition gets one
             sentence (DESIGN.md §5) — this screen had been saying it in its own
             words two tabs away from Workspace saying it in Workspace's. */
          <div className="flex items-center justify-center h-full">
            <DaemonDownPane restarting={restarting} onRestart={() => restartDaemon()} />
          </div>
        ) : (
        <div className="flex flex-col gap-6 px-4 py-4 mx-auto w-full" style={{ maxWidth: 720 }}>
          <Section
            title={t('supported')}
            action={
              <span className="flex items-center gap-2">
                {/* TRA-1933: project picker. The daemon's registered projects —
                    the only project roots the screen trusts (never the CLI's
                    bundled cwd). Empty value is today's global-only view. */}
                {projectRoots.length > 0 && (
                  <PopUpButton
                    options={[
                      { value: '', label: t('scopeGlobalOnly') },
                      ...projectRoots.map((root) => ({
                        value: root,
                        label: projectPickerLabel(root, projectRoots),
                      })),
                    ]}
                    value={selectedProject}
                    onChange={setSelectedProject}
                    aria-label={t('projectPickerLabel')}
                    title={selectedProject || t('projectPickerLabel')}
                  />
                )}
                {bucket.length > 1 && (
                  <Button
                    size="small"
                    disabled={bulk !== null || configuringClient !== null}
                    onClick={() => handleUpdateAll(bucket)}
                  >
                    {bulk
                      ? t(bucketProgressKey, { done: bulk.done + 1, total: bulk.total })
                      : `${bucketLabel} · ${bucket.length}`}
                  </Button>
                )}
              </span>
            }
          >
            {/* `.lx-search.grow` is a flex item with a 140px basis. A direct
                child of this Section's `flex-col` would apply that basis to
                the height and stretch the 24px capsule to 140px; a row context
                keeps the basis horizontal so it spans only the list width. */}
            <div className="flex items-center">
              <SearchField
                grow
                value={clientQuery}
                onChange={setClientQuery}
                placeholder={t('searchClients')}
                aria-label={t('searchClients')}
              />
            </div>
            <Card>
              {detecting && !statuses.length && !detected.length ? (
                <SkeletonRows rows={6} label={t('detecting')} />
              ) : visibleClients.length === 0 ? (
                <EmptyState
                  compact
                  icon="search"
                  title={t('noMatchingClientsTitle')}
                  subtitle={t('noMatchingClientsSubtitle')}
                />
              ) : (
                visibleClients.map((c, i) => {
                  const s = resolveStatus(c.name);
                  const ps = selectedProject ? projectStatusMap.get(c.name) : undefined;
                  const pKey = `${c.name}:project`;
                  return (
                    <SupportedClientRow
                      key={c.name}
                      name={c.name}
                      label={c.label}
                      status={s.status}
                      configPath={s.configPath}
                      configExists={s.configExists}
                      staleReason={s.staleReason}
                      pickup={s.pickup}
                      hook={s.hook}
                      justWritten={justWritten[c.name] ?? null}
                      error={errors[c.name]}
                      configuring={
                        configuringClient === c.name || (bulk !== null && bucket.includes(c.name))
                      }
                      redirectBusy={redirectBusy}
                      last={i === visibleClients.length - 1}
                      projectFile={
                        ps
                          ? {
                              entry: {
                                status: ps.status,
                                configPath: ps.configPath,
                                configExists: ps.configExists,
                                staleReason: ps.staleReason,
                                pickup: ps.pickup,
                              },
                              error: errors[pKey],
                              justWritten: justWritten[pKey] ?? null,
                              configuring: configuringClient === pKey,
                            }
                          : null
                      }
                      onConnect={(scope) => handleConnect(c.name, scope)}
                      onConnectWithLevel={(level, scope) => handleConnect(c.name, scope, level)}
                      onUpdate={(scope) => handleUpdate(c.name, scope)}
                      onDisconnect={(scope) => handleDisconnect(c.name, scope)}
                      onEnableRedirect={handleEnableRedirect}
                      shimPath={shimPath}
                    />
                  );
                })
              )}
            </Card>
            {/* TRA-1698: without the redirect the entries above are configured
                but the value loop is open — agents keep reading files directly.
                One click installs the hook; the rows' "Hook active" badges are
                the persistent proof afterwards. */}
            {(hookMissingAny || redirectError || showRedirectDone) && (
              <div
                className="flex items-center gap-2 px-3 py-2.5"
                style={{
                  background: 'var(--surface)',
                  borderRadius: 12,
                  border: '0.5px solid var(--separator)',
                }}
                role={redirectError ? 'alert' : 'status'}
              >
                <Icon
                  name={showRedirectDone ? 'check' : 'warning'}
                  size={14}
                  className="shrink-0"
                />
                <span
                  className="flex-1 min-w-0 text-[12px] leading-4"
                  style={{
                    color: redirectError ? 'var(--status-red)' : 'var(--label-secondary)',
                  }}
                >
                  {redirectError ?? (showRedirectDone ? t('redirectEnabled') : t('hookMissingHint'))}
                </span>
                {hookMissingAny && (
                  <Button
                    size="small"
                    disabled={redirectBusy || configuringClient !== null || bulk !== null}
                    onClick={handleEnableRedirect}
                  >
                    {redirectBusy ? t('enablingRedirect') : t('enableRedirect')}
                  </Button>
                )}
              </div>
            )}
          </Section>

          {/* TRA-1933 Phase B: read-only project card. Only when a project is
              selected — without one there is nothing project-scoped to say.
              Every fix routes through existing actions (re-run init, the
              redirect button above); this section writes nothing. */}
          {selectedProject !== '' && (
            <Section title={t('projectPrompts')}>
              <Card>
                {promptsLoading && !prompts ? (
                  <SkeletonRows rows={4} label={t('detecting')} />
                ) : prompts ? (
                  <>
                    <PromptRow
                      label="CLAUDE.md"
                      value={
                        !prompts.claudeMdExists
                          ? t('valueAbsent')
                          : prompts.claudeMdHasTraceBlock
                            ? t('valueBlockPresent')
                            : t('valueBlockPlain')
                      }
                      last={false}
                    />
                    <PromptRow
                      label="AGENTS.md"
                      value={
                        !prompts.agentsMdExists
                          ? t('valueAbsent')
                          : prompts.agentsMdHasTraceBlock
                            ? t('valueBlockPresent')
                            : t('valueBlockPlain')
                      }
                      last={false}
                    />
                    <PromptRow
                      label={t('promptsHook')}
                      value={
                        prompts.projectHook === 'active' ? t('valueActive') : t('valueMissing')
                      }
                      detail={prompts.projectHookPath ? shortPath(prompts.projectHookPath) : null}
                      last={false}
                    />
                    <PromptRow
                      label={t('promptsTweakcc')}
                      value={prompts.tweakccPrompts ? t('valueOn') : t('valueOff')}
                      last
                    />
                  </>
                ) : (
                  <PromptRow
                    label={t('projectPrompts')}
                    value={promptsError ?? t('valueMissing')}
                    last
                  />
                )}
              </Card>
            </Section>
          )}

          {/* TRA-1933 Phase C: Multica workspace agents, read-only. Wiring
              comes from the local `multica` CLI only (no hosted backend);
              management stays in that CLI — the section notes it and writes
              nothing. */}
          <Section title={t('multicaAgents')} count={multicaAgents?.length}>
            <Card>
              {multicaLoading && !multicaAgents ? (
                <SkeletonRows rows={3} label={t('detecting')} />
              ) : !multicaAvailable ? (
                <PromptRow label={t('multicaAgents')} value={t('multicaUnavailable')} last />
              ) : !multicaAgents || multicaAgents.length === 0 ? (
                <PromptRow label={t('multicaAgents')} value={t('multicaNoAgents')} last />
              ) : (
                multicaAgents.map((a, i) => (
                  <MulticaAgentRow
                    key={a.id}
                    agent={a}
                    last={i === multicaAgents.length - 1}
                  />
                ))
              )}
            </Card>
            {multicaAvailable && multicaAgents && multicaAgents.length > 0 && (
              <div
                className="px-3 py-1 text-[11px] leading-[13px]"
                style={{ color: 'var(--label-secondary)' }}
              >
                {t('multicaManageNote')}
              </div>
            )}
          </Section>

          <Section title={t('sessions')} count={sessions.length}>
            <Card>
              {loading && sessions.length === 0 ? (
                <SkeletonRows rows={2} label={t('loadingSessions')} />
              ) : sessions.length === 0 ? (
                <EmptyState
                  compact
                  icon="hub"
                  title={t('noSessionsTitle')}
                  subtitle={t('noSessionsSubtitle')}
                />
              ) : (
                sessions.map((c, i) => (
                  <ConnectedClientRow key={c.id} client={c} last={i === sessions.length - 1} />
                ))
              )}
            </Card>
          </Section>
        </div>
        )}
      </div>
      {blockedClient && (
        <ClaudeBlockedSheet
          clientLabel={CLIENT_LABELS[blockedClient.name] ?? blockedClient.name}
          mode={blockedClient.retry}
          retrying={configuringClient === fileKey(blockedClient.name, blockedClient.scope)}
          onRetry={retryBlocked}
          onClose={closeBlocked}
        />
      )}
    </div>
  );
}
