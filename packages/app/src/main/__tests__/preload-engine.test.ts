import { describe, expect, it, vi } from 'vitest';

const { expose, invoke } = vi.hoisted(() => ({
  expose: vi.fn(),
  invoke: vi.fn(async () => ({ ok: true })),
}));

vi.mock('electron', () => ({
  contextBridge: { exposeInMainWorld: expose },
  ipcRenderer: { invoke, on: vi.fn(), removeListener: vi.fn(), send: vi.fn() },
}));

interface EngineBridge {
  getEngineStatus: () => Promise<unknown>;
  setEngine: (engine: 'rust' | 'ts') => Promise<unknown>;
  restartDaemon: () => Promise<unknown>;
}

describe('preload engine bridge', () => {
  it('exposes getEngineStatus/setEngine and routes them to the engine IPC channels', async () => {
    await import('../preload.js');
    const exposed = expose.mock.calls.find(([name]) => name === 'electronAPI');
    expect(exposed).toBeTruthy();
    const api = exposed?.[1] as EngineBridge;
    expect(typeof api.getEngineStatus).toBe('function');
    expect(typeof api.setEngine).toBe('function');

    await api.getEngineStatus();
    expect(invoke).toHaveBeenCalledWith('engine:status');

    await api.setEngine('ts');
    expect(invoke).toHaveBeenCalledWith('engine:set', 'ts');

    await api.setEngine('rust');
    expect(invoke).toHaveBeenCalledWith('engine:set', 'rust');
  });
});
