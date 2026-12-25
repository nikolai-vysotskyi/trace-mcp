/**
 * @vitest-environment jsdom
 */
import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { Workspace } from '../Workspace';
import type { ProjectViewModel } from '../types';

const raiseLimitProject = vi.fn(async () => {});

const projects: ProjectViewModel[] = [
  {
    root: '/Users/nikolai/PhpstormProjects/general',
    name: 'general',
    displayStatus: 'error',
    error:
      'Project quarantined: file count exceeds security.max_files limit (at least 120000 found, limit 100000). Raise security.max_files for this project in config (or set it to 0 to disable the check) and reindex.',
    lastIndexed: null,
    hasMetrics: false,
    inDaemon: true,
  },
  {
    root: '/Users/nikolai/Projects/big-but-ok',
    name: 'big-but-ok',
    displayStatus: 'ok',
    warning:
      'repository has 150000 files, above the default security.max_files (100000); indexing continues under the hard ceiling.',
    lastIndexed: null,
    hasMetrics: false,
    inDaemon: true,
  },
];

vi.mock('../useWorkspaceProjects', () => ({
  useWorkspaceProjects: () => ({
    projects,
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
    raiseLimitProject,
    reindexMany: async () => {},
    removeMany: async () => {},
    refresh: async () => {},
    restartDaemon: async () => {},
  }),
}));

beforeEach(() => {
  raiseLimitProject.mockClear();
  localStorage.clear();
  localStorage.setItem('trace-mcp.workspace.view', 'table');
});

describe('Workspace limit recovery', () => {
  it('shows the full limit error and raises the limit with one click', () => {
    render(<Workspace />);
    const alert = screen.getByRole('alert');
    expect(alert.textContent).toContain(
      'file count exceeds security.max_files limit (at least 120000 found, limit 100000)',
    );
    expect(alert.textContent).toContain('above the default security.max_files');

    fireEvent.click(screen.getByRole('button', { name: 'Raise limit and index' }));
    expect(raiseLimitProject).toHaveBeenCalledWith('/Users/nikolai/PhpstormProjects/general');
  });
});
