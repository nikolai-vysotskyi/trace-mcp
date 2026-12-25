/**
 * WorkspaceTableView — sortable wide-table view of merged projects.
 *
 *  - selection checkbox column (multi-row select + select-all in the header)
 *  - inline progress bar inside the Status cell when a pipeline is running
 *  - per-row Open / Re-index / Remove actions, and the same set on right-click
 *  - dims Re-index/Remove when `canMutate === false` or `inDaemon === false`
 *  - ↑ / ↓ move a row cursor, ⏎ opens it; the table is one tab stop
 *  - rows are windowed past {@link WINDOW_THRESHOLD} so a thousand projects
 *    cost the same as a hundred
 *
 * Data flows in via props already sorted — the parent shell owns sort state
 * and applies it once so every view shows the same order. `sortKey`/`sortDir`
 * are consumed only to render the header indicator. The component does not
 * call `useWorkspaceProjects`.
 */
import {
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent,
  type PointerEvent as ReactPointerEvent,
  type UIEvent,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { useTranslation } from 'react-i18next';
import { formatDate, formatNumber } from '../i18n/format';
import { Checkbox, GradeBadge, StatusDot } from '../lattice/ui';
import { InlineProgress } from './components/InlineProgress';
import { ProjectPath } from './components/ProjectPath';
import { ProjectContextMenu, ProjectRowActions } from './components/ProjectRowActions';
import {
  type ProjectViewModel,
  type SortDir,
  type SortKey,
  statusLabel,
  statusToDot,
} from './types';

export interface WorkspaceTableViewProps {
  projects: ProjectViewModel[];
  /** Disambiguated display label per root — see Workspace.tsx (TRA-1058). */
  labelByRoot: Map<string, string>;
  sortKey: SortKey;
  sortDir: SortDir;
  onSort: (key: SortKey) => void;
  selected: Set<string>;
  onSelectChange: (root: string, selected: boolean) => void;
  onSelectAll: (selected: boolean) => void;
  onOpen: (root: string) => void;
  onReindex: (root: string) => void;
  onRemove: (root: string) => void;
  /** false = daemon disconnected; Re-index/Remove are dimmed. */
  canMutate: boolean;
  /** Reports the pane's scroll offset so the toolbar can fade in its hairline. */
  onScroll?: (scrollTop: number) => void;
}

/** Fixed row height — the windowing maths and the loading skeletons share it. */
export const ROW_H = 46;
/** Below this many rows, rendering everything is cheaper than the bookkeeping. */
export const WINDOW_THRESHOLD = 100;
const OVERSCAN = 8;

/**
 * Which slice of `total` rows to render for a scroll offset and viewport.
 * Exported for the unit test — off-by-one here means blank rows on screen.
 */
export function visibleRange(
  total: number,
  scrollTop: number,
  viewportH: number,
): { start: number; end: number } {
  if (total <= WINDOW_THRESHOLD || viewportH <= 0) return { start: 0, end: total };
  const start = Math.max(0, Math.floor(scrollTop / ROW_H) - OVERSCAN);
  const end = Math.min(total, Math.ceil((scrollTop + viewportH) / ROW_H) + OVERSCAN);
  return { start, end };
}

// ── Resizable columns ────────────────────────────────────────────────────
//
// The table is fixed-layout: each column owns an explicit pixel width from the
// <colgroup> below, so a long worktree path truncates inside Project instead of
// pushing every other column — and Actions — out of the pane. The header drag
// handle edits those widths live; a double-click (or Home) returns the column
// to the default below. Widths persist per app install in localStorage.

export type ColumnKey =
  | 'select'
  | 'project'
  | 'status'
  | 'lastIndexed'
  | 'files'
  | 'symbols'
  | 'deadExports'
  | 'untested'
  | 'grade'
  | 'security'
  | 'actions';

export interface ColumnSpec {
  key: ColumnKey;
  defaultWidth: number;
  minWidth: number;
  /** Upper bound as a share of the pane width, so a column can never swallow it. */
  maxRatio: number;
}

export const COLUMN_SPECS: readonly ColumnSpec[] = [
  { key: 'select', defaultWidth: 32, minWidth: 32, maxRatio: 0.1 },
  { key: 'project', defaultWidth: 240, minWidth: 160, maxRatio: 0.6 },
  { key: 'status', defaultWidth: 140, minWidth: 112, maxRatio: 0.35 },
  { key: 'lastIndexed', defaultWidth: 156, minWidth: 132, maxRatio: 0.35 },
  { key: 'files', defaultWidth: 84, minWidth: 64, maxRatio: 0.35 },
  { key: 'symbols', defaultWidth: 96, minWidth: 72, maxRatio: 0.35 },
  { key: 'deadExports', defaultWidth: 124, minWidth: 88, maxRatio: 0.35 },
  { key: 'untested', defaultWidth: 100, minWidth: 80, maxRatio: 0.35 },
  { key: 'grade', defaultWidth: 72, minWidth: 56, maxRatio: 0.35 },
  { key: 'security', defaultWidth: 104, minWidth: 80, maxRatio: 0.35 },
  { key: 'actions', defaultWidth: 112, minWidth: 104, maxRatio: 0.35 },
];

export type ColumnWidths = Record<ColumnKey, number>;

export const DEFAULT_COLUMN_WIDTHS = Object.fromEntries(
  COLUMN_SPECS.map((s) => [s.key, s.defaultWidth]),
) as ColumnWidths;

const COLUMN_SPEC_BY_KEY = Object.fromEntries(
  COLUMN_SPECS.map((s) => [s.key, s]),
) as Record<ColumnKey, ColumnSpec>;

export const COLUMN_WIDTHS_STORAGE_KEY = 'trace.workspace.columnWidths.v1';
export const KEYBOARD_RESIZE_STEP = 16;
/** Minimum scrolling window that must stay visible between the pinned groups. */
export const MIN_SCROLL_WINDOW = 160;

/** The checkbox, Project and Actions columns are pinned and never scroll. */
export const PINNED_COLUMN_KEYS = ['select', 'project', 'actions'] as const;
const PINNED = new Set<ColumnKey>(PINNED_COLUMN_KEYS);

function baseMaxWidth(spec: ColumnSpec, containerWidth: number): number {
  if (containerWidth > 0) {
    return Math.max(spec.minWidth, Math.round(containerWidth * spec.maxRatio));
  }
  return Math.max(spec.minWidth, spec.defaultWidth * 4);
}

/**
 * Maximum width for a column: its own ratio cap, and for a pinned column the
 * remaining pane budget after the other pinned columns and the scroll window.
 * Pinned columns overlap each other when their sum passes the pane, so they
 * have to be capped collectively rather than one ratio at a time.
 */
export function maxColumnWidth(
  key: ColumnKey,
  containerWidth: number,
  widths?: Partial<ColumnWidths>,
): number {
  const spec = COLUMN_SPEC_BY_KEY[key];
  const ratioMax = baseMaxWidth(spec, containerWidth);
  if (containerWidth <= 0 || !PINNED.has(key)) return ratioMax;

  const pinnedSpecs = PINNED_COLUMN_KEYS.map((k) => COLUMN_SPEC_BY_KEY[k]);
  const pinnedMinSum = pinnedSpecs.reduce((sum, s) => sum + s.minWidth, 0);
  const budget = Math.max(pinnedMinSum, containerWidth - MIN_SCROLL_WINDOW);
  const otherPinned = pinnedSpecs.reduce((sum, s) => {
    if (s.key === key) return sum;
    const value = widths?.[s.key];
    return (
      sum +
      (typeof value === 'number' && Number.isFinite(value)
        ? Math.max(s.minWidth, value)
        : s.defaultWidth)
    );
  }, 0);
  const pinnedMax = Math.max(spec.minWidth, budget - otherPinned);
  return Math.min(ratioMax, pinnedMax);
}

function clampToBaseMax(key: ColumnKey, width: number, containerWidth: number): number {
  const spec = COLUMN_SPEC_BY_KEY[key];
  if (!Number.isFinite(width)) return spec.defaultWidth;
  const max = baseMaxWidth(spec, containerWidth);
  return Math.min(max, Math.max(spec.minWidth, Math.round(width)));
}

export function clampColumnWidth(
  key: ColumnKey,
  width: number,
  containerWidth: number,
  widths?: Partial<ColumnWidths>,
): number {
  const spec = COLUMN_SPEC_BY_KEY[key];
  if (!Number.isFinite(width)) return spec.defaultWidth;
  const max = maxColumnWidth(key, containerWidth, widths);
  return Math.min(max, Math.max(spec.minWidth, Math.round(width)));
}

/**
 * Re-clamp every column for a measured pane width. Pinned columns are reduced
 * collectively (largest excess above minimum first) until their sum leaves at
 * least {@link MIN_SCROLL_WINDOW} for the scrolling middle columns.
 */
export function clampColumnWidths(widths: ColumnWidths, containerWidth: number): ColumnWidths {
  const next: ColumnWidths = { ...widths };
  for (const spec of COLUMN_SPECS) {
    next[spec.key] = clampToBaseMax(spec.key, widths[spec.key], containerWidth);
  }
  if (containerWidth <= 0) return next;

  const pinnedSpecs = PINNED_COLUMN_KEYS.map((k) => COLUMN_SPEC_BY_KEY[k]);
  const pinnedMinSum = pinnedSpecs.reduce((sum, s) => sum + s.minWidth, 0);
  const budget = Math.max(pinnedMinSum, containerWidth - MIN_SCROLL_WINDOW);
  const pinnedSum = pinnedSpecs.reduce((sum, s) => sum + next[s.key], 0);
  let excess = pinnedSum - budget;
  while (excess > 0) {
    let candidate: ColumnSpec | null = null;
    let largestAboveMin = 0;
    for (const spec of pinnedSpecs) {
      const aboveMin = next[spec.key] - spec.minWidth;
      if (aboveMin > largestAboveMin) {
        largestAboveMin = aboveMin;
        candidate = spec;
      }
    }
    if (!candidate || largestAboveMin <= 0) break;
    const cut = Math.min(excess, largestAboveMin);
    next[candidate.key] -= cut;
    excess -= cut;
  }
  return next;
}

function sameWidths(a: ColumnWidths, b: ColumnWidths): boolean {
  return COLUMN_SPECS.every((spec) => a[spec.key] === b[spec.key]);
}

function defaultStorage(): Storage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

/** Read persisted widths; corrupt JSON, unknown keys and unavailable storage fall back to defaults. */
export function loadColumnWidths(storage?: Storage | null): ColumnWidths {
  const widths: ColumnWidths = { ...DEFAULT_COLUMN_WIDTHS };
  try {
    const store = storage === undefined ? defaultStorage() : storage;
    const raw = store?.getItem(COLUMN_WIDTHS_STORAGE_KEY);
    if (!raw) return widths;
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return widths;
    const record = parsed as Partial<Record<ColumnKey, unknown>>;
    for (const spec of COLUMN_SPECS) {
      const value = record[spec.key];
      if (typeof value === 'number' && Number.isFinite(value)) {
        widths[spec.key] = clampToBaseMax(spec.key, value, 0);
      }
    }
  } catch {
    // Sandboxed renderer, disabled storage, or corrupt JSON — keep the defaults.
  }
  return widths;
}

export function saveColumnWidths(widths: ColumnWidths, storage?: Storage | null): void {
  try {
    const store = storage === undefined ? defaultStorage() : storage;
    store?.setItem(COLUMN_WIDTHS_STORAGE_KEY, JSON.stringify(widths));
  } catch {
    // Storage unavailable — resizing still works for this session.
  }
}

// ── Frozen columns ────────────────────────────────────────────────────────
//
// The table is wider than the 732 px viewport of the default 960×700 window,
// so it scrolls horizontally. Pin the identity columns (checkbox + Project) to
// the left and Actions to the right, otherwise scrolling right hides which row
// you are looking at and scrolling left hides Security/Actions entirely.

/**
 * The surface tokens are translucent (vibrancy), so a pinned cell painted with
 * `--fill-quaternary` alone would let the scrolling rows show through. Stack it
 * over `--surface` the way a normal row is stacked over the pane.
 */
const overPane = (tint: string) => `linear-gradient(${tint}, ${tint}), var(--surface)`;
const STICKY_HEADER_BG = overPane('var(--fill-quaternary)');

/**
 * Whether the table still hides content on each side of its pinned columns.
 * Exported for the unit test: the shade is the only thing that says four of the
 * ten columns are under the Actions pin, so getting it backwards is silent.
 */
export function scrollEdges(scrollLeft: number, scrollWidth: number, clientWidth: number) {
  return {
    left: scrollLeft > 0,
    right: scrollLeft < scrollWidth - clientWidth - 1,
  };
}

/**
 * Sticky cells need their own background — rows slide underneath them.
 *
 * The seam also carries a soft shade, coloured by `--edge-shade-{side}` on the
 * scroll container, so a pinned column reads as floating over the rows it
 * covers. Without it the default 960×700 window showed Files → Symbols →
 * Actions and looked finished, while Dead exports, Untested, Grade and Security
 * sat under the Actions pin — 318 px of a 1025 px table, with a right-aligned
 * `1,043` painted down to `1,0` (TRA-452).
 */
function stickyCell(side: 'left' | 'right', offset: number, bg: string, seam = true): CSSProperties {
  const dir = side === 'left' ? 1 : -1;
  const shade = `${dir * 10}px 0 12px -10px var(--edge-shade-${side})`;
  return {
    position: 'sticky',
    [side]: offset,
    background: bg,
    boxShadow: seam ? `${dir}px 0 0 var(--separator), ${shade}` : undefined,
  };
}

// ── Column resize handle ──────────────────────────────────────────────────

interface ColumnResizeHandleProps {
  columnKey: ColumnKey;
  columnLabel: string;
  width: number;
  minWidth: number;
  maxWidth: number;
  /**
   * Which edge of the column carries the handle. Trailing (right) for ordinary
   * columns; leading (left) for the right-pinned Actions column, whose right
   * edge is glued to the viewport. The leading edge also inverts the drag delta.
   */
  resizeEdge?: 'trailing' | 'leading';
  onResize: (next: number) => void;
  onReset: () => void;
}

/**
 * Drag handle on a column header's moving edge. Pointer capture keeps the drag
 * alive outside the 7px target; double-click restores the default; the arrow
 * keys resize from the keyboard (Shift for a larger step).
 *
 * Every pointer/key/click path stops propagation so grabbing a header edge
 * never also toggles the column's sort or bubbles navigation keys to the list.
 */
function ColumnResizeHandle({
  columnKey,
  columnLabel,
  width,
  minWidth,
  maxWidth,
  resizeEdge = 'trailing',
  onResize,
  onReset,
}: ColumnResizeHandleProps) {
  const { t } = useTranslation('workspace');
  const drag = useRef<{ pointerId: number; startX: number; startWidth: number } | null>(null);
  const leading = resizeEdge === 'leading';
  // Positive delta means "grow" for a trailing handle, "shrink" for a leading
  // one (the left edge moving left widens the right-pinned column).
  const deltaDirection = leading ? -1 : 1;

  const handlePointerDown = (e: ReactPointerEvent<HTMLSpanElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    drag.current = { pointerId: e.pointerId, startX: e.clientX, startWidth: width };
    try {
      e.currentTarget.setPointerCapture?.(e.pointerId);
    } catch {
      // jsdom and older webviews do not implement pointer capture — the
      // handle's own move/up listeners still receive events in tests.
    }
  };

  const handlePointerMove = (e: ReactPointerEvent<HTMLSpanElement>) => {
    const d = drag.current;
    if (!d || !Number.isFinite(e.clientX)) return;
    e.preventDefault();
    e.stopPropagation();
    onResize(d.startWidth + deltaDirection * (e.clientX - d.startX));
  };

  const endDrag = (e: ReactPointerEvent<HTMLSpanElement>) => {
    const d = drag.current;
    if (!d) return;
    drag.current = null;
    e.stopPropagation();
    try {
      e.currentTarget.releasePointerCapture?.(d.pointerId);
    } catch {
      // See handlePointerDown.
    }
  };

  const handleKeyDown = (e: ReactKeyboardEvent<HTMLSpanElement>) => {
    // Every key stays on the separator: unhandled keys (ArrowDown/Up, Enter,
    // Tab, …) must not fall through to the scroll wrapper's row-cursor handler.
    e.stopPropagation();
    const step = e.shiftKey ? KEYBOARD_RESIZE_STEP * 2 : KEYBOARD_RESIZE_STEP;
    if (e.key === 'ArrowLeft') onResize(width - deltaDirection * step);
    else if (e.key === 'ArrowRight') onResize(width + deltaDirection * step);
    else if (e.key === 'Home') onResize(minWidth);
    else if (e.key === 'End') onResize(maxWidth);
    else return;
    e.preventDefault();
  };

  return (
    <span
      role="separator"
      aria-orientation="vertical"
      aria-label={t('resizeColumn', { column: columnLabel })}
      aria-valuenow={Math.round(width)}
      aria-valuemin={minWidth}
      aria-valuemax={Math.round(maxWidth)}
      tabIndex={0}
      data-column-resize={columnKey}
      data-resize-edge={resizeEdge}
      className={`ws-col-resize${leading ? ' is-leading' : ''}`}
      style={leading ? { left: 0, right: 'auto' } : undefined}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onDoubleClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        drag.current = null;
        onReset();
      }}
      onClick={(e) => e.stopPropagation()}
      onKeyDown={handleKeyDown}
    />
  );
}

// ── Sortable header cell ──────────────────────────────────────────────────

interface ThProps {
  label: string;
  tooltip?: string;
  sortKey: SortKey;
  current: SortKey;
  dir: SortDir;
  onSort: (key: SortKey) => void;
  align?: 'left' | 'right' | 'center';
  sticky?: CSSProperties;
  columnKey: ColumnKey;
  width: number;
  minWidth: number;
  maxWidth: number;
  onResize: (next: number) => void;
  onReset: () => void;
}

function Th({
  label,
  tooltip,
  sortKey,
  current,
  dir,
  onSort,
  align = 'left',
  sticky,
  columnKey,
  width,
  minWidth,
  maxWidth,
  onResize,
  onReset,
}: ThProps) {
  const isActive = current === sortKey;
  return (
    <th
      scope="col"
      aria-sort={isActive ? (dir === 'asc' ? 'ascending' : 'descending') : 'none'}
      data-column={columnKey}
      className={`relative px-3 py-2 text-${align} text-[11px] font-medium cursor-pointer select-none whitespace-nowrap`}
      style={{
        color: isActive ? 'var(--accent)' : 'var(--label-secondary)',
        zIndex: 1,
        width,
        ...sticky,
      }}
      title={tooltip ?? label}
      onClick={() => onSort(sortKey)}
    >
      <span className="block truncate">
        {label}
        {isActive && (
          <span className="ml-1" aria-hidden="true" style={{ color: 'var(--accent)' }}>
            {dir === 'asc' ? '▲' : '▼'}
          </span>
        )}
      </span>
      <ColumnResizeHandle
        columnKey={columnKey}
        columnLabel={label}
        width={width}
        minWidth={minWidth}
        maxWidth={maxWidth}
        onResize={onResize}
        onReset={onReset}
      />
    </th>
  );
}

function SelectAllCheckbox({
  total,
  selectedCount,
  onChange,
}: {
  total: number;
  selectedCount: number;
  onChange: (next: boolean) => void;
}) {
  const { t } = useTranslation('workspace');
  return (
    <Checkbox
      checked={total > 0 && selectedCount === total}
      indeterminate={selectedCount > 0 && selectedCount < total}
      onChange={onChange}
      aria-label={t('selectAllProjects')}
    />
  );
}

// ── Row ──────────────────────────────────────────────────────────────────

interface RowProps {
  project: ProjectViewModel;
  label: string;
  selectWidth: number;
  selected: boolean;
  cursored: boolean;
  canMutate: boolean;
  confirming: boolean;
  onRequestRemove: (root: string) => void;
  onCancelRemove: () => void;
  onSelectChange: (root: string, next: boolean) => void;
  onOpen: (root: string) => void;
  onReindex: (root: string) => void;
  onRemove: (root: string) => void;
  onContextMenu: (e: MouseEvent, project: ProjectViewModel) => void;
}

function Row({
  project,
  label,
  selectWidth,
  selected,
  cursored,
  canMutate,
  confirming,
  onRequestRemove,
  onCancelRemove,
  onSelectChange,
  onOpen,
  onReindex,
  onRemove,
  onContextMenu,
}: RowProps) {
  const { t } = useTranslation('workspace');
  const stop = (e: MouseEvent) => e.stopPropagation();
  const tdNum = 'px-3 tabular-nums text-right';
  const dotTone = statusToDot(project.displayStatus);
  // Hover is state rather than a direct style write so the pinned cells, which
  // carry their own opaque background, can follow the row highlight.
  const [hovered, setHovered] = useState(false);
  const highlighted = hovered || cursored || selected;
  const bg = highlighted ? overPane('var(--fill-tertiary)') : 'var(--surface)';

  return (
    <tr
      aria-selected={selected}
      className={
        project.displayStatus === 'missing'
          ? 'cursor-default transition-colors'
          : 'cursor-pointer transition-colors'
      }
      style={{
        height: ROW_H,
        background: highlighted ? bg : undefined,
        outline: cursored ? '2px solid var(--accent)' : undefined,
        outlineOffset: -2,
      }}
      // Nothing to open for a deleted root (TRA-1054) — the row-level click
      // is a fallback for the disabled Open button, not a way around it.
      onClick={() => project.displayStatus !== 'missing' && onOpen(project.root)}
      onContextMenu={(e) => onContextMenu(e, project)}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
    >
      <td
        className="px-1 overflow-hidden"
        style={{ ...stickyCell('left', 0, bg, false), width: selectWidth }}
        onClick={stop}
      >
        <Checkbox
          checked={selected}
          onChange={(next) => onSelectChange(project.root, next)}
          aria-label={t('selectProject', { name: label })}
        />
      </td>

      <td
        className="px-3 overflow-hidden"
        style={{ color: 'var(--label)', ...stickyCell('left', selectWidth, bg) }}
      >
        <div className="truncate font-medium" title={label}>
          {label}
        </div>
        {/* Head-truncated: sibling checkouts differ in the tail, not the head. */}
        <ProjectPath root={project.root} className="text-[11px] text-[var(--label-secondary)]" />
      </td>

      <td className="px-3 overflow-hidden">
        <div className="flex items-center gap-1.5">
          <StatusDot tone={dotTone} pulse={dotTone === 'green'} />
          {/* Chinese "正常" is two characters, and a squeezed column will break
              between them — one glyph per line, 8px tall. Nothing stops it in a
              language with no spaces but refusing the break. */}
          <span
            className="whitespace-nowrap overflow-hidden text-ellipsis"
            style={{ color: 'var(--label-secondary)' }}
          >
            {statusLabel(project.displayStatus)}
          </span>
        </div>
        {project.error && (
          <div className="text-[11px] truncate" style={{ color: 'var(--status-red)' }} title={project.error}>
            {project.error}
          </div>
        )}
        <InlineProgress
          progress={project.progress}
          hint={project.liveStatus !== project.displayStatus ? project.liveStatus : undefined}
        />
      </td>

      <td
        className="px-3 whitespace-nowrap overflow-hidden text-ellipsis"
        style={{ color: 'var(--label-secondary)' }}
      >
        {project.lastIndexed
          ? formatDate(new Date(project.lastIndexed), {
              month: 'short',
              day: 'numeric',
              hour: '2-digit',
              minute: '2-digit',
            })
          : '—'}
      </td>

      <td className={tdNum} style={{ color: 'var(--label)' }}>
        {project.totalFiles === undefined ? '—' : formatNumber(project.totalFiles)}
      </td>
      <td className={tdNum} style={{ color: 'var(--label)' }}>
        {project.totalSymbols === undefined ? '—' : formatNumber(project.totalSymbols)}
      </td>
      <td className={tdNum}>
        {project.deadExports === undefined ? (
          <span style={{ color: 'var(--label-secondary)' }}>—</span>
        ) : (
          <span
            style={{
              color: project.deadExports > 0 ? 'var(--status-orange)' : 'var(--label-secondary)',
              fontWeight: project.deadExports > 0 ? 600 : undefined,
            }}
          >
            {formatNumber(project.deadExports)}
          </span>
        )}
      </td>
      <td className={tdNum}>
        {project.untestedSymbols === undefined ? (
          <span style={{ color: 'var(--label-secondary)' }}>—</span>
        ) : (
          <span style={{ color: project.untestedSymbols > 0 ? 'var(--label-secondary)' : 'var(--label-secondary)' }}>
            {formatNumber(project.untestedSymbols)}
          </span>
        )}
      </td>
      <td className="px-3 text-center">
        {project.techDebtGrade ? (
          // GradeBadge carries both the title and the spelled-out accessible
          // name — the letter alone means nothing to a screen reader.
          <GradeBadge grade={project.techDebtGrade} />
        ) : (
          <span style={{ color: 'var(--label-secondary)' }}>—</span>
        )}
      </td>
      <td className={tdNum}>
        {project.securityFindings === undefined ? (
          <span style={{ color: 'var(--label-secondary)' }}>—</span>
        ) : (
          <span
            style={{
              color: project.securityFindings > 0 ? 'var(--status-red)' : 'var(--label-secondary)',
              fontWeight: project.securityFindings > 0 ? 600 : undefined,
            }}
          >
            {formatNumber(project.securityFindings)}
          </span>
        )}
      </td>
      <td className="px-3" style={stickyCell('right', 0, bg)}>
        <ProjectRowActions
          project={project}
          label={label}
          canMutate={canMutate}
          confirming={confirming}
          onRequestRemove={onRequestRemove}
          onCancelRemove={onCancelRemove}
          onOpen={onOpen}
          onReindex={onReindex}
          onRemove={onRemove}
        />
      </td>
    </tr>
  );
}

// ── View ──────────────────────────────────────────────────────────────────

export function WorkspaceTableView({
  projects,
  labelByRoot,
  sortKey,
  sortDir,
  onSort,
  selected,
  onSelectChange,
  onSelectAll,
  onOpen,
  onReindex,
  onRemove,
  canMutate,
  onScroll,
}: WorkspaceTableViewProps) {
  const { t } = useTranslation('workspace');
  const thProps = { current: sortKey, dir: sortDir, onSort };
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [widths, setWidths] = useState<ColumnWidths>(() => loadColumnWidths());
  const [containerW, setContainerW] = useState(0);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportH, setViewportH] = useState(0);
  const [edges, setEdges] = useState({ left: false, right: false });
  const [cursor, setCursor] = useState(-1);
  const [confirmRoot, setConfirmRoot] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; project: ProjectViewModel } | null>(null);

  useEffect(() => {
    saveColumnWidths(widths);
  }, [widths]);

  const totalWidth = COLUMN_SPECS.reduce((sum, spec) => sum + widths[spec.key], 0);

  const setColumnWidth = (key: ColumnKey, next: number) => {
    setWidths((prev) => {
      const width = clampColumnWidth(
        key,
        next,
        scrollRef.current?.clientWidth ?? containerW,
        prev,
      );
      return prev[key] === width ? prev : { ...prev, [key]: width };
    });
  };

  const resetColumnWidth = (key: ColumnKey) => {
    setWidths((prev) =>
      prev[key] === DEFAULT_COLUMN_WIDTHS[key]
        ? prev
        : { ...prev, [key]: DEFAULT_COLUMN_WIDTHS[key] },
    );
  };

  const columnProps = (key: ColumnKey) => ({
    columnKey: key,
    width: widths[key],
    minWidth: COLUMN_SPEC_BY_KEY[key].minWidth,
    maxWidth: maxColumnWidth(key, containerW, widths),
    onResize: (next: number) => setColumnWidth(key, next),
    onReset: () => resetColumnWidth(key),
  });

  /* Re-clamp persisted/dragged widths whenever the pane is measured or
     resized. A wide Project width is sticky-left: left alone at a narrow pane
     it would span the viewport and push its own handle off screen. */
  useLayoutEffect(() => {
    if (containerW <= 0) return;
    setWidths((prev) => {
      const clamped = clampColumnWidths(prev, containerW);
      return sameWidths(prev, clamped) ? prev : clamped;
    });
  }, [containerW]);

  /* Measured on mount and on every resize, not only on scroll: whether the
     table overflows is a function of the pane's width, and narrowing the window
     never fires a scroll event. */
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const measure = () => {
      const width = el.clientWidth;
      setContainerW(width);
      if (width > 0) {
        setWidths((prev) => {
          const clamped = clampColumnWidths(prev, width);
          return sameWidths(prev, clamped) ? prev : clamped;
        });
      }
      setViewportH(el.clientHeight);
      const next = scrollEdges(el.scrollLeft, el.scrollWidth, width);
      setEdges((prev) =>
        prev.left === next.left && prev.right === next.right ? prev : next,
      );
    };
    measure();
    window.addEventListener('resize', measure);
    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== 'undefined') {
      ro = new ResizeObserver(measure);
      ro.observe(el);
    }
    return () => {
      window.removeEventListener('resize', measure);
      ro?.disconnect();
    };
  }, []);

  /* Column resizing changes scrollWidth without resizing the pane or firing a
     scroll event, so the pinned-edge shades recompute on every width change. */
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const next = scrollEdges(el.scrollLeft, el.scrollWidth, el.clientWidth);
    setEdges((prev) => (prev.left === next.left && prev.right === next.right ? prev : next));
  }, [widths, totalWidth]);

  const handleScroll = (e: UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    setScrollTop(el.scrollTop);
    setViewportH(el.clientHeight);
    const next = scrollEdges(el.scrollLeft, el.scrollWidth, el.clientWidth);
    setEdges((prev) => (prev.left === next.left && prev.right === next.right ? prev : next));
    onScroll?.(el.scrollTop);
  };

  const { start, end } = visibleRange(projects.length, scrollTop, viewportH);
  const rows = projects.slice(start, end);
  const padTop = start * ROW_H;
  const padBottom = (projects.length - end) * ROW_H;

  const moveCursor = (delta: number) => {
    const next = Math.min(projects.length - 1, Math.max(0, (cursor < 0 ? -1 : cursor) + delta));
    setCursor(next);
    const el = scrollRef.current;
    if (!el) return;
    const top = next * ROW_H;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (top + ROW_H > el.scrollTop + el.clientHeight) el.scrollTop = top + ROW_H - el.clientHeight;
  };

  return (
    <div
      ref={scrollRef}
      // ↑↓ move a row cursor, ⏎ opens it — the list-navigation contract every
      // Mac list follows. No role here: the `<table>` below already carries
      // native table/row/cell semantics, and this wrapper is just the
      // scrollable, keyboard-focusable region around it (TRA-1108 — a prior
      // `role="grid"` promised row/cell/roving-tabindex structure this view
      // never implemented).
      tabIndex={0}
      aria-label={t('projectsGrid')}
      className="flex-1 overflow-auto"
      style={
        {
          borderRadius: 12,
          border: '0.5px solid var(--separator)',
          background: 'var(--surface)',
          /* One write here instead of threading two booleans through every row:
             the pinned cells always declare the shade, this decides whether it
             has a colour. */
          '--edge-shade-left': edges.left ? 'var(--scroll-edge-shade)' : 'transparent',
          '--edge-shade-right': edges.right ? 'var(--scroll-edge-shade)' : 'transparent',
        } as CSSProperties
      }
      onScroll={handleScroll}
      onKeyDown={(e) => {
        // A focused column resize separator owns its keys; none of them are
        // list navigation (the separator also stops propagation itself).
        if ((e.target as HTMLElement | null)?.closest?.('[data-column-resize]')) return;
        if (e.key === 'ArrowDown') {
          e.preventDefault();
          moveCursor(1);
        } else if (e.key === 'ArrowUp') {
          e.preventDefault();
          moveCursor(-1);
        } else if (e.key === 'Enter' && cursor >= 0 && cursor < projects.length) {
          e.preventDefault();
          if (projects[cursor].displayStatus !== 'missing') onOpen(projects[cursor].root);
        } else if (e.key === 'Escape') {
          setCursor(-1);
          setConfirmRoot(null);
        }
      }}
    >
      {/* `.ws-table` is separated borders, not collapsed: Chromium drops
          box-shadow on cells in the collapsed model, which is why the pinned
          seams below have declared a hairline since TRA-265 and never drawn
          one. The row hairline lives on the cells there. */}
      <table
        className="ws-table text-[13px]"
        aria-label={t('projectsGrid')}
        style={{ tableLayout: 'fixed', width: totalWidth, minWidth: '100%' }}
      >
        {/* Explicit widths are what keep a long worktree name in the Project
            cell instead of letting it squeeze the columns to its right — and
            off the pane. Fixed layout honours them; the sum is the table's
            minimum width, and the wrapper scrolls horizontally past it. */}
        <colgroup>
          {COLUMN_SPECS.map((spec) => (
            <col key={spec.key} data-column={spec.key} style={{ width: widths[spec.key] }} />
          ))}
        </colgroup>
        {/* STICKY_HEADER_BG, not a bare --fill-quaternary: that token is
            translucent, so rows scrolling under a sticky header showed
            straight through the column labels. Same reason the pinned cells
            below stack their tint over --surface. */}
        <thead className="sticky top-0 z-10" style={{ background: STICKY_HEADER_BG }}>
          <tr>
            <th
              scope="col"
              data-column="select"
              className="relative px-1 py-2"
              style={{
                ...stickyCell('left', 0, STICKY_HEADER_BG, false),
                zIndex: 1,
                width: widths.select,
              }}
            >
              <SelectAllCheckbox total={projects.length} selectedCount={selected.size} onChange={onSelectAll} />
              <ColumnResizeHandle columnLabel={t('colSelect')} {...columnProps('select')} />
            </th>
            <Th
              label={t('colProject')}
              sortKey="name"
              sticky={stickyCell('left', widths.select, STICKY_HEADER_BG)}
              {...thProps}
              {...columnProps('project')}
            />
            <Th label={t('colStatus')} sortKey="status" {...thProps} {...columnProps('status')} />
            <Th
              label={t('colLastIndexed')}
              sortKey="lastIndexed"
              {...thProps}
              {...columnProps('lastIndexed')}
            />
            <Th
              label={t('colFiles')}
              sortKey="totalFiles"
              align="right"
              {...thProps}
              {...columnProps('files')}
            />
            <Th
              label={t('colSymbols')}
              sortKey="totalSymbols"
              align="right"
              {...thProps}
              {...columnProps('symbols')}
            />
            <Th
              label={t('colDeadExports')}
              tooltip={t('colDeadExportsTip')}
              sortKey="deadExports"
              align="right"
              {...thProps}
              {...columnProps('deadExports')}
            />
            <Th
              label={t('colUntested')}
              tooltip={t('colUntestedTip')}
              sortKey="untestedSymbols"
              align="right"
              {...thProps}
              {...columnProps('untested')}
            />
            <Th
              label={t('colGrade')}
              tooltip={t('colGradeTip')}
              sortKey="techDebtGrade"
              align="center"
              {...thProps}
              {...columnProps('grade')}
            />
            <Th
              label={t('colSecurity')}
              tooltip={t('colSecurityTip')}
              sortKey="securityFindings"
              align="right"
              {...thProps}
              {...columnProps('security')}
            />
            <th
              scope="col"
              data-column="actions"
              className="relative px-3 py-2 text-left text-[11px] font-medium whitespace-nowrap"
              style={{
                color: 'var(--label-secondary)',
                zIndex: 1,
                width: widths.actions,
                ...stickyCell('right', 0, STICKY_HEADER_BG),
              }}
              title={t('colActions')}
            >
              <span className="block truncate">{t('colActions')}</span>
              <ColumnResizeHandle
                columnLabel={t('colActions')}
                resizeEdge="leading"
                {...columnProps('actions')}
              />
            </th>
          </tr>
        </thead>
        <tbody>
          {padTop > 0 && (
            <tr aria-hidden="true">
              <td colSpan={COLUMN_SPECS.length} style={{ height: padTop, padding: 0 }} />
            </tr>
          )}
          {rows.map((p, i) => (
            <Row
              key={p.root}
              project={p}
              label={labelByRoot.get(p.root) ?? p.name}
              selectWidth={widths.select}
              selected={selected.has(p.root)}
              cursored={start + i === cursor}
              canMutate={canMutate}
              confirming={confirmRoot === p.root}
              onRequestRemove={setConfirmRoot}
              onCancelRemove={() => setConfirmRoot(null)}
              onSelectChange={onSelectChange}
              onOpen={onOpen}
              onReindex={onReindex}
              onRemove={(root) => {
                setConfirmRoot(null);
                onRemove(root);
              }}
              onContextMenu={(e, project) => {
                e.preventDefault();
                setMenu({ x: e.clientX, y: e.clientY, project });
              }}
            />
          ))}
          {padBottom > 0 && (
            <tr aria-hidden="true">
              <td colSpan={COLUMN_SPECS.length} style={{ height: padBottom, padding: 0 }} />
            </tr>
          )}
        </tbody>
      </table>

      {menu && (
        <ProjectContextMenu
          project={menu.project}
          label={labelByRoot.get(menu.project.root) ?? menu.project.name}
          canMutate={canMutate}
          x={menu.x}
          y={menu.y}
          onOpen={onOpen}
          onReindex={onReindex}
          onRequestRemove={setConfirmRoot}
          onClose={() => setMenu(null)}
        />
      )}
    </div>
  );
}
