// @vitest-environment jsdom
import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { AddProjectControl } from '../AddProjectControl';

describe('AddProjectControl empty state', () => {
  it('says what indexing a repository gives you', () => {
    render(<AddProjectControl onAdd={() => {}} variant="empty-state" />);
    expect(
      screen.getByText(
        'Index a repository to search its code graph, check quality and track token savings.',
      ),
    ).toBeTruthy();
  });
});
