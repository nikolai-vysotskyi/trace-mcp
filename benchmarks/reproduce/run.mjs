// node benchmarks/reproduce/run.mjs <nokia|nokia-local|repos> --trace <npm version | path to dist/cli.js> [options]
// node benchmarks/reproduce/run.mjs table <manifest.json>
// See README.md for the method. Runs are sequential and resumable: a finished run is never repeated or overwritten.
import { spawn, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { parseArgs } from 'node:util';
import {
  CODEX_ISOLATION,
  changedParts,
  claudeEffortFlags,
  cleanEnv,
  jsonLines,
  limitReached,
  markdownTable,
  parseClaude,
  parseCodex,
  scrub,
  sumCalls,
  toolCounts,
  withOneshotArgs,
  oneshotExtraArgs,
} from './lib.mjs';
import { startGatewayProxy } from './gateway-proxy.mjs';
import { startProxy } from './local-proxy.mjs';
import { acquireRunnerLock, releaseRunnerLock } from './runner-lock.mjs';

const HERE = import.meta.dirname;
const { values: opt, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    trace: { type: 'string' },
    runs: { type: 'string', default: '3' },
    only: { type: 'string', default: '' },
    out: { type: 'string' },
    'timeout-min': { type: 'string', default: '45' },
    'max-usage': { type: 'string', default: '0.93' },
    'allow-api-key': { type: 'boolean', default: false },
    'dry-run': { type: 'boolean', default: false },
  },
});
const [table, file] = positionals;
if (table === 'table') {
  console.log(markdownTable(JSON.parse(fs.readFileSync(file, 'utf8')).runs));
  process.exit(0);
}
const TABLES = ['nokia', 'nokia-deepseek', 'nokia-local', 'repos'];
if (!TABLES.includes(table) || !(opt.trace || opt['dry-run'])) {
  console.error(
    'usage: run.mjs <nokia|nokia-deepseek|nokia-local|repos> --trace <version|path/to/cli.js> [--runs 3] [--only <regex>] [--out <dir>] [--dry-run]',
  );
  process.exit(2);
}

const load = (f) => JSON.parse(fs.readFileSync(path.join(HERE, f), 'utf8'));
const config = load(`${table}.json`);
if (typeof config.tasks === 'string') config.tasks = load(config.tasks).tasks;
const only = new RegExp(opt.only);
const plan = [];
// Repeats are the outer loop, so a run cut short by a limit still leaves equal n in the finished rounds.
// The arm order flips every round, so neither arm always runs first.
for (let n = 1; n <= Number(opt.runs); n++) {
  const arms = n % 2 ? config.arms : config.arms.toReversed();
  for (const cell of config.cells)
    for (const effort of cell.efforts)
      for (const task of config.tasks)
        for (const arm of arms) {
          const id = [task.id, cell.model, effort, arm, `r${n}`].join('_');
          if (only.test(id)) plan.push({ id, task, cell, effort, arm, n });
        }
}
if (opt['dry-run']) {
  console.log(`${plan.map((p) => p.id).join('\n')}\n${plan.length} runs`);
  process.exit(0);
}

const outArg = path.resolve(opt.out ?? path.join(os.tmpdir(), `trace-bench-${table}`));
fs.mkdirSync(outArg, { recursive: true });
const out = fs.realpathSync(outArg);
const tools = path.join(out, 'tools');
const runsDir = path.join(out, 'runs');
fs.mkdirSync(runsDir, { recursive: true });
fs.mkdirSync(tools, { recursive: true });

/** One runner per result directory: a second live runner is refused before any work starts. */
const runnerLock = (() => {
  try {
    return acquireRunnerLock(out);
  } catch (err) {
    if (err.code !== 'ELOCKED') throw err;
    console.error(err.message);
    process.exit(2);
  }
})();
process.on('exit', () => releaseRunnerLock(runnerLock));
for (const [signal, code] of [
  ['SIGINT', 130],
  ['SIGTERM', 143],
  ['SIGHUP', 129],
]) {
  process.on(signal, () => {
    releaseRunnerLock(runnerLock);
    // While a run is active, exec() has its own handler that stops the child process group first.
    if (process.listenerCount(signal) <= 1) process.exit(code);
  });
}

const sh = (bin, args, options = {}) => {
  const r = spawnSync(bin, args, { encoding: 'utf8', ...options });
  if (r.status !== 0 && !options.allowFail)
    throw new Error(`${bin} ${args.join(' ')} failed: ${r.stderr || r.error}`);
  return (r.stdout ?? '').trim();
};
const isPath = fs.existsSync(opt.trace);
sh('npm', [
  'install',
  '--prefix',
  tools,
  '--no-audit',
  '--no-fund',
  'playwright-core@1.66.1',
  ...(isPath ? [] : [`trace-mcp@${opt.trace}`]),
]);
const TRACE = isPath
  ? path.resolve(opt.trace)
  : path.join(tools, 'node_modules/trace-mcp/dist/cli.js');
const version = (bin) => sh(bin, ['--version'], { allowFail: true }) || null;
const clis = [...new Set(plan.map((p) => p.cell.cli))];
const versions = {
  trace_mcp: sh('node', [TRACE, '--version']),
  trace_mcp_commit: isPath
    ? sh('git', ['-C', path.dirname(TRACE), 'rev-parse', 'HEAD'], { allowFail: true }) || null
    : null,
  harness_commit:
    sh('git', ['-C', HERE, 'describe', '--always', '--dirty', '--abbrev=40', '--exclude=*'], {
      allowFail: true,
    }) || null,
  node: process.version,
  os: `${os.platform()} ${os.release()} ${os.arch()}`,
  ...Object.fromEntries(clis.map((c) => [c, version(c)])),
};

const sha = (files) => {
  const hash = createHash('sha256');
  for (const f of files) hash.update(path.basename(f)).update(fs.readFileSync(f));
  return hash.digest('hex');
};
const harnessFiles = fs.globSync(['*.mjs', '*.json', 'checks/*'], { cwd: HERE }).sort();
const extraOneshotArgs = oneshotExtraArgs(process.env);
/** Runs may only share a directory, and so a table, if all of this is the same. */
const measurement = {
  trace_mcp: versions.trace_mcp,
  trace_mcp_commit: versions.trace_mcp_commit,
  trace_mcp_sha256: sha([TRACE]),
  harness_sha256: sha(harnessFiles.map((f) => path.join(HERE, f))),
  timeout_min: opt['timeout-min'],
  // Omitted when unset, so directories recorded before this field still resume.
  ...(extraOneshotArgs.length && { oneshot_args: extraOneshotArgs.join(' ') }),
};
const manifestFile = path.join(out, 'manifest.json');
if (fs.existsSync(manifestFile)) {
  const before = JSON.parse(fs.readFileSync(manifestFile, 'utf8')).measurement ?? {};
  const changed = changedParts(before, measurement);
  if (changed.length) {
    console.error(
      `${out} holds another measurement (different ${changed.join(', ')}). Use a new --out directory.`,
    );
    process.exit(2);
  }
} else if (fs.readdirSync(runsDir).length) {
  console.error(`${out} has runs but no manifest. Use a new --out directory.`);
  process.exit(2);
}

/** Runs in its own process group so that a timeout also stops grandchildren. */
function exec(argv, { cwd, env, dir }) {
  return new Promise((resolve) => {
    const [o, e] = ['stdout.txt', 'stderr.txt'].map((f) => fs.openSync(path.join(dir, f), 'w'));
    const started = performance.now();
    const child = spawn(argv[0], argv.slice(1), {
      cwd,
      env,
      detached: true,
      stdio: ['ignore', o, e],
    });
    let timedOut = false;
    const stop = () => {
      try {
        process.kill(-child.pid, 'SIGKILL');
      } catch {
        // Already gone.
      }
    };
    const timer = setTimeout(() => {
      timedOut = true;
      stop();
    }, Number(opt['timeout-min']) * 60_000);
    const interrupts = [
      ['SIGINT', 130],
      ['SIGTERM', 143],
      ['SIGHUP', 129],
    ].map(([signal, code]) => {
      const handler = () => {
        stop();
        process.exit(code);
      };
      process.once(signal, handler);
      return [signal, handler];
    });
    const done = (code) => {
      clearTimeout(timer);
      for (const [signal, handler] of interrupts) process.off(signal, handler);
      const read = (f) => fs.readFileSync(path.join(dir, f), 'utf8');
      const seconds = Math.round((performance.now() - started) / 100) / 10;
      resolve({ code, timedOut, seconds, stdout: read('stdout.txt'), stderr: read('stderr.txt') });
    };
    child.on('error', (err) => {
      fs.writeFileSync(path.join(dir, 'stderr.txt'), String(err));
      done(-1);
    });
    child.on('close', done);
  });
}

/** macOS only: the agent may write to its own run directory and its CLI's state, not to the rest of the home directory. */
function sandbox(dir) {
  if (process.platform !== 'darwin') return [];
  const home = os.homedir();
  const profile = path.join(dir, 'sandbox.sb');
  fs.writeFileSync(
    profile,
    `(version 1)\n(allow default)\n(deny file-write* (subpath "${home}"))\n(allow file-write* (subpath "${home}/.claude") (subpath "${home}/Library")\n  (regex #"^${home.replaceAll('.', '\\.')}/\\.claude\\.json") (subpath "${dir}"))\n`,
  );
  return ['sandbox-exec', '-f', profile];
}

function agentArgv({ cell, effort, task, arm }, dir) {
  const prompt = task.prompt;
  if (cell.cli === 'claude') {
    const mcp = path.join(dir, 'mcp.json');
    const servers =
      arm === 'mcp' ? { trace: { command: process.execPath, args: [TRACE, 'serve'] } } : {};
    fs.writeFileSync(mcp, JSON.stringify({ mcpServers: servers }));
    const allowed = 'Bash,Read,Write,Edit,Grep,Glob,ToolSearch,Agent,Skill,TodoWrite';
    return [
      ...sandbox(dir),
      ...['claude', '-p', prompt, '--model', cell.model],
      ...claudeEffortFlags(effort, path.join(dir, 'effort.hook')),
      ...['--setting-sources', 'project,local', '--strict-mcp-config', '--mcp-config', mcp],
      ...['--output-format', 'stream-json', '--verbose', '--no-session-persistence'],
      ...[
        '--permission-mode',
        'acceptEdits',
        '--allowedTools',
        arm === 'mcp' ? `${allowed},mcp__trace` : allowed,
      ],
    ];
  }
  if (cell.cli === 'codex') {
    const mcp =
      arm === 'mcp'
        ? [
            '-c',
            `mcp_servers.trace.command=${JSON.stringify(process.execPath)}`,
            '-c',
            `mcp_servers.trace.args=${JSON.stringify([TRACE, 'serve'])}`,
          ]
        : [];
    return [
      'codex',
      'exec',
      '--json',
      ...CODEX_ISOLATION,
      '-c',
      `model_reasoning_effort="${effort}"`,
      ...mcp,
      '-s',
      'workspace-write',
      '-m',
      cell.model,
      prompt,
    ];
  }
  return [
    'opencode',
    'run',
    '--standalone',
    '--auto',
    '--format',
    'json',
    '-m',
    `${cell.provider ?? 'local'}/${cell.model}#${effort}`,
    prompt,
  ];
}

function oneshotArgv({ cell, effort, task }, proj) {
  const where = cell.cli === 'opencode' ? [] : ['--via', cell.cli];
  const model = cell.cli === 'opencode' ? cell.model_id : cell.model;
  const mode = task.kind === 'answer' ? ['--mode', 'answer'] : [];
  return withOneshotArgs(
    [
      process.execPath,
      TRACE,
      'oneshot',
      '--task',
      task.prompt,
      '--root',
      proj,
      '--model',
      model,
      '--effort',
      cell.oneshot_effort?.[effort] ?? effort,
      '--json',
      ...mode,
      ...where,
    ],
    process.env,
  );
}

/** A fresh project per run: empty for page tasks, a clean checkout of the pinned commit for repository tasks. */
function prepare(task, proj, env) {
  const git = (...args) => sh('git', ['-C', proj, ...args], { env });
  if (task.repo) {
    const cache = path.join(out, 'repos', task.id);
    if (!fs.existsSync(path.join(cache, '.ready'))) {
      fs.rmSync(cache, { recursive: true, force: true });
      fs.mkdirSync(cache, { recursive: true });
      const at = (...args) => sh('git', ['-C', cache, ...args]);
      at('init', '-q');
      at('fetch', '-q', '--depth', '1', task.repo, task.commit);
      at('checkout', '-q', 'FETCH_HEAD');
      fs.rmSync(path.join(cache, '.git'), { recursive: true });
      // The commands are fixed strings from repos.json; the path reaches the shell only as a variable.
      const setupEnv = { ...env, BENCH_DEPS: `${cache}.deps` };
      for (const c of task.setup ?? []) sh('/bin/sh', ['-c', c], { cwd: cache, env: setupEnv });
      fs.writeFileSync(path.join(cache, '.ready'), '');
    }
    fs.cpSync(cache, proj, { recursive: true, verbatimSymlinks: true });
    fs.rmSync(path.join(proj, '.ready'));
  } else fs.mkdirSync(proj);
  git('init', '-q');
  git('add', '-A');
  git('commit', '-q', '--allow-empty', '-m', 'baseline');
}

/** The same active OpenCode credential the CLI reads, so both arms use one account. Never printed. */
function activeOpencodeCredential(db) {
  const rows = sh('sqlite3', [
    db,
    "select value from credential where integration_id='opencode' and active=1",
  ]);
  for (const row of rows.split('\n')) {
    try {
      const value = JSON.parse(row);
      const token =
        value.type === 'key' ? value.key : value.type === 'oauth' ? value.access : undefined;
      if (typeof token === 'string' && token) return token;
    } catch {
      // Try the next active row.
    }
  }
  throw new Error('no active OpenCode credential in the copied database');
}

function findPage(proj) {
  const pages = fs
    .globSync('**/*.html', { cwd: proj, exclude: (f) => f === 'node_modules' || f === '.git' })
    .sort((a, b) => a.split(path.sep).length - b.split(path.sep).length || a.localeCompare(b));
  return pages.find((p) => path.basename(p) === 'index.html') ?? pages[0];
}

/** The same rule for every arm. Returns { passed, ... } with the evidence. */
function judge(task, proj, dir, env, answer) {
  if (task.kind === 'answer') {
    const facts = Object.fromEntries(
      Object.entries(task.facts).map(([k, re]) => [k, new RegExp(re, 'i').test(answer)]),
    );
    return { passed: Object.values(facts).every(Boolean), facts };
  }
  if (task.kind === 'edit') {
    for (const [to, from] of Object.entries(task.check_files ?? {}))
      fs.cpSync(path.join(HERE, from), path.join(proj, to));
    const checks = task.checks.map((c) => {
      const r = spawnSync('/bin/sh', ['-c', c], {
        cwd: proj,
        env,
        encoding: 'utf8',
        timeout: 600_000,
      });
      return {
        command: c,
        exit: r.status,
        tail: r.status ? (r.stdout + r.stderr).slice(-600) : undefined,
      };
    });
    return { passed: checks.every((c) => c.exit === 0), checks };
  }
  const page = findPage(proj);
  if (!page) return { passed: false, reason: 'no page produced' };
  const source = fs
    .globSync('**/*.{html,js,mjs,css}', {
      cwd: proj,
      exclude: (f) => f === 'node_modules' || f === '.git',
    })
    .map((f) => fs.readFileSync(path.join(proj, f), 'utf8'))
    .join('\n');
  const features = Object.fromEntries(
    Object.entries(task.features).map(([k, all]) => [
      k,
      all.every((re) => new RegExp(re, 'i').test(source)),
    ]),
  );
  const result = path.join(dir, 'page.json');
  const r = spawnSync(
    process.execPath,
    [
      path.join(HERE, 'page-check.mjs'),
      path.join(proj, page),
      result,
      path.join(dir, 'screenshot.png'),
    ],
    {
      env: { ...process.env, BENCH_TOOLS: tools },
      encoding: 'utf8',
      timeout: 1_500_000,
    },
  );
  if (!fs.existsSync(result)) throw new Error(`page check could not start: ${r.stderr}`);
  const checked = JSON.parse(fs.readFileSync(result, 'utf8'));
  const screenshot = fs.existsSync(path.join(dir, 'screenshot.png')) ? 'screenshot.png' : null;
  const passed =
    !checked.load_errors.length && checked.rendered && Object.values(features).every(Boolean);
  return { passed, page, features, ...checked, screenshot };
}

/** opencode exits 1 after a finished answer when it had to cancel a prompt nobody could answer. */
function finished(cli, r) {
  if (r.timedOut) return false;
  const tail = r.stdout.trim().split('\n').slice(-2);
  return (
    r.code === 0 ||
    (cli === 'opencode' &&
      /"reason":"stop"/.test(tail[0]) &&
      /Cancelled a request for input/.test(tail[1]))
  );
}

async function runOne(p) {
  const { cell, effort, task, arm } = p;
  const dir = path.join(runsDir, p.id);
  const [proj, calls, traceHome] = ['proj', 'calls', 'trace'].map((d) => path.join(dir, d));
  fs.mkdirSync(calls, { recursive: true });
  fs.mkdirSync(traceHome);
  fs.writeFileSync(
    path.join(traceHome, '.config.json'),
    '{"auto_update":false,"auto_spawn_daemon":false,"telemetry":{"enabled":false}}',
  );
  const env = {
    ...cleanEnv(process.env, opt['allow-api-key']),
    ...{
      TRACE_MCP_DATA_DIR: traceHome,
      TRACE_MCP_HOME: traceHome,
      TRACE_MCP_NO_DAEMON: '1',
      TRACE_MCP_DAEMON_PORT: '39999',
    },
    ...{ TRACE_MCP_ALLOW_TEST_ROOTS: '1', TRACE_MCP_AI_CONSENT: '1' },
    TRACE_MCP_ONESHOT_TIMEOUT_MS: String(Number(opt['timeout-min']) * 60_000),
    ...{
      CLAUDE_CODE_DISABLE_AUTO_MEMORY: '1',
      ENABLE_CLAUDEAI_MCP_SERVERS: 'false',
      RUST_LOG: 'codex_otel=info',
    },
    ...{ GIT_AUTHOR_NAME: 'bench', GIT_AUTHOR_EMAIL: 'bench@example.invalid' },
    ...{ GIT_COMMITTER_NAME: 'bench', GIT_COMMITTER_EMAIL: 'bench@example.invalid' },
  };
  for (const [k, v] of Object.entries(task.env ?? {}))
    env[k] = v
      .replaceAll('{deps}', path.join(out, 'repos', `${task.id}.deps`))
      .replaceAll('{proj}', proj);
  prepare(task, proj, env);

  let proxy;
  if (cell.cli === 'opencode' && cell.remote) {
    if (cell.provider !== 'opencode-go')
      throw new Error(
        `${p.id}: no credential/config template for remote provider ${cell.provider}`,
      );
    const authDb = process.env.BENCH_OPENCODE_AUTH_DB;
    if (!authDb || !fs.existsSync(authDb))
      throw new Error(
        'BENCH_OPENCODE_AUTH_DB must point to an isolated opencode credential database',
      );
    proxy = await startGatewayProxy(cell.base_url);
    const config = path.join(dir, 'xdg', 'opencode');
    fs.mkdirSync(config, { recursive: true });
    for (const suffix of ['', '-wal', '-shm'])
      if (fs.existsSync(`${authDb}${suffix}`))
        fs.copyFileSync(`${authDb}${suffix}`, path.join(config, `opencode.db${suffix}`));
    fs.writeFileSync(
      path.join(config, 'opencode.json'),
      JSON.stringify({ providers: { [cell.provider]: { settings: { baseURL: proxy.url } } } }),
    );
    for (const v of ['CONFIG', 'DATA', 'STATE', 'CACHE'])
      env[`XDG_${v}_HOME`] = path.join(dir, 'xdg');
    // Both the CLI and the pinned oneshot use the active OpenCode credential from the copied
    // database (oneshot auto-key only applies to opencode.ai base URLs, the recording proxy is local).
    Object.assign(env, {
      OPENCODE_DISABLE_CLAUDE_CODE: '1',
      TRACE_MCP_ONESHOT_BASE_URL: proxy.url,
    });
    if (arm === 'with')
      env.TRACE_MCP_ONESHOT_API_KEY = activeOpencodeCredential(path.join(config, 'opencode.db'));
  } else if (cell.cli === 'opencode') {
    proxy = await startProxy(process.env.BENCH_LOCAL_BASE_URL ?? cell.base_url, effort);
    const config = path.join(dir, 'xdg', 'opencode');
    fs.mkdirSync(config, { recursive: true });
    const model = {
      modelID: cell.model_id,
      limit: cell.limit,
      variants: [{ id: effort, body: { reasoning_effort: effort } }],
    };
    const provider = {
      package: '@opencode/ai/providers/openai-compatible',
      settings: { baseURL: proxy.url, apiKey: 'local' },
      models: { [cell.model]: model },
    };
    fs.writeFileSync(
      path.join(config, 'opencode.json'),
      JSON.stringify({ providers: { local: provider } }),
    );
    for (const v of ['CONFIG', 'DATA', 'STATE', 'CACHE'])
      env[`XDG_${v}_HOME`] = path.join(dir, 'xdg');
    Object.assign(env, {
      OPENCODE_DISABLE_CLAUDE_CODE: '1',
      TRACE_MCP_ONESHOT_BASE_URL: proxy.url,
      TRACE_MCP_ONESHOT_API_KEY: 'local',
    });
  }
  let index_seconds = null;
  let indexed_files = null;
  if (arm !== 'without') {
    const t = performance.now();
    const log = sh(process.execPath, [TRACE, 'add', proj], { cwd: proj, env });
    indexed_files = Number(/Indexed: (\d+) files/.exec(log)?.[1] ?? Number.NaN);
    if (task.repo && !indexed_files)
      console.warn(`${p.id}: trace-mcp indexed no files of this repository`);
    index_seconds = Math.round((performance.now() - t) / 100) / 10;
  }
  if (arm === 'with') {
    const recorder = path.join(HERE, 'record-cli.mjs');
    Object.assign(env, {
      BENCH_CLI: cell.cli,
      BENCH_CALLS: calls,
      TRACE_MCP_CLAUDE_BIN: recorder,
      TRACE_MCP_CODEX_BIN: recorder,
    });
  }
  const started_at = new Date().toISOString();
  const r = await exec(arm === 'with' ? oneshotArgv(p, proj) : agentArgv(p, dir), {
    cwd: proj,
    env,
    dir,
  });

  const read = (f) => (fs.existsSync(f) ? fs.readFileSync(f, 'utf8') : '');
  const parse = (o, e, hook) =>
    cell.cli === 'claude' ? parseClaude(o, hook) : parseCodex(o, e, cell.price);
  let used;
  if (proxy) used = await proxy.stop();
  else if (arm === 'with')
    used = fs
      .readdirSync(calls)
      .filter((f) => f.endsWith('.out'))
      .sort((a, b) => Number.parseInt(a.slice(5), 10) - Number.parseInt(b.slice(5), 10))
      .map((f) => path.join(calls, f.slice(0, -4)))
      .map((f) => parse(read(`${f}.out`), read(`${f}.err`), read(`${f}.hook`)));
  else used = [parse(r.stdout, r.stderr, read(path.join(dir, 'effort.hook')))];

  const events = jsonLines(r.stdout);
  const answer =
    (arm === 'with' && lastJson(r.stdout).answer) ||
    events.findLast((e) => e.type === 'result')?.result ||
    events.findLast((e) => e.item?.type === 'agent_message')?.item.text ||
    '';
  const tools_used = toolCounts(events);
  const limit = limitReached(used, Number(opt['max-usage']));
  const base = {
    task: task.id,
    model: cell.model,
    effort,
    arm,
    run: p.n,
    started_at,
    seconds: r.seconds,
    index_seconds,
    indexed_files,
    exit_code: r.code,
    timed_out: r.timedOut,
  };
  const verdict =
    typeof limit === 'string' ? { passed: false } : judge(task, proj, dir, env, answer);
  const completed = finished(cell.cli, r);
  const usage = sumCalls(used, effort);
  if (r.timedOut) usage.usage_known = false;
  // Partial numbers of a killed run would look like a cheap run. They stay in `calls`.
  if (!usage.usage_known)
    for (const k of [
      'input_tokens',
      'cached_input_tokens',
      'cache_write_tokens',
      'output_tokens',
      'cost_usd',
    ])
      usage[k] = null;
  const { limit: _, ...rest } = {
    limit,
    ...base,
    ...usage,
    priced: cell.priced ?? cell.cli !== 'opencode',
    cli_version: versions[cell.cli],
    completed,
    ...verdict,
    passed: completed && verdict.passed,
  };
  if (typeof limit === 'string') rest.excluded = `subscription limit: ${limit}`;
  if (arm === 'with')
    rest.oneshot = (({ attempts, modelCalls, error }) => ({ attempts, modelCalls, error }))(
      lastJson(r.stdout),
    );
  else rest.tools_used = tools_used;
  rest.calls = used.map(({ limit: _l, ...c }) => c);
  fs.writeFileSync(path.join(dir, 'result.json'), JSON.stringify(rest, null, 1));
  return { result: rest, limit };
}

function lastJson(text) {
  try {
    return JSON.parse(text.slice(text.indexOf('{')));
  } catch {
    return {};
  }
}

const setAside = (dir) => fs.renameSync(dir, `${dir}.excluded-${Date.now()}`);

function writeManifest() {
  const runs = [];
  const excluded = [];
  for (const d of fs.readdirSync(runsDir).sort()) {
    const f = path.join(runsDir, d, 'result.json');
    const result = fs.existsSync(f) ? JSON.parse(fs.readFileSync(f, 'utf8')) : null;
    if (!d.includes('.excluded-')) result && runs.push({ id: d, ...result });
    else
      excluded.push({
        id: d.split('.excluded-')[0],
        reason: result?.excluded ?? 'harness interrupted before a result',
      });
  }
  const order = new Map(plan.map((p, i) => [p.id, i]));
  runs.sort((a, b) => (order.get(a.id) ?? 1e9) - (order.get(b.id) ?? 1e9));
  const manifest = {
    table,
    updated_at: new Date().toISOString(),
    versions,
    measurement,
    config,
    runs,
    excluded,
  };
  const places = [
    [out, '<out>'],
    [path.dirname(TRACE), '<trace-mcp>'],
    [os.homedir(), '~'],
    [os.hostname(), '<host>'],
    [os.userInfo().username, '<user>'],
  ];
  fs.writeFileSync(manifestFile, `${JSON.stringify(scrub(manifest, places), null, 1)}\n`);
  fs.writeFileSync(path.join(out, 'table.md'), `${markdownTable(runs)}\n`);
}

// Before any model call: a browser that cannot start must not cost a run.
if (config.tasks.some((t) => t.kind === 'page')) {
  const dir = path.join(out, 'preflight');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'index.html'), '<title>ok</title><button>ok</button>');
  const args = ['index.html', 'page.json', 'screenshot.png'].map((f) => path.join(dir, f));
  const env = { ...process.env, BENCH_TOOLS: tools };
  sh(process.execPath, [path.join(HERE, 'page-check.mjs'), ...args], { env });
}
writeManifest();
for (const p of plan) {
  const dir = path.join(runsDir, p.id);
  if (fs.existsSync(path.join(dir, 'result.json'))) continue;
  if (fs.existsSync(dir)) setAside(dir);
  const { result: r, limit } = await runOne(p);
  if (typeof limit === 'string') setAside(dir);
  writeManifest();
  const cost = r.cost_usd == null ? '' : `$${r.cost_usd.toFixed(4)}`;
  console.log(
    `${p.id} ${r.passed ? 'pass' : 'FAIL'} ${r.seconds}s in ${r.input_tokens} out ${r.output_tokens} ${cost} effort ${r.effort_seen}${r.effort_verified ? '' : ' NOT VERIFIED'} ${r.errors.join(' ').slice(0, 200)}`,
  );
  if (limit) {
    console.log(
      `Stopped: ${limit.near ?? limit}. Run the same command after the limit resets; finished runs are kept.`,
    );
    process.exit(9);
  }
}
writeManifest();
console.log(
  `\n${fs.readFileSync(path.join(out, 'table.md'), 'utf8')}\n${path.join(out, 'manifest.json')}`,
);
