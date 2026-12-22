import { afterEach, describe, expect, it, vi } from 'vitest';
import { runStdioSession, type StdioSession } from '../router/session.js';

describe('runStdioSession bootstrap failure', () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('shuts down deterministically with exit 1 and removes its triggers', async () => {
    vi.useFakeTimers();
    const exitSpy = vi
      .spyOn(process, 'exit')
      .mockImplementation(((code?: number) => undefined) as never);
    const sessionShutdown = vi.fn(async () => {});
    const fake = {
      bootstrap: vi.fn(async () => {
        throw new Error('boom');
      }),
      shutdown: sessionShutdown,
    } as unknown as StdioSession;

    const beforeEnd = process.stdin.listenerCount('end');
    const beforeTerm = process.listenerCount('SIGTERM');

    await runStdioSession(fake);

    expect(sessionShutdown).toHaveBeenCalledWith('bootstrap-failed');
    expect(exitSpy).toHaveBeenCalledWith(1);
    expect(process.stdin.listenerCount('end')).toBe(beforeEnd);
    expect(process.listenerCount('SIGTERM')).toBe(beforeTerm);
  });
});
