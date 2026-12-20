import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

beforeEach(() => {
  // Keep detectMcpClients from executing a real Orchestrator CLI on the host.
  vi.stubEnv('PATH', '');
  vi.stubEnv('AO_INSTALL_BIN_DIR', '');
  vi.stubEnv('TRACE_MCP_AO_BIN', '');
});

afterEach(() => {
  vi.unstubAllEnvs();
});

describe('detectProject', () => {
  it('detects languages and frameworks from a real project root', async () => {
    const { detectProject } = await import('../../src/init/detector.js');
    const result = detectProject(process.cwd());

    expect(result.projectRoot).toBe(process.cwd());
    // Language names may be capitalized
    expect(result.languages.some((l) => l.toLowerCase() === 'typescript')).toBe(true);
    expect(result.packageManagers.length).toBeGreaterThan(0);
    expect(result.packageManagers.some((pm) => pm.type === 'pnpm')).toBe(true);
  });

  it('detects frameworks from package.json', async () => {
    const { detectProject } = await import('../../src/init/detector.js');
    const result = detectProject(process.cwd());
    expect(result.frameworks.length).toBeGreaterThan(0);
  });

  it('returns empty arrays for nonexistent directory', async () => {
    const { detectProject } = await import('../../src/init/detector.js');
    const result = detectProject('/tmp/nonexistent-test-dir-12345');
    expect(result.languages).toEqual([]);
    expect(result.frameworks).toEqual([]);
    expect(result.packageManagers).toEqual([]);
  });
});

describe('detectMcpClients', () => {
  it('returns array of detected clients', async () => {
    const { detectMcpClients } = await import('../../src/init/detector.js');
    const clients = detectMcpClients(process.cwd());
    expect(Array.isArray(clients)).toBe(true);
  });
});

describe('detectGuardHook', () => {
  it('returns guard hook status', async () => {
    const { detectGuardHook } = await import('../../src/init/detector.js');
    const result = detectGuardHook();
    expect(result).toHaveProperty('hasGuardHook');
  });
});
