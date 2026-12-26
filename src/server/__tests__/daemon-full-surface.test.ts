/**
 * TRA-951: a running daemon must not impose its own preset on a session.
 *
 * The daemon registers one server per project and serves every session from
 * it, so a `tools.preset` in the daemon's config used to defer those tools for
 * everybody — a session started with `--preset full` got `Tool X disabled` per
 * call, with no signal at startup. `serveFullSurface` is the seam: daemon-side
 * servers register everything, and the preset is applied per session by the
 * proxy (guarded by daemon/router/__tests__/proxy-tool-preset.test.ts).
 */
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { TraceMcpConfig } from '../../config.js';
import type { ServerHandle } from '../server.js';
import { SESSION_SCOPED_META_TOOLS } from '../tool-filter.js';

/** Usage pings this test's servers fired. */
const pings: Array<{ preset: string; toolsAdvertised: number }> = [];
vi.mock('../../telemetry/usage-ping.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../telemetry/usage-ping.js')>();
  return {
    ...actual,
    sendUsagePing: async (p: { preset: string; toolsAdvertised: number }) => {
      pings.push(p);
    },
  };
});

let tmpHome: string;
let projectRoot: string;
const handles: ServerHandle[] = [];
const closers: Array<() => void> = [];

beforeEach(() => {
  pings.length = 0;
  tmpHome = mkdtempSync(join(tmpdir(), 'trace-mcp-tra951-'));
  vi.stubEnv('TRACE_MCP_DATA_DIR', tmpHome);
  vi.resetModules();
  projectRoot = join(tmpHome, 'project');
  mkdirSync(projectRoot, { recursive: true });
  writeFileSync(join(projectRoot, 'package.json'), JSON.stringify({ name: 'p' }));
});

afterEach(() => {
  for (const h of handles.splice(0)) h.dispose();
  for (const c of closers.splice(0)) c();
  vi.unstubAllEnvs();
  vi.resetModules();
  rmSync(tmpHome, { recursive: true, force: true });
});

/** A tool that exists in `full` but not in `minimal` — the surface at stake. */
const OUTSIDE_MINIMAL = 'get_tests_for';

async function build(
  deps: Record<string, unknown>,
  overrides: Partial<TraceMcpConfig> = {},
): Promise<ServerHandle> {
  const { initializeDatabase } = await import('../../db/schema.js');
  const { Store } = await import('../../db/store.js');
  const { PluginRegistry } = await import('../../plugin-api/registry.js');
  const { ProgressState } = await import('../../progress.js');
  const { createServer } = await import('../server.js');

  const db = initializeDatabase(join(tmpHome, 'index.db'));
  closers.push(() => db.close());
  // Pinned to `full` so the preset's instruction lines are visible: the default
  // verbosity is `minimal` (ablation A1), whose short block names no
  // preset-specific tools and would make this assertion vacuous.
  const config = {
    tools: { preset: 'minimal', instructions_verbosity: 'full' },
    ...overrides,
  } as TraceMcpConfig;
  const handle = createServer(
    new Store(db),
    PluginRegistry.createWithDefaults(),
    config,
    projectRoot,
    new ProgressState(db),
    deps,
  );
  handles.push(handle);
  return handle;
}

it.each([
  { enabled: true, excluded: false, expected: true },
  { enabled: false, excluded: false, expected: false },
  { enabled: true, excluded: true, expected: false },
])('reports the registered verifier in pack JSON ($enabled, $excluded)', async (test) => {
  const handle = await build(
    {},
    {
      verify: { enabled: test.enabled } as TraceMcpConfig['verify'],
      tools: {
        preset: 'minimal',
        include: ['verify_patch'],
        exclude: test.excluded ? ['verify_patch'] : [],
      } as TraceMcpConfig['tools'],
    },
  );
  expect(handle.toolHandlers.has('verify_patch')).toBe(test.expected);
  const response = await handle.toolHandlers.get('get_task_context')!({
    task: 'create a landing page',
    mode: 'pack',
  });
  expect(JSON.parse(response.content[0].text).verificationEnabled).toBe(test.expected);
});

describe('serveFullSurface (TRA-951)', () => {
  it('a narrow preset still defers tools on a session-owned server', async () => {
    const handle = await build({});
    expect(handle.toolHandlers.has(OUTSIDE_MINIMAL)).toBe(false);
  });

  it('registers the full surface on a daemon-side server despite tools.preset', async () => {
    const handle = await build({ serveFullSurface: true });
    expect(handle.toolHandlers.has(OUTSIDE_MINIMAL)).toBe(true);
  });

  it('ignores TRACE_MCP_PRESET too — the daemon inherits the env of whoever spawned it', async () => {
    vi.stubEnv('TRACE_MCP_PRESET', 'minimal');
    const handle = await build({ serveFullSurface: true });
    expect(handle.toolHandlers.has(OUTSIDE_MINIMAL)).toBe(true);
  });

  // The regression this guards: widening the registration surface used to widen
  // `presetName` with it, so a daemon-backed session was handed the instructions
  // block for the entire catalog it never asked for — a token regression on the
  // default setup.
  it('does not widen the instructions block with the registration surface', async () => {
    const narrow = await build({});
    const wide = await build({ serveFullSurface: true });
    const instructionsOf = (h: ServerHandle): string =>
      (h.server as unknown as { server: { _options?: { instructions?: string } } }).server._options
        ?.instructions ?? '';

    expect(instructionsOf(narrow)).not.toBe('');
    expect(instructionsOf(wide)).toBe(instructionsOf(narrow));
    expect(instructionsOf(wide)).not.toContain(OUTSIDE_MINIMAL);
  });

  it("follows the client's preset when the daemon builds the session for it", async () => {
    // The daemon's own config says `minimal`; the client asked for `full`, and
    // the block it is handed has to describe what *it* can call.
    const wideClient = await build({ serveFullSurface: true, sessionPreset: 'full' });
    const narrowClient = await build({ serveFullSurface: true, sessionPreset: 'minimal' });
    const instructionsOf = (h: ServerHandle): string =>
      (h.server as unknown as { server: { _options?: { instructions?: string } } }).server._options
        ?.instructions ?? '';

    expect(instructionsOf(wideClient)).toContain(OUTSIDE_MINIMAL);
    expect(instructionsOf(narrowClient)).not.toContain(OUTSIDE_MINIMAL);
  });

  it("reports the client's preset and its advertised count in the usage ping", async () => {
    await build({ serveFullSurface: true, sessionPreset: 'minimal' });
    const ping = pings.at(-1);
    expect(ping?.preset).toBe('minimal');
    // The daemon registers ~160 tools; the session advertises 11 (9 gated
    // preset members + `batch` + `load_tools`). Counting all ten ungated
    // meta-tools here reported 19 — the pre-A1 surface, not this session's.
    expect(ping?.toolsAdvertised).toBe(11);
  });

  it('keeps session-scoped meta-tools out of batch dispatch on a shared full-surface server', async () => {
    // On a shared server `batch` runs daemon-side, where `get_preset_info` and
    // `load_tools` would answer from the daemon's full registry rather than the
    // client session's filter. ProxyBackend intercepts their top-level calls;
    // keeping them out of this map means batch cannot bypass that.
    const shared = await build({ serveFullSurface: true });
    for (const name of SESSION_SCOPED_META_TOOLS) {
      expect(shared.toolHandlers.has(name), `${name} in batch map`).toBe(false);
    }
    // Other meta-tools and `batch` itself remain dispatchable on the daemon.
    expect(shared.toolHandlers.has('get_session_analytics')).toBe(true);
    expect(shared.toolHandlers.has('batch')).toBe(true);
  });

  it('keeps session-scoped meta-tools batch-dispatchable on a session-owned full surface', async () => {
    const { initializeDatabase } = await import('../../db/schema.js');
    const { Store } = await import('../../db/store.js');
    const { PluginRegistry } = await import('../../plugin-api/registry.js');
    const { ProgressState } = await import('../../progress.js');
    const { createServer } = await import('../server.js');
    const db = initializeDatabase(join(tmpHome, 'index.db'));
    closers.push(() => db.close());
    const handle = createServer(
      new Store(db),
      PluginRegistry.createWithDefaults(),
      { tools: { preset: 'full' } } as TraceMcpConfig,
      projectRoot,
      new ProgressState(db),
      {},
    );
    handles.push(handle);
    // A local full session's own state *is* the surface batch sees, so nothing
    // is wrong with dispatching them here.
    for (const name of SESSION_SCOPED_META_TOOLS) {
      expect(handle.toolHandlers.has(name), `${name} missing locally`).toBe(true);
    }
  });

  it('sends no usage ping for a server with no client behind it', async () => {
    await build({ serveFullSurface: true, skipUsagePing: true });
    expect(pings).toEqual([]);
  });

  it('still honours tools.exclude, which is a hard restriction, not a preset', async () => {
    const { initializeDatabase } = await import('../../db/schema.js');
    const { Store } = await import('../../db/store.js');
    const { PluginRegistry } = await import('../../plugin-api/registry.js');
    const { ProgressState } = await import('../../progress.js');
    const { createServer } = await import('../server.js');
    const db = initializeDatabase(join(tmpHome, 'index.db'));
    closers.push(() => db.close());
    const handle = createServer(
      new Store(db),
      PluginRegistry.createWithDefaults(),
      { tools: { exclude: [OUTSIDE_MINIMAL] } } as TraceMcpConfig,
      projectRoot,
      new ProgressState(db),
      { serveFullSurface: true },
    );
    handles.push(handle);
    expect(handle.toolHandlers.has(OUTSIDE_MINIMAL)).toBe(false);
  });
});

// TRA-1119: `serverInfo` is what a client renders in its server list, before
// any documentation. It travels the same construction path as the preset above,
// so it is guarded here rather than in a second server-building fixture.
describe('serverInfo reaches the handshake (TRA-1119)', () => {
  it('advertises the title and description, not just the bare name', async () => {
    const { SERVER_IDENTITY } = await import('../server.js');
    const handle = await build({});
    const info = (handle.server as unknown as { server: { _serverInfo: Record<string, unknown> } })
      .server._serverInfo;

    expect(info.name).toBe('trace');
    expect(info.title).toBe(SERVER_IDENTITY.title);
    expect(info.description).toBe(SERVER_IDENTITY.description);
    expect(info.version).toBeTypeOf('string');
  });
});
