// Parsing, cost and aggregation for the reproducible benchmarks. No I/O here, so all of it is unit-tested.

/** Only these variables reach a benchmarked process. API keys are not on the list, so a run cannot bill one. */
const ENV_ALLOWED = [
  'HOME',
  'USER',
  'LOGNAME',
  'SHELL',
  'PATH',
  'TMPDIR',
  'LANG',
  'LC_ALL',
  'TERM',
  'HTTPS_PROXY',
  'HTTP_PROXY',
  'NO_PROXY',
  'CLAUDE_CONFIG_DIR',
  'CLAUDE_CODE_OAUTH_TOKEN',
  'CODEX_HOME',
];
const API_KEYS = ['ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'CODEX_API_KEY'];

export function cleanEnv(env, allowApiKey = false) {
  const names = allowApiKey ? [...ENV_ALLOWED, ...API_KEYS] : ENV_ALLOWED;
  return Object.fromEntries(names.filter((k) => env[k]).map((k) => [k, env[k]]));
}

/** Extra oneshot flags from BENCH_ONESHOT_ARGS, whitespace-separated; none when the variable is unset. */
export function oneshotExtraArgs(env = {}) {
  return (env.BENCH_ONESHOT_ARGS ?? '').split(/\s+/).filter(Boolean);
}

/** Oneshot argv with any BENCH_ONESHOT_ARGS appended. */
export function withOneshotArgs(argv, env = {}) {
  return [...argv, ...oneshotExtraArgs(env)];
}

export function jsonLines(text) {
  const out = [];
  for (const line of text.split('\n')) {
    if (!line.startsWith('{')) continue;
    try {
      out.push(JSON.parse(line));
    } catch {
      // A killed process can leave half a line.
    }
  }
  return out;
}

/** The Stop hook writes the effort Claude Code applied; it adds nothing to the conversation. */
export function claudeEffortFlags(effort, hookFile) {
  const quoted = `'${hookFile.replaceAll("'", `'\\''`)}'`;
  const command = `cat >> ${quoted}; echo >> ${quoted}`;
  const settings = { hooks: { Stop: [{ hooks: [{ type: 'command', command }] }] } };
  return ['--effort', effort, '--settings', JSON.stringify(settings)];
}

export const CODEX_ISOLATION = [
  '--ephemeral',
  '--skip-git-repo-check',
  '--ignore-user-config',
  '--ignore-rules',
  ...['apps', 'plugins', 'multi_agent', 'browser_use'].flatMap((f) => ['--disable', f]),
  '-c',
  'approval_policy="never"',
];

/** One Claude Code process. modelUsage also covers subagents, which the top-level usage does not. */
export function parseClaude(stdout, hookText) {
  const events = jsonLines(stdout);
  const result = events.findLast((e) => e.type === 'result');
  const usage = Object.values(result?.modelUsage ?? {});
  const sum = (key) => usage.reduce((n, m) => n + (m[key] ?? 0), 0);
  const [read, write] = [sum('cacheReadInputTokens'), sum('cacheCreationInputTokens')];
  return {
    input_tokens: sum('inputTokens') + read + write,
    cached_input_tokens: read,
    cache_write_tokens: write,
    output_tokens: sum('outputTokens'),
    cost_usd: result?.total_cost_usd ?? null,
    effort_seen: [...new Set(jsonLines(hookText).flatMap((e) => e.effort?.level ?? []))],
    usage_known: usage.length > 0,
    models_seen: Object.keys(result?.modelUsage ?? {}).sort(),
    limit: events.findLast((e) => e.type === 'rate_limit_event')?.rate_limit_info ?? null,
    error: result && !result.is_error ? null : String(result?.result ?? 'no result event'),
  };
}

/** One `codex exec --json` process; stderr carries the `codex_otel=info` log with the applied effort. */
export function parseCodex(stdout, stderr, price) {
  const events = jsonLines(stdout);
  const turns = events.filter((e) => e.type === 'turn.completed').map((e) => e.usage);
  const sum = (key) => turns.reduce((n, u) => n + (u[key] ?? 0), 0);
  const tokens = {
    input_tokens: sum('input_tokens'),
    cached_input_tokens: sum('cached_input_tokens'),
    cache_write_tokens: sum('cache_write_input_tokens'),
    output_tokens: sum('output_tokens'),
  };
  const failure = events.findLast((e) => e.type === 'turn.failed' || e.type === 'error');
  return {
    ...tokens,
    usage_known: turns.length > 0,
    cost_usd: turns.length ? listPrice(tokens, price) : null,
    effort_seen: unique(stderr, /reasoning_effort="?(\w+)/g),
    models_seen: unique(stderr, /\bmodel=([\w.-]+)/g),
    limit: null,
    error: turns.length
      ? null
      : String(failure?.error?.message ?? failure?.message ?? stderr.slice(-400)),
  };
}

const unique = (text, re) => [...new Set([...text.matchAll(re)].map((m) => m[1]))].sort();

/** USD at list price. `price` is per 1M tokens: { input, cached, output }. Null for local models. */
export function listPrice(t, price) {
  if (!price) return null;
  const fresh = t.input_tokens - t.cached_input_tokens;
  return (
    (fresh * price.input + t.cached_input_tokens * price.cached + t.output_tokens * price.output) /
    1e6
  );
}

/** How often the agent used each tool, so that a reader can see whether the MCP arm used the server at all. */
export function toolCounts(events) {
  const claude = events
    .filter((e) => e.type === 'assistant')
    .flatMap((e) => e.message?.content ?? [])
    .filter((c) => c.type === 'tool_use')
    .map((c) => c.name);
  const codex = events
    .filter(
      (e) => e.type === 'item.completed' && !['agent_message', 'reasoning'].includes(e.item?.type),
    )
    .map((e) => [e.item?.type, e.item?.server, e.item?.tool].filter(Boolean).join(':'));
  const counts = {};
  for (const name of [...claude, ...codex]) counts[name] = (counts[name] ?? 0) + 1;
  return counts;
}

/** All model calls of one run, retries included. An aborted in-flight request counts as a call, never as usage. */
export function sumCalls(calls, effort) {
  const completed = calls.filter((c) => !c.aborted);
  const everyCompleted = completed.length === calls.length;
  const sum = (key) => completed.reduce((n, c) => n + (c[key] ?? 0), 0);
  const costs = completed.map((c) => c.cost_usd);
  return {
    input_tokens: sum('input_tokens'),
    cached_input_tokens: sum('cached_input_tokens'),
    cache_write_tokens: sum('cache_write_tokens'),
    output_tokens: sum('output_tokens'),
    cost_usd: completed.length && everyCompleted && !costs.includes(null) ? sum('cost_usd') : null,
    usage_known: completed.length > 0 && everyCompleted && calls.every((c) => c.usage_known),
    model_processes: calls.length,
    aborted_calls: calls.length - completed.length,
    effort_seen: [...new Set(calls.flatMap((c) => c.effort_seen ?? []))],
    effort_verified:
      calls.some((c) => !c.title) &&
      calls.every((c) => c.title || (c.effort_seen.length === 1 && c.effort_seen[0] === effort)),
    models_seen: [...new Set(calls.flatMap((c) => c.models_seen))],
    errors: calls.flatMap((c) => c.error ?? []),
  };
}

/** A subscription limit is not a result of the model, so such a run is set aside and listed, not scored. */
export function limitReached(calls, maxUsage) {
  for (const c of calls) {
    if (/usage limit|hit your .*limit|rate.?limit|out of credits|quota/i.test(c.error ?? ''))
      return c.error;
    if (c.limit?.isUsingOverage || c.limit?.status === 'rejected')
      return 'limit reported by the CLI';
  }
  const windows = Object.entries(calls.at(-1)?.limit?.unifiedWindows ?? {});
  const full = windows.find(([, w]) => w.utilization >= maxUsage);
  return full ? { near: `${full[0]} window at ${Math.round(full[1].utilization * 100)}%` } : null;
}

export function median(values) {
  const v = [...values].sort((a, b) => a - b);
  if (!v.length) return null;
  const mid = v.length >> 1;
  return v.length % 2 ? v[mid] : (v[mid - 1] + v[mid]) / 2;
}

export const MIN_RUNS = 3;

/**
 * One row per cell. Medians use every run, failed ones included, because their tokens were spent too.
 * `cost_per_pass` is what one working result costs: all spending in the cell divided by the passes.
 * A killed run reports no usage. Its tokens are unknown, not zero, so with `unknown` > 0 the cost is a lower bound.
 */
export function aggregate(runs) {
  const cells = Map.groupBy(runs, (r) => [r.task, r.model, r.effort, r.arm].join('|'));
  return [...cells.values()].map((rows) => {
    const { task, model, effort, arm, priced } = rows[0];
    const passed = rows.filter((r) => r.passed).length;
    const known = rows.filter((r) => r.usage_known);
    const stat = (v) =>
      v.length ? { median: median(v), min: Math.min(...v), max: Math.max(...v) } : null;
    const cost = priced ? stat(known.map((r) => r.cost_usd)) : null;
    return {
      task,
      model,
      effort,
      arm,
      priced,
      n: rows.length,
      passed,
      unknown: rows.length - known.length,
      cost,
      total_tokens: stat(known.map((r) => r.input_tokens + r.output_tokens)),
      output_tokens: stat(known.map((r) => r.output_tokens)),
      seconds: stat(rows.map((r) => r.seconds)),
      cost_per_pass: cost && passed ? known.reduce((n, r) => n + r.cost_usd, 0) / passed : null,
    };
  });
}

/** Percentage change of an arm against `without`, or the reason why no number may be quoted. */
export function compare(base, arm) {
  if (!base) return 'no baseline';
  if (!arm.priced) return 'no price';
  if (Math.min(base.n, arm.n) < MIN_RUNS) return `unconfirmed, n<${MIN_RUNS}`;
  if (base.unknown + arm.unknown) return 'not comparable, unknown cost';
  if (!base.passed || !arm.passed) return 'no passing run';
  const overlap = base.cost.min <= arm.cost.max && arm.cost.min <= base.cost.max;
  const change = Math.round((arm.cost_per_pass / base.cost_per_pass - 1) * 100);
  return `${change > 0 ? '+' : ''}${change}%${overlap ? ' (ranges overlap)' : ''}`;
}

/** Names the parts of a measurement that differ from an earlier start in the same directory. */
export function changedParts(before, now) {
  return Object.keys({ ...before, ...now }).filter((k) => before[k] !== now[k]);
}

const int = (s) => (s ? `${fmt(s.median)} (${fmt(s.min)}-${fmt(s.max)})` : '-');
const fmt = (n) => Math.round(n).toLocaleString('en-US');
const usd = (n) => `$${n.toFixed(n < 0.1 ? 4 : 2)}`;

export function markdownTable(runs) {
  const cells = aggregate(runs);
  const lines = [
    '| Task | Model | Effort | Arm | Passed | Cost per working result | Change | Median cost (range) | Total tokens (range) | Output tokens (range) | Seconds (range) |',
    '| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |',
  ];
  for (const c of cells) {
    const base = cells.find(
      (b) =>
        b.arm === 'without' && b.task === c.task && b.model === c.model && b.effort === c.effort,
    );
    const none = c.priced ? 'unknown' : 'local';
    const cost = c.cost ? `${usd(c.cost.median)} (${usd(c.cost.min)}-${usd(c.cost.max)})` : none;
    const bound = c.unknown ? ` or more (cost of ${c.unknown} of ${c.n} runs unknown)` : '';
    const known = c.passed ? c.cost && `${usd(c.cost_per_pass)}${bound}` : 'none passed';
    const perPass = (c.priced && known) || none;
    lines.push(
      `| ${[c.task, c.model, c.effort, c.arm, `${c.passed}/${c.n}`, perPass, c.arm === 'without' ? '' : compare(base, c), cost, int(c.total_tokens), int(c.output_tokens), int(c.seconds)].join(' | ')} |`,
    );
  }
  return lines.join('\n');
}

/** Removes local paths before anything is written to a manifest that may be published. */
export function scrub(value, places) {
  let text = JSON.stringify(value);
  for (const [dir, label] of places) {
    if (dir) text = text.replaceAll(JSON.stringify(dir).slice(1, -1), label);
  }
  return JSON.parse(text);
}
