/**
 * @vitest-environment jsdom
 *
 * Missing-folder rows are pruned by the daemon; if one still reaches the
 * renderer (auto-prune disabled or the list raced the sweep) the Workspace
 * hides the row and says how many were hidden, dismissibly.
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
  it('hides missing rows and shows a dismissible notice with the count', () => {
    data = { ...OK, projects: [LIVE, MISSING] };
    render(<Workspace />);

    expect(screen.queryByLabelText('Open gone')).toBeNull();
    expect(screen.queryByLabelText('Select gone')).toBeNull();
    expect(screen.getByLabelText('Open alpha')).toBeTruthy();
    expect(
      screen.getByText('Removed 1 project whose folder no longer exists'),
    ).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }));
    expect(
      screen.queryByText('Removed 1 project whose folder no longer exists'),
    ).toBeNull();
    // The live row stays on screen after dismissing.
    expect(screen.getByLabelText('Open alpha')).toBeTruthy();
  });

  it('pluralizes the notice count', () => {
    data = {
      ...OK,
      projects: [
        LIVE,
        MISSING,
        { ...MISSING, root: '/Users/nikolai/Projects/gone-2', name: 'gone-2' },
      ],
    };
    render(<Workspace />);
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
