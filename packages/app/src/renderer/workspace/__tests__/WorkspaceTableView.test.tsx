/**
 * @vitest-environment jsdom
 */
import { act, fireEvent, render, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  COLUMN_SPECS,
  COLUMN_WIDTHS_STORAGE_KEY,
  DEFAULT_COLUMN_WIDTHS,
  KEYBOARD_RESIZE_STEP,
  MIN_SCROLL_WINDOW,
  PINNED_COLUMN_KEYS,
  ROW_H,
  WINDOW_THRESHOLD,
  WorkspaceTableView,
  clampColumnWidth,
  clampColumnWidths,
  loadColumnWidths,
  maxColumnWidth,
  saveColumnWidths,
  scrollEdges,
  visibleRange,
} from '../WorkspaceTableView';
import type { ProjectViewModel, SortKey } from '../types';

const PROJECT: ProjectViewModel = {
  root: '/Projects/alpha',
  name: 'alpha',
  displayStatus: 'ok',
  lastIndexed: '2026-08-01T10:00:00Z',
  totalFiles: 12,
  totalSymbols: 340,
  deadExports: 0,
  untestedSymbols: 3,
  techDebtGrade: 'B',
  securityFindings: 2,
  hasMetrics: true,
  inDaemon: true,
};

function renderTable() {
  const { container } = render(
    <WorkspaceTableView
      projects={[PROJECT]}
      labelByRoot={new Map([[PROJECT.root, PROJECT.name]])}
      sortKey="name"
      sortDir="asc"
      onSort={() => {}}
      selected={new Set()}
      onSelectChange={() => {}}
      onSelectAll={() => {}}
      onOpen={() => {}}
      onReindex={() => {}}
      onRemove={() => {}}
      canMutate
    />,
  );
  return container;
}

/** Cells at `index` (0-based) of the header row and of the single body row. */
function column(container: HTMLElement, index: number): HTMLElement[] {
  const head = container.querySelectorAll('thead th')[index] as HTMLElement;
  const body = container.querySelectorAll('tbody td')[index] as HTMLElement;
  return [head, body];
}

// The table is wider than the 732 px viewport of the default 960×700 window;
// without frozen columns you can never see a project's name and its
// Security/Actions columns at the same time (TRA-265).
describe('WorkspaceTableView frozen columns', () => {
  it('pins the checkbox and Project columns to the left', () => {
    const container = renderTable();
    for (const cell of [...column(container, 0), ...column(container, 1)]) {
      expect(cell.style.position).toBe('sticky');
      expect(cell.style.left).not.toBe('');
      expect(cell.style.background).not.toBe('');
    }
    // Project sits immediately right of the checkbox column.
    for (const cell of column(container, 1)) {
      expect(cell.style.left).toBe('32px');
    }
  });

  it('pins the Actions column to the right', () => {
    const container = renderTable();
    const lastHeader = container.querySelectorAll('thead th').length - 1;
    const lastBody = container.querySelectorAll('tbody td').length - 1;
    expect(container.querySelectorAll('thead th')[lastHeader].textContent).toBe('Actions');
    for (const cell of [
      container.querySelectorAll('thead th')[lastHeader] as HTMLElement,
      container.querySelectorAll('tbody td')[lastBody] as HTMLElement,
    ]) {
      expect(cell.style.position).toBe('sticky');
      expect(cell.style.right).toBe('0px');
      expect(cell.style.background).not.toBe('');
    }
  });

  // At the default 960×700 window the table is 1025 px in a 707 px pane, so
  // Dead exports, Untested, Grade and Security sit under the Actions pin. The
  // seam has to shade, or the table reads as finished at Symbols (TRA-452).
  it('draws the pinned seams with a shade the scroll state can colour', () => {
    const container = renderTable();
    const cells = container.querySelectorAll('thead th, tbody td');
    const project = cells[1] as HTMLElement;
    const actions = cells[container.querySelectorAll('thead th').length - 1] as HTMLElement;
    expect(project.style.boxShadow).toContain('var(--edge-shade-left)');
    expect(actions.style.boxShadow).toContain('var(--edge-shade-right)');
    // The checkbox column is the inner half of the left pin — one shade per
    // pinned group, cast by the cell the rows actually slide under.
    expect((cells[0] as HTMLElement).style.boxShadow).toBe('');
  });

  it('shades only the side that still hides content', () => {
    // Scrolled hard left: 318 px hidden to the right, nothing to the left.
    expect(scrollEdges(0, 1025, 707)).toEqual({ left: false, right: true });
    expect(scrollEdges(318, 1025, 707)).toEqual({ left: true, right: false });
    expect(scrollEdges(160, 1025, 707)).toEqual({ left: true, right: true });
    // A table that fits its pane is not hiding anything on either side.
    expect(scrollEdges(0, 707, 707)).toEqual({ left: false, right: false });
  });

  it('keeps a two-character status label on one line', () => {
    const container = renderTable();
    const label = within(container).getByText('OK');
    expect(label.className).toContain('whitespace-nowrap');
  });

  it('leaves the scrolling middle columns unpinned', () => {
    const container = renderTable();
    for (const cell of column(container, 4)) {
      expect(cell.style.position).toBe('');
    }
  });
});

// Twelve sibling checkouts share the first 40 characters of their path; tail
// truncation hides the only part that tells them apart (TRA-292).
describe('WorkspaceTableView row content', () => {
  it('truncates the project path at the head, keeping the tail visible', () => {
    const container = renderTable();
    const path = within(container).getByTitle(PROJECT.root);
    expect(path.style.direction).toBe('rtl');
    expect(path.textContent).toBe(`\u200e${PROJECT.root}`);
  });

  it('labels every icon-only row action, including the destructive one', () => {
    const container = renderTable();
    for (const label of ['Open alpha', 'Re-index alpha', 'Remove alpha from the dashboard']) {
      expect(within(container).getByLabelText(label)).toBeTruthy();
    }
  });

  // The sticky header is painted with a translucent fill token. Without an
  // opaque backing, rows scrolling underneath showed through the column
  // labels — reproduced at 1,000 rows before this was stacked over --surface.
  it('backs the sticky header with an opaque colour, not a bare tint', () => {
    const container = renderTable();
    const bg = container.querySelector('thead')!.getAttribute('style') ?? '';
    expect(bg).toContain('var(--surface)');
  });

  it('spells the grade badge out for assistive tech', () => {
    const container = renderTable();
    expect(within(container).getByLabelText('Tech debt grade B')).toBeTruthy();
  });

  // The 24px hit target is a controls.css rule on every `input[type=checkbox]`
  // and is measured in lattice/ui/__tests__/primitives.test.tsx. What this
  // surface owns is using the real primitive, so it inherits that rule instead
  // of re-declaring a smaller inline size.
  it('renders row selection as a labelled native checkbox, not a styled div', () => {
    const container = renderTable();
    const box = within(container).getByLabelText('Select alpha') as HTMLInputElement;
    expect(box.tagName).toBe('INPUT');
    expect(box.type).toBe('checkbox');
    expect(box.style.width).toBe('');
  });

  // TRA-1054: the Open icon button is disabled for a deleted root, but the
  // row itself used to stay clickable as a bypass — clicking anywhere in the
  // row, not just the disabled button, called onOpen on a directory that no
  // longer exists.
  it('does not open a `missing` project on row click', () => {
    let opened: string | null = null;
    const { container } = render(
      <WorkspaceTableView
        projects={[{ ...PROJECT, displayStatus: 'missing' }]}
        labelByRoot={new Map([[PROJECT.root, PROJECT.name]])}
        sortKey="name"
        sortDir="asc"
        onSort={() => {}}
        selected={new Set()}
        onSelectChange={() => {}}
        onSelectAll={() => {}}
        onOpen={(root) => {
          opened = root;
        }}
        onReindex={() => {}}
        onRemove={() => {}}
        canMutate
      />,
    );
    fireEvent.click(container.querySelector('tbody tr')!);
    expect(opened).toBeNull();
  });
});

describe('visibleRange', () => {
  it('renders everything below the windowing threshold', () => {
    expect(visibleRange(WINDOW_THRESHOLD, 0, 600)).toEqual({ start: 0, end: WINDOW_THRESHOLD });
  });

  it('windows a thousand rows down to what fits plus overscan', () => {
    const { start, end } = visibleRange(1000, 100 * ROW_H, 600);
    expect(start).toBeLessThanOrEqual(100);
    expect(start).toBeGreaterThan(80);
    expect(end - start).toBeLessThan(40);
  });

  it('clamps at both ends', () => {
    expect(visibleRange(1000, 0, 600).start).toBe(0);
    expect(visibleRange(1000, 1000 * ROW_H, 600).end).toBe(1000);
  });

  it('falls back to rendering everything before the viewport is measured', () => {
    expect(visibleRange(1000, 0, 0)).toEqual({ start: 0, end: 1000 });
  });
});

// ── Resizable columns ────────────────────────────────────────────────────

function renderResizableTable(
  onSort: (key: SortKey) => void = () => {},
  onOpen: (root: string) => void = () => {},
) {
  const { container } = render(
    <WorkspaceTableView
      projects={[PROJECT]}
      labelByRoot={new Map([[PROJECT.root, PROJECT.name]])}
      sortKey="name"
      sortDir="asc"
      onSort={onSort}
      selected={new Set()}
      onSelectChange={() => {}}
      onSelectAll={() => {}}
      onOpen={onOpen}
      onReindex={() => {}}
      onRemove={() => {}}
      canMutate
    />,
  );
  return container;
}

function colWidth(container: HTMLElement, key: string): number {
  const col = container.querySelector<HTMLElement>(`col[data-column="${key}"]`);
  if (!col) throw new Error(`no col for ${key}`);
  return parseFloat(col.style.width);
}

function resizeHandle(container: HTMLElement, key: string): HTMLElement {
  const handle = container.querySelector<HTMLElement>(`[data-column-resize="${key}"]`);
  if (!handle) throw new Error(`no resize handle for ${key}`);
  return handle;
}

describe('WorkspaceTableView column resizing', () => {
  beforeEach(() => localStorage.clear());
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it('starts from fixed-layout default widths and a colgroup for every column', () => {
    const container = renderResizableTable();
    const table = container.querySelector('table') as HTMLElement;
    expect(table.style.tableLayout).toBe('fixed');
    expect(container.querySelectorAll('colgroup col')).toHaveLength(COLUMN_SPECS.length);
    for (const spec of COLUMN_SPECS) {
      expect(colWidth(container, spec.key)).toBe(spec.defaultWidth);
    }
    // Project has room for a worktree name and a sensible floor; the table's
    // minimum width is the sum of the columns so the pane scrolls horizontally
    // instead of squeezing Actions out of view.
    expect(DEFAULT_COLUMN_WIDTHS.project).toBeGreaterThanOrEqual(160);
    const total = COLUMN_SPECS.reduce((sum, spec) => sum + spec.defaultWidth, 0);
    expect(parseFloat(table.style.width)).toBe(total);
    expect(table.style.minWidth).toBe('100%');
  });

  it('drags the Project column edge live and persists the new width', () => {
    const onSort = vi.fn();
    const container = renderResizableTable(onSort);
    const handle = resizeHandle(container, 'project');
    expect(handle.getAttribute('aria-label')).toBe('Resize Project column');

    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 300 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 360 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 360 });

    expect(colWidth(container, 'project')).toBe(DEFAULT_COLUMN_WIDTHS.project + 60);
    const stored = JSON.parse(localStorage.getItem(COLUMN_WIDTHS_STORAGE_KEY)!) as Record<
      string,
      number
    >;
    expect(stored.project).toBe(DEFAULT_COLUMN_WIDTHS.project + 60);
    // Grabbing the edge is not a sort click, and the click that follows the
    // pointer sequence must not bubble to the header's onClick either.
    fireEvent.click(handle);
    expect(onSort).not.toHaveBeenCalled();
  });

  it('clamps a drag to the column minimum and to a pane-relative maximum', () => {
    const container = renderResizableTable();
    const handle = resizeHandle(container, 'project');

    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 400 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: -1000 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: -1000 });
    expect(colWidth(container, 'project')).toBe(160);

    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 400 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 10_000 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 10_000 });
    // jsdom has no layout width (clientWidth 0), so the fallback cap applies;
    // the point is that an absurd drag is bounded rather than unbounded.
    expect(colWidth(container, 'project')).toBe(maxColumnWidth('project', 0));
  });

  it('double-click resets that column to its default and persists the reset', () => {
    const container = renderResizableTable();
    const handle = resizeHandle(container, 'project');
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 300 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 380 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 380 });
    expect(colWidth(container, 'project')).toBe(320);

    fireEvent.doubleClick(handle);
    expect(colWidth(container, 'project')).toBe(DEFAULT_COLUMN_WIDTHS.project);
    const stored = JSON.parse(localStorage.getItem(COLUMN_WIDTHS_STORAGE_KEY)!) as Record<
      string,
      number
    >;
    expect(stored.project).toBe(DEFAULT_COLUMN_WIDTHS.project);
  });

  it('restores persisted widths on mount and ignores corrupt or unknown entries', () => {
    localStorage.setItem(
      COLUMN_WIDTHS_STORAGE_KEY,
      JSON.stringify({ project: 320, files: 96, bogus: 999 }),
    );
    const container = renderResizableTable();
    expect(colWidth(container, 'project')).toBe(320);
    expect(colWidth(container, 'files')).toBe(96);
    expect(colWidth(container, 'status')).toBe(DEFAULT_COLUMN_WIDTHS.status);
    expect(container.querySelector('col[data-column="bogus"]')).toBeNull();

    localStorage.setItem(COLUMN_WIDTHS_STORAGE_KEY, '{not json');
    const fallback = renderResizableTable();
    expect(colWidth(fallback, 'project')).toBe(DEFAULT_COLUMN_WIDTHS.project);
  });

  it('keeps the sticky Project offset in step with a resized select column', () => {
    localStorage.setItem(COLUMN_WIDTHS_STORAGE_KEY, JSON.stringify({ select: 48 }));
    const container = renderResizableTable();
    expect(colWidth(container, 'select')).toBe(48);
    const head = container.querySelectorAll('thead th')[1] as HTMLElement;
    const body = container.querySelectorAll('tbody td')[1] as HTMLElement;
    expect(head.style.left).toBe('48px');
    expect(body.style.left).toBe('48px');
  });

  it('sorts from the header label while the resize handle is not a sort target', () => {
    const onSort = vi.fn();
    const container = renderResizableTable(onSort);
    const symbolsHeader = within(container).getByText('Symbols').closest('th') as HTMLElement;
    fireEvent.click(symbolsHeader);
    expect(onSort).toHaveBeenCalledWith('totalSymbols');
    onSort.mockClear();

    const handle = resizeHandle(container, 'symbols');
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 100 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 100 });
    fireEvent.click(handle);
    expect(onSort).not.toHaveBeenCalled();
  });

  it('exposes every header handle as an accessible vertical separator', () => {
    const container = renderResizableTable();
    const handles = container.querySelectorAll<HTMLElement>('[role="separator"]');
    expect(handles).toHaveLength(COLUMN_SPECS.length);
    for (const handle of handles) {
      expect(handle.getAttribute('aria-orientation')).toBe('vertical');
      expect(handle.getAttribute('aria-label')).toMatch(/^Resize .+ column$/);
      expect(handle.tabIndex).toBe(0);
      expect(handle.className).toContain('ws-col-resize');
    }
    const project = resizeHandle(container, 'project');
    expect(project.getAttribute('aria-label')).toBe('Resize Project column');
    expect(project.getAttribute('aria-valuenow')).toBe(String(DEFAULT_COLUMN_WIDTHS.project));
    expect(project.getAttribute('aria-valuemin')).toBe('160');
    expect(Number(project.getAttribute('aria-valuemax'))).toBeGreaterThanOrEqual(160);
  });

  it('resizes from the keyboard with Left/Right in 16px steps', () => {
    const container = renderResizableTable();
    const handle = resizeHandle(container, 'project');
    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    expect(colWidth(container, 'project')).toBe(DEFAULT_COLUMN_WIDTHS.project + KEYBOARD_RESIZE_STEP);
    expect(handle.getAttribute('aria-valuenow')).toBe(
      String(DEFAULT_COLUMN_WIDTHS.project + KEYBOARD_RESIZE_STEP),
    );
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(colWidth(container, 'project')).toBe(DEFAULT_COLUMN_WIDTHS.project);

    for (let i = 0; i < 20; i++) fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(colWidth(container, 'project')).toBe(160);
    fireEvent.keyDown(handle, { key: 'End' });
    expect(colWidth(container, 'project')).toBe(maxColumnWidth('project', 0));
    fireEvent.keyDown(handle, { key: 'Home' });
    expect(colWidth(container, 'project')).toBe(160);
  });

  it('re-clamps persisted widths against the measured pane and on later resizes', () => {
    localStorage.setItem(COLUMN_WIDTHS_STORAGE_KEY, JSON.stringify({ project: 900 }));
    const widthSpy = vi
      .spyOn(HTMLElement.prototype, 'clientWidth', 'get')
      .mockReturnValue(700);
    let resizeCallback: (() => void) | null = null;
    class FakeResizeObserver {
      constructor(cb: () => void) {
        resizeCallback = cb;
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    }
    vi.stubGlobal('ResizeObserver', FakeResizeObserver);

    const container = renderResizableTable();
    // 700 pane - 160 scroll window - 32 select - 112 actions = 396.
    expect(colWidth(container, 'project')).toBeLessThanOrEqual(396);
    expect(
      (JSON.parse(localStorage.getItem(COLUMN_WIDTHS_STORAGE_KEY)!) as Record<string, number>)
        .project,
    ).toBeLessThanOrEqual(396);

    // Shrink the pane: the stored width must be re-clamped again, not kept at
    // a viewport-spanning sticky column.
    widthSpy.mockReturnValue(600);
    act(() => resizeCallback?.());
    // 600 - 160 - 32 - 112 = 296.
    expect(colWidth(container, 'project')).toBeLessThanOrEqual(296);
    expect(
      (JSON.parse(localStorage.getItem(COLUMN_WIDTHS_STORAGE_KEY)!) as Record<string, number>)
        .project,
    ).toBeLessThanOrEqual(296);
  });

  it('caps pinned columns collectively so the scroll window stays available', () => {
    // With the other pinned defaults (select 32 + actions 112), a 700px pane
    // leaves Project at most 700 - 160 - 32 - 112 = 396px.
    expect(maxColumnWidth('project', 700)).toBe(396);
    expect(maxColumnWidth('project', 700, { select: 32, actions: 112 })).toBe(396);

    const clamped = clampColumnWidths(
      { ...DEFAULT_COLUMN_WIDTHS, project: 900, actions: 300 },
      700,
    );
    const pinnedSum = PINNED_COLUMN_KEYS.reduce((sum, key) => sum + clamped[key], 0);
    expect(pinnedSum).toBeLessThanOrEqual(700 - MIN_SCROLL_WINDOW);
    expect(clamped.project).toBeGreaterThanOrEqual(160);
    expect(clamped.actions).toBeGreaterThanOrEqual(104);
  });

  it('caps a dragged Project column against the other pinned columns at a 700px pane', () => {
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(700);
    const container = renderResizableTable();
    const handle = resizeHandle(container, 'project');
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 300 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 10_000 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 10_000 });
    expect(colWidth(container, 'project')).toBe(396);
    const pinnedSum = PINNED_COLUMN_KEYS.reduce(
      (sum, key) => sum + colWidth(container, key),
      0,
    );
    expect(pinnedSum).toBeLessThanOrEqual(700 - MIN_SCROLL_WINDOW);
  });

  it('places the Actions handle on its leading edge and inverts the drag delta', () => {
    const container = renderResizableTable();
    const handle = resizeHandle(container, 'actions');
    expect(handle.getAttribute('data-resize-edge')).toBe('leading');
    expect(handle.style.left).toBe('0px');
    expect(handle.style.right).toBe('auto');

    // Moving the left boundary left widens the right-pinned column.
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 300 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 280 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 280 });
    expect(colWidth(container, 'actions')).toBe(DEFAULT_COLUMN_WIDTHS.actions + 20);

    // Moving it right shrinks it, clamped to the Actions minimum.
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 300 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 400 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 400 });
    expect(colWidth(container, 'actions')).toBe(104);

    // Keyboard follows the same boundary: Left widens, Right narrows.
    fireEvent.doubleClick(handle);
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(colWidth(container, 'actions')).toBe(DEFAULT_COLUMN_WIDTHS.actions + KEYBOARD_RESIZE_STEP);
    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    expect(colWidth(container, 'actions')).toBe(DEFAULT_COLUMN_WIDTHS.actions);
  });

  it('keeps navigation keys on a separator from moving the cursor or opening a project', () => {
    const onOpen = vi.fn();
    const container = renderResizableTable(() => {}, onOpen);
    const handle = resizeHandle(container, 'project');

    // Unhandled keys are not preventDefault'd, but they must not bubble.
    expect(fireEvent.keyDown(handle, { key: 'ArrowDown', cancelable: true })).toBe(true);
    expect(fireEvent.keyDown(handle, { key: 'ArrowUp', cancelable: true })).toBe(true);
    expect(fireEvent.keyDown(handle, { key: 'Enter', cancelable: true })).toBe(true);

    // If ArrowDown had bubbled, the cursor would be 0 and this Enter on the
    // scroll wrapper would open the first project.
    const wrapper = container.firstElementChild as HTMLElement;
    fireEvent.keyDown(wrapper, { key: 'Enter' });
    expect(onOpen).not.toHaveBeenCalled();
  });

  it('recomputes scroll-edge shades when a column resize changes table overflow', () => {
    let scrollWidth = 700;
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(700);
    vi.spyOn(HTMLElement.prototype, 'scrollWidth', 'get').mockImplementation(() => scrollWidth);
    const container = renderResizableTable();
    const wrapper = container.firstElementChild as HTMLElement;
    expect(wrapper.style.getPropertyValue('--edge-shade-right')).toBe('transparent');

    scrollWidth = 900;
    const handle = resizeHandle(container, 'project');
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 300 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 340 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 340 });
    expect(colWidth(container, 'project')).toBe(DEFAULT_COLUMN_WIDTHS.project + 40);
    expect(wrapper.style.getPropertyValue('--edge-shade-right')).toBe(
      'var(--scroll-edge-shade)',
    );

    scrollWidth = 700;
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, clientX: 300 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 260 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 260 });
    expect(colWidth(container, 'project')).toBe(DEFAULT_COLUMN_WIDTHS.project);
    expect(wrapper.style.getPropertyValue('--edge-shade-right')).toBe('transparent');
  });

  it('clamps relative to the container and falls back safely without storage', () => {
    expect(clampColumnWidth('project', 40, 800)).toBe(160);
    expect(clampColumnWidth('project', 10_000, 800)).toBe(Math.round(800 * 0.6));
    expect(clampColumnWidth('project', Number.NaN, 800)).toBe(DEFAULT_COLUMN_WIDTHS.project);

    // A throwing Storage is treated like a missing one — the table still works.
    const broken = {
      getItem: () => {
        throw new Error('denied');
      },
      setItem: () => {
        throw new Error('denied');
      },
    } as unknown as Storage;
    expect(loadColumnWidths(broken)).toEqual(DEFAULT_COLUMN_WIDTHS);
    expect(() => saveColumnWidths(DEFAULT_COLUMN_WIDTHS, broken)).not.toThrow();
    expect(loadColumnWidths(null)).toEqual(DEFAULT_COLUMN_WIDTHS);
  });
});
