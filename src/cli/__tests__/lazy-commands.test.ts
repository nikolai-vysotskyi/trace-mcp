import { describe, expect, it } from 'vitest';
import { selectedLazyCommandKeys } from '../lazy-commands.js';

const all = (...args: string[]) => selectedLazyCommandKeys(['node', 'trace', ...args]);

describe('lazy command selection', () => {
  it('loads the addressed module for a normal command (and nothing for inline ones)', () => {
    expect(all('add', '.')).toEqual(['add']);
    expect(all('demo')).toEqual(['demo']);
    expect(all('memory', 'prune')).toEqual(['memory']);
    expect(all('list')).toEqual([]);
    expect(all('serve', '--preset', 'router')).toEqual([]);
  });

  it('loads all commands for a leading -- separator so trace -- add . dispatches', () => {
    const selected = all('--', 'add', '.');
    expect(selected.length).toBeGreaterThan(1);
    expect(selected).toContain('add');
  });

  it('loads all commands when option-leading argv contains --help/-h', () => {
    expect(all('--preset', 'router', '--help')).toContain('add');
    expect(all('--port', '3741', 'serve-http', '--help')).toContain('doctor');
    expect(all('-h').length).toBeGreaterThan(1);
    expect(all('--help').length).toBeGreaterThan(1);
  });

  it('does not load commands for ordinary option-leading argv or version', () => {
    expect(all('--preset', 'router')).toEqual([]);
    expect(all('--version')).toEqual([]);
    expect(all('-v')).toEqual([]);
  });

  it('lets a leading -v/--version win over a later --help', () => {
    expect(all('-v', '--help')).toEqual([]);
    expect(all('--version', '--help')).toEqual([]);
  });
});
