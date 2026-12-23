#!/usr/bin/env node
/**
 * Install the trace-mcp skill / print routing instructions for Orchestrator (AO).
 *
 *   node scripts/orchestrator-skill.mjs install
 *   node scripts/orchestrator-skill.mjs install --scope project --project .
 *   node scripts/orchestrator-skill.mjs status
 *   node scripts/orchestrator-skill.mjs uninstall
 *   node scripts/orchestrator-skill.mjs print-instructions
 *
 * User scope mirrors `ao skills install`: ~/.agents/skills/trace-mcp always,
 * ~/.claude/skills/trace-mcp when ~/.claude exists. Folders are tracked with a
 * `.trace-mcp-managed` marker; a foreign `trace-mcp` skill folder is never
 * overwritten or deleted without --force on install.
 */

import {
  INSTRUCTIONS_TEMPLATE,
  MANIFEST,
  SKILL_NAME,
  SKILL_SOURCE_DIR,
  installSkillTarget,
  readInstructionsTemplate,
  resolveHome,
  resolveSkillTargets,
  skillTargetStatus,
  summarizeSkillTargets,
  uninstallSkillTarget,
} from '../integrations/orchestrator/lib.mjs';

const HELP = `Usage:
  node scripts/orchestrator-skill.mjs <install|uninstall|status|print-instructions> [options]

Commands:
  install              Copy the AO-tailored trace-mcp skill into skills folders
  uninstall            Remove only folders this integration installed
  status               Show installed / missing / foreign / outdated targets
  print-instructions   Print the copy-paste AO project instructions block

Options:
  --scope <user|project>  Install scope (default user; mirrors ao skills install)
  --project <dir>         Project root for --scope project (default: cwd)
  --dir <skills-folder>   Install into one explicit skills folder root
  --force                 Replace a foreign trace-mcp skill folder on install
  --json                  Print one JSON object
  -h, --help              Show this help

Orchestrator does not automatically read AGENTS.md unless a project rules field
points at it. Add the instructions block to agentRules/agentRulesFile,
orchestratorRules/orchestratorRulesFile or reviewerRules/reviewerRulesFile in
the project (Developer mode → Project instructions), or paste it into AGENTS.md.
`;

function parseArgs(argv) {
  const opts = {
    command: null,
    scope: 'user',
    projectDir: null,
    dir: null,
    force: false,
    json: false,
    help: false,
  };
  const positional = [];
  const valueFlags = new Set(['scope', 'project', 'dir']);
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
      if (flag === 'scope') opts.scope = value;
      else if (flag === 'project') opts.projectDir = value;
      else if (flag === 'dir') opts.dir = value;
      continue;
    }
    if (flag === 'force') opts.force = true;
    else if (flag === 'json') opts.json = true;
    else throw new Error(`Unknown option --${flag}`);
  }
  if (positional.length > 1) throw new Error(`Unexpected argument: ${positional[1]}`);
  opts.command = positional[0] ?? 'status';
  if (!['install', 'uninstall', 'status', 'print-instructions'].includes(opts.command)) {
    throw new Error(
      `Unknown command "${opts.command}" (use install, uninstall, status, or print-instructions)`,
    );
  }
  if (!['user', 'project'].includes(opts.scope)) {
    throw new Error('--scope must be user or project');
  }
  return opts;
}

function humanInstall(result) {
  const lines = [`trace-mcp AO skill (${result.command})`];
  lines.push(`  source: ${result.source}`);
  for (const entry of result.targets ?? []) {
    lines.push(
      `  ${entry.action.padEnd(16)} ${entry.target}${entry.reason ? ` — ${entry.reason}` : ''}`,
    );
  }
  if (result.targets?.some((entry) => entry.action === 'skipped-foreign')) {
    lines.push('  hint: re-run with --force only if you want to replace the existing folder');
  }
  process.stdout.write(`${lines.join('\n')}\n`);
}

function humanStatus(result) {
  const lines = [`trace-mcp AO skill status`, `  source: ${result.source}`];
  for (const entry of result.statuses ?? []) {
    lines.push(`  ${entry.status.padEnd(10)} ${entry.target}`);
  }
  if (result.summary?.allMissing) {
    lines.push('  hint: run `node scripts/orchestrator-skill.mjs install`');
  }
  process.stdout.write(`${lines.join('\n')}\n`);
}

function main() {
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
  const home = resolveHome(env);
  const platform = process.platform;

  if (opts.command === 'print-instructions') {
    const content = readInstructionsTemplate();
    const result = {
      ok: true,
      command: 'print-instructions',
      templatePath: INSTRUCTIONS_TEMPLATE,
      markers: MANIFEST.instructions.markers,
      content,
      hint:
        'Paste into project instructions (agentRulesFile/orchestratorRulesFile/reviewerRulesFile), ' +
        'orchestratorRules/reviewerRules, or AGENTS.md. Orchestrator does not read AGENTS.md by default.',
    };
    if (opts.json) process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
    else process.stdout.write(content.endsWith('\n') ? content : `${content}\n`);
    return;
  }

  const targetDirs = resolveSkillTargets({
    scope: opts.scope,
    projectDir: opts.projectDir,
    dir: opts.dir,
    home,
    env,
    platform,
  });

  if (opts.command === 'install') {
    const targets = targetDirs.map((target) => installSkillTarget(target, { force: opts.force }));
    const ok = !targets.some((entry) => entry.action === 'skipped-foreign');
    const result = {
      ok,
      command: 'install',
      source: SKILL_SOURCE_DIR,
      skill: SKILL_NAME,
      scope: opts.dir ? 'dir' : opts.scope,
      targets,
      ...(ok ? {} : { error: 'one or more targets were left untouched (foreign skill folder)' }),
    };
    if (opts.json) process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
    else humanInstall(result);
    process.exitCode = ok ? 0 : 1;
    return;
  }

  if (opts.command === 'uninstall') {
    const targets = targetDirs.map((target) => uninstallSkillTarget(target));
    const ok = !targets.some((entry) => entry.action === 'skipped-foreign');
    const result = {
      ok,
      command: 'uninstall',
      source: SKILL_SOURCE_DIR,
      skill: SKILL_NAME,
      scope: opts.dir ? 'dir' : opts.scope,
      targets,
    };
    if (opts.json) process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
    else humanInstall(result);
    process.exitCode = ok ? 0 : 1;
    return;
  }

  // status
  const statuses = targetDirs.map((target) => skillTargetStatus(target));
  const result = {
    ok: true,
    command: 'status',
    source: SKILL_SOURCE_DIR,
    skill: SKILL_NAME,
    scope: opts.dir ? 'dir' : opts.scope,
    statuses,
    summary: summarizeSkillTargets(statuses),
  };
  if (opts.json) process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
  else humanStatus(result);
}

main();
