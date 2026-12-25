/**
 * @vitest-environment jsdom
 *
 * Missing-folder rows are pruned by the daemon (`prune_missing_projects`).
 * A row the daemon deliberately retained (flag off, or the list raced the
 * sweep) stays visible with its Remove action, and the Workspace announces
 * the removal only once the row actually disappears from the project list.
 */
import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { Workspace } from '../Workspace';
import type { ProjectViewModel } from '../types';
import type { UseWorkspaceProjectsResult } from '../useWorkspaceProjects';

const LIVE: ProjectViewModel = {
  root: '/Users/nikolai/Projects/alpha',
  name: 'alpha',
  displayStatus: 'ok',
  lastIndexed: '2026-08-29T09:00:00Z',
  totalFiles: 12,
  totalSymbols: 340,
  techDebtGrade: 'A',
  securityFindings: 0,
  deadExports: 0,
  hasMetrics: true,
  inDaemon: true,
};

const MISSING: ProjectViewModel = {
  root: '/Users/nikolai/Projects/gone',
  name: 'gone',
  displayStatus: 'missing',
  lastIndexed: null,
  totalFiles: 0,
  totalSymbols: 0,
  hasMetrics: true,
  inDaemon: true,
};

const OK: UseWorkspaceProjectsResult = {
  projects: [LIVE],
  loading: false,
  metricsLoading: false,
  refreshing: false,
  error: null,
  errorKind: null,
  daemonState: 'ok',
  connected: true,
  restarting: false,
  addProject: async () => {},
  removeProject: async () => {},
  reindexProject: async () => {},
  reindexMany: async () => {},
  removeMany: async () => {},
  refresh: async () => {},
  restartDaemon: async () => {},
};

let data: UseWorkspaceProjectsResult = OK;

vi.mock('../useWorkspaceProjects', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../useWorkspaceProjects')>()),
  useWorkspaceProjects: () => data,
}));

beforeEach(() => {
  localStorage.clear();
  localStorage.setItem('trace-mcp.workspace.view', 'table');
  data = OK;
});

describe('missing-folder projects in the Workspace', () => {
  it('keeps a retained missing row visible and removable, without a false notice', () => {
    const removeProject = vi.fn(async () => {});
    data = { ...OK, projects: [LIVE, MISSING], removeProject };
    const { rerender } = render(<Workspace />);

    // The daemon retained the row (e.g. prune_missing_projects: false), so
    // it must stay on screen and keep its Remove action (TRA-1054).
    expect(screen.getByLabelText('Open alpha')).toBeTruthy();
    const remove = screen.getByLabelText('Remove gone from the dashboard');
    expect((remove as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByTestId('missing-projects-notice')).toBeNull();

    fireEvent.click(remove);
    fireEvent.click(screen.getByRole('button', { name: 'Remove project' }));
    expect(removeProject).toHaveBeenCalledWith(MISSING.root);

    // The user's own Remove is its own confirmation — no "Removed by prune"
    // notice when the row leaves the list.
    data = { ...OK, projects: [LIVE], removeProject };
    rerender(<Workspace />);
    expect(screen.queryByTestId('missing-projects-notice')).toBeNull();
  });

  it('does not announce removal when the folder reappears and the row recovers', () => {
    const { rerender } = render(<Workspace />);
    data = { ...OK, projects: [LIVE, MISSING] };
    rerender(<Workspace />);
    expect(screen.getByLabelText('Open gone')).toBeTruthy();

    // Drive remounted / folder recreated: the row flips missing → ok and stays.
    data = {
      ...OK,
      projects: [LIVE, { ...MISSING, displayStatus: 'ok', totalFiles: 3 }],
    };
    rerender(<Workspace />);
    expect(screen.queryByTestId('missing-projects-notice')).toBeNull();
    expect(screen.getByLabelText('Open gone')).toBeTruthy();
  });

  it('announces a missing row once it disappears, and can be dismissed', () => {
    const { rerender } = render(<Workspace />);
    data = { ...OK, projects: [LIVE, MISSING] };
    rerender(<Workspace />);
    expect(screen.queryByTestId('missing-projects-notice')).toBeNull();

    // The daemon pruned it: the next list no longer carries the row.
    data = { ...OK, projects: [LIVE] };
    rerender(<Workspace />);
    expect(
      screen.getByText('Removed 1 project whose folder no longer exists'),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }));
    expect(screen.queryByTestId('missing-projects-notice')).toBeNull();
    // The live row stays on screen after dismissing.
    expect(screen.getByLabelText('Open alpha')).toBeTruthy();
  });

  it('pluralizes the notice count', () => {
    const { rerender } = render(<Workspace />);
    data = {
      ...OK,
      projects: [
        LIVE,
        MISSING,
        { ...MISSING, root: '/Users/nikolai/Projects/gone-2', name: 'gone-2' },
      ],
    };
    rerender(<Workspace />);

    data = { ...OK, projects: [LIVE] };
    rerender(<Workspace />);
    expect(
      screen.getByText('Removed 2 projects whose folders no longer exist'),
    ).toBeTruthy();
  });

  it('shows no notice when every project folder exists', () => {
    render(<Workspace />);
    expect(screen.queryByTestId('missing-projects-notice')).toBeNull();
    expect(screen.getByLabelText('Open alpha')).toBeTruthy();
  });
});
