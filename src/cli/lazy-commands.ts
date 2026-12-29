/**
 * Lazy CLI command registry.
 *
 * Every module-backed command used to be imported by `src/cli.ts` at startup,
 * which pulled each command's dependency tree (config, indexing pipeline, the
 * plugin registry, tool implementations, ...) into every invocation — even
 * `trace --version`, `trace --help`, `trace list`, or `trace serve` on the
 * common daemon-proxy path.
 *
 * This module holds only the command-name → loader table. Each loader is a
 * genuine dynamic import, so the command module (and its command tree, with
 * the same names/descriptions/options/aliases as before) is evaluated only
 * when that command is actually selected or top-level help needs the catalog.
 *
 * Ordering matches the historical `program.addCommand(...)` order exactly.
 * Type-only import: this module itself must stay dependency-free.
 */
import type { Command } from 'commander';

interface LazyCommandEntry {
  /** Every argv token that selects this module (command names + aliases). */
  names: readonly string[];
  /** Load the module and return its command(s) in registration order. */
  load: () => Promise<readonly Command[]>;
}

/**
 * Commands defined inline in `src/cli.ts` (they stay registered unconditionally
 * so no lazy load is needed for them).
 */
const INLINE_COMMANDS: ReadonlySet<string> = new Set([
  'serve',
  'serve-http',
  'index',
  'index-file',
  'setup-hooks',
  'list',
  'classify-env',
]);

/**
 * In the exact historical addCommand order. A module that exports more than
 * one command (analytics + benchmark) is one entry so loading it registers
 * both in their original relative order.
 */
const LAZY_COMMANDS: readonly LazyCommandEntry[] = [
  {
    names: ['init'],
    load: async () => [(await import('./init.js')).initCommand],
  },
  {
    names: ['demo'],
    load: async () => [(await import('./demo.js')).demoCommand],
  },
  {
    names: ['upgrade'],
    load: async () => [(await import('./upgrade.js')).upgradeCommand],
  },
  {
    names: ['add'],
    load: async () => [(await import('./add.js')).addCommand],
  },
  {
    names: ['remove'],
    load: async () => [(await import('./remove.js')).removeCommand],
  },
  {
    names: ['prune'],
    load: async () => [(await import('./prune.js')).pruneCommand],
  },
  {
    names: ['split'],
    load: async () => [(await import('./split.js')).splitCommand],
  },
  {
    names: ['doctor'],
    load: async () => [(await import('./doctor.js')).doctorCommand],
  },
  {
    names: ['savings'],
    load: async () => [(await import('./savings.js')).savingsCommand],
  },
  {
    names: ['detect-llm'],
    load: async () => [(await import('./detect-llm.js')).detectLlmCommand],
  },
  {
    names: ['consent'],
    load: async () => [(await import('./consent.js')).consentCommand],
  },
  {
    names: ['ci-report'],
    load: async () => [(await import('./ci.js')).ciReportCommand],
  },
  {
    names: ['check'],
    load: async () => [(await import('./check.js')).checkCommand],
  },
  {
    names: ['scan-security'],
    load: async () => [(await import('./scan-security.js')).scanSecurityCommand],
  },
  {
    names: ['clients'],
    load: async () => [(await import('./clients.js')).clientsCommand],
  },
  {
    names: ['bundles'],
    load: async () => [(await import('./bundles.js')).bundlesCommand],
  },
  {
    names: ['subproject', 'sub'],
    load: async () => [(await import('./subproject.js')).subprojectCommand],
  },
  {
    names: ['memory', 'mem'],
    load: async () => [(await import('./memory.js')).memoryCommand],
  },
  {
    names: ['analytics', 'benchmark'],
    load: async () => {
      const mod = await import('./analytics.js');
      return [mod.analyticsCommand, mod.benchmarkCommand];
    },
  },
  {
    names: ['eval'],
    load: async () => [(await import('./eval.js')).evalCommand],
  },
  {
    names: ['status'],
    load: async () => [(await import('./status.js')).statusCommand],
  },
  {
    names: ['visualize', 'viz'],
    load: async () => [(await import('./visualize.js')).visualizeCommand],
  },
  {
    names: ['daemon'],
    load: async () => [(await import('./daemon.js')).daemonCommand],
  },
  {
    names: ['install-app'],
    load: async () => [(await import('./install-app.js')).installAppCommand],
  },
  {
    names: ['ask'],
    load: async () => [(await import('./ask.js')).askCommand],
  },
  {
    names: ['search'],
    load: async () => [(await import('./search.js')).searchCommand],
  },
  {
    names: ['blast', 'impact'],
    load: async () => [(await import('./blast.js')).blastCommand],
  },
  {
    names: ['oneshot'],
    load: async () => [(await import('./oneshot.js')).oneshotCommand],
  },
  {
    names: ['export-security-context'],
    load: async () => [(await import('./export-security-context.js')).exportSecurityContextCommand],
  },
];

/** Locate the entry a top-level argv token names, if any. */
function entryFor(token: string | undefined): LazyCommandEntry | undefined {
  if (!token) return undefined;
  return LAZY_COMMANDS.find((entry) => entry.names.includes(token));
}

/**
 * Decide which command modules must be loaded for `argv` (node layout:
 * `[runtime, script, ...args]`).
 *
 * Rules mirror Commander's top-level dispatch:
 *  - empty argv → default `serve`; no lazy command needed.
 *  - leading `--`: Commander consumes the separator and still dispatches the
 *    following command token (`trace -- add .`); load all to match it exactly.
 *  - leading option (e.g. `--version`, `--preset`) → default serve/version,
 *    except any `--help`/`-h` in the option-leading argv makes Commander print
 *    the full command catalog, so load all then (unless `-v`/`--version` wins
 *    by coming first).
 *  - `help [target]` → load only the target's module (or all for bare/unknown).
 *  - a known module command (or alias) → load just that module.
 *  - an inline command → nothing to load.
 *  - unknown token → load all so Commander's error/suggestion text is
 *    identical to the fully-populated program (this path is a user typo).
 */
function selectedEntries(argv: readonly string[]): readonly LazyCommandEntry[] {
  const args = argv.slice(2);
  if (args.length === 0) return [];

  const first = args[0];
  if (first === '--help' || first === '-h') return LAZY_COMMANDS;
  if (first === 'help') {
    const target = entryFor(args[1]);
    return target ? [target] : LAZY_COMMANDS;
  }
  if (first === '--') return LAZY_COMMANDS;
  // Global option (e.g. --version) or a default-serve option (--preset).
  // Commander may still discover --help in the unknown option list and print
  // top-level help, which must include every lazy command.
  if (first.startsWith('-')) {
    for (const arg of args) {
      if (arg === '-v' || arg === '--version') return [];
      if (arg === '-h' || arg === '--help') return LAZY_COMMANDS;
    }
    return [];
  }

  if (INLINE_COMMANDS.has(first)) return [];
  const entry = entryFor(first);
  if (entry) return [entry];
  // Unknown command — preserve Commander's exact unknown-command diagnostics.
  return LAZY_COMMANDS;
}

/**
 * Primary command key of every lazy module group selected for `argv`.
 * Exposed for unit tests/diagnostics; does not import any command module.
 */
export function selectedLazyCommandKeys(argv: readonly string[]): string[] {
  return selectedEntries(argv).map((entry) => entry.names[0] ?? '');
}

/** Load and return only the commands needed for `argv`, in registration order. */
export async function loadLazyCommands(argv: readonly string[]): Promise<Command[]> {
  const selected = new Set(selectedEntries(argv));
  if (selected.size === 0) return [];
  const commands: Command[] = [];
  for (const entry of LAZY_COMMANDS) {
    if (!selected.has(entry)) continue;
    commands.push(...(await entry.load()));
  }
  return commands;
}
