#!/usr/bin/env node
/**
 * Orchestrator (AO) connector lifecycle for trace-mcp.
 *
 *   node scripts/orchestrator-connect.mjs status
 *   node scripts/orchestrator-connect.mjs connect [--preset router] [--engine ts|rust|auto]
 *   node scripts/orchestrator-connect.mjs disconnect
 *
 * Registers trace-mcp once with Orchestrator's daemon through the `ao` CLI:
 *   ao connector add trace -- <stable trace launcher> serve
 *
 * The connector is global by default (every new Orchestrator session gets it).
 * `--project` / `--exclude-project` scope it like `ao connector add`. The stable
 * launcher (`$TRACE_MCP_HOME/bin/trace`, default `~/.trace/bin/trace`) keeps the
 * registration valid across node/trace-mcp upgrades and resolves the TS or Rust
 * engine at runtime. A bare `trace` is never used: on macOS that is /usr/bin/trace.
 */

import {
  CONNECTOR_ARGS,
  CONNECTOR_KEY,
  LEGACY_KEYS,
  MANIFEST,
  VALID_ENGINES,
  VALID_PRESETS,
  connectorMatches,
  findConnector,
  findLegacyConnectors,
  listConnectors,
  orchestratorConnectorEnabled,
  pinpointConnectorDrift,
  resolveAoCli,
  resolveEngine,
  resolveHome,
  resolveRustBinary,
  resolveTraceCommand,
  runAo,
  runConnectorTest,
} from '../integrations/orchestrator/lib.mjs';

const HELP = `Usage:
  node scripts/orchestrator-connect.mjs <status|connect|disconnect> [options]

Commands:
  status       Show ao, launcher, engine and connector state (read-only)
  connect      Add/enable the \`${CONNECTOR_KEY}\` connector and verify it
  disconnect   Remove the \`${CONNECTOR_KEY}\` and legacy (${LEGACY_KEYS.join(', ')}) connectors

Options:
  --json                   Print one JSON object
  --dry-run                Show planned connector commands without running them
  --preset <name>          Set ${'TRACE_MCP_PRESET'} via connector --env (${MANIFEST.presets.all.join(', ')})
  --engine <auto|ts|rust>  Force the launcher engine via connector --env (auto = alias for rust; default: rust)
  --project <id>           Only these projects get the connector (repeatable)
  --exclude-project <id>   All projects except these get it (repeatable)
  --name <display>         Connector display name (default: ${CONNECTOR_KEY})
  --force                  Replace a connector even if stored env values would be dropped
  --no-test                Skip \`ao connector test\` after connect
  --timeout <ms>           Timeout for connector commands (default 120000)
  -h, --help               Show this help

Environment:
  TRACE_MCP_AO_BIN, TRACE_MCP_AO_CLI, AO_INSTALL_BIN_DIR   locate the ao CLI
  TRACE_MCP_HOME                                           trace-mcp state dir (default ~/.trace)
  TRACE_MCP_ENGINE, TRACE_ENGINE, TRACE_MCP_NO_RUST        engine selection
  TRACE_MCP_RUST_BIN, TRACE_MCP_RUST_CLI                   Rust engine binary
`;

function parseArgs(argv) {
  const opts = {
    command: null,
    json: false,
    dryRun: false,
    preset: null,
    engine: null,
    projects: [],
    excludeProjects: [],
    name: null,
    force: false,
    noTest: false,
    timeoutMs: 120_000,
    help: false,
  };
  const positional = [];
  const valueFlags = new Set(['preset', 'engine', 'project', 'exclude-project', 'name', 'timeout']);
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '-h' || arg === '--help') {
      opts.help = true;
      continue;
    }
    if (!arg.startsWith('--')) {
      positional.push(arg);
      continue;
    }
    let flag = arg.slice(2);
    let value;
    const eq = flag.indexOf('=');
    if (eq >= 0) {
      value = flag.slice(eq + 1);
      flag = flag.slice(0, eq);
    }
    if (valueFlags.has(flag)) {
      if (value === undefined) {
        i += 1;
        if (i >= argv.length) throw new Error(`--${flag} requires a value`);
        value = argv[i];
      }
      if (flag === 'preset') opts.preset = value;
      else if (flag === 'engine') opts.engine = value;
      else if (flag === 'project') opts.projects.push(value);
      else if (flag === 'exclude-project') opts.excludeProjects.push(value);
      else if (flag === 'name') opts.name = value;
      else if (flag === 'timeout') {
        const n = Number(value);
        if (!Number.isFinite(n) || n <= 0) throw new Error('--timeout must be a positive number');
        opts.timeoutMs = Math.floor(n);
      }
      continue;
    }
    if (flag === 'json') opts.json = true;
    else if (flag === 'dry-run') opts.dryRun = true;
    else if (flag === 'force') opts.force = true;
    else if (flag === 'no-test') opts.noTest = true;
    else throw new Error(`Unknown option --${flag}`);
  }
  if (positional.length > 1) throw new Error(`Unexpected argument: ${positional[1]}`);
  opts.command = positional[0] ?? 'status';
  if (!['status', 'connect', 'disconnect'].includes(opts.command)) {
    throw new Error(`Unknown command "${opts.command}" (use status, connect, or disconnect)`);
  }
  if (opts.preset != null && !VALID_PRESETS.has(opts.preset)) {
    throw new Error(
      `Unknown preset "${opts.preset}" (available: ${MANIFEST.presets.all.join(', ')})`,
    );
  }
  if (opts.engine != null && !VALID_ENGINES.has(opts.engine)) {
    throw new Error(
      `Unknown engine "${opts.engine}" (use ${MANIFEST.engines.supported.join(', ')})`,
    );
  }
  if (opts.projects.length && opts.excludeProjects.length) {
    throw new Error('--project and --exclude-project cannot be combined (ao connector add rule)');
  }
  return opts;
}

function summarizeConnector(connector) {
  if (!connector) return null;
  return {
    key: connector.key,
    name: connector.name,
    transport: connector.transport,
    command: connector.command,
    args: connector.args,
    url: connector.url,
    envKeys: connector.envKeys ?? [],
    enabled: connector.enabled !== false,
    status: connector.status,
    statusDetail: connector.statusDetail ?? null,
    tools: Array.isArray(connector.tools) ? connector.tools.length : 0,
    toolNames: Array.isArray(connector.tools) ? connector.tools : undefined,
    projectId: connector.projectId,
    projectIds: connector.projectIds,
    excludedProjectIds: connector.excludedProjectIds,
  };
}

function shapeMatchesIgnoringEnabled(connector, command, args) {
  if (!connector) return false;
  if (connector.transport != null && connector.transport !== 'stdio') return false;
  if (connector.command !== command) return false;
  const currentArgs = Array.isArray(connector.args) ? connector.args : [];
  return JSON.stringify(currentArgs) === JSON.stringify(args);
}

function envKeySet(connector) {
  return new Set(Array.isArray(connector?.envKeys) ? connector.envKeys : []);
}

/**
 * Display name and project scoping to carry over when an existing connector
 * is removed and re-added: `ao connector list` exposes them, and dropping
 * them would silently widen a project-scoped connector to every project.
 */
function preservedConnectorSettings(connector) {
  if (!connector) return { name: null, projects: [], excludeProjects: [] };
  const projects = [];
  const addProject = (value) => {
    if (typeof value === 'string' && value && !projects.includes(value)) projects.push(value);
  };
  addProject(connector.projectId);
  if (Array.isArray(connector.projectIds)) {
    for (const id of connector.projectIds) addProject(id);
  }
  const excludeProjects = Array.isArray(connector.excludedProjectIds)
    ? connector.excludedProjectIds.filter((id) => typeof id === 'string' && id)
    : [];
  // A name equal to the key (either trace or legacy trace-mcp) is just the
  // default; only carry an explicitly customized display name.
  const rawName = typeof connector.name === 'string' ? connector.name.trim() : '';
  const name = rawName && rawName !== connector.key && rawName !== CONNECTOR_KEY ? rawName : null;
  return { name, projects, excludeProjects };
}

function desiredEnvEntries(opts) {
  const entries = [];
  if (opts.preset != null) {
    entries.push({ name: MANIFEST.connector.env.preset, value: opts.preset });
  }
  if (opts.engine === 'ts') {
    entries.push({ name: MANIFEST.connector.env.noRust, value: '1' });
  } else if (opts.engine === 'rust') {
    entries.push({ name: MANIFEST.connector.env.engine, value: 'rust' });
  } else if (opts.engine === 'auto') {
    entries.push({ name: MANIFEST.connector.env.engine, value: 'auto' });
  }
  return entries;
}

function unwrittenEnvKeys(connector, desiredEnv) {
  if (!connector) return [];
  const desiredNames = new Set(desiredEnv.map((entry) => entry.name));
  return (connector.envKeys ?? []).filter((name) => !desiredNames.has(name));
}

function buildContext(opts, home, env, platform) {
  const aoCli = resolveAoCli({ home, env, platform });
  const launcher = resolveTraceCommand({ home, env, platform });
  const engine = resolveEngine({ home, env, platform });
  const rust = resolveRustBinary({ home, env, platform });
  return { aoCli, launcher, engine, rust };
}

function determineCommand(context) {
  // Prefer the stable/legacy launcher shim; it resolves TS/Rust at runtime.
  if (context.launcher.command) {
    return {
      command: context.launcher.command,
      source: context.launcher.source,
      executable: context.launcher.executable,
    };
  }
  // Fallback: a Rust-only install without the launcher shim.
  if (context.rust.exists && context.rust.path) {
    return { command: context.rust.path, source: 'rust-fallback', executable: true };
  }
  return { command: null, source: null, executable: false };
}

function printHuman(result) {
  const lines = [];
  lines.push(`Orchestrator ${CONNECTOR_KEY} connector (${result.command})`);
  if (result.error) lines.push(`  error:    ${result.error}`);
  if (result.aoCli) lines.push(`  ao:       ${result.aoCli}`);
  if (result.launcher?.command) {
    lines.push(`  launcher: ${result.launcher.command} (${result.launcher.source})`);
  } else {
    lines.push('  launcher: not found');
  }
  if (result.engine) {
    const engine = result.engine;
    lines.push(
      `  engine:   ${engine.effective} (configured ${engine.configured}, source ${engine.source}` +
        `${engine.fallback ? ', fallback' : ''})`,
    );
    if (engine.rustBin?.path) {
      lines.push(
        `  rust bin: ${engine.rustBin.path}${engine.rustBin.exists ? '' : ' (missing)'} [${engine.rustBin.source ?? 'unknown'}]`,
      );
    }
  }
  const c = result.connector;
  if (c) {
    lines.push(
      `  connector: key=${c.key} enabled=${c.enabled} status=${c.status} tools=${c.tools}`,
    );
    lines.push(`             command=${c.command ?? c.url} args=${JSON.stringify(c.args ?? [])}`);
    if (c.envKeys?.length) lines.push(`             envKeys=${c.envKeys.join(', ')}`);
  } else if (result.command !== 'disconnect') {
    lines.push('  connector: not registered');
  }
  if (result.legacy?.length) {
    lines.push(
      `  legacy:   ${result.legacy.map((l) => `${l.key}(enabled=${l.enabled !== false})`).join(', ')}`,
    );
  }
  if (result.drift) lines.push(`  drift:    ${result.drift}`);
  if (result.actions?.length) {
    for (const action of result.actions) {
      lines.push(`  ${action.action.padEnd(8)} ${action.key}: ${action.detail}`);
    }
  }
  if (result.test) {
    if (!result.test.ran) lines.push('  test:     skipped');
    else if (result.test.ok) {
      lines.push(`  test:     connected (${result.test.toolCount} tools)`);
    } else {
      lines.push(`  test:     FAILED — ${result.test.error}`);
    }
  }
  if (result.additionalInfo) lines.push(`  info:     ${result.additionalInfo}`);
  process.stdout.write(`${lines.join('\n')}\n`);
}

function status(opts, env) {
  const home = resolveHome(env);
  const platform = process.platform;
  const context = buildContext(opts, home, env, platform);
  if (!context.aoCli) {
    return {
      ok: false,
      exitCode: 1,
      result: {
        ok: false,
        command: 'status',
        error:
          'Orchestrator CLI (ao) not found — install Orchestrator from https://orchestrator.inc or set TRACE_MCP_AO_BIN.',
        aoCli: null,
        launcher: context.launcher.command
          ? { command: context.launcher.command, source: context.launcher.source }
          : null,
        engine: context.engine,
      },
    };
  }
  const listing = listConnectors(context.aoCli);
  if (!listing.ok) {
    return {
      ok: false,
      exitCode: 1,
      result: {
        ok: false,
        command: 'status',
        error: listing.error,
        aoCli: context.aoCli,
        launcher: context.launcher.command
          ? { command: context.launcher.command, source: context.launcher.source }
          : null,
        engine: context.engine,
      },
    };
  }
  const trace = findConnector(listing.connectors, CONNECTOR_KEY);
  const legacy = findLegacyConnectors(listing.connectors);
  const resolvedCommand = context.launcher.command ?? context.rust.path ?? null;
  const expected = { command: resolvedCommand, args: CONNECTOR_ARGS };
  const matched = Boolean(trace && connectorMatches(trace, expected.command, expected.args));
  const drift = trace
    ? pinpointConnectorDrift(trace, expected.command, expected.args)
    : 'entry-missing';
  return {
    ok: true,
    exitCode: 0,
    result: {
      ok: true,
      command: 'status',
      aoCli: context.aoCli,
      launcher: {
        command: context.launcher.command,
        source: context.launcher.source,
        executable: context.launcher.executable,
      },
      engine: context.engine,
      connector: summarizeConnector(trace),
      legacy: legacy.map(summarizeConnector),
      expected,
      matched,
      drift,
    },
  };
}

function connect(opts, env) {
  const home = resolveHome(env);
  const platform = process.platform;
  const context = buildContext(opts, home, env, platform);
  const desired = determineCommand(context);
  const actions = [];
  const resultBase = {
    command: 'connect',
    dryRun: opts.dryRun,
    aoCli: context.aoCli,
    launcher: desired.command
      ? { command: desired.command, source: desired.source, executable: desired.executable }
      : null,
    engine: context.engine,
    expected: { command: desired.command, args: CONNECTOR_ARGS },
    actions,
  };

  if (!context.aoCli) {
    return {
      ok: false,
      exitCode: 1,
      result: {
        ...resultBase,
        ok: false,
        error:
          'Orchestrator CLI (ao) not found — install Orchestrator from https://orchestrator.inc or set TRACE_MCP_AO_BIN.',
      },
    };
  }
  if (!desired.command) {
    const searched = context.launcher.candidates.map((candidate) => candidate.path).join(', ');
    return {
      ok: false,
      exitCode: 1,
      result: {
        ...resultBase,
        ok: false,
        error:
          'trace-mcp launcher not found — run `trace-mcp init` (or install the trace-mcp app), ' +
          `then retry. Searched: ${searched}`,
      },
    };
  }

  const listing = listConnectors(context.aoCli);
  if (!listing.ok) {
    return {
      ok: false,
      exitCode: 1,
      result: { ...resultBase, ok: false, error: listing.error },
    };
  }

  const connectors = listing.connectors;
  let trace = findConnector(connectors, CONNECTOR_KEY);
  const legacy = findLegacyConnectors(connectors);
  const desiredEnv = desiredEnvEntries(opts);
  const explicitEnvRequested = opts.preset != null || opts.engine != null;
  const explicitSettingsRequested =
    opts.name != null || opts.projects.length > 0 || opts.excludeProjects.length > 0;
  const explicitUpdateRequested = explicitEnvRequested || explicitSettingsRequested;
  const expectedCommand = desired.command;
  const expectedArgs = CONNECTOR_ARGS;

  const preserved = preservedConnectorSettings(trace ?? legacy[0] ?? null);
  const addArgs = (key) => {
    const args = ['connector', 'add', key];
    const displayName = opts.name ?? preserved.name;
    if (displayName) args.push('--name', displayName);
    for (const entry of desiredEnv) args.push('--env', `${entry.name}=${entry.value}`);
    let projects = opts.projects;
    let excludeProjects = opts.excludeProjects;
    if (!projects.length && !excludeProjects.length) {
      // No explicit scoping flags: keep the replaced connector's project scope.
      projects = preserved.projects;
      excludeProjects = preserved.projects.length ? [] : preserved.excludeProjects;
    }
    for (const project of projects) args.push('--project', project);
    for (const excluded of excludeProjects) args.push('--exclude-project', excluded);
    args.push('--json', '--', expectedCommand, ...expectedArgs);
    return args;
  };

  const checkEnvLoss = (connector, label) => {
    const lost = unwrittenEnvKeys(connector, desiredEnv);
    if (lost.length > 0 && !opts.force) {
      return (
        `refusing to replace ${label} because its stored env values (${lost.join(', ')}) ` +
        'are not exposed by `ao connector list`; re-run with --force to drop them or keep the connector'
      );
    }
    return null;
  };

  let refused = null;
  let needAdd = false;

  // Lingering legacy trace-mcp connectors are always migrated away, even
  // when an existing trace connector already matches. Check env loss before
  // mutating anything so a refusal leaves connector state untouched.
  for (const old of legacy) {
    const lost = checkEnvLoss(old, `${old.key} (legacy)`);
    if (lost && !refused) refused = lost;
  }

  if (trace && shapeMatchesIgnoringEnabled(trace, expectedCommand, expectedArgs)) {
    if (!refused) {
      if (!orchestratorConnectorEnabled(trace) && !explicitUpdateRequested) {
        // Re-enable in place so project scope and stored env values survive.
        if (opts.dryRun) {
          actions.push({
            action: 'would-enable',
            key: CONNECTOR_KEY,
            detail: 'connector is disabled',
          });
        } else {
          const enabled = runAo(context.aoCli, ['connector', 'enable', CONNECTOR_KEY, '--json'], {
            timeoutMs: opts.timeoutMs,
          });
          if (!enabled.ok) {
            return {
              ok: false,
              exitCode: 1,
              result: { ...resultBase, ok: false, error: enabled.error },
            };
          }
          actions.push({ action: 'enabled', key: CONNECTOR_KEY, detail: 'connector was disabled' });
        }
      } else if (explicitUpdateRequested) {
        // Explicit --preset/--engine/--name/--project/--exclude-project:
        // re-add with the desired env and settings. A disabled connector
        // reaches this branch too (the re-add enables it), and addArgs carries
        // over its project scope and display name unless overridden.
        const existingNames = envKeySet(trace);
        const desiredNames = desiredEnv.map((entry) => entry.name);
        const allCovered = [...existingNames].every((name) => desiredNames.includes(name));
        if (!allCovered) {
          // Sets `refused` only when --force is absent; --force falls through
          // to the remove/re-add below instead of reporting success unchanged.
          refused = checkEnvLoss(trace, `${CONNECTOR_KEY}`);
        }
        const updateDetail = () => {
          const parts = [];
          if (desiredNames.length) parts.push(`env ${desiredNames.join(', ')}`);
          if (explicitSettingsRequested) parts.push('scope/name');
          return `re-add${parts.length ? ` with ${parts.join(' and ')}` : ''}`;
        };
        if (!refused) {
          if (opts.dryRun) {
            actions.push({
              action: 'would-update',
              key: CONNECTOR_KEY,
              detail: updateDetail(),
            });
          } else {
            const removed = runAo(context.aoCli, ['connector', 'remove', CONNECTOR_KEY, '--json'], {
              timeoutMs: opts.timeoutMs,
            });
            if (!removed.ok) {
              return {
                ok: false,
                exitCode: 1,
                result: { ...resultBase, ok: false, error: removed.error },
              };
            }
            const added = runAo(context.aoCli, addArgs(CONNECTOR_KEY), {
              timeoutMs: opts.timeoutMs,
            });
            if (!added.ok) {
              return {
                ok: false,
                exitCode: 1,
                result: {
                  ...resultBase,
                  ok: false,
                  error: `${added.error} (connector had been removed; re-run connect with --force or check ao connector list)`,
                },
              };
            }
            actions.push({
              action: 'updated',
              key: CONNECTOR_KEY,
              detail: updateDetail(),
            });
          }
        }
      } else {
        // Canonical entry already present; keep user-configured extra env/project scope.
        actions.push({
          action: 'already_configured',
          key: CONNECTOR_KEY,
          detail: 'command, args and enabled state match',
        });
      }
    }
  } else {
    needAdd = true;
  }

  if (needAdd && !refused) {
    if (trace) {
      const lost = checkEnvLoss(trace, `${CONNECTOR_KEY}`);
      if (lost) refused = lost;
    }
  }
  if (refused) {
    return {
      ok: false,
      exitCode: 1,
      result: { ...resultBase, ok: false, error: refused },
    };
  }

  // Legacy removal runs regardless of `needAdd`: a matching trace connector
  // must not leave the old trace-mcp connector active alongside it.
  if (legacy.length) {
    if (opts.dryRun) {
      for (const old of legacy) {
        actions.push({ action: 'would-remove', key: old.key, detail: 'legacy key' });
      }
    } else {
      for (const old of legacy) {
        const removed = runAo(context.aoCli, ['connector', 'remove', old.key, '--json'], {
          timeoutMs: opts.timeoutMs,
        });
        if (!removed.ok) {
          return {
            ok: false,
            exitCode: 1,
            result: { ...resultBase, ok: false, error: removed.error },
          };
        }
        actions.push({ action: 'removed-legacy', key: old.key, detail: 'migrated to trace' });
      }
    }
  }

  if (needAdd) {
    if (opts.dryRun) {
      if (trace) {
        actions.push({
          action: 'would-remove',
          key: trace.key,
          detail: 'drifted/outdated',
        });
      }
      actions.push({
        action: 'would-add',
        key: CONNECTOR_KEY,
        detail: `ao connector add ${CONNECTOR_KEY}${desiredEnv.length ? ` --env ${desiredEnv.map((e) => e.name).join(',')}` : ''} -- ${expectedCommand} ${expectedArgs.join(' ')}`,
      });
    } else {
      if (trace) {
        const removed = runAo(context.aoCli, ['connector', 'remove', CONNECTOR_KEY, '--json'], {
          timeoutMs: opts.timeoutMs,
        });
        if (!removed.ok) {
          return {
            ok: false,
            exitCode: 1,
            result: { ...resultBase, ok: false, error: removed.error },
          };
        }
        actions.push({
          action: 'removed',
          key: CONNECTOR_KEY,
          detail: 'drifted entry replaced',
        });
      }
      const added = runAo(context.aoCli, addArgs(CONNECTOR_KEY), { timeoutMs: opts.timeoutMs });
      if (!added.ok) {
        return {
          ok: false,
          exitCode: 1,
          result: { ...resultBase, ok: false, error: added.error },
        };
      }
      actions.push({
        action: 'added',
        key: CONNECTOR_KEY,
        detail: `${expectedCommand} ${expectedArgs.join(' ')}${desiredEnv.length ? ` (env: ${desiredEnv.map((e) => `${e.name}=${e.value}`).join(', ')})` : ''}`,
      });
    }
  }

  // Refresh state and optionally test the connector end to end.
  let test = { ran: false };
  if (!opts.dryRun && !opts.noTest) {
    const tested = runConnectorTest(context.aoCli, CONNECTOR_KEY, {
      timeoutMs: opts.timeoutMs,
    });
    test = {
      ran: true,
      ok: tested.ok,
      status: tested.connector?.status ?? 'unknown',
      toolCount: tested.tools.length,
      tools: tested.tools,
      error: tested.error,
    };
    if (!tested.ok) {
      return {
        ok: false,
        exitCode: 1,
        result: {
          ...resultBase,
          ok: false,
          error: `connector test failed: ${tested.error}`,
          test,
          actions,
        },
      };
    }
  }

  let finalConnector = null;
  if (!opts.dryRun) {
    const after = listConnectors(context.aoCli);
    if (after.ok) finalConnector = findConnector(after.connectors, CONNECTOR_KEY) ?? null;
  }

  return {
    ok: true,
    exitCode: 0,
    result: {
      ...resultBase,
      ok: true,
      connector: summarizeConnector(opts.dryRun ? trace : finalConnector),
      test,
      actions,
      desiredEnvKeys: desiredEnv.map((entry) => entry.name),
    },
  };
}

function disconnect(opts, env) {
  const home = resolveHome(env);
  const platform = process.platform;
  const aoCli = resolveAoCli({ home, env, platform });
  const actions = [];
  if (!aoCli) {
    return {
      ok: false,
      exitCode: 1,
      result: {
        ok: false,
        command: 'disconnect',
        error:
          'Orchestrator CLI (ao) not found — install Orchestrator from https://orchestrator.inc or set TRACE_MCP_AO_BIN.',
        actions,
      },
    };
  }
  const listing = listConnectors(aoCli);
  if (!listing.ok) {
    return {
      ok: false,
      exitCode: 1,
      result: { ok: false, command: 'disconnect', aoCli, error: listing.error, actions },
    };
  }
  const keys = [CONNECTOR_KEY, ...LEGACY_KEYS].filter((key) =>
    listing.connectors.some((connector) => connector.key === key),
  );
  if (keys.length === 0) {
    actions.push({
      action: 'already_absent',
      key: CONNECTOR_KEY,
      detail: 'no trace connectors found',
    });
    return {
      ok: true,
      exitCode: 0,
      result: { ok: true, command: 'disconnect', aoCli, actions, connector: null },
    };
  }
  for (const key of keys) {
    if (opts.dryRun) {
      actions.push({ action: 'would-remove', key, detail: 'ao connector remove' });
      continue;
    }
    const removed = runAo(aoCli, ['connector', 'remove', key, '--json'], {
      timeoutMs: opts.timeoutMs,
    });
    if (!removed.ok) {
      return {
        ok: false,
        exitCode: 1,
        result: {
          ok: false,
          command: 'disconnect',
          aoCli,
          actions,
          error: removed.error,
        },
      };
    }
    actions.push({ action: 'removed', key, detail: 'ao connector remove' });
  }
  return {
    ok: true,
    exitCode: 0,
    result: {
      ok: true,
      command: 'disconnect',
      aoCli,
      actions,
      dryRun: opts.dryRun,
      connector: null,
    },
  };
}

async function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (err) {
    process.stderr.write(`error: ${err.message}\n\n${HELP}`);
    process.exitCode = 2;
    return;
  }
  if (opts.help) {
    process.stdout.write(HELP);
    return;
  }
  const env = process.env;
  const outcome =
    opts.command === 'status'
      ? status(opts, env)
      : opts.command === 'connect'
        ? connect(opts, env)
        : disconnect(opts, env);

  if (opts.json) {
    process.stdout.write(`${JSON.stringify(outcome.result, null, 2)}\n`);
  } else if (!outcome.ok && opts.command === 'status') {
    printHuman(outcome.result);
  } else {
    printHuman(outcome.result);
  }
  process.exitCode = outcome.exitCode;
}

main().catch((err) => {
  process.stderr.write(`error: ${err.stack || err.message}\n`);
  process.exitCode = 1;
});
