/**
 * Codex CLI–specific setup steps.
 *
 * Codex enforces hooks only after they are trusted, and execpolicy rules are
 * independent of hook trust, so a fresh `trace-mcp init --mcp-client codex`
 * installs four things beyond the MCP entry:
 *
 *   1. `$CODEX_HOME/rules/trace-mcp.rules` — host-level backstop rejecting shell
 *      code exploration (`cat`, `head`, `tail`, `sed`, `grep`/`rg`, `find`)
 *      even when hooks are untrusted or the trace server is down.
 *   2. `[hooks.state."<key>"] trusted_hash` entries in `$CODEX_HOME/config.toml`
 *      for the installed trace-mcp plugin hooks. Trust is content-pinned, so
 *      the hashes come from `codex app-server` → `hooks/list` (`currentHash`).
 *   3. `<project>/.trace-mcp/guard-mode` = `strict` on a fresh project.
 *   4. The Codex routing block in `<project>/AGENTS.md` (Codex does not load a
 *      plugin's AGENTS.md).
 *
 * Everything degrades to a `skipped` step when the Codex CLI or plugin is not
 * available; none of these steps is required to return a usable init result.
 */
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { PROJECT_LOCAL_DIRNAME, codexHome as resolveCodexHome } from '../shared/paths.js';
import { readIfExists } from '../utils/safe-fs.js';
import type { InitStepResult } from './types.js';
import { upsertTraceMcpBlock } from './md-block.js';

/** Must stay byte-identical to `.codex-plugin/rules/trace-mcp.rules`. */
export const CODEX_RULES_TEMPLATE = `# trace-mcp Codex execpolicy backstop (host-level, independent of hook trust).
#
# Install to $CODEX_HOME/rules/trace-mcp.rules (trace-mcp init --mcp-client codex
# writes it), or copy to <project>/.codex/rules/ in a trusted project.
# Check: codex execpolicy check -r trace-mcp.rules cat src/app.ts
#
# Execpolicy matches command tokens, not file extensions: \`cat README.md\` is
# rejected too. Shell stays available for builds, tests, git status/commit and
# other commands; code exploration goes through trace-mcp tools.
prefix_rule(pattern=["cat"], decision="forbidden", justification="Use trace-mcp get_outline/get_symbol instead of cat")
prefix_rule(pattern=["head"], decision="forbidden", justification="Use trace-mcp get_outline/get_symbol instead of head")
prefix_rule(pattern=["tail"], decision="forbidden", justification="Use trace-mcp get_outline/get_symbol instead of tail")
prefix_rule(pattern=["sed"], decision="forbidden", justification="Use trace-mcp get_symbol/get_outline instead of sed")
prefix_rule(pattern=[["grep", "rg", "ag"]], decision="forbidden", justification="Use trace-mcp search/get_task_context instead of grep/rg")
prefix_rule(pattern=["find"], decision="forbidden", justification="Use trace-mcp search/get_project_map instead of find")
`;

/** Must stay identical to the fenced block in `.codex-plugin/AGENTS.md`. */
export const CODEX_AGENTS_BLOCK = `<!-- trace:start -->
## trace-mcp routing (Codex, enforced)

- Code exploration uses trace-mcp tools only: \`search\`, \`get_outline\`, \`get_symbol\`, \`find_usages\`, \`get_task_context\`, \`batch\`. Shell \`cat\`, \`head\`, \`tail\`, \`sed\`, \`grep\`, \`rg\` and \`find\` on source files are rejected by Codex execpolicy and the PreToolUse guard; native \`apply_patch\` on source files is rejected too.
- Shell remains for builds, tests, git status/commit, and non-code files (\`.md\`, \`.json\`, \`.yaml\`, config). Use \`apply_patch\` only for non-code edits.
- FIRST call: \`get_task_context({task, mode: "pack", token_budget: 4000})\` for a small single-file edit, else \`token_budget: 8000\`. Do not batch \`get_project_map\`/\`get_outline\`/\`search\` first — the pack covers the files.
- After the pack: edit task → ONE \`verify_patch({pack_id, patch: {files | edits}, apply_on_pass: true})\`; comprehension question → answer from the pack. \`ok: true\` → STOP with a 2-line summary and no more tool calls.
- The \`minimal\` preset is enough; do not call \`load_tools\` unless a needed tool is genuinely absent. Never read \`.env\` directly — use \`get_env_vars\`. After a native non-code edit, call \`register_edit\`.
<!-- trace:end -->`;

export interface CodexHookInfo {
  key: string;
  currentHash: string;
  eventName?: string;
  matcher?: string;
  source?: string;
  sourcePath?: string;
  pluginId?: string;
  command?: string;
}

/** `$CODEX_HOME` (default `~/.codex`) resolved per call, not at module load. */
export function codexHomePath(): string {
  return resolveCodexHome();
}

/** Write the execpolicy rules backstop into `<codexHome>/rules/trace-mcp.rules`. */
export function installCodexRules(
  opts: { codexHome?: string; dryRun?: boolean } = {},
): InitStepResult {
  const home = opts.codexHome ?? codexHomePath();
  const target = path.join(home, 'rules', 'trace-mcp.rules');
  const existing = readIfExists(target);
  if (existing === CODEX_RULES_TEMPLATE) {
    return { target, action: 'already_configured', detail: 'Codex execpolicy rules up to date' };
  }
  if (opts.dryRun) {
    return {
      target,
      action: 'skipped',
      detail:
        existing === null
          ? 'Would create Codex execpolicy rules'
          : 'Would update Codex execpolicy rules',
    };
  }
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, CODEX_RULES_TEMPLATE);
  return {
    target,
    action: existing === null ? 'created' : 'updated',
    detail: 'Codex execpolicy rules: cat/head/tail/sed/grep/rg/find forbidden',
  };
}

/** Upsert the Codex routing block into `<project>/AGENTS.md`. */
export function installCodexAgentsMd(
  projectRoot: string,
  opts: { dryRun?: boolean } = {},
): InitStepResult {
  return upsertTraceMcpBlock(path.join(projectRoot, 'AGENTS.md'), {
    dryRun: opts.dryRun,
    block: CODEX_AGENTS_BLOCK,
  });
}

/**
 * Write `strict` to `<project>/.trace-mcp/guard-mode` when the project has no
 * guard mode yet. An existing coach/off choice is left alone and reported.
 */
export function ensureCodexGuardStrict(
  projectRoot: string,
  opts: { dryRun?: boolean } = {},
): InitStepResult {
  const target = path.join(projectRoot, PROJECT_LOCAL_DIRNAME, 'guard-mode');
  const existing = readIfExists(target);
  if (existing !== null) {
    const mode = existing.trim();
    if (mode === 'strict') {
      return { target, action: 'already_configured', detail: 'guard-mode = strict' };
    }
    return {
      target,
      action: 'skipped',
      detail: `guard-mode is "${mode || 'empty'}" — leaving the user's choice (strict is recommended)`,
    };
  }
  if (opts.dryRun) {
    return { target, action: 'skipped', detail: 'Would write guard-mode = strict' };
  }
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, 'strict\n');
  return { target, action: 'created', detail: 'guard-mode = strict' };
}

/**
 * Parse `codex app-server` JSON-RPC output (newline-delimited) for the
 * `hooks/list` result. Tolerates log lines and works on a partial transcript.
 */
export function parseCodexHooksList(output: string): CodexHookInfo[] {
  const hooks: CodexHookInfo[] = [];
  const seen = new Set<string>();
  const collect = (data: unknown) => {
    if (!Array.isArray(data)) return;
    for (const group of data) {
      const hs = (group as { hooks?: unknown })?.hooks;
      if (!Array.isArray(hs)) continue;
      for (const h of hs) {
        const rec = h as Record<string, unknown>;
        if (typeof rec?.key !== 'string' || typeof rec?.currentHash !== 'string') continue;
        if (seen.has(rec.key)) continue;
        seen.add(rec.key);
        hooks.push({
          key: rec.key,
          currentHash: rec.currentHash,
          eventName: typeof rec.eventName === 'string' ? rec.eventName : undefined,
          matcher: typeof rec.matcher === 'string' ? rec.matcher : undefined,
          source: typeof rec.source === 'string' ? rec.source : undefined,
          sourcePath: typeof rec.sourcePath === 'string' ? rec.sourcePath : undefined,
          pluginId: typeof rec.pluginId === 'string' ? rec.pluginId : undefined,
          command: typeof rec.command === 'string' ? rec.command : undefined,
        });
      }
    }
  };
  for (const line of output.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed.startsWith('{')) continue;
    let msg: unknown;
    try {
      msg = JSON.parse(trimmed);
    } catch {
      continue;
    }
    const rec = msg as { result?: { data?: unknown }; data?: unknown };
    if (rec?.result && typeof rec.result === 'object' && 'data' in rec.result) {
      collect(rec.result.data);
    } else if (rec && typeof rec === 'object' && 'data' in rec) {
      collect(rec.data);
    }
  }
  return hooks;
}

/** True for hooks belonging to the trace-mcp plugin (not unrelated user hooks). */
export function isTraceMcpHook(h: CodexHookInfo): boolean {
  const hay = [h.pluginId, h.sourcePath, h.command].filter(Boolean).join(' ');
  return /trace-mcp/i.test(hay) || (h.source === 'plugin' && /trace/i.test(hay));
}

/**
 * Render `[hooks.state."<key>"] trusted_hash = "..."` tables for config.toml.
 *
 * Codex 0.179 reports `currentHash` as a composite
 * `"sha256:<content>/sha256:<config>"` where only the first component is the
 * `trusted_hash` the config compares against (verified against the 0.179
 * binary in an isolated CODEX_HOME: storing the composite yields
 * `trustStatus: "modified"`, storing the first component yields `"trusted"`).
 * Builds that report a single hash pass through unchanged.
 */
export function renderCodexHookTrustToml(hooks: CodexHookInfo[]): string {
  const parts: string[] = [];
  const seen = new Set<string>();
  for (const h of hooks) {
    if (!h.key || !h.currentHash || seen.has(h.key)) continue;
    seen.add(h.key);
    const key = h.key.replace(/\\/g, '\\\\').replace(/"/g, '\\"');
    const firstComponent = h.currentHash.replace(/^sha256:/, '').split('/')[0] ?? '';
    const hash = `sha256:${firstComponent}`;
    parts.push(`[hooks.state."${key}"]\ntrusted_hash = "${hash}"`);
  }
  return parts.join('\n\n');
}

/**
 * Seed the trusted hashes into `<codexHome>/config.toml`, replacing any
 * previously seeded trace-mcp entries (a plugin upgrade changes the hook path
 * and hash) while leaving the user's other config untouched.
 */
export function upsertCodexHookTrust(configPath: string, hooks: CodexHookInfo[]): InitStepResult {
  const toml = renderCodexHookTrustToml(hooks);
  if (!toml) {
    return { target: configPath, action: 'skipped', detail: 'no trace-mcp hooks to trust' };
  }
  const existing = readIfExists(configPath) ?? '';
  // Remove every trace-mcp `[hooks.state."<key>"]` table — header AND body —
  // so a stale key from an older install/upgrade (or an old key format) is
  // cleaned up completely instead of leaving orphaned body lines behind in
  // the next table. A table body runs until the next `[` table header (blank
  // lines and comments included); non-trace-mcp tables are kept verbatim.
  const tableRe = /^\[hooks\.state\."([^"]+)"\][^\n]*\n?(?:[^\[\n][^\n]*\n?)*/gm;
  let cleaned = existing.replace(tableRe, (m: string, key: string) =>
    /trace-mcp/i.test(key) ? '' : m,
  );
  cleaned = cleaned.replace(/\r?\n{3,}/g, '\n\n').replace(/\s+$/, '');
  const next = cleaned ? `${cleaned}\n\n${toml}\n` : `${toml}\n`;
  if (next === existing) {
    return {
      target: configPath,
      action: 'already_configured',
      detail: `${hooks.length} trace-mcp hook(s) already trusted`,
    };
  }
  fs.mkdirSync(path.dirname(configPath), { recursive: true });
  fs.writeFileSync(configPath, next);
  return {
    target: configPath,
    action: existing ? 'updated' : 'created',
    detail: `Seeded trusted_hash for ${hooks.length} trace-mcp hook(s) (re-run after plugin upgrades)`,
  };
}

interface CodexSpawnSpec {
  command: string;
  args: string[];
  shell?: boolean;
}

/**
 * Launch spec for the `codex` CLI. A `.js`/`.mjs`/`.cjs` entry point is run
 * with the current Node binary (Windows cannot CreateProcess it directly),
 * and Windows batch shims (`codex.cmd` from npm) need `shell: true`.
 */
function resolveCodexSpawn(bin: string, args: string[]): CodexSpawnSpec {
  if (/\.[cm]?js$/i.test(bin)) {
    return { command: process.execPath, args: [bin, ...args] };
  }
  if (process.platform === 'win32') {
    const quoted = bin.includes(' ') && !bin.startsWith('"') ? `"${bin}"` : bin;
    return { command: [quoted, ...args].join(' '), args: [], shell: true };
  }
  return { command: bin, args };
}

/**
 * Ask `codex app-server` for `hooks/list` and return the hook metadata.
 * Resolves `[]` on any failure/timeout — never throws.
 */
export function fetchCodexHooks(
  opts: { codexBin?: string; codexHome?: string; timeoutMs?: number } = {},
): Promise<CodexHookInfo[]> {
  const bin = opts.codexBin ?? process.env.TRACE_MCP_CODEX_BIN ?? 'codex';
  const codexHome = opts.codexHome ?? codexHomePath();
  const timeoutMs = opts.timeoutMs ?? 8000;
  return new Promise((resolve) => {
    let out = '';
    let buf = '';
    let initializedSent = false;
    let settled = false;
    let child: ReturnType<typeof spawn> | undefined;
    const finish = (value: CodexHookInfo[]) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      try {
        child?.kill('SIGKILL');
      } catch {
        /* already exited */
      }
      resolve(value);
    };
    const timer = setTimeout(() => finish(parseCodexHooksList(out)), timeoutMs);
    timer.unref?.();
    try {
      const invocation = resolveCodexSpawn(bin, ['app-server']);
      child = spawn(invocation.command, invocation.args, {
        env: { ...process.env, CODEX_HOME: codexHome },
        stdio: ['pipe', 'pipe', 'ignore'],
        shell: invocation.shell ?? false,
      });
    } catch {
      finish([]);
      return;
    }
    const send = (msg: unknown) => {
      try {
        child?.stdin?.write(`${JSON.stringify(msg)}\n`);
      } catch {
        /* stdin closed */
      }
    };
    send({
      jsonrpc: '2.0',
      id: 1,
      method: 'initialize',
      params: { clientInfo: { name: 'trace-installer', version: '1.0' } },
    });
    child.stdout?.setEncoding('utf8');
    child.stdout?.on('data', (chunk: string) => {
      out += chunk;
      buf += chunk;
      let idx: number;
      while ((idx = buf.indexOf('\n')) !== -1) {
        const line = buf.slice(0, idx).trim();
        buf = buf.slice(idx + 1);
        if (!line.startsWith('{')) continue;
        let msg: { id?: unknown };
        try {
          msg = JSON.parse(line);
        } catch {
          continue;
        }
        if (msg.id === 1 && !initializedSent) {
          initializedSent = true;
          send({ jsonrpc: '2.0', method: 'initialized', params: {} });
          send({ jsonrpc: '2.0', id: 2, method: 'hooks/list', params: {} });
        } else if (msg.id === 2) {
          finish(parseCodexHooksList(out));
          return;
        }
      }
    });
    child.on('error', () => finish([]));
    child.on('exit', () => finish(parseCodexHooksList(out)));
  });
}

/** Seed hook trust from a live `codex app-server hooks/list` query. */
export async function seedCodexHookTrust(
  opts: { codexHome?: string; codexBin?: string; dryRun?: boolean; timeoutMs?: number } = {},
): Promise<InitStepResult> {
  const home = opts.codexHome ?? codexHomePath();
  const configPath = path.join(home, 'config.toml');
  if (opts.dryRun) {
    return {
      target: configPath,
      action: 'skipped',
      detail: 'Would seed trusted_hash for trace-mcp plugin hooks from codex app-server hooks/list',
    };
  }
  const hooks = (
    await fetchCodexHooks({
      codexBin: opts.codexBin,
      codexHome: home,
      timeoutMs: opts.timeoutMs,
    })
  ).filter(isTraceMcpHook);
  if (hooks.length === 0) {
    return {
      target: configPath,
      action: 'skipped',
      detail:
        'codex app-server hooks/list returned no trace-mcp hooks — install the plugin (codex plugin add trace-mcp@trace-mcp) or trust them in /hooks',
    };
  }
  return upsertCodexHookTrust(configPath, hooks);
}

/**
 * Run all Codex-specific setup. Rules / guard-mode / hook trust are part of the
 * forcing tier (`installHooks !== false`, i.e. the user did not pass
 * `--skip-hooks`; `init` must not gate this on the Claude-only enforcement
 * level); the AGENTS.md block is always written for a selected Codex client.
 */
export async function installCodexSetup(
  projectRoot: string,
  opts: {
    dryRun?: boolean;
    codexHome?: string;
    codexBin?: string;
    installHooks?: boolean;
    timeoutMs?: number;
  } = {},
): Promise<InitStepResult[]> {
  const steps: InitStepResult[] = [];
  const home = opts.codexHome ?? codexHomePath();
  steps.push(installCodexAgentsMd(projectRoot, { dryRun: opts.dryRun }));
  if (opts.installHooks === false) return steps;
  steps.push(installCodexRules({ codexHome: home, dryRun: opts.dryRun }));
  steps.push(ensureCodexGuardStrict(projectRoot, { dryRun: opts.dryRun }));
  steps.push(
    await seedCodexHookTrust({
      codexHome: home,
      codexBin: opts.codexBin,
      dryRun: opts.dryRun,
      timeoutMs: opts.timeoutMs,
    }),
  );
  return steps;
}
