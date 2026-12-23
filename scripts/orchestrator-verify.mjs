#!/usr/bin/env node
/**
 * Health check for trace-mcp on Orchestrator (AO).
 *
 * Read-only wrapper around:
 *   ao connector list --json
 *   ao connector test <key> --json
 * plus a direct MCP stdio handshake (initialize → tools/list → get_preset_info)
 * and TS/Rust engine resolution. Exits 0 when healthy, 1 on failure, 2 on usage.
 *
 *   node scripts/orchestrator-verify.mjs
 *   node scripts/orchestrator-verify.mjs --json --expect-preset minimal
 *   node scripts/orchestrator-verify.mjs --key trace --skip-connector-test
 */

import {
  CONNECTOR_ARGS,
  CONNECTOR_KEY,
  LEGACY_KEYS,
  MANIFEST,
  VALID_ENGINES,
  VALID_PRESETS,
  findConnector,
  findLegacyConnectors,
  listConnectors,
  pinpointConnectorDrift,
  resolveAoCli,
  resolveEngine,
  resolveHome,
  resolveSkillTargets,
  resolveTraceCommand,
  runConnectorTest,
  runMcpHandshake,
  skillTargetStatus,
  summarizeSkillTargets,
} from '../integrations/orchestrator/lib.mjs';

const HELP = `Usage:
  node scripts/orchestrator-verify.mjs [options]

Options:
  --json                     Print one JSON report
  --key <key>                Connector key to verify (default: ${CONNECTOR_KEY})
  --expect-preset <name>     Fail unless the active trace-mcp preset matches
  --preset <name>            Set TRACE_MCP_PRESET for the direct MCP handshake
  --expect-engine <name>     Fail unless the effective engine is ts or rust
  --skip-connector-test      Do not run \`ao connector test\` (use stored list state)
  --skip-mcp                 Skip the direct MCP stdio handshake
  --direct-only              Skip ao CLI checks; verify launcher/MCP directly
  --skip-skill               Skip the AO skill installation report
  --strict                   Treat warnings as failures
  --timeout <ms>             Timeout for ao connector test / MCP handshake (default 120000)
  --cwd <dir>                Working directory for the direct MCP handshake
  -h, --help                 Show this help

Exit codes: 0 healthy, 1 unhealthy, 2 usage error.
`;

function parseArgs(argv) {
  const opts = {
    json: false,
    key: CONNECTOR_KEY,
    expectPreset: null,
    preset: null,
    expectEngine: null,
    skipConnectorTest: false,
    skipMcp: false,
    directOnly: false,
    skipSkill: false,
    strict: false,
    timeoutMs: 120_000,
    cwd: null,
    help: false,
  };
  const valueFlags = new Set(['key', 'expect-preset', 'preset', 'expect-engine', 'timeout', 'cwd']);
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '-h' || arg === '--help') {
      opts.help = true;
      continue;
    }
    if (!arg.startsWith('--')) throw new Error(`Unexpected argument: ${arg}`);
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
      if (flag === 'key') opts.key = value;
      else if (flag === 'expect-preset') opts.expectPreset = value;
      else if (flag === 'preset') opts.preset = value;
      else if (flag === 'expect-engine') opts.expectEngine = value;
      else if (flag === 'cwd') opts.cwd = value;
      else if (flag === 'timeout') {
        const n = Number(value);
        if (!Number.isFinite(n) || n <= 0) throw new Error('--timeout must be a positive number');
        opts.timeoutMs = Math.floor(n);
      }
      continue;
    }
    if (flag === 'json') opts.json = true;
    else if (flag === 'skip-connector-test') opts.skipConnectorTest = true;
    else if (flag === 'skip-mcp') opts.skipMcp = true;
    else if (flag === 'direct-only') opts.directOnly = true;
    else if (flag === 'skip-skill') opts.skipSkill = true;
    else if (flag === 'strict') opts.strict = true;
    else throw new Error(`Unknown option --${flag}`);
  }
  if (opts.expectPreset != null && !VALID_PRESETS.has(opts.expectPreset)) {
    throw new Error(
      `Unknown --expect-preset "${opts.expectPreset}" (available: ${MANIFEST.presets.all.join(', ')})`,
    );
  }
  if (opts.preset != null && !VALID_PRESETS.has(opts.preset)) {
    throw new Error(
      `Unknown --preset "${opts.preset}" (available: ${MANIFEST.presets.all.join(', ')})`,
    );
  }
  if (opts.expectEngine != null && !VALID_ENGINES.has(opts.expectEngine)) {
    throw new Error(
      `Unknown --expect-engine "${opts.expectEngine}" (use ${MANIFEST.engines.supported.join(', ')})`,
    );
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
    toolCount: Array.isArray(connector.tools) ? connector.tools.length : 0,
    tools: Array.isArray(connector.tools) ? connector.tools : [],
    projectId: connector.projectId,
    projectIds: connector.projectIds,
    excludedProjectIds: connector.excludedProjectIds,
  };
}

async function verify(opts, env) {
  const home = resolveHome(env);
  const platform = process.platform;
  const checks = [];
  const add = (name, status, detail, data) => {
    checks.push({ name, status, detail, ...(data === undefined ? {} : { data }) });
  };

  const aoCli = resolveAoCli({ home, env, platform });
  const launcher = resolveTraceCommand({ home, env, platform });
  const engine = resolveEngine({ home, env, platform });

  // ---- engine / launcher -------------------------------------------------
  if (launcher.command) {
    add(
      'launcher',
      launcher.executable ? 'ok' : 'warn',
      `${launcher.command} (${launcher.source})${launcher.executable ? '' : ' is not executable'}`,
      { command: launcher.command, source: launcher.source, executable: launcher.executable },
    );
  } else if (engine.rustBin.exists) {
    add(
      'launcher',
      'warn',
      `stable launcher missing; Rust engine binary available at ${engine.rustBin.path} (${engine.rustBin.source})`,
      { command: null, rustFallback: engine.rustBin },
    );
  } else {
    add(
      'launcher',
      'fail',
      'trace-mcp launcher not found (run `trace-mcp init` or install the app; searched ~/.trace/bin/trace and legacy paths)',
    );
  }

  const engineDetail =
    `effective=${engine.effective} configured=${engine.configured} source=${engine.source}` +
    `${engine.fallback ? ' (fallback to ts)' : ''}` +
    `${engine.rustBin.path ? ` rust_bin=${engine.rustBin.path}${engine.rustBin.exists ? '' : ' (missing)'}` : ''}` +
    `${engine.note ? ` — ${engine.note}` : ''}`;
  let engineStatus = 'ok';
  if (engine.configured !== 'ts' && !engine.rustBin.exists) engineStatus = 'warn';
  if (opts.expectEngine && opts.expectEngine !== 'auto') {
    if (engine.effective !== opts.expectEngine) {
      engineStatus = 'fail';
    }
  }
  add('engine', engineStatus, engineDetail, {
    configured: engine.configured,
    effective: engine.effective,
    source: engine.source,
    fallback: engine.fallback,
    rustBin: engine.rustBin,
    launcherEnv: engine.launcherEnv,
  });

  // ---- Orchestrator connector -------------------------------------------
  let connector = null;
  let testResult = null;

  if (opts.directOnly) {
    add('ao-cli', 'warn', 'skipped (--direct-only)');
  } else if (!aoCli) {
    add(
      'ao-cli',
      'fail',
      'Orchestrator CLI (ao) not found — install Orchestrator or set TRACE_MCP_AO_BIN (or use --direct-only)',
    );
  } else {
    add('ao-cli', 'ok', aoCli);
    const listing = listConnectors(aoCli);
    if (!listing.ok) {
      add('connector-list', 'fail', listing.error);
    } else {
      connector = findConnector(listing.connectors, opts.key);
      const legacy = findLegacyConnectors(listing.connectors);
      if (connector) {
        add(
          'connector-list',
          'ok',
          `key=${connector.key} enabled=${connector.enabled !== false} status=${connector.status} tools=${(connector.tools ?? []).length}`,
          summarizeConnector(connector),
        );
      } else {
        add(
          'connector-list',
          'fail',
          `connector "${opts.key}" is not registered — run \`node scripts/orchestrator-connect.mjs connect\` or \`ao connector add ${opts.key} -- ${launcher.command ?? '<trace>'} serve\``,
        );
      }
      if (legacy.length > 0) {
        add(
          'legacy-connector',
          'warn',
          `legacy connector(s) present: ${legacy.map((l) => l.key).join(', ')} — migrate with the connect script or trace-mcp init`,
          legacy.map(summarizeConnector),
        );
      }
      if (connector) {
        if (connector.enabled === false) {
          add(
            'connector-enabled',
            'fail',
            'connector is disabled (off for new sessions) — run `ao connector enable ' +
              `${opts.key}\` or the connect script`,
          );
        } else {
          add('connector-enabled', 'ok', 'enabled for new sessions');
        }
        if (connector.transport != null && connector.transport !== 'stdio') {
          add(
            'connector-transport',
            'warn',
            `transport is ${connector.transport} (expected stdio command launched by Orchestrator); direct verification still runs only for stdio`,
          );
        } else {
          const expectedCommand = launcher.command ?? connector.command;
          const drift = pinpointConnectorDrift(connector, expectedCommand, CONNECTOR_ARGS);
          if (!drift) {
            add(
              'connector-shape',
              'ok',
              `command=${connector.command} args=${JSON.stringify(connector.args)}`,
            );
          } else if (drift === 'enabled') {
            add('connector-shape', 'fail', 'connector is disabled');
          } else {
            add(
              'connector-shape',
              'warn',
              `drift at ${drift}: command=${connector.command ?? '(missing)'} args=${JSON.stringify(connector.args ?? [])} expected command=${expectedCommand} args=${JSON.stringify(CONNECTOR_ARGS)} — run the connect script or \`trace-mcp init\``,
            );
          }
        }
      }
    }

    if (connector && !opts.skipConnectorTest) {
      testResult = runConnectorTest(aoCli, opts.key, { timeoutMs: opts.timeoutMs });
      if (testResult.connector) connector = testResult.connector;
      if (testResult.ok) {
        add(
          'connector-test',
          'ok',
          `connected — ${testResult.tools.length} tools listed by ao connector test`,
          { status: testResult.connector.status, toolCount: testResult.tools.length },
        );
      } else {
        add(
          'connector-test',
          'fail',
          `ao connector test failed: ${testResult.error}${testResult.connector?.statusDetail?.step ? ` (step: ${testResult.connector.statusDetail.step})` : ''}`,
          {
            status: testResult.connector?.status ?? 'unknown',
            statusDetail: testResult.connector?.statusDetail ?? null,
          },
        );
      }
    }

    if (connector) {
      const status = connector.status ?? 'unknown';
      if (status === 'connected') {
        add('connector-status', 'ok', 'connected');
      } else if (status === 'unchecked' && opts.skipConnectorTest) {
        add(
          'connector-status',
          'warn',
          'unchecked (connector test skipped); run `ao connector test ' + opts.key + '`',
        );
      } else if (status === 'needs_signin') {
        add(
          'connector-status',
          'fail',
          'needs_signin — user must run `ao connector connect ' + opts.key + '`',
        );
      } else if (status === 'unavailable') {
        add(
          'connector-status',
          'fail',
          `unavailable${connector.statusDetail?.step ? ` at step ${connector.statusDetail.step}` : ''}${connector.statusDetail?.error ? `: ${connector.statusDetail.error}` : ''}`,
        );
      } else {
        add('connector-status', status === 'connected' ? 'ok' : 'fail', status);
      }
      const toolCount = Array.isArray(connector.tools) ? connector.tools.length : 0;
      if (toolCount > 0) {
        add('connector-tools', 'ok', `${toolCount} tools`);
      } else if (!opts.skipConnectorTest) {
        add('connector-tools', 'fail', 'no tools listed by ao connector test');
      } else {
        add('connector-tools', 'warn', 'no tools cached in connector list (test skipped)');
      }
    }
  }

  // ---- direct MCP handshake ----------------------------------------------
  let direct = null;
  if (opts.skipMcp) {
    add('mcp-handshake', 'warn', 'skipped (--skip-mcp)');
  } else {
    const useConnector =
      connector && (connector.transport == null || connector.transport === 'stdio');
    const command = useConnector ? connector.command : (launcher.command ?? engine.rustBin.path);
    const args = useConnector
      ? Array.isArray(connector.args) && connector.args.length > 0
        ? connector.args
        : CONNECTOR_ARGS
      : CONNECTOR_ARGS;
    if (!command) {
      add(
        'mcp-handshake',
        'fail',
        'no stdio command available to test (launcher and connector command both missing)',
      );
    } else if (!useConnector && connector && connector.transport !== 'stdio') {
      add(
        'mcp-handshake',
        'warn',
        `skipped: connector transport is ${connector.transport}, not a local stdio command`,
      );
    } else {
      direct = await runMcpHandshake({
        command,
        args,
        env,
        cwd: opts.cwd ? opts.cwd : process.cwd(),
        timeoutMs: opts.timeoutMs,
        preset: opts.preset,
      });
      if (!direct.ok) {
        add(
          'mcp-handshake',
          'fail',
          `initialize/tools/list failed for ${command}: ${direct.error}`,
          {
            command,
            args,
            stderr: direct.stderr,
          },
        );
      } else {
        const info = direct.serverInfo;
        add(
          'mcp-handshake',
          'ok',
          `initialize + tools/list via ${command}: ${direct.tools.length} tools` +
            `${info?.name ? ` (${info.name}${info.version ? ` ${info.version}` : ''})` : ''}`,
          { command, args, serverInfo: info, toolCount: direct.tools.length },
        );
        if (direct.tools.length === 0) {
          add('mcp-tools', 'fail', 'tools/list returned no tools');
        } else {
          add('mcp-tools', 'ok', `${direct.tools.length} tools advertised`);
        }

        const presetInfo = direct.presetInfo;
        if (!presetInfo) {
          add(
            'preset',
            'warn',
            'get_preset_info returned no readable payload (tool deferred or absent) — preset not verified',
          );
        } else {
          const active = presetInfo.active_preset;
          const available = Array.isArray(presetInfo.available_presets)
            ? presetInfo.available_presets.map((p) => p.name ?? p)
            : [];
          const isKnown =
            VALID_PRESETS.has(active) || (typeof active === 'string' && available.includes(active));
          let presetStatus = 'ok';
          let detail =
            `active=${active} registered_tools=${presetInfo.registered_tools ?? '?'} ` +
            `advertised=${direct.tools.length}`;
          if (!active) {
            presetStatus = 'warn';
            detail = 'get_preset_info returned no active_preset';
          } else if (!isKnown) {
            presetStatus = 'fail';
            detail = `active preset "${active}" is not in the known preset list`;
          } else if (opts.expectPreset && active !== opts.expectPreset) {
            presetStatus = 'fail';
            detail += ` (expected ${opts.expectPreset})`;
          } else if (active === 'full' || active === 'standard') {
            presetStatus = 'warn';
            detail +=
              ' — heavier than the recommended minimal/router preset for Orchestrator sessions';
          } else if (active === 'router') {
            const hasBatch = direct.tools.includes('batch');
            const hasLoad = direct.tools.includes('load_tools');
            if (!hasBatch || !hasLoad) {
              presetStatus = 'warn';
              detail += ' — router preset should advertise batch and load_tools';
            }
          }
          add('preset', presetStatus, detail, {
            active,
            registeredTools: presetInfo.registered_tools,
            advertisedTools: direct.tools.length,
            availablePresets: available,
          });

          if (active && active !== 'router') {
            const core = ['search', 'get_symbol'];
            const missing = core.filter((name) => !direct.tools.includes(name));
            if (missing.length > 0) {
              add(
                'preset-tools',
                'warn',
                `preset ${active} is missing expected lookup tools: ${missing.join(', ')} (use load_tools/batch to reach deferred tools)`,
              );
            } else {
              add('preset-tools', 'ok', `lookup tools present (${core.join(', ')})`);
            }
          }
        }

        if (testResult?.ok && testResult.tools.length > 0) {
          const directCount = direct.tools.length;
          const connectorCount = testResult.tools.length;
          if (directCount !== connectorCount) {
            add(
              'preset-vs-connector',
              'warn',
              `direct handshake advertised ${directCount} tools but ao connector test listed ${connectorCount}` +
                ' — the connector may have a TRACE_MCP_PRESET env override; re-run with --preset <name> to align the direct check',
            );
          }
        }
      }
    }
  }

  // ---- skill (optional, informational) -----------------------------------
  if (!opts.skipSkill) {
    const targets = resolveSkillTargets({ scope: 'user', home, env, platform });
    const statuses = targets.map(skillTargetStatus);
    const summary = summarizeSkillTargets(statuses);
    if (summary.allInstalled) {
      add('ao-skill', 'ok', `installed at ${statuses.map((s) => s.target).join(', ')}`);
    } else if (summary.allMissing) {
      add(
        'ao-skill',
        'warn',
        'not installed (optional) — run `node scripts/orchestrator-skill.mjs install` so agents get trace-mcp routing rules',
      );
    } else {
      add('ao-skill', 'warn', `skill state: ${summary.detail}`);
    }
  }

  const failCount = checks.filter((check) => check.status === 'fail').length;
  const warnCount = checks.filter((check) => check.status === 'warn').length;
  const ok = failCount === 0 && (!opts.strict || warnCount === 0);

  return {
    ok,
    exitCode: ok ? 0 : 1,
    result: {
      ok,
      command: 'verify',
      key: opts.key,
      timestamp: new Date().toISOString(),
      cwd: process.cwd(),
      aoCli,
      launcher: {
        command: launcher.command,
        source: launcher.source,
        executable: launcher.executable,
      },
      engine,
      connector: summarizeConnector(connector),
      direct: direct
        ? {
            ok: direct.ok,
            serverInfo: direct.serverInfo ?? null,
            toolCount: direct.tools?.length ?? 0,
            tools: direct.tools ?? [],
            preset: direct.presetInfo ?? null,
            error: direct.error ?? null,
          }
        : null,
      checks,
      summary: {
        ok: checks.length - failCount - warnCount,
        warn: warnCount,
        fail: failCount,
        total: checks.length,
        strict: opts.strict,
      },
    },
  };
}

function printHuman(result) {
  const lines = [];
  lines.push(`Orchestrator trace-mcp health (${result.key})`);
  lines.push(`  ao:      ${result.aoCli ?? 'not found'}`);
  if (result.launcher?.command) {
    lines.push(`  launcher:${' '}${result.launcher.command} (${result.launcher.source})`);
  }
  if (result.engine) {
    lines.push(
      `  engine:  ${result.engine.effective} (configured ${result.engine.configured}, source ${result.engine.source}${result.engine.fallback ? ', fallback' : ''})`,
    );
  }
  lines.push('');
  for (const check of result.checks) {
    const tag = check.status === 'ok' ? '[ok]  ' : check.status === 'warn' ? '[warn]' : '[FAIL]';
    lines.push(`${tag} ${check.name}: ${check.detail}`);
  }
  lines.push('');
  const summary = result.summary;
  lines.push(
    `${result.ok ? 'HEALTHY' : 'UNHEALTHY'} — ${summary.ok} ok, ${summary.warn} warn, ${summary.fail} fail` +
      `${summary.strict ? ' (strict)' : ''}`,
  );
  process.stdout.write(`${lines.join('\n')}\n`);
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
  try {
    const outcome = await verify(opts, process.env);
    if (opts.json) {
      process.stdout.write(`${JSON.stringify(outcome.result, null, 2)}\n`);
    } else {
      printHuman(outcome.result);
    }
    process.exitCode = outcome.exitCode;
  } catch (err) {
    if (opts.json) {
      process.stdout.write(
        `${JSON.stringify({ ok: false, command: 'verify', error: err.message }, null, 2)}\n`,
      );
    } else {
      process.stderr.write(`error: ${err.stack || err.message}\n`);
    }
    process.exitCode = 1;
  }
}

main();
